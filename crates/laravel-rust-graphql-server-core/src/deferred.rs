//! Request-local batching for related rows.
use crate::Error;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::OnceLock,
};

type Rows = HashMap<String, Value>;
type Fetch = Box<dyn Fn(&[String]) -> Result<Rows, Error> + Send + Sync>;

/// A request-local lookup. Supply the related IDs when constructing the request
/// context. The first call to [Deferred::get] fetches all rows together.
pub struct Deferred {
    ids: Vec<String>,
    keys: HashSet<String>,
    fetch: Fetch,
    result: OnceLock<Result<Rows, Error>>,
}
impl Deferred {
    /// Deduplicate IDs in first-seen order. Include authorization in the fetch callback.
    pub fn new(
        ids: impl IntoIterator<Item = String>,
        fetch: impl Fn(&[String]) -> Result<HashMap<String, Value>, Error> + Send + Sync + 'static,
    ) -> Self {
        let mut keys = HashSet::new();
        let ids = ids.into_iter().filter(|id| keys.insert(id.clone())).collect();
        Self {
            ids,
            keys,
            fetch: Box::new(fetch),
            result: OnceLock::new(),
        }
    }
    /// Read one row. Missing or unregistered IDs return null.
    pub fn get(&self, key: &str) -> Result<Value, Error> {
        if !self.keys.contains(key) {
            return Ok(Value::Null);
        }
        match self.result.get_or_init(|| (self.fetch)(&self.ids)) {
            Ok(rows) => Ok(rows.get(key).cloned().unwrap_or(Value::Null)),
            Err(err) => Err(err.clone()),
        }
    }
}
