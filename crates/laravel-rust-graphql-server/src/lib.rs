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
        async move { Json(provider::serve(&server, provider::RequestContext::new(request),2<<20,10).await) }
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

/// Laravel fields for the GraphQL multipart request specification.
#[derive(serde::Deserialize, laravel::validation::Validate)]
#[serde(deny_unknown_fields)]
#[validate(anyone)]
pub struct UploadForm {
    #[validate(required)]
    operations: String,
    #[validate(required)]
    map: String,
    #[serde(rename = "0")]
    file0: Option<laravel::http::UploadedFile>,
    #[serde(rename = "1")]
    file1: Option<laravel::http::UploadedFile>,
    #[serde(rename = "2")]
    file2: Option<laravel::http::UploadedFile>,
    #[serde(rename = "3")]
    file3: Option<laravel::http::UploadedFile>,
    #[serde(rename = "4")]
    file4: Option<laravel::http::UploadedFile>,
    #[serde(rename = "5")]
    file5: Option<laravel::http::UploadedFile>,
    #[serde(rename = "6")]
    file6: Option<laravel::http::UploadedFile>,
    #[serde(rename = "7")]
    file7: Option<laravel::http::UploadedFile>,
    #[serde(rename = "8")]
    file8: Option<laravel::http::UploadedFile>,
    #[serde(rename = "9")]
    file9: Option<laravel::http::UploadedFile>,
}

/// The first mapped part and a lookup for every file in this operation.
pub struct Upload {
    /// First variable path, without the variables prefix.
    pub variable: String,
    /// First uploaded file for single-file resolvers.
    pub file: laravel::http::UploadedFile,
    files: std::collections::HashMap<String, laravel::http::UploadedFile>,
}
impl Upload {
    /// Resolve a coerced argument or nested input value to the corresponding file.
    pub fn get(&self, argument: &Value) -> Option<&laravel::http::UploadedFile> {
        self.files.get(argument.as_str()?)
    }
}

fn bind_upload(vars: &mut Value, path: &str, token: &str) -> Option<()> {
    let mut target = vars;
    for key in path.strip_prefix("variables.")?.split('.') {
        if key.is_empty() {
            return None;
        }
        target = match target {
            Value::Object(o) => o.get_mut(key)?,
            Value::Array(a) => {
                let i = key.parse::<usize>().ok()?;
                if i.to_string() != key {
                    return None;
                }
                a.get_mut(i)?
            }
            _ => return None,
        };
    }
    if !target.is_null() {
        return None;
    }
    *target = json!(token);
    Some(())
}

impl UploadForm {
    fn operation(self, bytes: usize, count: usize) -> Option<Request> {
        if self.operations.len() > 262144 || self.map.len() > 4096 {
            return None;
        }
        let mut req: Request = serde_json::from_str(&self.operations).ok()?;
        let mut mapping: std::collections::BTreeMap<String, Vec<String>> =
            serde_json::from_str(&self.map).ok()?;
        if mapping.is_empty() || mapping.len() > count {
            return None;
        }
        let mut available = bytes.checked_sub(self.operations.len() + self.map.len())?;
        let mut files = std::collections::HashMap::new();
        let mut first = None;
        for (index, file) in [
            self.file0, self.file1, self.file2, self.file3, self.file4, self.file5, self.file6, self.file7,
            self.file8, self.file9,
        ]
        .into_iter()
        .enumerate()
        {
            let Some(file) = file else { continue };
            available = available.checked_sub(usize::try_from(file.size()).ok()?)?;
            let paths = mapping.remove(&index.to_string())?;
            let variable = paths.first()?.strip_prefix("variables.")?;
            first.get_or_insert_with(|| (variable.to_owned(), file.clone()));
            let token = laravel::str::random(32);
            for path in paths {
                bind_upload(&mut req.variables, &path, &token)?
            }
            files.insert(token, file);
        }
        if !mapping.is_empty() {
            return None;
        }
        let (variable, file) = first?;
        Some(req.context(Upload {
            variable,
            file,
            files,
        }))
    }
}
pub(crate) async fn multipart(
    server: &Server,
    ctx: provider::RequestContext,
    bytes: usize,
    count: usize,
) -> Value {
    if let Ok(form) = ctx.request.validate::<UploadForm>().await
        && let Some(req) = form.operation(bytes, count)
    {
        return server.post_operation(req.extra_context(ctx)).await;
    }
    json!({"errors":[{"message":"Invalid upload."}]})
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
    let server = Arc::new(Server::new(schema.introspection(false)));
    let mut run: provider::Handler = Arc::new(move |ctx| {
        let server = server.clone();
        Box::pin(async move { multipart(&server, ctx, 2 << 20, 10).await })
    });
    for layer in middleware.into_iter().rev() {
        run = layer(run)
    }
    router.post(path, move |request: HttpRequest| {
        let run = run.clone();
        async move { Json(run(provider::RequestContext::new(request)).await) }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upload_mapping() {
        let mut vars = json!({"x":[null,{"file":null}],"y":1});
        for path in [
            "x.00",
            "x.+0",
            "x.-1",
            "x.2",
            "x.1",
            "x.1.missing",
            "x.0.file",
            "y",
            "",
        ] {
            assert!(bind_upload(&mut vars, &format!("variables.{path}"), "a").is_none())
        }
        for path in ["variables.x.0", "variables.x.1.file"] {
            assert!(bind_upload(&mut vars, path, "a").is_some());
            assert!(bind_upload(&mut vars, path, "b").is_none())
        }
        assert_eq!(vars["x"], json!(["a",{"file":"a"}]));
    }
}
