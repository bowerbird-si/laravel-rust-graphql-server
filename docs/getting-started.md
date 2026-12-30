# Getting started

Run a query against a schema in memory, then register the same schema with the Laravel router.

Use Rust 1.99 or later and Laravel 0.7. Install the package in your application.

```toml
[dependencies]
serde_json = "1"
laravel-rust-graphql-server = "0.1.0"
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

## Serve it on a route

`route` registers a schema on the Laravel router. The name `default` serves POST at `/graphql`.

```rust
use laravel::Application;
use laravel_rust_graphql_server::{Builder, route};
use serde_json::json;

fn application() -> Application {
    Application::configure()
        .with_routing(|routing, _| {
            routing.routes(|router| {
                let schema = Builder::default()
                    .object("Query", &["greeting(name: String = \"world\"): String!"])
                    .resolve("Query.greeting", |field| {
                        let name = field.arguments["name"].as_str().unwrap_or_default();
                        Ok(json!(format!("Hello, {name}")))
                    })
                    .build()
                    .expect("a valid schema");
                route(router, "default", schema);
            });
        })
        .create()
}
```

Send a JSON body with the content type `application/json`:

```json
{"query":"{ greeting(name: \"Ada\") }"}
```

The answer is `{"data":{"greeting":"Hello, Ada"}}`.

Read the [cookbook](cookbook.md) to add another schema or return a field error.
