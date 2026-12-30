use super::*;
use crate::types::safe_change;
fn spreads(d: &Node) -> Vec<&Node> {
    let mut out = vec![];
    let mut stack: Vec<_> = d.child("selectionSet").into_iter().collect();
    while let Some(set) = stack.pop() {
        for n in &set.children {
            if n.kind == "FragmentSpread" {
                out.push(n)
            } else if let Some(sub) = n.child("selectionSet") {
                stack.push(sub)
            }
        }
    }
    out
}
impl<'a> Context<'a> {
    pub(super) fn cycles(&self, d: &'a Node, active: &mut HashMap<&'a str, usize>, path: &mut Vec<&'a Node>) {
        if !self.visited.borrow_mut().insert(d.name()) || !self.charge() {
            return;
        }
        active.insert(d.name(), path.len());
        for f in spreads(d) {
            if let Some(&pos) = active.get(f.name()) {
                let via = if pos < path.len() {
                    format!(
                        " via {}",
                        path[pos..]
                            .iter()
                            .map(|n| n.name())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                } else {
                    String::new()
                };
                let mut nodes = path[pos..].to_vec();
                nodes.push(f);
                self.report(
                    "NoFragmentCycles",
                    format!("Cannot spread fragment \"{}\" within itself{via}.", f.name()),
                    &nodes,
                )
            } else if let Some(frag) = self.fragments.get(f.name()) {
                path.push(f);
                self.cycles(frag, active, path);
                path.pop();
            }
        }
        active.remove(d.name());
    }
    pub(super) fn variables(&self, d: &'a Node) {
        let mut stack = std::collections::VecDeque::from([d]);
        let mut seen = HashSet::new();
        let mut uses = vec![];
        while let Some(x) = stack.pop_front() {
            if !self.charge() {
                return;
            }
            if let Some(items) = self.uses.borrow().get(&key(x)) {
                uses.extend_from_slice(items)
            }
            for f in spreads(x) {
                if seen.insert(f.name()) {
                    self.used.borrow_mut().insert(f.name());
                    if let Some(frag) = self.fragments.get(f.name()) {
                        stack.push_back(frag)
                    }
                }
            }
        }
        let defined: HashMap<_, _> = d
            .members("variableDefinitions")
            .filter_map(|v| Some((v.child("variable")?.name(), v)))
            .collect();
        let mut used = HashSet::new();
        let (by, within) = if d.name().is_empty() {
            (String::new(), String::new())
        } else {
            (
                format!(" by operation \"{}\"", d.name()),
                format!(" in operation \"{}\"", d.name()),
            )
        };
        for u in &uses {
            let k = u.variable.name();
            used.insert(k);
            if !defined.contains_key(k) {
                self.report(
                    "NoUndefinedVariables",
                    format!("Variable \"${k}\" is not defined{by}."),
                    &[u.variable, d],
                )
            }
        }
        for v in d.members("variableDefinitions") {
            if let Some(var) = v.child("variable")
                && !used.contains(var.name())
            {
                self.report(
                    "NoUnusedVariables",
                    format!("Variable \"${}\" is never used{within}.", var.name()),
                    &[v],
                )
            }
        }
        for u in uses {
            let k = u.variable.name();
            let Some((&v, expected)) = defined.get(k).zip(u.expected) else {
                continue;
            };
            let Some(t) = v.child("type") else { continue };
            if self.schema.lookup(t.name()).is_none() {
                continue;
            }
            let mut check = expected;
            if expected.kind == "NonNullType"
                && t.kind != "NonNullType"
                && (u.has_default || v.child("defaultValue").is_some_and(|n| n.kind != "NullValue"))
                && let Some(inner) = expected.child("type")
            {
                check = inner
            }
            if !safe_change(check, t, false) {
                self.report(
                    "VariablesInAllowedPosition",
                    format!(
                        "Variable \"${k}\" of type \"{}\" used in position expecting type \"{}\".",
                        print(t),
                        print(expected)
                    ),
                    &[v, u.variable],
                )
            }
        }
    }
    pub(super) fn subscription(&self, d: &'a Node, root: &'a Node) {
        let mut seen = HashSet::new();
        let mut keys = vec![];
        let mut fields: HashMap<&str, Vec<&Node>> = HashMap::new();
        let mut forbidden = vec![];
        let mut stack: Vec<_> = d
            .child("selectionSet")
            .into_iter()
            .flat_map(|s| s.children.iter().rev())
            .collect();
        while let Some(mut f) = stack.pop() {
            if !self.charge() {
                return;
            }
            forbidden.extend(
                f.members("directives")
                    .filter(|dir| matches!(dir.name(), "skip" | "include")),
            );
            if f.kind == "Field" {
                let k = label(f);
                if !fields.contains_key(k) {
                    keys.push(k)
                }
                fields.entry(k).or_default().push(f);
                continue;
            }
            if f.kind == "FragmentSpread" {
                if !seen.insert(f.name()) {
                    continue;
                }
                let Some(frag) = self.fragments.get(f.name()) else {
                    continue;
                };
                f = frag
            }
            if f.child("typeCondition")
                .and_then(|n| self.schema.lookup(n.name()))
                .is_none_or(|t| self.overlap(root, t))
                && let Some(set) = f.child("selectionSet")
            {
                stack.extend(set.children.iter().rev())
            }
        }
        let prefix = if d.name().is_empty() {
            "Anonymous Subscription".into()
        } else {
            format!("Subscription \"{}\"", d.name())
        };
        if !forbidden.is_empty() {
            self.report(
                "SingleFieldSubscription",
                format!("{prefix} must not use `@skip` or `@include` directives in the top level selection."),
                &forbidden,
            );
            return;
        }
        if keys.len() > 1 {
            let extra: Vec<_> = keys[1..].iter().flat_map(|k| fields[k].iter().copied()).collect();
            self.report(
                "SingleFieldSubscription",
                format!("{prefix} must select only one top level field."),
                &extra,
            )
        }
        for k in keys {
            if fields[k][0].name().starts_with("__") {
                self.report(
                    "SingleFieldSubscription",
                    format!("{prefix} must not select an introspection top level field."),
                    &fields[k],
                )
            }
        }
    }
}
