use super::{Node, SyntaxError, lex};
use std::collections::HashMap;

/// Encode a dedented block string, preserving significant whitespace.
pub fn print_block_string(value: &str, minimize: bool) -> String {
    let text = value.replace("\"\"\"", "\\\"\"\"");
    let single = !text.contains('\n');
    let leading = !single
        && text
            .split('\n')
            .skip(1)
            .all(|s| s.is_empty() || s.starts_with([' ', '\t']));
    let triple = text.ends_with("\\\"\"\"");
    let trailing = text.ends_with('"') && !triple || text.ends_with('\\');
    let multi = !minimize && (!single || value.chars().count() > 70 || trailing || triple);
    let first = if leading || multi && !(single && text.starts_with([' ', '\t'])) {
        "\n"
    } else {
        ""
    };
    let last = if multi || trailing { "\n" } else { "" };
    format!("\"\"\"{first}{text}{last}\"\"\"")
}
/// Remove ignored punctuation, whitespace and comments, preserving string escapes.
pub fn strip_ignored_characters(source: &str) -> Result<String, SyntaxError> {
    let tokens = lex(source, 0)?;
    let chars: Vec<_> = source.chars().collect();
    let mut out = String::new();
    let mut last = false;
    for t in tokens {
        if matches!(t.kind.as_str(), "Comment" | "<EOF>") {
            continue;
        }
        let word = t.kind.len() > 1 && t.kind != "...";
        if last && (word || t.kind == "...") {
            out.push(' ')
        }
        if t.kind == "BlockString" {
            out.push_str(&print_block_string(&t.value, true))
        } else {
            out.extend(&chars[t.start..t.end])
        }
        last = word;
    }
    Ok(out)
}
fn wrap(before: &str, text: &str, after: &str) -> String {
    if text.is_empty() {
        String::new()
    } else {
        format!("{before}{text}{after}")
    }
}
fn block(s: &str) -> String {
    wrap("{\n  ", &s.replace('\n', "\n  "), "\n}")
}
fn words(parts: &[&str]) -> String {
    parts
        .iter()
        .copied()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
/// Format a syntax tree with the PHP printer's layout.
pub fn print(n: &Node) -> String {
    let mut parts: HashMap<&str, Vec<String>> = HashMap::new();
    for c in &n.children {
        parts.entry(c.role).or_default().push(print(c))
    }
    let get = |role: &str| parts.get(role).and_then(|v| v.first()).map_or("", String::as_str);
    let join = |role: &str, sep: &str| parts.get(role).map(|v| v.join(sep)).unwrap_or_default();
    let name = get("name");
    let ty = get("type");
    let ds = join("directives", " ");
    let ss = get("selectionSet");
    let desc = wrap("", get("description"), "\n");
    let mut args = wrap("(", &join("arguments", ", "), ")");
    let vars = wrap("(", &join("variableDefinitions", ", "), ")");
    let prefix = wrap("", get("alias"), ": ") + name;
    if n.kind == "Field" && prefix.len() + args.len() > 80
        || matches!(n.kind.as_str(), "FieldDefinition" | "DirectiveDefinition") && args.contains('\n')
    {
        args = wrap("(\n  ", &join("arguments", "\n").replace('\n', "\n  "), "\n)")
    }
    match n.kind.as_str() {
        "Document" => join("definitions", "\n\n") + "\n",
        "OperationDefinition"
            if n.value == "query" && name.is_empty() && vars.is_empty() && ds.is_empty() =>
        {
            ss.into()
        }
        "OperationDefinition" => words(&[&n.value, &format!("{name}{vars}"), &ds, ss]),
        "FragmentDefinition" => words(&[
            "fragment",
            &format!("{name}{vars}"),
            "on",
            get("typeCondition"),
            &ds,
            ss,
        ]),
        "FragmentSpread" => words(&[&format!("...{name}"), &ds]),
        "InlineFragment" => words(&["...", &wrap("on ", get("typeCondition"), ""), &ds, ss]),
        "SelectionSet" => block(&join("selections", "\n")),
        "Field" => words(&[&(prefix + &args), &ds, ss]),
        "Directive" => format!("@{name}{args}"),
        "Argument" | "ObjectField" => format!("{name}: {}", get("value")),
        "Variable" => format!("${name}"),
        "VariableDefinition" | "InputValueDefinition" => {
            desc + &words(&[
                &format!("{}{name}: {ty}", get("variable")),
                &wrap("= ", get("defaultValue"), ""),
                &ds,
            ])
        }
        "StringValue" if n.block => print_block_string(&n.value, false),
        "StringValue" => serde_json::json!(n.value)
            .to_string()
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029"),
        "IntValue" | "FloatValue" | "BooleanValue" | "NullValue" | "EnumValue" | "Name" => n.value.clone(),
        "ObjectValue" => format!("{{ {} }}", join("fields", ", ")),
        "ListValue" => format!("[{}]", join("values", ", ")),
        "NamedType" => name.into(),
        "ListType" => format!("[{ty}]"),
        "NonNullType" => format!("{ty}!"),
        "DirectiveDefinition" => format!(
            "{desc}directive @{name}{args}{} on {}",
            if n.repeatable { " repeatable" } else { "" },
            join("locations", " | ")
        ),
        "FieldDefinition" => desc + &words(&[&format!("{name}{args}: {ty}"), &ds]),
        "EnumValueDefinition" => desc + &words(&[name, &ds]),
        "OperationTypeDefinition" => format!("{}: {ty}", n.value),
        _ => {
            desc + &words(&[
                if n.kind.ends_with("Extension") {
                    "extend"
                } else {
                    ""
                },
                &n.value,
                name,
                &wrap("implements ", &join("interfaces", " & "), ""),
                &ds,
                &wrap("= ", &join("types", " | "), ""),
                &block(&(join("fields", "\n") + &join("values", "\n") + &join("operationTypes", "\n"))),
            ])
        }
    }
}
/// Traversal decision. To replace a node, assign through the mutable reference.
pub enum Action {
    /// Visit children in order.
    Continue,
    /// Skip children and the leave callback.
    Skip,
    /// End the walk.
    Stop,
    /// Delete this node.
    Remove,
}
/// Walk the tree. The second callback argument is true when leaving a node.
pub fn visit(mut root: Node, mut callback: impl FnMut(&mut Node, bool) -> Action) -> Option<Node> {
    fn walk(
        node: &mut Node,
        depth: usize,
        stopped: &mut bool,
        callback: &mut impl FnMut(&mut Node, bool) -> Action,
    ) -> bool {
        if *stopped || depth > 256 {
            return true;
        }
        let role = node.role;
        for leave in [false, true] {
            let action = callback(node, leave);
            node.role = role;
            match action {
                Action::Stop => {
                    *stopped = true;
                    return true;
                }
                Action::Remove => return false,
                Action::Skip => return true,
                Action::Continue => {}
            }
            if !leave {
                node.children
                    .retain_mut(|c| walk(c, depth + 1, stopped, callback));
                if *stopped {
                    return true;
                }
            }
        }
        true
    }
    walk(&mut root, 0, &mut false, &mut callback).then_some(root)
}
