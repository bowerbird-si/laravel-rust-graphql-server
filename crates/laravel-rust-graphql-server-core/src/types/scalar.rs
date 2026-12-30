use crate::language::{Node, print};
use serde_json::{Value, json};

/// Coercion hooks for scalars. Each stage may reject a value independently.
pub trait Scalar: Send + Sync {
    /// Parse a variable.
    fn parse_value(&self, value: &Value) -> Result<Value, String>;
    /// Convert an application value to JSON.
    fn serialize(&self, value: &Value) -> Result<Value, String>;
    /// Parse a literal in the source document.
    fn parse_literal(&self, node: &Node) -> Result<Value, String>;
}
/// Standard GraphQL scalar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    /// Signed 32-bit integer.
    Int,
    /// Finite floating point number.
    Float,
    /// Boolean.
    Boolean,
    /// Text.
    String,
    /// Opaque identifier.
    ID,
}
fn php_float(f: f64) -> String {
    let scientific = format!("{f:.13e}");
    let Some((mantissa, exp)) = scientific.split_once('e') else {
        return f.to_string();
    };
    let exponent = exp.parse::<i32>().unwrap_or_default();
    if (-4..14).contains(&exponent) {
        let places = (13 - exponent) as usize;
        let s = format!("{f:.places$}");
        return if places == 0 {
            s
        } else {
            s.trim_end_matches('0').trim_end_matches('.').into()
        };
    }
    let m = mantissa.trim_end_matches('0');
    format!("{m}{}E{exponent:+}", if m.ends_with('.') { "0" } else { "" })
}
pub(crate) fn safe(v: &Value) -> String {
    match v {
        Value::String(s) if s.is_empty() => "(empty string)".into(),
        Value::String(s) => format!("\"{s}\""),
        Value::Number(n) if n.is_f64() => php_float(n.as_f64().unwrap_or_default()),
        _ => v.to_string(),
    }
}
impl Builtin {
    /// Resolve a standard type name.
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "Int" => Self::Int,
            "Float" => Self::Float,
            "String" => Self::String,
            "Boolean" => Self::Boolean,
            "ID" => Self::ID,
            _ => return None,
        })
    }
    fn reason(self) -> &'static str {
        match self {
            Self::Int => "non-integer value",
            Self::Float => "non numeric value",
            Self::String => "a non string value",
            Self::Boolean => "a non boolean value",
            Self::ID => "a non-string and non-integer value",
        }
    }
    fn coerce(self, v: &Value, output: bool) -> Result<Value, String> {
        let mut why = self.reason();
        match self {
            Self::Int | Self::Float => {
                let number = match v {
                    Value::Bool(b) if output => Some(if *b { 1.0 } else { 0.0 }),
                    Value::String(s) if output => s.trim().parse::<f64>().ok(),
                    _ => v.as_f64(),
                };
                if let Some(f) = number.filter(|f| f.is_finite()) {
                    if self == Self::Float {
                        return Ok(json!(f));
                    }
                    if f.trunc() == f {
                        if f >= i32::MIN as f64 && f <= i32::MAX as f64 {
                            return Ok(json!(f as i32));
                        }
                        why = "non 32-bit signed integer value"
                    }
                }
            }
            Self::String => {
                if v.is_string() {
                    return Ok(v.clone());
                }
                if output {
                    match v {
                        Value::Bool(true) => return Ok(json!("1")),
                        Value::Bool(false) | Value::Null => return Ok(json!("")),
                        Value::Number(_) => return Ok(json!(safe(v))),
                        _ => why = "value",
                    }
                }
            }
            Self::ID => {
                if v.is_string() {
                    return Ok(v.clone());
                }
                if v.is_i64() {
                    return Ok(json!(v.to_string()));
                }
            }
            Self::Boolean => {
                if v.is_boolean() {
                    return Ok(v.clone());
                }
                if output {
                    return Ok(json!(match v {
                        Value::Null => false,
                        Value::String(s) => !s.is_empty() && s != "0",
                        Value::Array(a) => !a.is_empty(),
                        Value::Object(o) => !o.is_empty(),
                        _ => v.as_f64() != Some(0.0),
                    }));
                }
            }
        }
        Err(format!("{self:?} cannot represent {why}: {}", safe(v)))
    }
}
impl Scalar for Builtin {
    fn serialize(&self, value: &Value) -> Result<Value, String> {
        self.coerce(value, true)
    }
    fn parse_value(&self, value: &Value) -> Result<Value, String> {
        self.coerce(value, false)
    }
    fn parse_literal(&self, n: &Node) -> Result<Value, String> {
        match (self, n.kind.as_str()) {
            (Self::Int, "IntValue") => {
                if let Ok(i) = n.value.parse::<i32>()
                    && n.value == i.to_string()
                {
                    return Ok(json!(i));
                }
            }
            (Self::Float, "IntValue" | "FloatValue") => {
                if let Ok(f) = n.value.parse::<f64>()
                    && f.is_finite()
                {
                    return Ok(json!(f));
                }
            }
            (Self::String | Self::ID, "StringValue") | (Self::ID, "IntValue") => return Ok(json!(n.value)),
            (Self::Boolean, "BooleanValue") => return Ok(json!(n.value == "true")),
            _ => {}
        }
        Err(format!(
            "{self:?} cannot represent {}: {}",
            self.reason(),
            print(n)
        ))
    }
}
