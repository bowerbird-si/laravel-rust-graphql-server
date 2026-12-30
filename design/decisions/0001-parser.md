# Use a parser with a typed document and separate validation

Superseded by [decision 0002](0002-engine.md).

The PHP reference is webonyx/graphql-php 15.54.6 (MIT, 870d7bc33ddcf11f1bd91d1a45a5548fa5f2b86b).
We need source positions, SDL and executable documents before invoking application code.

Rust uses apollo-compiler 1.34 (MIT or Apache-2.0, December 2026).
Its parser exposes recursion and token limits. The compiler retains spans, validates
against SDL and supports introspection. It pulls in apollo-parser, rowan, ariadne,
futures and JSON and collection support. async-graphql-parser 7.2.1 has fewer
direct dependencies but needs a separate validator. Juniper's typed schema macros
would require another representation for runtime SDL.

Go uses gqlparser v2.5.67 (MIT, December 2026). It offers token limits, SDL,
positions, validation rules and variable coercion. Its validator uses levenshtein
for suggestions. gqlgen uses the same parser but generates application code.
graphql-go's execution API would give us less control over error formatting.

Writing both grammars again would duplicate block string, escape, number and
source location handling. Keep request budgets and response policy in the ports.
A token ceiling alone does not bound fragment expansion, list results or batch cost.
Compare decoded JSON with PHP, including omitted keys and ordered errors.
