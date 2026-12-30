//! Application and HTTP integration tests.
use laravel_rust_graphql_server_core::{Builder, Error, Request, Schema, Server, Store};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
#[derive(Default)]
struct Cache(Mutex<Option<(String, String)>>);
impl Store for Cache {
    fn get(&self, hash: &str) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|(key, _)| key == hash)
            .map(|(_, q)| q.clone())
    }
    fn put(&self, hash: &str, query: &str) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some((hash.into(), query.into()));
    }
}
#[test]
fn transport() {
    let schema = Schema::new("type Query { x:Int } type Mutation { set:Int }").unwrap();
    let server = Server::new(schema)
        .batch(true)
        .root(json!({"x":4}))
        .persisted(Arc::new(Cache::default()));
    assert_eq!(
        server.handle("GET", "", b"query=%7Bx%7D"),
        json!({"data":{"x":4}})
    );
    assert_eq!(
        server.handle("GET", "", b"query=mutation%7Bset%7D")["errors"][0]["message"],
        "GET supports only query operation"
    );
    assert_eq!(
        server.handle(
            "POST",
            "application/json",
            br#"[{"query":"{x}"},{"query":"{y:x}"}]"#
        ),
        json!([{"data":{"x":4}},{"data":{"y":4}}])
    );
    let hash = format!("{:x}", Sha256::digest(b"{x}"));
    for query in ["{x}", ""] {
        let body = json!({"query":query,"extensions":{"persistedQuery":{"sha256Hash":hash}}});
        assert_eq!(
            server.handle("POST", "application/json", body.to_string().as_bytes()),
            json!({"data":{"x":4}})
        );
    }
}
#[test]
fn resolution() {
    let schema=Builder::default().sdl("interface Node {title:String} type Book implements Node {title:String private:String} type Query{node(title:String):Node}")
 .resolve("Query.node",|f|Ok(json!({"__typename":"Book","title":f.arguments["title"]})))
 .resolve("Book.private",|_|Err(Error::Internal("private detail".into()))).build().unwrap();
    let result = schema.execute(Request::new(
        r#"{node(title:"a"){title} node(title:"a"){... on Book{secret:private}}}"#,
    ));
    assert_eq!(result["data"]["node"]["title"], "a");
    assert_eq!(result["errors"][0]["path"], json!(["node", "secret"]));
    assert!(!result.to_string().contains("private detail"));
}
#[test]
fn policy() {
    let schema = Schema::new("type Query { nested: Query x: Int }")
        .unwrap()
        .limits(2, 500)
        .unwrap()
        .introspection(false);
    for q in [
        "{nested{nested{x}}}",
        "{__schema{queryType{name}}}",
        "{...F} fragment F on Query{...F}",
        &" ".repeat(65537),
        &format!("{{{}}}", "x ".repeat(150)),
    ] {
        let result = schema.execute(Request::new(q));
        assert!(result["errors"].is_array(), "{result}");
    }
}

#[test]
fn scalar_and_middleware() {
    let schema = Builder::default()
        .sdl("scalar Label type Query { text:Label }")
        .middleware(|f| {
            if f.context::<bool>() == Some(&true) {
                Ok(())
            } else {
                Err(Error::Client("Unauthorized".into(), json!({})))
            }
        })
        .scalar("Label", |v| {
            Ok(json!(v.as_str().unwrap_or_default().to_uppercase()))
        })
        .resolve("Query.text", |_| Ok(json!("tea")))
        .build()
        .unwrap();
    assert_eq!(
        schema.execute(Request::new("{text}"))["errors"][0]["message"],
        "Unauthorized"
    );
    assert_eq!(
        schema.execute(Request::new("{text}").context(true)),
        json!({"data":{"text":"TEA"}})
    );
    assert!(schema.sdl().contains("scalar Label"));
}

#[test]
fn depth_and_complexity() {
    let schema = Schema::new("type Query { node:Query id:ID }")
        .unwrap()
        .limits(13, 2)
        .unwrap();
    let result = schema.execute(Request::new("{node { id } id}"));
    assert_eq!(
        result["errors"][0]["message"],
        "Max query complexity should be 2 but got 3."
    );
    let schema = Schema::new("type Query { node:Query id:ID }").unwrap();
    for n in [4, 8, 12, 16, 32, 48, 100, 4096] {
        let query = format!("{}id{}", "{node ".repeat(n), "}".repeat(n));
        let result = schema.execute(Request::new(query));
        assert!(result.is_object());
    }
}

#[test]
fn scalar_input() {
    let schema = Builder::default()
        .sdl("scalar Key type Query {lookup(key:Key):Int}")
        .literal("Key", |v| {
            if v.kind == "StringValue" {
                Ok(())
            } else {
                Err("Use a string.".into())
            }
        })
        .build()
        .unwrap();
    assert!(schema.execute(Request::new("{lookup(key:5)}"))["errors"].is_array());
}

#[test]
fn subscription_rule() {
    let schema = Schema::new("type Query { x:Int } type Subscription {x:Int y:Int}").unwrap();
    for q in ["subscription {x y}", "subscription {x @skip(if:true)}"] {
        assert!(schema.execute(Request::new(q))["errors"].is_array());
    }
}

#[test]
fn laravel_transport() {
    let schema = Schema::new("type Query { number:Int } type Mutation {set:Int}").unwrap();
    let server = Server::new(schema)
        .batch(true)
        .rebing()
        .root(json!({"number":4,"set":5}))
        .persisted(Arc::new(Cache::default()));
    let ext =
        json!({"persistedQuery":{"version":1,"sha256Hash":format!("{:x}",Sha256::digest(b"{number}"))}});
    let lookup = json!({"extensions":ext}).to_string();
    let register = json!({"query":"{number}","extensions":ext}).to_string();
    let requests = [
        ("GET", "", "query=%7Bnumber%7D"),
        ("GET", "", "query=mutation%7Bset%7D"),
        ("POST", "application/json", r#"{"query":"{number}"}"#),
        ("POST", "application/graphql", "{number}"),
        (
            "POST",
            "application/json",
            r#"[{"query":"{number}"},{"query":"{a:number}"}]"#,
        ),
        ("POST", "application/json", r#"{"query":"{nope}"}"#),
        ("POST", "text/plain", "{number}"),
        ("POST", "application/json", &lookup),
        ("POST", "application/json", &register),
        ("POST", "application/json", &lookup),
    ];
    let mut reference = include_str!("../../../tests/reference/transport.jsonl").lines();
    for (method, media, body) in requests {
        let result = server.handle(method, media, body.as_bytes());
        let expected: serde_json::Value = serde_json::from_str(reference.next().unwrap()).unwrap();
        let status = if result.get("message").is_some() { 400 } else { 200 };
        assert_eq!(json!([status, result]), expected, "{body}");
    }
}
