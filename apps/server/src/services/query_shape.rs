//! A database span's query reduced to its shape: values, comments, layout
//! and keyword case taken out, so the same query run with other values
//! groups as one, as Sentry's Queries module groups them (`span.group`).

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};

use regex::{Captures, Regex};
use sha2::{Digest, Sha256};

use crate::db::{Db, DbPool};
use crate::digest::processors::span::SpanRow;
use crate::error::AppResult;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

/// Comments, quoted values and quoted names, read in one pass so that a
/// quote inside a comment, or `--` inside a string or a name, is never taken
/// for the other. A string may end the text unclosed: SDKs cut long queries.
/// `STRINGS` is where each dialect's strings go.
const LEXICAL: &str = concat!(
    r"(?P<comment>(?s:/\*.*?\*/)|--[^\n]*)",
    r#"|(?P<value>(?i:\{(?:ts|t|d)\s+'[^']*'\})|STRINGS)"#,
    // A quoted name, read whole so that `--` inside it is not a comment.
    r#"|(?P<name>"(?:[^"]|"")*"|`(?:[^`]|``)*`)"#,
);

/// Everywhere but MySQL a double quote names something. A backslash escapes
/// what follows it in any string, unless the dialect is known to say
/// otherwise.
static LEXICAL_ANSI: LazyLock<Regex> =
    LazyLock::new(|| re(&LEXICAL.replace("STRINGS", r"N?'(?:[^'\\]|\\.|'')*(?:'|$)")));

/// PostgreSQL escapes with a backslash only in an escape string, `E'...'`.
static LEXICAL_POSTGRES: LazyLock<Regex> = LazyLock::new(|| {
    re(&LEXICAL.replace(
        "STRINGS",
        r"\b[Ee]'(?:[^'\\]|\\.|'')*(?:'|$)|N?'(?:[^']|'')*(?:'|$)",
    ))
});

/// In MySQL `#` also starts a comment, a double quote is a string, and a
/// backslash escapes in any string.
static LEXICAL_MYSQL: LazyLock<Regex> = LazyLock::new(|| {
    re(&LEXICAL
        .replace(r"|--[^\n]*)", r"|--[^\n]*|#[^\n]*)")
        .replace(
            "STRINGS",
            r#""(?:[^"\\]|\\.|"")*(?:"|$)|N?'(?:[^'\\]|\\.|'')*(?:'|$)"#,
        ))
});

/// A savepoint's name, which an ORM makes up for each one.
static SAVEPOINT: LazyLock<Regex> = LazyLock::new(|| re(r#"(?i)\b(SAVEPOINT)\s+[`"]?\w+[`"]?"#));

/// A Postgres cast, `::uuid` or `::text[]`, which `:name` would otherwise take.
static CASTS: LazyLock<Regex> = LazyLock::new(|| re(r"::\w+(?:\[\])?"));

/// The values left once strings are gone, the longest forms first: UUIDs,
/// hex, placeholders, booleans and numbers.
static VALUES: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?i)\b[0-9a-f]{8}[-_]?[0-9a-f]{4}[-_]?[0-9a-f]{4}[-_]?[0-9a-f]{4}[-_]?[0-9a-f]{12}\b",
        r"|\b0x[0-9a-f]+\b",
        r"|\$\d+|%\(\w+\)s|%s|\?|:\w+",
        r"|\b(?:true|false)\b",
        r"|\b\d+(?:\.\d+)?(?:e[+-]?\d+)?\b",
    ))
});

/// A minus sign before a value, not after a name or a closing parenthesis
/// (`a - 1` subtracts).
static NEGATIVE: LazyLock<Regex> = LazyLock::new(|| re(r"(^|[^\w)\s]|[^\w)]\s)-\s*%s"));

/// A quoted name: `"users"` or `` `users` ``.
static QUOTED_NAME: LazyLock<Regex> = LazyLock::new(|| re(r#"[`"](\w+)[`"]"#));

/// `orders.*`, read as `*`.
static QUALIFIED_WILDCARD: LazyLock<Regex> = LazyLock::new(|| re(r"\b(?:\w+\.)+\*"));

/// A qualified name, `schema.table.column`, read as its last part.
static QUALIFIED_NAME: LazyLock<Regex> = LazyLock::new(|| re(r"\b(?:\w+\.)+(\w+)\b"));

static SPACES: LazyLock<Regex> = LazyLock::new(|| re(r"\s+"));

/// An operator, with or without spaces around it: `id=1` reads as `id = 1`.
static OPERATORS: LazyLock<Regex> = LazyLock::new(|| re(r"\s*(->>|->|=>|<=|>=|<>|!=|=|<|>)\s*"));

/// A comma, with or without spaces around it.
static COMMAS: LazyLock<Regex> = LazyLock::new(|| re(r"\s*,\s*"));
static SPACE_IN_PARENS: LazyLock<Regex> = LazyLock::new(|| re(r"\(\s+|\s+\)"));

/// The keywords whose case varies between apps and ORMs.
static KEYWORDS: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?i)\b(?:select|from|where|and|or|not|in|is|null|like|ilike|between|exists",
        r"|insert|into|values|update|set|delete|join|inner|left|right|full|outer|cross",
        r"|on|using|as|distinct|order|group|by|having|limit|offset|union|all|returning",
        r"|with|case|when|then|else|end|asc|desc|begin|commit|rollback|savepoint",
        r"|release|to|for|conflict|do|nothing)\b",
    ))
});

/// `(%s, %s)`, or several of them in a row as `VALUES` writes them.
static VALUE_LISTS: LazyLock<Regex> =
    LazyLock::new(|| re(r"\(%s(?:\s*,\s*%s)*\)(?:\s*,\s*\(%s(?:\s*,\s*%s)*\))*"));

/// `SET a = %s, b = %s`, two or more columns set to plain values up to
/// the end of the list: which ones an update writes varies with the call.
static UPDATED_COLUMNS: LazyLock<Regex> =
    LazyLock::new(|| re(r"\bSET \w+ ?= ?%s(?: ?, ?\w+ ?= ?%s)+( WHERE\b| RETURNING\b|$)"));

/// A cursor's name, which Django makes up for each one.
static CURSOR_NAME: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\b(DECLARE|CLOSE|FETCH\b[^;]*?\bFROM) \w+"));

/// A run of two or more plain columns in a select list, between `SELECT`
/// or a comma and a comma or `FROM`.
static SELECTED_COLUMNS: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(\bSELECT (?:DISTINCT )?|, ?)\w+(?: AS \w+)?(?: ?, ?\w+(?: AS \w+)?)+( ?,| FROM\b)")
});

/// `INSERT INTO t (a, b)`: the columns written.
static INSERTED_COLUMNS: LazyLock<Regex> =
    LazyLock::new(|| re(r"\b(INSERT INTO \w+ ?)\(\w+(?: ?, ?\w+)*\)"));

/// PostgreSQL's dollar-quoted strings, `$$...$$` and `$tag$...$tag$`, as
/// `%s`, before anything inside them is read as a quote or a comment. One
/// left open runs to the end: SDKs cut long queries. `$1` is a placeholder,
/// not a tag, and `$$` inside a string, a quoted name or a comment is text.
fn dollar_quoted(query: &str, backslashes: bool) -> Cow<'_, str> {
    if !query.contains("$") {
        return Cow::Borrowed(query);
    }
    let bytes = query.as_bytes();
    let mut out = String::with_capacity(query.len());
    // `copied` is where the text not yet in `out` starts.
    let (mut at, mut copied) = (0, 0);
    while at < bytes.len() {
        // The end of a token that holds no dollar quote, if one starts here.
        let skip_to = |end: Option<usize>| end.unwrap_or(bytes.len());
        let rest = &query[at..];
        at = match bytes[at] {
            b'\'' => skip_to(closing_quote(query, at, backslashes)),
            // A name, `$` included: `foo$$bar$$` is one.
            _ if rest.starts_with(|c: char| c.is_alphabetic() || c == '_') => {
                at + rest
                    .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                    .unwrap_or(rest.len())
            }
            b'"' => skip_to(rest[1..].find('"').map(|e| at + e + 2)),
            b'-' if rest.starts_with("--") => skip_to(rest.find('\n').map(|e| at + e)),
            b'/' if rest.starts_with("/*") => skip_to(rest.find("*/").map(|e| at + e + 2)),
            b'$' => match dollar_delimiter(query, at) {
                Some(delimiter) => {
                    out.push_str(&query[copied..at]);
                    out.push_str("%s");
                    let body = at + delimiter.len();
                    let end = query[body..]
                        .find(delimiter)
                        .map_or(bytes.len(), |e| body + e + delimiter.len());
                    copied = end;
                    end
                }
                None => at + 1,
            },
            _ => at + rest.chars().next().map_or(1, char::len_utf8),
        };
    }
    if copied == 0 {
        return Cow::Borrowed(query);
    }
    out.push_str(&query[copied..]);
    Cow::Owned(out)
}

/// Where the string opened by the quote at `at` ends, past its closing
/// quote: `''` escapes a quote, and a backslash what follows it when
/// `backslashes` says so or in an escape string, `E'...'`.
fn closing_quote(query: &str, at: usize, backslashes: bool) -> Option<usize> {
    let bytes = query.as_bytes();
    let before = &query[..at];
    let escapes = backslashes
        || (before.ends_with(['E', 'e'])
            && !before[..before.len() - 1].ends_with(|c: char| c.is_alphanumeric() || c == '_'));
    let mut i = at + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if escapes => i += 2,
            b'\'' if bytes.get(i + 1) == Some(&b'\'') => i += 2,
            b'\'' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// The dollar quote's delimiter, `$$` or `$tag$`, that opens at `at`, if one
/// does: not `$1`, and not a `$` inside a name.
fn dollar_delimiter(query: &str, at: usize) -> Option<&str> {
    if query[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
        return None;
    }
    let after = &query[at + 1..];
    let tag_len = after
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(after.len());
    let opens =
        after[tag_len..].starts_with('$') && !after.starts_with(|c: char| c.is_ascii_digit());
    opens.then(|| &query[at..at + tag_len + 2])
}

/// The query's shape, `None` for an empty one. `db_system` is the span's
/// `db.system`: MySQL quotes and comments differently.
pub fn shape(query: &str, db_system: Option<&str>) -> Option<String> {
    let (lexical, query) = match db_system {
        Some("mysql") => (&LEXICAL_MYSQL, Cow::Borrowed(query)),
        Some("postgresql") => (&LEXICAL_POSTGRES, dollar_quoted(query, false)),
        _ => (&LEXICAL_ANSI, dollar_quoted(query, true)),
    };
    let query = lexical.replace_all(&query, |c: &Captures| {
        if c.name("comment").is_some() {
            " ".to_string()
        } else if c.name("name").is_some() {
            c[0].to_string()
        } else {
            "%s".to_string()
        }
    });
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    let query = SAVEPOINT.replace_all(query, "$1 %s");
    let query = CASTS.replace_all(&query, "");
    let query = VALUES.replace_all(&query, "%s");
    let query = NEGATIVE.replace_all(&query, "$1%s");
    let query = QUOTED_NAME.replace_all(&query, "$1");
    let query = QUALIFIED_WILDCARD.replace_all(&query, "*");
    let query = QUALIFIED_NAME.replace_all(&query, "$1");
    let query = SPACES.replace_all(&query, " ");
    let query = SPACE_IN_PARENS.replace_all(&query, |c: &Captures| c[0].trim().to_string());
    let query = OPERATORS.replace_all(&query, " $1 ");
    let query = COMMAS.replace_all(&query, ", ");
    let query = KEYWORDS.replace_all(&query, |c: &Captures| c[0].to_uppercase());
    let query = VALUE_LISTS.replace_all(&query, "(%s)");
    let query = CURSOR_NAME.replace_all(&query, "$1 %s");
    let query = UPDATED_COLUMNS.replace_all(&query, "SET ..$1");
    let query = INSERTED_COLUMNS.replace_all(&query, "$1(..)");
    let query = SELECTED_COLUMNS.replace_all(&query, "$1..$2");
    Some(query.trim().trim_end_matches(';').trim_end().to_string())
}

/// A span's query shape when it is a database query Sentry's Queries
/// module would list: an op of `db` or `db.*`, and neither a key-value or
/// document store, whose commands are not SQL, nor the `db.transaction`
/// op SDKs use for a transaction-control wrapper rather than a query.
pub fn of_span(
    op: Option<&str>,
    description: Option<&str>,
    db_system: Option<&str>,
) -> Option<String> {
    let op = op?;
    if !(op == "db" || op.starts_with("db.")) || op == "db.transaction" {
        return None;
    }
    let not_sql = ["redis", "mongodb", "memcached", "elasticsearch", "dynamodb"];
    if not_sql
        .iter()
        .any(|s| db_system == Some(*s) || op.contains(s))
    {
        return None;
    }
    shape(description?, db_system)
}

/// The number a shape is grouped and looked up by: the first 8 bytes of
/// its SHA-256.
pub fn group_of(shape: &str) -> i64 {
    let digest = Sha256::digest(shape.as_bytes());
    i64::from_be_bytes(digest[..8].try_into().unwrap_or_default())
}

type ConnectOptions = <<Db as sqlx::Database>::Connection as sqlx::Connection>::Options;

/// The groups each database already stores, so a shape is written once and
/// not on every transaction that runs it: that write sits on the ingest
/// path, under SQLite's write turn. A database is its pool, as in
/// `services::span_description`. A project's shapes go only with the
/// project, so a group known here stays stored.
static KNOWN: LazyLock<Mutex<Vec<Known>>> = LazyLock::new(Default::default);

/// One database's stored groups, by project.
type Known = (Weak<ConnectOptions>, HashSet<(i32, i64)>);

/// Shapes per INSERT, so a transaction of thousands of new ones stays under
/// the bind limits.
const SHAPES_PER_INSERT: usize = 1000;

/// Groups remembered per database before the memory starts over.
const MAX_KNOWN: usize = 100_000;

fn known_of<'a>(all: &'a mut Vec<Known>, pool: &DbPool) -> &'a mut HashSet<(i32, i64)> {
    let options = Arc::downgrade(&pool.connect_options());
    all.retain(|(weak, _)| weak.strong_count() > 0);
    let at = match all.iter().position(|(weak, _)| weak.ptr_eq(&options)) {
        Some(at) => at,
        None => {
            all.push((options, HashSet::new()));
            all.len() - 1
        }
    };
    &mut all[at].1
}

/// Keeps the text of every shape `rows` carry, once per project: a span
/// stores only its group. Shapes this process already stored are skipped.
pub(crate) async fn remember(pool: &DbPool, project_id: i32, rows: &[SpanRow]) -> AppResult<()> {
    let mut shapes: Vec<(i64, &str)> = rows
        .iter()
        .filter_map(|row| row.query_shape.as_deref())
        .map(|shape| (group_of(shape), shape))
        .collect();
    shapes.sort_unstable();
    shapes.dedup_by_key(|(group, _)| *group);
    {
        let mut all = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
        let known = known_of(&mut all, pool);
        shapes.retain(|(group, _)| !known.contains(&(project_id, *group)));
    }
    if shapes.is_empty() {
        return Ok(());
    }
    let groups: Vec<i64> = shapes.iter().map(|(group, _)| *group).collect();
    // Three binds a shape: well under SQLite's 32,766 per statement.
    for chunk in shapes.chunks(SHAPES_PER_INSERT) {
        let mut query =
            sqlx::QueryBuilder::new("INSERT INTO query_shapes (project_id, query_group, shape) ");
        query.push_values(chunk, |mut row, (group, shape)| {
            row.push_bind(project_id)
                .push_bind(*group)
                .push_bind(*shape);
        });
        query.push(" ON CONFLICT (project_id, query_group) DO NOTHING");
        query.build().persistent(false).execute(pool).await?;
    }

    let mut all = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let known = known_of(&mut all, pool);
    if known.len() > MAX_KNOWN {
        known.clear();
    }
    known.extend(groups.into_iter().map(|group| (project_id, group)));
    Ok(())
}
