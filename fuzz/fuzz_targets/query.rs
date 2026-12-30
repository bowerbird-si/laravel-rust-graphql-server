#![no_main]
use laravel_rust_graphql_server_core::{Request, Schema};
use libfuzzer_sys::fuzz_target;
use std::sync::LazyLock;
static SCHEMA: LazyLock<Schema> = LazyLock::new(|| Schema::new("type Query { x: Int }").unwrap());
fuzz_target!(|query: &str| {
    SCHEMA.execute(Request::new(query));
});
