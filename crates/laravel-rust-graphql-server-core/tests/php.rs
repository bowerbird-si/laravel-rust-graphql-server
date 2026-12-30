//! Compare complete responses with PHP.
use laravel_rust_graphql_server_core::{Builder, Error, Request, Schema};
use serde_json::Value;
#[test]
fn responses() {
    let data: Value =
        serde_json::from_str(include_str!("../../../conformance/fixtures/graphql.json")).unwrap();
    let cases = data["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let input = &case["out"]["request"];
        let sdl = input["schema"].as_str().unwrap();
        let schema = if case["id"] == "authorization" {
            Builder::default()
                .sdl(sdl)
                .resolve("Query.restricted", |_| {
                    Err(Error::Client(
                        "Unauthorized".into(),
                        serde_json::json!({"category":"authorization"}),
                    ))
                })
                .build()
                .unwrap()
        } else {
            Schema::new(sdl).unwrap()
        };
        let mut request: Request = serde_json::from_value(input.clone()).unwrap();
        request.root = input["root"].clone();
        assert_eq!(schema.execute(request), case["out"]["response"], "{}", case["id"]);
    }
}

#[test]
fn executor_inputs() {
    let cases = include_str!("../../../tests/reference/executor.jsonl");
    assert_eq!(cases.lines().count(), 32);
    for line in cases.lines() {
        let c: Value = serde_json::from_str(line).unwrap();
        let s = Schema::new(c["schema"].as_str().unwrap()).unwrap();
        let mut r = Request::new(c["query"].as_str().unwrap());
        r.root = c["root"].clone();
        assert_eq!(s.execute(r).to_string(), c["result"].to_string(), "{line}");
    }
}
