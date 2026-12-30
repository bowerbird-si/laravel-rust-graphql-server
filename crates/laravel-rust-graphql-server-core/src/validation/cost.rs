use super::*;

#[derive(Clone, Copy, Default)]
struct Metrics {
    nested: usize,
    cost: usize,
    cycle: bool,
}
impl Context<'_> {
    fn charge_input(&self, v: &Node) -> bool {
        if v.kind == "Variable" {
            let weight = crate::values::weight(&self.options.inputs[v.name()]);
            return (0..weight.div_ceil(16)).all(|_| self.charge());
        }
        v.children.iter().all(|n| self.charge_input(n))
    }
    fn measure(&self, n: &Node, memo: &mut HashMap<usize, Metrics>, level: usize, parent: &str) -> Metrics {
        if let Some(m) = memo.get(&key(n)) {
            return *m;
        }
        if level > 96 || !self.charge() {
            return Metrics {
                cycle: true,
                cost: usize::MAX,
                nested: 0,
            };
        }
        memo.insert(
            key(n),
            Metrics {
                cycle: true,
                ..Metrics::default()
            },
        );
        let mut result = Metrics::default();
        for f in &n.children {
            if !self.charge() {
                break;
            }
            let target = if f.kind == "FragmentSpread" {
                self.fragments.get(f.name()).copied()
            } else {
                Some(f)
            };
            let sub = target.and_then(|t| t.child("selectionSet"));
            let def = self
                .schema
                .lookup(parent)
                .and_then(|d| d.find("fields", f.name()));
            let next = if f.kind == "Field" {
                def.and_then(|d| d.child("type"))
                    .map(Node::name)
                    .unwrap_or_default()
            } else {
                target
                    .and_then(|n| n.child("typeCondition"))
                    .map(Node::name)
                    .unwrap_or(parent)
            };
            let mut m = sub
                .map(|s| self.measure(s, memo, level + 1, next))
                .unwrap_or_default();
            if f.kind == "Field" {
                m.nested += usize::from(sub.is_some());
                m.cost = if f.name() == "__schema" || self.excluded(f) {
                    0
                } else {
                    if let Some(cost) = self.options.costs.get(&format!("{parent}.{}", f.name())) {
                        let mut args = serde_json::json!({});
                        for arg in def.into_iter().flat_map(|d| d.members("arguments")) {
                            if let Some(v) = f
                                .find("arguments", arg.name())
                                .and_then(|a| a.child("value"))
                                .or_else(|| arg.child("defaultValue"))
                            {
                                if !self.charge_input(v) {
                                    return Metrics {
                                        cost: usize::MAX,
                                        ..Metrics::default()
                                    };
                                }
                                args[arg.name()] = crate::values::raw(v, &self.options.inputs);
                            }
                        }
                        cost(m.cost, &args)
                    } else {
                        m.cost.saturating_add(1)
                    }
                };
            }
            result.nested = result.nested.max(m.nested);
            result.cost = result.cost.saturating_add(m.cost);
            result.cycle |= m.cycle;
        }
        memo.insert(key(n), result);
        result
    }
    fn excluded(&self, n: &Node) -> bool {
        for d in n.members("directives") {
            let Some(v) = d.find("arguments", "if").and_then(|a| a.child("value")) else {
                continue;
            };
            let b = if v.kind == "Variable" {
                let Some(b) = self.options.variables.get(v.name()) else {
                    continue;
                };
                *b
            } else {
                v.value == "true"
            };
            if d.name() == "include" && !b || d.name() == "skip" && b {
                return true;
            }
        }
        false
    }
    pub(super) fn limits(&self, d: &Node, complexity: bool) {
        let limit = self.options.depth;
        if !complexity && limit == 0 {
            return;
        }
        let Some(set) = d.child("selectionSet") else {
            return;
        };
        let m = self.measure(
            set,
            &mut HashMap::new(),
            0,
            self.schema
                .roots
                .get(&d.value)
                .map(String::as_str)
                .unwrap_or_default(),
        );
        let depth = m.nested.saturating_sub(1);
        if !complexity && limit > 0 && (depth > limit || m.cycle) {
            self.report(
                "QueryDepth",
                format!(
                    "Max query depth should be {limit} but got {}.",
                    depth.max(limit.saturating_add(1))
                ),
                &[],
            )
        }
        let limit = self.options.complexity;
        if complexity && limit > 0 && m.cost > limit {
            self.report(
                "QueryComplexity",
                format!("Max query complexity should be {limit} but got {}.", m.cost),
                &[],
            )
        }
    }
}
