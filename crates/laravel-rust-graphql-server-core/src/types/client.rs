use super::{Builtin, Schema};
use crate::language::{Options, parse_value, print};
use serde_json::{Value, json};
type Result<T> = std::result::Result<T, String>;
fn name(v: &Value) -> Result<&str> {
    let s = v.as_str().unwrap_or_default();
    if s.is_empty()
        || s.len() > 256
        || !s
            .bytes()
            .enumerate()
            .all(|(i, c)| c == b'_' || c.is_ascii_alphabetic() || i > 0 && c.is_ascii_digit())
    {
        return Err("Invalid GraphQL name.".into());
    }
    Ok(s)
}
fn items(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn references(v: &Value, sep: &str) -> Result<String> {
    Ok(items(v)
        .iter()
        .map(|n| name(&n["name"]))
        .collect::<Result<Vec<_>>>()?
        .join(sep))
}
fn reference(v: &Value, d: usize) -> Result<String> {
    if d >= 48 || v.is_null() {
        return Err("Decorated type deeper than introspection query.".into());
    }
    Ok(match v["kind"].as_str() {
        Some("LIST") => format!("[{}]", reference(&v["ofType"], d + 1)?),
        Some("NON_NULL") => format!("{}!", reference(&v["ofType"], d + 1)?),
        _ => name(&v["name"])?.into(),
    })
}
fn description(v: &Value) -> String {
    v["description"]
        .as_str()
        .map(|s| format!("{} ", json!(s)))
        .unwrap_or_default()
}
fn deprecated(v: &Value) -> String {
    if v["isDeprecated"] != true {
        return String::new();
    }
    match v["deprecationReason"].as_str() {
        None | Some("No longer supported") => " @deprecated".into(),
        Some(s) => format!(" @deprecated(reason:{})", json!(s)),
    }
}
fn args(v: &Value) -> Result<String> {
    let params = items(&v["args"])
        .iter()
        .map(|a| field(a, true))
        .collect::<Result<Vec<_>>>()?;
    Ok(if params.is_empty() {
        String::new()
    } else {
        format!("({})", params.join(" "))
    })
}
fn field(v: &Value, input: bool) -> Result<String> {
    let mut text = description(v) + name(&v["name"])?;
    if !input {
        text += &args(v)?
    }
    text += ": ";
    text += &reference(&v["type"], 0)?;
    if input && let Some(s) = v["defaultValue"].as_str() {
        let val = parse_value(s, Options::default()).map_err(|e| e.message)?;
        text += " = ";
        text += &print(&val)
    }
    Ok(text + &deprecated(v))
}
fn definition(v: &Value) -> Result<String> {
    let keyword = match v["kind"].as_str() {
        Some("OBJECT") => "type",
        Some("SCALAR") => "scalar",
        Some("ENUM") => "enum",
        Some("INPUT_OBJECT") => "input",
        Some("INTERFACE") => "interface",
        Some("UNION") => "union",
        _ => {
            return Err(format!(
                "Invalid or incomplete introspection result. Received type with unknown kind: {}.",
                v["kind"]
            ));
        }
    };
    let mut text = format!("{}{keyword} {}", description(v), name(&v["name"])?);
    if !items(&v["interfaces"]).is_empty() {
        text += " implements ";
        text += &references(&v["interfaces"], " & ")?
    }
    if v["isOneOf"] == true {
        text += " @oneOf"
    }
    if let Some(url) = v["specifiedByURL"].as_str() {
        text += &format!(" @specifiedBy(url:{})", json!(url))
    }
    if keyword == "union" {
        return Ok(text + " = " + &references(&v["possibleTypes"], " | ")?);
    }
    if keyword == "scalar" {
        return Ok(text);
    }
    let input = keyword == "input";
    let mut members = items(&v[if input { "inputFields" } else { "fields" }])
        .iter()
        .map(|f| field(f, input))
        .collect::<Result<Vec<_>>>()?;
    for item in items(&v["enumValues"]) {
        members.push(description(item) + name(&item["name"])? + &deprecated(item))
    }
    Ok(text + " { " + &members.join(" ") + " }")
}
impl Schema {
    /// Build a client schema from the data property of a full introspection response.
    pub fn from_introspection(data: &Value) -> Result<Self> {
        let schema = &data["__schema"];
        if !schema.is_object() {
            return Err("Invalid or incomplete introspection result.".into());
        }
        let mut parts = vec![];
        let mut roots = vec![];
        for op in ["query", "mutation", "subscription"] {
            let t = &schema[format!("{op}Type")];
            if !t.is_null() {
                roots.push(format!("{op}: {}", name(&t["name"])?))
            }
        }
        if !roots.is_empty() {
            parts.push(format!("{}schema {{ {} }}", description(schema), roots.join(" ")))
        }
        for d in items(&schema["directives"]) {
            let key = name(&d["name"])?;
            if matches!(key, "include" | "skip" | "specifiedBy" | "deprecated" | "oneOf") {
                continue;
            }
            let locations = items(&d["locations"])
                .iter()
                .map(name)
                .collect::<Result<Vec<_>>>()?
                .join(" | ");
            let repeat = if d["isRepeatable"] == true {
                " repeatable"
            } else {
                ""
            };
            parts.push(format!(
                "{}directive @{key}{}{repeat} on {locations}",
                description(d),
                args(d)?
            ))
        }
        for v in items(&schema["types"]) {
            let k = name(&v["name"])?;
            if Builtin::named(k).is_some() || k.starts_with("__") {
                continue;
            }
            parts.push(definition(v)?)
        }
        Self::from_sdl(&parts.join("\n"))
    }
}
