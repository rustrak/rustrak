//! Walking a payload with its schema, applying each rule whose selector
//! selects a value.

use regex::RegexSet;
use serde_json::{Map, Value, json};

use super::conventions;
use super::pairs::{self, Pair};
use super::redact::{self, Removed, Text};
use super::rules::{Rule, Target};
use super::schema::{Pii, Shape, Types};
use super::selector::{Path, Selector};

/// Rules and the values they apply to.
pub(super) struct Application {
    pub selector: Selector,
    pub rules: Vec<Rule>,
    /// Every regex the rules run on values, to tell in one pass over a
    /// string that none of them finds anything, as most strings go.
    /// `None` when they do not fit in one: then every string is searched.
    values: Option<RegexSet>,
}

impl Application {
    pub fn new(selector: Selector, rules: Vec<Rule>) -> Self {
        let values = RegexSet::new(
            rules
                .iter()
                .flat_map(|rule| &rule.patterns)
                .filter(|p| matches!(p.target, Target::Value | Target::KeyValue))
                .map(|p| p.regex.as_str()),
        )
        .ok();
        Self {
            selector,
            rules,
            values,
        }
    }
}

/// What scrubbing a value records for `_meta`, laid out as Relay lays it
/// out: the value's own remarks under `""`, its fields' under their keys.
/// `None` when nothing changed.
pub(super) type Meta = Option<Map<String, Value>>;

/// The `_meta` of a value with `remarks`, `len` characters long before.
fn node(remarks: Vec<Value>, len: Option<usize>) -> Meta {
    let mut own = json!({ "rem": remarks });
    if let Some(len) = len {
        own["len"] = len.into();
    }
    Some(Map::from_iter([(String::new(), own)]))
}

/// Records `child`, the `_meta` of the field `key`, in `meta`.
fn put(meta: &mut Meta, key: impl std::fmt::Display, child: Meta) {
    if let Some(child) = child {
        meta.get_or_insert_default()
            .insert(key.to_string(), Value::Object(child));
    }
}

/// Strings no rule touches.
const PLAIN_WORDS: [&str; 5] = ["", "true", "false", "null", "undefined"];

/// Scrubs the fields of `value`, a value of `shape` at `parent` (the root
/// when `None`).
pub(super) fn children(
    apps: &[Application],
    value: &mut Value,
    shape: Shape,
    pii: Pii,
    parent: Option<&Path>,
) -> Meta {
    let mut meta = None;
    match value {
        Value::Object(map) if shape == Shape::Attributes => {
            // Each attribute is its value, entered with the attribute's key.
            for (key, attribute) in map.iter_mut() {
                if let Some(inner) = attribute.get_mut("value") {
                    let path = Path::new(parent, Some(key), None, Types::of(inner));
                    let inner = visit(apps, inner, Shape::Free, conventions::span_data(key), &path);
                    let inner = inner.map(|inner| Map::from_iter([("value".into(), inner.into())]));
                    put(&mut meta, key, inner);
                }
            }
        }
        Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                let child = enter(apps, child, shape, pii, parent, key);
                put(&mut meta, key, child);
            }
        }
        Value::Array(items) if is_pairs(items) => {
            // `[["key", value], ...]`: each value as the key's.
            for (index, pair) in items.iter_mut().enumerate() {
                if let Value::Array(pair) = pair
                    && let [Value::String(key), child] = &mut pair[..]
                {
                    let child = enter(apps, child, shape, pii, parent, key);
                    let child = child.map(|child| Map::from_iter([("1".into(), child.into())]));
                    put(&mut meta, index, child);
                }
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter_mut().enumerate() {
                let field = shape.element(child);
                let pii = field.pii.unwrap_or(pii);
                let path = Path::new(parent, None, Some(index), field.shape.types(child));
                let child = visit(apps, child, field.shape, pii, &path);
                put(&mut meta, index, child);
            }
        }
        _ => {}
    }
    meta
}

/// Scrubs an item of the EAP protocols or a span: Relay enters them as a
/// field with no name, so `$log.body` selects a log's body.
pub(super) fn item(apps: &[Application], value: &mut Value, shape: Shape) -> Meta {
    let root = Path::new(None, Some(""), None, shape.types(value));
    children(apps, value, shape, Pii::False, Some(&root))
}

/// Scrubs `child`, the field `key` of a value of `shape`.
fn enter(
    apps: &[Application],
    child: &mut Value,
    shape: Shape,
    pii: Pii,
    parent: Option<&Path>,
    key: &str,
) -> Meta {
    let field = shape.field(key, child);
    let path = Path::new(parent, Some(key), None, field.shape.types(child));
    visit(apps, child, field.shape, field.pii.unwrap_or(pii), &path)
}

/// Whether `items` is a list of `[key, value]` pairs, as headers often are.
pub(super) fn is_pairs(items: &[Value]) -> bool {
    !items.is_empty()
        && items.iter().all(
            |item| matches!(item, Value::Array(pair) if pair.len() == 2 && pair[0].is_string()),
        )
}

/// Scrubs `value`, at the end of `path`, and what it holds.
fn visit(apps: &[Application], value: &mut Value, shape: Shape, pii: Pii, path: &Path) -> Meta {
    match value {
        Value::Null | Value::Bool(_) => None,
        Value::String(text) => match shape {
            // Relay parses these first, and scrubs what they hold.
            Shape::Query => text_pairs(apps, value, pii, path, pairs::query),
            Shape::Cookies => text_pairs(apps, value, pii, path, pairs::cookies),
            Shape::CookieHeader => {
                // As if it were the `cookies` next to the headers.
                let cookies = Path::new(
                    path.parent.and_then(|headers| headers.parent),
                    Some("cookies"),
                    None,
                    Types::OBJECT,
                );
                text_pairs(apps, value, Pii::True, &cookies, pairs::cookies)
            }
            Shape::Body => body(apps, value, pii, path),
            Shape::ImagePath => image_path(apps, value, pii, path),
            // A message sent as text is the `formatted` of a log entry.
            Shape::LogEntry => {
                let formatted = Path::new(
                    Some(path),
                    Some("formatted"),
                    None,
                    Types::MESSAGE.with(Types::STRING),
                );
                string(apps, value, Pii::True, &formatted)
            }
            _ if PLAIN_WORDS.contains(&text.as_str()) => None,
            _ => string(apps, value, pii, path),
        },
        _ => {
            if let Err(Removed(remark)) = apply(apps, path, pii, None) {
                *value = Value::Null;
                return node(vec![remark], None);
            }
            children(apps, value, shape, pii, Some(path))
        }
    }
}

/// Applies the rules to `value`, a string.
fn string(apps: &[Application], value: &mut Value, pii: Pii, path: &Path) -> Meta {
    let Value::String(string) = value else {
        return None;
    };
    if PLAIN_WORDS.contains(&string.as_str()) {
        return None;
    }
    let mut text = Text::new(std::mem::take(string));
    let removed = apply(apps, path, pii, Some(&mut text));
    let changed = text.changed();
    let (scrubbed, mut remarks, len) = text.into_parts();
    *string = scrubbed;
    let len = changed.then_some(len);
    if let Err(Removed(remark)) = removed {
        *value = Value::Null;
        remarks.push(remark);
        return node(remarks, len);
    }
    if changed { node(remarks, len) } else { None }
}

/// A path, scrubbed without its file name; taken out, the file name is
/// left. One with no directory is left alone, as Relay leaves it.
fn image_path(apps: &[Application], value: &mut Value, pii: Pii, path: &Path) -> Meta {
    let Value::String(text) = value else {
        return None;
    };
    let at = text.rfind(['/', '\\'])?;
    let file = text.split_off(at);
    let mut directory = Value::String(std::mem::take(text));
    let meta = string(apps, &mut directory, pii, path);
    *value = Value::String(match directory {
        Value::String(directory) => directory + file.as_str(),
        _ => file[1..].to_string(),
    });
    meta
}

/// `value`, text of `name=value` pairs that `parse` reads, scrubbed pair by
/// pair as the fields of an object at `path`. It keeps its form.
fn text_pairs(
    apps: &[Application],
    value: &mut Value,
    pii: Pii,
    path: &Path,
    parse: fn(&str) -> Vec<Pair>,
) -> Meta {
    let Value::String(text) = value else {
        return None;
    };
    let mut found = parse(text);
    scrub_pairs(apps, value, &mut found, pii, path)
}

/// Scrubs the values of `found`, pairs read from the string `value`, and
/// writes back those that changed.
fn scrub_pairs(
    apps: &[Application],
    value: &mut Value,
    found: &mut [Pair],
    pii: Pii,
    path: &Path,
) -> Meta {
    let container = Path {
        types: Types::OBJECT,
        ..*path
    };
    if let Err(Removed(remark)) = apply(apps, &container, pii, None) {
        *value = Value::Null;
        return node(vec![remark], None);
    }
    let mut meta = None;
    // By position: a name can come twice, and each value's remarks count.
    for (i, pair) in found.iter_mut().enumerate() {
        let step = Path::new(Some(&container), Some(&pair.name), None, Types::STRING);
        if let Some(scrubbed) = string(apps, &mut pair.value, pii, &step) {
            pair.changed = true;
            put(&mut meta, i, Some(scrubbed));
        }
    }
    let Value::String(text) = value else {
        return None;
    };
    let meta = rewritten(text, meta)?;
    *text = pairs::rewrite(text, found);
    Some(meta)
}

/// The `_meta` of `text`, kept as a string though its parts were
/// scrubbed one by one, as `inner` records them: the remarks of every
/// part, without their ranges, which are the parts' own.
fn rewritten(text: &str, inner: Meta) -> Meta {
    fn collect(meta: &Map<String, Value>, remarks: &mut Vec<Value>) {
        for (key, child) in meta {
            if key.is_empty() {
                for remark in child["rem"].as_array().into_iter().flatten() {
                    let remark = json!([remark[0], remark[1]]);
                    if !remarks.contains(&remark) {
                        remarks.push(remark);
                    }
                }
            } else if let Value::Object(child) = child {
                collect(child, remarks);
            }
        }
    }
    let mut remarks = Vec::new();
    collect(&inner?, &mut remarks);
    node(remarks, Some(text.chars().count()))
}

/// `request.data` sent as text: JSON or a form is scrubbed by its fields
/// and written back in its form; other text is one value.
fn body(apps: &[Application], value: &mut Value, pii: Pii, path: &Path) -> Meta {
    let Value::String(text) = value else {
        return None;
    };
    if let Ok(mut parsed) = serde_json::from_str::<Value>(text) {
        let parsed_path = Path {
            types: Types::of(&parsed),
            ..*path
        };
        let meta = rewritten(
            text,
            visit(apps, &mut parsed, Shape::Free, pii, &parsed_path),
        )?;
        *value = Value::String(parsed.to_string());
        return Some(meta);
    }
    if let Some(mut found) = pairs::form(text) {
        return scrub_pairs(apps, value, &mut found, pii, path);
    }
    string(apps, value, pii, path)
}

/// Applies every rule that selects the value at `path`.
fn apply(
    apps: &[Application],
    path: &Path,
    pii: Pii,
    mut text: Option<&mut Text>,
) -> Result<(), Removed> {
    for app in apps {
        if app.selector.matches(path, pii) {
            // Rules that only look at values have nothing to do here, and
            // the others only check the key, when no regex finds anything.
            let values = text
                .as_deref()
                .and_then(Text::untouched)
                .is_none_or(|text| app.values.as_ref().is_none_or(|set| set.is_match(text)));
            for rule in &app.rules {
                redact::apply(rule, path.key, text.as_deref_mut(), values)?;
            }
        }
    }
    Ok(())
}

/// Scrubs the strings of `value`, JSON with no schema, at `at` (the root
/// when `None`), as Relay scrubs a recording's events and a view
/// hierarchy: each key a step of type `$string`, an array's items at the
/// array's own step, and a string a rule takes out left empty. `pii` says
/// which paths the rules may touch. Says whether anything changed.
pub(super) fn strings(
    apps: &[Application],
    value: &mut Value,
    at: Option<&Path>,
    pii: &dyn Fn(&Path) -> Pii,
) -> bool {
    match value {
        Value::String(_) => {
            let Some(path) = at else {
                return false;
            };
            let pii = pii(path);
            if pii == Pii::False {
                return false;
            }
            let changed = string(apps, value, pii, path).is_some();
            if value.is_null() {
                *value = Value::String(String::new());
            }
            changed
        }
        Value::Array(items) => items.iter_mut().fold(false, |changed, item| {
            strings(apps, item, at, pii) | changed
        }),
        Value::Object(map) => map.iter_mut().fold(false, |changed, (key, child)| {
            let path = Path::new(at, Some(key), None, Types::STRING);
            strings(apps, child, Some(&path), pii) | changed
        }),
        _ => false,
    }
}
