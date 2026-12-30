# Getting started

Run a query against a schema in memory, then register the same schema with the Laravel router.

Use Rust 1.99 or later and Laravel 0.7. Install the package in your application.

```toml
[dependencies]
serde_json = "1"
laravel-rust-graphql-server = { git = "https://github.com/bowerbird-si/laravel-rust-graphql-server" }
```

```rust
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
```

The example checks the greeting field. Call `route(router, "default", schema)` in your Laravel routes function. It registers POST at `/graphql`.
Send a JSON body with the query below and set the content type to `application/json`.

```json
{"query":"{ greeting }"}
```

Read the [cookbook](cookbook.md) to add another schema or return a field error.
