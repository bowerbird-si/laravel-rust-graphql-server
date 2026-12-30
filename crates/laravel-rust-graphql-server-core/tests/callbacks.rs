//! Schema callbacks and execution order.
use laravel_rust_graphql_server_core::{
    Builder, Error, Request, Schema, Server,
    language::{self, Action},
};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn nested_lists() {
    let pending = Arc::new(AtomicUsize::default());
    let flush = Arc::new(AtomicUsize::default());
    let count = flush.clone();
    let schema = Builder::default()
        .sdl("type Query { rows: [[Row!]!]! } type Row { value: Int! }")
        .defer("Row.value", move |f| {
            let pending = pending.clone();
            let count = count.clone();
            pending.fetch_add(1, Ordering::Relaxed);
            let n = f.parent["n"].clone();
            Ok(Box::new(move || {
                let size = pending.swap(0, Ordering::Relaxed);
                if size > 0 {
                    assert_eq!(size, 3);
                    count.fetch_add(1, Ordering::Relaxed);
                }
                Ok(n)
            }))
        })
        .build()
        .unwrap();
    let mut req = Request::new("{rows{value}}");
    req.root = json!({"rows":[[{"n":1},{"n":2}],[{"n":3}]]});
    assert_eq!(
        schema.execute(req),
        json!({"data":{"rows":[[{"value":1},{"value":2}],[{"value":3}]]}})
    );
    assert_eq!(flush.load(Ordering::Relaxed), 1);
}
#[test]
fn field_policies() {
    let sdl = "interface Node { value:Int } type Row implements Node { value:Int } type Query{ row:Node }";
    assert!(
        Builder::default()
            .sdl(sdl)
            .policy("Node.unknown", |_| Ok(false))
            .build()
            .is_err()
    );
    assert!(
        Builder::default()
            .sdl(sdl)
            .defer("Row.unknown", |_| unreachable!())
            .build()
            .is_err()
    );
    let s = Builder::default()
        .sdl(sdl)
        .resolve_type("Node", |_| Some("Row".into()))
        .is_type_of("Row", Value::is_object)
        .policy("Node.value", |_| Ok(false))
        .policy("Row.value", |_| Ok(true))
        .defer("Row.value", |_| unreachable!())
        .resolve("Query.row", |f| {
            assert!(f.look_ahead().has(&["value"]));
            assert_eq!(f.get_field_selection(0), json!({"value":true}));
            Ok(json!({"value":1}))
        })
        .build()
        .unwrap();
    assert_eq!(
        s.execute(Request::new("{row{...F}} fragment F on Node {a:value}")),
        json!({"data":{"row":{"a":null}}})
    );
}
#[test]
fn field_options() {
    let reports = Arc::new(AtomicUsize::default());
    let count = reports.clone();
    let s = Builder::default()
        .load_type("Query", |_| Ok("type Query{x(n:Int):Int other:Int}".into()))
        .unwrap()
        .visible(|_, k| k != "other")
        .resolve("Query.x", |_| Err(Error::Internal("private".into())))
        .field_complexity("Query.x", |_, args| args["n"].as_u64().unwrap_or(1) as usize)
        .report(move |path, msg| {
            assert_eq!(msg, "private");
            assert_eq!(path, &[json!("x")]);
            count.fetch_add(1, Ordering::Relaxed);
        })
        .error_formatter(|mut err| {
            err["extensions"] = json!({"code":1});
            err
        })
        .errors_handler(|list| list)
        .build()
        .unwrap();
    assert!(!s.sdl().contains("other"));
    assert!(
        s.execute(Request::new("{x(n:501)}"))["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("complexity")
    );
    let r = s.execute(Request::new("{x x}"));
    assert_eq!(r["errors"][0]["locations"].as_array().unwrap().len(), 2);
    assert_eq!(r["errors"][0]["extensions"]["code"], 1);
    assert_eq!(reports.load(Ordering::Relaxed), 1);
    assert!(s.limits(33, 500).is_err());
    let s = Schema::new("type Query{x:Int}")
        .unwrap()
        .execution_budget(1)
        .unwrap();
    assert!(
        s.execute(Request::new("{x}"))["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("execution_budget")
    );
}
#[test]
fn input_values() {
    let s = Builder::default()
        .sdl("scalar JSON input In{e:Float!=1.5} type Query{echo(a:Int!=5,i:In,l:[In!],j:JSON):JSON}")
        .resolve("Query.echo", |f| Ok(f.arguments))
        .build()
        .unwrap();
    for q in [
        "query($v:Int){echo(a:$v)}",
        "query($v:Float){echo(i:{e:$v})}",
        "query($v:In={}){echo(l:[$v])}",
    ] {
        let mut req = Request::new(q);
        req.variables = json!({"v":null});
        let out = s.execute(req);
        assert_eq!(out["errors"][0]["path"], json!(["echo"]), "{out}");
    }
    let server = Server::new(s);
    let out = server.handle(
        "POST",
        "application/json",
        br#"{"query":"query($v:JSON){echo(j:$v)}","variables":{"v":99999999999999999999}}"#,
    );
    assert_eq!(out["data"]["echo"]["j"].to_string(), "99999999999999999999");
}
#[test]
fn syntax_helpers() {
    let s = Schema::new("enum Color{RED GREEN} input In{color:Color!} type Query{x(i:In):Int}").unwrap();
    let t = language::parse_type("In", Default::default()).unwrap();
    let value = json!({"color":"GREEN"});
    let n = s.ast_from_value(&t, &value).unwrap();
    assert_eq!(s.value_from_ast(&t, &n, Value::Null).unwrap(), value);
    let doc = language::parse("{x(i:{color:RED})}", Default::default()).unwrap();
    let mut visited = false;
    let doc = s
        .visit_with_type_info(doc, |n, _, info| {
            if n.kind == "Field" {
                visited = true;
                assert_eq!(info.output.unwrap().name(), "Int")
            }
            Action::Continue
        })
        .unwrap();
    assert!(visited);
    let mut count = 0;
    language::visit_in_parallel(
        doc,
        &mut [&mut |_, _| Action::Stop, &mut |_, leave| {
            if !leave {
                count += 1
            }
            Action::Continue
        }],
    );
    assert!(count > 2);
    let n = language::from_array(&json!({"kind":"Field","name":{"kind":"Name","value":"x"}})).unwrap();
    assert_eq!(n.name(), "x");
}

#[test]
fn server_options() {
    struct Store;
    impl laravel_rust_graphql_server_core::Store for Store {
        fn get(&self, key: &str) -> Option<String> {
            (key == "docs:x").then(|| "{x}".into())
        }
        fn put(&self, _: &str, _: &str) {}
    }
    let schema = Builder::default()
        .sdl("type Query{x:Int}")
        .reject_unused(true)
        .build()
        .unwrap();
    let s = Server::new(schema)
        .persisted(Arc::new(Store))
        .root(json!({"x":4}))
        .batch(true)
        .max_batch_size(1)
        .unwrap();
    assert!(
        s.handle("GET", "", b"queryId=x")
            .to_string()
            .contains("not supported")
    );
    let s = s.query_ids("docs:".into()).unwrap();
    assert_eq!(s.handle("GET", "", b"queryId=x"), json!({"data":{"x":4}}));
    assert!(
        s.handle(
            "POST",
            "application/json",
            br#"[{"query":"{x}"},{"query":"{x}"}]"#
        )
        .to_string()
        .contains("Invalid")
    );
    assert!(
        s.handle(
            "POST",
            "application/json",
            br#"{"query":"{x}","variables":{"other":1}}"#
        )
        .to_string()
        .contains("not consumed: other")
    );
}

#[test]
fn shared_arguments() {
    let schema = Builder::default()
        .sdl("scalar JSON type Query{x(values:[JSON]):Int}")
        .resolve("Query.x", |_| Ok(json!(1)))
        .build()
        .unwrap()
        .execution_budget(32)
        .unwrap();
    let mut req = Request::new("query($v:JSON){x(values:[$v,$v,$v])}");
    req.variables = json!({"v":vec![json!({"n":1});5]});
    let out = schema.execute(req);
    assert!(
        out["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("execution_budget")
    );
    let metadata = schema.execute(Request::new("{__schema{queryType{name}}}"));
    assert_eq!(metadata["data"]["__schema"]["queryType"]["name"], "Query");
}

#[test]
fn look_ahead_counter() {
    let schema = Builder::default()
        .sdl("type Query{row:Row} type Row{x:Int}")
        .resolve("Query.row", |f| {
            assert_eq!(f.look_ahead().visits, 3);
            assert_eq!(f.plan.children.len(), 1);
            Ok(json!({"x":1}))
        })
        .build()
        .unwrap();
    assert_eq!(
        schema.execute(Request::new("{row{x ...F}} fragment F on Row{x}"))["data"]["row"]["x"],
        1
    );
}
#[test]
fn operation_defaults() {
    fn size(a: &Value) -> usize {
        (a["n"].as_u64().unwrap() + a["p"]["first"].as_u64().unwrap()) as usize
    }
    let s = Builder::default()
        .sdl("input P{first:Int=3} type Query{x(n:Int=4,p:P={}):Int}")
        .field_complexity("Query.x", |_, a| size(a))
        .resolve("Query.x", |f| Ok(json!(size(&f.arguments))))
        .build()
        .unwrap()
        .limits(13, 10)
        .unwrap();
    for q in [
        "query($n:Int=9){x(n:$n)}",
        "query($p:P={first:8}){x(p:$p)}",
        "query($n:Int=8){x(p:{first:$n})}",
    ] {
        let out = s.execute(Request::new(q));
        assert!(out.to_string().contains("got 12."), "{out}");
    }
    let out = Server::new(s).batch(true).handle(
        "POST",
        "application/json",
        br#"[{"query":"{x}"},{"query":"query($p:P){x(p:$p)}","variables":{"p":{"first":3}}}]"#,
    );
    assert!(out.to_string().contains("should be 3 but got 7."), "{out}");
    assert!(
        Builder::default()
            .sdl("interface Node{x:Int} type Query implements Node{x:Int}")
            .resolve("Node.x", |_| Ok(json!(1)))
            .build()
            .is_err()
    );
}

#[test]
fn list_arguments() {
    let elements = Arc::new(AtomicUsize::new(0));
    let total = elements.clone();
    let schema = Builder::default()
        .sdl("scalar JSON type Query{rows:[Row]} type Row{x(v:JSON):Int}")
        .resolve("Query.rows", |_| Ok(json!(vec![json!({}); 1000])))
        .resolve_async("Row.x", move |f| {
            total.fetch_add(f.arguments["v"].as_array().unwrap().len(), Ordering::Relaxed);
            Box::pin(async move {
                let mut pending = true;
                futures::future::poll_fn(|cx| {
                    if std::mem::take(&mut pending) {
                        cx.waker().wake_by_ref();
                        std::task::Poll::Pending
                    } else {
                        std::task::Poll::Ready(())
                    }
                })
                .await;
                Ok(json!(f.arguments["v"].as_array().unwrap().len()))
            })
        })
        .build()
        .unwrap();
    let selections = (0..20).map(|i| format!("a{i}:rows{{...F}}")).collect::<String>();
    let query = format!(
        "{{{selections}}} fragment F on Row{{x(v:[{}])}}",
        "0 ".repeat(3000)
    );
    let out = schema.execute(Request::new(query));
    assert!(out.to_string().contains("execution_budget"));
    let bytes = elements.load(Ordering::Relaxed) * std::mem::size_of::<Value>();
    assert!(bytes > 0 && bytes <= 64 * 1024 * 1024);
}

#[test]
fn batch_work() {
    let schema = Builder::default()
        .sdl("type Query{x:Int}")
        .resolve("Query.x", |_| Ok(json!(1)))
        .build()
        .unwrap()
        .execution_budget(8)
        .unwrap();
    let out = Server::new(schema).batch(true).handle(
        "POST",
        "application/json",
        br#"[{"query":"{x}"},{"query":"{x}"},{"query":"{x}"},{"query":"{x}"},{"query":"{x}"}]"#,
    );
    assert_eq!(out[0]["data"]["x"], 1);
    assert!(out[4].to_string().contains("execution_budget"));
}

#[test]
fn introspection_allowance() {
    use std::fmt::Write;
    let mut sdl = "type Query{x:Int t:T0} ".to_owned();
    for i in 0..500 {
        write!(sdl, r#""Application model {i}" type T{i}{{"#).unwrap();
        for j in 0..12 {
            write!(
                sdl,
                r#""Describes field {j}." f{j}(a:Int=1 b:[Int!]):[T{}!]! "#,
                (i * 7 + j) % 500
            )
            .unwrap();
        }
        sdl.push_str("} ");
    }
    let schema = Schema::new(&sdl).unwrap();
    let out = schema.execute(Request::new(include_str!(
        "../../../tests/reference/introspection.graphql"
    )));
    assert!(out["errors"].is_null(), "{}", out["errors"]);
    let schema = Builder::default()
        .sdl("type Query{x:Int}")
        .resolve("Query.x", |_| Ok(json!(1)))
        .build()
        .unwrap()
        .introspection_budget(1)
        .unwrap();
    let out = Server::new(schema).batch(true).handle(
        "POST",
        "application/json",
        br#"[{"query":"{__schema{queryType{name}}}"},{"query":"{x}"}]"#,
    );
    assert!(
        out[0].to_string().contains("introspection_budget") && out[0].to_string().contains("whole batch"),
        "{out}"
    );
    assert_eq!(out[1]["data"]["x"], 1);
}
