//! Selectors: which values a rule applies to, matched against a value's path
//! from its end, as Relay's selectors are.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashMap;

use super::schema::{Pii, Types};

/// The path to a value, from the value up: each step and the one above.
#[derive(Debug, Clone, Copy)]
pub(super) struct Path<'a> {
    pub parent: Option<&'a Path<'a>>,
    /// The key the value was entered by; `None` for an array index.
    pub key: Option<&'a str>,
    pub index: Option<usize>,
    /// The schema types of the value at this step.
    pub types: Types,
    /// How many steps there are, this one included.
    pub depth: usize,
}

impl<'a> Path<'a> {
    pub fn new(
        parent: Option<&'a Path<'a>>,
        key: Option<&'a str>,
        index: Option<usize>,
        types: Types,
    ) -> Self {
        Self {
            parent,
            key,
            index,
            types,
            depth: parent.map_or(1, |p| p.depth + 1),
        }
    }

    /// This step, then each one above it.
    pub fn steps(&'a self) -> impl Iterator<Item = &'a Path<'a>> + Clone {
        std::iter::successors(Some(self), |step| step.parent)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Selector {
    And(Vec<Selector>),
    Or(Vec<Selector>),
    Not(Box<Selector>),
    Path(Vec<Item>),
    /// Paths that each end in a key, by that key in lower case: a value is
    /// only tried against the few that end in its own.
    ByKey(HashMap<String, Vec<Vec<Item>>>),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Item {
    Type(Types),
    Index(usize),
    Key(String),
    /// `*`
    Wildcard,
    /// `**`
    DeepWildcard,
}

impl Item {
    /// Whether this item, at position `i` of its selector, matches `step`
    /// of a value whose pii is `pii` (never `False`).
    fn matches(&self, pii: Pii, i: usize, step: &Path) -> bool {
        match self {
            Item::Wildcard => true,
            // Too sweeping to select a field that is only maybe personal.
            Item::DeepWildcard => pii == Pii::True,
            Item::Type(ty) => {
                step.types.intersects(*ty) && (pii == Pii::True || (ty.is_schema_type() && i == 0))
            }
            Item::Index(index) => step.index == Some(*index),
            Item::Key(key) => step.key.is_some_and(|k| k.eq_ignore_ascii_case(key)),
        }
    }
}

impl Selector {
    /// Whether the selector selects the value at the end of `path`.
    pub fn matches(&self, path: &Path, pii: Pii) -> bool {
        if pii == Pii::False {
            return false;
        }
        match self {
            Selector::And(all) => all.iter().all(|s| s.matches(path, pii)),
            Selector::Or(any) => any.iter().any(|s| s.matches(path, pii)),
            Selector::Not(inner) => !inner.matches(path, pii),
            Selector::Path(items) => path_matches(items, path, pii),
            Selector::ByKey(paths) => {
                let Some(key) = path.key else {
                    return false;
                };
                let key = if key.bytes().any(|b| b.is_ascii_uppercase()) {
                    Cow::Owned(key.to_ascii_lowercase())
                } else {
                    Cow::Borrowed(key)
                };
                paths
                    .get(key.as_ref())
                    .is_some_and(|paths| paths.iter().any(|items| path_matches(items, path, pii)))
            }
        }
    }

    /// Any of `selectors`, indexed by their last key when all are paths
    /// that end in one.
    pub fn any(selectors: Vec<Selector>) -> Selector {
        let by_key = |s: &Selector| match s {
            Selector::Path(items) => match items.last() {
                Some(Item::Key(key)) => Some(key.to_ascii_lowercase()),
                _ => None,
            },
            _ => None,
        };
        if !selectors.iter().all(|s| by_key(s).is_some()) {
            return Selector::Or(selectors);
        }
        let mut paths: HashMap<String, Vec<Vec<Item>>> = HashMap::new();
        for selector in selectors {
            let key = by_key(&selector).expect("checked above");
            if let Selector::Path(items) = selector {
                paths.entry(key).or_default().push(items);
            }
        }
        Selector::ByKey(paths)
    }
}

/// Matches `items` against the end of `path`. A `**` stands for one or more
/// steps; everything before it must then match, in order, further up.
fn path_matches(items: &[Item], path: &Path, pii: Pii) -> bool {
    if items.len() > path.depth {
        return false;
    }
    let mut steps = path.steps();
    let mut rest = items.iter().enumerate().rev();
    loop {
        let Some((i, item)) = rest.next() else {
            return true;
        };
        let Some(step) = steps.next() else {
            return true;
        };
        if !item.matches(pii, i, step) {
            return false;
        }
        if *item == Item::DeepWildcard {
            break;
        }
    }
    // Above a `**`: skip steps up to the first that matches the item before
    // it, then the rest must match one to one, and all of the selector be used.
    let mut rest = rest.rev();
    let Some((first_i, first)) = rest.next() else {
        return steps.next().is_some();
    };
    // Most values have no step above that the first item matches: known
    // without collecting the steps.
    if !steps.clone().any(|step| first.matches(pii, first_i, step)) {
        return false;
    }
    let remaining: Vec<&Path> = steps.collect();
    let mut up = remaining
        .iter()
        .rev()
        .skip_while(|step| !first.matches(pii, first_i, step));
    if up.next().is_none() {
        return false;
    }
    up.zip(&mut rest)
        .all(|(step, (i, item))| item.matches(pii, i, step))
        && rest.next().is_none()
}

/// Parses a selector, such as `extra.'do_not_scrub.dot'.**` or
/// `$user.id && !$user.email`: paths joined with `&&`, `||` and `!` (or
/// `&`, `|` and `~`), in parentheses or not. Why not, when it is not one.
pub(super) fn parse_selector(text: &str) -> Result<Selector, String> {
    let mut parser = Parser {
        rest: text,
        depth: 0,
    };
    let selector = parser.or()?;
    parser.space();
    if !parser.rest.is_empty() {
        return Err(format!("unexpected {:?} in selector", parser.rest));
    }
    Ok(selector)
}

/// [`parse_selector`], `None` when it is not one.
pub(super) fn parse_path(text: &str) -> Option<Selector> {
    parse_selector(text).ok()
}

/// How deep parentheses may nest, far past what anyone writes, so a
/// selector cannot recurse until the stack runs out.
const MAX_NESTING: usize = 64;

struct Parser<'a> {
    rest: &'a str,
    depth: usize,
}

impl Parser<'_> {
    fn space(&mut self) {
        self.rest = self.rest.trim_start_matches(' ');
    }

    /// Takes the first of `tokens` that `rest` starts with.
    fn take(&mut self, tokens: &[&str]) -> bool {
        self.space();
        for token in tokens {
            if let Some(rest) = self.rest.strip_prefix(token) {
                self.rest = rest;
                return true;
            }
        }
        false
    }

    fn or(&mut self) -> Result<Selector, String> {
        let mut all = vec![self.and()?];
        while self.take(&["||", "|"]) {
            all.push(self.and()?);
        }
        Ok(one_or(all, Selector::Or))
    }

    fn and(&mut self) -> Result<Selector, String> {
        let mut all = vec![self.not()?];
        while self.take(&["&&", "&"]) {
            all.push(self.not()?);
        }
        Ok(one_or(all, Selector::And))
    }

    fn not(&mut self) -> Result<Selector, String> {
        if self.take(&["!", "~"]) {
            return Ok(Selector::Not(Box::new(self.group()?)));
        }
        self.group()
    }

    fn group(&mut self) -> Result<Selector, String> {
        if !self.take(&["("]) {
            return self.path();
        }
        self.depth += 1;
        if self.depth > MAX_NESTING {
            return Err("selector nested too deeply".into());
        }
        let selector = self.or()?;
        self.depth -= 1;
        if !self.take(&[")"]) {
            return Err("missing ) in selector".into());
        }
        Ok(selector)
    }

    /// Items joined by dots.
    fn path(&mut self) -> Result<Selector, String> {
        let mut items = Vec::new();
        loop {
            self.space();
            let (item, rest) = parse_item(self.rest)
                .ok_or_else(|| format!("unexpected {:?} in selector", self.rest))?;
            items.push(item);
            self.rest = rest;
            if !self.take(&["."]) {
                break;
            }
        }
        if items.iter().filter(|i| **i == Item::DeepWildcard).count() > 1 {
            return Err("deep wildcard used more than once".into());
        }
        if items == [Item::Wildcard] {
            return Err("wildcard must be part of a path".into());
        }
        Ok(Selector::Path(items))
    }
}

fn one_or(mut all: Vec<Selector>, many: fn(Vec<Selector>) -> Selector) -> Selector {
    if all.len() == 1 {
        all.remove(0)
    } else {
        many(all)
    }
}

/// One item at the start of `text`, and what follows it.
fn parse_item(text: &str) -> Option<(Item, &str)> {
    if let Some(rest) = text.strip_prefix("**") {
        return Some((Item::DeepWildcard, rest));
    }
    if let Some(rest) = text.strip_prefix('*') {
        return Some((Item::Wildcard, rest));
    }
    if let Some(rest) = text.strip_prefix('$') {
        let end = rest
            .find(|c: char| !(c.is_ascii_lowercase() || c == '_'))
            .unwrap_or(rest.len());
        let ty = Types::named(&rest[..end])?;
        return Some((Item::Type(ty), &rest[end..]));
    }
    if let Some(rest) = text.strip_prefix('\'') {
        let mut key = String::new();
        let mut chars = rest.char_indices();
        while let Some((i, c)) = chars.next() {
            if c != '\'' {
                key.push(c);
            } else if rest[i + 1..].starts_with('\'') {
                key.push('\'');
                chars.next();
            } else {
                return (!key.is_empty()).then(|| (Item::Key(key), &rest[i + 1..]));
            }
        }
        return None;
    }
    let first = text.chars().next()?;
    if first.is_ascii_digit() {
        let end = text
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len());
        return Some((Item::Index(text[..end].parse().ok()?), &text[end..]));
    }
    if first.is_ascii_alphabetic() || first == '_' {
        let end = text
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(text.len());
        return Some((Item::Key(text[..end].to_string()), &text[end..]));
    }
    None
}

/// The order Relay sorts selectors in, and so runs their rules in: the
/// order its `SelectorSpec` derives (`And`, `Or`, `Not`, `Path`, then what
/// each holds), not the order of their text.
pub(super) fn relay_order(a: &Selector, b: &Selector) -> Ordering {
    fn rank(s: &Selector) -> u8 {
        match s {
            Selector::And(_) => 0,
            Selector::Or(_) => 1,
            Selector::Not(_) => 2,
            Selector::Path(_) => 3,
            Selector::ByKey(_) => 4,
        }
    }
    fn list(a: &[Selector], b: &[Selector]) -> Ordering {
        a.iter()
            .zip(b)
            .map(|(a, b)| relay_order(a, b))
            .find(|o| o.is_ne())
            .unwrap_or_else(|| a.len().cmp(&b.len()))
    }
    match (a, b) {
        (Selector::And(a), Selector::And(b)) | (Selector::Or(a), Selector::Or(b)) => list(a, b),
        (Selector::Not(a), Selector::Not(b)) => relay_order(a, b),
        // Steps compare as Relay's do: a type, an index, a key, then the
        // wildcards, the basic types before the schema's.
        (Selector::Path(a), Selector::Path(b)) => a.cmp(b),
        _ => rank(a).cmp(&rank(b)),
    }
}
