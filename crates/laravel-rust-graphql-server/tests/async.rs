//! Database and request context examples.
use laravel::{
    Application,
    config::{
        Env,
        database::{ConnectionConfig, Database},
    },
    db::{self, Connection, DatabaseManager},
    testing::MakesHttpRequests,
};
use laravel_rust_graphql_server::{Builder, Error, Request, Schema, columns, provider::*};
use serde_json::json;
use std::sync::Arc;

fn books(db: Connection) -> Result<Schema, String> {
    Builder::default()
        .sdl("type Query { books: [Book!]! } type Book { id: ID! title: String }")
        .resolve_async("Query.books", move |field| {
            let db = db.clone();
            Box::pin(async move {
                let selected = columns(&field, "id", &[("title", "book_title")]);
                let query = db.table("books").select(selected.as_slice());
                let private = |e: laravel::Error| Error::Internal(e.to_string());
                if selected.len() == 1 {
                    let ids = query.get::<i64>().await.map_err(private)?;
                    Ok(json!(
                        ids.into_iter().map(|id| json!({"id":id})).collect::<Vec<_>>()
                    ))
                } else {
                    let rows = query.get::<(i64, String)>().await.map_err(private)?;
                    Ok(json!(
                        rows.into_iter()
                            .map(|(id, title)| json!({"id":id,"title":title}))
                            .collect::<Vec<_>>()
                    ))
                }
            })
        })
        .build()
}
async fn sqlite() -> Result<(), String> {
    let mut cfg = ConnectionConfig::new("sqlite::memory:");
    cfg.max_connections = 1;
    let connection = DatabaseManager::new(&Database::default(), ".")
        .connect(cfg)
        .map_err(|e| e.to_string())?;
    db::query!(connection, "CREATE TABLE books (id INTEGER, book_title TEXT)")
        .statement()
        .await
        .map_err(|e| e.to_string())?;
    db::query!(connection, "INSERT INTO books VALUES (7, 'Blue')")
        .insert()
        .await
        .map_err(|e| e.to_string())?;
    let schema = books(connection)?;
    let response = schema
        .execute_async(Request::new("{books{id title} ids:books{id}}"))
        .await;
    assert_eq!(
        response,
        json!({"data":{"books":[{"id":"7","title":"Blue"}],"ids":[{"id":"7"}]}})
    );
    Ok(())
}
#[tokio::test]
async fn current_thread() {
    sqlite().await.unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multi_thread() {
    sqlite().await.unwrap()
}

#[tokio::test]
async fn route_context() {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_config(|config, _| {
            config.app.key = Some(laravel::crypt::Encrypter::generate_key(
                laravel::crypt::Cipher::Aes256Cbc,
            ));
        })
        .with_routing(|routing, _| {
            routing.routes(|router| {
                let mut api = GraphQL::new(Config::default());
                let mut b = Bindings::default();
                b.execution.push(Arc::new(|next| {
                    Arc::new(move |ctx| {
                        let next = next.clone();
                        Box::pin(async move {
                            tokio::task::yield_now().await;
                            next(ctx).await
                        })
                    })
                }));
                b.fields.insert(
                    "Query.x".into(),
                    FieldConfig {
                        authorize_async: Some(Arc::new(|f| {
                            Box::pin(async move {
                                Ok(f.context::<RequestContext>()
                                    .and_then(|ctx| ctx.request.header("content-type"))
                                    == Some("application/json"))
                            })
                        })),
                        ..Default::default()
                    },
                );
                api.add_schema(
                    "default",
                    b,
                    Builder::default()
                        .sdl("type Query{x:String}")
                        .defer_async("Query.x", |f| {
                            Box::pin(async move {
                                let path = f
                                    .context::<RequestContext>()
                                    .unwrap()
                                    .request
                                    .uri()
                                    .path()
                                    .to_owned();
                                let job: laravel_rust_graphql_server::AsyncPromise =
                                    Box::pin(async move { Ok(json!(path)) });
                                Ok(job)
                            })
                        }),
                )
                .unwrap();
                api.register(router).unwrap();
            });
        })
        .create();
    app.post("/graphql")
        .json(json!({"query":"{x}"}))
        .await
        .assert_ok()
        .assert_json(json!({"data":{"x":"/graphql"}}));
}
#[tokio::test]
async fn siblings() {
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let s = Builder::default()
        .sdl("type Query{x:Int}")
        .resolve_async("Query.x", move |_| {
            let barrier = barrier.clone();
            Box::pin(async move {
                barrier.wait().await;
                Ok(json!(1))
            })
        })
        .build()
        .unwrap();
    let r = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        s.execute_async(Request::new("{b:x a:x}")),
    )
    .await
    .unwrap();
    assert_eq!(r.to_string(), r#"{"data":{"b":1,"a":1}}"#);
}

#[tokio::test]
async fn validation_and_policy() {
    use laravel::validation::{Rule, Rules};
    let mut registry = GraphQL::new(Config::default());
    let mut b = Bindings::default();
    b.fields.insert(
        "Query.input".into(),
        FieldConfig {
            laravel_rules: Some(Arc::new(Rules::new().field("label", [Rule::required()]))),
            validation_attributes: [("label".into(), "title".into())].into(),
            messages: [("label".into(), "Missing :attribute".into())].into(),
            ..Default::default()
        },
    );
    b.fields.insert(
        "Query.secret".into(),
        FieldConfig {
            authorize: Some(Arc::new(|_| false)),
            authorization_message: Some("Denied".into()),
            ..Default::default()
        },
    );
    registry
        .add_schema(
            "default",
            b,
            Builder::default()
                .sdl("type Query { input(label:String):String secret:String }")
                .defer("Query.secret", |_| unreachable!()),
        )
        .unwrap();
    let out = registry
        .query_async("", Request::new("{ input secret }"))
        .await
        .unwrap();
    assert_eq!(
        out["errors"][0]["extensions"]["validation"]["label"][0],
        "Missing title"
    );
    assert_eq!(out["errors"][1]["message"], "Denied");
}

#[tokio::test]
async fn cancellation() {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Pending(Arc<AtomicBool>);
    impl Drop for Pending {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed)
        }
    }
    let flag = Arc::new(AtomicBool::default());
    let dropped = flag.clone();
    let schema = Builder::default()
        .sdl("type Query { wait:Int }")
        .resolve_async("Query.wait", move |_| {
            let pending = Pending(flag.clone());
            Box::pin(async move {
                let _task = pending;
                std::future::pending().await
            })
        })
        .build()
        .unwrap();
    let response = tokio::time::timeout(
        std::time::Duration::from_millis(10),
        schema.execute_async(Request::new("{wait}")),
    )
    .await;
    assert!(response.is_err());
    assert!(dropped.load(Ordering::Relaxed));
}
