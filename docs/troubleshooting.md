# Troubleshooting

Start with the error location in the query and use the response path to identify the resolver that failed.

## Internal server error

A resolver failed or returned null for a required field. Check the server logs.
A non-null error propagates to the nearest nullable parent. If it reaches the root,
the response can contain only the errors array.

## Request limit exceeded.

Reduce repeated selections or split the request. Check the [limit table](security.md)
before increasing the allowed query depth or complexity.

## PersistedQueryNotFound

Send the source text and its SHA-256 hash together once. Reuse the hash with the same
schema while the cache entry exists. The cache belongs to the application.
