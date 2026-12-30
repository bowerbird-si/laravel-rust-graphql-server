//! Field collection and completion translated from ReferenceExecutor (MIT).
use super::*;
use std::{
    cell::{Cell, OnceCell},
    collections::HashSet,
};
use values::{raw, unwrap_type};

pub(super) struct Execution<'a> {
    pub schema: &'a Schema,
    pub req: &'a Request,
    pub vars: Value,
    pub errors: Vec<Value>,
    remaining: Cell<usize>,
    fragments: HashMap<&'a str, &'a Node>,
    meta: OnceCell<Value>,
    mutation: bool,
}
struct Selection<'a> {
    field: &'a Node,
    key: &'a str,
    children: Vec<&'a Node>,
}
enum Pending {
    Ready(Value),
    Later(Promise),
}
pub(super) fn location(n: &Node) -> Value {
    n.loc
        .as_ref()
        .map(|t| json!([{"line":t.line,"column":t.column}]))
        .unwrap_or_default()
}
fn label(n: &Node) -> &str {
    n.child("alias").map_or_else(|| n.name(), Node::name)
}
fn children(n: &Node) -> impl Iterator<Item = &Node> {
    n.child("selectionSet").into_iter().flat_map(|s| &s.children)
}
impl<'a> Execution<'a> {
    pub fn new(schema: &'a Schema, req: &'a Request, doc: &'a Node) -> Self {
        Self {
            schema,
            req,
            vars: json!({}),
            errors: vec![],
            remaining: Cell::new(10000),
            fragments: doc
                .children
                .iter()
                .filter(|n| n.kind == "FragmentDefinition")
                .map(|n| (n.name(), n))
                .collect(),
            meta: OnceCell::new(),
            mutation: false,
        }
    }
    pub fn spend(&self) -> bool {
        let n = self.remaining.get().saturating_sub(1);
        self.remaining.set(n);
        n > 0
    }
    fn check(&self, op: &Node, budget: &mut [usize; 4]) -> bool {
        let mut stack = vec![(op, 1, 0, HashSet::new())];
        while let Some((n, depth, h, active)) = stack.pop() {
            if h > 48 {
                return false;
            }
            let mut counts = HashMap::new();
            for f in children(n) {
                budget[0] += 1;
                if budget[0] > 4096 || f.name().len() > 256 {
                    return false;
                }
                match f.kind.as_str() {
                    "Field" => {
                        let count = counts.entry(label(f)).or_insert(0);
                        budget[0] += *count;
                        *count += 1;
                        budget[1] += 1;
                        budget[2] += usize::from(f.child("alias").is_some());
                        if depth > self.schema.depth
                            || budget[0] > 4096
                            || budget[1] > 1000
                            || budget[2] > 100
                            || label(f).len() > 256
                        {
                            return false;
                        }
                        if f.child("selectionSet").is_some() {
                            stack.push((f, depth + 1, h + 1, active.clone()))
                        }
                    }
                    "InlineFragment" => stack.push((f, depth, h + 1, active.clone())),
                    "FragmentSpread" => {
                        budget[3] += 1;
                        if budget[3] > 128 {
                            return false;
                        }
                        if let Some(&frag) = self.fragments.get(f.name()) {
                            let mut next = active.clone();
                            if next.insert(f.name()) {
                                stack.push((frag, depth, h + 1, next))
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        true
    }
    pub fn run(mut self, doc: &'a Node) -> Value {
        let ops: Vec<_> = doc
            .children
            .iter()
            .filter(|n| n.kind == "OperationDefinition")
            .collect();
        if self.req.http {
            let mut matches = ops.iter().filter(|n| {
                self.req
                    .operation_name
                    .as_deref()
                    .is_none_or(|k| k.is_empty() || n.name() == k)
            });
            let Some(selected) = matches.next() else {
                return failure("Failed to determine operation type");
            };
            if matches.next().is_some() {
                return failure("Failed to determine operation type");
            }
            if self.req.read_only && selected.value != "query" {
                return failure("GET supports only query operation");
            }
        }
        let mut budget = [0; 4];
        if !ops.iter().all(|op| self.check(op, &mut budget)) {
            return failure(LIMIT);
        }
        let options = validation::Options {
            complexity: self.schema.complexity,
            disable_introspection: !self.schema.introspection,
            variables: self
                .req
                .variables
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(k, v)| Some((k.clone(), v.as_bool()?)))
                .collect(),
            ..Default::default()
        };
        let errors = validation::validate(&self.schema.parsed, doc, &options);
        if !errors.is_empty() {
            return json!({"errors":errors});
        }
        let op = if let Some(k) = self.req.operation_name.as_deref().filter(|s| !s.is_empty()) {
            let Some(&op) = ops.iter().find(|n| n.name() == k) else {
                return failure(&format!("Unknown operation named \"{k}\"."));
            };
            op
        } else {
            match ops.as_slice() {
                [] => return failure("Must provide an operation."),
                [op] => *op,
                _ => return failure("Must provide operation name if query contains multiple operations."),
            }
        };
        if self.req.read_only && op.value != "query" {
            return failure("GET supports only query operation");
        }
        let Some(root) = self.schema.parsed.roots.get(&op.value) else {
            return json!({"errors":[{"message":format!("Schema is not configured for {}s.",op.value),"locations":location(op)}]});
        };
        self.mutation = op.value == "mutation";
        self.variables(op);
        if self.remaining.get() == 0 {
            return failure(LIMIT);
        }
        if !self.errors.is_empty() {
            return json!({"errors":self.errors});
        }
        let data = self.object(root, &self.req.root, children(op).collect(), &mut vec![]);
        let mut out = json!({});
        if !self.errors.is_empty() {
            out["errors"] = Value::Array(self.errors)
        }
        if let Ok(v) = data {
            out["data"] = v
        }
        out
    }
    fn matches(&self, typ: &str, cond: &str) -> bool {
        typ.is_empty()
            || cond.is_empty()
            || typ == cond
            || self.schema.parsed.possible_types(cond).contains(&typ)
    }
    fn included(&self, n: &Node) -> bool {
        for d in n.members("directives") {
            if matches!(d.name(), "skip" | "include")
                && let Some(v) = d.find("arguments", "if").and_then(|a| a.child("value"))
                && raw(v, &self.vars) == (d.name() == "skip")
            {
                return false;
            }
        }
        true
    }
    fn collect(&self, typ: &str, mut stack: Vec<&'a Node>) -> Vec<Selection<'a>> {
        stack.reverse();
        let mut fields = Vec::<Selection>::new();
        let mut seen = HashSet::new();
        let mut keys = HashMap::new();
        while let Some(mut f) = stack.pop() {
            if !self.spend() {
                break;
            }
            if !self.included(f) {
                continue;
            }
            if f.kind == "Field" {
                let key = label(f);
                let idx = *keys.entry(key).or_insert_with(|| {
                    fields.push(Selection {
                        field: f,
                        key,
                        children: vec![],
                    });
                    fields.len() - 1
                });
                fields[idx].children.extend(children(f));
                continue;
            }
            if f.kind == "FragmentSpread" {
                if !seen.insert(f.name()) {
                    continue;
                }
                let Some(&def) = self.fragments.get(f.name()) else {
                    continue;
                };
                f = def
            }
            if f.child("typeCondition")
                .is_none_or(|t| self.matches(typ, t.name()))
                && let Some(set) = f.child("selectionSet")
            {
                stack.extend(set.children.iter().rev())
            }
        }
        fields
    }
    fn report(&mut self, n: &Node, path: &[Value], err: Error) {
        if self.errors.len() >= 100 {
            return;
        }
        let mut item = json!({"message":err.to_string(),"locations":location(n),"path":path});
        match err {
            Error::Client(_, ext) if ext.as_object().is_some_and(|o| !o.is_empty()) => {
                item["extensions"] = ext
            }
            Error::Internal(msg) if self.schema.debug => item["extensions"] = json!({"debugMessage":msg}),
            _ => {}
        }
        self.errors.push(item)
    }
    fn introspect(&self, typ: &str, parent: &Value, k: &str, args: &Value) -> Value {
        let schema = &self.meta.get_or_init(|| self.schema.parsed.introspection())["__schema"];
        let lookup = |key: &Value| {
            schema["types"]
                .as_array()
                .and_then(|types| types.iter().find(|t| t["name"] == *key))
        };
        if k == "__schema" {
            return schema.clone();
        }
        if k == "__type" {
            return lookup(&args["name"]).cloned().unwrap_or_default();
        }
        let parent = if typ == "__Type" && parent["name"].is_string() {
            lookup(&parent["name"]).unwrap_or(parent)
        } else {
            parent
        };
        if let Some(items) = parent[k].as_array()
            && args["includeDeprecated"] != true
        {
            return Value::Array(
                items
                    .iter()
                    .filter(|v| v["isDeprecated"] != true)
                    .cloned()
                    .collect(),
            );
        }
        parent[k].clone()
    }
    fn resolve(
        &self,
        typ: &str,
        parent: &Value,
        f: &Selection<'a>,
        def: Option<&Node>,
    ) -> Result<Pending, Error> {
        let k = f.field.name();
        let mut args = def
            .map(|d| self.args(d, f.field, "arguments", 0))
            .unwrap_or_else(|| json!({}));
        if k == "__type"
            && let Some(v) = f.field.find("arguments", "name").and_then(|a| a.child("value"))
        {
            args["name"] = raw(v, &self.vars)
        }
        if typ.starts_with("__") || k.starts_with("__") {
            return Ok(Pending::Ready(self.introspect(typ, parent, k, &args)));
        }
        let key = format!("{typ}.{k}");
        let projection: Vec<_> = self
            .collect("", f.children.clone())
            .into_iter()
            .map(|s| s.field)
            .collect();
        let field = Field {
            parent,
            arguments: args,
            selection: &projection,
            object_type: typ,
            name: k,
            context: self.req.context.as_deref(),
        };
        for middleware in &self.schema.middleware {
            middleware(&field)?
        }
        if let Some(factory) = self.schema.promises.get(&key) {
            return factory(field).map(Pending::Later);
        }
        if let Some(resolver) = self.schema.resolvers.get(&key) {
            return resolver(field).map(Pending::Ready);
        }
        Ok(Pending::Ready(parent[k].clone()))
    }
    fn object(
        &mut self,
        typ: &str,
        parent: &Value,
        set: Vec<&'a Node>,
        path: &mut Vec<Value>,
    ) -> Result<Value, ()> {
        let mut data = json!({});
        let mut pending = vec![];
        let fields = self.collect(typ, set);
        if self.remaining.get() == 0 {
            if self.errors.len() < 100 {
                self.errors.push(json!({"message":LIMIT}))
            }
            return Err(());
        }
        for f in fields {
            let k = f.field.name();
            if k == "__typename" {
                data[f.key] = json!(typ);
                continue;
            }
            let def = self.schema.parsed.lookup(typ).and_then(|d| d.find("fields", k));
            let special = match k {
                "__schema" => Some("__Schema!"),
                "__type" => Some("__Type"),
                _ => None,
            }
            .and_then(|t| language::parse_type(t, Default::default()).ok());
            let Some(t) = def.and_then(|d| d.child("type")).or(special.as_ref()) else {
                continue;
            };
            let resolved = catch_unwind(AssertUnwindSafe(|| self.resolve(typ, parent, &f, def)))
                .unwrap_or_else(|_| Err(Error::Internal(INTERNAL.into())));
            let key = f.key;
            if matches!(resolved, Ok(Pending::Later(_))) && !(self.mutation && path.is_empty()) {
                data[key] = Value::Null;
                pending.push((f, t.clone(), resolved));
                continue;
            }
            data[key] = self.finish(&f, t, resolved, path)?;
        }
        for (f, t, result) in pending {
            data[f.key] = self.finish(&f, &t, result, path)?
        }
        Ok(data)
    }
    fn finish(
        &mut self,
        f: &Selection<'a>,
        t: &Node,
        result: Result<Pending, Error>,
        path: &mut Vec<Value>,
    ) -> Result<Value, ()> {
        path.push(json!(f.key));
        let result = result.and_then(|p| match p {
            Pending::Ready(v) => Ok(v),
            Pending::Later(promise) => catch_unwind(AssertUnwindSafe(promise))
                .unwrap_or_else(|_| Err(Error::Internal(INTERNAL.into()))),
        });
        let value = match result {
            Ok(v) => self.complete(t, v, f, path),
            Err(err) => {
                self.report(f.field, path, err);
                nullable(t)
            }
        };
        path.pop();
        value
    }
    fn complete(
        &mut self,
        t: &Node,
        v: Value,
        f: &Selection<'a>,
        path: &mut Vec<Value>,
    ) -> Result<Value, ()> {
        if !self.spend() {
            self.report(f.field, path, Error::Client(LIMIT.into(), Value::Null));
            return Err(());
        }
        if v.is_null() {
            if t.kind == "NonNullType" {
                self.report(
                    f.field,
                    path,
                    Error::Internal("Cannot return null for non-nullable field.".into()),
                )
            }
            return nullable(t);
        }
        let inner = unwrap_type(t);
        if inner.kind == "ListType" {
            if let (Value::Array(items), Some(item)) = (v, inner.child("type")) {
                if items.len() > self.remaining.get() {
                    self.report(f.field, path, Error::Client(LIMIT.into(), Value::Null));
                    return nullable(t);
                }
                let mut out = vec![];
                for (i, v) in items.into_iter().enumerate() {
                    path.push(json!(i));
                    let result = self.complete(item, v, f, path);
                    path.pop();
                    match result {
                        Ok(value) => out.push(value),
                        Err(()) => return nullable(t),
                    }
                }
                return Ok(Value::Array(out));
            }
            self.report(f.field, path, Error::Internal("Expected iterable.".into()));
            return nullable(t);
        }
        let k = inner.name();
        let schema = &self.schema.parsed;
        let Some(def) = schema.lookup(k) else {
            return nullable(t);
        };
        if matches!(def.value.as_str(), "type" | "interface" | "union") {
            let typ = if def.value == "type" {
                k
            } else {
                v["__typename"].as_str().unwrap_or_default()
            };
            if !v.is_object() || typ.is_empty() || !self.matches(typ, k) || def.value != "type" && typ == k {
                self.report(f.field, path, Error::Internal("Expected object.".into()));
                return nullable(t);
            }
            return self
                .object(typ, &v, f.children.clone(), path)
                .or_else(|_| nullable(t));
        }
        let output = if let Some(serialize) = self.schema.scalars.get(k) {
            serialize(v)
        } else if let Some(scalar) = schema.scalars.get(k) {
            scalar.serialize(&v).map_err(Error::Internal)
        } else if def.value == "enum" && v.as_str().is_none_or(|s| def.find("values", s).is_none()) {
            Err(Error::Internal("Invalid enum value.".into()))
        } else {
            Ok(v)
        };
        output.or_else(|err| {
            self.report(f.field, path, err);
            nullable(t)
        })
    }
}
fn nullable(t: &Node) -> Result<Value, ()> {
    if t.kind == "NonNullType" {
        Err(())
    } else {
        Ok(Value::Null)
    }
}
