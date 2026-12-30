# Translate the GraphQL engine from PHP

The first implementation compared complete responses for 380 queries from the
webonyx validator tests. Native validators differed on 173 responses in Go and
212 in Rust. Differences included the set and order of secondary errors. Rust
also rejected a repeated subscription root that PHP merged.

Translate the language, type system, validation and execution layers from
webonyx/graphql-php 15.54.6 (MIT). Preserve source positions throughout and use
the PHP test inputs to check each layer. Move consumers to the translated API
as each layer becomes available. Remove the old parser and validator dependencies
once the last consumer moves. Keep transport and application policy separate.
