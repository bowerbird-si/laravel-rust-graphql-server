//! PHP comparison
use laravel_rust_graphql_server_core::{
    language::{Node, parse},
    types::{Scalar, Schema},
    validation::{Options, validate},
};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};
struct Invalid;
impl Scalar for Invalid {
    fn serialize(&self, v: &Value) -> Result<Value, String> {
        Ok(v.clone())
    }
    fn parse_value(&self, v: &Value) -> Result<Value, String> {
        Ok(v.clone())
    }
    fn parse_literal(&self, n: &Node) -> Result<Value, String> {
        Err(format!("Invalid scalar is always invalid: {}", n.kind))
    }
}

#[test]
fn upstream_document_rules() {
    let mut schema = Schema::from_sdl(include_str!("../../../tests/reference/validator.graphql")).unwrap();
    schema.scalars.insert("Invalid".into(), Arc::new(Invalid));
    let mut count = 0;
    for line in include_str!("../../../tests/reference/validator.jsonl").lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let actual = match parse(case["query"].as_str().unwrap(), Default::default()) {
            Ok(doc) => json!(validate(&schema, &doc, &Options::default())),
            Err(e) => json!([{"message":e.message,"locations":[{"line":e.line,"column":e.column}]}]),
        };
        assert_eq!(case["response"], actual, "case {count}");
        count += 1;
    }
    assert_eq!(count, 380);
}
#[test]
fn rule_selection() {
    let schema = Schema::from_sdl("type Query { next: Query value: Int }").unwrap();
    let doc = parse("{ missing value a:value }", Default::default()).unwrap();
    let opt = Options {
        rules: Some(HashSet::from(["QueryComplexity".into()])),
        complexity: 2,
        ..Default::default()
    };
    assert_eq!(
        validate(&schema, &doc, &opt)[0].message,
        "Max query complexity should be 2 but got 3."
    );
}
#[test]
fn optional_rules() {
    let schema = Schema::from_sdl("type Query { next: Query value: Int }").unwrap();
    let opt = Options {
        depth: 1,
        complexity: 2,
        disable_introspection: true,
        ..Default::default()
    };
    for line in include_str!("../../../tests/reference/optional.jsonl").lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let doc = parse(case["query"].as_str().unwrap(), Default::default()).unwrap();
        assert_eq!(
            case["response"],
            json!(validate(&schema, &doc, &opt)),
            "{}",
            case["query"]
        );
    }
}
