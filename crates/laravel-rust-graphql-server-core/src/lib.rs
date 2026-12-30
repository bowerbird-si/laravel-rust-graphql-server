//! Schema construction and execution following webonyx/graphql-php 15.54.6 (MIT).
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod ast;
pub use ast::TypeInfo;
mod deferred;
mod execute;
/// GraphQL source tokens and syntax.
pub mod language;
/// Type definitions and input coercion.
pub mod types;
/// Validation of executable documents.
pub mod validation;
mod values;
pub use deferred::Deferred;
mod server;
use execute::Execution;
use futures::{FutureExt, future::BoxFuture};
/// Sendable future returned by application callbacks.
pub type Task<'a, T> = BoxFuture<'a, T>;
/// Deferred work, run once the current wave of resolvers is pending.
pub type AsyncPromise = Task<'static, Result<Value, Error>>;
type Policy = Arc<dyn for<'a> Fn(&'a Field<'_>) -> Task<'a, Result<bool, Error>> + Send + Sync>;
type TypeResolver = Arc<dyn Fn(&Value) -> Option<String> + Send + Sync>;
type TypeCheck = Arc<dyn Fn(&Value) -> bool + Send + Sync>;
type Visibility = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;
type Reporter = Arc<dyn Fn(&[Value], &str) + Send + Sync>;
type Format = Arc<dyn Fn(Value) -> Value + Send + Sync>;
/// A field cost callback receives the cost of its selection and the supplied arguments.
pub type Complexity = Arc<dyn Fn(usize, &Value) -> usize + Send + Sync>;
#[derive(Default)]
struct Hooks {
    policies: HashMap<String, Vec<Policy>>,
    resolve_type: HashMap<String, TypeResolver>,
    is_type_of: HashMap<String, TypeCheck>,
    complexity: HashMap<String, Complexity>,
    report: Option<Reporter>,
    format: Option<Format>,
    handler: Option<Format>,
    reject_unused: bool,
}

use language::Node;
use serde::Deserialize;
use serde_json::{Value, json};
pub use server::{Server, Store};
use std::{collections::HashMap, panic::AssertUnwindSafe, sync::Arc};

/// StandardServer operation parameters. Supply a query with [Request::new].
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Request {
    /// GraphQL source.
    pub query: String,
    /// Identifier passed to a configured persisted document loader.
    #[serde(alias = "documentId", alias = "id")]
    pub query_id: Option<String>,
    /// Select one operation from a document.
    pub operation_name: Option<String>,
    /// JSON object containing variable values.
    pub variables: Value,
    /// Transport extensions.
    pub extensions: Value,
    /// Trusted root fields, never decoded from HTTP.
    #[serde(skip)]
    pub root: Value,
    #[serde(skip)]
    pub(crate) read_only: bool,
    #[serde(skip)]
    pub(crate) http: bool,
    #[serde(skip)]
    batch: Option<Arc<execute::Budget>>,
    #[serde(skip)]
    extra: Option<Arc<dyn std::any::Any + Send + Sync>>,
    #[serde(skip)]
    context: Option<Arc<dyn std::any::Any + Send + Sync>>,
}
impl Request {
    /// Supply trusted request-scoped state, such as a user or an uploaded file.
    pub fn context(mut self, state: impl std::any::Any + Send + Sync) -> Self {
        self.context = Some(Arc::new(state));
        self
    }
    /// Attach additional typed state alongside the primary context.
    pub fn extra_context(mut self, state: impl std::any::Any + Send + Sync) -> Self {
        self.extra = Some(Arc::new(state));
        self
    }
    /// Create an operation, for example `Request::new("{ hello }")`.
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            ..Self::default()
        }
    }
}

/// Information passed to a field resolver.
pub struct Field<'a> {
    /// Expanded projection by field name.
    pub plan: QueryPlan,
    /// Object containing the field.
    pub parent: &'a Value,
    /// Coerced arguments.
    pub arguments: Value,
    /// Immediate selected fields after expanding fragments.
    pub selection: &'a [&'a Node],
    /// Name of the containing object.
    pub object_type: &'a str,
    /// Name of the requested field.
    pub name: &'a str,
    extra: Option<&'a (dyn std::any::Any + Send + Sync)>,
    context: Option<&'a (dyn std::any::Any + Send + Sync)>,
}
impl Field<'_> {
    /// Return the full expanded projection.
    pub fn look_ahead(&self) -> &QueryPlan {
        &self.plan
    }
    /// Return direct names with true leaves at depth zero.
    pub fn get_field_selection(&self, depth: usize) -> Value {
        self.plan.fields(depth)
    }
    /// Read state supplied by Request::context.
    pub fn context<T: std::any::Any>(&self) -> Option<&T> {
        self.context
            .and_then(|v| v.downcast_ref::<T>())
            .or_else(|| self.extra?.downcast_ref::<T>())
    }
}

/// Application failure. The default response hides the cause.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Error {
    /// Coercion failure at an argument location.
    Argument(String, Value),
    /// Private resolver error.
    Internal(String),
    /// Intentional public error with extensions.
    Client(String, Value),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Internal(_) => f.write_str(INTERNAL),
            Self::Argument(msg, _) | Self::Client(msg, _) => f.write_str(msg),
        }
    }
}
impl std::error::Error for Error {}
/// GraphQL literal passed to a scalar validation callback.
pub type Literal = Node;
type LiteralCheck = Arc<dyn Fn(&Literal) -> Result<(), String> + Send + Sync>;
type Scalar = Arc<dyn Fn(Value) -> Result<Value, Error> + Send + Sync>;
type Middleware = Arc<dyn for<'a> Fn(&'a Field<'_>) -> Task<'a, Result<(), Error>> + Send + Sync>;
type Resolver = Arc<dyn for<'a> Fn(Field<'a>) -> Task<'a, Result<Value, Error>> + Send + Sync>;
const INTERNAL: &str = "Internal server error";
const LIMIT: &str = "Request limit exceeded.";

/// A validated schema with resolvers keyed by `Type.field`.
pub struct Schema {
    hooks: Hooks,
    execution_budget: usize,
    introspection_budget: usize,
    parsed: types::Schema,
    resolvers: HashMap<String, Resolver>,
    scalars: HashMap<String, Scalar>,
    promises: HashMap<String, DeferredResolver>,
    middleware: Vec<Middleware>,
    depth: usize,
    complexity: usize,
    introspection: bool,
    debug: bool,
}

/// Code-first schema builder. Register objects with [Builder::object].
#[derive(Default)]
pub struct Builder {
    hooks: Hooks,
    visible: Option<Visibility>,
    source: String,
    promises: HashMap<String, DeferredResolver>,
    scalar_types: HashMap<String, Arc<dyn types::Scalar>>,
    resolvers: HashMap<String, Resolver>,
    scalars: HashMap<String, Scalar>,
    literals: HashMap<String, LiteralCheck>,
    middleware: Vec<Middleware>,
}
impl Builder {
    /// Add SDL for inputs, interfaces, enums or other definitions.
    pub fn sdl(mut self, text: &str) -> Self {
        self.source.push_str(text);
        self.source.push('\n');
        self
    }
    /// Define an object, for example `object("Query", &["hello: String!"])`.
    pub fn object(self, name: &str, fields: &[&str]) -> Self {
        self.sdl(&format!("type {name} {{ {} }}", fields.join("\n")))
    }
    /// Bind a resolver, for example `resolve("Query.hello", |_| Ok(json!("hello")))`.
    pub fn resolve(
        mut self,
        key: &str,
        f: impl Fn(Field<'_>) -> Result<Value, Error> + Send + Sync + 'static,
    ) -> Self {
        self.resolvers.insert(
            key.into(),
            Arc::new(move |field| Box::pin(std::future::ready(f(field)))),
        );
        self
    }
    /// Add a custom scalar output converter. Declare its type in SDL.
    pub fn scalar(
        mut self,
        name: &str,
        serialize: impl Fn(Value) -> Result<Value, Error> + Send + Sync + 'static,
    ) -> Self {
        self.scalars.insert(name.into(), Arc::new(serialize));
        self
    }
    /// Check input literals of a custom scalar. The error string is public.
    pub fn literal(
        mut self,
        name: &str,
        check: impl Fn(&Literal) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        self.literals.insert(name.into(), Arc::new(check));
        self
    }
    /// Run a check before every application resolver, including implicit object lookup.
    pub fn middleware(
        mut self,
        check: impl Fn(&Field<'_>) -> Result<(), Error> + Send + Sync + 'static,
    ) -> Self {
        self.middleware
            .push(Arc::new(move |field| Box::pin(std::future::ready(check(field)))));
        self
    }
    /// Run an asynchronous check before field resolution.
    pub fn middleware_async(
        mut self,
        check: impl for<'a> Fn(&'a Field<'_>) -> Task<'a, Result<(), Error>> + Send + Sync + 'static,
    ) -> Self {
        self.middleware.push(Arc::new(check));
        self
    }

    /// Register a request-local promise factory. Sibling queries schedule before completion.
    pub fn defer(
        mut self,
        key: &str,
        f: impl Fn(Field<'_>) -> Result<Promise, Error> + Send + Sync + 'static,
    ) -> Self {
        self.promises.insert(
            key.into(),
            Arc::new(move |field| {
                let result = f(field).map(|p| Box::pin(async move { p() }) as AsyncPromise);
                Box::pin(std::future::ready(result))
            }),
        );
        self
    }
    /// Register all three input and output hooks of a custom scalar.
    pub fn scalar_type(mut self, name: &str, scalar: impl types::Scalar + 'static) -> Self {
        self.scalar_types.insert(name.into(), Arc::new(scalar));
        self
    }
    /// Bind an asynchronous field resolver.
    pub fn resolve_async(
        mut self,
        key: &str,
        f: impl for<'a> Fn(Field<'a>) -> Task<'a, Result<Value, Error>> + Send + Sync + 'static,
    ) -> Self {
        self.resolvers.insert(key.into(), Arc::new(f));
        self
    }
    /// Register a future that schedules a second, deferred future.
    pub fn defer_async(
        mut self,
        key: &str,
        f: impl for<'a> Fn(Field<'a>) -> Task<'a, Result<AsyncPromise, Error>> + Send + Sync + 'static,
    ) -> Self {
        self.promises.insert(key.into(), Arc::new(f));
        self
    }
    /// Check field access before resolution. False returns a private null.
    pub fn policy_async(
        mut self,
        key: &str,
        f: impl for<'a> Fn(&'a Field<'_>) -> Task<'a, Result<bool, Error>> + Send + Sync + 'static,
    ) -> Self {
        self.hooks
            .policies
            .entry(key.into())
            .or_default()
            .push(Arc::new(f));
        self
    }
    /// Add a synchronous access policy.
    pub fn policy(
        self,
        key: &str,
        f: impl Fn(&Field<'_>) -> Result<bool, Error> + Send + Sync + 'static,
    ) -> Self {
        self.policy_async(key, move |field| Box::pin(std::future::ready(f(field))))
    }
    /// Resolve the object type of an abstract value.
    pub fn resolve_type(
        mut self,
        key: &str,
        f: impl Fn(&Value) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.hooks.resolve_type.insert(key.into(), Arc::new(f));
        self
    }
    /// Check object membership.
    pub fn is_type_of(mut self, key: &str, f: impl Fn(&Value) -> bool + Send + Sync + 'static) -> Self {
        self.hooks.is_type_of.insert(key.into(), Arc::new(f));
        self
    }
    /// Filter fields before validation and introspection.
    pub fn visible(mut self, f: impl Fn(&str, &str) -> bool + Send + Sync + 'static) -> Self {
        self.visible = Some(Arc::new(f));
        self
    }
    /// Load a named definition into the application registry.
    pub fn load_type(
        self,
        name: &str,
        load: impl FnOnce(&str) -> Result<String, String>,
    ) -> Result<Self, String> {
        Ok(self.sdl(&load(name)?))
    }
    /// Customize a field's complexity.
    pub fn field_complexity(
        mut self,
        key: &str,
        f: impl Fn(usize, &Value) -> usize + Send + Sync + 'static,
    ) -> Self {
        self.hooks.complexity.insert(key.into(), Arc::new(f));
        self
    }
    /// Report internal errors to the application.
    pub fn report(mut self, f: impl Fn(&[Value], &str) + Send + Sync + 'static) -> Self {
        self.hooks.report = Some(Arc::new(f));
        self
    }
    /// Customize one public error.
    pub fn error_formatter(mut self, f: impl Fn(Value) -> Value + Send + Sync + 'static) -> Self {
        self.hooks.format = Some(Arc::new(f));
        self
    }
    /// Customize the response error list.
    pub fn errors_handler(mut self, f: impl Fn(Value) -> Value + Send + Sync + 'static) -> Self {
        self.hooks.handler = Some(Arc::new(f));
        self
    }
    /// Reject extra variables as in UnusedVariablesMiddleware.
    pub fn reject_unused(mut self, enabled: bool) -> Self {
        self.hooks.reject_unused = enabled;
        self
    }
    /// Validate all types and references.
    pub fn build(self) -> Result<Schema, String> {
        let parsed = types::Schema::from_sdl(&self.source)?;
        self.from_schema(parsed)
    }
    /// Attach resolvers to a schema built from definitions.
    pub fn from_schema(mut self, mut parsed: types::Schema) -> Result<Schema, String> {
        if let Some(visible) = self.visible {
            let mut defs = parsed.definitions;
            for d in &mut defs {
                if matches!(d.value.as_str(), "type" | "interface") {
                    let name = d.name().to_owned();
                    d.children
                        .retain(|f| f.role != "fields" || visible(&name, f.name()))
                }
            }
            let mut filtered = types::Schema::build(defs, vec![])?;
            filtered.scalars = parsed.scalars;
            parsed = filtered;
        }
        for key in self
            .resolvers
            .keys()
            .chain(self.promises.keys())
            .chain(self.hooks.policies.keys())
            .chain(self.hooks.complexity.keys())
        {
            if (self.resolvers.contains_key(key) || self.promises.contains_key(key))
                && key
                    .split_once('.')
                    .and_then(|(typ, _)| parsed.lookup(typ))
                    .is_some_and(|d| d.value == "interface")
            {
                return Err(format!("Resolver requires an object field: {key}"));
            }
            if key
                .split_once('.')
                .and_then(|(typ, k)| {
                    parsed
                        .lookup(typ)
                        .filter(|d| matches!(d.value.as_str(), "type" | "interface"))
                        .and_then(|d| d.find("fields", k))
                })
                .is_none()
            {
                return Err(format!("Unknown GraphQL field {key}"));
            }
        }
        for d in parsed.definitions.iter().filter(|d| d.value == "type") {
            for f in d.members("fields") {
                let mut policies = vec![];
                for interface in d.members("interfaces") {
                    if let Some(list) = self
                        .hooks
                        .policies
                        .get(&format!("{}.{}", interface.name(), f.name()))
                    {
                        policies.extend(list.iter().cloned())
                    }
                }
                if !policies.is_empty() {
                    let key = format!("{}.{}", d.name(), f.name());
                    policies.extend(self.hooks.policies.remove(&key).unwrap_or_default());
                    self.hooks.policies.insert(key, policies);
                }
            }
        }
        parsed.scalars.extend(self.scalar_types);
        for (k, v) in self.literals {
            parsed.scalars.insert(k, Arc::new(values::Checked(v)));
        }
        Ok(Schema {
            hooks: self.hooks,
            execution_budget: 1_000_000,
            introspection_budget: 2_000_000,
            parsed,
            resolvers: self.resolvers,
            scalars: self.scalars,
            promises: self.promises,
            middleware: self.middleware,
            depth: 13,
            complexity: 500,
            introspection: true,
            debug: false,
        })
    }
}
/// A pending resolver, polled after siblings register their work.
pub type Promise = Box<dyn FnOnce() -> Result<Value, Error> + Send>;
type DeferredResolver = Arc<dyn for<'a> Fn(Field<'a>) -> Task<'a, Result<AsyncPromise, Error>> + Send + Sync>;
fn failure(msg: &str) -> Value {
    json!({"errors":[{"message":msg}]})
}

impl Schema {
    /// BuildSchema::build from trusted SDL.
    pub fn new(sdl: &str) -> Result<Self, String> {
        Builder::default().sdl(sdl).build()
    }
    /// Print type definitions in SDL.
    pub fn sdl(&self) -> String {
        self.parsed.print(Default::default())
    }
    /// Set QueryDepth and QueryComplexity within the server ceilings.
    pub fn limits(mut self, depth: usize, complexity: usize) -> Result<Self, String> {
        if !(1..=32).contains(&depth) || !(1..=1000).contains(&complexity) {
            return Err("Expected depth 1..32 and complexity 1..1000".into());
        }
        self.depth = depth;
        self.complexity = complexity;
        Ok(self)
    }
    /// Set a positive per-operation execution budget.
    pub fn execution_budget(mut self, n: usize) -> Result<Self, String> {
        if n == 0 {
            return Err("execution_budget must be positive".into());
        }
        self.execution_budget = n;
        Ok(self)
    }
    /// Set a separate work allowance for introspection.
    pub fn introspection_budget(mut self, n: usize) -> Result<Self, String> {
        if n == 0 {
            return Err("introspection_budget must be positive".into());
        }
        self.introspection_budget = n;
        Ok(self)
    }
    /// Allow __type and __schema. The Laravel adapter turns them off by default.
    pub fn introspection(mut self, enabled: bool) -> Self {
        self.introspection = enabled;
        self
    }
    /// Expose private resolver diagnostics locally.
    pub fn debug(mut self, enabled: bool) -> Self {
        self.debug = enabled;
        self
    }
    /// Execute one GraphQL request and return the JSON response.
    pub fn execute(&self, request: Request) -> Value {
        futures::executor::block_on(self.execute_async(request))
    }
    /// Execute in the caller's runtime. Dropping this future drops pending resolvers.
    pub async fn execute_async(&self, request: Request) -> Value {
        AssertUnwindSafe(async {
            let mut out = self.run(request).await;
            if let Some(errors) = out.get_mut("errors") {
                if let Some(format) = &self.hooks.format
                    && let Some(list) = errors.as_array_mut()
                {
                    for err in list {
                        *err = format(err.take())
                    }
                }
                if let Some(handler) = &self.hooks.handler {
                    *errors = handler(errors.take())
                }
            }
            out
        })
        .catch_unwind()
        .await
        .unwrap_or_else(|_| {
            self.log(&[], INTERNAL);
            failure(INTERNAL)
        })
    }
    fn log(&self, path: &[Value], message: &str) {
        if let Some(report) = &self.hooks.report {
            report(path, message)
        } else {
            tracing::error!(?path, error = message, "graphql.resolve")
        }
    }
    async fn run(&self, r: Request) -> Value {
        if r.query.len() > 65536 || r.variables.to_string().len() > 65536 {
            return failure(LIMIT);
        }

        if !r.variables.is_object() && !r.variables.is_null() {
            return failure("Variables must be an object.");
        }
        let doc = match language::parse(
            &r.query,
            language::Options {
                recursion_limit: 48,
                max_tokens: 4096,
                ..Default::default()
            },
        ) {
            Ok(doc) => doc,
            Err(e) => {
                return json!({"errors":[{"message":e.message,"locations":[{"line":e.line,"column":e.column}]}]});
            }
        };
        Execution::new(self, &r, &doc).run(&doc).await
    }
}

/// Field names selected beneath a resolver, merged across aliases.
#[derive(Default, Debug)]
pub struct QueryPlan {
    /// Fields and fragments visited before merging response keys.
    pub visits: usize,
    /// Child selections by field name.
    pub children: std::collections::BTreeMap<String, QueryPlan>,
    owners: std::collections::BTreeSet<String>,
}
impl QueryPlan {
    /// All referenced parent types.
    pub fn referenced_types(&self) -> std::collections::BTreeSet<&str> {
        let mut out: std::collections::BTreeSet<_> = self.owners.iter().map(String::as_str).collect();
        for child in self.children.values() {
            out.extend(child.referenced_types())
        }
        out
    }
    /// Whether any field is selected on a given parent.
    pub fn has_type(&self, typ: &str) -> bool {
        self.owners.contains(typ) || self.children.values().any(|child| child.has_type(typ))
    }
    /// All selected field names.
    pub fn referenced_fields(&self) -> std::collections::BTreeSet<&str> {
        let mut out = std::collections::BTreeSet::new();
        for (k, v) in &self.children {
            out.insert(k.as_str());
            out.extend(v.referenced_fields())
        }
        out
    }
    /// Whether a field occurs at any depth.
    pub fn has_field(&self, name: &str) -> bool {
        self.children.contains_key(name) || self.children.values().any(|child| child.has_field(name))
    }
    /// Names selected on the supplied type.
    pub fn sub_fields(&self, typ: &str) -> std::collections::BTreeSet<&str> {
        let mut out = std::collections::BTreeSet::new();
        for (k, v) in &self.children {
            if v.owners.contains(typ) {
                out.insert(k.as_str());
            }
            out.extend(v.sub_fields(typ))
        }
        out
    }
    /// Look up a nested field path.
    pub fn has(&self, path: &[&str]) -> bool {
        path.iter().try_fold(self, |p, k| p.children.get(*k)).is_some()
    }
    fn fields(&self, depth: usize) -> Value {
        Value::Object(
            self.children
                .iter()
                .map(|(k, sub)| {
                    (
                        k.clone(),
                        if depth == 0 || sub.children.is_empty() {
                            Value::Bool(true)
                        } else {
                            sub.fields(depth - 1)
                        },
                    )
                })
                .collect(),
        )
    }
}
