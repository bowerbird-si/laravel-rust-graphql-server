//! Test schema bindings and generated application declarations.
use laravel_rust_graphql_server::{Builder, Request, provider::*};
use serde_json::json;
use std::sync::Arc;
#[test]
fn commands() {
    let dir = std::env::temp_dir().join(format!("graphql-make-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    for (i, kind) in [
        "query",
        "mutation",
        "input",
        "field",
        "enum",
        "type",
        "interface",
        "union",
        "middleware",
        "executionMiddleware",
        "schemaConfig",
        "scalar",
    ]
    .iter()
    .enumerate()
    {
        let name = format!("Example{i}");
        make(&dir, &format!("make:graphql:{kind}"), &name, *kind == "input").unwrap();
        assert!(make(&dir, kind, &name, false).is_err());
    }
    assert!(make(&dir, "type", "../bad", false).is_err());
    let path = dir.join("graphql.json");
    Config::publish(&path).unwrap();
    Config::load(&path).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn provider() {
    let mut cfg = Config::default();
    cfg.schemas.insert(
        "default".into(),
        SchemaConfig {
            method: vec!["POST".into(), "GET".into()],
            types: vec!["Contact".into()],
            ..Default::default()
        },
    );
    let mut registry = GraphQL::new(cfg);
    registry.add_type("Contact", "input Contact {email:String}");
    let mut bindings = Bindings {
        tracing: true,
        ..Default::default()
    };
    bindings.queries.insert(
        "contact".into(),
        FieldConfig {
            signature: "(users:[Contact!]):String".into(),
            aliases: [("users.*.email".into(), "address".into())].into(),
            rules: vec![Arc::new(|args| {
                if args["users"].is_null() {
                    [("users".into(), vec!["Required".into()])].into()
                } else {
                    Default::default()
                }
            })],
            messages: [("users".into(), "Missing users".into())].into(),
            resolve: Some(Arc::new(|f| Ok(f.arguments["users"][0]["address"].clone()))),
            ..Default::default()
        },
    );
    bindings.queries.insert(
        "hidden".into(),
        FieldConfig {
            signature: ":String".into(),
            privacy: Some(Arc::new(|_| false)),
            ..Default::default()
        },
    );
    registry
        .add_schema("default", bindings, Builder::default())
        .unwrap();
    registry
        .register(&mut laravel::routing::Router::default())
        .unwrap();
    assert_eq!(
        registry
            .query("", Request::new(r#"{ contact(users:[{email:"tea"}]) hidden }"#))
            .unwrap(),
        json!({"data":{"contact":"tea","hidden":null}})
    );
    let result = registry.query("default", Request::new("{contact}")).unwrap();
    assert_eq!(
        result["errors"][0]["extensions"]["validation"]["users"][0],
        "Missing users"
    );
}
