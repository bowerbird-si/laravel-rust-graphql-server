#![no_main]
use laravel_rust_graphql_server_core::language::{parse, print};
use libfuzzer_sys::fuzz_target;
fuzz_target!(|source: &str| {
    if source.len() <= 65536 && let Ok(doc) = parse(source, Default::default()) {
        let _ = print(&doc);
    }
});
