//! Applying a [`Rule`] to one value.
//!
//! A string is kept as chunks of plain text and of text a rule already put
//! in, so a later rule neither matches inside a replacement nor across one.

use std::collections::VecDeque;
use std::ops::Range;

use regex::Regex;

use super::rules::{self, Pattern, Redaction, Replace, Rule, Target};

/// The rule took the value out.
pub(super) struct Removed;

enum Chunk {
    Plain(String),
    Redacted(String),
}

/// A string being scrubbed.
pub(super) struct Text {
    chunks: Vec<Chunk>,
    changed: bool,
}

/// Stands for a [`Chunk::Redacted`] in the text a regex searches.
const HOLE: char = '\0';

impl Text {
    pub fn new(text: String) -> Self {
        Self {
            chunks: vec![Chunk::Plain(text)],
            changed: false,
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

    pub fn into_string(self) -> String {
        self.chunks
            .into_iter()
            .map(|chunk| match chunk {
                Chunk::Plain(text) | Chunk::Redacted(text) => text,
            })
            .collect()
    }

    /// Redacts what `regex` finds, as `replace` says.
    fn redact(
        &mut self,
        regex: &Regex,
        valid: Option<fn(&str, Range<usize>) -> bool>,
        replace: &Replace,
        redaction: &Redaction,
    ) {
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
                    Chunk::Redacted(_) => HOLE.to_string(),
                })
                .collect(),
        };
        let found: Vec<regex::Captures> = regex
            .captures_iter(&search)
            .filter(|c| {
                let m = c.get(0).expect("group 0 always matches");
                valid.is_none_or(|valid| valid(&search, m.range()))
            })
            .collect();
        if found.is_empty() {
            return;
        }
        self.changed = true;
        let groups = match replace {
            Replace::Value => {
                self.chunks = vec![Chunk::Redacted(redacted(redaction, &search))];
                return;
            }
            Replace::Group(group) => std::slice::from_ref(group),
            Replace::Groups(groups) => &groups[..],
        };
        // The earlier redactions, in order, to put back where the holes are.
        let mut earlier = std::mem::take(&mut self.chunks)
            .into_iter()
            .filter(|c| matches!(c, Chunk::Redacted(_)))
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
                self.chunks
                    .push(Chunk::Redacted(redacted(redaction, m.as_str())));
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
    use hmac::{Hmac, KeyInit, Mac};
    match redaction {
        Redaction::Remove => String::new(),
        Redaction::Replace(text) => text.clone(),
        Redaction::Mask => "*".repeat(found.chars().count()),
        Redaction::Hash => {
            let mut mac = <Hmac<sha1::Sha1> as KeyInit>::new_from_slice(&[])
                .expect("HMAC takes a key of any size");
            mac.update(found.as_bytes());
            hex::encode_upper(mac.finalize().into_bytes())
        }
    }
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
        return Err(Removed);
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
                Some(text) if !removes => {
                    text.redact(rules::anything(), None, replace, &rule.redaction)
                }
                _ => return Err(Removed),
            }
        } else if on_value
            && values
            && let Some(text) = text.as_deref_mut()
        {
            text.redact(regex, *valid, replace, &rule.redaction);
        }
    }
    Ok(())
}
