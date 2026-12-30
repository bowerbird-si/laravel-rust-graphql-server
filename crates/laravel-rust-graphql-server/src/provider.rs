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
/// Policy and resolver for one field, query or mutation.
#[derive(Default, Clone)]
pub struct FieldConfig {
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
    /// Apply privacy, authorization, validation and aliases in Rebing order.
    pub fn run(&self, mut field: Field<'_>) -> Result<Value, Error> {
        if self.privacy.as_ref().is_some_and(|check| !check(&field)) {
            return Ok(Value::Null);
        }
        authorize(self.authorize.as_ref().is_none_or(|check| check(&field)))?;
        let mut issues = BTreeMap::<String, Vec<String>>::new();
        for rule in &self.rules {
            for (key, list) in rule(&field.arguments) {
                if !list.is_empty() {
                    let messages = self.messages.get(&key).map(|s| vec![s.clone()]).unwrap_or(list);
                    issues.entry(key).or_default().extend(messages)
                }
            }
        }
        if !issues.is_empty() {
            validate(json!(issues))?
        }
        if !self.aliases.is_empty() {
            field.arguments = alias_arguments(field.arguments, &self.aliases)
        }
        if let Some(resolve) = &self.resolve {
            return resolve(field);
        }
        Ok(field.parent[self.alias.as_deref().unwrap_or(field.name)].clone())
    }
}
/// Execution handler for one HTTP operation or batch.
pub type Handler = Arc<dyn Fn(&HttpRequest) -> Value + Send + Sync>;
/// Wrap the request handler, for example to trace an operation.
pub type Middleware = Arc<dyn Fn(Handler) -> Handler + Send + Sync>;
/// Configure a named route with native Laravel middleware.
pub type ConfigureRoute = Arc<dyn Fn(&mut Route) + Send + Sync>;
/// Runtime bindings supplied separately from serializable settings.
#[derive(Default)]
pub struct Bindings {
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
                bindings.fields.insert(format!("{root}.{k}"), f);
            }
            builder = builder.sdl(&format!("type {root} {{ {} }}", defs.join("\n")));
        }
        let trace = bindings.tracing;
        for (k, f) in std::mem::take(&mut bindings.fields) {
            builder = builder.resolve(&k, move |field| {
                let _span = trace.then(|| {
                    tracing::info_span!("graphql.resolve", object = field.object_type, field = field.name)
                        .entered()
                });
                f.run(field)
            });
        }
        let schema = builder
            .build()?
            .limits(c.query_max_depth, c.query_max_complexity)
            .introspection(c.introspection);
        let mut server = Server::new(schema).batch(c.batch).rebing();
        if let Some(store) = &bindings.store {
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
            let mut handler: Handler = Arc::new(move |req| {
                let data = if req.method() == Method::GET {
                    req.uri().query().unwrap_or_default().as_bytes()
                } else {
                    req.content().map(|b| b.as_ref()).unwrap_or_default()
                };
                server.handle(
                    req.method().as_str(),
                    req.header("content-type").unwrap_or(""),
                    data,
                )
            });
            for mw in entry.bindings.execution.iter().rev() {
                handler = mw(handler)
            }
            for path in paths {
                let run = handler.clone();
                let key = name.clone();
                let trace = entry.bindings.tracing;
                let route = router.on(&methods, &path, move |req: HttpRequest| {
                    let run = run.clone();
                    let key = key.clone();
                    async move {
                        let _span =
                            trace.then(|| tracing::info_span!("graphql.execute", schema = key).entered());
                        let value = run(&req);
                        let status = if value.get("message").is_some() {
                            laravel::http::StatusCode::BAD_REQUEST
                        } else {
                            laravel::http::StatusCode::OK
                        };
                        (status, Json(value))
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
