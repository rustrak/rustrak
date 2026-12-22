//! Walking a payload with its schema, applying each rule whose selector
//! selects a value.

use regex::RegexSet;
use serde_json::Value;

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

/// Strings no rule touches.
const PLAIN_WORDS: [&str; 5] = ["", "true", "false", "null", "undefined"];

/// Scrubs the fields of `value`, a value of `shape` at `parent` (the root
/// when `None`). Says whether anything changed.
pub(super) fn children(
    apps: &[Application],
    value: &mut Value,
    shape: Shape,
    pii: Pii,
    parent: Option<&Path>,
) -> bool {
    let mut changed = false;
    match value {
        Value::Object(map) if shape == Shape::Attributes => {
            // Each attribute is its value, entered with the attribute's key.
            for (key, attribute) in map.iter_mut() {
                if let Some(inner) = attribute.get_mut("value") {
                    let path = Path::new(parent, Some(key), None, Types::of(inner));
                    changed |= visit(apps, inner, Shape::Free, conventions::span_data(key), &path);
                }
            }
        }
        Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                changed |= enter(apps, child, shape, pii, parent, key);
            }
        }
        Value::Array(items) if is_pairs(items) => {
            // `[["key", value], ...]`: each value as the key's.
            for pair in items.iter_mut() {
                if let Value::Array(pair) = pair
                    && let [Value::String(key), child] = &mut pair[..]
                {
                    changed |= enter(apps, child, shape, pii, parent, key);
                }
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter_mut().enumerate() {
                let field = shape.element(child);
                let pii = field.pii.unwrap_or(pii);
                let path = Path::new(parent, None, Some(index), field.shape.types(child));
                changed |= visit(apps, child, field.shape, pii, &path);
            }
        }
        _ => {}
    }
    changed
}

/// Scrubs an item of the EAP protocols or a span: Relay enters them as a
/// field with no name, so `$log.body` selects a log's body.
pub(super) fn item(apps: &[Application], value: &mut Value, shape: Shape) -> bool {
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
) -> bool {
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
fn visit(apps: &[Application], value: &mut Value, shape: Shape, pii: Pii, path: &Path) -> bool {
    match value {
        Value::Null | Value::Bool(_) => false,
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
            _ if PLAIN_WORDS.contains(&text.as_str()) => false,
            _ => string(apps, value, pii, path),
        },
        _ => {
            if apply(apps, path, pii, None).is_err() {
                *value = Value::Null;
                return true;
            }
            children(apps, value, shape, pii, Some(path))
        }
    }
}

/// Applies the rules to `value`, a string.
fn string(apps: &[Application], value: &mut Value, pii: Pii, path: &Path) -> bool {
    let Value::String(string) = value else {
        return false;
    };
    if PLAIN_WORDS.contains(&string.as_str()) {
        return false;
    }
    let mut text = Text::new(std::mem::take(string));
    let removed = apply(apps, path, pii, Some(&mut text)).is_err();
    let changed = text.changed();
    *string = text.into_string();
    if removed {
        *value = Value::Null;
        return true;
    }
    changed
}

/// A path, scrubbed without its file name; taken out, the file name is
/// left. One with no directory is left alone, as Relay leaves it.
fn image_path(apps: &[Application], value: &mut Value, pii: Pii, path: &Path) -> bool {
    let Value::String(text) = value else {
        return false;
    };
    let Some(at) = text.rfind(['/', '\\']) else {
        return false;
    };
    let file = text.split_off(at);
    let mut directory = Value::String(std::mem::take(text));
    let changed = string(apps, &mut directory, pii, path);
    *value = Value::String(match directory {
        Value::String(directory) => directory + &file,
        _ => file[1..].to_string(),
    });
    changed
}

/// `value`, text of `name=value` pairs that `parse` reads, scrubbed pair by
/// pair as the fields of an object at `path`. It keeps its form.
fn text_pairs(
    apps: &[Application],
    value: &mut Value,
    pii: Pii,
    path: &Path,
    parse: fn(&str) -> Vec<Pair>,
) -> bool {
    let Value::String(text) = value else {
        return false;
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
) -> bool {
    let container = Path {
        types: Types::OBJECT,
        ..*path
    };
    if apply(apps, &container, pii, None).is_err() {
        *value = Value::Null;
        return true;
    }
    let mut changed = false;
    for pair in found.iter_mut() {
        let step = Path::new(Some(&container), Some(&pair.name), None, Types::STRING);
        if string(apps, &mut pair.value, pii, &step) {
            pair.changed = true;
            changed = true;
        }
    }
    if changed && let Value::String(text) = value {
        *text = pairs::rewrite(text, found);
    }
    changed
}

/// `request.data` sent as text: JSON or a form is scrubbed by its fields
/// and written back in its form; other text is one value.
fn body(apps: &[Application], value: &mut Value, pii: Pii, path: &Path) -> bool {
    let Value::String(text) = value else {
        return false;
    };
    if let Ok(mut parsed) = serde_json::from_str::<Value>(text) {
        let parsed_path = Path {
            types: Types::of(&parsed),
            ..*path
        };
        if !visit(apps, &mut parsed, Shape::Free, pii, &parsed_path) {
            return false;
        }
        *value = Value::String(parsed.to_string());
        return true;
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
