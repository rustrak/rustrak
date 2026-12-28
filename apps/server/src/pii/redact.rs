//! Applying a [`Rule`] to one value.
//!
//! A string is kept as chunks of plain text and of text a rule already put
//! in, so a later rule neither matches inside a replacement nor across one.

use std::collections::VecDeque;

use regex::Regex;
use serde_json::{Value, json};

use super::rules::{self, Pattern, Redaction, Replace, Rule, Target, Valid};

/// The rule took the value out: the remark that says so.
pub(super) struct Removed(pub Value);

enum Chunk {
    Plain(String),
    /// Text a rule put in, with the rule's id and how it redacted.
    Redacted(String, String, &'static str),
}

/// A string being scrubbed.
pub(super) struct Text {
    chunks: Vec<Chunk>,
    changed: bool,
    /// The original's length in characters, once a rule changed it.
    len: usize,
}

/// What a remark calls each redaction, as Relay writes it.
fn kind(redaction: &Redaction) -> &'static str {
    match redaction {
        Redaction::Remove => "x",
        Redaction::Replace(_) => "s",
        Redaction::Mask => "m",
        Redaction::Hash => "p",
    }
}

/// Stands for a [`Chunk::Redacted`] in the text a regex searches.
const HOLE: char = '\0';

impl Text {
    pub fn new(text: String) -> Self {
        Self {
            chunks: vec![Chunk::Plain(text)],
            changed: false,
            len: 0,
        }
    }

    /// The text, while no rule has changed it.
    pub fn untouched(&self) -> Option<&str> {
        match &self.chunks[..] {
            [Chunk::Plain(text)] if !self.changed => Some(text),
            _ => None,
        }
    }

    pub fn changed(&self) -> bool {
        self.changed
    }

    /// The text, its remarks with the byte ranges each redaction holds in
    /// it, and the original's length in characters.
    pub fn into_parts(self) -> (String, Vec<Value>, usize) {
        let mut text = String::new();
        let mut remarks = Vec::new();
        for chunk in self.chunks {
            match chunk {
                Chunk::Plain(plain) => text.push_str(&plain),
                Chunk::Redacted(redacted, rule, kind) => {
                    let start = text.len();
                    text.push_str(&redacted);
                    remarks.push(json!([rule, kind, start, text.len()]));
                }
            }
        }
        (text, remarks, self.len)
    }

    /// Redacts what `regex` finds, as `replace` says.
    fn redact(&mut self, regex: &Regex, valid: Option<Valid>, replace: &Replace, rule: &Rule) {
        if !self.chunks.iter().any(|c| matches!(c, Chunk::Plain(_))) {
            return;
        }
        // Most strings are one untouched chunk: searched as they are, and
        // only copied when the regex finds something.
        let quick = match &self.chunks[..] {
            [Chunk::Plain(text)] if !text.contains(HOLE) => Some(text.as_str()),
            _ => None,
        };
        if quick.is_some_and(|text| !regex.is_match(text)) {
            return;
        }
        let search: String = match quick {
            Some(text) => text.to_string(),
            None => self
                .chunks
                .iter()
                .map(|chunk| match chunk {
                    Chunk::Plain(text) => text.replace(HOLE, ""),
                    Chunk::Redacted(..) => HOLE.to_string(),
                })
                .collect(),
        };
        let found: Vec<regex::Captures> = regex
            .captures_iter(&search)
            .filter(|c| {
                let m = c.get(0).expect("group 0 always matches");
                valid.is_none_or(|valid| valid(search.as_bytes(), m.range()))
            })
            .collect();
        if found.is_empty() {
            return;
        }
        if !self.changed {
            self.changed = true;
            self.len = search.chars().count();
        }
        let redacted = |found: &str| {
            Chunk::Redacted(
                redacted(&rule.redaction, found),
                rule.id.clone(),
                kind(&rule.redaction),
            )
        };
        let groups = match replace {
            Replace::Value => {
                self.chunks = vec![redacted(&search)];
                return;
            }
            Replace::Group(group) => std::slice::from_ref(group),
            Replace::Groups(groups) => &groups[..],
        };
        // The earlier redactions, in order, to put back where the holes are.
        let mut earlier = std::mem::take(&mut self.chunks)
            .into_iter()
            .filter(|c| matches!(c, Chunk::Redacted(..)))
            .collect::<VecDeque<_>>();
        let mut pos = 0;
        for captures in &found {
            // Where they are in the text, not by number: a repeated
            // alternative can find a later group first.
            let mut matched: Vec<_> = groups.iter().filter_map(|&g| captures.get(g)).collect();
            matched.sort_by_key(|m| m.start());
            for m in matched {
                if m.start() < pos {
                    continue;
                }
                self.plain(&search[pos..m.start()], &mut earlier);
                // A redaction inside the match goes with it.
                for _ in search[m.range()].matches(HOLE) {
                    earlier.pop_front();
                }
                self.chunks.push(redacted(m.as_str()));
                pos = m.end();
            }
        }
        self.plain(&search[pos..], &mut earlier);
    }

    /// Appends `text`, a stretch of the search text, putting the earlier
    /// redactions back in place of its holes.
    fn plain(&mut self, text: &str, earlier: &mut VecDeque<Chunk>) {
        let mut pieces = text.split(HOLE);
        if let Some(first) = pieces.next()
            && !first.is_empty()
        {
            self.chunks.push(Chunk::Plain(first.to_string()));
        }
        for piece in pieces {
            if let Some(chunk) = earlier.pop_front() {
                self.chunks.push(chunk);
            }
            if !piece.is_empty() {
                self.chunks.push(Chunk::Plain(piece.to_string()));
            }
        }
    }
}

fn redacted(redaction: &Redaction, found: &str) -> String {
    match redaction {
        Redaction::Remove => String::new(),
        Redaction::Replace(text) => text.clone(),
        Redaction::Mask => "*".repeat(found.chars().count()),
        Redaction::Hash => hash(found.as_bytes()),
    }
}

/// What [`Redaction::Hash`] puts in: the HMAC-SHA1 of `found`, with an
/// empty key, in upper-case hex.
pub(super) fn hash(found: &[u8]) -> String {
    use hmac::{Hmac, KeyInit, Mac};
    let mut mac =
        <Hmac<sha1::Sha1> as KeyInit>::new_from_slice(&[]).expect("HMAC takes a key of any size");
    mac.update(found);
    hex::encode_upper(mac.finalize().into_bytes())
}

/// Applies `rule` to the value under `key`: `text` when it is a string,
/// `None` for any other value, which a rule can only take out. Without
/// `values`, its regexes are known to find nothing in the text.
pub(super) fn apply(
    rule: &Rule,
    key: Option<&str>,
    mut text: Option<&mut Text>,
    values: bool,
) -> Result<(), Removed> {
    // Removing is all a rule can do to a value that is not a string, and
    // all of one is what removing takes when the rule matches anything.
    let removes = rule.redaction == Redaction::Remove;
    if rule.anything && (text.is_none() || removes) {
        return Err(removed(rule));
    }
    for Pattern {
        target,
        regex,
        valid,
        replace,
    } in &rule.patterns
    {
        let on_key = matches!(target, Target::Key | Target::KeyValue);
        let on_value = matches!(target, Target::Value | Target::KeyValue);
        if on_key && key.is_some_and(|key| regex.is_match(key)) {
            match text.as_deref_mut() {
                Some(text) if !removes => text.redact(rules::anything(), None, replace, rule),
                _ => return Err(removed(rule)),
            }
        } else if on_value
            && values
            && let Some(text) = text.as_deref_mut()
        {
            text.redact(regex, *valid, replace, rule);
        }
    }
    Ok(())
}

fn removed(rule: &Rule) -> Removed {
    Removed(json!([rule.id, "x"]))
}
