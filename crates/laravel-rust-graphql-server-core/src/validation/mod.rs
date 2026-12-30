//! DocumentValidator rules translated from webonyx/graphql-php 15.54.6 (MIT).
mod conflicts;
mod cost;
pub(crate) use cost::operation_cost;
mod fragments;
mod values;
use crate::{
    language::{Node, print},
    types::Schema,
};
use serde::Serialize;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
};
use values::quoted;
pub(crate) use values::suggest;

/// One-based error location.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Location {
    /// Source line.
    pub line: usize,
    /// Source column.
    pub column: usize,
}
/// Client-facing validation error.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Error {
    /// PHP diagnostic.
    pub message: String,
    /// All contributing syntax locations.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub locations: Vec<Location>,
}
/// Additional document-level validation rule.
pub type Rule = fn(&Schema, &Node) -> Vec<Error>;
/// Rule selection and query restrictions.
#[derive(Default)]
pub struct Options {
    /// Optional allowlist of rule names.
    pub rules: Option<HashSet<String>>,
    /// Additional application rules.
    pub custom: Vec<Rule>,
    /// Field depth ceiling.
    pub depth: usize,
    /// Expanded field count ceiling.
    pub complexity: usize,
    /// Boolean variables for include and skip.
    pub variables: HashMap<String, bool>,
    /// Forbid schema introspection.
    pub disable_introspection: bool,
}
#[derive(Clone, Copy)]
struct Usage<'a> {
    variable: &'a Node,
    expected: Option<&'a Node>,
    has_default: bool,
}
struct Context<'a> {
    schema: &'a Schema,
    options: &'a Options,
    errors: RefCell<Vec<Error>>,
    fragments: HashMap<&'a str, &'a Node>,
    directives: HashMap<&'a str, &'a Node>,
    used: RefCell<HashSet<&'a str>>,
    visited: RefCell<HashSet<&'a str>>,
    uses: RefCell<HashMap<usize, Vec<Usage<'a>>>>,
    owner: Cell<usize>,
    budget: Cell<usize>,
    compared: RefCell<HashMap<(usize, usize), bool>>,
}
fn key(n: &Node) -> usize {
    std::ptr::from_ref(n) as usize
}
fn label(n: &Node) -> &str {
    n.child("alias").map_or_else(|| n.name(), Node::name)
}
fn composite(n: &Node) -> bool {
    matches!(n.value.as_str(), "union" | "interface" | "type")
}
fn names<'a>(n: &'a Node, role: &'static str) -> Vec<&'a str> {
    n.members(role).map(Node::name).collect()
}
/// Validate a document in source order without invoking application resolvers.
pub fn validate(schema: &Schema, doc: &Node, options: &Options) -> Vec<Error> {
    validate_with_budget(schema, doc, options, &mut 32768)
}
pub(crate) fn validate_with_budget(
    schema: &Schema,
    doc: &Node,
    options: &Options,
    left: &mut usize,
) -> Vec<Error> {
    let mut c = Context {
        schema,
        options,
        errors: RefCell::new(vec![]),
        fragments: HashMap::new(),
        directives: HashMap::new(),
        used: RefCell::default(),
        visited: RefCell::default(),
        uses: RefCell::default(),
        owner: Cell::new(0),
        budget: Cell::new(*left),
        compared: RefCell::default(),
    };
    let mut ops = 0;
    for d in &doc.children {
        match d.kind.as_str() {
            "OperationDefinition" => ops += 1,
            "FragmentDefinition" => {
                c.fragments.insert(d.name(), d);
            }
            _ => {
                if d.kind == "DirectiveDefinition" {
                    c.directives.insert(d.name(), d);
                }
                let k = if d.value == "schema" {
                    "schema".into()
                } else {
                    format!("\"{}\"", d.name())
                };
                c.report(
                    "ExecutableDefinitions",
                    format!("The {k} definition is not executable."),
                    &[d],
                )
            }
        }
    }
    let mut ends = vec![];
    let mut operations = HashMap::new();
    let mut frags = HashMap::new();
    for d in &doc.children {
        if !c.charge() {
            break;
        }
        c.owner.set(key(d));
        match d.kind.as_str() {
            "OperationDefinition" => {
                if let Some(n) = d.child("name") {
                    c.unique(&mut operations, "Operation", n)
                } else if ops > 1 {
                    c.report(
                        "LoneAnonymousOperation",
                        "This anonymous operation must be the only defined operation.",
                        &[d],
                    )
                }
                let root = schema.roots.get(&d.value).and_then(|name| schema.lookup(name));
                if d.value == "subscription"
                    && let Some(r) = root
                {
                    c.subscription(d, r)
                }
                c.duplicate_directives(d);
                let mut vars = HashMap::new();
                for v in d.members("variableDefinitions") {
                    let Some(var) = v.child("variable").and_then(|n| n.child("name")) else {
                        continue;
                    };
                    c.unique(&mut vars, "Variable", var);
                    let Some(t) = v.child("type") else { continue };
                    if schema.lookup(t.name()).is_some_and(composite) {
                        c.report(
                            "VariablesAreInputTypes",
                            format!(
                                "Variable \"${}\" cannot be non-input type \"{}\".",
                                var.value,
                                print(t)
                            ),
                            &[t],
                        )
                    }
                    c.known(t);
                    if let Some(val) = v.child("defaultValue") {
                        c.value(val, Some(t), false)
                    }
                    c.duplicate_directives(v);
                    c.check_directives(v, "VARIABLE_DEFINITION")
                }
                c.check_directives(d, &d.value.to_uppercase());
                c.selection(d.child("selectionSet"), root);
                ends.push((d, c.errors.borrow().len()));
            }
            "FragmentDefinition" => {
                let Some(cond) = d.child("typeCondition") else {
                    continue;
                };
                let def = schema.lookup(cond.name());
                if def.is_some_and(|t| !composite(t)) {
                    c.report(
                        "FragmentsOnCompositeTypes",
                        format!(
                            "Fragment \"{}\" cannot condition on non composite type \"{}\".",
                            d.name(),
                            cond.name()
                        ),
                        &[cond],
                    )
                }
                if let Some(n) = d.child("name") {
                    c.unique(&mut frags, "Fragment", n)
                }
                c.cycles(d, &mut HashMap::new(), &mut vec![]);
                c.duplicate_directives(d);
                c.known(cond);
                c.check_directives(d, "FRAGMENT_DEFINITION");
                c.selection(d.child("selectionSet"), def)
            }
            _ => c.sdl(d),
        }
    }
    for (d, pos) in ends.into_iter().rev() {
        let before = c.errors.borrow().len();
        c.variables(d);
        c.limits(d, false);
        let mut errors = c.errors.borrow_mut();
        errors[pos..].rotate_left(before - pos);
    }
    for d in &doc.children {
        if d.kind == "FragmentDefinition" && !c.used.borrow().contains(d.name()) {
            c.report(
                "NoUnusedFragments",
                format!("Fragment \"{}\" is never used.", d.name()),
                &[d],
            )
        }
    }
    if options.complexity > 0 {
        for d in &doc.children {
            if !c.errors.borrow().is_empty() {
                break;
            }
            if d.kind == "OperationDefinition" {
                c.limits(d, true)
            }
        }
    }
    *left = c.budget.get();
    let mut errors = c.errors.into_inner();
    for rule in &options.custom {
        errors.extend(
            rule(schema, doc)
                .into_iter()
                .take(100usize.saturating_sub(errors.len())),
        )
    }
    errors
}
impl<'a> Context<'a> {
    fn charge(&self) -> bool {
        let n = self.budget.get();
        self.budget.set(n.saturating_sub(1));
        if n == 1 {
            self.errors.borrow_mut().push(Error {
                message: "Request limit exceeded.".into(),
                locations: vec![],
            })
        }
        n > 1 && self.errors.borrow().len() < 100
    }
    fn report(&self, rule: &str, msg: impl Into<String>, nodes: &[&Node]) {
        if self.errors.borrow().len() >= 100 || self.options.rules.as_ref().is_some_and(|r| !r.contains(rule))
        {
            return;
        }
        self.errors.borrow_mut().push(Error {
            message: msg.into(),
            locations: nodes
                .iter()
                .filter_map(|n| n.loc.as_ref())
                .map(|t| Location {
                    line: t.line,
                    column: t.column,
                })
                .collect(),
        })
    }
    fn unique(&self, seen: &mut HashMap<&'a str, &'a Node>, kind: &str, n: &'a Node) {
        if let Some(prev) = seen.get(n.name()) {
            self.report(
                &format!("Unique{kind}Names"),
                format!(
                    "There can be only one {} named \"{}\".",
                    kind.to_lowercase(),
                    n.name()
                ),
                &[prev, n],
            )
        } else {
            seen.insert(n.name(), n);
        }
    }
    fn overlap(&self, a: &Node, b: &Node) -> bool {
        if a.name() == b.name() || (a.value == "interface" && b.value == "interface") {
            return true;
        }
        let mut set: HashSet<_> = self.schema.possible_types(a.name()).into_iter().collect();
        set.insert(a.name());
        set.contains(b.name())
            || self
                .schema
                .possible_types(b.name())
                .iter()
                .any(|k| set.contains(k))
    }
    fn suggest(&self, input: &str, opts: Vec<&str>, prefix: &str) -> String {
        for opt in &opts {
            if self.errors.borrow().len() >= 100 || self.budget.get() == 0 {
                return String::new();
            }
            let cost = 1 + input.len().min(256) * opt.len().min(256) / 64;
            self.budget.set(self.budget.get().saturating_sub(cost).max(1));
            if !self.charge() {
                return String::new();
            }
        }
        suggest(input, opts, prefix)
    }
    fn known(&self, t: &Node) {
        let mut n = t;
        while n.kind != "NamedType" {
            let Some(inner) = n.child("type") else { return };
            n = inner
        }
        if self.schema.lookup(n.name()).is_none() {
            self.report(
                "KnownTypeNames",
                format!(
                    "Unknown type \"{}\".{}",
                    n.name(),
                    self.suggest(n.name(), self.schema.type_names(), "")
                ),
                &[n],
            )
        }
    }
    fn sdl(&self, n: &'a Node) {
        self.duplicate_directives(n);
        if n.kind == "NamedType" {
            self.known(n)
        }
        if n.kind == "Directive" {
            return;
        }
        let loc = match n.value.as_str() {
            "type" => "OBJECT",
            "input" => "INPUT_OBJECT",
            "union" => "UNION",
            "scalar" => "SCALAR",
            "interface" => "INTERFACE",
            "enum" => "ENUM",
            "schema" => "SCHEMA",
            _ => match n.kind.as_str() {
                "FieldDefinition" => "FIELD_DEFINITION",
                "InputValueDefinition" => "INPUT_FIELD_DEFINITION",
                "EnumValueDefinition" => "ENUM_VALUE",
                _ => "",
            },
        };
        self.check_directives(n, loc);
        for child in &n.children {
            if child.role != "directives" {
                self.sdl(child)
            }
        }
    }
    fn selection(&self, set: Option<&'a Node>, parent: Option<&'a Node>) {
        self.select_set(set, parent, false)
    }
    fn select_set(&self, set: Option<&'a Node>, parent: Option<&'a Node>, inline: bool) {
        let Some(set) = set else { return };
        if !self.charge() {
            return;
        }
        if !inline {
            self.conflicts(set, parent);
        }
        for f in &set.children {
            if !self.charge() {
                return;
            }
            let k = f.name();
            if f.kind == "Field" {
                let mut def = None;
                let mut out = None;
                let mut ty = String::new();
                if let Some(p) = parent.filter(|p| composite(p)) {
                    def = p.find("fields", k);
                    if let Some(t) = def.and_then(|d| d.child("type")) {
                        out = self.schema.lookup(t.name());
                        ty = print(t)
                    } else if k == "__typename" {
                        out = self.schema.lookup("String");
                        ty = "String!".into()
                    } else if self.schema.roots.get("query").is_some_and(|r| r == p.name())
                        && matches!(k, "__schema" | "__type")
                    {
                        out = self
                            .schema
                            .lookup(if k == "__schema" { "__Schema" } else { "__Type" });
                        ty = if k == "__schema" { "__Schema!" } else { "__Type" }.into();
                        if self.options.disable_introspection {
                            self.report("DisableIntrospection","GraphQL introspection is not allowed, but the query contained __schema or __type",&[f])
                        }
                    } else {
                        self.unknown_field(p, f)
                    }
                }
                let sub = f.child("selectionSet");
                if let Some(t) = out {
                    if composite(t) && sub.is_none() {
                        self.report(
                            "ScalarLeafs",
                            format!("Field \"{k}\" of type \"{ty}\" must have a sub selection."),
                            &[f],
                        )
                    }
                    if !composite(t)
                        && let Some(s) = sub
                    {
                        self.report(
                            "ScalarLeafs",
                            format!("Field \"{k}\" of type \"{ty}\" must not have a sub selection."),
                            &[s],
                        )
                    }
                }
                self.duplicate_directives(f);
                self.arguments(f, def, parent);
                self.check_directives(f, "FIELD");
                self.selection(sub, out);
                self.required(f, def)
            } else {
                let mut loc = "INLINE_FRAGMENT";
                let mut cond = f.child("typeCondition");
                let mut prefix = "Fragment".to_string();
                if f.kind == "FragmentSpread" {
                    loc = "FRAGMENT_SPREAD";
                    let frag = self.fragments.get(k);
                    cond = frag.and_then(|n| n.child("typeCondition"));
                    prefix += &format!(" \"{k}\"");
                    if frag.is_none()
                        && let Some(n) = f.child("name")
                    {
                        self.report("KnownFragmentNames", format!("Unknown fragment \"{k}\"."), &[n])
                    }
                }
                let mut out = parent;
                if let Some(t) = cond {
                    out = self.schema.lookup(t.name());
                    if loc == "INLINE_FRAGMENT" && out.is_some_and(|n| !composite(n)) {
                        self.report(
                            "FragmentsOnCompositeTypes",
                            format!(
                                "Fragment cannot condition on non composite type \"{}\".",
                                t.name()
                            ),
                            &[t],
                        )
                    }
                    if let Some((a, b)) = parent.zip(out)
                        && composite(a)
                        && composite(b)
                        && !self.overlap(a, b)
                    {
                        self.report("PossibleFragmentSpreads",format!("{prefix} cannot be spread here as objects of type \"{}\" can never be of type \"{}\".",a.name(),b.name()),&[f])
                    }
                }
                self.duplicate_directives(f);
                if loc == "INLINE_FRAGMENT"
                    && let Some(t) = cond
                {
                    self.known(t)
                }
                self.check_directives(f, loc);
                self.select_set(f.child("selectionSet"), out, true)
            }
        }
    }
    fn unknown_field(&self, p: &Node, f: &Node) {
        let k = f.name();
        let mut msg = format!("Cannot query field \"{k}\" on type \"{}\".", p.name());
        let mut objects = vec![];
        let mut interfaces = vec![];
        let mut count = HashMap::new();
        for n in self
            .schema
            .possible_types(p.name())
            .into_iter()
            .filter_map(|k| self.schema.lookup(k))
        {
            if n.find("fields", k).is_none() {
                continue;
            }
            objects.push(n.name());
            for i in n.members("interfaces") {
                if self
                    .schema
                    .lookup(i.name())
                    .and_then(|t| t.find("fields", k))
                    .is_some()
                {
                    let c = count.entry(i.name()).or_insert(0);
                    if *c == 0 {
                        interfaces.push(i.name())
                    }
                    *c += 1
                }
            }
        }
        interfaces.sort_by_key(|i| std::cmp::Reverse(count[i]));
        if objects.is_empty() {
            msg += &self.suggest(k, names(p, "fields"), "")
        } else {
            interfaces.extend(objects);
            msg += &format!(
                " Did you mean to use an inline fragment on {}?",
                quoted(&interfaces)
            )
        }
        self.report("FieldsOnCorrectType", msg, &[f])
    }
}
