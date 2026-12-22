//! The selectors an event's personal fields can be named by, to complete
//! a rule's selector as it is typed, as Relay's `generate_selectors` does.

use std::collections::BTreeSet;

use serde_json::Value;

use super::conventions;
use super::schema::{Pii, Shape, Types};
use super::selector::{Item, Path, Selector};
use super::walk::is_pairs;

/// A selector found in an event, and the value it named there when that
/// value is a string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectorSuggestion {
    pub path: String,
    pub value: Option<String>,
}

/// The selectors of `event`'s personal fields, in Relay's order.
pub fn suggestions(event: &Value) -> Vec<SelectorSuggestion> {
    let mut found = BTreeSet::new();
    children(event, Shape::Event, Pii::False, None, &mut found);
    found
        .into_iter()
        .map(|(items, value)| SelectorSuggestion {
            path: display(&items),
            value,
        })
        .collect()
}

type Found = BTreeSet<(Vec<Item>, Option<String>)>;

fn children(value: &Value, shape: Shape, pii: Pii, parent: Option<&Path>, found: &mut Found) {
    match value {
        Value::Object(map) if shape == Shape::Attributes => {
            for (key, attribute) in map {
                if let Some(inner) = attribute.get("value") {
                    let path = Path::new(parent, Some(key), None, Types::of(inner));
                    node(
                        inner,
                        Shape::Free,
                        conventions::span_data(key),
                        &path,
                        found,
                    );
                }
            }
        }
        Value::Object(map) => {
            for (key, child) in map {
                enter(child, shape, pii, parent, key, found);
            }
        }
        Value::Array(items) if is_pairs(items) => {
            for pair in items {
                if let Value::Array(pair) = pair
                    && let [Value::String(key), child] = &pair[..]
                {
                    enter(child, shape, pii, parent, key, found);
                }
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                let field = shape.element(child);
                let path = Path::new(parent, None, Some(index), field.shape.types(child));
                node(child, field.shape, field.pii.unwrap_or(pii), &path, found);
            }
        }
        _ => {}
    }
}

fn enter(
    child: &Value,
    shape: Shape,
    pii: Pii,
    parent: Option<&Path>,
    key: &str,
    found: &mut Found,
) {
    let field = shape.field(key, child);
    let path = Path::new(parent, Some(key), None, field.shape.types(child));
    node(child, field.shape, field.pii.unwrap_or(pii), &path, found);
}

fn node(value: &Value, shape: Shape, pii: Pii, path: &Path, found: &mut Found) {
    if shape == Shape::LogEntry && value.is_string() {
        // A message sent as text is the `formatted` of a log entry.
        let types = Types::MESSAGE.with(Types::STRING);
        let formatted = Path::new(Some(path), Some("formatted"), None, types);
        suggest(value, Pii::True, &formatted, found);
        return;
    }
    suggest(value, pii, path, found);
    children(value, shape, pii, Some(path), found);
}

/// The selectors that name `value`, at `path`: its JSON type alone, the
/// keys up to the nearest schema type (`$frame.vars.foo`), or else every
/// key from the top (`extra.foo`).
fn suggest(value: &Value, pii: Pii, path: &Path, found: &mut Found) {
    if pii == Pii::False || matches!(value, Value::Null | Value::Bool(_)) {
        return;
    }
    let text = value.as_str().map(str::to_string);
    let mut insert = |items: Vec<Item>| {
        let selected = Selector::Path(items.clone()).matches(path, pii);
        if selected {
            found.insert((items, text.clone()));
        }
        selected
    };
    let mut keys = Vec::new();
    for step in path.steps() {
        for ty in step.types.each() {
            if ty.intersects(Types::OBJECT.with(Types::ARRAY)) {
                continue;
            }
            if !ty.is_schema_type() {
                insert(vec![Item::Type(ty)]);
                continue;
            }
            let mut items = vec![Item::Type(ty)];
            items.extend(keys.iter().rev().cloned());
            if insert(items) {
                return;
            }
        }
        match (step.key, step.index) {
            (Some(key), _) => keys.push(Item::Key(key.to_string())),
            (None, Some(_)) => keys.push(Item::Wildcard),
            (None, None) => break,
        }
    }
    if !keys.is_empty() {
        keys.reverse();
        insert(keys);
    }
}

/// `items` written as a selector.
fn display(items: &[Item]) -> String {
    let item = |item: &Item| match item {
        Item::Type(ty) => format!("${}", ty.name()),
        Item::Index(index) => index.to_string(),
        Item::Key(key) if needs_quotes(key) => format!("'{}'", key.replace('\'', "''")),
        Item::Key(key) => key.clone(),
        Item::Wildcard => "*".into(),
        Item::DeepWildcard => "**".into(),
    };
    items.iter().map(item).collect::<Vec<_>>().join(".")
}

/// Whether `key` must be quoted: an unquoted key starts with a letter or
/// `_`, then holds only letters, digits, `-` and `_`.
fn needs_quotes(key: &str) -> bool {
    let mut chars = key.chars();
    !(chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
}
