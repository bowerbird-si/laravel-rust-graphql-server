//! Exercise the real Laravel router and file extractor without a network listener.
use laravel::{
    Application,
    config::Env,
    crypt::{Cipher, Encrypter},
    http::client::Attachment,
    testing::MakesHttpRequests,
};
use laravel_rust_graphql_server::{
    Builder, Error, Upload,
    provider::{Bindings, Config, GraphQL, SchemaConfig},
    provider::{RequestContext, auth_user},
    upload_route_with,
};
use serde_json::{Value, json};
#[tokio::test]
async fn multipart() {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_config(|config, _| {
            config.app.key = Some(Encrypter::generate_key(Cipher::Aes256Cbc));
        })
        .with_services(|app| {
            app.instance(Users);
        })
        .with_auth(|auth, _| {
            auth.session::<Users>();
        })
        .with_routing(|routing, _| {
            routing.routes(|router| {
                let schema = Builder::default()
                    .sdl("scalar Upload type Query{number:Int} type Mutation{size(file:Upload!):Int}")
                    .policy("Mutation.size", |f| {
                        Ok(f.context::<RequestContext>().is_some_and(|ctx| {
                            ctx.request.uri().path() == "/upload" && ctx.user::<Member>().is_some()
                        }))
                    })
                    .resolve("Mutation.size", |f| {
                        let upload = f
                            .context::<Upload>()
                            .ok_or_else(|| Error::Internal("expected upload".into()))?;
                        Ok(json!(upload.file.size()))
                    })
                    .build()
                    .unwrap();
                upload_route_with(router, "/upload", schema, vec![auth_user::<Member>()]);
                let mut config = Config::default();
                config.schemas.insert(
                    "default".into(),
                    SchemaConfig {
                        method: vec!["POST".into(), "GET".into()],
                        ..Default::default()
                    },
                );
                let mut api = GraphQL::new(config);
                api.add_schema(
                    "default",
                    Bindings::default(),
                    Builder::default()
                        .sdl("type Query {number:Int}")
                        .resolve("Query.number", |_| Ok(json!(4))),
                )
                .unwrap();
                api.register(router).unwrap();
            });
        })
        .create();
    let reference: Vec<Value> = include_str!("../../../tests/reference/transport.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    app.get("/graphql?query=%7Bnumber%7D")
        .await
        .assert_ok()
        .assert_json(reference[0][1].clone());
    app.post("/graphql/default")
        .json(json!({"query":"{number}"}))
        .await
        .assert_ok()
        .assert_json(reference[2][1].clone());
    app.post("/upload")
        .acting_as(&Member)
        .form([
            (
                "operations",
                r#"{"query":"mutation($x:Upload!){size(file:$x)}","variables":{"x":null}}"#,
            ),
            ("map", r#"{"0":["variables.x"]}"#),
        ])
        .attach("0", Attachment::from_data(b"tea".as_slice(), "data.txt"))
        .await
        .assert_ok()
        .assert_json(reference[10][1].clone());
}

use laravel::{
    auth::{Authenticatable, UserProvider},
    hash::PasswordHash,
};
#[derive(Clone)]
struct Member;
impl Authenticatable for Member {
    type Id = u64;
    fn auth_id(&self) -> u64 {
        7
    }
    fn auth_password(&self) -> Option<&PasswordHash> {
        None
    }
    fn remember_token(&self) -> Option<&str> {
        None
    }
}
#[derive(Default)]
struct Users;
impl UserProvider for Users {
    type User = Member;
    async fn find(&self, id: &u64) -> laravel::Result<Option<Member>> {
        Ok((*id == 7).then_some(Member))
    }
    async fn find_for_login(&self, _: &str) -> laravel::Result<Option<Member>> {
        Ok(None)
    }
    async fn update_password(&self, _: &Member, _: &PasswordHash) -> laravel::Result<()> {
        Ok(())
    }
    async fn update_remember_token(&self, _: &Member, _: &str) -> laravel::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn csrf_guard() {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_config(|config, _| {
            config.app.key = Some(Encrypter::generate_key(Cipher::Aes256Cbc));
        })
        .with_routing(|routing, _| {
            routing.routes(|router| {
                let mut config = Config::default();
                config.schemas.insert(
                    "default".into(),
                    SchemaConfig {
                        csrf_guard: true,
                        method: vec!["GET".into(), "POST".into()],
                        ..Default::default()
                    },
                );
                let mut api = GraphQL::new(config);
                api.add_schema(
                    "default",
                    Bindings::default(),
                    Builder::default()
                        .sdl("type Query{x:Int}")
                        .resolve("Query.x", |_| Ok(json!(1))),
                )
                .unwrap();
                api.register(router).unwrap();
            });
        })
        .create();
    app.get("/graphql?query=%7Bx%7D")
        .await
        .assert_json(json!({"message":"GET requests are not allowed by CSRF guard"}));
    app.post("/graphql")
        .json(json!({"query":"{x}"}))
        .await
        .assert_ok()
        .assert_json(json!({"data":{"x":1}}));
}

#[tokio::test]
async fn schema_uploads() {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_config(|config, _| {
            config.app.key = Some(Encrypter::generate_key(Cipher::Aes256Cbc));
        })
        .with_routing(|routing, _| {
            routing.routes(|router| {
                let mut config = Config::default();
                config.schemas.insert("default".into(), SchemaConfig {
                    max_upload_bytes: 6 << 20,
                    max_upload_files: 2,
                    ..Default::default()
                });
                let mut api = GraphQL::new(config);
                let builder = Builder::default()
                    .sdl("scalar Upload input Input{file:Upload!} type Query{x:Int} type Mutation{size(files:[Upload!],input:Input):Int}")
                    .resolve("Mutation.size", |f| {
                        let uploads = f.context::<Upload>().unwrap();
                        let a = uploads.get(&f.arguments["files"][0]).unwrap();
                        let b = uploads.get(&f.arguments["input"]["file"]).unwrap();
                        Ok(json!(a.size()+b.size()))
                    });
                api.add_schema("default", Bindings::default(), builder).unwrap();
                api.register(router).unwrap();
            });
        }).create();
    let ops = r#"{"query":"mutation($x:[Upload!],$y:Input){size(files:$x,input:$y)}","variables":{"x":[null],"y":{"file":null}}}"#;
    for path in ["/graphql", "/graphql/default"] {
        app.post(path)
            .form([
                ("operations", ops),
                ("map", r#"{"0":["variables.x.0"],"1":["variables.y.file"]}"#),
            ])
            .attach("0", Attachment::from_data(vec![1u8; 5 << 20], "large.txt"))
            .attach("1", Attachment::from_data(b"abc".as_slice(), "a.txt"))
            .await
            .assert_ok()
            .assert_json(json!({"data":{"size":5242883}}));
    }
    for extra in ["1", "10", "unknown"] {
        app.post("/graphql")
            .form([
                ("operations", ops),
                ("map", r#"{"0":["variables.x.0","variables.y.file"]}"#),
            ])
            .attach("0", Attachment::from_data(b"abc".as_slice(), "a.txt"))
            .attach(extra, Attachment::from_data(b"abc".as_slice(), "b.txt"))
            .await
            .assert_json(json!({"errors":[{"message":"Invalid upload."}]}));
    }
}
