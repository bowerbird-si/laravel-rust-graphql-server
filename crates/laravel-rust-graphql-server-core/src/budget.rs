use super::{ExecutableDocument, LIMIT, Schema, Value, failure, json};
use apollo_compiler::executable::{Selection, SelectionSet};
use apollo_compiler::{
    Node,
    ast::{Type, Value as Literal},
};
use std::collections::{HashMap, HashSet};

struct Budget<'a> {
    schema: &'a Schema,
    doc: &'a ExecutableDocument,
    work: usize,
    fields: usize,
    aliases: usize,
    spreads: usize,
    repeats: HashMap<&'a str, usize>,
    active: HashSet<&'a str>,
}
pub(super) fn check(schema: &Schema, doc: &ExecutableDocument) -> Result<(), Value> {
    let mut b = Budget {
        schema,
        doc,
        work: 0,
        fields: 0,
        aliases: 0,
        spreads: 0,
        active: HashSet::new(),
        repeats: HashMap::new(),
    };
    for op in doc.operations.iter() {
        let before = b.fields;
        b.walk(&op.selection_set, 1, 0)?;
        let count = b.fields - before;
        if count > schema.complexity {
            return Err(failure(&format!(
                "Max query complexity should be {} but got {count}.",
                schema.complexity
            )));
        }
    }
    for f in doc.fragments.values() {
        b.walk(&f.selection_set, 1, 0)?
    }
    Ok(())
}
impl<'a> Budget<'a> {
    fn literal(&mut self, ty: &Type, value: &Node<Literal>) -> Result<(), Value> {
        self.work += 1;
        if self.work > 4096 {
            return Err(failure(LIMIT));
        }
        let scalar = ty.inner_named_type().as_str();
        if !ty.is_list()
            && !matches!(value.as_ref(), Literal::Null | Literal::Variable(_))
            && let Some(check) = self.schema.literals.get(scalar)
            && let Err(reason) = check(value)
        {
            let loc = value.location().and_then(|s| s.line_column(&self.doc.sources));
            return Err(
                json!({"errors":[{"message":format!("Expected value of type \"{scalar}\", found {value}; {reason}"),"locations":[loc]}]}),
            );
        }
        if let Literal::List(items) = value.as_ref() {
            for v in items {
                self.literal(ty.item_type(), v)?
            }
        }
        if let Literal::Object(fields) = value.as_ref()
            && let Some(input) = self
                .schema
                .parsed
                .get_input_object(ty.inner_named_type().as_str())
        {
            if input.directives.has("oneOf") {
                let name = &input.name;
                let msg = match fields.as_slice() {
                    [] => Some(format!(
                        "OneOf input object '{name}' must specify exactly one field."
                    )),
                    [(key, v)] if v.as_ref() == &Literal::Null => Some(format!(
                        "OneOf input object '{name}' field '{key}' must be non-null."
                    )),
                    [_] => None,
                    _ => Some(format!(
                        "OneOf input object '{name}' must specify exactly one field, but {} fields were provided.",
                        fields.len()
                    )),
                };
                if let Some(msg) = msg {
                    let loc = value.location().and_then(|s| s.line_column(&self.doc.sources));
                    return Err(json!({"errors":[{"message":msg,"locations":[loc]}]}));
                }
            }
            for (key, v) in fields {
                if let Some(def) = input.fields.get(key.as_str()) {
                    self.literal(&def.ty, v)?
                }
            }
        }
        Ok(())
    }
    fn walk(&mut self, set: &'a SelectionSet, depth: usize, hops: usize) -> Result<(), Value> {
        if hops > 48 {
            return Err(failure(LIMIT));
        }
        for item in &set.selections {
            self.work += 1;
            if self.work > 4096 {
                return Err(failure(LIMIT));
            }
            match item {
                Selection::Field(field) => {
                    self.fields += 1;
                    let n = self
                        .repeats
                        .entry(field.alias.as_ref().unwrap_or(&field.name).as_str())
                        .or_default();
                    self.work += *n;
                    *n += 1;
                    if self.work > 4096 {
                        return Err(failure(LIMIT));
                    }
                    for arg in &field.arguments {
                        if let Some(def) = field.definition.argument_by_name(arg.name.as_str()) {
                            self.literal(&def.ty, &arg.value)?;
                        }
                    }
                    self.aliases += usize::from(field.alias.is_some());
                    if self.fields > 1000 || self.aliases > 100 {
                        return Err(failure(LIMIT));
                    }
                    if depth > self.schema.depth {
                        return Err(failure(&format!(
                            "Max query depth should be {} but got {depth}.",
                            self.schema.depth
                        )));
                    }
                    if !self.schema.introspection && matches!(field.name.as_str(), "__type" | "__schema") {
                        let loc = field
                            .location()
                            .and_then(|span| span.line_column(&self.doc.sources));
                        return Err(
                            json!({"errors":[{"message":"GraphQL introspection is not allowed, but the query contained __schema or __type","locations":[loc]}]}),
                        );
                    }
                    self.walk(&field.selection_set, depth + 1, hops + 1)?
                }
                Selection::InlineFragment(f) => self.walk(&f.selection_set, depth, hops + 1)?,
                Selection::FragmentSpread(f) => {
                    self.spreads += 1;
                    if self.spreads > 128 {
                        return Err(failure(LIMIT));
                    }
                    let name = f.fragment_name.as_str();
                    if !self.active.insert(name) {
                        let loc = f.location().and_then(|span| span.line_column(&self.doc.sources));
                        return Err(
                            json!({"errors":[{"message":format!("Cannot spread fragment \"{name}\" within itself."),"locations":[loc]}]}),
                        );
                    }
                    if let Some(fragment) = self.doc.fragments.get(name) {
                        self.walk(&fragment.selection_set, depth, hops + 1)?
                    }
                    self.active.remove(name);
                }
            }
        }
        Ok(())
    }
}
