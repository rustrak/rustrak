//! Search strings read as Sentry's search grammar reads them.

/// Splits a search on whitespace, keeping a double-quoted value whole, as
/// Sentry's search grammar reads `environment:"Acme Corp"`.
///
/// As in that grammar (`quoted_value`, `free_text_unquoted` in
/// `api/event_search.py`), a quote starts a value only where a term or a
/// filter value begins, and only when it is closed; `\"` does not close it.
/// Any other quote is a literal character, so a stray one in error text
/// cannot swallow the filters after it.
pub(crate) fn search_tokens(query: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start = None;
    let mut chars = query.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c.is_whitespace() {
            if let Some(s) = start.take() {
                tokens.push(&query[s..i]);
            }
            continue;
        }
        let token_start = *start.get_or_insert(i);
        let opens_value = token_start == i || query[..i].ends_with(':');
        if c == '"'
            && opens_value
            && let Some(close) = closing_quote(&query[i + 1..]).map(|end| i + 1 + end)
        {
            while chars.next_if(|&(j, _)| j <= close).is_some() {}
        }
    }
    if let Some(s) = start {
        tokens.push(&query[s..]);
    }
    tokens
}

/// Byte offset of the quote that closes a quoted value, skipping `\"`.
fn closing_quote(rest: &str) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in rest.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return Some(i),
            _ => {}
        }
    }
    None
}

/// What an attribute filter asks of its attribute's value.
#[derive(Debug, PartialEq)]
pub(crate) enum AttributeMatch {
    /// Holds one of these, read as text whatever its type (`12345`,
    /// `true`).
    AnyOf(Vec<String>),
    /// A number attribute compared with `>`, `>=`, `<` or `<=`.
    Compare(&'static str, f64),
}

/// A key the attribute filters take: `[A-Za-z0-9_.-]`, never a quote.
pub(crate) fn is_attribute_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// A `key:value` token as filters on an attribute, as Sentry's search reads
/// them: `key:>10` (and `>=`, `<`, `<=`) compares a number, `key:10..20`
/// is a range with either end open, and anything else, or anything quoted,
/// is equality with one of its comma-separated values: `key:a,b` as the
/// query bar writes several picks, `key:[a,b]` as Sentry does. `None` for
/// free text: a key outside [`is_attribute_key`] or nothing after the colon
/// (`error:` opening a stack trace is prose).
pub(crate) fn attribute_filter(token: &str) -> Option<(&str, Vec<AttributeMatch>)> {
    let (key, value) = token.split_once(':')?;
    if !is_attribute_key(key) || value.is_empty() {
        return None;
    }
    let values = match value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
        Some(quoted) => quoted.replace("\\\"", "\"").replace("\\\\", "\\"),
        None => {
            if let Some(matches) = number_matches(value) {
                return Some((key, matches));
            }
            let list = value.strip_prefix('[').and_then(|v| v.strip_suffix(']'));
            list.unwrap_or(value).to_string()
        }
    };
    // A comma inside a value splits it, as it does in the query bar, which
    // writes several picks the same way.
    let values: Vec<String> = values
        .split(',')
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .collect();
    (!values.is_empty()).then(|| (key, vec![AttributeMatch::AnyOf(values)]))
}

/// `value` as number comparisons, or `None` when it is not one.
fn number_matches(value: &str) -> Option<Vec<AttributeMatch>> {
    let number = |s: &str| s.parse::<f64>().ok().filter(|n| n.is_finite());
    for op in [">=", "<=", ">", "<"] {
        if let Some(rest) = value.strip_prefix(op) {
            return Some(vec![AttributeMatch::Compare(op, number(rest)?)]);
        }
    }
    let (min, max) = value.split_once("..")?;
    let mut matches = Vec::new();
    if !min.is_empty() {
        matches.push(AttributeMatch::Compare(">=", number(min)?));
    }
    if !max.is_empty() {
        matches.push(AttributeMatch::Compare("<=", number(max)?));
    }
    (!matches.is_empty()).then_some(matches)
}
