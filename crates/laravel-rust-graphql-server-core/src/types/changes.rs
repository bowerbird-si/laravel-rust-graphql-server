use super::Schema;
use crate::language::{Node, print};

/// A GraphQL schema change with a PHP-compatible identifier.
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct Change {
    /// Stable change identifier.
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// Client-facing compatibility explanation.
    pub description: String,
}

/// Outputs may strengthen non-null guarantees. Inputs may relax them.
pub fn safe_change(a: &Node, b: &Node, input: bool) -> bool {
    if a.kind == b.kind {
        if a.kind == "NamedType" {
            return a.name() == b.name();
        }
        return a
            .child("type")
            .zip(b.child("type"))
            .is_some_and(|(x, y)| safe_change(x, y, input));
    }
    if input && a.kind == "NonNullType" {
        return a.child("type").is_some_and(|x| safe_change(x, b, true));
    }
    !input && b.kind == "NonNullType" && b.child("type").is_some_and(|y| safe_change(a, y, false))
}
fn label(k: &str) -> &'static str {
    match k {
        "type" => "an Object type",
        "interface" => "an Interface type",
        "union" => "a Union type",
        "enum" => "an Enum type",
        "input" => "an Input type",
        _ => "a Scalar type",
    }
}
impl Schema {
    /// Compare this schema with its proposed replacement. Returns breaking and dangerous changes.
    pub fn changes(&self, next: &Self) -> (Vec<Change>, Vec<Change>) {
        let mut groups: [Vec<Change>; 13] = Default::default();
        let mut add = |i: usize, kind, description| groups[i].push(Change { kind, description });
        let remaining: std::collections::HashSet<_> = next.type_names().into_iter().collect();
        for name in self.type_names() {
            if super::Builtin::named(name).is_some() && !remaining.contains(name) {
                add(0, "TYPE_REMOVED", format!("{name} was removed."))
            }
        }
        for old in &self.definitions {
            let name = old.name();
            if old.value == "schema" {
                continue;
            }
            if old.value == "directive" {
                let Some(d) = next.directive(name) else {
                    add(8, "DIRECTIVE_REMOVED", format!("{name} was removed"));
                    continue;
                };
                for a in old.members("arguments") {
                    if d.find("arguments", a.name()).is_none() {
                        add(
                            9,
                            "DIRECTIVE_ARG_REMOVED",
                            format!("{} was removed from {name}", a.name()),
                        )
                    }
                }
                for a in d.members("arguments") {
                    if a.required() && old.find("arguments", a.name()).is_none() {
                        add(
                            10,
                            "REQUIRED_DIRECTIVE_ARG_ADDED",
                            format!("A required arg {} on directive {name} was added", a.name()),
                        )
                    }
                }
                for a in old.members("locations") {
                    if d.find("locations", a.name()).is_none() {
                        add(
                            11,
                            "DIRECTIVE_LOCATION_REMOVED",
                            format!("{} was removed from {name}", a.name()),
                        )
                    }
                }
                continue;
            }
            let Some(current) = next.get(name) else {
                add(0, "TYPE_REMOVED", format!("{name} was removed."));
                continue;
            };
            if current.value != old.value {
                add(
                    1,
                    "TYPE_CHANGED_KIND",
                    format!(
                        "{name} changed from {} to {}.",
                        label(&old.value),
                        label(&current.value)
                    ),
                );
                continue;
            }
            let input = old.value == "input";
            let group = if input { 3 } else { 2 };
            for f in old.members("fields") {
                let key = format!("{name}.{}", f.name());
                let Some(field) = current.find("fields", f.name()) else {
                    add(group, "FIELD_REMOVED", format!("{key} was removed."));
                    continue;
                };
                if let Some((a, b)) = f.child("type").zip(field.child("type"))
                    && !safe_change(a, b, input)
                {
                    add(
                        group,
                        "FIELD_CHANGED_KIND",
                        format!("{key} changed type from {} to {}.", print(a), print(b)),
                    )
                }
                for arg in f.members("arguments") {
                    let k = arg.name();
                    let Some(other) = field.find("arguments", k) else {
                        add(6, "ARG_REMOVED", format!("{key} arg {k} was removed"));
                        continue;
                    };
                    if let Some((a, b)) = arg.child("type").zip(other.child("type"))
                        && !safe_change(a, b, true)
                    {
                        add(
                            6,
                            "ARG_CHANGED_KIND",
                            format!("{key} arg {k} has changed type from {} to {}", print(a), print(b)),
                        )
                    } else if let Some(v) = arg.child("defaultValue")
                        && Some(print(v)) != other.child("defaultValue").map(print)
                    {
                        add(
                            12,
                            "ARG_DEFAULT_VALUE_CHANGE",
                            format!("{key} arg {k} has changed defaultValue"),
                        )
                    }
                }
                for a in field.members("arguments") {
                    if f.find("arguments", a.name()).is_none() {
                        if a.required() {
                            add(
                                6,
                                "REQUIRED_ARG_ADDED",
                                format!("A required arg {} on {key} was added", a.name()),
                            )
                        } else {
                            add(
                                12,
                                "OPTIONAL_ARG_ADDED",
                                format!("An optional arg {} on {key} was added", a.name()),
                            )
                        }
                    }
                }
            }
            if input {
                for f in current.members("fields") {
                    if old.find("fields", f.name()).is_none() {
                        if f.required() {
                            add(
                                3,
                                "REQUIRED_INPUT_FIELD_ADDED",
                                format!("A required field {} on input type {name} was added.", f.name()),
                            )
                        } else {
                            add(
                                12,
                                "OPTIONAL_INPUT_FIELD_ADDED",
                                format!("An optional field {} on input type {name} was added.", f.name()),
                            )
                        }
                    }
                }
            }
            for role in ["types", "values", "interfaces"] {
                for v in old.members(role) {
                    let k = v.name();
                    if current.find(role, k).is_some() {
                        continue;
                    }
                    match role {
                        "types" => add(
                            4,
                            "TYPE_REMOVED_FROM_UNION",
                            format!("{k} was removed from union type {name}."),
                        ),
                        "values" => add(
                            5,
                            "VALUE_REMOVED_FROM_ENUM",
                            format!("{k} was removed from enum type {name}."),
                        ),
                        _ => add(
                            7,
                            "IMPLEMENTED_INTERFACE_REMOVED",
                            format!("{name} no longer implements interface {k}."),
                        ),
                    }
                }
                for v in current.members(role) {
                    let k = v.name();
                    if old.find(role, k).is_some() {
                        continue;
                    }
                    match role {
                        "types" => add(
                            12,
                            "TYPE_ADDED_TO_UNION",
                            format!("{k} was added to union type {name}."),
                        ),
                        "values" => add(
                            12,
                            "VALUE_ADDED_TO_ENUM",
                            format!("{k} was added to enum type {name}."),
                        ),
                        _ => add(
                            12,
                            "IMPLEMENTED_INTERFACE_ADDED",
                            format!("{k} added to interfaces implemented by {name}."),
                        ),
                    }
                }
            }
        }
        let dangerous = std::mem::take(&mut groups[12]);
        (groups.into_iter().flatten().collect(), dangerous)
    }
}
