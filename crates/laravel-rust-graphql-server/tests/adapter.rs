//! Laravel route and resolver contracts.
use laravel::routing::Router;
use laravel_rust_graphql_server::{Builder, Request, Schema, authorize, pagination, route, validate};
use serde_json::json;

#[test]
fn routes() {
    let mut router = Router::default();
    for name in ["default", "second"] {
        let schema = Schema::new(&format!(
            "type Query {{items: ItemPagination}} type Item {{id:ID!}} {}",
            pagination("Item")
        ))
        .unwrap();
        route(&mut router, name, schema);
    }
}
#[test]
fn guard() {
    let schema = Builder::default()
        .object("Query", &["private:String", "create:String"])
        .resolve("Query.private", |_| {
            authorize(false)?;
            Ok(json!("hidden"))
        })
        .resolve("Query.create", |_| {
            validate(json!({"name":["Required"]}))?;
            Ok(json!("created"))
        })
        .build()
        .unwrap();
    let result = schema.execute(Request::new("{private create}"));
    assert_eq!(result["errors"][0]["extensions"]["category"], "authorization");
    assert_eq!(
        result["errors"][1]["extensions"]["validation"]["name"][0],
        "Required"
    );
}

#[test]
fn selection() {
    let schema = Builder::default()
        .sdl("type Query {book:Book} type Book {title:String}")
        .resolve("Query.book", |field| {
            let cols = laravel_rust_graphql_server::columns(&field, "id", &[("title", "book_title")]);
            assert_eq!(cols, ["id", "book_title"]);
            Ok(json!({"title":"Tea"}))
        })
        .build()
        .unwrap();
    let result = schema.execute(Request::new("{book{...F}} fragment F on Book {a:title b:title}"));
    assert_eq!(result["data"]["book"]["a"], "Tea");
}
