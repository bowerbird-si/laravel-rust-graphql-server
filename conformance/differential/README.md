# Compare the two executors with PHP

Install the locked dependencies in `conformance/php` with Composer. Run from
the Rust package root, with the Go checkout alongside it. Use a temporary
directory for the streams. Each line contains the execution result, the
printed SDL and a second result selecting the query root and the name and
kind of every introspection type. The reference uses compact UTF-8 JSON with
unescaped slashes. The comparison preserves key order.

```sh
set -eu
d=$(mktemp -d)
trap 'rm -rf "$d"' EXIT
python3 conformance/differential/generate.py > "$d/input"
php conformance/differential/reference.php < "$d/input" > "$d/php"
cargo run -p laravel-rust-graphql-server-core --example differential < "$d/input" > "$d/rust"
(cd ../laravel-go-graphql-server && go run ./internal/differential) < "$d/input" > "$d/go"
cmp "$d/php" "$d/rust"
cmp "$d/php" "$d/go"
```

The seeded generator varies types and selections together. It uses a family
of related schemas and twenty operation variants. It covers list and object
completion, abstract types, input defaults, enums, a pass-through scalar,
variables, aliases, named and inline fragments, directives, mutations,
nulls, exceptions, deferred fields and invalid syntax and arguments.
It does not generate arbitrary graphs, custom scalar implementations,
arbitrary execution schedules, every validation rule, HTTP or application
middleware. The validation corpus and transport tests are separate.
