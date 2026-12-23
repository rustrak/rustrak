//! Scrubbing bytes, as Relay scrubs an attachment: the rules' regexes run on
//! the raw bytes, then on the UTF-16LE text between what they found, and
//! what they find is overwritten in place, so a file never changes length.

use std::ops::Range;

use regex::bytes::{Regex as BytesRegex, RegexBuilder};

use super::redact;
use super::rules::{Pattern, Redaction, Replace, Rule};
use super::schema::Pii;
use super::selector::Path;
use super::walk::Application;

/// Shorter UTF-16 text is too likely to be bytes that only look like it.
const MIN_TEXT: usize = 5;

/// What fills a redaction in bytes.
const FILL: u8 = b'*';

/// How the bytes are read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Encodings {
    Utf8,
    Utf16,
    /// UTF-8, then UTF-16LE where UTF-8 found nothing.
    All,
}

/// The rules' regexes for bytes, by application, rule and pattern: `None`
/// for one that does not compile for bytes, which is skipped.
pub(super) struct Compiled(Vec<Vec<Vec<Option<BytesRegex>>>>);

impl Compiled {
    pub fn new(apps: &[Application]) -> Self {
        Self(
            apps.iter()
                .map(|app| {
                    app.rules
                        .iter()
                        .map(|rule| rule.patterns.iter().map(bytes_regex).collect())
                        .collect()
                })
                .collect(),
        )
    }
}

/// `pattern` for bytes: ASCII classes, and `.` matching any byte.
fn bytes_regex(pattern: &Pattern) -> Option<BytesRegex> {
    let regex = RegexBuilder::new(pattern.regex.as_str())
        .unicode(false)
        .dot_matches_new_line(true)
        .build();
    match regex {
        Ok(regex) => Some(regex),
        Err(e) => {
            log::debug!("pattern {} cannot scrub bytes: {e}", pattern.regex.as_str());
            None
        }
    }
}

/// Scrubs `data`, the bytes at `path`, with every rule whose selector
/// selects it. Says whether anything changed.
pub(super) fn scrub(
    apps: &[Application],
    compiled: &Compiled,
    path: &Path,
    pii: Pii,
    data: &mut [u8],
    encodings: Encodings,
) -> bool {
    let mut changed = false;
    for (app, compiled) in apps.iter().zip(&compiled.0) {
        if !app.selector.matches(path, pii) {
            continue;
        }
        for (rule, compiled) in app.rules.iter().zip(compiled) {
            for (pattern, bytes) in rule.patterns.iter().zip(compiled) {
                let found = match (encodings, bytes) {
                    (Encodings::Utf16, _) | (_, None) => Vec::new(),
                    (_, Some(bytes)) => utf8(data, bytes, pattern, rule),
                };
                changed |= !found.is_empty();
                if encodings == Encodings::Utf8 {
                    continue;
                }
                // UTF-16 between what UTF-8 found, from an even offset.
                let mut start = 0;
                let mut gaps = Vec::new();
                for range in found
                    .iter()
                    .chain(std::iter::once(&(data.len()..data.len())))
                {
                    if range.start > start {
                        gaps.push(start..range.start);
                    }
                    start = start.max(range.end);
                    start += start % 2;
                }
                for gap in gaps {
                    changed |= utf16(&mut data[gap], pattern, rule);
                }
            }
        }
    }
    changed
}

/// Redacts what `regex` finds in `data`; the ranges it redacted, in order.
fn utf8(data: &mut [u8], regex: &BytesRegex, pattern: &Pattern, rule: &Rule) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    for captures in regex.captures_iter(data) {
        let whole = captures.get(0).expect("group 0 always matches");
        if pattern
            .valid
            .is_some_and(|valid| !valid(data, whole.range()))
        {
            continue;
        }
        if matches!(pattern.replace, Replace::Value) {
            // The whole file is taken: once is enough.
            found.clear();
            found.push(0..data.len());
            break;
        }
        for (index, group) in captures.iter().enumerate() {
            let Some(group) = group.filter(|g| !g.is_empty()) else {
                continue;
            };
            match &pattern.replace {
                Replace::Group(g) if *g == index => found.push(group.range()),
                Replace::Groups(groups) if groups.contains(&index) => found.push(group.range()),
                _ => {}
            }
        }
    }
    for range in &found {
        fill_utf8(&mut data[range.clone()], &rule.redaction);
    }
    found.sort_by_key(|r| (r.start, r.end));
    found
}

/// Redacts what the pattern finds in each stretch of UTF-16LE text in
/// `data`. Says whether it found anything.
fn utf16(data: &mut [u8], pattern: &Pattern, rule: &Rule) -> bool {
    let mut changed = false;
    for text in texts(data) {
        let found: Vec<Range<usize>> = pattern
            .regex
            .captures_iter(&text.decoded)
            .filter(|c| {
                let whole = c.get(0).expect("group 0 always matches");
                pattern
                    .valid
                    .is_none_or(|valid| valid(text.decoded.as_bytes(), whole.range()))
            })
            .flat_map(|c| {
                let groups: Vec<usize> = match &pattern.replace {
                    Replace::Value => vec![0],
                    Replace::Group(g) => vec![*g],
                    Replace::Groups(groups) => groups.clone(),
                };
                groups
                    .into_iter()
                    .filter_map(|g| c.get(g).map(|m| m.range()))
                    .collect::<Vec<_>>()
            })
            .collect();
        for range in found {
            changed = true;
            let encoded = text.encoded(range);
            fill_utf16(&mut data[encoded], &rule.redaction);
        }
    }
    changed
}

/// A stretch of UTF-16LE text in some bytes, and where each of its
/// characters starts, decoded and encoded.
struct Utf16Text {
    decoded: String,
    /// `(decoded, encoded)` byte offsets of each character, then the ends.
    offsets: Vec<(usize, usize)>,
}

impl Utf16Text {
    /// Where the decoded `range` is in the bytes.
    fn encoded(&self, range: Range<usize>) -> Range<usize> {
        let at = |decoded: usize| {
            self.offsets
                .binary_search_by_key(&decoded, |o| o.0)
                .map_or(self.offsets.last().map_or(0, |o| o.1), |i| {
                    self.offsets[i].1
                })
        };
        at(range.start)..at(range.end)
    }
}

/// The stretches of valid UTF-16LE in `data`, from its start, of at least
/// [`MIN_TEXT`] characters. A lone surrogate ends one; an odd last byte
/// ends the search.
fn texts(data: &[u8]) -> Vec<Utf16Text> {
    let mut texts = Vec::new();
    let mut at = 0;
    let unit = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]);
    while at + 1 < data.len() {
        let start = at;
        let mut decoded = String::new();
        let mut offsets = Vec::new();
        let mut i = start;
        // Past the text: the bytes of what ended it.
        let mut skip = 0;
        while i + 1 < data.len() {
            let first = unit(i);
            let c = match first {
                0xD800..=0xDBFF => {
                    if i + 3 >= data.len() {
                        // A surrogate cut off by the end.
                        skip = data.len() - i;
                        break;
                    }
                    let second = unit(i + 2);
                    if !(0xDC00..=0xDFFF).contains(&second) {
                        skip = 2;
                        break;
                    }
                    let c = 0x10000
                        + ((u32::from(first) - 0xD800) << 10)
                        + (u32::from(second) - 0xDC00);
                    char::from_u32(c).map(|c| (c, 4))
                }
                0xDC00..=0xDFFF => {
                    skip = 2;
                    break;
                }
                _ => char::from_u32(u32::from(first)).map(|c| (c, 2)),
            };
            let Some((c, len)) = c else {
                skip = 2;
                break;
            };
            offsets.push((decoded.len(), i - start));
            decoded.push(c);
            i += len;
        }
        if i + 1 >= data.len() && skip == 0 {
            // Ran to the end, maybe short of one odd byte.
            skip = data.len() - i;
        }
        offsets.push((decoded.len(), i - start));
        if decoded.chars().count() >= MIN_TEXT {
            let offsets = offsets.into_iter().map(|(d, e)| (d, e + start)).collect();
            texts.push(Utf16Text { decoded, offsets });
        }
        at = i + skip;
    }
    texts
}

/// Overwrites `slice`, bytes found, as `redaction` says.
fn fill_utf8(slice: &mut [u8], redaction: &Redaction) {
    let text = match redaction {
        Redaction::Remove | Redaction::Mask => String::new(),
        Redaction::Hash => redact::hash(slice),
        Redaction::Replace(text) => text.clone(),
    };
    let cut = text.len().min(slice.len());
    slice[..cut].copy_from_slice(&text.as_bytes()[..cut]);
    slice[cut..].fill(FILL);
}

/// Overwrites `slice`, UTF-16LE found, as `redaction` says: a character
/// of the replacement that does not fit whole is left out.
fn fill_utf16(slice: &mut [u8], redaction: &Redaction) {
    let text = match redaction {
        Redaction::Remove | Redaction::Mask => String::new(),
        Redaction::Hash => redact::hash(slice),
        Redaction::Replace(text) => text.clone(),
    };
    let mut at = 0;
    for c in text.chars() {
        let mut units = [0u16; 2];
        let units = c.encode_utf16(&mut units);
        if at + units.len() * 2 > slice.len() {
            break;
        }
        for unit in units.iter() {
            slice[at..at + 2].copy_from_slice(&unit.to_le_bytes());
            at += 2;
        }
    }
    for pair in slice[at..].as_chunks_mut::<2>().0 {
        *pair = u16::from(FILL).to_le_bytes();
    }
}

/// Scrubs the directories of `path`, a file path as bytes, keeping its
/// file name. One with no directory is left alone.
pub(super) fn file_path(
    apps: &[Application],
    compiled: &Compiled,
    at: &Path,
    data: &mut [u8],
    encodings: Encodings,
) -> bool {
    let end = match encodings {
        Encodings::Utf16 => data
            .as_chunks::<2>()
            .0
            .iter()
            .rposition(|u| matches!(u, [b'/' | b'\\', 0]))
            .map(|i| i * 2),
        _ => data.iter().rposition(|b| matches!(b, b'/' | b'\\')),
    };
    let Some(end) = end else {
        return false;
    };
    scrub(apps, compiled, at, Pii::True, &mut data[..end], encodings)
}
