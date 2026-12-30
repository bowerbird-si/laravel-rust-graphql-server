//! Conversions between syntax, input values and schema definitions.
use super::*;
use language::{Action, visit};

impl Schema {
    /// Resolve the named definition inside a list or non-null reference.
    pub fn type_from_ast(&self, t: &Node) -> Option<&Node> {
        self.parsed.lookup(t.name())
    }
    /// Apply the schema's input coercion to a literal.
    pub fn value_from_ast(&self, t: &Node, v: &Node, vars: Value) -> Result<Value, String> {
        if self.type_from_ast(t).is_none() {
            return Err("Unknown type".into());
        }
        let req = Request::default();
        let mut exec = Execution::new(self, &req, v);
        exec.vars = vars;
        exec.costs = exec
            .vars
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.clone(), values::weight(v)))
            .collect();
        if !exec.valid_argument(Some(t), v) {
            return Err("Invalid input value".into());
        }
        let value = exec.literal(t, v, 0);
        if exec.exhausted() {
            return Err(LIMIT.into());
        }
        if value.is_null() && t.kind == "NonNullType" {
            Err("Expected non-null value".into())
        } else {
            Ok(value)
        }
    }
    /// Convert a typed input value to GraphQL syntax, including enum tokens.
    pub fn ast_from_value(&self, t: &Node, v: &Value) -> Result<Node, String> {
        fn render(s: &Schema, t: &Node, v: &Value, depth: usize) -> Result<String, String> {
            if depth > 48 {
                return Err(LIMIT.into());
            }
            if v.is_null() {
                return if t.kind == "NonNullType" {
                    Err("Expected non-null value".into())
                } else {
                    Ok("null".into())
                };
            }
            let t = values::unwrap_type(t);
            if t.kind == "ListType" {
                let item = t.child("type").ok_or("Missing list type")?;
                let list = v
                    .as_array()
                    .map_or_else(|| std::slice::from_ref(v), Vec::as_slice);
                let parts = list
                    .iter()
                    .map(|it| render(s, item, it, depth + 1))
                    .collect::<Result<Vec<_>, _>>()?;
                return Ok(format!("[{}]", parts.join(", ")));
            }
            let def = s.type_from_ast(t).ok_or("Unknown type")?;
            match def.value.as_str() {
                "enum" => v
                    .as_str()
                    .filter(|k| def.find("values", k).is_some())
                    .map(str::to_owned)
                    .ok_or_else(|| "Invalid enum value".into()),
                "input" => {
                    let obj = v.as_object().ok_or("Expected input object")?;
                    let mut parts = vec![];
                    for field in def.members("fields") {
                        if let Some(value) = obj.get(field.name()) {
                            let text = render(
                                s,
                                field.child("type").ok_or("Missing input type")?,
                                value,
                                depth + 1,
                            )?;
                            parts.push(format!("{}: {text}", field.name()))
                        }
                    }
                    Ok(format!("{{{}}}", parts.join(", ")))
                }
                _ => {
                    if let Some(sc) = s.parsed.scalars.get(t.name()) {
                        Ok(sc.serialize(v)?.to_string())
                    } else {
                        Ok(v.to_string())
                    }
                }
            }
        }
        language::parse_value(&render(self, t, v, 0)?, Default::default()).map_err(|e| e.message)
    }
    /// Walk a document while tracking field, argument and type definitions.
    pub fn visit_with_type_info(
        &self,
        root: Node,
        mut callback: impl FnMut(&mut Node, bool, &TypeInfo) -> Action,
    ) -> Option<Node> {
        let mut stack = vec![TypeInfo::default()];
        visit(root, |n, leave| {
            let mut info = stack.last().cloned().unwrap_or_default();
            if !leave {
                match n.kind.as_str() {
                    "OperationDefinition" => {
                        info.output = self
                            .parsed
                            .roots
                            .get(&n.value)
                            .and_then(|k| self.parsed.lookup(k))
                    }
                    "FragmentDefinition" | "InlineFragment" => {
                        if let Some(t) = n.child("typeCondition") {
                            info.output = self.type_from_ast(t)
                        }
                    }
                    "SelectionSet" => info.parent = info.output,
                    "Field" => {
                        info.field = info.parent.and_then(|d| d.find("fields", n.name()));
                        info.output = info
                            .field
                            .and_then(|d| d.child("type"))
                            .and_then(|t| self.type_from_ast(t))
                    }
                    "Directive" => {
                        info.directive = self.parsed.directive_list().find(|d| d.name() == n.name())
                    }
                    "Argument" => {
                        info.argument = info
                            .directive
                            .or(info.field)
                            .and_then(|d| d.find("arguments", n.name()));
                        info.input = info.argument.and_then(|a| a.child("type")).cloned()
                    }
                    "VariableDefinition" => info.input = n.child("type").cloned(),
                    "ObjectField" => {
                        info.input = info
                            .input
                            .as_ref()
                            .and_then(|t| self.type_from_ast(t))
                            .and_then(|d| d.find("fields", n.name()))
                            .and_then(|f| f.child("type"))
                            .cloned()
                    }
                    "ListValue" => {
                        if let Some(t) = info.input.as_ref().map(values::unwrap_type)
                            && t.kind == "ListType"
                        {
                            info.input = t.child("type").cloned()
                        }
                    }
                    _ => {}
                }
                stack.push(info.clone());
            }
            let action = callback(n, leave, &info);
            if leave || !matches!(action, Action::Continue) {
                stack.pop();
            }
            action
        })
    }
}
/// Schema scope at a node visited by [Schema::visit_with_type_info].
#[derive(Clone, Default)]
pub struct TypeInfo<'a> {
    /// Object containing the current field.
    pub parent: Option<&'a Node>,
    /// Named output definition.
    pub output: Option<&'a Node>,
    /// Current field definition.
    pub field: Option<&'a Node>,
    /// Input reference including wrappers.
    pub input: Option<Node>,
    /// Current directive definition.
    pub directive: Option<&'a Node>,
    /// Current argument definition.
    pub argument: Option<&'a Node>,
}
