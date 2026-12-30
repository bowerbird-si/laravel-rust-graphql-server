//! Resolve related rows once per request.
use laravel_rust_graphql_server_core::{Builder, Deferred, Request};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn deferred() {
    let schema = Builder::default()
        .sdl("type Query { books: [Book!]! } type Book { id: ID! title: String }")
        .resolve("Book.title", |f| {
            f.context::<Deferred>()
                .unwrap()
                .get(f.parent["id"].as_str().unwrap())
        })
        .build()
        .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    for (i, q) in ["{ books { id } }", "{ books { title } }", "{ books { title } }"]
        .iter()
        .enumerate()
    {
        let count = calls.clone();
        let lookup = Deferred::new(["2", "1", "2"].map(String::from), move |keys| {
            assert_eq!(keys, ["2", "1"]);
            count.fetch_add(1, Ordering::Relaxed);
            Ok([("2".into(), json!("Blue"))].into())
        });
        let mut req = Request::new(*q).context(lookup);
        req.root = json!({"books":[{"id":"2"},{"id":"1"}]});
        let result = schema.execute(req);
        assert_eq!(calls.load(Ordering::Relaxed), i);
        assert!(result.get("errors").is_none(), "{result}");
        if i > 0 {
            assert_eq!(
                result,
                json!({"data":{"books":[{"title":"Blue"},{"title":null}]}})
            )
        }
    }
}

#[test]
fn sibling_schedule() {
    for op in ["query", "mutation"] {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut builder = Builder::default().sdl("type Query { n:Int } type Mutation { n:Int }");
        for key in ["Query.n", "Mutation.n"] {
            let counter = calls.clone();
            builder = builder.defer(key, move |_| {
                counter.fetch_add(1, Ordering::Relaxed);
                let count = counter.clone();
                Ok(Box::new(move || Ok(json!(count.load(Ordering::Relaxed)))))
            });
        }
        let schema = builder.build().unwrap();
        let data = schema.execute(Request::new(format!("{op} {{ z:n a:n }}")));
        assert_eq!(
            data.to_string(),
            if op == "query" {
                r#"{"data":{"z":2,"a":2}}"#
            } else {
                r#"{"data":{"z":1,"a":2}}"#
            }
        );
    }
}
