# 0003. Request context and execution order

Accepted on 2026-12-30.

The Laravel request can be held by an owned `Arc`. The normal routes pass it to
each field through `RequestContext`. The application's user type is generic, so
the authentication middleware resolves that type with Laravel's guard. Direct
execution still accepts an application-defined context.

Resolvers and policies may borrow the field for a boxed future. The request
future owns the work and polls it on the caller's runtime. Dropping the future
drops the queue and pending fields. Synchronous callbacks run to completion.
Use the synchronous entry point only with callbacks that need no async runtime.
Multipart requests on schema routes supply both `Upload` and `RequestContext` and use the schema middleware. The separate `upload_route_with` helper remains available.

One queue serves all list rows and object branches in an operation. Ready fields
run before the next deferred wave. Response keys keep document order. Top-level
mutations run serially. Policies are bound separately from resolver functions at
schema construction so the same checks cover implicit and deferred fields.
