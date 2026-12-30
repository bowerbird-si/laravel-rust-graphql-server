use super::Schema;
use crate::language::{Node, Options, parse, print};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::LazyLock;
static STANDARD: LazyLock<Vec<Node>> = LazyLock::new(|| {
    parse(
        include_str!("standard.graphql"),
        Options {
            no_location: true,
            ..Default::default()
        },
    )
    .map(|n| n.children)
    .unwrap_or_default()
});
fn kind(n: &Node) -> &str {
    match n.value.as_str() {
        "type" => "OBJECT",
        "input" => "INPUT_OBJECT",
        "union" => "UNION",
        "scalar" => "SCALAR",
        "interface" => "INTERFACE",
        "enum" => "ENUM",
        _ => "",
    }
}
fn description(n: &Node) -> Option<&str> {
    n.child("description").map(|v| v.value.as_str())
}
fn arg<'a>(n: &'a Node, d: &str, key: &str) -> Option<&'a str> {
    n.find("directives", d)?
        .find("arguments", key)?
        .child("value")
        .map(|v| v.value.as_str())
}
fn summary(n: &Node) -> Value {
    let deprecated = n.find("directives", "deprecated").is_some();
    json!({"name":n.name(),"description":description(n),"isDeprecated":deprecated,"deprecationReason":deprecated.then(||arg(n,"deprecated","reason").unwrap_or("No longer supported"))})
}
impl Schema {
    /// Resolve a type including introspection definitions and standard descriptions.
    pub fn lookup(&self, name: &str) -> Option<&Node> {
        STANDARD
            .iter()
            .find(|t| t.value != "directive" && t.name() == name)
            .or_else(|| self.get(name))
    }
    /// Application and standard directives.
    pub fn directive_list(&self) -> impl Iterator<Item = &Node> {
        self.definitions.iter().filter(|n| n.value == "directive").chain(
            STANDARD
                .iter()
                .filter(|n| n.value == "directive" && self.directive(n.name()).is_none()),
        )
    }
    /// Names in GraphQL introspection order.
    pub fn type_names(&self) -> Vec<&str> {
        let mut order = HashMap::new();
        let mut seq = 0usize;
        let mut roots = vec![];
        for n in &self.definitions {
            if n.value != "schema" && n.value != "directive" {
                roots.push((n.name(), true))
            }
        }
        for d in self.directive_list() {
            for a in d.members("arguments") {
                if let Some(t) = a.child("type") {
                    roots.push((t.name(), false))
                }
            }
        }
        roots.push(("__Schema", false));
        roots.reverse();
        while let Some((name, explicit)) = roots.pop() {
            let seen = order.contains_key(name);
            if seen && !explicit {
                continue;
            }
            let Some(n) = self.lookup(name) else { continue };
            order.insert(name, seq);
            seq += 1;
            if seen {
                continue;
            }
            let start = roots.len();
            for role in ["types", "interfaces"] {
                for i in n.members(role) {
                    roots.push((i.name(), false))
                }
            }
            for f in n.members("fields") {
                for a in f.members("arguments") {
                    if let Some(t) = a.child("type") {
                        roots.push((t.name(), false))
                    }
                }
                if let Some(t) = f.child("type") {
                    roots.push((t.name(), false))
                }
            }
            roots[start..].reverse();
        }
        let mut names: Vec<_> = order.keys().copied().collect();
        names.sort_by_key(|name| order[name]);
        names
    }
    fn reference_info(&self, n: &Node) -> Value {
        if matches!(n.kind.as_str(), "ListType" | "NonNullType") {
            return json!({"name":null,"kind":if n.kind=="ListType"{"LIST"}else{"NON_NULL"},"ofType":n.child("type").map(|t|self.reference_info(t))});
        }
        json!({"kind":self.lookup(n.name()).map(kind),"name":n.name(),"ofType":null})
    }
    fn inputs(&self, n: &Node, role: &'static str) -> Vec<Value> {
        n.members(role)
            .map(|a| {
                let mut v = summary(a);
                v["type"] = a
                    .child("type")
                    .map(|t| self.reference_info(t))
                    .unwrap_or_default();
                v["defaultValue"] = json!(a.child("defaultValue").map(print));
                v
            })
            .collect()
    }
    fn info(&self, n: &Node) -> Value {
        let mut o = json!({"name":n.name(),"kind":kind(n),"description":description(n),"specifiedByURL":arg(n,"specifiedBy","url"),"isOneOf":null,"fields":null,"inputFields":null,"interfaces":null,"enumValues":null,"possibleTypes":null});
        match n.value.as_str() {
            "type" | "interface" => {
                o["fields"] = Value::Array(
                    n.members("fields")
                        .map(|f| {
                            let mut field = summary(f);
                            field["args"] = Value::Array(self.inputs(f, "arguments"));
                            field["type"] = f
                                .child("type")
                                .map(|t| self.reference_info(t))
                                .unwrap_or_default();
                            field
                        })
                        .collect(),
                );
                o["interfaces"] =
                    Value::Array(n.members("interfaces").map(|i| self.reference_info(i)).collect());
            }
            "input" => {
                o["isOneOf"] = json!(n.find("directives", "oneOf").is_some());
                o["inputFields"] = Value::Array(self.inputs(n, "fields"))
            }
            "enum" => o["enumValues"] = Value::Array(n.members("values").map(summary).collect()),
            _ => {}
        }
        if matches!(n.value.as_str(), "interface" | "union") {
            o["possibleTypes"] = Value::Array(
                self.possible_types(n.name())
                    .into_iter()
                    .filter_map(|name| self.lookup(name))
                    .map(|t| self.reference_info(t))
                    .collect(),
            )
        }
        o
    }
    /// Build the complete __schema response including deprecated members.
    pub fn introspection(&self) -> Value {
        let root = |op: &str| self.roots.get(op).map(|name| json!({"name":name}));
        let types: Vec<_> = self
            .type_names()
            .into_iter()
            .filter_map(|name| self.lookup(name))
            .map(|t| self.info(t))
            .collect();
        let directives:Vec<_>=self.directive_list().map(|d|json!({"name":d.name(),"description":description(d),"args":self.inputs(d,"arguments"),"isRepeatable":d.repeatable,"locations":d.members("locations").map(Node::name).collect::<Vec<_>>()})).collect();
        json!({"__schema":{"description":self.definitions.iter().find(|n|n.value=="schema").and_then(description),"queryType":root("query"),"mutationType":root("mutation"),"subscriptionType":root("subscription"),"types":types,"directives":directives}})
    }
}
