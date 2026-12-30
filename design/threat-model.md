# Request boundary

Schemas and resolver code belong to the application. Documents, operation names,
variables, aliases, persisted identifiers and uploads come from clients.
Bound HTTP reads before decoding. Limit syntax and expanded selections before
validation. Check permission for each resolved field. Do not pass client field
names directly to SQL. Use an application mapping. Keep internal failures private.
Applications own timeouts, authentication, rate limiting, storage and file checks.
