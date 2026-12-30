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
    fn run(&self, mut req: Request, read_only: bool) -> Value {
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
            let Some(text) = store.get(key) else {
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
        let result = self.schema.execute(req);
        if result.get("errors").is_none()
            && let Some((store, hash, text)) = register
        {
            store.put(&hash, &text)
        }
        result
    }
    /// Handle raw URL parameters for GET, or the request body for POST.
    pub fn handle(&self, method: &str, content_type: &str, data: &[u8]) -> Value {
        if data.len() > 262144 {
            return failure(LIMIT);
        }
        let invalid = || failure("Invalid GraphQL request.");
        let media = content_type.split(';').next().unwrap_or("").trim();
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
            return self.run(req, method == "GET");
        }
        if method != "POST" {
            return invalid();
        }
        if media == "application/graphql" {
            return match std::str::from_utf8(data) {
                Ok(text) => self.run(Request::new(text), false),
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
                if values.is_empty() || values.len() > 10 {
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
                Value::Array(requests.into_iter().map(|req| self.run(req, false)).collect())
            }
            Value::Object(_) => match serde_json::from_value(value) {
                Ok(req) => self.run(req, false),
                Err(_) => invalid(),
            },
            _ => invalid(),
        }
    }
}
