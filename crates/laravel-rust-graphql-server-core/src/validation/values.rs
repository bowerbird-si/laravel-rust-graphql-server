use super::*;
pub(super) fn quoted(items: &[&str]) -> String {
    let mut q: Vec<_> = items.iter().take(5).map(|s| format!("\"{s}\"")).collect();
    if q.len() < 3 {
        return q.join(" or ");
    }
    let last = q.pop().unwrap_or_default();
    format!("{}, or {last}", q.join(", "))
}
fn distance(a: &str, b: &str) -> usize {
    let a = a.to_ascii_lowercase();
    let b = b.to_ascii_lowercase();
    if a == b {
        return 1;
    }
    let a = a.as_bytes();
    let b = b.as_bytes();
    let mut x = vec![0; b.len() + 1];
    let mut y: Vec<_> = (0..=b.len()).collect();
    let mut z = x.clone();
    for i in 1..=a.len() {
        z[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            z[j] = (y[j] + 1).min(z[j - 1] + 1).min(y[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                z[j] = z[j].min(x[j - 2] + 1)
            }
        }
        std::mem::swap(&mut x, &mut y);
        std::mem::swap(&mut y, &mut z)
    }
    y[b.len()]
}
pub(crate) fn suggest(input: &str, opts: Vec<&str>, prefix: &str) -> String {
    if input.len() > 256 {
        return String::new();
    }
    let mut good: Vec<_> = opts
        .into_iter()
        .filter(|s| s.len() <= 256)
        .map(|s| (distance(input, s), s))
        .filter(|(d, _)| *d <= input.len() * 2 / 5 + 1)
        .collect();
    if good.is_empty() {
        return String::new();
    }
    good.sort();
    format!(
        " Did you mean {prefix}{}?",
        quoted(&good.into_iter().map(|(_, s)| s).collect::<Vec<_>>())
    )
}
impl<'a> Context<'a> {
    fn directive(&self, k: &str) -> Option<&'a Node> {
        self.directives
            .get(k)
            .copied()
            .or_else(|| self.schema.directive_list().find(|d| d.name() == k))
    }
    pub(super) fn duplicate_directives(&self, n: &Node) {
        let mut seen: HashMap<&str, &Node> = HashMap::new();
        for d in n.members("directives") {
            let k = d.name();
            if self.directive(k).is_some_and(|d| !d.repeatable) {
                if let Some(prev) = seen.get(k) {
                    self.report(
                        "UniqueDirectivesPerLocation",
                        format!("The directive \"{k}\" can only be used once at this location."),
                        &[prev, d],
                    )
                } else {
                    seen.insert(k, d);
                }
            }
        }
    }
    pub(super) fn check_directives(&self, n: &'a Node, location: &str) {
        for d in n.members("directives") {
            let k = d.name();
            let def = self.directive(k);
            if let Some(t) = def {
                if !location.is_empty() && t.find("locations", location).is_none() {
                    self.report(
                        "KnownDirectives",
                        format!("Directive \"{k}\" may not be used on \"{location}\"."),
                        &[d],
                    )
                }
            } else {
                self.report("KnownDirectives", format!("Unknown directive \"@{k}\"."), &[d])
            }
            self.arguments(d, def, None);
            self.required(d, def)
        }
    }
    pub(super) fn arguments(&self, n: &'a Node, def: Option<&'a Node>, parent: Option<&Node>) {
        let mut seen = HashMap::new();
        let unknown = |a: &Node| {
            let Some(def) = def else { return };
            if def.find("arguments", a.name()).is_some() {
                return;
            }
            let dest = if n.kind == "Directive" {
                format!("directive \"@{}\"", n.name())
            } else {
                format!(
                    "field \"{}\" of type \"{}\"",
                    n.name(),
                    parent.map_or("", Node::name)
                )
            };
            self.report(
                "KnownArgumentNames",
                format!(
                    "Unknown argument \"{}\" on {dest}.{}",
                    a.name(),
                    if n.kind == "Directive" && self.directives.contains_key(n.name()) {
                        String::new()
                    } else {
                        self.suggest(a.name(), names(def, "arguments"), "")
                    }
                ),
                &[a],
            )
        };
        if n.kind == "Directive" {
            for a in n.members("arguments") {
                unknown(a)
            }
        }
        for a in n.members("arguments") {
            if n.kind != "Directive" {
                unknown(a)
            }
            if let Some(k) = a.child("name") {
                self.unique(&mut seen, "Argument", k)
            }
            let decl = def.and_then(|d| d.find("arguments", a.name()));
            if let Some(v) = a.child("value") {
                self.value(
                    v,
                    decl.and_then(|d| d.child("type")),
                    decl.is_some_and(|d| d.child("defaultValue").is_some()),
                )
            }
        }
    }
    pub(super) fn required(&self, n: &Node, def: Option<&Node>) {
        let Some(def) = def else { return };
        for arg in def.members("arguments") {
            if arg.required() && n.find("arguments", arg.name()).is_none() {
                let prefix = if n.kind == "Directive" {
                    format!("Directive \"@{}\"", n.name())
                } else {
                    format!("Field \"{}\"", n.name())
                };
                self.report(
                    "ProvidedRequiredArguments",
                    format!(
                        "{prefix} argument \"{}\" of type \"{}\" is required but not provided.",
                        arg.name(),
                        arg.child("type").map(print).unwrap_or_default()
                    ),
                    &[n],
                )
            }
        }
    }
    pub(super) fn value(&self, v: &'a Node, mut t: Option<&'a Node>, has_default: bool) {
        if !self.charge() {
            return;
        }
        if v.kind == "Variable" {
            self.uses
                .borrow_mut()
                .entry(self.owner.get())
                .or_default()
                .push(Usage {
                    variable: v,
                    expected: t,
                    has_default,
                });
            return;
        }
        let expected = t.map(print).unwrap_or_default();
        let invalid = || {
            self.report(
                "ValuesOfCorrectType",
                format!("Expected value of type \"{expected}\", found {}.", print(v)),
                &[v],
            )
        };
        if v.kind == "NullValue" {
            if t.is_some_and(|t| t.kind == "NonNullType") {
                invalid()
            }
            return;
        }
        if let Some(inner) = t
            && inner.kind == "NonNullType"
        {
            t = inner.child("type")
        }
        if let Some(list) = t
            && list.kind == "ListType"
        {
            if v.kind == "ListValue" {
                for a in &v.children {
                    self.value(a, list.child("type"), false)
                }
            } else {
                self.value(v, list.child("type"), false)
            }
            return;
        }
        let key = t.map_or("", Node::name);
        let def = self.schema.lookup(key);
        if let Some(d) = def {
            match d.value.as_str() {
                "scalar" => {
                    if let Some(s) = self.schema.scalars.get(key)
                        && let Err(mut msg) = s.parse_literal(v)
                    {
                        if !msg.contains(" cannot represent ") {
                            msg = format!("Expected value of type \"{expected}\", found {}; {msg}", print(v))
                        }
                        self.report("ValuesOfCorrectType", msg, &[v])
                    }
                }
                "enum" => {
                    let opts = names(d, "values");
                    if v.kind != "EnumValue" {
                        self.report(
                            "ValuesOfCorrectType",
                            format!(
                                "Enum \"{key}\" cannot represent non-enum value: {}.{}",
                                print(v),
                                self.suggest(&print(v), opts, "the enum value ")
                            ),
                            &[v],
                        )
                    } else if !opts.contains(&v.value.as_str()) {
                        self.report(
                            "ValuesOfCorrectType",
                            format!(
                                "Value \"{}\" does not exist in \"{key}\" enum.{}",
                                v.value,
                                self.suggest(&v.value, opts, "the enum value ")
                            ),
                            &[v],
                        )
                    }
                }
                _ if v.kind != "ObjectValue" => self.report(
                    "ValuesOfCorrectType",
                    format!(r#"Expected value of type "{key}", found {}."#, print(v)),
                    &[v],
                ),
                _ => {}
            }
        }
        if v.kind == "ListValue" {
            for item in &v.children {
                self.value(item, if item.kind == "Variable" { t } else { None }, false)
            }
        }
        if v.kind != "ObjectValue" {
            return;
        }
        if let Some(input) = def.filter(|n| n.value == "input") {
            for f in input.members("fields") {
                if f.required() && v.find("fields", f.name()).is_none() {
                    self.report(
                        "ValuesOfCorrectType",
                        format!(
                            "Field {key}.{} of required type {} was not provided.",
                            f.name(),
                            f.child("type").map(print).unwrap_or_default()
                        ),
                        &[v],
                    )
                }
            }
            if input.find("directives", "oneOf").is_some() {
                match v.children.as_slice() {
                    [f] if f.child("value").is_some_and(|a| a.kind == "NullValue") => self.report(
                        "OneOfInputObjectsRule",
                        format!(
                            "OneOf input object '{key}' field '{}' must be non-null.",
                            f.name()
                        ),
                        &[v],
                    ),
                    [_] => {}
                    items => {
                        let suffix = if items.is_empty() {
                            ".".to_string()
                        } else {
                            format!(", but {} fields were provided.", items.len())
                        };
                        self.report(
                            "OneOfInputObjectsRule",
                            format!("OneOf input object '{key}' must specify exactly one field{suffix}"),
                            &[v],
                        )
                    }
                }
            }
        }
        let mut seen: HashMap<&str, &Node> = HashMap::new();
        for f in &v.children {
            let k = f.name();
            let decl = def.and_then(|d| d.find("fields", k));
            if let Some(input) = def.filter(|t| t.value == "input")
                && decl.is_none()
            {
                self.report(
                    "ValuesOfCorrectType",
                    format!(
                        "Field \"{k}\" is not defined by type \"{key}\".{}",
                        self.suggest(k, names(input, "fields"), "")
                    ),
                    &[f],
                )
            }
            if let Some(n) = f.child("name") {
                if let Some(prev) = seen.get(k) {
                    self.report(
                        "UniqueInputFieldNames",
                        format!("There can be only one input field named \"{k}\"."),
                        &[prev, n],
                    )
                } else {
                    seen.insert(k, n);
                }
            }
            if let Some(inner) = f.child("value") {
                self.value(
                    inner,
                    decl.and_then(|a| a.child("type")),
                    decl.is_some_and(|a| a.child("defaultValue").is_some()),
                )
            }
        }
    }
}
