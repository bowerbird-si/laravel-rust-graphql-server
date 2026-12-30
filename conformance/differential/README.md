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

For the second corpus, replace the generator command with
`python3 conformance/differential/generate.py 20000 callbacks`. Seeds 30000 through
49999 vary list shape, output types, fragments, directives, aliases, nullable
values and the order of ordinary, private and deferred fields. PHP implements
the privacy decision inside the field closure. Run
`php conformance/differential/deferred.php` for the separate nested-list example.
The first array contains the number of rows in each flush. The native
`nested_lists` and `TestNestedLists` tests check the same single flush of three rows.

Regenerate the class inventory and both parity matrices from the Rust checkout
with `python3 conformance/parity.py ../laravel-go-graphql-server`. The inventory
reads declared public methods from both locked PHP source trees. Review changes
in `conformance/classes.tsv` whenever a declaration is added or removed.

Use the optional third argument for a different seed range. For example, run
`python3 conformance/differential/generate.py 20000 original 90000` and repeat
with `callbacks`. The latter adds 30,000 to the offset. The command
`python3 conformance/differential/generate.py 1200 complexity 90000` generates
eight argument shapes with a complexity ceiling of 100. It varies argument,
operation and nested input defaults, including explicit overrides. Each driver
sums the two effective page sizes in both the resolver and the complexity function.
