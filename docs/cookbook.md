# Cookbook

Connect a resolver to a field, protect it with an authorization check and expose the schema through a named route.

## Bind a field

Use Builder::resolve with the key `Query.greeting`.
The [quick start](getting-started.md) shows the schema and the response. A field without
a resolver reads the matching key from its parent object. Aliases change the response key
and leave the resolver name unchanged.

## Check access before validation

Call `authorize` first and pass your validation message map to `validate`.
Authorization errors have category `authorization`. Validation errors include the field
messages in `extensions.validation`. Use a private resolver error for database failures.

## Add a second schema

Call `route(router, "default", schema)` in your Laravel routes function. It registers POST at `/graphql`. For a second schema, use the name `catalog` and send the request to
`/graphql/catalog`. Give each schema its own resolver registry and cache.

## Read a page

Declare the pagination types using `pagination`.
Return `data`, `total`, `per_page`, `current_page`, `from`, `to`, `last_page` and
`has_more_pages` from the resolver. Clamp page size before asking the database for rows.

## Send a batch

Enable `Server::batch` and POST a JSON array with up to ten requests.
The response array follows the input order. Authorize every operation individually.

## Choose database columns

Use `columns` inside the resolver. Pass the primary key and a static mapping such as
`&[("title", "book_title")]`. Pass the returned vector to the Laravel query builder's
`select` method. The application chooses the database driver. Aliases and fragment
names never become column names.

## Accept files

Register the schema in the web group when you use cookie sessions. The group
applies Laravel's CSRF checks. Supply your application's authenticated user type
and attach `auth_user::<User>()` to `Bindings.execution` for policies that read it.

```rust
use laravel::Application;
use laravel_rust_graphql_server::{Builder, Upload, Error, provider::*};
use serde_json::json;

fn application() -> Application {
    Application::configure().with_routing(|routing, _| {
        routing.web(|router| {
            let mut api = GraphQL::new(Config::default());
            let schema = Builder::default()
                .sdl("scalar Upload type Query{ok:Boolean} type Mutation{size(file:Upload!):Int}")
                .resolve("Mutation.size", |field| {
                    let file = field.context::<Upload>()
                        .and_then(|files| files.get(&field.arguments["file"]))
                        .ok_or_else(|| Error::Client("File required".into(), json!(null)))?;
                    Ok(json!(file.size()))
                });
            api.add_schema("default", Bindings::default(), schema).unwrap();
            api.register(router).unwrap();
        });
    }).create()
}
```

POST a multipart form to `/graphql` with the usual CSRF token header. Send
`operations` as `{"query":"mutation($x:Upload!){size(file:$x)}","variables":{"x":null}}`,
`map` as `{"0":["variables.x"]}` and the file as part `0`. Use a null placeholder
for every path, including `variables.files.0` and `variables.input.file`.
For a single file, `Upload.file` also gives you the first part. Save files before
the request and its file handles go out of scope. See [upload limits](security.md).

## Validate a custom scalar

Use `Builder::literal` to check a literal in the document and `Builder::scalar` to
serialize a result. Return only client-safe reasons from the literal check. Validate
values supplied through variables in the resolver before doing any work.

## Batch related records

Collect the foreign keys for one page. Create a fresh `Deferred` lookup for each
request with those keys and a callback that loads the authorized rows. The first
lookup fetches all distinct keys together. If the client omits the related field,
the callback never runs. Missing keys resolve to null. Scope the lookup to one
user and selection, including any arguments that affect which rows may be read.
Pass the lookup through `Request::context` and call `get` in the child resolver.

## Publish a configuration and generate declarations

Run these commands from the adapter crate directory or install the binary with Cargo.

```sh
cargo run --bin graphql -- publish graphql.json
cargo run --bin graphql -- make:graphql:input Lookup --oneof
cargo run --bin graphql -- make:graphql:query Greeting
```

Available generators are `type`, `input`, `enum`, `interface`, `union`, `scalar`,
`query`, `mutation`, `field`, `middleware`, `executionMiddleware` and `schemaConfig`.
Commands refuse to overwrite existing files. Edit the union members and resolver
bodies before registering the generated declarations. Add the generated modules to the application module tree.

Load the JSON with `Config::load` and attach callbacks in code. The provider
registers POST by default. Add GET to a schema's method list for read-only queries.
Keep batching off unless your clients use it.

## Observe execution

Set `Bindings::tracing` to emit operation and configured resolver spans through the application tracing subscriber. Connect that subscriber to your OpenTelemetry exporter.
Spans use schema and field names. They omit raw documents, variable values and
resolver results. Use the [migration guide](migrating-from-php.md) for a complete route.

## Schedule related fields

The execution queue collects deferred work across ready branches, including rows
in different lists. A resolver queues its key and returns a pending result. On the
first read, load all queued keys together and reuse the result for that request.
A mutation finishes each top-level field before starting the next one.

## Configure a schema

Use `headers` for constant response headers, `max_batch_size` for the batch ceiling,
and `execution_budget` to set the per-request work limit. Set a field's complexity
callback to account for a requested page size as well as the child selection.
Use the [security guide](security.md) when enabling GET, cookie authentication or
persisted operations.

## Query SQLite asynchronously

Use `execute_async` from asynchronous code. The HTTP routes use it automatically.
A synchronous resolver can still use `resolve`. Register async closures with
`resolve_async`, `defer_async` or `policy_async`. Read the Laravel request from
`field.context::<provider::RequestContext>()`. Install `provider::auth_user::<User>()`
in the execution middleware to populate `context.user::<User>()`, or call
`context.request.user::<User>().await` directly.

The [SQLite test](../crates/laravel-rust-graphql-server/tests/async.rs) creates a
table and exercises this resolver on both Tokio runtimes with the framework's
`database-sqlite` feature enabled.

```rust
use laravel::db::Connection;
use laravel_rust_graphql_server::{Builder, Schema, Error, columns};
use serde_json::json;

fn books(db: Connection) -> Result<Schema, String> {
    Builder::default()
        .sdl("type Query { books: [Book!]! } type Book { id: ID! title: String }")
        .resolve_async("Query.books", move |field| {
            let db = db.clone();
            Box::pin(async move {
                let selected = columns(&field, "id", &[("title", "book_title")]);
                let query = db.table("books").select(selected.as_slice());
                let private = |e: laravel::Error| Error::Internal(e.to_string());
                if selected.len() == 1 {
                    let ids = query.get::<i64>().await.map_err(private)?;
                    Ok(json!(
                        ids.into_iter().map(|id| json!({"id":id})).collect::<Vec<_>>()
                    ))
                } else {
                    let rows = query.get::<(i64, String)>().await.map_err(private)?;
                    Ok(json!(
                        rows.into_iter()
                            .map(|(id, title)| json!({"id":id,"title":title}))
                            .collect::<Vec<_>>()
                    ))
                }
            })
        })
        .build()
}
```
