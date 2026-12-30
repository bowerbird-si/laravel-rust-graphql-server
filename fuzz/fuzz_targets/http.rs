#![no_main]
use laravel_rust_graphql_server_core::{Schema, Server};
use libfuzzer_sys::fuzz_target;
use std::sync::LazyLock;
static SERVER: LazyLock<Server> =
    LazyLock::new(|| Server::new(Schema::new("type Query { x: Int }").unwrap()).batch(true));
fuzz_target!(|body: &[u8]| {
    SERVER.handle("POST", "application/json", body);
});
