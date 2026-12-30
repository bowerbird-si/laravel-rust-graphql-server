//! Compare ordered execution, schema print and introspection against the PHP stream.
use laravel_rust_graphql_server_core::{Builder, Error, Request};
use serde_json::{Value, json};
use std::io::{self, BufRead};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    for line in io::stdin().lock().lines() {
        let case: Value = serde_json::from_str(&line?)?;
        let mut builder = Builder::default()
            .sdl(case["schema"].as_str().ok_or("schema")?)
            .defer("Query.delayed", |_| Ok(Box::new(|| Ok(json!("later")))))
            .resolve("Query.fail", |_| Err(Error::Internal("private".into())));
        for key in ["Query.echo", "Mutation.echo"] {
            builder = builder.resolve(key, |f| Ok(f.arguments["filter"]["key"].clone()));
        }
        if let Some(row) = case["row"].as_str() {
            builder = Builder::default()
                .sdl(case["schema"].as_str().ok_or("schema")?)
                .policy(&format!("{row}.guarded"), |f| Ok(f.parent["allowed"] == true))
                .resolve(&format!("{row}.guarded"), |f| Ok(f.parent["value"].clone()))
                .defer(&format!("{row}.deferred"), |f| {
                    let v = f.parent["value"].clone();
                    Ok(Box::new(move || Ok(v)))
                })
                .resolve(&format!("{row}.echo"), |f| Ok(f.arguments["n"].clone()));
        }
        let schema = builder.build()?;
        let mut req: Request = serde_json::from_value(case.clone())?;
        req.root = case["root"].clone();
        let response = schema.execute(req);
        let meta = schema.execute(Request::new(case["intro"].as_str().ok_or("intro")?));
        println!("{}", json!([response, schema.sdl(), meta]));
    }
    Ok(())
}
