//! Laravel adapter for rebing/graphql-laravel 10.3.0 (MIT).
#![forbid(unsafe_code)]
#![deny(missing_docs)]
pub use laravel_rust_graphql_server_core::*;
pub mod provider;

use laravel::{
    http::{Json, Request as HttpRequest},
    routing::Router,
};
use serde_json::{Value, json};
use std::sync::Arc;

/// Register a Rebing schema at /graphql or /graphql/name. Use "default" for the root.
pub fn route(router: &mut Router, name: &str, schema: Schema) {
    let path = if name.is_empty() || name == "default" {
        "/graphql".to_string()
    } else {
        format!("/graphql/{name}")
    };
    register(router, &path, Server::new(schema.introspection(false)));
}

/// Register a configured StandardServer on a POST route.
pub fn register(router: &mut Router, path: &str, server: Server) {
    let server = Arc::new(server);
    router.post(path, move |request: HttpRequest| {
        let server = server.clone();
        async move { Json(provider::serve(&server, provider::RequestContext::new(request)).await) }
    });
}

/// Apply an allowlist to selected fields and always load the record key.
pub fn columns(field: &Field<'_>, key: &'static str, allowed: &[(&str, &'static str)]) -> Vec<&'static str> {
    let mut columns = vec![key];
    for item in field.selection {
        if let Some((_, column)) = allowed.iter().find(|(name, _)| *name == item.name())
            && !columns.contains(column)
        {
            columns.push(*column)
        }
    }
    columns
}

/// Return the Rebing authorization category when access is denied.
pub fn authorize(allowed: bool) -> Result<(), Error> {
    if allowed {
        Ok(())
    } else {
        Err(Error::Client(
            "Unauthorized".into(),
            json!({"category":"authorization"}),
        ))
    }
}

/// Convert a nonempty Laravel validation message map to a Rebing field error.
pub fn validate(messages: Value) -> Result<(), Error> {
    if messages.as_object().is_some_and(|m| m.is_empty()) {
        Ok(())
    } else {
        Err(Error::Client(
            "validation".into(),
            json!({"category":"validation","validation":messages}),
        ))
    }
}

/// Declare length-aware, simple and cursor pagination types for one item.
pub fn pagination(item: &str) -> String {
    format!("type {item}Pagination {{ data: [{item}!]! total: Int! per_page: Int! current_page: Int! from: Int to: Int last_page: Int! has_more_pages: Boolean! }}
 type {item}SimplePagination {{ data: [{item}!]! per_page: Int! current_page: Int! from: Int to: Int has_more_pages: Boolean! }}
 type {item}CursorPagination {{ data: [{item}!]! per_page: Int! previous_cursor: String next_cursor: String }}")
}

/// Multipart fields for a single upload in part zero. Laravel validates the file size.
#[derive(serde::Deserialize, laravel::validation::Validate)]
#[validate(anyone)]
pub struct UploadForm {
    #[validate(required)]
    operations: String,
    #[validate(required)]
    map: String,
    #[serde(rename = "0")]
    #[validate(required, max_kilobytes(2048))]
    file: laravel::http::UploadedFile,
}

/// Request context set by [upload_route]. Check the variable before using the file.
pub struct Upload {
    /// Variable name without the dollar sign.
    pub variable: String,
    /// Temporary file managed by the Laravel request.
    pub file: laravel::http::UploadedFile,
}
fn upload_request(operations: &str, map: &str) -> Option<(Request, String)> {
    if operations.len() > 262144 || map.len() > 4096 {
        return None;
    }
    let mut req: Request = serde_json::from_str(operations).ok()?;
    let mapping: Value = serde_json::from_str(map).ok()?;
    if mapping.as_object()?.len() != 1 {
        return None;
    }
    let [path] = mapping["0"].as_array()?.as_slice() else {
        return None;
    };
    let name = path.as_str()?.strip_prefix("variables.")?;
    if name.contains('.') || !req.variables.get(name)?.is_null() {
        return None;
    }
    req.variables[name] = json!(name);
    Some((req, name.into()))
}

impl UploadForm {
    fn operation(self) -> Option<Request> {
        let (req, variable) = upload_request(&self.operations, &self.map)?;
        Some(req.context(Upload {
            variable,
            file: self.file,
        }))
    }
}

/// Register a separate multipart route. Read the file with `field.context::<Upload>()`.
pub fn upload_route(router: &mut Router, path: &str, schema: Schema) {
    upload_route_with(router, path, schema, vec![]);
}

/// Register an upload route with the same execution middleware as a named schema.
pub fn upload_route_with(
    router: &mut Router,
    path: &str,
    schema: Schema,
    middleware: Vec<provider::Middleware>,
) {
    use laravel::validation::ValidRequest;
    let schema = Arc::new(schema.introspection(false));
    router.post(path, move |input: ValidRequest<UploadForm>| {
        let schema = schema.clone();
        let middleware = middleware.clone();
        async move {
            let (form, request) = input.into_parts();
            let operation = std::sync::Mutex::new(form.operation());
            let mut run: provider::Handler = Arc::new(move |ctx| {
                let schema = schema.clone();
                let req = operation.lock().ok().and_then(|mut slot| slot.take());
                Box::pin(async move {
                    match req {
                        Some(req) => schema.execute_async(req.extra_context(ctx)).await,
                        None => json!({"errors":[{"message":"Invalid upload."}]}),
                    }
                })
            });
            for layer in middleware.into_iter().rev() {
                run = layer(run)
            }
            Json(run(provider::RequestContext::new(request)).await)
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_mapping() {
        let operations = r#"{"query":"mutation($file:Upload!){send(file:$file)}","variables":{"file":null}}"#;
        let (req, name) = upload_request(operations, r#"{"0":["variables.file"]}"#).unwrap();
        assert_eq!(name, "file");
        assert_eq!(req.variables["file"], name);
        for mapping in [
            r#"{"0":["variables.other"]}"#,
            r#"{"0":["variables.file","variables.file"]}"#,
            r#"{"0":["variables.file.data"]}"#,
        ] {
            assert!(upload_request(operations, mapping).is_none());
        }
        assert!(upload_request(&operations.replace("null", "1"), r#"{"0":["variables.file"]}"#).is_none());
    }
}
