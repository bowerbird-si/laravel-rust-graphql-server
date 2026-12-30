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

The ports use native resolvers and request limits. They do not run PHP service providers,
Artisan generators, tracing drivers or promise adapters. Use the framework router and
application middleware. Default validation covers executable documents, but messages,
suggestions, ordering and positions can differ for invalid requests. Schema printing
uses the native formatter. There is no subscription transport.

Use JSON objects for resolver results and return `__typename` on interface and union
values. Start with one schema and keep the default limits during migration.
Test your own custom scalar conversions, authorization errors and validation messages.

The multipart adapter accepts one file per request on a dedicated route. Split a
multi-file mutation or upload to application storage first. Resolve list data in
one application call before returning it. Deferred promises do not cross requests.

When a subscription root field appears both directly and through a fragment, the
native validator can reject a document that PHP treats as one merged root field.
Keep one occurrence of the root field and place fragments below it.
