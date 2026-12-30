//! Schema registry and field policies for a Laravel application.
use super::*;
use laravel::{http::Method, routing::Route};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};

/// Public settings, without application callbacks.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Route prefix shared by the schemas.
    pub prefix: String,
    /// Schema exposed at the route prefix.
    pub default_schema: String,
    /// Reusable type definitions indexed by name.
    pub types: BTreeMap<String, String>,
    /// Per-schema settings.
    pub schemas: BTreeMap<String, SchemaConfig>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            prefix: "graphql".into(),
            default_schema: "default".into(),
            types: BTreeMap::new(),
            schemas: BTreeMap::new(),
        }
    }
}
impl Config {
    /// Publish a starter configuration once.
    pub fn publish(path: impl AsRef<Path>) -> std::io::Result<()> {
        let mut config = Self::default();
        config.schemas.insert(
            "default".into(),
            SchemaConfig {
                sdl: "type Query { hello: String }".into(),
                ..Default::default()
            },
        );
        let file = fs::OpenOptions::new().create_new(true).write(true).open(path)?;
        serde_json::to_writer_pretty(file, &config).map_err(std::io::Error::other)
    }
    /// Load the application's JSON configuration.
    pub fn load(path: impl AsRef<Path>) -> std::io::Result<Self> {
        serde_json::from_slice(&fs::read(path)?).map_err(std::io::Error::other)
    }
}
/// Configuration for one named schema.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SchemaConfig {
    /// Additional definitions and operation roots.
    pub sdl: String,
    /// Registered types included in this schema.
    pub types: Vec<String>,
    /// HTTP methods, defaulting to POST.
    pub method: Vec<String>,
    /// Maximum operations in a batch.
    pub max_batch_size: usize,
    /// Per-operation work allowance.
    pub execution_budget: usize,
    /// Separate introspection allowance.
    pub introspection_budget: usize,
    /// Total uploaded bytes.
    pub max_upload_bytes: usize,
    /// File parts per request, from one to ten.
    pub max_upload_files: usize,
    /// Static response headers.
    pub headers: BTreeMap<String, String>,
    /// Pretty print the JSON response.
    pub pretty_json: bool,
    /// Reject cross-site form requests.
    pub csrf_guard: bool,
    /// Reject variables absent from the document.
    pub reject_unused_variables: bool,
    /// Named document lookup prefix. None disables queryId.
    pub query_id_prefix: Option<String>,
    /// Cache driver name passed to the store factory.
    pub apq_driver: Option<String>,
    /// Cache lifetime in seconds passed to the store factory.
    pub apq_ttl: Option<u64>,
    /// Enable batched operations.
    pub batch: bool,
    /// Allow schema inspection on this route.
    pub introspection: bool,
    /// Query depth limit.
    pub query_max_depth: usize,
    /// Query complexity limit.
    pub query_max_complexity: usize,
}
impl Default for SchemaConfig {
    fn default() -> Self {
        Self {
            sdl: String::new(),
            types: vec![],
            method: vec!["POST".into()],
            max_batch_size: 10,
            execution_budget: 1_000_000,
            introspection_budget: 2_000_000,
            max_upload_bytes: 2 << 20,
            max_upload_files: 10,
            headers: Default::default(),
            pretty_json: false,
            csrf_guard: false,
            reject_unused_variables: false,
            query_id_prefix: None,
            apq_driver: None,
            apq_ttl: None,
            batch: false,
            introspection: false,
            query_max_depth: 13,
            query_max_complexity: 500,
        }
    }
}
/// Transform input keys after validation. The wildcard matches a list element.
pub fn alias_arguments(args: Value, aliases: &BTreeMap<String, String>) -> Value {
    fn rename(value: Value, path: &str, aliases: &BTreeMap<String, String>) -> Value {
        match value {
            Value::Object(entries) => Value::Object(
                entries
                    .into_iter()
                    .map(|(key, item)| {
                        let full = format!("{path}{key}");
                        let dest = aliases.get(&full).cloned().unwrap_or(key);
                        (dest, rename(item, &format!("{full}."), aliases))
                    })
                    .collect(),
            ),
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|item| rename(item, &format!("{path}*."), aliases))
                    .collect(),
            ),
            other => other,
        }
    }
    rename(args, "", aliases)
}
/// Predicate for field access.
pub type Predicate = Arc<dyn Fn(&Field<'_>) -> bool + Send + Sync>;
/// A rule returns a map of argument paths to validation messages.
pub type Rule = Arc<dyn Fn(&Value) -> BTreeMap<String, Vec<String>> + Send + Sync>;
/// Application field resolver.
pub type Resolver = Arc<dyn Fn(Field<'_>) -> Result<Value, Error> + Send + Sync>;
/// Asynchronous application resolver.
pub type AsyncResolver = Arc<dyn for<'a> Fn(Field<'a>) -> Task<'a, Result<Value, Error>> + Send + Sync>;
/// Asynchronous privacy or authorization check.
pub type AsyncPredicate = Arc<dyn for<'a> Fn(&'a Field<'_>) -> Task<'a, Result<bool, Error>> + Send + Sync>;
/// Policy and resolver for one field, query or mutation.
#[derive(Default, Clone)]
pub struct FieldConfig {
    /// Authorization message override.
    pub authorization_message: Option<String>,
    /// Human-readable labels keyed by argument.
    pub validation_attributes: BTreeMap<String, String>,
    /// Laravel validation rules, including async rules.
    pub laravel_rules: Option<Arc<laravel::validation::Rules>>,
    /// Asynchronous policy.
    pub authorize_async: Option<AsyncPredicate>,
    /// Asynchronous privacy.
    pub privacy_async: Option<AsyncPredicate>,
    /// Asynchronous resolver.
    pub resolve_async: Option<AsyncResolver>,
    /// Argument list and return type, for example "(id: ID!): Book".
    pub signature: String,
    /// Parent property for implicit field lookup.
    pub alias: Option<String>,
    /// Input paths mapped to application keys.
    pub aliases: BTreeMap<String, String>,
    /// A false predicate resolves to null.
    pub privacy: Option<Predicate>,
    /// A false predicate returns an authorization error.
    pub authorize: Option<Predicate>,
    /// Validation before argument aliases.
    pub rules: Vec<Rule>,
    /// Optional custom messages by path.
    pub messages: BTreeMap<String, String>,
    /// Override default parent property lookup.
    pub resolve: Option<Resolver>,
}
impl FieldConfig {
    async fn check(&self, field: &Field<'_>) -> Result<bool, Error> {
        if self.privacy.as_ref().is_some_and(|check| !check(field))
            || if let Some(check) = &self.privacy_async {
                !check(field).await?
            } else {
                false
            }
        {
            return Ok(false);
        }
        if self.authorize.as_ref().is_some_and(|check| !check(field))
            || if let Some(check) = &self.authorize_async {
                !check(field).await?
            } else {
                false
            }
        {
            return Err(Error::Client(
                self.authorization_message
                    .clone()
                    .unwrap_or_else(|| "Unauthorized".into()),
                json!({"category":"authorization"}),
            ));
        }
        let mut issues = BTreeMap::<String, Vec<String>>::new();
        if let Some(rules) = &self.laravel_rules {
            use laravel::validation::ValidationError;
            if let Err(err) = rules
                .validate(
                    field
                        .arguments
                        .as_object()
                        .ok_or_else(|| Error::Internal("Expected arguments".into()))?,
                )
                .await
            {
                match err {
                    ValidationError::Failed(err) => return Err(Error::Internal(err.to_string())),
                    ValidationError::Invalid(errors) => {
                        issues.extend(errors.errors().iter().map(|(k, v)| (k.clone(), v.clone())))
                    }
                }
            }
        }
        for rule in &self.rules {
            for (key, list) in rule(&field.arguments) {
                if !list.is_empty() {
                    let messages = self.messages.get(&key).map(|s| vec![s.clone()]).unwrap_or(list);
                    issues.entry(key).or_default().extend(messages)
                }
            }
        }
        if !issues.is_empty() {
            for (k, list) in &mut issues {
                if let Some(msg) = self.messages.get(k) {
                    *list = vec![msg.clone()]
                }
                let label = self.validation_attributes.get(k).unwrap_or(k);
                for msg in list {
                    *msg = msg.replace(":attribute", label);
                    if label != k {
                        *msg = msg.replace(&format!("The {k} "), &format!("The {label} "))
                    }
                }
            }
            validate(json!(issues))?
        }
        Ok(true)
    }
    async fn resolve_field(&self, mut field: Field<'_>) -> Result<Value, Error> {
        if !self.aliases.is_empty() {
            field.arguments = alias_arguments(field.arguments, &self.aliases)
        }
        if let Some(resolve) = &self.resolve_async {
            return resolve(field).await;
        }
        if let Some(resolve) = &self.resolve {
            return resolve(field);
        }
        Ok(field.parent[self.alias.as_deref().unwrap_or(field.name)].clone())
    }
}
/// Execution handler for one HTTP operation or batch.
pub type Handler = Arc<dyn Fn(RequestContext) -> Task<'static, Value> + Send + Sync>;
/// State shared by middleware, policies and resolvers for one HTTP request.
#[derive(Clone)]
pub struct RequestContext {
    /// Laravel request, including the guard, route and headers.
    pub request: Arc<HttpRequest>,
    user: Option<Arc<dyn std::any::Any + Send + Sync>>,
}
impl RequestContext {
    /// Wrap an owned Laravel request.
    pub fn new(request: HttpRequest) -> Self {
        Self {
            request: Arc::new(request),
            user: None,
        }
    }
    /// Authenticated principal loaded by auth_user.
    pub fn user<U: 'static>(&self) -> Option<&U> {
        self.user.as_deref()?.downcast_ref()
    }
}
/// Attach the guard's current user before executing any operation.
pub fn auth_user<U: laravel::auth::Authenticatable>() -> Middleware {
    Arc::new(|next| {
        Arc::new(move |mut ctx| {
            let next = next.clone();
            Box::pin(async move {
                match ctx.request.user::<U>().await {
                    Ok(user) => ctx.user = user.map(|u| Arc::new(u) as Arc<dyn std::any::Any + Send + Sync>),
                    Err(err) => {
                        tracing::error!(error=%err,"graphql.auth");
                        return json!({"errors":[{"message":"Internal server error"}]});
                    }
                }
                next(ctx).await
            })
        })
    })
}
/// Create the schema's configured cache.
pub type StoreFactory =
    Arc<dyn Fn(Option<&str>, Option<u64>) -> Result<Arc<dyn Store>, String> + Send + Sync>;
/// Wrap the request handler, for example to trace an operation.
pub type Middleware = Arc<dyn Fn(Handler) -> Handler + Send + Sync>;
/// Configure a named route with native Laravel middleware.
pub type ConfigureRoute = Arc<dyn Fn(&mut Route) + Send + Sync>;
/// Runtime bindings supplied separately from serializable settings.
#[derive(Default)]
pub struct Bindings {
    /// Build a cache from the APQ settings.
    pub store_factory: Option<StoreFactory>,
    /// Query fields keyed by name.
    pub queries: BTreeMap<String, FieldConfig>,
    /// Mutation fields keyed by name.
    pub mutations: BTreeMap<String, FieldConfig>,
    /// Existing field resolvers keyed by Type.field.
    pub fields: BTreeMap<String, FieldConfig>,
    /// Application execution middleware.
    pub execution: Vec<Middleware>,
    /// Per-schema route customization.
    pub route: Option<ConfigureRoute>,
    /// Schema-specific persisted document storage.
    pub store: Option<Arc<dyn Store>>,
    /// Emit tracing spans through the application's subscriber.
    pub tracing: bool,
}
struct Entry {
    server: Arc<Server>,
    bindings: Bindings,
}
/// Application-local facade. Register schema bindings before installing routes.
pub struct GraphQL {
    config: Config,
    entries: BTreeMap<String, Entry>,
}
impl GraphQL {
    /// Prepare a registry from configuration.
    pub fn new(config: Config) -> Self {
        Self {
            config,
            entries: BTreeMap::new(),
        }
    }
    /// Add a reusable type definition.
    pub fn add_type(&mut self, name: &str, sdl: &str) {
        self.config.types.insert(name.into(), sdl.into());
    }
    /// Look up a registered type.
    pub fn get_type(&self, name: &str) -> Option<&str> {
        self.config.types.get(name).map(String::as_str)
    }
    /// Remove a type from future builds.
    pub fn clear_type(&mut self, name: &str) {
        self.config.types.remove(name);
    }
    /// Build or replace a named schema.
    pub fn add_schema(
        &mut self,
        name: &str,
        mut bindings: Bindings,
        mut builder: Builder,
    ) -> Result<(), String> {
        let c = self.config.schemas.entry(name.into()).or_default();
        builder = builder.sdl(&c.sdl);
        for key in &c.types {
            builder = builder.sdl(
                self.config
                    .types
                    .get(key)
                    .ok_or_else(|| format!("Unknown type {key}"))?,
            )
        }
        for (root, fields) in [
            ("Query", std::mem::take(&mut bindings.queries)),
            ("Mutation", std::mem::take(&mut bindings.mutations)),
        ] {
            if fields.is_empty() {
                continue;
            }
            let mut defs = vec![];
            for (k, f) in fields {
                defs.push(format!("{k}{}", f.signature));
                if bindings.fields.insert(format!("{root}.{k}"), f).is_some() {
                    return Err(format!("Duplicate binding {root}.{k}"));
                }
            }
            builder = builder.sdl(&format!("type {root} {{ {} }}", defs.join("\n")));
        }
        let trace = bindings.tracing;
        for (k, f) in std::mem::take(&mut bindings.fields) {
            let f = Arc::new(f);
            let policy = f.clone();
            builder = builder.policy_async(&k, move |field| {
                let policy = policy.clone();
                Box::pin(async move { policy.check(field).await })
            });
            if f.resolve.is_some() || f.resolve_async.is_some() || f.alias.is_some() || !f.aliases.is_empty()
            {
                builder = builder.resolve_async(&k, move |field| {
                    let f = f.clone();
                    Box::pin(async move {
                        use tracing::Instrument;
                        let span = if trace {
                            tracing::info_span!(
                                "graphql.resolve",
                                object = field.object_type,
                                field = field.name
                            )
                        } else {
                            tracing::Span::none()
                        };
                        f.resolve_field(field).instrument(span).await
                    })
                });
            }
        }
        if c.max_upload_bytes == 0 || !(1..=10).contains(&c.max_upload_files) {
            return Err("Expected positive max_upload_bytes and max_upload_files in 1..10".into());
        }
        let schema = builder
            .reject_unused(c.reject_unused_variables)
            .build()?
            .limits(c.query_max_depth, c.query_max_complexity)?
            .execution_budget(c.execution_budget)?
            .introspection_budget(c.introspection_budget)?
            .introspection(c.introspection);
        let mut server = Server::new(schema)
            .batch(c.batch)
            .max_batch_size(c.max_batch_size)?
            .rebing();
        if let Some(prefix) = &c.query_id_prefix {
            server = server.query_ids(prefix.clone())?
        }
        if c.apq_ttl == Some(0) {
            return Err("Expected positive apq_ttl".into());
        }
        if let Some(factory) = &bindings.store_factory {
            server = server.persisted(factory(c.apq_driver.as_deref(), c.apq_ttl)?)
        } else if c.apq_driver.is_some() || c.apq_ttl.is_some() {
            return Err("Configure store_factory for APQ settings".into());
        } else if let Some(store) = &bindings.store {
            server = server.persisted(store.clone())
        }
        self.entries.insert(
            name.into(),
            Entry {
                server: Arc::new(server),
                bindings,
            },
        );
        Ok(())
    }
    /// Remove a cached schema.
    pub fn clear_schema(&mut self, name: &str) {
        self.entries.remove(name);
    }
    /// Resolve a schema or the configured default.
    pub fn schema(&self, name: &str) -> Option<&Server> {
        self.entries
            .get(if name.is_empty() {
                self.config.default_schema.as_str()
            } else {
                name
            })
            .map(|e| e.server.as_ref())
    }
    /// Execute without HTTP.
    pub fn query(&self, name: &str, request: Request) -> Option<Value> {
        self.schema(name).map(|s| s.execute(request))
    }
    /// Execute a named schema on the current runtime.
    pub async fn query_async(&self, name: &str, request: Request) -> Option<Value> {
        Some(self.schema(name)?.execute_async(request).await)
    }
    /// Register named schemas and the default route.
    pub fn register(&mut self, router: &mut Router) -> Result<(), String> {
        for name in self.config.schemas.keys().cloned().collect::<Vec<_>>() {
            if !self.entries.contains_key(&name) {
                self.add_schema(&name, Bindings::default(), Builder::default())?
            }
        }
        for (name, entry) in &self.entries {
            let c = &self.config.schemas[name];
            let methods = c
                .method
                .iter()
                .map(|m| match m.as_str() {
                    "POST" => Ok(Method::POST),
                    "GET" => Ok(Method::GET),
                    _ => Err(format!("Invalid GraphQL method {m}")),
                })
                .collect::<Result<Vec<_>, _>>()?;
            if methods.is_empty() {
                return Err("Expected at least one route method".into());
            }
            let prefix = format!("/{}", self.config.prefix.trim_matches('/'));
            let mut paths = vec![format!("{prefix}/{name}")];
            if *name == self.config.default_schema {
                paths.push(prefix)
            }
            let server = entry.server.clone();
            let guard = c.csrf_guard;
            let bytes = c.max_upload_bytes;
            let count = c.max_upload_files;
            let mut handler: Handler = Arc::new(move |context| {
                let server = server.clone();
                Box::pin(async move {
                    if guard && let Some(message) = csrf_guard(&context.request) {
                        return json!({"message":message});
                    }
                    serve(&server, context, bytes, count).await
                })
            });
            for mw in entry.bindings.execution.iter().rev() {
                handler = mw(handler)
            }
            for path in paths {
                let run = handler.clone();
                let key = name.clone();
                let trace = entry.bindings.tracing;
                let headers = c.headers.clone();
                let pretty = c.pretty_json;
                let route = router.on(&methods, &path, move |req: HttpRequest| {
                    let run = run.clone();
                    let key = key.clone();
                    let headers = headers.clone();
                    async move {
                        use tracing::Instrument;
                        let span = if trace {
                            tracing::info_span!("graphql.execute", schema = key)
                        } else {
                            tracing::Span::none()
                        };
                        let value = run(RequestContext::new(req)).instrument(span).await;
                        let status = if value.get("message").is_some() {
                            laravel::http::StatusCode::BAD_REQUEST
                        } else {
                            laravel::http::StatusCode::OK
                        };
                        let response = if pretty {
                            laravel::http::Response::new(
                                serde_json::to_string_pretty(&value).unwrap_or_default(),
                            )
                            .with_header("content-type", "application/json")
                        } else {
                            laravel::http::Response::new(Json(value))
                        };
                        response.with_status(status).with_headers(headers)
                    }
                });
                if let Some(configure) = &entry.bindings.route {
                    configure(route)
                }
            }
        }
        Ok(())
    }
}

/// Scaffold a Rust module. The caller adds it to the application's module tree.
pub fn make(
    dir: impl AsRef<Path>,
    command: &str,
    name: &str,
    one_of: bool,
) -> std::io::Result<std::path::PathBuf> {
    use std::io::{Error as IoError, ErrorKind, Write};
    let invalid = || IoError::new(ErrorKind::InvalidInput, "Invalid GraphQL declaration");
    if !name.starts_with(|c: char| c.is_ascii_alphabetic())
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(invalid());
    }
    let kind = command.strip_prefix("make:graphql:").unwrap_or(command);
    if one_of && kind != "input" {
        return Err(invalid());
    }
    let declaration = match kind {
        "enum" => format!("enum {name} {{ ACTIVE INACTIVE }}"),
        "type" | "interface" => format!("{kind} {name} {{ id: ID! }}"),
        "input" => format!(
            "input {name}{} {{ id: ID label: String }}",
            if one_of { " @oneOf" } else { "" }
        ),
        "scalar" => format!("scalar {name}"),
        "union" => format!("union {name} = First | Second"),
        "field" | "query" | "mutation" => r#"use laravel_rust_graphql_server::provider::FieldConfig;
use std::sync::Arc;
pub fn field() -> FieldConfig {
    FieldConfig {
        signature: ": String".into(),
        resolve: Some(Arc::new(|_| Ok(Default::default()))),
        ..Default::default()
    }
}"#
        .into(),
        "middleware" => r#"use laravel_rust_graphql_server::{Error, Field};
pub fn check(_field: &Field<'_>) -> Result<(), Error> {
    Ok(())
}"#
        .into(),
        "executionMiddleware" => r#"use laravel_rust_graphql_server::provider::Handler;
use std::sync::Arc;
pub fn middleware(next: Handler) -> Handler {
    Arc::new(move |request| next(request))
}"#
        .into(),
        "schemaConfig" => r#"use laravel_rust_graphql_server::provider::SchemaConfig;
pub fn config() -> SchemaConfig {
    SchemaConfig { sdl: "type Query { hello: String }".into(), ..Default::default() }
}"#
        .into(),
        _ => return Err(invalid()),
    };
    let text = if declaration.starts_with("use ") {
        declaration
    } else {
        format!("pub const SDL: &str = {declaration:?};")
    };
    fs::create_dir_all(dir.as_ref())?;
    let path = dir.as_ref().join(format!("{}.rs", name.to_ascii_lowercase()));
    let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&path)?;
    writeln!(file, "//! {name} GraphQL {kind}.\n{text}")?;
    Ok(path)
}

pub(crate) async fn serve(server: &Server, context: RequestContext, bytes: usize, count: usize) -> Value {
    if context.request.method() == Method::POST
        && context
            .request
            .header("content-type")
            .and_then(|v| v.split(';').next())
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("multipart/form-data"))
    {
        return crate::multipart(server, context, bytes, count).await;
    }
    let req = &context.request;
    let data = if req.method() == Method::GET {
        req.uri().query().unwrap_or_default().as_bytes()
    } else {
        req.content().map(|b| b.as_ref()).unwrap_or_default()
    };
    server
        .handle_async(
            req.method().as_str(),
            req.header("content-type").unwrap_or(""),
            data,
            Some(Arc::new(context.clone())),
        )
        .await
}
/// Return the default Rebing CSRF rejection reason, if any.
pub fn csrf_guard(req: &HttpRequest) -> Option<&'static str> {
    if req.method() == Method::GET {
        return Some("GET requests are not allowed by CSRF guard");
    }
    match req
        .header("sec-fetch-site")
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "same-origin" | "same-site" => return None,
        "cross-site" | "none" => return Some("Cross-site requests are not allowed"),
        _ => {}
    }
    let media = req
        .header("content-type")
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if req.header("x-requested-with").is_some()
        || !matches!(
            media.as_str(),
            "" | "text/plain" | "application/x-www-form-urlencoded" | "multipart/form-data"
        )
    {
        return None;
    }
    Some(
        "Request lacks indicators that it was not forged (no Sec-Fetch-Site, no custom header, simple Content-Type)",
    )
}
