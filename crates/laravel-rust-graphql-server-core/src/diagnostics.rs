// Port of webonyx/graphql-php 15.54.6 validation diagnostics (MIT).
use super::{DiagnosticList, Schema, Value, json};
use apollo_compiler::parser::LineColumn;
use apollo_parser::{Lexer, TokenKind};

struct Source<'a> {
    tokens: Vec<(&'a str, LineColumn)>,
}

impl<'a> Source<'a> {
    fn new(text: &'a str) -> Self {
        let mut tokens = Vec::new();
        let mut pos = LineColumn { line: 1, column: 1 };
        let mut offset = 0;
        for token in Lexer::new(text).with_limit(4097).flatten() {
            for c in text[offset..token.index()].chars() {
                if c == '\n' {
                    pos.line += 1;
                    pos.column = 1
                } else {
                    pos.column += 1
                }
            }
            offset = token.index();
            if !matches!(
                token.kind(),
                TokenKind::Whitespace | TokenKind::Comment | TokenKind::Comma
            ) {
                tokens.push((token.data(), pos))
            }
        }
        Self { tokens }
    }
    fn get(&self, i: usize) -> &str {
        self.tokens.get(i).map_or("", |t| t.0)
    }
    fn previous(&self, i: usize, name: &str) -> Option<usize> {
        (0..i).rev().find(|j| self.get(*j) == name)
    }
    fn position(&self, i: usize) -> Option<LineColumn> {
        self.tokens.get(i).map(|t| t.1)
    }
}

pub(super) fn diagnostics(schema: &Schema, text: &str, list: DiagnosticList) -> Value {
    let src = Source::new(text);
    let mut errors: Vec<apollo_compiler::response::GraphQLError> = Vec::new();
    for diag in list.iter().take(100) {
        let mut error = diag.unstable_to_json_compat();
        let Some(pos) = error.locations.first().copied() else {
            errors.push(error);
            continue;
        };
        let i = src
            .tokens
            .partition_point(|(_, p)| (p.line, p.column) < (pos.line, pos.column));
        let msg = error.message.as_str();
        let parts: Vec<_> = msg.split('"').collect();
        let mut message = msg.replace(
            "is required, but it was not provided.",
            "is required but not provided.",
        );
        let mut locations = vec![pos];
        if let Some(reason) = msg.strip_prefix("syntax error: ") {
            let raw = text.split('\n').nth(pos.line.saturating_sub(1)).unwrap_or("");
            let found = raw
                .chars()
                .nth(pos.column.saturating_sub(1))
                .map_or_else(|| "<EOF>".to_owned(), |c| c.to_string());
            let mut at = pos;
            let detail = match reason {
                "unterminated string value" => {
                    at.column = raw.chars().count() + 1;
                    "Unterminated string.".into()
                }
                "Numbers must not have non-significant leading zeroes" => {
                    at.column += 1;
                    let digit = raw.chars().nth(pos.column).unwrap_or('0');
                    format!("Invalid number, unexpected digit after 0: \"{digit}\"")
                }
                "expected an Inline Fragment or a Fragment Spread" => {
                    let rest: String = raw.chars().skip(pos.column - 1).collect();
                    let after = rest.trim_start_matches("...").trim_start();
                    at.column += rest.chars().count() - after.chars().count();
                    format!(
                        "Expected {{, found {}",
                        after
                            .chars()
                            .next()
                            .map_or_else(|| "<EOF>".into(), |c| c.to_string())
                    )
                }
                "expected a Name"
                | "expected an Argument"
                | "expected at least one Selection in Selection Set"
                | "expected R_CURLY, got EOF" => format!("Expected Name, found {found}"),
                _ if reason.starts_with("Unexpected character ") => {
                    format!("Cannot parse the unexpected character \"{found}\".")
                }
                _ => reason.to_owned(),
            };
            return json!({"errors":[{"message":format!("Syntax Error: {detail}"),"locations":[at]}]});
        }
        if msg.starts_with("The schema has no ") && parts.len() > 1 {
            message = format!("Schema is not configured for {}s.", parts[1]);
        } else if msg.starts_with("There can be only one variable named ") {
            message = msg.replace("\"$", "\"");
            if let Some(j) = src.previous(i, "$") {
                locations = [src.position(j + 1), src.position(i + 1)]
                    .into_iter()
                    .flatten()
                    .collect()
            }
        } else if msg.starts_with("There can be only one ") && parts.len() > 1 {
            if let Some(j) = src.previous(i, parts[1])
                && let Some(first) = src.position(j)
            {
                locations.insert(0, first)
            }
        } else if msg.starts_with("The directive ") && msg.contains("can only be used once") {
            message = msg.replace("\"@", "\"");
            if let Some(j) = src.previous(i, src.get(i + 1))
                && let Some(first) = src.position(j.saturating_sub(1))
            {
                locations.insert(0, first)
            }
        } else if msg.starts_with("Unknown fragment ") {
            if let Some(name) = src.position(i + 1) {
                locations[0] = name
            }
        } else if msg.starts_with("Unknown argument ") && parts.len() > 3 {
            if let Some((parent, field)) = parts[3].split_once('.') {
                message = format!(
                    "Unknown argument \"{}\" on field \"{field}\" of type \"{parent}\".",
                    parts[1]
                )
            }
        } else if msg.starts_with("Int cannot represent value: ") {
            let value = msg.trim_start_matches("Int cannot represent value: ");
            let value = if value.starts_with("{\n") {
                value
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .replace(", }", " }")
            } else {
                value.to_string()
            };
            message = format!("Int cannot represent non-integer value: {value}");
        } else if src.get(i) == "$"
            && (msg.starts_with("Unknown type ") || msg.contains("cannot be non-input type"))
        {
            if let Some(ty) = src.position(i + 3) {
                locations[0] = ty
            }
        } else if msg.starts_with("Variable ") {
            if msg.contains(" used in position expecting type ") {
                if let Some(j) = (0..i)
                    .rev()
                    .find(|j| src.get(*j) == "$" && src.get(j + 1) == src.get(i + 1) && src.get(j + 2) == ":")
                    && let Some(first) = src.position(j)
                {
                    locations.insert(0, first)
                }
            } else if msg.contains("is not defined") {
                let j = (0..i)
                    .rev()
                    .find(|j| matches!(src.get(*j), "query" | "mutation" | "subscription"))
                    .unwrap_or(0);
                if let Some(op) = src.position(j) {
                    locations.push(op)
                }
            } else if msg.ends_with("is never used.")
                && let Some(j) = (0..i)
                    .rev()
                    .find(|j| matches!(src.get(*j), "query" | "mutation" | "subscription"))
                && src.get(j + 1) != "("
            {
                message = format!(
                    "{} in operation \"{}\".",
                    msg.trim_end_matches('.'),
                    src.get(j + 1)
                )
            }
        } else if msg.starts_with("Field ") && parts.len() > 3 {
            if msg.contains("must not have a selection") {
                message = format!(
                    "Field \"{}\" of type \"{}\" must not have a sub selection.",
                    parts[1], parts[3]
                );
                if let Some(j) = (i..src.tokens.len()).find(|j| src.get(*j) == "{")
                    && let Some(p) = src.position(j)
                {
                    locations[0] = p
                }
            } else if msg.contains("must have a selection of subfields")
                && let Some(field) = schema
                    .parsed
                    .types
                    .get(parts[3])
                    .and_then(|d| d.as_object())
                    .and_then(|o| o.fields.get(parts[1]))
            {
                message = format!(
                    "Field \"{}\" of type \"{}\" must have a sub selection.",
                    parts[1], field.ty
                )
            }
        } else if msg.starts_with("Fields ") && msg.contains("are different fields") && parts.len() > 5 {
            message = format!(
                "Fields \"{}\" conflict because {} and {} are different fields. Use different aliases on the fields to fetch both if this was intentional.",
                parts[1], parts[3], parts[5]
            );
            if let Some(j) = src.previous(i, parts[1])
                && let Some(p) = src.position(j)
            {
                locations.insert(0, p)
            }
            errors.retain(|e| {
                e.locations != error.locations || !e.message.contains("they return conflicting types")
            });
        } else if msg.starts_with("Cannot query field ") && parts.len() > 3 {
            if let Some(j) = src.previous(i, "on")
                && src.get(j + 1) == parts[3]
                && schema.parsed.types.get(parts[3]).is_some_and(|t| t.is_leaf())
            {
                message = format!(
                    "Fragment cannot condition on non composite type \"{}\".",
                    parts[3]
                );
                if let Some(p) = src.position(j + 1) {
                    locations[0] = p
                }
            } else if schema
                .parsed
                .types
                .get(parts[3])
                .is_some_and(|t| t.is_interface())
            {
                let types: Vec<_> = schema
                    .parsed
                    .types
                    .values()
                    .filter_map(|ty| ty.as_object())
                    .filter(|obj| {
                        obj.implements_interfaces
                            .iter()
                            .any(|name| name.as_str() == parts[3])
                            && obj.fields.contains_key(parts[1])
                    })
                    .map(|o| o.name.as_str())
                    .collect();
                if let [name] = types.as_slice() {
                    message.push_str(&format!(" Did you mean to use an inline fragment on \"{name}\"?"))
                }
            }
        }
        error.message = message;
        error.locations = locations;
        errors.push(error)
    }
    json!({"errors":errors})
}
