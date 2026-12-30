//! Rust port of rebing/graphql-laravel: build a GraphQL schema and serve queries and mutations in Laravel.
//!
//! Upstream: <https://github.com/rebing/graphql-laravel>
//!
//! ```
//! assert_eq!(laravel_rust_graphql_server::version(), env!("CARGO_PKG_VERSION"));
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// The version of this crate.
///
/// ```
/// assert!(!laravel_rust_graphql_server::version().is_empty());
/// ```
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_set() {
        assert_eq!(super::version(), env!("CARGO_PKG_VERSION"));
    }
}
