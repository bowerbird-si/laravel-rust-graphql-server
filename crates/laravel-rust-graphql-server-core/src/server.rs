use super::{LIMIT, Request, Schema, Value, failure, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;

/// Application cache for persisted queries. Scope it to the schema.
pub trait Store: Send + Sync {
    /// Look up an existing document.
    fn get(&self, hash: &str) -> Option<String>;
    /// Store a verified document with application-defined expiry.
    fn put(&self, hash: &str, query: &str);
}

/// StandardServer for one schema. Batching and persistence start disabled.
pub struct Server {
    max_batch_size: usize,
    query_id_prefix: Option<String>,
    schema: Schema,
    batch: bool,
    rebing: bool,
    store: Option<Arc<dyn Store>>,
    root: Value,
}
fn apq(message: &str, code: &str) -> Value {
    json!({"errors":[{"message":message,"extensions":{"code":code,"category":"apq"}}]})
}
impl Server {
    /// Serve a validated schema.
    pub fn new(schema: Schema) -> Self {
        Self {
            schema,
            max_batch_size: 10,
            query_id_prefix: None,
            batch: false,
            rebing: false,
            store: None,
            root: Value::Null,
        }
    }
    /// Use the Laravel batch error format.
    pub fn rebing(mut self) -> Self {
        self.rebing = true;
        self
    }
    /// Execute a programmatic request.
    pub fn execute(&self, request: Request) -> Value {
        self.schema.execute(request)
    }
    /// Execute a programmatic request on the current runtime.
    pub async fn execute_async(&self, request: Request) -> Value {
        self.schema.execute_async(request).await
    }
    /// Enable batches of at most ten operations.
    pub fn batch(mut self, enabled: bool) -> Self {
        self.batch = enabled;
        self
    }
    /// Configure automatic persisted queries.
    pub fn persisted(mut self, store: Arc<dyn Store>) -> Self {
        self.store = Some(store);
        self
    }
    /// Supply server-side root fields.
    pub fn root(mut self, root: Value) -> Self {
        self.root = root;
        self
    }
    /// Allow prefixed named documents independently of automatic hash lookup.
    pub fn query_ids(mut self, prefix: String) -> Result<Self, String> {
        if prefix.is_empty() {
            return Err("Expected nonempty query ID prefix".into());
        }
        self.query_id_prefix = Some(prefix);
        Ok(self)
    }
    /// Configure the maximum operations per batch.
    pub fn max_batch_size(mut self, size: usize) -> Result<Self, String> {
        if !(1..=10).contains(&size) {
            return Err("Expected max_batch_size in 1..10".into());
        }
        self.max_batch_size = size;
        Ok(self)
    }
    /// Execute an already decoded HTTP POST, including persisted operation handling.
    pub async fn post_operation(&self, mut req: Request) -> Value {
        let context = req.context.take();
        self.run(req, false, context).await
    }
    async fn run(
        &self,
        mut req: Request,
        read_only: bool,
        context: Option<Arc<dyn std::any::Any + Send + Sync>>,
    ) -> Value {
        req.context = context;
        req.read_only = read_only;
        req.http = true;
        req.root = self.root.clone();
        let mut register = None;
        if let Some(key) = req.query_id.as_deref() {
            let Some(store) = &self.store else {
                return failure("Persisted queries are not supported by this server");
            };
            if !req.query.is_empty() {
                return failure("Only one of query and queryId may be provided.");
            }
            let Some(prefix) = &self.query_id_prefix else {
                return failure("Persisted queries are not supported by this server");
            };
            let Some(text) = store.get(&format!("{prefix}{key}")) else {
                return failure("PersistedQueryNotFound");
            };
            req.query = text;
        }
        if let Some(ext) = req.extensions.get("persistedQuery") {
            let Some(store) = &self.store else {
                return apq("PersistedQueryNotSupported", "PERSISTED_QUERY_NOT_SUPPORTED");
            };
            let hash = ext["sha256Hash"].as_str().unwrap_or("");
            if hash.len() != 64 {
                return apq("provided sha does not match query", "INTERNAL_SERVER_ERROR");
            }
            if !req.query.is_empty() {
                register = Some((store, hash.to_owned(), req.query.clone()))
            }
            if req.query.is_empty() {
                let Some(text) = store.get(hash) else {
                    return apq("PersistedQueryNotFound", "PERSISTED_QUERY_NOT_FOUND");
                };
                req.query = text;
            }
            if req.query.len() > 65536 || format!("{:x}", Sha256::digest(req.query.as_bytes())) != hash {
                return apq("provided sha does not match query", "INTERNAL_SERVER_ERROR");
            }
        }
        if req.query.is_empty() {
            return failure(
                r#"GraphQL Request must include at least one of those two parameters: "query" or "queryId""#,
            );
        }
        let result = self.schema.execute_async(req).await;
        if result.get("errors").is_none()
            && let Some((store, hash, text)) = register
        {
            store.put(&hash, &text)
        }
        result
    }
    /// Handle raw URL parameters for GET, or the request body for POST.
    pub fn handle(&self, method: &str, content_type: &str, data: &[u8]) -> Value {
        futures::executor::block_on(self.handle_async(method, content_type, data, None))
    }
    /// Execute HTTP operations in the caller's runtime with shared request state.
    pub async fn handle_async(
        &self,
        method: &str,
        content_type: &str,
        data: &[u8],
        context: Option<Arc<dyn std::any::Any + Send + Sync>>,
    ) -> Value {
        if data.len() > 262144 {
            return failure(LIMIT);
        }
        let invalid = || failure("Invalid GraphQL request.");
        let parsed = content_type.parse::<mime::Mime>().ok();
        let media = parsed.as_ref().map_or(content_type, mime::Mime::essence_str);
        if method == "GET" || method == "POST" && media == "application/x-www-form-urlencoded" {
            let mut req = Request::default();
            for (key, value) in form_urlencoded::parse(data) {
                match key.as_ref() {
                    "query" => req.query = value.into_owned(),
                    "queryId" | "documentId" | "id" => req.query_id = Some(value.into_owned()),
                    "operationName" => req.operation_name = Some(value.into_owned()),
                    "variables" | "extensions" => {
                        let Ok(parsed) = serde_json::from_str(&value) else {
                            return invalid();
                        };
                        if key == "variables" {
                            req.variables = parsed
                        } else {
                            req.extensions = parsed
                        }
                    }
                    _ => {}
                }
            }
            return self.run(req, method == "GET", context).await;
        }
        if method != "POST" {
            return invalid();
        }
        if media == "application/graphql" {
            return match std::str::from_utf8(data) {
                Ok(text) => self.run(Request::new(text), false, context).await,
                Err(_) => invalid(),
            };
        }
        if media != "application/json" {
            if self.rebing {
                return json!({"message":format!("Could not decode request with content type: {media:?}.")});
            }
            if media.is_empty() {
                return failure(r#"Missing "Content-Type" header"#);
            }
            return failure(&format!("Unexpected content type: {media:?}"));
        }
        let Ok(value) = serde_json::from_slice::<Value>(data) else {
            return invalid();
        };
        match value {
            Value::Array(values) => {
                if values.is_empty() || values.len() > self.max_batch_size {
                    return invalid();
                }
                if !self.batch {
                    return Value::Array(vec![
                        failure(if self.rebing {
                            "Batch request received but batching is not supported"
                        } else {
                            "Batched queries are not supported by this server"
                        });
                        values.len()
                    ]);
                }
                let Ok(requests) = values
                    .into_iter()
                    .map(serde_json::from_value::<Request>)
                    .collect::<Result<Vec<_>, _>>()
                else {
                    return invalid();
                };
                let mut results = vec![];
                let budget = Arc::new(crate::execute::Budget::new(&self.schema));
                for mut req in requests {
                    req.batch = Some(budget.clone());
                    results.push(self.run(req, false, context.clone()).await)
                }
                Value::Array(results)
            }
            Value::Object(_) => match serde_json::from_value(value) {
                Ok(req) => self.run(req, false, context).await,
                Err(_) => invalid(),
            },
            _ => invalid(),
        }
    }
}
