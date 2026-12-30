//! Schema construction, introspection and comparison.
use laravel_rust_graphql_server_core::types::Schema;
#[test]
fn round_trip() {
    let schema=Schema::from_sdl("interface Named { name:String } type Book implements Named { name:String } type Query { books:[Named!]! }").unwrap();
    let extended = schema.extend("extend type Book { price:Int }").unwrap();
    assert!(schema.get("Book").unwrap().find("fields", "price").is_none());
    let client = Schema::from_introspection(&extended.introspection()).unwrap();
    assert_eq!(
        client.print(Default::default()),
        extended.print(Default::default())
    );
    let (breaking, _) = extended.changes(&schema);
    assert_eq!(breaking.len(), 2);
    assert_eq!(breaking[1].kind, "FIELD_REMOVED");
}
#[test]
fn schema_rules() {
    for s in [
        "type Query { id:ID id:ID }",
        "type Query { a:Missing }",
        "type Query {x:Int} input A @oneOf {x:Int!}",
        "type Query {x:Int} union X = String",
        "type Query {x:Int} type X implements I {x:Int} interface I {y:Int}",
    ] {
        assert!(Schema::from_sdl(s).is_err(), "{s}")
    }
}

#[test]
fn contracts() {
    for s in [
        "input A{a:A!}",
        "input A{b:B!} input B{a:A!}",
        "interface Node{id:ID} type Book implements Node{id:String}",
        "interface Node{id(n:Int):ID} type Book implements Node{id:ID}",
        "type Book{id:ID} union Result=Book|Book",
    ] {
        assert!(
            Schema::from_sdl(&format!("type Query {{x:Int}} {s}")).is_err(),
            "{s}"
        );
    }
}
