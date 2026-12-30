use super::{Node, SyntaxError, Token};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct Definition<'a> {
    depth: usize,
    first: Option<&'a Token>,
    edges: Vec<(&'a str, usize)>,
}
impl<'a> Definition<'a> {
    fn collect(&mut self, node: &'a Node, depth: usize) {
        let mut d = depth;
        match node.kind.as_str() {
            "SelectionSet" | "ObjectValue" | "ListValue" | "StringValue" | "BooleanValue" | "EnumValue"
            | "IntValue" | "FloatValue" | "NullValue" | "Variable" => d += 1,
            "FragmentSpread" => {
                self.first = self.first.or(node.loc.as_ref());
                if let Some(name) = node.child("name") {
                    self.edges.push((&name.value, d))
                }
            }
            _ => {}
        }
        self.depth = self.depth.max(d);
        for child in &node.children {
            self.collect(child, d)
        }
    }
}

// Evaluate each spread edge once, even when a fragment has several callers.
pub(super) fn check(doc: &Node, limit: usize) -> Result<(), SyntaxError> {
    let mut defs = HashMap::new();
    let mut order = Vec::new();
    for node in &doc.children {
        let Some(set) = node.child("selectionSet") else {
            continue;
        };
        let key = if node.kind == "FragmentDefinition" {
            node.child("name").map_or("", |n| n.value.as_str())
        } else {
            ""
        };
        let def = defs.entry(key).or_insert_with(|| {
            order.push(key);
            Definition::default()
        });
        def.collect(set, 0);
        if key.is_empty() {
            def.depth = 0
        }
    }
    let fail = |t: &Token| SyntaxError {
        message: format!("Syntax Error: Recursion depth limit of {limit} exceeded"),
        position: t.start,
        line: t.line,
        column: t.column,
    };
    let mut cycle = None;
    let mut done = HashMap::new();
    let mut active = HashSet::new();
    for root in order {
        if done.contains_key(root) {
            continue;
        }
        let mut stack = vec![(root, 0, defs[root].depth)];
        active.insert(root);
        while let Some((key, i, depth)) = stack.pop() {
            let def = &defs[key];
            let Some(&(name, d)) = def.edges.get(i) else {
                done.insert(key, depth);
                active.remove(key);
                continue;
            };
            let sub = if let Some(&v) = done.get(name) {
                v
            } else if let Some(target) = defs.get(name) {
                if active.insert(name) {
                    stack.push((key, i, depth));
                    stack.push((name, 0, target.depth));
                    continue;
                }
                cycle = cycle.or(def.first);
                target.depth
            } else {
                0
            };
            if d + sub > limit
                && let Some(t) = def.first
            {
                return Err(fail(t));
            }
            stack.push((key, i + 1, depth.max(d + sub)));
        }
    }
    if let Some(t) = cycle {
        let max_depth = defs.values().map(|d| d.depth).max().unwrap_or_default();
        let total: usize = defs
            .values()
            .map(|d| d.edges.iter().map(|e| e.1).max().unwrap_or_default())
            .sum();
        if total + max_depth > limit {
            return Err(fail(t));
        }
    }
    Ok(())
}
