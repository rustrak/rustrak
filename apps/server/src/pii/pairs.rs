//! `name=value` pairs in text (a query string, a cookie header, a form),
//! read so each value can be scrubbed by its name, then written back with
//! only the changed values replaced.

use std::borrow::Cow;
use std::ops::Range;

use serde_json::Value;

pub(super) struct Pair {
    /// The name, decoded.
    pub name: String,
    /// The value, decoded.
    pub value: Value,
    /// Where the value is in the text.
    raw: Range<usize>,
    pub changed: bool,
    /// Whether the text percent-encodes its values.
    encoded: bool,
}

/// `foo=bar&password=x`, with or without a leading `?`.
pub(super) fn query(text: &str) -> Vec<Pair> {
    let start = usize::from(text.starts_with('?'));
    split(text, start, '&', true)
}

/// `theme=dark; sessionid=abc`.
pub(super) fn cookies(text: &str) -> Vec<Pair> {
    split(text, 0, ';', false)
}

/// A form body, as Relay tells one from other text: not XML or a start of
/// JSON, and more than one field or a field with a value.
pub(super) fn form(text: &str) -> Option<Vec<Pair>> {
    if text.starts_with("<?xml") || text.starts_with('{') || text.starts_with('[') {
        return None;
    }
    let pairs = query(text);
    let valid = pairs.len() > 1
        || pairs
            .first()
            .is_some_and(|pair| !matches!(pair.value.as_str(), Some("" | "=")));
    valid.then_some(pairs)
}

fn split(text: &str, start: usize, separator: char, encoded: bool) -> Vec<Pair> {
    let mut pairs = Vec::new();
    let mut offset = start;
    for part in text[start..].split(separator) {
        let lead = part.len() - part.trim_start().len();
        let begin = offset + lead;
        let part = &text[begin..offset + part.len()];
        offset += part.len() + lead + separator.len_utf8();
        if part.is_empty() {
            continue;
        }
        let (name, raw) = match part.find('=') {
            Some(eq) => (&part[..eq], begin + eq + 1..begin + part.len()),
            None => (part, begin + part.len()..begin + part.len()),
        };
        let decode = |s: &str| {
            if encoded {
                decode(s).into_owned()
            } else {
                s.to_string()
            }
        };
        pairs.push(Pair {
            name: decode(name),
            value: Value::String(decode(&text[raw.clone()])),
            raw,
            changed: false,
            encoded,
        });
    }
    pairs
}

/// Percent-decodes `s`, `+` as a space.
fn decode(s: &str) -> Cow<'_, str> {
    if !s.contains(['%', '+']) {
        return Cow::Borrowed(s);
    }
    let bytes = s.replace('+', " ");
    Cow::Owned(
        percent_decode(bytes.as_bytes())
            .map(|v| String::from_utf8_lossy(&v).into_owned())
            .unwrap_or(bytes),
    )
}

fn percent_decode(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

/// `text` with the changed values of `pairs` in place of the old ones. A
/// value taken out leaves its name with nothing after `=`.
pub(super) fn rewrite(text: &str, pairs: &[Pair]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    for pair in pairs.iter().filter(|pair| pair.changed) {
        out.push_str(&text[pos..pair.raw.start]);
        let value = pair.value.as_str().unwrap_or("");
        if pair.encoded {
            // Only what would break the text: the replacements are plain.
            for c in value.chars() {
                match c {
                    '&' | '=' | '#' | '%' | '+' => out.push_str(&format!("%{:02X}", c as u32)),
                    ' ' => out.push_str("%20"),
                    c => out.push(c),
                }
            }
        } else {
            out.push_str(&value.replace(';', "%3B"));
        }
        pos = pair.raw.end;
    }
    out.push_str(&text[pos..]);
    out
}
