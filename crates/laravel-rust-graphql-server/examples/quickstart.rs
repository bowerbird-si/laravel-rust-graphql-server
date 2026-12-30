//! Quick start.
use laravel_rust_graphql_server::{Builder, Request};
use serde_json::json;
fn main() -> Result<(), String> {
    let schema = Builder::default()
        .object("Query", &["greeting: String!"])
        .resolve("Query.greeting", |_| Ok(json!("Hello")))
        .build()
        .map_err(|error| error.to_string())?;
    assert_eq!(
        schema.execute(Request::new("{ greeting }")),
        json!({"data":{"greeting":"Hello"}})
    );
    Ok(())
}
