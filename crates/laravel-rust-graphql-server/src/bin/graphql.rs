//! Publish configuration or generate Laravel GraphQL declarations.
use laravel_rust_graphql_server::provider::{Config, make};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [cmd, path] if cmd == "publish" => Config::publish(path)?,
        [cmd, name] => {
            make("src/graphql", cmd, name, false)?;
        }
        [cmd, name, flag] if flag == "--oneof" => {
            make("src/graphql", cmd, name, true)?;
        }
        _ => return Err("usage: graphql publish PATH | graphql make:graphql:KIND NAME [--oneof]".into()),
    }
    Ok(())
}
