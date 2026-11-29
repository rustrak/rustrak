//! The shape of a SQL statement, without the values that change from one
//! call to the next, so the same query run with different ids is counted as
//! one.
//!
//! Like the regex fallback of Relay's SQL scrubbing
//! (`relay-event-normalization`, `span/description/sql`), it works on tokens
//! rather than parsing: a string, a number or a bind parameter (`$1`, `?`,
//! `:name`) becomes `?`, a list of them (`IN (?, ?, ?)`, multi-row `VALUES`)
//! collapses to one, comments (Rails query log tags among them) are dropped
//! and whitespace is squeezed. Quoted identifiers and keywords are kept as
//! written, so `"posts"."status"` stays readable.

/// Statements longer than this are cut before scrubbing: a description
/// that long is an inlined bulk insert, and its head names it well enough.
const MAX_INPUT_LENGTH: usize = 8192;

/// The scrubbed form of `sql`. Two statements that differ only by their
/// values return the same string.
pub fn fingerprint(sql: &str) -> String {
    let input = truncate(sql, MAX_INPUT_LENGTH);
    let collapsed = collapse_lists(&scrub(input));
    collapsed.trim().to_string()
}

fn truncate(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Replaces values with `?`, drops comments and squeezes whitespace.
fn scrub(sql: &str) -> String {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len());
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();

        // `-- comment` to the end of the line.
        if c == '-' && next == Some('-') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            push_space(&mut out);
            continue;
        }
        // `/* comment */`, including Rails' query log tags.
        if c == '/' && next == Some('*') {
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i += 2;
            push_space(&mut out);
            continue;
        }
        // A string literal, with `''` or `\'` as an escaped quote, as Relay
        // reads it. `E'…'` and `N'…'` prefixes go with it.
        if c == '\'' {
            if matches!(out.chars().last(), Some('E' | 'e' | 'N' | 'n'))
                && !out.chars().rev().nth(1).is_some_and(is_word_char)
            {
                out.pop();
            }
            i += 1;
            while i < chars.len() {
                if chars[i] == '\'' {
                    if chars.get(i + 1) == Some(&'\'') {
                        i += 2;
                        continue;
                    }
                    break;
                }
                if chars[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            out.push('?');
            continue;
        }
        // A quoted identifier is copied as is.
        if c == '"' || c == '`' {
            out.push(c);
            i += 1;
            while i < chars.len() && chars[i] != c {
                out.push(chars[i]);
                i += 1;
            }
            if i < chars.len() {
                out.push(c);
                i += 1;
            }
            continue;
        }
        // Bind parameters: `$1`, `:name`, `@p1`. A `::` cast is kept.
        if (c == '$' || c == '@') && next.is_some_and(|n| n.is_ascii_alphanumeric()) {
            i += 1;
            while i < chars.len() && is_word_char(chars[i]) {
                i += 1;
            }
            out.push('?');
            continue;
        }
        if c == ':'
            && next.is_some_and(|n| n.is_ascii_alphabetic() || n == '_')
            && !out.ends_with(':')
            && !out.chars().last().is_some_and(is_word_char)
        {
            i += 1;
            while i < chars.len() && is_word_char(chars[i]) {
                i += 1;
            }
            out.push('?');
            continue;
        }
        // A negative number is one value: `IN (-42)` is `IN (42)`'s shape.
        // Only where a value starts, so `a - 1` and `a-1` keep their minus.
        if c == '-'
            && (next.is_some_and(|n| n.is_ascii_digit())
                || (next == Some('.') && chars.get(i + 2).is_some_and(char::is_ascii_digit)))
            && starts_value(&out)
        {
            i += 1;
            continue;
        }
        // A number standing on its own, not part of an identifier like `t1`.
        if (c.is_ascii_digit() || (c == '.' && next.is_some_and(|n| n.is_ascii_digit())))
            && !out.chars().last().is_some_and(is_word_char)
        {
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '.' || chars[i] == '_')
            {
                i += 1;
            }
            out.push('?');
            continue;
        }
        if c.is_whitespace() {
            push_space(&mut out);
            i += 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Whether what was written so far ends where a value can begin: after an
/// operator, an opening parenthesis, a comma or a keyword, rather than after
/// an operand, which would make a `-` that follows a subtraction.
fn starts_value(out: &str) -> bool {
    let before = out.trim_end();
    match before.chars().last() {
        None => true,
        Some(c) if is_word_char(c) => {
            let word = before
                .rsplit(|c: char| !is_word_char(c))
                .next()
                .unwrap_or_default();
            VALUE_KEYWORDS
                .iter()
                .any(|keyword| word.eq_ignore_ascii_case(keyword))
        }
        Some(c) => !matches!(c, ')' | ']' | '?' | '"' | '`'),
    }
}

/// The keywords a value can follow directly.
const VALUE_KEYWORDS: &[&str] = &[
    "SELECT", "WHERE", "AND", "OR", "NOT", "IN", "IS", "LIKE", "BETWEEN", "THEN", "ELSE", "WHEN",
    "VALUES", "SET", "LIMIT", "OFFSET", "RETURN", "ON",
];

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn push_space(out: &mut String) {
    if !out.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
}

/// `(?, ?, ?)` becomes `(?)`, and `(?), (?), (?)` after `VALUES` becomes
/// `(?)`, so a list's length does not make a new shape.
fn collapse_lists(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut rest = sql;
    while let Some(start) = rest.find('(') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find(')') {
            Some(end) if is_value_list(&after[..end]) => {
                out.push_str("(?)");
                rest = &after[end + 1..];
                // Further rows of a multi-row VALUES.
                loop {
                    let trimmed = rest.trim_start();
                    let Some(next) = trimmed.strip_prefix(',') else {
                        break;
                    };
                    let next = next.trim_start();
                    let Some(inner) = next.strip_prefix('(') else {
                        break;
                    };
                    match inner.find(')') {
                        Some(end) if is_value_list(&inner[..end]) => rest = &inner[end + 1..],
                        _ => break,
                    }
                }
            }
            _ => {
                out.push('(');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Whether a parenthesised list holds only placeholders.
fn is_value_list(inner: &str) -> bool {
    let mut seen = false;
    for item in inner.split(',') {
        if item.trim() != "?" {
            return false;
        }
        seen = true;
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::fingerprint;

    #[test]
    fn values_of_the_same_query_share_a_fingerprint() {
        let a = fingerprint(r#"SELECT "posts".* FROM "posts" WHERE "posts"."id" = 42 LIMIT 1"#);
        let b = fingerprint(r#"SELECT "posts".* FROM "posts" WHERE "posts"."id" = 7 LIMIT 1"#);
        assert_eq!(a, b);
        assert_eq!(
            a,
            r#"SELECT "posts".* FROM "posts" WHERE "posts"."id" = ? LIMIT ?"#
        );
    }

    #[test]
    fn string_literals_and_escaped_quotes_become_one_placeholder() {
        assert_eq!(
            fingerprint("SELECT * FROM authors WHERE name = 'O''Brien' AND status = 'active'"),
            "SELECT * FROM authors WHERE name = ? AND status = ?"
        );
        assert_eq!(fingerprint("SELECT E'a\\'b'"), "SELECT ?");
    }

    #[test]
    fn bind_parameters_become_placeholders_and_casts_survive() {
        assert_eq!(
            fingerprint("SELECT * FROM t WHERE a = $1 AND b = :name AND c = @p1 AND d = $2::text"),
            "SELECT * FROM t WHERE a = ? AND b = ? AND c = ? AND d = ?::text"
        );
    }

    #[test]
    fn identifiers_with_digits_are_kept() {
        assert_eq!(
            fingerprint("SELECT t1.col2 FROM t1 JOIN s3_files ON t1.id = s3_files.t1_id"),
            "SELECT t1.col2 FROM t1 JOIN s3_files ON t1.id = s3_files.t1_id"
        );
    }

    #[test]
    fn lists_of_any_length_collapse() {
        assert_eq!(
            fingerprint("SELECT * FROM blobs WHERE id IN (1, 2, 3, 4)"),
            fingerprint("SELECT * FROM blobs WHERE id IN (9)")
        );
        assert_eq!(
            fingerprint("INSERT INTO t (a, b) VALUES (1, 'x'), (2, 'y'), (3, 'z')"),
            "INSERT INTO t (a, b) VALUES (?)"
        );
    }

    #[test]
    fn a_negative_value_has_the_shape_of_a_positive_one() {
        let shape = r#"SELECT "key" FROM "cache_entries" WHERE "key_hash" IN (?)"#;
        for sql in [
            r#"SELECT "key" FROM "cache_entries" WHERE "key_hash" IN (-5550123412341234123)"#,
            r#"SELECT "key" FROM "cache_entries" WHERE "key_hash" IN (1234567890123456789)"#,
            r#"SELECT "key" FROM "cache_entries" WHERE "key_hash" IN (-1, 2, -3)"#,
        ] {
            assert_eq!(fingerprint(sql), shape);
        }
        assert_eq!(
            fingerprint("UPDATE t SET a = -0.5 WHERE c BETWEEN -3 AND -.5"),
            "UPDATE t SET a = ? WHERE c BETWEEN ? AND ?"
        );
        assert_eq!(
            fingerprint("INSERT INTO t (a, b) VALUES (-1, 'x')"),
            "INSERT INTO t (a, b) VALUES (?)"
        );
    }

    #[test]
    fn a_subtraction_keeps_its_minus() {
        assert_eq!(
            fingerprint("SELECT a - 1, a-1, (b) - 2, t1.x -3 FROM t"),
            "SELECT a - ?, a-?, (b) - ?, t1.x -? FROM t"
        );
        assert_eq!(
            fingerprint("SELECT 1 -- a comment\nFROM t"),
            "SELECT ? FROM t"
        );
    }

    #[test]
    fn comments_and_whitespace_do_not_count() {
        assert_eq!(
            fingerprint(
                "SELECT 1 AS one  FROM \"events\"\n  -- trailing\n /*application='Shop',action='index'*/"
            ),
            "SELECT ? AS one FROM \"events\""
        );
    }

    #[test]
    fn non_ascii_input_and_long_statements_do_not_panic() {
        assert_eq!(fingerprint("SELECT 'Zürich, café'"), "SELECT ?");
        let long = format!("SELECT '{}'", "é".repeat(10_000));
        assert!(fingerprint(&long).starts_with("SELECT ?"));
    }
}
