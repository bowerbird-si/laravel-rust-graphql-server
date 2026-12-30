//! Input and output have different coercion rules.
use laravel_rust_graphql_server_core::{
    language::parse_value,
    types::{Builtin, Scalar},
};
use serde_json::json;

#[test]
fn coercion_stages() {
    assert_eq!(
        Builtin::Int.parse_value(&json!("12")).unwrap_err(),
        r#"Int cannot represent non-integer value: "12""#
    );
    assert_eq!(Builtin::Int.serialize(&json!("12")).unwrap(), 12);
    assert_eq!(
        Builtin::Int.parse_value(&json!(2147483648_i64)).unwrap_err(),
        "Int cannot represent non 32-bit signed integer value: 2147483648"
    );
    let literal = parse_value("-0", Default::default()).unwrap();
    assert_eq!(
        Builtin::Int.parse_literal(&literal).unwrap_err(),
        "Int cannot represent non-integer value: -0"
    );
    assert_eq!(Builtin::Boolean.serialize(&json!("0")).unwrap(), false);
    assert!(Builtin::ID.parse_value(&json!(2.0)).is_err());
}
