use super::{Builtin, Schema};
use crate::language::{Node, dedent, print};

/// SchemaPrinter formatting options. The default retains declaration order.
#[derive(Clone, Copy, Debug, Default)]
pub struct PrintOptions {
    /// Alphabetize types.
    pub sort_types: bool,
    /// Alphabetize object and interface fields.
    pub sort_fields: bool,
    /// Alphabetize arguments.
    pub sort_arguments: bool,
    /// Alphabetize enum values.
    pub sort_enum_values: bool,
    /// Alphabetize input object fields.
    pub sort_input_fields: bool,
    /// Retain custom directive applications.
    pub include_applied_directives: bool,
}
impl PrintOptions {
    fn prepare(&self, n: &mut Node) {
        if n.role == "description" {
            n.block = n.value.contains('\n') && dedent(&format!("\n{}", n.value)) == n.value
        }
        n.children.retain_mut(|c| {
            if c.role == "directives" {
                match c.name() {
                    "deprecated" => {
                        if let Some(v) = c.find("arguments", "reason").and_then(|a| a.child("value"))
                            && matches!(v.value.as_str(), "" | "No longer supported")
                        {
                            c.children.retain(|a| a.role != "arguments")
                        }
                    }
                    "specifiedBy" | "oneOf" => {}
                    _ if !self.include_applied_directives => return false,
                    _ => {}
                }
            }
            self.prepare(c);
            true
        });
        for group in n.children.chunk_by_mut(|a, b| a.role == b.role) {
            let sort = match group[0].role {
                "fields" if n.value == "input" => self.sort_input_fields,
                "fields" => self.sort_fields,
                "values" => self.sort_enum_values,
                "arguments" => self.sort_arguments,
                _ => false,
            };
            if sort {
                group.sort_by(|a, b| a.name().cmp(b.name()))
            }
        }
    }
    fn render(&self, schema: &Schema, n: &Node) -> String {
        let mut v = n.clone();
        self.prepare(&mut v);
        schema.expand_defaults(&mut v);
        print(&v)
    }
}
impl Schema {
    /// Print SDL with a trailing newline.
    pub fn print(&self, opt: PrintOptions) -> String {
        let mut parts = vec![];
        let schema = self.definitions.iter().find(|n| n.value == "schema");
        let mut show = schema.is_some_and(|s| {
            s.child("description").is_some()
                || opt.include_applied_directives && s.child("directives").is_some()
        });
        let mut roots = vec![];
        for name in ["Query", "Mutation", "Subscription"] {
            let op = name.to_lowercase();
            if let Some(root) = self.roots.get(&op) {
                roots.push(format!("  {op}: {root}"));
                show |= root != name
            } else {
                show |= self.get(name).is_some()
            }
        }
        if show {
            let mut prefix = "schema".to_owned();
            if let Some(n) = schema {
                if let Some(d) = n.child("description") {
                    prefix = format!("{}\nschema", opt.render(self, d))
                }
                if opt.include_applied_directives {
                    for d in n.members("directives") {
                        prefix.push(' ');
                        prefix.push_str(&print(d))
                    }
                }
            }
            parts.push(format!("{prefix} {{\n{}\n}}", roots.join("\n")))
        }
        let mut defs = vec![];
        for n in &self.definitions {
            if n.value == "schema" {
                continue;
            }
            if n.value == "directive" {
                parts.push(opt.render(self, n));
                continue;
            }
            if Builtin::named(n.name()).is_some() || n.name().starts_with("__") {
                continue;
            }
            defs.push(n)
        }
        if opt.sort_types {
            defs.sort_by(|a, b| a.name().cmp(b.name()))
        }
        parts.extend(defs.into_iter().map(|n| opt.render(self, n)));
        parts.join("\n\n") + "\n"
    }
}

impl Schema {
    fn expand_defaults(&self, n: &mut Node) {
        let typ = n.child("type").map(Node::name).unwrap_or_default().to_owned();
        for child in &mut n.children {
            if child.role == "defaultValue" {
                let mut left = 32768;
                self.fill_default(child, &typ, &mut left, 0)
            } else {
                self.expand_defaults(child)
            }
        }
    }
    fn fill_default(&self, v: &mut Node, typ: &str, left: &mut usize, depth: usize) {
        if depth > 48 || *left == 0 {
            return;
        }
        *left -= 1;
        if v.kind == "ListValue" {
            for item in &mut v.children {
                self.fill_default(item, typ, left, depth + 1)
            }
            return;
        }
        if v.kind != "ObjectValue" {
            return;
        }
        let Some(def) = self.lookup(typ) else { return };
        for f in def.members("fields") {
            if *left == 0 {
                return;
            }
            if v.find("fields", f.name()).is_none() {
                let (Some(name), Some(d)) = (f.child("name"), f.child("defaultValue")) else {
                    continue;
                };
                let mut value = d.clone();
                value.role = "value";
                v.children.push(Node {
                    kind: "ObjectField".into(),
                    role: "fields",
                    children: vec![name.clone(), value],
                    loc: None,
                    value: String::new(),
                    block: false,
                    repeatable: false,
                });
            }
            if let Some(value) = v
                .children
                .iter_mut()
                .find(|field| field.name() == f.name())
                .and_then(|field| field.children.iter_mut().find(|n| n.role == "value"))
            {
                self.fill_default(
                    value,
                    f.child("type").map(Node::name).unwrap_or_default(),
                    left,
                    depth + 1,
                )
            }
        }
    }
}
