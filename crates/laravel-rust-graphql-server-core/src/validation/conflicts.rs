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
#[derive(Default)]
struct Fields<'a> {
    keys: Vec<&'a str>,
    spreads: Vec<&'a str>,
    groups: HashMap<&'a str, Vec<Field<'a>>>,
}
type PairVisitor<'a, 'b> = &'b mut dyn FnMut(Field<'a>, Field<'a>);
impl<'a> Context<'a> {
    fn fields(&self, set: &'a Node, parent: Option<&'a Node>) -> Fields<'a> {
        let mut out = Fields::default();
        let mut seen = HashSet::new();
        let mut stack: Vec<_> = set.children.iter().rev().map(|n| (n, parent)).collect();
        while let Some((f, p)) = stack.pop() {
            if !self.charge() {
                break;
            }
            match f.kind.as_str() {
                "FragmentSpread" => {
                    if seen.insert(f.name()) {
                        out.spreads.push(f.name())
                    }
                }
                "InlineFragment" => {
                    if let Some(sub) = f.child("selectionSet") {
                        let typ = if let Some(cond) = f.child("typeCondition") {
                            self.schema.lookup(cond.name())
                        } else {
                            p
                        };
                        stack.extend(sub.children.iter().rev().map(|n| (n, typ)));
                    }
                }
                "Field" => {
                    let k = label(f);
                    if !out.groups.contains_key(k) {
                        out.keys.push(k)
                    }
                    out.groups.entry(k).or_default().push(Field {
                        node: f,
                        parent: p,
                        ty: p
                            .and_then(|d| d.find("fields", f.name()))
                            .and_then(|d| d.child("type")),
                    })
                }
                _ => {}
            }
        }
        for group in out.groups.values_mut().filter(|g| g.len() > 1) {
            let mut unique = HashSet::new();
            group.retain(|f| {
                let mut id = format!(
                    "{}.{}",
                    f.parent.map(Node::name).unwrap_or_default(),
                    f.node.name()
                );
                for arg in f.node.members("arguments") {
                    id += &format!(
                        ":{}={}",
                        arg.name(),
                        arg.child("value").map(print).unwrap_or_default()
                    )
                }
                if let Some(sub) = f.node.child("selectionSet") {
                    id += &print(sub)
                }
                unique.insert(id)
            })
        }
        out
    }
    fn between(&self, a: &Fields<'a>, b: &Fields<'a>, visit: PairVisitor<'a, '_>) {
        for k in &a.keys {
            let Some(right) = b.groups.get(k) else { continue };
            for (i, &x) in a.groups[k].iter().enumerate() {
                let start = if std::ptr::eq(a, b) { i + 1 } else { 0 };
                for &y in &right[start..] {
                    if !self.charge() {
                        return;
                    }
                    visit(x, y)
                }
            }
        }
    }
    fn fragment_fields(&self, f: &'a Node) -> Fields<'a> {
        f.child("selectionSet")
            .map(|set| {
                self.fields(
                    set,
                    f.child("typeCondition")
                        .and_then(|t| self.schema.lookup(t.name())),
                )
            })
            .unwrap_or_default()
    }
    fn against(
        &self,
        a: &Fields<'a>,
        name: &'a str,
        seen: &mut HashSet<&'a str>,
        visit: PairVisitor<'a, '_>,
    ) {
        let mut stack = vec![name];
        while let Some(k) = stack.pop() {
            let Some(f) = self.fragments.get(k) else { continue };
            if !seen.insert(k) || !self.charge() {
                continue;
            }
            let b = self.fragment_fields(f);
            let Some(first) = a.keys.first() else { return };
            if b.keys.first() == Some(first) && std::ptr::eq(a.groups[first][0].node, b.groups[first][0].node)
            {
                continue;
            }
            self.between(a, &b, visit);
            stack.extend(b.spreads.into_iter().rev())
        }
    }
    fn pair(&self, x: &'a str, y: &'a str, exclusive: bool, visit: PairVisitor<'a, '_>) {
        let mut stack = vec![(x, y)];
        while let Some((x, y)) = stack.pop() {
            if !self.charge() {
                return;
            }
            let (Some(a), Some(b)) = (self.fragments.get(x), self.fragments.get(y)) else {
                continue;
            };
            if x == y {
                continue;
            }
            let (i, j) = (key(a), key(b));
            let id = (i.min(j), i.max(j));
            if self
                .compared
                .borrow()
                .get(&id)
                .is_some_and(|was| !*was || exclusive)
            {
                continue;
            }
            self.compared.borrow_mut().insert(id, exclusive);
            let left = self.fragment_fields(a);
            let right = self.fragment_fields(b);
            self.between(&left, &right, visit);
            stack.extend(left.spreads.into_iter().rev().map(|k| (k, y)));
            stack.extend(right.spreads.into_iter().rev().map(|k| (x, k)));
        }
    }
    fn each_pair(&self, a: &Fields<'a>, b: &Fields<'a>, exclusive: bool, visit: PairVisitor<'a, '_>) {
        self.between(a, b, visit);
        let mut seen = HashSet::new();
        if std::ptr::eq(a, b) {
            for (i, x) in a.spreads.iter().enumerate() {
                self.against(a, x, &mut seen, visit);
                for y in &a.spreads[i + 1..] {
                    self.pair(x, y, exclusive, visit)
                }
            }
            return;
        }
        for y in &b.spreads {
            self.against(a, y, &mut seen, visit)
        }
        seen.clear();
        for x in &a.spreads {
            self.against(b, x, &mut seen, visit)
        }
        for x in &a.spreads {
            for y in &b.spreads {
                self.pair(x, y, exclusive, visit)
            }
        }
    }
    pub(super) fn conflicts(&self, set: &'a Node, parent: Option<&'a Node>) {
        let group = self.fields(set, parent);
        self.each_pair(&group,&group,false,&mut|a,b|{
 if let Some(mut conflict)=self.compare(a,b,false,0){
 conflict.left.extend(conflict.right);
 self.report("OverlappingFieldsCanBeMerged",format!(r#"Fields "{}" conflict because {}. Use different aliases on the fields to fetch both if this was intentional."#,label(a.node),conflict.why),&conflict.left)
 }
 });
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
            let mut index = HashMap::new();
            for arg in b.node.members("arguments") {
                if !self.charge() {
                    return None;
                }
                index.insert(arg.name(), arg.child("value"));
            }
            if a.node.members("arguments").count() != index.len()
                || a.node.members("arguments").any(|arg| {
                    arg.child("value").map(print) != index.get(arg.name()).copied().flatten().map(print)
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
        let left = self.fields(l, a.ty.and_then(|t| self.schema.lookup(t.name())));
        let right = self.fields(r, b.ty.and_then(|t| self.schema.lookup(t.name())));
        let mut result = problem(String::new());
        self.each_pair(&left, &right, exclusive, &mut |f, g| {
            if let Some(sub) = self.compare(f, g, exclusive, depth + 1) {
                if result.why.len() <= 1000 {
                    if !result.why.is_empty() {
                        result.why += " and "
                    }
                    result.why += &format!(r#"subfields "{}" conflict because {}"#, label(f.node), sub.why);
                    if result.why.len() > 1000 {
                        result.why.truncate(1000);
                        result.why += "..."
                    }
                }
                result
                    .left
                    .extend(&sub.left[(sub.left.len() + result.left.len()).saturating_sub(20)..]);
                result
                    .right
                    .extend(&sub.right[(sub.right.len() + result.right.len()).saturating_sub(20)..]);
            }
        });
        (!result.why.is_empty()).then_some(result)
    }
}
