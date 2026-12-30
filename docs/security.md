# Security

Set transport limits before the framework buffers a request and authorize every field that can return private data.

## Default limits

| Resource | Ceiling |
| --- | ---: |
| HTTP body or GET parameters | 256 KiB |
| Query source | 64 KiB |
| Encoded variables | 64 KiB |
| Parser tokens | 4,096 |
| Parser nesting and selection traversal | 48 |
| Field depth | 13 |
| Complexity per HTTP request, one per expanded field | 500 |
| Field visits across the document | 1,000 |
| Aliases | 100 |
| Named spread visits | 128 |
| Selection work including repeated response keys | 4,096 |
| Execution work per HTTP request | 1,000,000 units |
| Introspection work per HTTP request | 2,000,000 separate units |
| Batch length when enabled | 10 |
| Validation work | 32,768 units |
| Document or execution errors | 100 |
| Variable errors | 50 plus the stop message |

Execution counts reachable fragment selections. Each repeated response key adds the
number of previous visits in its selection set to the work count. Batch entries share the validation, execution, introspection and complexity allowances in request order.
Use `execution_budget` and `query_max_complexity` to configure the shared limits.
Set `introspection_budget` separately. Exhausting it leaves ordinary fields available in later entries.
The core permits introspection. The default Laravel routes disable `__type` and `__schema`.
Debug output, batching and persisted queries start disabled.

The execution budget counts selections, argument processing, list elements and
value copies. Configure `execution_budget` on a schema. Size page limits separately.
Depth accepts 1 through 32 and complexity accepts 1 through 1,000. Set
`max_batch_size` from 1 through 10. Trusted application SDL retains the nesting
limit without the request byte or token ceiling.

Enable `csrf_guard` on cookie-authenticated schemas. The default guard rejects GET,
checks Fetch Metadata first and otherwise requires a custom header such as
`X-Requested-With` or a non-simple media type. Set the application's CORS policy
before accepting browser requests. Use framework middleware on separate upload routes.
Enable `reject_unused_variables` to reject values with no variable declaration.

Set `query_id_prefix` to a nonempty, schema-specific namespace to load named
documents from the cache. It is independent of automatic persisted queries (APQ).
These ports store verified APQ documents after successful execution. Rebing stores
them after validation. Supply a store factory when using `apq_driver` and `apq_ttl`
(seconds). Set response headers with `headers` and indentation with `pretty_json`.

Field policies run before resolution, including deferred work. Interface policies
also apply to implementing objects. An unknown binding fails schema construction.
Internal errors go to the application log with a field path. Keep log access private.
Custom formatters process public errors, and the errors handler receives the list.

## Application policy

Use trusted schema definitions. Apply timeouts, origin and CSRF checks, authentication and
per-user rate limits outside the executor. Bound resolver output and database page sizes.
Only expose messages that a client may read. Keep debug off outside local development.
Use a bounded, schema-specific cache with an expiry for automatic persisted queries.
A document hash identifies a document. Always check the current user's permissions.
Map selected names to known database columns and enforce permissions in the resolver.

Report concerns through the [security policy](../SECURITY.md).

The schema settings `max_upload_bytes` and `max_upload_files` default to 2 MiB
and ten files. Set a file count from 1 to 10. For a 5 MiB file, allow 6 MiB
(6291456 bytes) for the upload and its metadata. Framework limits still apply.
Rust counts file data, operations and mapping. Laravel also limits the entire form.
Require a file from the request, inspect its contents and choose your own storage name.
