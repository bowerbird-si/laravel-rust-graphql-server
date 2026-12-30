//! Invalid schema definitions.
use laravel_rust_graphql_server_core::Schema;

#[test]
fn reject_loneschemadefinition() {
    assert!(Schema::new("schema { query:Query } schema { query:Query } type Query {x:Int}").is_err());
}

#[test]
fn reject_uniqueoperationtypes() {
    assert!(Schema::new("schema { query:Query query:Query } type Query {x:Int}").is_err());
}

#[test]
fn reject_uniquetypenames() {
    assert!(Schema::new("type Query {x:Int} type Query {y:Int}").is_err());
}

#[test]
fn reject_uniqueenumvaluenames() {
    assert!(Schema::new("type Query {x:Color} enum Color { RED RED }").is_err());
}

#[test]
fn reject_uniquefielddefinitionnames() {
    assert!(Schema::new("type Query {x:Int x:String}").is_err());
}

#[test]
fn reject_uniqueargumentdefinitionnames() {
    assert!(Schema::new("type Query {x(id:Int id:String):Int}").is_err());
}

#[test]
fn reject_uniquedirectivenames() {
    assert!(Schema::new("directive @limit on FIELD directive @limit on FIELD type Query {x:Int}").is_err());
}

#[test]
fn reject_possibletypeextensions() {
    assert!(Schema::new("type Query {x:Int} extend type Missing { x:Int }").is_err());
}

#[test]
fn reject_knownargumentnamesondirectives() {
    assert!(Schema::new("directive @tag on OBJECT type Query @tag(foo:1) { x:Int }").is_err());
}

#[test]
fn reject_providedrequiredargumentsondirectives() {
    assert!(Schema::new("directive @tag(id:Int!) on OBJECT type Query @tag { x:Int }").is_err());
}
