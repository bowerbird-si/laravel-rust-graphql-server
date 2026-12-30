//! Schema construction and execution following webonyx/graphql-php 15.54.6 (MIT).
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod budget;
mod deferred;
/// GraphQL source tokens and syntax.
pub mod language;
/// Type definitions and input coercion.
pub mod types;
/// Validation of executable documents.
pub mod validation;
pub use deferred::Deferred;
mod diagnostics;
use diagnostics::diagnostics;
mod server;
use apollo_compiler::{
    ExecutableDocument, Schema as Parsed,
    ast::Type,
    parser::Parser,
    resolvers::{Execution, FieldError, ObjectValue, ResolveInfo, ResolvedValue},
    response::{JsonMap, JsonValue},
    validation::{DiagnosticList, Valid},
};
use serde::Deserialize;
use serde_json::{Value, json};
pub use server::{Server, Store};
use std::{
    cell::Cell,
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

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
    context: Option<Arc<dyn std::any::Any + Send + Sync>>,
}
impl Request {
    /// Supply trusted request-scoped state, such as a user or an uploaded file.
    pub fn context(mut self, state: impl std::any::Any + Send + Sync) -> Self {
        self.context = Some(Arc::new(state));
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
    /// Object containing the field.
    pub parent: &'a Value,
    /// Coerced arguments.
    pub arguments: Value,
    /// Field selections and schema information.
    pub info: &'a ResolveInfo<'a>,
    context: Option<&'a (dyn std::any::Any + Send + Sync)>,
}
impl Field<'_> {
    /// Read state supplied by Request::context.
    pub fn context<T: std::any::Any>(&self) -> Option<&T> {
        self.context?.downcast_ref::<T>()
    }
}

/// Application failure. The default response hides the cause.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Error {
    /// Private resolver error.
    Internal(String),
    /// Intentional public error with extensions.
    Client(String, Value),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Internal(_) => f.write_str(INTERNAL),
            Self::Client(msg, _) => f.write_str(msg),
        }
    }
}
impl std::error::Error for Error {}
/// GraphQL literal passed to a scalar validation callback.
pub use apollo_compiler::ast::Value as Literal;
type LiteralCheck = Arc<dyn Fn(&Literal) -> Result<(), String> + Send + Sync>;
type Scalar = Arc<dyn Fn(Value) -> Result<Value, Error> + Send + Sync>;
type Middleware = Arc<dyn Fn(&Field<'_>) -> Result<(), Error> + Send + Sync>;
type Resolver = Arc<dyn Fn(Field<'_>) -> Result<Value, Error> + Send + Sync>;
const INTERNAL: &str = "Internal server error";
const LIMIT: &str = "Request limit exceeded.";

/// A validated schema with resolvers keyed by `Type.field`.
pub struct Schema {
    parsed: Valid<Parsed>,
    resolvers: HashMap<String, Resolver>,
    scalars: HashMap<String, Scalar>,
    literals: HashMap<String, LiteralCheck>,
    middleware: Vec<Middleware>,
    depth: usize,
    complexity: usize,
    introspection: bool,
    debug: bool,
}

/// Code-first schema builder. Register objects with [Builder::object].
#[derive(Default)]
pub struct Builder {
    source: String,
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
        self.resolvers.insert(key.into(), Arc::new(f));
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
        self.middleware.push(Arc::new(check));
        self
    }
    /// Validate all types and references.
    pub fn build(self) -> Result<Schema, DiagnosticList> {
        let source = if self.source.contains("@oneOf") && !self.source.contains("directive @oneOf") {
            format!("directive @oneOf on INPUT_OBJECT\n{}", self.source)
        } else {
            self.source
        };
        let parsed = Parsed::parse_and_validate(source, "schema.graphql").map_err(|e| e.errors)?;
        Ok(Schema {
            parsed,
            resolvers: self.resolvers,
            scalars: self.scalars,
            literals: self.literals,
            middleware: self.middleware,
            depth: 13,
            complexity: 500,
            introspection: true,
            debug: false,
        })
    }
}

fn failure(msg: &str) -> Value {
    json!({"errors":[{"message":msg}]})
}

impl Schema {
    /// BuildSchema::build from trusted SDL.
    pub fn new(sdl: &str) -> Result<Self, DiagnosticList> {
        Builder::default().sdl(sdl).build()
    }
    /// Print type definitions in SDL.
    pub fn sdl(&self) -> String {
        self.parsed.to_string()
    }
    /// Set QueryDepth and QueryComplexity within the server ceilings.
    pub fn limits(mut self, depth: usize, complexity: usize) -> Self {
        self.depth = depth.clamp(1, 32);
        self.complexity = complexity.clamp(1, 1000);
        self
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
        catch_unwind(AssertUnwindSafe(|| self.run(request))).unwrap_or_else(|_| failure(INTERNAL))
    }
    fn run(&self, r: Request) -> Value {
        if r.query.len() > 65536 || r.variables.to_string().len() > 65536 {
            return failure(LIMIT);
        }
        let mut parser = Parser::new().recursion_limit(48).token_limit(4096);
        let doc = match parser.parse_executable(&self.parsed, r.query.clone(), "query.graphql") {
            Ok(d) => d,
            Err(e) => return diagnostics(self, &r.query, e.errors),
        };
        if let Err(e) = budget::check(self, &doc) {
            return e;
        }
        let doc = match doc.validate(&self.parsed) {
            Ok(d) => d,
            Err(e) => return diagnostics(self, &r.query, e.errors),
        };
        let operation = match doc.operations.get(r.operation_name.as_deref()) {
            Ok(op) => op,
            Err(_) => {
                return failure(&match r.operation_name {
                    Some(name) => format!("Unknown operation named \"{name}\"."),
                    None if doc.operations.iter().next().is_none() => "Must provide an operation.".into(),
                    None => "Must provide operation name if query contains multiple operations.".into(),
                });
            }
        };
        if r.read_only && operation.operation_type != apollo_compiler::ast::OperationType::Query {
            return failure("GET supports only query operation");
        }
        let vars: JsonMap = if r.variables.is_null() {
            JsonMap::new()
        } else {
            match serde_json::from_value(r.variables) {
                Ok(m) => m,
                Err(_) => return failure("Variables must be an object."),
            }
        };
        let remaining = Cell::new(10000);
        let errors = std::cell::RefCell::new(Vec::new());
        let root = Object {
            schema: self,
            context: r.context.as_deref(),
            name: operation.selection_set.ty.to_string(),
            value: r.root,
            remaining: &remaining,
            errors: &errors,
        };
        let result = Execution::new(&self.parsed, &doc)
            .operation(operation)
            .raw_variable_values(&vars)
            .enable_schema_introspection(self.introspection)
            .execute_sync(&root);
        let mut response = match result {
            Ok(res) => json!(res),
            Err(e) => return json!({"errors":[e.to_graphql_error(&doc.sources)]}),
        };
        if let Some(items) = response.get_mut("errors").and_then(Value::as_array_mut) {
            let stored = errors.borrow();
            for item in items {
                let index = item["message"]
                    .as_str()
                    .and_then(|s| s.strip_prefix("resolver error: resolver:"))
                    .and_then(|s| s.parse::<usize>().ok());
                if let Some(err) = index.and_then(|i| stored.get(i)) {
                    item["message"] = json!(err.to_string());
                    match err {
                        Error::Client(_, ext) if ext.as_object().is_some_and(|o| !o.is_empty()) => {
                            item["extensions"] = ext.clone()
                        }
                        Error::Internal(msg) if self.debug => {
                            item["extensions"] = json!({"debugMessage":msg})
                        }
                        _ => {}
                    }
                } else if !self.debug {
                    item["message"] = json!(INTERNAL);
                    if let Some(obj) = item.as_object_mut() {
                        obj.remove("extensions");
                    }
                }
            }
        }
        if response["data"].is_null()
            && let Some(o) = response.as_object_mut()
        {
            o.remove("data");
        }
        response
    }
}

struct Object<'a> {
    schema: &'a Schema,
    context: Option<&'a (dyn std::any::Any + Send + Sync)>,
    name: String,
    value: Value,
    remaining: &'a Cell<usize>,
    errors: &'a std::cell::RefCell<Vec<Error>>,
}
impl Object<'_> {
    fn record(&self, err: Error) -> FieldError {
        let mut errors = self.errors.borrow_mut();
        let message = format!("resolver:{}", errors.len());
        errors.push(err);
        FieldError { message }
    }
    fn charge(&self, n: usize) -> Result<(), FieldError> {
        self.remaining
            .set(self.remaining.get().checked_sub(n).ok_or_else(|| FieldError {
                message: LIMIT.into(),
            })?);
        Ok(())
    }
    fn complete<'a>(&'a self, ty: &Type, value: Value) -> Result<ResolvedValue<'a>, FieldError> {
        if value.is_null() {
            return Ok(ResolvedValue::null());
        }
        if ty.is_list() {
            let Value::Array(values) = value else {
                return Err(FieldError {
                    message: INTERNAL.into(),
                });
            };
            self.charge(values.len())?;
            let values = values
                .into_iter()
                .map(|v| self.complete(ty.item_type(), v))
                .collect::<Vec<_>>();
            return Ok(ResolvedValue::List(Box::new(values.into_iter())));
        }
        let name = ty.inner_named_type().as_str();
        if self.schema.parsed.types.get(name).is_some_and(|t| t.is_leaf()) {
            let value = match self.schema.scalars.get(name) {
                Some(f) => f(value).map_err(|e| self.record(e))?,
                None => value,
            };
            let value: JsonValue = serde_json::from_value(value).map_err(|_| FieldError {
                message: INTERNAL.into(),
            })?;
            return Ok(ResolvedValue::leaf(value));
        }
        let actual = value["__typename"].as_str().unwrap_or(name).to_owned();
        Ok(ResolvedValue::object(Object {
            schema: self.schema,
            context: self.context,
            name: actual,
            value,
            remaining: self.remaining,
            errors: self.errors,
        }))
    }
}
impl ObjectValue for Object<'_> {
    fn type_name(&self) -> &str {
        &self.name
    }
    fn resolve_field<'a>(&'a self, info: &'a ResolveInfo<'a>) -> Result<ResolvedValue<'a>, FieldError> {
        self.charge(1)?;
        let key = format!("{}.{}", self.name, info.field_name());
        let field = Field {
            parent: &self.value,
            context: self.context,
            arguments: json!(info.arguments()),
            info,
        };
        for check in &self.schema.middleware {
            check(&field).map_err(|e| self.record(e))?;
        }
        let value = match self.schema.resolvers.get(&key) {
            Some(resolve) => resolve(field).map_err(|e| self.record(e))?,
            None => self.value[info.field_name()].clone(),
        };
        self.complete(&info.field_definition().ty, value)
    }
}
