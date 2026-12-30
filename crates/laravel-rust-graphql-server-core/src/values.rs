use super::*;
use language::print;
use validation::suggest;
pub(super) struct Checked(pub LiteralCheck);
impl types::Scalar for Checked {
    fn parse_value(&self, v: &Value) -> Result<Value, String> {
        Ok(v.clone())
    }
    fn serialize(&self, v: &Value) -> Result<Value, String> {
        Ok(v.clone())
    }
    fn parse_literal(&self, n: &Node) -> Result<Value, String> {
        (self.0)(n)?;
        Ok(raw(n, &Value::Null))
    }
}
pub(super) fn raw(n: &Node, vars: &Value) -> Value {
    match n.kind.as_str() {
        "Variable" => vars[n.name()].clone(),
        "NullValue" => Value::Null,
        "IntValue" | "FloatValue" | "BooleanValue" => serde_json::from_str(&n.value).unwrap_or_default(),
        "ListValue" => Value::Array(n.children.iter().map(|v| raw(v, vars)).collect()),
        "ObjectValue" => Value::Object(
            n.children
                .iter()
                .filter_map(|f| Some((f.name().to_owned(), raw(f.child("value")?, vars))))
                .collect(),
        ),
        _ => json!(n.value),
    }
}
pub(super) fn weight(v: &Value) -> usize {
    1 + match v {
        Value::Array(values) => values.iter().map(weight).sum(),
        Value::Object(o) => o
            .iter()
            .map(|(key, value)| 1 + key.len() / 32 + weight(value))
            .sum(),
        Value::String(s) => s.len() / 32,
        Value::Number(n) => n.as_str().len() / 32,
        _ => 0,
    }
}
impl Execution<'_> {
    pub(super) fn valid_argument(&self, t: Option<&Node>, v: &Node) -> bool {
        if v.kind == "Variable" {
            return !(t.is_some_and(|t| t.kind == "NonNullType") && self.vars[v.name()].is_null());
        }
        let mut typ = t.map(unwrap_type);
        while let Some(list) = typ.filter(|n| n.kind == "ListType") {
            let item = list.child("type");
            if v.kind == "ListValue" {
                return v.children.iter().all(|n| self.valid_argument(item, n));
            }
            typ = item.map(unwrap_type);
        }
        let def = typ.and_then(|t| self.schema.parsed.lookup(t.name()));
        v.children.iter().all(|child| {
            if child.kind == "ObjectField" {
                let ty = def
                    .and_then(|d| d.find("fields", child.name()))
                    .and_then(|f| f.child("type"));
                child.child("value").is_none_or(|value| {
                    value.kind == "Variable" && self.vars.get(value.name()).is_none()
                        || self.valid_argument(ty, value)
                })
            } else {
                self.valid_argument(None, child)
            }
        })
    }
    pub(super) fn check_arguments(&self, def: &Node, field: &Node) -> Result<(), Error> {
        for arg in field.members("arguments") {
            let Some(v) = arg.child("value") else { continue };
            if v.kind == "Variable" && self.vars.get(v.name()).is_none() {
                continue;
            }
            let t = def.find("arguments", arg.name()).and_then(|a| a.child("type"));
            if !self.valid_argument(t, v) {
                let msg = if v.kind == "Variable" {
                    format!(
                        r#"Argument "{}" of non-null type "{}" must not be null."#,
                        arg.name(),
                        t.map(print).unwrap_or_default()
                    )
                } else {
                    format!(r#"Argument "{}" has invalid value {}."#, arg.name(), print(v))
                };
                return Err(Error::Argument(
                    msg,
                    execute::location(if v.kind == "Variable" { field } else { v }),
                ));
            }
        }
        Ok(())
    }

    pub(super) fn charge_literal(&self, v: &Node, meta: bool) -> bool {
        if v.kind == "Variable" {
            return self.charge(meta, self.costs.get(v.name()).copied().unwrap_or(1));
        }
        self.charge(meta, 1 + v.value.len() / 32) && v.children.iter().all(|n| self.charge_literal(n, meta))
    }
    pub(super) fn literal(&self, t: &Node, v: &Node, depth: usize) -> Value {
        if depth > 48 || !self.spend() {
            return Value::Null;
        }
        if matches!(v.kind.as_str(), "NullValue" | "Variable") {
            return if self.charge_literal(v, false) {
                raw(v, &self.vars)
            } else {
                Value::Null
            };
        }
        let t = unwrap_type(t);
        if t.kind == "ListType"
            && let Some(inner) = t.child("type")
        {
            let items = if v.kind == "ListValue" {
                &v.children[..]
            } else {
                std::slice::from_ref(v)
            };
            return Value::Array(
                items
                    .iter()
                    .map(|item| self.literal(inner, item, depth + 1))
                    .collect(),
            );
        }
        if let Some(sc) = self.schema.parsed.scalars.get(t.name()) {
            return if self.charge_literal(v, false) {
                sc.parse_literal(v).unwrap_or_default()
            } else {
                Value::Null
            };
        }
        if let Some(def) = self.schema.parsed.lookup(t.name())
            && def.value == "input"
        {
            return self.args(def, v, "fields", depth + 1);
        }
        if self.charge_literal(v, false) {
            raw(v, &self.vars)
        } else {
            Value::Null
        }
    }
    pub(super) fn args(&self, def: &Node, n: &Node, role: &'static str, depth: usize) -> Value {
        let mut out = json!({});
        for a in def.members(role) {
            let v = n
                .find(role, a.name())
                .and_then(|f| f.child("value"))
                .filter(|v| v.kind != "Variable" || self.vars.get(v.name()).is_some())
                .or_else(|| a.child("defaultValue"));
            if let (Some(t), Some(v)) = (a.child("type"), v) {
                out[a.name()] = self.literal(t, v, depth)
            }
        }
        out
    }
    pub(super) fn variables(&mut self, op: &Node) {
        for d in op.members("variableDefinitions") {
            if self.errors.len() > 50 {
                break;
            }
            let (Some(var), Some(t)) = (d.child("variable"), d.child("type")) else {
                continue;
            };
            let k = var.name();
            let v = self.req.variables.get(k);
            if v.is_none()
                && let Some(default) = d.child("defaultValue")
            {
                self.vars[k] = self.literal(t, default, 0);
                continue;
            }
            let mut messages = vec![];
            if t.kind == "NonNullType" && v.is_none_or(Value::is_null) {
                messages.push(if v.is_some() {
                    format!("of non-null type \"{}\" must not be null.", print(t))
                } else {
                    format!("of required type \"{}\" was not provided.", print(t))
                });
            } else if let Some(v) = v {
                let mut input = Input {
                    exec: self,
                    key: k,
                    errors: &mut messages,
                };
                let value = input.coerce(t, v, "", 0);
                self.vars[k] = value;
            }
            for msg in messages {
                if self.errors.len() == 50 {
                    self.errors.push(json!({"message":"Too many errors processing variables, error limit reached. Execution aborted."}));
                    return;
                }
                self.errors.push(
                    json!({"message":format!("Variable \"${k}\" {msg}"),"locations":execute::location(d)}),
                );
            }
        }
    }
}
pub(super) fn unwrap_type(t: &Node) -> &Node {
    if t.kind == "NonNullType" {
        t.child("type").unwrap_or(t)
    } else {
        t
    }
}
struct Input<'a, 'b> {
    exec: &'a Execution<'b>,
    key: &'a str,
    errors: &'a mut Vec<String>,
}
impl Input<'_, '_> {
    fn report(&mut self, v: &Value, path: &str, msg: String) {
        if self.errors.len() > 50 {
            return;
        }
        let at = if path.is_empty() {
            String::new()
        } else {
            format!(" at \"{}{path}\"", self.key)
        };
        let mut value = if v.as_object().is_some_and(|o| o.is_empty()) {
            "[]".into()
        } else {
            types::safe(v)
        };
        if value.chars().count() > 1000 {
            value = value.chars().take(997).collect();
            value.push_str("...")
        }
        self.errors.push(format!("got invalid value {value}{at}; {msg}"))
    }
    fn coerce(&mut self, t: &Node, v: &Value, path: &str, depth: usize) -> Value {
        if depth > 48 || !self.exec.spend() || self.errors.len() > 50 {
            return Value::Null;
        }
        if v.is_null() {
            if t.kind == "NonNullType" {
                self.report(
                    v,
                    path,
                    format!("Expected non-nullable type \"{}\" not to be null.", print(t)),
                )
            }
            return Value::Null;
        }
        let t = unwrap_type(t);
        if t.kind == "ListType"
            && let Some(inner) = t.child("type")
        {
            if let Some(o) = v.as_object()
                && (0..o.len()).all(|i| o.contains_key(&i.to_string()))
            {
                return Value::Array(
                    (0..o.len())
                        .map(|i| self.coerce(inner, &o[&i.to_string()], &format!("{path}[{i}]"), depth + 1))
                        .collect(),
                );
            }
            if let Some(items) = v.as_array() {
                return Value::Array(
                    items
                        .iter()
                        .enumerate()
                        .map(|(i, x)| self.coerce(inner, x, &format!("{path}[{i}]"), depth + 1))
                        .collect(),
                );
            }
            return Value::Array(vec![self.coerce(inner, v, path, depth + 1)]);
        }
        let k = t.name();
        let schema = &self.exec.schema.parsed;
        let Some(def) = schema.lookup(k) else {
            return Value::Null;
        };
        if def.value == "input" {
            let empty = serde_json::Map::new();
            let obj = if let Some(obj) = v.as_object() {
                obj
            } else if v.as_array().is_some_and(Vec::is_empty) {
                &empty
            } else {
                self.report(v, path, format!("Expected type \"{k}\" to be an object."));
                return Value::Null;
            };
            let mut out = serde_json::Map::new();
            for f in def.members("fields") {
                let key = f.name();
                let Some(ty) = f.child("type") else { continue };
                if let Some(item) = obj.get(key) {
                    let before = self.errors.len();
                    let result = self.coerce(ty, item, &format!("{path}.{key}"), depth + 1);
                    if before == self.errors.len() {
                        out.insert(key.into(), result);
                    }
                } else if let Some(d) = f.child("defaultValue") {
                    out.insert(key.into(), self.exec.literal(ty, d, depth + 1));
                } else if f.required() {
                    self.report(
                        v,
                        path,
                        format!(
                            "Field \"{key}\" of required type \"{}\" was not provided.",
                            print(ty)
                        ),
                    )
                }
            }
            for key in obj.keys() {
                if self.errors.len() > 50 {
                    break;
                }
                if def.find("fields", key).is_none() {
                    self.report(
                        v,
                        path,
                        format!(
                            "Field \"{key}\" is not defined by type \"{k}\".{}",
                            suggest(key, def.members("fields").map(Node::name).collect(), "")
                        ),
                    )
                }
            }
            if def.find("directives", "oneOf").is_some() {
                if out.len() != 1 {
                    self.report(
                        v,
                        path,
                        format!("OneOf input object \"{k}\" must specify exactly one field."),
                    )
                } else if let Some((key, Value::Null)) = out.iter().next() {
                    self.report(
                        v,
                        path,
                        format!("OneOf input object \"{k}\" field \"{key}\" must be non-null."),
                    )
                }
            }
            return Value::Object(out);
        }
        if def.value == "enum" {
            let hint = |s: &str| {
                suggest(
                    s,
                    def.members("values").map(Node::name).collect(),
                    "the enum value ",
                )
            };
            if let Some(s) = v.as_str() {
                if def.find("values", s).is_none() {
                    self.report(
                        v,
                        path,
                        format!("Value \"{s}\" does not exist in \"{k}\" enum.{}", hint(s)),
                    )
                }
            } else {
                let s = types::safe(v);
                self.report(
                    v,
                    path,
                    format!("Enum \"{k}\" cannot represent non-string value: {s}.{}", hint(&s)),
                )
            }
        }
        if let Some(scalar) = schema.scalars.get(k) {
            return scalar.parse_value(v).unwrap_or_else(|msg| {
                self.report(v, path, msg);
                Value::Null
            });
        }
        v.clone()
    }
}
