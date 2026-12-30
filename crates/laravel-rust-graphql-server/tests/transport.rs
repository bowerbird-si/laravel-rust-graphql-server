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
    upload_route,
};
use serde_json::{Value, json};
#[tokio::test]
async fn multipart() {
    let app = Application::configure()
        .replace_env(Env::default())
        .with_config(|config, _| {
            config.app.key = Some(Encrypter::generate_key(Cipher::Aes256Cbc));
        })
        .with_routing(|routing, _| {
            routing.routes(|router| {
                let schema = Builder::default()
                    .sdl("scalar Upload type Query{number:Int} type Mutation{size(file:Upload!):Int}")
                    .resolve("Mutation.size", |f| {
                        let upload = f
                            .context::<Upload>()
                            .ok_or_else(|| Error::Internal("expected upload".into()))?;
                        Ok(json!(upload.file.size()))
                    })
                    .build()
                    .unwrap();
                upload_route(router, "/upload", schema);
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
