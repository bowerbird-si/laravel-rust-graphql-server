//! Field collection and completion translated from ReferenceExecutor (MIT).
use super::*;
use std::{
    collections::HashSet,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};
use values::{raw, unwrap_type};

use futures::{
    channel::oneshot,
    future::{poll_fn, try_join_all},
    stream::{FuturesUnordered, StreamExt},
};
use std::task::Poll;
const BUDGET: &str = "Execution budget exceeded (execution_budget).";
type Job = (AsyncPromise, oneshot::Sender<Result<Value, Error>>);
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
pub(super) struct Execution<'a> {
    pub schema: &'a Schema,
    pub req: &'a Request,
    pub vars: Value,
    pub costs: HashMap<String, usize>,
    pub errors: Vec<Value>,
    budget: Arc<Budget>,
    meta_exhausted: std::sync::atomic::AtomicBool,
    output_errors: Mutex<Vec<Value>>,
    fatal: Mutex<Option<Value>>,
    queue: Mutex<Vec<Job>>,
    fragments: HashMap<&'a str, &'a Node>,
    meta: OnceLock<Value>,
    mutation: bool,
}
pub(super) struct Budget {
    remaining: AtomicUsize,
    meta_remaining: AtomicUsize,
    validation: AtomicUsize,
    complexity: AtomicUsize,
}
impl Budget {
    pub(super) fn new(schema: &Schema) -> Self {
        Self {
            remaining: AtomicUsize::new(schema.execution_budget),
            meta_remaining: AtomicUsize::new(schema.introspection_budget),
            validation: AtomicUsize::new(32768),
            complexity: AtomicUsize::new(schema.complexity),
        }
    }
}
struct Selection<'a> {
    field: &'a Node,
    key: &'a str,
    children: Vec<&'a Node>,
    nodes: Vec<&'a Node>,
}
enum Pending {
    Ready(Value),
    Later(AsyncPromise),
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
            costs: HashMap::new(),
            errors: vec![],
            meta_exhausted: Default::default(),
            budget: req.batch.clone().unwrap_or_else(|| Arc::new(Budget::new(schema))),
            output_errors: Mutex::default(),
            fatal: Mutex::default(),
            queue: Mutex::default(),
            fragments: doc
                .children
                .iter()
                .filter(|n| n.kind == "FragmentDefinition")
                .map(|n| (n.name(), n))
                .collect(),
            meta: OnceLock::new(),
            mutation: false,
        }
    }
    pub fn spend(&self) -> bool {
        self.charge(false, 1)
    }
    pub(super) fn charge(&self, meta: bool, cost: usize) -> bool {
        let counter = if meta {
            &self.budget.meta_remaining
        } else {
            &self.budget.remaining
        };
        let before = counter
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                Some(n.saturating_sub(cost))
            })
            .unwrap_or_default();
        if meta && before <= cost {
            self.meta_exhausted.store(true, Ordering::Relaxed)
        }
        before > cost
    }
    pub(crate) fn exhausted(&self) -> bool {
        self.budget.remaining.load(Ordering::Relaxed) == 0 || self.meta_exhausted.load(Ordering::Relaxed)
    }
    fn limit_error(&self, msg: &str) -> Value {
        if self.req.batch.is_some() {
            failure(&format!("{msg} This limit applies to the whole batch."))
        } else {
            failure(msg)
        }
    }
    fn work_error(&self) -> Value {
        self.limit_error(if self.meta_exhausted.load(Ordering::Relaxed) {
            "Introspection budget exceeded (introspection_budget)."
        } else {
            BUDGET
        })
    }
    async fn drive<T>(&self, mut work: Task<'_, T>) -> T {
        let mut running = FuturesUnordered::new();
        poll_fn(|cx| {
            loop {
                if let Poll::Ready(value) = work.as_mut().poll(cx) {
                    return Poll::Ready(value);
                }
                for (job, tx) in std::mem::take(&mut *lock(&self.queue)) {
                    running.push(async move {
                        let value = AssertUnwindSafe(job)
                            .catch_unwind()
                            .await
                            .unwrap_or_else(|_| Err(Error::Internal(INTERNAL.into())));
                        let _ = tx.send(value);
                    });
                }
                let mut progress = false;
                while let Poll::Ready(Some(())) = running.poll_next_unpin(cx) {
                    progress = true
                }
                if !progress {
                    return Poll::Pending;
                }
            }
        })
        .await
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
    pub async fn run(mut self, doc: &'a Node) -> Value {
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
        if self.schema.hooks.reject_unused {
            let mut extra: HashSet<_> = self
                .req
                .variables
                .as_object()
                .into_iter()
                .flat_map(|o| o.keys().map(String::as_str))
                .collect();
            for op in &ops {
                for d in op.members("variableDefinitions") {
                    if let Some(v) = d.child("variable") {
                        extra.remove(v.name());
                    }
                }
            }
            if !extra.is_empty() {
                let mut keys: Vec<_> = extra.into_iter().collect();
                keys.sort();
                return failure(&format!(
                    "The following variables were provided but not consumed: {}",
                    keys.join(", ")
                ));
            }
        }
        let mut budget = [0; 4];
        if !ops.iter().all(|op| self.check(op, &mut budget)) {
            return failure(LIMIT);
        }
        let options = validation::Options {
            disable_introspection: !self.schema.introspection,
            ..Default::default()
        };
        let mut left = self.budget.validation.load(Ordering::Relaxed);
        if left == 0 {
            return self.limit_error("Validation budget exceeded.");
        }
        let errors = validation::validate_with_budget(&self.schema.parsed, doc, &options, &mut left);
        self.budget.validation.store(left, Ordering::Relaxed);
        if left == 0 && self.req.batch.is_some() {
            return self.limit_error("Validation budget exceeded.");
        }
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
        self.costs = self
            .vars
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.clone(), values::weight(v)))
            .collect();
        if self.exhausted() {
            return self.work_error();
        }
        if !self.errors.is_empty() {
            return json!({"errors":self.errors});
        }
        let cost = validation::operation_cost(&self, op, self.fragments.clone(), &mut left);
        self.budget.validation.store(left, Ordering::Relaxed);
        if left == 0 {
            return self.limit_error("Validation budget exceeded.");
        }
        if self.exhausted() {
            return self.work_error();
        }
        if let Err(limit) = self
            .budget
            .complexity
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(cost))
        {
            return self.limit_error(&format!("Max query complexity should be {limit} but got {cost}."));
        }
        let data = self
            .drive(self.object(root, &self.req.root, children(op).collect(), &[]))
            .await;
        if self.exhausted() {
            return self.work_error();
        }
        if let Some(err) = lock(&self.fatal).take() {
            return err;
        }
        self.errors = lock(&self.output_errors).split_off(0);
        let mut out = json!({});
        if !self.errors.is_empty() {
            out["errors"] = Value::Array(self.errors)
        }
        if let Ok(v) = data {
            out["data"] = if v.as_object().is_some_and(|o| o.is_empty()) {
                json!([])
            } else {
                v
            }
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
            {
                if v.kind == "Variable" && self.vars[v.name()].is_null() {
                    *lock(&self.fatal) = Some(
                        json!({"errors":[{"message":r#"Argument "if" of non-null type "Boolean!" must not be null."#,"locations":location(d)}]}),
                    );
                    return false;
                }
                if raw(v, &self.vars) == (d.name() == "skip") {
                    return false;
                }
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
            if !self.charge(typ.starts_with("__") || f.name().starts_with("__"), 1) {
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
                        nodes: vec![],
                    });
                    fields.len() - 1
                });
                fields[idx].nodes.push(f);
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
    fn report(&self, f: &Selection<'_>, path: &[Value], err: Error) {
        if lock(&self.output_errors).len() >= 100 {
            return;
        }
        let locations: Vec<_> = f
            .nodes
            .iter()
            .filter_map(|n| location(n).get(0).cloned())
            .collect();
        let mut item = json!({"message":err.to_string(),"locations":locations,"path":path});
        match err {
            Error::Client(_, ext) if ext.as_object().is_some_and(|o| !o.is_empty()) => {
                item["extensions"] = ext
            }
            Error::Internal(msg) => {
                self.schema.log(path, &msg);
                if self.schema.debug {
                    item["extensions"] = json!({"debugMessage":msg})
                }
            }
            Error::Argument(_, loc) => item["locations"] = loc,
            _ => {}
        }
        lock(&self.output_errors).push(item)
    }
    fn introspect(&self, typ: &str, parent: &Value, k: &str, args: &Value) -> Value {
        let schema = &self.meta.get_or_init(|| self.schema.parsed.introspection())["__schema"];
        let lookup = |key: &Value| {
            schema["types"]
                .as_array()
                .and_then(|types| types.iter().find(|t| t["name"] == *key))
        };
        if k == "__schema" {
            return self.meta_copy(schema);
        }
        if k == "__type" {
            return lookup(&args["name"])
                .map(|v| self.meta_copy(v))
                .unwrap_or_default();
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
                    .map(|v| self.meta_copy(v))
                    .collect(),
            );
        }
        self.meta_copy(&parent[k])
    }
    fn meta_copy(&self, v: &Value) -> Value {
        if self.charge(true, values::weight(v).div_ceil(16)) {
            v.clone()
        } else {
            Value::Null
        }
    }
    fn plan(&self, typ: &str, set: &[&'a Node]) -> QueryPlan {
        let mut plan = QueryPlan::default();
        self.project(&mut plan, typ, set, &[]);
        plan
    }
    fn project(&self, plan: &mut QueryPlan, typ: &str, set: &[&'a Node], enclosing: &[&str]) {
        for &field in set {
            if !self.spend() {
                return;
            }
            plan.visits += 1;
            if !self.included(field) {
                continue;
            }
            if field.kind == "Field" {
                let child = plan.children.entry(field.name().into()).or_default();
                child.owners.insert(typ.into());
                child.owners.extend(enclosing.iter().map(|s| s.to_string()));
                if field.child("selectionSet").is_some() {
                    let next = self
                        .schema
                        .parsed
                        .lookup(typ)
                        .and_then(|d| d.find("fields", field.name()))
                        .and_then(|d| d.child("type"))
                        .map(Node::name)
                        .unwrap_or_default();
                    let before = child.visits;
                    self.project(child, next, &children(field).collect::<Vec<_>>(), &[]);
                    plan.visits += child.visits - before;
                }
            } else {
                let node = if field.kind == "FragmentSpread" {
                    let Some(&def) = self.fragments.get(field.name()) else {
                        continue;
                    };
                    def
                } else {
                    field
                };
                let next = node.child("typeCondition").map(Node::name).unwrap_or(typ);
                let mut parents = enclosing.to_vec();
                parents.push(typ);
                self.project(plan, next, &children(node).collect::<Vec<_>>(), &parents)
            }
        }
    }
    async fn resolve(
        &self,
        typ: &str,
        parent: &Value,
        f: &Selection<'a>,
        def: Option<&Node>,
    ) -> Result<Pending, Error> {
        let k = f.field.name();
        if typ.starts_with("__") || k.starts_with("__") {
            let mut args = json!({});
            for arg in f.field.members("arguments") {
                if let Some(v) = arg.child("value") {
                    if !self.charge_literal(v, true) {
                        return Err(Error::Client(BUDGET.into(), Value::Null));
                    }
                    args[arg.name()] = raw(v, &self.vars)
                }
            }
            return Ok(Pending::Ready(self.introspect(typ, parent, k, &args)));
        }
        if let Some(d) = def {
            self.check_arguments(d, f.field)?
        }
        let args = def
            .map(|d| self.args(d, f.field, "arguments", 0))
            .unwrap_or_else(|| json!({}));
        let key = format!("{typ}.{k}");
        let projection: Vec<_> = self
            .collect("", f.children.clone())
            .into_iter()
            .map(|s| s.field)
            .collect();
        let field = Field {
            plan: self.plan(
                def.and_then(|d| d.child("type"))
                    .map(Node::name)
                    .unwrap_or_default(),
                &f.children,
            ),
            parent,
            arguments: args,
            selection: &projection,
            object_type: typ,
            name: k,
            extra: self.req.extra.as_deref(),
            context: self.req.context.as_deref(),
        };
        if self.exhausted() || lock(&self.fatal).is_some() {
            return Err(Error::Client(BUDGET.into(), Value::Null));
        }
        if let Some(list) = self.schema.hooks.policies.get(&key) {
            for policy in list {
                if !policy(&field).await? {
                    return Ok(Pending::Ready(Value::Null));
                }
            }
        }
        for middleware in &self.schema.middleware {
            middleware(&field).await?
        }
        if let Some(factory) = self.schema.promises.get(&key) {
            return factory(field).await.map(Pending::Later);
        }
        if let Some(resolver) = self.schema.resolvers.get(&key) {
            return resolver(field).await.map(Pending::Ready);
        }
        if !self.charge(false, values::weight(&parent[k])) {
            return Err(Error::Client(BUDGET.into(), Value::Null));
        }
        Ok(Pending::Ready(parent[k].clone()))
    }
    fn object<'b>(
        &'b self,
        typ: &'b str,
        parent: &'b Value,
        set: Vec<&'a Node>,
        path: &'b [Value],
    ) -> Task<'b, Result<Value, ()>> {
        Box::pin(async move {
            let fields = self.collect(typ, set);
            if self.exhausted() || lock(&self.fatal).is_some() {
                return Err(());
            }
            let mut data = json!({});
            let run = |f: Selection<'a>| async move {
                let key = f.key;
                let k = f.field.name();
                if k == "__typename" {
                    return Ok((key, json!(typ)));
                }
                let def = self.schema.parsed.lookup(typ).and_then(|d| d.find("fields", k));
                let special = match k {
                    "__schema" => Some("__Schema!"),
                    "__type" => Some("__Type"),
                    _ => None,
                }
                .and_then(|t| language::parse_type(t, Default::default()).ok());
                let Some(t) = def.and_then(|d| d.child("type")).or(special.as_ref()) else {
                    return Err(());
                };
                let mut p = path.to_vec();
                p.push(json!(key));
                let result = AssertUnwindSafe(self.resolve(typ, parent, &f, def))
                    .catch_unwind()
                    .await
                    .unwrap_or_else(|_| Err(Error::Internal(INTERNAL.into())));
                let result = match result {
                    Ok(Pending::Ready(v)) => Ok(v),
                    Ok(Pending::Later(job)) => {
                        let (tx, rx) = oneshot::channel();
                        lock(&self.queue).push((job, tx));
                        rx.await.unwrap_or_else(|_| Err(Error::Internal(INTERNAL.into())))
                    }
                    Err(err) => Err(err),
                };
                let value = match result {
                    Ok(v) => {
                        self.complete(t, v, &f, &p, typ.starts_with("__") || k.starts_with("__"))
                            .await
                    }
                    Err(err) => {
                        self.report(&f, &p, err);
                        nullable(t)
                    }
                }?;
                Ok((key, value))
            };
            if self.mutation && path.is_empty() {
                for f in fields {
                    let (k, v) = run(f).await?;
                    data[k] = v
                }
            } else {
                for (k, v) in try_join_all(fields.into_iter().map(run)).await? {
                    data[k] = v
                }
            }
            Ok(data)
        })
    }
    fn complete<'b>(
        &'b self,
        t: &'b Node,
        v: Value,
        f: &'b Selection<'a>,
        path: &'b [Value],
        meta: bool,
    ) -> Task<'b, Result<Value, ()>> {
        Box::pin(async move {
            if !self.charge(meta, 1) {
                return Err(());
            }
            if v.is_null() {
                if t.kind == "NonNullType" {
                    self.report(
                        f,
                        path,
                        Error::Internal("Cannot return null for non-nullable field.".into()),
                    )
                }
                return nullable(t);
            }
            let inner = unwrap_type(t);
            if inner.kind == "ListType" {
                if let (Value::Array(items), Some(item)) = (v, inner.child("type")) {
                    if !self.charge(meta, items.len().saturating_mul(4)) {
                        return Err(());
                    }
                    let results = try_join_all(items.into_iter().enumerate().map(|(i, v)| async move {
                        let mut p = path.to_vec();
                        p.push(json!(i));
                        self.complete(item, v, f, &p, meta).await
                    }))
                    .await;
                    return results.map(Value::Array).or_else(|_| nullable(t));
                }
                self.report(f, path, Error::Internal("Expected iterable.".into()));
                return nullable(t);
            }
            let k = inner.name();
            let schema = &self.schema.parsed;
            let Some(def) = schema.lookup(k) else {
                return nullable(t);
            };
            if matches!(def.value.as_str(), "type" | "interface" | "union") {
                let resolved = if def.value == "type" {
                    Some(k.to_owned())
                } else if let Some(resolve) = self.schema.hooks.resolve_type.get(k) {
                    resolve(&v)
                } else {
                    v["__typename"].as_str().map(str::to_owned).or_else(|| {
                        schema
                            .possible_types(k)
                            .into_iter()
                            .find(|key| {
                                self.schema
                                    .hooks
                                    .is_type_of
                                    .get(*key)
                                    .is_some_and(|check| check(&v))
                            })
                            .map(str::to_owned)
                    })
                };
                let typ = resolved.as_deref().unwrap_or_default();
                if typ.is_empty()
                    || !self.matches(typ, k)
                    || def.value != "type" && typ == k
                    || self
                        .schema
                        .hooks
                        .is_type_of
                        .get(typ)
                        .is_some_and(|check| !check(&v))
                {
                    self.report(f, path, Error::Internal("Expected object.".into()));
                    return nullable(t);
                }
                return self
                    .object(typ, &v, f.children.clone(), path)
                    .await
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
                self.report(f, path, err);
                nullable(t)
            })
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_validation() {
        let schema = Schema::new("type Query{x:Int}").unwrap();
        let batch = Arc::new(Budget::new(&schema));
        batch.validation.store(1, Ordering::Relaxed);
        for _ in 0..2 {
            let mut req = Request::new("{x}");
            req.batch = Some(batch.clone());
            assert!(schema.execute(req).to_string().contains("Validation budget"));
        }
    }
}
