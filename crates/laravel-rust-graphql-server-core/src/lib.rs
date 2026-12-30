//! Schema construction and execution following webonyx/graphql-php 15.54.6 (MIT).
#![forbid(unsafe_code)]
#![deny(missing_docs)]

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
use language::Node;
use serde::Deserialize;
use serde_json::{Value, json};
pub use server::{Server, Store};
use std::{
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
    pub(crate) http: bool,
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
    /// Immediate selected fields after expanding fragments.
    pub selection: &'a [&'a Node],
    /// Name of the containing object.
    pub object_type: &'a str,
    /// Name of the requested field.
    pub name: &'a str,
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
pub type Literal = Node;
type LiteralCheck = Arc<dyn Fn(&Literal) -> Result<(), String> + Send + Sync>;
type Scalar = Arc<dyn Fn(Value) -> Result<Value, Error> + Send + Sync>;
type Middleware = Arc<dyn Fn(&Field<'_>) -> Result<(), Error> + Send + Sync>;
type Resolver = Arc<dyn Fn(Field<'_>) -> Result<Value, Error> + Send + Sync>;
const INTERNAL: &str = "Internal server error";
const LIMIT: &str = "Request limit exceeded.";

/// A validated schema with resolvers keyed by `Type.field`.
pub struct Schema {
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

    /// Register a request-local promise factory. Sibling queries schedule before completion.
    pub fn defer(
        mut self,
        key: &str,
        f: impl Fn(Field<'_>) -> Result<Promise, Error> + Send + Sync + 'static,
    ) -> Self {
        self.promises.insert(key.into(), Arc::new(f));
        self
    }
    /// Register all three input and output hooks of a custom scalar.
    pub fn scalar_type(mut self, name: &str, scalar: impl types::Scalar + 'static) -> Self {
        self.scalar_types.insert(name.into(), Arc::new(scalar));
        self
    }
    /// Validate all types and references.
    pub fn build(self) -> Result<Schema, String> {
        let parsed = types::Schema::from_sdl(&self.source)?;
        Ok(self.from_schema(parsed))
    }
    /// Attach resolvers to a schema built from definitions.
    pub fn from_schema(self, mut parsed: types::Schema) -> Schema {
        parsed.scalars.extend(self.scalar_types);
        for (k, v) in self.literals {
            parsed.scalars.insert(k, Arc::new(values::Checked(v)));
        }
        Schema {
            parsed,
            resolvers: self.resolvers,
            scalars: self.scalars,
            promises: self.promises,
            middleware: self.middleware,
            depth: 13,
            complexity: 500,
            introspection: true,
            debug: false,
        }
    }
}
/// A pending resolver, polled after siblings register their work.
pub type Promise = Box<dyn FnOnce() -> Result<Value, Error> + Send>;
type DeferredResolver = Arc<dyn Fn(Field<'_>) -> Result<Promise, Error> + Send + Sync>;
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
        Execution::new(self, &r, &doc).run(&doc)
    }
}
