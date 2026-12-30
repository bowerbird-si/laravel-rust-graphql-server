# Migrating from PHP

Map a PHP schema to a Rust schema, then replay your client requests against both versions before switching traffic.

```php
$schema = GraphQL\Utils\BuildSchema::build('type Query { greeting: String! }');
$result = GraphQL\GraphQL::executeQuery($schema, '{ greeting }', ['greeting' => 'Hello']);
```

The [quick start](getting-started.md) performs the same operation in Rust.

| PHP | Rust |
| --- | --- |
| BuildSchema::build | Schema::new |
| GraphQL::executeQuery | Schema::execute |
| SchemaPrinter::doPrint | Schema::sdl |
| GraphQLController | route |
| QueryDepth and QueryComplexity | Schema::limits |


## Move a Rebing query

This query returns a constant string. Replace the resolver body with the application lookup.

```php
use GraphQL\Type\Definition\Type;
use Rebing\GraphQL\Support\Query;

final class Greeting extends Query
{
    protected $attributes = ['name' => 'greeting'];

    public function type(): Type
    {
        return Type::nonNull(Type::string());
    }

    public function resolve(): string
    {
        return 'Hello';
    }
}
```

In a Laravel routes function, bind the query and register the schema.

```rust
use laravel::routing::Router;
use laravel_rust_graphql_server::{Builder, provider::*};
use std::sync::Arc;

fn graphql_routes(router: &mut Router) -> Result<(), String> {
    let mut api = GraphQL::new(Config::default());
    let mut bindings = Bindings::default();
    bindings.queries.insert("greeting".into(), FieldConfig {
        signature: ": String!".into(),
        resolve: Some(Arc::new(|_| Ok("Hello".into()))),
        ..Default::default()
    });
    api.add_schema("default", bindings, Builder::default())?;
    api.register(router)
}
```

POST `{"query":"{ greeting }"}` as JSON to `/graphql` or `/graphql/default`.
The response is `{"data":{"greeting":"Hello"}}`. Each additional schema gets
its own route, middleware and persisted query store.

## Bind application behavior

A privacy predicate returning false resolves to null. Authorization runs before
validation. Rules receive public input names. Apply a dotted alias such as
`users.*.email` to rename a nested key after validation. Message overrides are
indexed by input path. Return `__typename` on interface and union objects.
Keep request-specific authorization and data loaders out of the schema registry.

Rust binds multipart parts numbered 0 through 9 to variables, list entries and input fields.
