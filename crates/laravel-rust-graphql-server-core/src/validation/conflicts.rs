use super::*;
#[derive(Clone, Copy)]
struct Field<'a> {
    node: &'a Node,
    parent: Option<&'a Node>,
    ty: Option<&'a Node>,
}
struct Conflict<'a> {
    why: String,
    left: Vec<&'a Node>,
    right: Vec<&'a Node>,
}
impl<'a> Context<'a> {
    fn fields(&self, set: &'a Node, parent: Option<&'a Node>, seen: &mut HashSet<&'a str>) -> Vec<Field<'a>> {
        let mut out = vec![];
        let mut stack: Vec<_> = set.children.iter().rev().map(|n| (n, parent)).collect();
        stack.sort_by_key(|(n, _)| n.kind != "FragmentSpread");
        while let Some((mut f, p)) = stack.pop() {
            if !self.charge() {
                break;
            }
            if f.kind == "Field" {
                out.push(Field {
                    node: f,
                    parent: p,
                    ty: p
                        .and_then(|t| t.find("fields", f.name()))
                        .and_then(|d| d.child("type")),
                });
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
            let typ = if let Some(cond) = f.child("typeCondition") {
                self.schema.lookup(cond.name())
            } else {
                p
            };
            if let Some(sub) = f.child("selectionSet") {
                stack.extend(sub.children.iter().rev().map(|n| (n, typ)))
            }
        }
        out
    }
    pub(super) fn conflicts(&self, set: &'a Node, parent: Option<&'a Node>) {
        let mut groups: HashMap<&str, Vec<Field<'a>>> = HashMap::new();
        let mut keys = vec![];
        for f in self.fields(set, parent, &mut HashSet::new()) {
            let k = label(f.node);
            if !groups.contains_key(k) {
                keys.push(k)
            }
            groups.entry(k).or_default().push(f)
        }
        for k in keys {
            let fields = &groups[k];
            for (i, &a) in fields.iter().enumerate() {
                for &b in &fields[i + 1..] {
                    if !self.charge() {
                        return;
                    }
                    let (x, y) = (key(a.node), key(b.node));
                    if !self.compared.borrow_mut().insert((x.min(y), x.max(y))) {
                        continue;
                    }
                    if let Some(mut conflict) = self.compare(a, b, false, 0) {
                        conflict.left.extend(conflict.right);
                        self.report("OverlappingFieldsCanBeMerged",format!("Fields \"{k}\" conflict because {}. Use different aliases on the fields to fetch both if this was intentional.",conflict.why),&conflict.left)
                    }
                }
            }
        }
    }
    fn type_conflict(&self, a: &Node, b: &Node) -> bool {
        if a.kind != b.kind {
            return true;
        }
        if a.kind != "NamedType" {
            return a
                .child("type")
                .zip(b.child("type"))
                .is_some_and(|(x, y)| self.type_conflict(x, y));
        }
        a.name() != b.name()
            && (!self.schema.lookup(a.name()).is_some_and(composite)
                || !self.schema.lookup(b.name()).is_some_and(composite))
    }
    fn compare(&self, a: Field<'a>, b: Field<'a>, exclusive: bool, depth: usize) -> Option<Conflict<'a>> {
        if depth > 48 || std::ptr::eq(a.node, b.node) {
            return None;
        }
        let problem = |why| Conflict {
            why,
            left: vec![a.node],
            right: vec![b.node],
        };
        let exclusive = exclusive
            || a.parent
                .zip(b.parent)
                .is_some_and(|(x, y)| x.name() != y.name() && x.value == "type" && y.value == "type");
        if !exclusive {
            if a.node.name() != b.node.name() {
                return Some(problem(format!(
                    "{} and {} are different fields",
                    a.node.name(),
                    b.node.name()
                )));
            }
            if a.node.members("arguments").count() != b.node.members("arguments").count()
                || a.node.members("arguments").any(|arg| {
                    arg.child("value").map(print)
                        != b.node
                            .find("arguments", arg.name())
                            .and_then(|a| a.child("value"))
                            .map(print)
                })
            {
                return Some(problem("they have differing arguments".into()));
            }
        }
        if let Some((x, y)) = a.ty.zip(b.ty)
            && self.type_conflict(x, y)
        {
            return Some(problem(format!(
                "they return conflicting types {} and {}",
                print(x),
                print(y)
            )));
        }
        let (l, r) = a.node.child("selectionSet").zip(b.node.child("selectionSet"))?;
        let mut seen = HashSet::new();
        let left = self.fields(l, a.ty.and_then(|t| self.schema.lookup(t.name())), &mut seen);
        let right = self.fields(r, b.ty.and_then(|t| self.schema.lookup(t.name())), &mut seen);
        let mut result = problem(String::new());
        for f in left {
            for &g in &right {
                if !self.charge() {
                    return None;
                }
                if label(f.node) == label(g.node)
                    && let Some(sub) = self.compare(f, g, exclusive, depth + 1)
                {
                    if !result.why.is_empty() {
                        result.why += " and "
                    }
                    result.why += &format!("subfields \"{}\" conflict because {}", label(f.node), sub.why);
                    result.left.extend(sub.left);
                    result.right.extend(sub.right)
                }
            }
        }
        (!result.why.is_empty()).then_some(result)
    }
}
