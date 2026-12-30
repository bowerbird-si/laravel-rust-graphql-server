//! PHP source language examples.
use laravel_rust_graphql_server_core::language::*;

#[test]
fn tokens() {
    let ts = lex("# café\r\n\"\\uD83C\\uDF75\" \"\\u{1f375}\"", 0).unwrap();
    assert_eq!(ts.len(), 4);
    assert_eq!(ts[0].value, " café\r");
    assert_eq!(ts[0].end, 6);
    assert_eq!(ts[1].start, 8);
    assert_eq!(ts[1].line, 2);
    assert_eq!(ts[1].value, "🍵");
    assert_eq!(ts[2].value, "🍵");
    let err = lex("1e+", 0).unwrap_err();
    assert_eq!(err.column, 4);
    assert_eq!(
        err.message,
        "Syntax Error: Invalid number, expected digit but got: <EOF>"
    );
}
#[test]
fn visit_and_print() {
    let doc = parse("{ a b { c } d }", Options::default()).unwrap();
    let edited = visit(doc, |n, leave| {
        if !leave {
            if n.kind == "Field" {
                match n.child("name").unwrap().value.as_str() {
                    "d" => return Action::Remove,
                    "b" => return Action::Skip,
                    _ => {}
                }
            }
            if n.kind == "Name" {
                n.value = "z".into()
            }
        }
        Action::Continue
    })
    .unwrap();
    assert_eq!(print(&edited), "{\n  z\n  b {\n    c\n  }\n}\n")
}
#[test]
fn syntax_options() {
    let opt = Options {
        no_location: true,
        allow_legacy_sdl_empty_fields: true,
        allow_legacy_sdl_implements_interfaces: true,
        experimental_fragment_variables: true,
        ..Default::default()
    };
    for q in ["fragment F($x:Int) on T{a(x:$x)}", "type A implements B C {}"] {
        assert!(parse(q, opt).unwrap().loc.is_none());
        assert!(parse(q, Options::default()).is_err())
    }
    assert_eq!(
        parse(
            "{x}",
            Options {
                max_tokens: 2,
                ..Default::default()
            }
        )
        .unwrap_err()
        .column,
        3
    );
    assert!(
        parse_type(
            &format!("{}String{}", "[".repeat(80), "]".repeat(80)),
            Options::default()
        )
        .is_err()
    );
    let v = parse_value(r#"{x:["""hello""", $y]}"#, Options::default()).unwrap();
    assert_eq!(print(&v), r#"{ x: ["""hello""", $y] }"#);
}

#[test]
fn source_and_fragments() {
    let src = Source::new("ä\r\n🍵", "");
    assert_eq!(src.location(2), (1, 3));
    assert_eq!(src.location(4), (2, 2));
    let err = parse(
        "{ ...F } fragment F on T { a { b } }",
        Options {
            recursion_limit: 2,
            no_location: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.column, 3);
    assert_eq!(lex("\"\\uD800\"", 0).unwrap_err().column, 9);
}

#[test]
fn document_nodes() {
    let source = r#"schema { query: Query }
extend schema { mutation: Write }
directive @tag(v: Int) repeatable on FIELD | SCALAR
scalar Date
extend scalar Date @tag
enum E { ONE }
extend enum E { TWO }
input Input { e: E }
extend input Input { n: Int }
interface Named { name: String }
extend interface Named { title: String }
"""A book"""
type Book implements Named { name: String }
extend type Book { title: String }
type Write { set: Int }
union Result = Book
extend union Result = Write
type Query { find(x: [Input!]!): Result }
query Find($e:E=ONE){ find(x:[{e:$e,n:1}]) @tag(v:2) { ...B ... on Book { title } } }
fragment B on Book { name(a:[true, null, 2.5, "ok", TWO]) }
"#;
    let doc = parse(source, Options::default()).unwrap();
    let printed = print(&doc);
    assert_eq!(print(&parse(&printed, Options::default()).unwrap()), printed);
    for token in [
        "extend schema",
        "extend scalar",
        "extend union",
        "extend enum",
        "extend input",
        "extend type",
        "extend interface",
        "2.5",
        "null",
        "...B",
        "@tag",
    ] {
        assert!(printed.contains(token), "{printed}");
    }
}
