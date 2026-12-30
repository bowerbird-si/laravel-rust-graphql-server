//! Schema construction, extension and validation.
use super::{Builtin, Scalar};
use crate::language::{Node, Options, parse, print};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// An application type factory evaluated while building the registry.
pub type Lazy = Box<dyn FnOnce() -> Result<Node, String> + Send>;

impl Node {
    /// Name of this declaration or the innermost named type.
    pub fn name(&self) -> &str {
        let mut node = self;
        loop {
            if node.kind == "Name" {
                return &node.value;
            }
            if let Some(name) = node.child("name") {
                return &name.value;
            }
            let Some(inner) = node.child("type") else {
                return "";
            };
            node = inner
        }
    }
    /// Children occupying a particular role, in declaration order.
    pub fn members<'a>(&'a self, role: &'static str) -> impl Iterator<Item = &'a Node> {
        self.children.iter().filter(move |c| c.role == role)
    }
    /// Find a field, directive, argument or other named member.
    pub fn find(&self, role: &'static str, name: &str) -> Option<&Node> {
        self.members(role).find(|n| n.name() == name)
    }
    /// Whether an input value must be provided.
    pub fn required(&self) -> bool {
        self.child("type").is_some_and(|t| t.kind == "NonNullType") && self.child("defaultValue").is_none()
    }
}

/// Validated definitions with ordered traversal and indexed type lookup.
#[derive(Clone)]
pub struct Schema {
    source: String,
    /// User definitions in declaration order.
    pub definitions: Vec<Node>,
    /// Root type names by operation.
    pub roots: HashMap<String, String>,
    /// Scalar hooks by type name.
    pub scalars: HashMap<String, Arc<dyn Scalar>>,
    types: HashMap<String, usize>,
    directives: HashMap<String, usize>,
    schema: Option<usize>,
    builtins: Vec<Node>,
}
impl Schema {
    /// Parse SDL and validate the resulting graph.
    pub fn from_sdl(source: &str) -> Result<Self, String> {
        let doc = crate::language::parse_schema(source).map_err(|e| e.message)?;
        Self::build_source(source, doc.children, vec![])
    }
    /// Return a new schema with the additional SDL applied.
    pub fn extend(&self, source: &str) -> Result<Self, String> {
        let mut defs = self.definitions.clone();
        defs.extend(
            crate::language::parse_schema(source)
                .map_err(|e| e.message)?
                .children,
        );
        let mut result = Self::build(defs, vec![])?;
        result.scalars.clone_from(&self.scalars);
        Ok(result)
    }
    /// Build a registry from syntax nodes and deferred type factories.
    pub fn build(definitions: Vec<Node>, lazy: Vec<Lazy>) -> Result<Self, String> {
        Self::build_source("", definitions, lazy)
    }
    fn build_source(source: &str, mut definitions: Vec<Node>, lazy: Vec<Lazy>) -> Result<Self, String> {
        for load in lazy {
            definitions.push(load()?)
        }
        let builtins = parse(
            "scalar String scalar Boolean scalar Int scalar Float scalar ID",
            Options::default(),
        )
        .map_err(|e| e.message)?
        .children;
        let mut s = Self {
            source: source.into(),
            definitions: vec![],
            roots: HashMap::new(),
            scalars: HashMap::new(),
            types: HashMap::new(),
            directives: HashMap::new(),
            schema: None,
            builtins,
        };
        for n in &s.builtins {
            if let Some(b) = Builtin::named(n.name()) {
                s.scalars.insert(n.name().into(), Arc::new(b));
            }
        }
        let mut extensions = vec![];
        for node in definitions {
            if node.kind.ends_with("Extension") {
                extensions.push(node);
                continue;
            }
            let index = s.definitions.len();
            let name = node.name();
            match node.kind.as_str() {
                "SchemaDefinition" => {
                    if let Some(prev) = s.schema.replace(index) {
                        let mut msg = "Must provide only one schema definition.".to_owned();
                        for a in s.definitions[prev].members("operationTypes") {
                            if node.members("operationTypes").any(|b| b.value == a.value) {
                                msg += &format!("\n\nThere can be only one {} type in schema.", a.value)
                            }
                        }
                        return Err(msg);
                    }
                }
                "DirectiveDefinition" => {
                    if s.directives.insert(name.into(), index).is_some() {
                        return Err(format!("There can be only one directive named \"@{name}\"."));
                    }
                }
                "ScalarTypeDefinition"
                | "EnumTypeDefinition"
                | "ObjectTypeDefinition"
                | "InterfaceTypeDefinition"
                | "UnionTypeDefinition"
                | "InputObjectTypeDefinition" => {
                    if s.types.insert(name.into(), index).is_some() {
                        return Err(format!("There can be only one type named \"{name}\"."));
                    }
                }
                _ => return Err(format!("Cannot build a schema from {}.", node.kind)),
            }
            s.definitions.push(node);
        }
        if s.schema.is_none() {
            for root in ["Query", "Mutation", "Subscription"] {
                if s.types.contains_key(root) {
                    s.roots.insert(root.to_lowercase(), root.into());
                }
            }
        }
        for mut ext in extensions {
            let name = ext.name();
            let index = if ext.kind == "SchemaExtension" {
                if let Some(i) = s.schema {
                    i
                } else {
                    ext.kind = "SchemaDefinition".into();
                    s.schema = Some(s.definitions.len());
                    s.definitions.push(ext);
                    continue;
                }
            } else {
                *s.types
                    .get(name)
                    .ok_or_else(|| format!("Cannot extend type \"{name}\" because it is not defined."))?
            };
            let base = &mut s.definitions[index];
            if base.value != ext.value {
                return Err(format!("Cannot extend non-{} type \"{name}\".", ext.value));
            }
            base.children
                .extend(ext.children.into_iter().filter(|n| n.role != "name"));
        }
        if let Some(i) = s.schema {
            for op in s.definitions[i].members("operationTypes") {
                if s.roots.insert(op.value.clone(), op.name().into()).is_some() {
                    return Err(format!("There can be only one {} type in schema.", op.value));
                }
            }
        }
        s.assert_valid()?;
        Ok(s)
    }
    /// Look up a type by name.
    pub fn get(&self, name: &str) -> Option<&Node> {
        self.types
            .get(name)
            .and_then(|i| self.definitions.get(*i))
            .or_else(|| self.builtins.iter().find(|t| t.name() == name))
    }
    /// Look up a directive by name.
    pub fn directive(&self, name: &str) -> Option<&Node> {
        self.directives.get(name).and_then(|i| self.definitions.get(*i))
    }
    /// Find concrete members of an interface or union.
    pub fn possible_types(&self, name: &str) -> Vec<&str> {
        let Some(def) = self.get(name) else { return vec![] };
        if def.value == "union" {
            return def.members("types").map(Node::name).collect();
        }
        self.definitions
            .iter()
            .filter(|n| n.value == "type" && n.find("interfaces", name).is_some())
            .map(Node::name)
            .collect()
    }
    fn check_directives(&self, n: &Node) -> Result<(), String> {
        for d in n.members("directives") {
            let name = d.name();
            let Some(def) = self.directive(name) else {
                if matches!(name, "deprecated" | "specifiedBy" | "oneOf" | "include" | "skip") {
                    continue;
                }
                return Err(format!("Unknown directive \"@{name}\"."));
            };
            for a in d.members("arguments") {
                if def.find("arguments", a.name()).is_none() {
                    return Err(format!(
                        "Unknown argument \"{}\" on directive \"@{name}\".",
                        a.name()
                    ));
                }
            }
            for a in def.members("arguments") {
                if a.required() && d.find("arguments", a.name()).is_none() {
                    return Err(format!(
                        "Directive \"@{name}\" argument \"{}\" of type \"{}\" is required but not provided.",
                        a.name(),
                        a.child("type").map(print).unwrap_or_default()
                    ));
                }
            }
        }
        Ok(())
    }
    fn reference(&self, n: &Node, input: bool, path: &str) -> Result<(), String> {
        let t = n
            .child("type")
            .ok_or_else(|| format!("Missing type for {path}."))?;
        let def = self
            .get(t.name())
            .ok_or_else(|| format!("Unknown type \"{}\".", t.name()))?;
        if input && !matches!(def.value.as_str(), "scalar" | "enum" | "input") {
            return Err(self.locate(
                format!("The type of {path} must be Input Type but got: {}.", print(t)),
                &[t],
            ));
        }
        if !input && def.value == "input" {
            return Err(self.locate(
                format!("The type of {path} must be Output Type but got: {}.", print(t)),
                &[t],
            ));
        }
        Ok(())
    }
    fn arguments(&self, n: &Node, path: &str) -> Result<(), String> {
        let mut seen = HashSet::new();
        for a in n.members("arguments") {
            let key = format!("{path}({}:)", a.name());
            if !seen.insert(a.name()) {
                return Err(format!("Argument \"{key}\" can only be defined once."));
            }
            self.reference(a, true, &key)?;
            self.check_directives(a)?
        }
        Ok(())
    }
    /// Validate roots, field types, arguments and abstract types.
    pub fn assert_valid(&self) -> Result<(), String> {
        if !self.roots.contains_key("query") {
            return Err("Query root type must be provided.".into());
        }
        for op in ["Query", "Mutation", "Subscription"] {
            if let Some(name) = self.roots.get(&op.to_lowercase()) {
                let t = self
                    .get(name)
                    .ok_or_else(|| format!("Unknown type \"{name}\"."))?;
                if t.value != "type" {
                    return Err(format!(
                        "{op} root type must be Object type, it cannot be {name}."
                    ));
                }
            }
        }
        for n in &self.definitions {
            let name = n.name();
            self.check_directives(n)?;
            match n.value.as_str() {
                "directive" => self.arguments(n, &format!("@{name}"))?,
                "type" | "interface" if n.child("fields").is_none() => {
                    return Err(format!("Type {name} must define one or more fields."));
                }
                "input" if n.child("fields").is_none() => {
                    return Err(format!(
                        "Input Object type {name} must define one or more fields."
                    ));
                }
                "enum" if n.child("values").is_none() => {
                    return Err(format!("Enum type {name} must define one or more values."));
                }
                "union" if n.child("types").is_none() => {
                    return Err(format!("Union type {name} must define one or more member types."));
                }
                _ => {}
            }
            let mut seen = HashSet::new();
            for f in n.members("fields") {
                let key = format!("{name}.{}", f.name());
                if !seen.insert(f.name()) {
                    return Err(format!("Field \"{key}\" can only be defined once."));
                }
                self.check_directives(f)?;
                self.reference(f, n.value == "input", &key)?;
                self.arguments(f, &key)?;
                if n.find("directives", "oneOf").is_some() {
                    if f.child("type").is_some_and(|t| t.kind == "NonNullType") {
                        return Err(format!(
                            "OneOf input object type {name} field {} must be nullable.",
                            f.name()
                        ));
                    }
                    if f.child("defaultValue").is_some() {
                        return Err(format!(
                            "OneOf input object type {name} field {} cannot have a default value.",
                            f.name()
                        ));
                    }
                }
            }
            for v in n.members("values") {
                if !seen.insert(v.name()) {
                    return Err(format!(
                        "Enum value \"{name}.{}\" can only be defined once.",
                        v.name()
                    ));
                }
            }
            let mut union = HashSet::new();
            for m in n.members("types") {
                if !union.insert(m.name()) {
                    return Err(format!(
                        "Union type {name} can only include type {} once.",
                        m.name()
                    ));
                }
                if self.get(m.name()).is_none_or(|t| t.value != "type") {
                    return Err(self.locate(
                        format!(
                            "Union type {name} can only include Object types, it cannot include {}.",
                            m.name()
                        ),
                        &[m],
                    ));
                }
            }
            for i in n.members("interfaces") {
                let iface = self
                    .get(i.name())
                    .filter(|t| t.value == "interface")
                    .ok_or_else(|| {
                        format!(
                            "Type {name} must only implement Interface types, it cannot implement {}.",
                            i.name()
                        )
                    })?;
                self.contract(n, iface)?;
            }
        }
        self.input_cycles()
    }
}
impl Schema {
    fn locate(&self, mut msg: String, nodes: &[&Node]) -> String {
        if self.source.is_empty() {
            return msg;
        }
        let source = crate::language::Source::new(&self.source, "");
        for node in nodes {
            let Some(t) = &node.loc else { continue };
            msg += &format!("\n\nGraphQL request ({}:{})\n", t.line, t.column);
            for i in t.line.saturating_sub(1).max(1)..=t.line + 1 {
                if let Some(line) = source.line(i) {
                    let prefix = format!("{i}: ");
                    msg += &format!("{prefix}{line}\n");
                    if i == t.line {
                        msg += &format!("{}^\n", " ".repeat(prefix.len() + t.column - 1))
                    }
                }
            }
            msg.pop();
        }
        msg + "\n"
    }
}
impl Schema {
    fn subtype(&self, expected: &Node, actual: &Node) -> bool {
        if actual.kind == "NonNullType" && expected.kind != "NonNullType" {
            return actual.child("type").is_some_and(|t| self.subtype(expected, t));
        }
        if actual.kind != expected.kind {
            return false;
        }
        if actual.kind != "NamedType" {
            return expected
                .child("type")
                .zip(actual.child("type"))
                .is_some_and(|(a, b)| self.subtype(a, b));
        }
        expected.name() == actual.name()
            || self.possible_types(expected.name()).contains(&actual.name())
            || self
                .get(actual.name())
                .is_some_and(|n| n.find("interfaces", expected.name()).is_some())
    }
    fn contract(&self, n: &Node, iface: &Node) -> Result<(), String> {
        let (parent, child) = (iface.name(), n.name());
        if parent == child {
            return Err(format!(
                "Type {child} cannot implement itself because it would create a circular reference."
            ));
        }
        for other in iface.members("interfaces") {
            if n.find("interfaces", other.name()).is_none() {
                return Err(format!(
                    "Type {child} must implement {} because it is implemented by {parent}.",
                    other.name()
                ));
            }
        }
        for f in iface.members("fields") {
            let k = f.name();
            let Some(implementation) = n.find("fields", k) else {
                return Err(self.locate(
                    format!("Interface field {parent}.{k} expected but {child} does not provide it."),
                    &[f, n],
                ));
            };
            if let Some((a, b)) = f.child("type").zip(implementation.child("type"))
                && !self.subtype(a, b)
            {
                return Err(self.locate(
                    format!(
                        "Interface field {parent}.{k} expects type {} but {child}.{k} is type {}.",
                        print(a),
                        print(b)
                    ),
                    &[a, b],
                ));
            }
            for arg in f.members("arguments") {
                let key = arg.name();
                let Some(other) = implementation.find("arguments", key) else {
                    return Err(self.locate(format!("Interface field argument {parent}.{k}({key}:) expected but {child}.{k} does not provide it."),&[arg,implementation]));
                };
                if let Some((a, b)) = arg.child("type").zip(other.child("type"))
                    && print(a) != print(b)
                {
                    return Err(self.locate(format!("Interface field argument {parent}.{k}({key}:) expects type {} but {child}.{k}({key}:) is type {}.",print(a),print(b)),&[a,b]));
                }
            }
            for arg in implementation.members("arguments") {
                if arg.required() && f.find("arguments", arg.name()).is_none() {
                    return Err(self.locate(format!("Object field {child}.{k} includes required argument {} that is missing from the Interface field {parent}.{k}.",arg.name()),&[arg,f]));
                }
            }
        }
        Ok(())
    }
    fn input_cycles(&self) -> Result<(), String> {
        let mut done = HashSet::new();
        for d in self.definitions.iter().filter(|n| n.value == "input") {
            if done.contains(d.name()) {
                continue;
            }
            let mut active = HashMap::from([(d.name(), 0usize)]);
            let mut stack = vec![(d, d.members("fields"))];
            let mut path = vec![];
            while let Some((def, fields)) = stack.last_mut() {
                let Some(f) = fields.next() else {
                    done.insert(def.name());
                    active.remove(def.name());
                    stack.pop();
                    path.pop();
                    continue;
                };
                let Some(t) = f
                    .child("type")
                    .filter(|t| t.kind == "NonNullType")
                    .and_then(|t| t.child("type"))
                    .filter(|t| t.kind == "NamedType")
                else {
                    continue;
                };
                let k = t.name();
                let Some(target) = self.get(k).filter(|n| n.value == "input" && !done.contains(k)) else {
                    continue;
                };
                path.push(f);
                if let Some(&i) = active.get(k) {
                    let keys = path[i..].iter().map(|n| n.name()).collect::<Vec<_>>().join(".");
                    return Err(self.locate(format!("Cannot reference Input Object \"{k}\" within itself through a series of non-null fields: \"{keys}\"."),&path[i..]));
                }
                active.insert(k, path.len());
                stack.push((target, target.members("fields")));
            }
        }
        Ok(())
    }
}
