//! N+1 queries: the same database query run once per record of a loop,
//! found among one transaction's spans.
//!
//! Two passes, Sentry's two detectors for its "N+1 Query" issue type
//! (`issue_detection/detectors/n_plus_one_db_span_detector.py` and
//! `mn_plus_one_db_span_detector.py`), both over the spans in the order
//! Sentry walks them (depth first, siblings by start time):
//!
//! - **Repeats**: after a "source" query, the same query shape run
//!   [`NPlusOneConfig::min_repeats`] times in a row by the same parent span.
//! - **Cycles**: a run of up to [`MAX_CYCLE_LENGTH`] spans with at least one
//!   query, repeated [`NPlusOneConfig::min_cycle_repeats`] times in a row:
//!   the loop that loads an attachment, its blob and its variant per record.
//!
//! Either is reported only when the repeated spans took
//! [`NPlusOneConfig::min_duration_ms`] or more. Two queries are the same
//! when their shapes are ([`query_shape`], what `spans.query_group` stores),
//! so values written inline (`"id" = 42`) do not make a new query.
//!
//! An N+1 is grouped as Sentry groups it ([`Problem::fingerprint`]): by the
//! op and hash of the span the queries run under and the hashes of the
//! queries, not by the transaction's name. A span's hash is the group of
//! its shape, or of its description when it is not a query; the
//! transaction's own span hashes its name, as in Sentry
//! (`get_transaction_span_group`), so queries run straight under it still
//! group per transaction.
//!
//! Where it departs from Sentry:
//!
//! - Sentry compares query hashes, and the repeats pass the descriptions
//!   too, so there a value written inline makes a new query.
//! - A cycle is fingerprinted by the smallest shape among its queries, where
//!   Sentry takes the first query it caught: the same loop caught one record
//!   later is the same issue.
//! - A cycle whose only common parent is the transaction itself is reported
//!   (Sentry looks the parent up among the child spans and never finds the
//!   root, which leaves background jobs out).
//! - A cycle's count is the number of records it ran for.
//! - The span that breaks a cycle may start the next one, and the spans a
//!   cycle reported do not: Sentry misses a loop that starts at the break,
//!   and can report the same spans in two cycles.
//! - A cycle's parent is looked for among all the ancestors of each span,
//!   so a loop entered one level down still has one.
//! - A cycle around a plain N+1 the repeats pass found is not reported
//!   again: its spans count once. Sentry's two detectors each report it.
//! - Cached queries are skipped by both passes, not only the first.
//! - Two `cache.*` spans are the same step of a loop only when their keys
//!   have the same shape (`cache.key`, ids and versions written `?`), where
//!   Sentry compares their op alone: a page reading three different cache
//!   entries, each served by the same query, is not a loop run three times.
//! - Sentry's rule that a cycle never starts at a Prisma `serialize` span is
//!   not applied.
//! - Sentry's extra rules for MongoDB spans, which read the description
//!   Relay rewrites (`sentry_tags`), are not applied: a command of a store
//!   that is not SQL is compared by its description as the SDK sent it.
//! - A connection span is never the query before a run of repeats.
//! - A loop whose only database spans are `db.cursor` is not reported.
//! - Redis commands do not count toward a loop's share of query time.
//!
//! The cost is linear in the number of spans: each is shaped once,
//! and the cycle search compares integer keys within a window of
//! [`MAX_CYCLE_LENGTH`].

use crate::config::NPlusOneConfig;
use crate::services::query_shape;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};

/// The longest cycle of spans the cycle pass looks for (Sentry's
/// `max_sequence_length`).
pub const MAX_CYCLE_LENGTH: usize = 8;

/// How far up a cycle's spans the common parent is searched for (Sentry's
/// `max_allowable_depth`, fixed so the search stays linear).
const MAX_PARENT_DEPTH: usize = 3;

/// The smallest share of a cycle's time its queries must take (Sentry's
/// `min_percentage_of_db_spans`).
const MIN_QUERY_SHARE: f64 = 0.05;

/// Descriptions SDKs give a connection, not a query, under a `db` op
/// (Sentry's `_DB_CONNECTION_SPAN_DESCRIPTIONS`).
const CONNECTION_DESCRIPTIONS: [&str; 4] = [
    "connect",
    "pg.connect",
    "pg-pool.connect",
    "prisma:engine:connection",
];

/// What the passes read of a span.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub span_id: String,
    pub parent_span_id: Option<String>,
    pub op: String,
    /// What makes two queries or two `default` spans the same, and names a
    /// parent. A cache span is told apart by its op and [`Span::cache_key`],
    /// every other span by its op.
    pub description: Option<String>,
    /// The shapes of the keys a `cache.*` span read or wrote (`cache.key` in
    /// its data) as a JSON list: ids, UUIDs and versions written `?`.
    pub cache_key: Option<String>,
    /// Seconds since the epoch.
    pub start: f64,
    pub end: f64,
    /// Served from a query cache (`cached` in its data or tags).
    pub cached: bool,
    /// A Redis command, which Sentry never counts as a query.
    pub redis: bool,
    /// `db.system` in its data, as [`query_shape::of_span`] reads it.
    pub db_system: Option<String>,
}

/// One transaction's spans and its root, the trace context.
#[derive(Debug, Clone, PartialEq)]
pub struct Trace {
    pub root_span_id: Option<String>,
    pub root_op: String,
    pub root_description: String,
    pub spans: Vec<Span>,
}

impl Trace {
    /// The spans of a transaction payload, `contexts.trace` being its root.
    /// `None` when fewer than two of them are queries: no pass can find
    /// anything there, and most transactions stop at this count.
    pub fn from_transaction(transaction: &Value, spans: &[Value]) -> Option<Self> {
        let queries = spans.iter().filter(|s| is_query_op(op_of(s))).count();
        if queries < 2 {
            return None;
        }
        let root = transaction.pointer("/contexts/trace");
        let text = |value: Option<&Value>, key: &str| {
            value
                .and_then(|v| v.get(key))
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        Some(Self {
            root_span_id: text(root, "span_id"),
            root_op: text(root, "op").unwrap_or_default(),
            root_description: text(Some(transaction), "transaction").unwrap_or_default(),
            spans: spans.iter().filter_map(Span::from_value).collect(),
        })
    }
}

impl Span {
    /// The span, or `None` without a `span_id` (nothing could point at it).
    fn from_value(span: &Value) -> Option<Self> {
        let span_id = span.get("span_id")?.as_str()?.to_string();
        let op = op_of(span).to_string();
        let at = |key: &str| {
            span.get(key)
                .and_then(crate::protocol::timestamp_from_value)
                .map(|t| t.timestamp_micros() as f64 / 1_000_000.0)
        };
        let end = at("timestamp");
        // Without a start the span is placed at its end and takes no time.
        let start = at("start_timestamp").or(end).unwrap_or(0.0);
        let attribute = |key: &str| {
            ["data", "tags"]
                .iter()
                .filter_map(|bag| span.get(bag)?.get(key))
                .next()
        };
        let cached = attribute("cached").is_some_and(|value| match value {
            Value::Bool(b) => *b,
            Value::String(s) => s.eq_ignore_ascii_case("true"),
            Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
            _ => false,
        });
        let redis = op.starts_with("db.redis")
            || ["db.system", "db.system.name"].into_iter().any(|key| {
                attribute(key)
                    .and_then(Value::as_str)
                    .is_some_and(|system| system.eq_ignore_ascii_case("redis"))
            });
        let cache_key = op
            .starts_with("cache")
            .then(|| attribute("cache.key").and_then(cache_key_shape))
            .flatten();
        Some(Self {
            span_id,
            parent_span_id: span
                .get("parent_span_id")
                .and_then(Value::as_str)
                .map(str::to_string),
            description: span
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string),
            start,
            // A span that ends before it starts takes no time either.
            end: end.unwrap_or(start).max(start),
            op,
            cached,
            redis,
            cache_key,
            // As the span processor reads it, so a shape here is the one
            // stored: `db.system` is the older name of `db.system.name`.
            db_system: span
                .get("data")
                .and_then(|d| d.get("db.system").or_else(|| d.get("db.system.name")))
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }
}

/// The keys of a cache span, a string or a list of them, each with the
/// values that change from one record to the next written `?`: a UUID, and
/// any word holding a digit (an id, a version, a digest). The same shape
/// repeated, as a multi-key read of several records gives, counts once,
/// wherever it comes in the list. Written as a JSON list, so a key holding
/// a comma is not read as two.
fn cache_key_shape(keys: &Value) -> Option<String> {
    let keys: Vec<&str> = match keys {
        Value::String(key) => vec![key.as_str()],
        Value::Array(keys) => keys.iter().filter_map(Value::as_str).collect(),
        _ => return None,
    };
    let mut shapes: Vec<String> = keys.into_iter().map(key_shape).collect();
    shapes.sort_unstable();
    shapes.dedup();
    shapes
        .iter()
        .any(|shape| !shape.is_empty())
        .then(|| Value::from(shapes).to_string())
}

fn key_shape(key: &str) -> String {
    let mut shape = String::with_capacity(key.len());
    let mut word = String::new();
    let end_word = |word: &mut String, shape: &mut String| {
        if word.chars().any(|c| c.is_ascii_digit()) {
            shape.push('?');
        } else {
            shape.push_str(word);
        }
        word.clear();
    };
    let mut rest = key;
    while let Some(c) = rest.chars().next() {
        if word.is_empty() && is_uuid_at(rest) {
            shape.push('?');
            rest = &rest[UUID_LENGTH..];
            continue;
        }
        if c.is_alphanumeric() {
            word.push(c);
        } else {
            end_word(&mut word, &mut shape);
            shape.push(c);
        }
        rest = &rest[c.len_utf8()..];
    }
    end_word(&mut word, &mut shape);
    shape
}

const UUID_LENGTH: usize = 36;

/// Whether `text` starts with a whole UUID, hex in 8-4-4-4-12 groups.
fn is_uuid_at(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() < UUID_LENGTH
        || bytes
            .get(UUID_LENGTH)
            .is_some_and(u8::is_ascii_alphanumeric)
    {
        return false;
    }
    bytes[..UUID_LENGTH]
        .iter()
        .enumerate()
        .all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn op_of(span: &Value) -> &str {
    span.get("op").and_then(Value::as_str).unwrap_or("")
}

/// A `db` op that is not a connection or a cursor (Sentry's `_is_db_span`).
fn is_query_op(op: &str) -> bool {
    op.starts_with("db") && !op.starts_with("db.connection") && !op.starts_with("db.cursor")
}

/// One N+1 found in a transaction. A query repeated in several places of
/// the same transaction is one problem: its spans and times add up.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "openapi", schema(as = NPlusOneQuery))]
pub struct Problem {
    /// The repeated query's shape. A cycle's is the smallest shape among its
    /// queries, so a loop is named the same whichever record it was caught at.
    pub query: String,
    /// The repeated query's op, `db.sql.active_record` say.
    pub op: String,
    /// Every query shape of the loop, in order: one for a plain N+1.
    pub pattern: Vec<String>,
    /// What the N+1 is grouped by, whatever transaction it was found in:
    /// the parent span's op and hash and the hashes of the queries.
    #[serde(skip)]
    pub fingerprint: String,
    /// The span the queries run under.
    pub parent_span_id: String,
    /// That span as Sentry shows it, `op - description`.
    pub parent_span: String,
    /// The query that came before the repeats (a plain N+1), or the loop's
    /// queries (a cycle), as Sentry's `cause_span_ids`.
    pub cause_span_ids: Vec<String>,
    /// The repeated spans.
    pub offender_span_ids: Vec<String>,
    /// How many times the query (or the loop) ran.
    pub repeats: usize,
    /// Time taken by the repeated spans, overlaps within a run counted once
    /// and the runs of one query added up, to the tenth of a millisecond.
    pub duration_ms: f64,
}

/// The N+1 queries of `trace`, at most one per fingerprint, the slowest
/// first.
pub fn detect(trace: &Trace, config: &NPlusOneConfig) -> Vec<Problem> {
    let walk = Walk::new(trace);
    let mut found = repeats(&walk, config);
    // A loop around a plain N+1 is that N+1 again: its spans count once.
    let reported: HashSet<&String> = found.iter().flat_map(|p| &p.offender_span_ids).collect();
    let loops: Vec<Problem> = cycles(&walk, config)
        .into_iter()
        .filter(|c| !c.offender_span_ids.iter().any(|id| reported.contains(id)))
        .collect();
    found.extend(loops);

    // One per fingerprint: the same loop met twice under the same kind of
    // parent is one N+1, described by its slowest run.
    let mut merged: Vec<Problem> = Vec::new();
    let mut slowest: Vec<f64> = Vec::new();
    for mut problem in found {
        match merged
            .iter()
            .position(|p| p.fingerprint == problem.fingerprint)
        {
            Some(i) => {
                let existing = &mut merged[i];
                if problem.duration_ms > slowest[i] {
                    slowest[i] = problem.duration_ms;
                    std::mem::swap(existing, &mut problem);
                }
                existing.repeats += problem.repeats;
                existing.duration_ms += problem.duration_ms;
                existing.offender_span_ids.extend(problem.offender_span_ids);
                existing.cause_span_ids.extend(problem.cause_span_ids);
            }
            None => {
                slowest.push(problem.duration_ms);
                merged.push(problem);
            }
        }
    }
    // Spans are timed to the microsecond, in float seconds.
    for problem in &mut merged {
        problem.duration_ms = (problem.duration_ms * 10.0).round() / 10.0;
    }
    merged.sort_by(|a, b| b.duration_ms.total_cmp(&a.duration_ms));
    merged
}

/// A span in walk order, with what the passes compare precomputed.
struct Step<'a> {
    span: &'a Span,
    /// A query that counts toward an N+1: not cached, not Redis.
    query: bool,
    /// The interned (op, shape-or-description) key two equivalent spans
    /// share; `None` for a span that can be equivalent to nothing.
    key: Option<u32>,
    /// The interned shape of a query, whatever its op: Sentry's span hash is
    /// of the description alone.
    shape: Option<u32>,
    /// A query whose description is complete (not cut with `...`).
    complete: bool,
    /// A connection span under a `db` op.
    connection: bool,
}

/// The spans in Sentry's walk order, with the shapes interned once.
struct Walk<'a> {
    trace: &'a Trace,
    steps: Vec<Step<'a>>,
    /// The interned texts: query shapes, and the cycle pass's keys.
    shapes: Vec<String>,
    /// Span id to its parent's id, the root's children included. `None` when
    /// the first span of that id has no parent.
    parents: HashMap<&'a str, Option<&'a str>>,
    /// Span id to the span, for a parent's evidence.
    by_id: HashMap<&'a str, &'a Span>,
}

impl<'a> Walk<'a> {
    fn new(trace: &'a Trace) -> Self {
        let order = walk_order(&trace.spans);
        let mut interned: HashMap<String, u32> = HashMap::new();
        let mut shapes: Vec<String> = Vec::new();
        let mut intern = |text: String| -> u32 {
            if let Some(&id) = interned.get(&text) {
                return id;
            }
            let id = shapes.len() as u32;
            shapes.push(text.clone());
            interned.insert(text, id);
            id
        };
        let mut steps = Vec::with_capacity(order.len());
        for index in order {
            let span = &trace.spans[index];
            let description = span.description.as_deref().unwrap_or("").trim();
            let db = is_query_op(&span.op) && !span.redis;
            let connection =
                span.op.starts_with("db") && CONNECTION_DESCRIPTIONS.contains(&description);
            let shape_text = (db && !connection && !description.is_empty()).then(|| shape_of(span));
            let shape = shape_text.clone().map(&mut intern);
            let key = if span.op.is_empty() {
                None
            } else if span.op.starts_with("db") {
                let text = shape_text.as_deref().unwrap_or(description);
                Some(intern(format!("{}\u{0}{text}", span.op)))
            } else if span.op == "default" {
                Some(intern(format!("default\u{0}{description}")))
            } else if let Some(keys) = &span.cache_key {
                Some(intern(format!("{}\u{0}{keys}", span.op)))
            } else {
                Some(intern(span.op.clone()))
            };
            steps.push(Step {
                span,
                query: db && !connection && !span.cached,
                key,
                shape,
                complete: !description.is_empty() && !description.ends_with("..."),
                connection,
            });
        }
        // Reversed: of two spans with one id the first wins, as in the walk.
        let parents = trace
            .spans
            .iter()
            .rev()
            .map(|s| (s.span_id.as_str(), s.parent_span_id.as_deref()))
            .collect();
        let by_id = trace
            .spans
            .iter()
            .rev()
            .map(|s| (s.span_id.as_str(), s))
            .collect();
        Self {
            trace,
            steps,
            shapes,
            parents,
            by_id,
        }
    }

    /// The text of the shape `id`.
    fn shape(&self, id: u32) -> &str {
        &self.shapes[id as usize]
    }

    /// The parent span's op and hash, the first half of a fingerprint. The
    /// transaction's own span hashes its name.
    fn parent_key(&self, span_id: &str) -> (&str, String) {
        if self.trace.root_span_id.as_deref() == Some(span_id) {
            return (&self.trace.root_op, hash(&self.trace.root_description));
        }
        self.by_id
            .get(span_id)
            .map_or(("", hash("")), |span| (&span.op, hash(&shape_of(span))))
    }

    /// The fingerprint of the N+1 `kind` found under `parent_span_id` with
    /// the query shapes `queries`: Sentry's `_fingerprint`.
    fn fingerprint(&self, kind: &str, parent_span_id: &str, queries: &[u32]) -> String {
        let (parent_op, parent_hash) = self.parent_key(parent_span_id);
        let mut digest = Sha256::new()
            .chain_update(kind)
            .chain_update([0])
            .chain_update(parent_op)
            .chain_update([0])
            .chain_update(parent_hash);
        for &query in queries {
            digest.update(hash(self.shape(query)));
        }
        hex::encode(&digest.finalize()[..16])
    }

    /// A parent span as Sentry's evidence shows it.
    fn parent_label(&self, span_id: &str) -> String {
        if self.trace.root_span_id.as_deref() == Some(span_id) {
            return label(&self.trace.root_op, &self.trace.root_description);
        }
        self.by_id.get(span_id).map_or_else(String::new, |span| {
            label(&span.op, span.description.as_deref().unwrap_or(""))
        })
    }
}

/// What a span is compared by: its query shape, or its description when
/// it is not a query the Queries tab would list (another kind of span, or a
/// command of a store that is not SQL).
fn shape_of(span: &Span) -> String {
    let description = span.description.as_deref().unwrap_or("").trim();
    query_shape::of_span(Some(&span.op), Some(description), span.db_system.as_deref())
        .unwrap_or_else(|| description.to_string())
}

/// A span's hash, 16 hex digits: its [`query_shape::group_of`], the number
/// `spans.query_group` holds for a query.
fn hash(text: &str) -> String {
    format!("{:016x}", query_shape::group_of(text))
}

fn label(op: &str, description: &str) -> String {
    match (op.is_empty(), description.is_empty()) {
        (_, true) => op.to_string(),
        (true, false) => description.to_string(),
        (false, false) => format!("{op} - {description}"),
    }
}

/// Sentry's order (`build_tree` and `flatten_tree`): each span followed by
/// its descendants, siblings by start time, from the spans whose parent is
/// not among them (the root's children, and orphans).
fn walk_order(spans: &[Span]) -> Vec<usize> {
    let mut index: HashMap<&str, usize> = HashMap::with_capacity(spans.len());
    for (i, span) in spans.iter().enumerate() {
        // The first of two spans with one id wins, as in Sentry's tree.
        index.entry(span.span_id.as_str()).or_insert(i);
    }
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); spans.len()];
    let mut tops = Vec::new();
    for (i, span) in spans.iter().enumerate() {
        if index.get(span.span_id.as_str()) != Some(&i) {
            continue;
        }
        match span
            .parent_span_id
            .as_deref()
            .and_then(|p| index.get(p))
            .filter(|&&p| p != i)
        {
            Some(&parent) => children[parent].push(i),
            None => tops.push(i),
        }
    }
    let by_start = |list: &mut Vec<usize>| {
        // Stable, and linear on the already sorted lists SDKs send.
        list.sort_by(|&a, &b| spans[a].start.total_cmp(&spans[b].start));
    };
    by_start(&mut tops);
    children.iter_mut().for_each(by_start);

    let mut order = Vec::with_capacity(spans.len());
    let mut visited = vec![false; spans.len()];
    let mut stack: Vec<usize> = Vec::new();
    // Then whatever no top leads to: spans that are each other's parent.
    let rest: Vec<usize> = (0..spans.len())
        .filter(|&i| index.get(spans[i].span_id.as_str()) == Some(&i))
        .collect();
    for &top in tops.iter().chain(&rest) {
        stack.push(top);
        while let Some(i) = stack.pop() {
            if std::mem::replace(&mut visited[i], true) {
                continue;
            }
            order.push(i);
            stack.extend(children[i].iter().rev());
        }
    }
    order
}

/// Time covered by `spans`, overlaps counted once (Sentry's
/// `total_span_time`), in milliseconds.
fn covered_ms<'a>(spans: impl IntoIterator<Item = &'a Span>) -> f64 {
    // In whole microseconds, what spans are timed in: a difference of float
    // seconds would put a run of exactly the threshold just under it.
    let micros = |seconds: f64| (seconds * 1_000_000.0).round() as i64;
    let mut ranges: Vec<(i64, i64)> = spans
        .into_iter()
        .map(|s| (micros(s.start), micros(s.end)))
        .collect();
    ranges.sort_unstable();
    let mut total = 0;
    let mut current: Option<(i64, i64)> = None;
    for (start, end) in ranges {
        current = match current {
            Some((lo, hi)) if start <= hi => Some((lo, hi.max(end))),
            Some((lo, hi)) => {
                total += hi - lo;
                Some((start, end))
            }
            None => Some((start, end)),
        };
    }
    if let Some((lo, hi)) = current {
        total += hi - lo;
    }
    total as f64 / 1000.0
}

/// The plain N+1 pass: Sentry's `NPlusOneDBSpanDetector`.
fn repeats(walk: &Walk, config: &NPlusOneConfig) -> Vec<Problem> {
    let mut parents: HashSet<&str> = walk.trace.root_span_id.as_deref().into_iter().collect();
    let is_parent = |parents: &HashSet<&str>, span: &Span| {
        span.parent_span_id
            .as_deref()
            .is_some_and(|p| parents.contains(&p))
    };
    let mut found = Vec::new();
    let mut source: Option<&Step> = None;
    let mut run: Vec<&Step> = Vec::new();

    let store = |source: Option<&Step>, run: &[&Step], found: &mut Vec<Problem>| {
        let (Some(source), Some(first)) = (source, run.first()) else {
            return;
        };
        // The source needs a query, the repeats a whole one: a cut
        // description could hide a difference.
        if run.len() < config.min_repeats || !first.complete {
            return;
        }
        let duration_ms = covered_ms(run.iter().map(|s| s.span));
        if duration_ms < config.min_duration_ms {
            return;
        }
        let Some(parent_span_id) = source.span.parent_span_id.clone() else {
            return;
        };
        let (Some(source_shape), Some(shape)) = (source.shape, first.shape) else {
            return;
        };
        let query = walk.shape(shape).to_string();
        found.push(Problem {
            pattern: vec![query.clone()],
            query,
            op: first.span.op.clone(),
            fingerprint: walk.fingerprint("n+1", &parent_span_id, &[source_shape, shape]),
            parent_span: walk.parent_label(&parent_span_id),
            parent_span_id,
            cause_span_ids: vec![source.span.span_id.clone()],
            offender_span_ids: run.iter().map(|s| s.span.span_id.clone()).collect(),
            repeats: run.len(),
            duration_ms,
        });
    };

    for step in &walk.steps {
        let span = step.span;
        if span.op.is_empty() {
            continue;
        }
        if !(is_query_op(&span.op) && !span.redis) {
            // Anything else ends the run, and may be a parent.
            store(source, &run, &mut found);
            source = None;
            run.clear();
            if span.parent_span_id.is_some() {
                parents.insert(&span.span_id);
            }
            continue;
        }
        // A cached query never reached the database.
        if span.cached {
            continue;
        }
        let Some(current) = source else {
            source = is_parent(&parents, span).then_some(step);
            continue;
        };
        let continues = |source: &Step, run: &[&Step]| {
            step.shape.is_some()
                && span.parent_span_id.is_some()
                && span.parent_span_id == source.span.parent_span_id
                && step.shape != source.shape
                && run.last().is_none_or(|last| last.shape == step.shape)
        };
        if continues(current, &run) {
            run.push(step);
            continue;
        }
        let previous = run.last().copied();
        store(source, &run, &mut found);
        run.clear();
        // The last repeat may be the source of a new run.
        if let Some(previous) = previous.filter(|p| is_parent(&parents, p.span)) {
            if continues(previous, &run) {
                source = Some(previous);
                run.push(step);
                continue;
            }
        }
        source = is_parent(&parents, span).then_some(step);
    }
    store(source, &run, &mut found);
    found
}

/// The cycle pass: Sentry's `MNPlusOneDBSpanDetector`, a small state
/// machine that looks for a run of spans starting to repeat, then follows
/// it until it breaks.
fn cycles(walk: &Walk, config: &NPlusOneConfig) -> Vec<Problem> {
    let mut found = Vec::new();
    // The spans seen since the last cycle, at most `MAX_CYCLE_LENGTH`.
    let mut recent: VecDeque<&Step> = VecDeque::with_capacity(MAX_CYCLE_LENGTH + 1);
    // While following a cycle: its pattern, every span of it so far, and
    // where in the pattern the next span should be.
    let mut following: Option<(Vec<&Step>, Vec<&Step>, usize)> = None;

    for step in walk.steps.iter().filter(|s| !s.span.cached) {
        if let Some((pattern, spans, at)) = &mut following {
            if step.key.is_some() && pattern[*at].key == step.key {
                spans.push(step);
                *at = (*at + 1) % pattern.len();
                continue;
            }
            // The last full pattern may start the next cycle, with this
            // span: Sentry only remembers it, and misses a loop that
            // starts right there. Spans just reported are left out, to
            // count once.
            let context = match cycle_problem(walk, config, pattern, spans) {
                Some(problem) => {
                    let reported = problem.offender_span_ids.len();
                    found.push(problem);
                    reported
                }
                None => spans.len().saturating_sub(pattern.len()),
            };
            recent.clear();
            recent.extend(&spans[context..]);
            following = None;
        }

        if recent.len() <= 1 || step.key.is_none() {
            remember(&mut recent, step);
            continue;
        }
        // The earliest recent span equivalent to this one starts a cycle,
        // if what lies between holds a query and something else (later
        // candidates are suffixes of it). The last one is left out: that
        // would be a plain N+1.
        let start = recent
            .iter()
            .take(recent.len() - 1)
            .position(|s| s.key == step.key)
            .filter(|&i| {
                let mut pattern = recent.range(i..);
                pattern.clone().any(|s| s.query && s.complete) && pattern.any(|s| s.key != step.key)
            });
        match start {
            Some(i) => {
                let pattern: Vec<&Step> = recent.range(i..).copied().collect();
                let mut spans = pattern.clone();
                spans.push(step);
                // The pattern holds two spans or more.
                following = Some((pattern, spans, 1));
                recent.clear();
            }
            None => remember(&mut recent, step),
        }
    }
    if let Some((pattern, spans, _)) = &following {
        if let Some(problem) = cycle_problem(walk, config, pattern, spans) {
            found.push(problem);
        }
    }
    found
}

/// Adds `step` to the recent spans, forgetting the oldest past
/// [`MAX_CYCLE_LENGTH`].
fn remember<'s, 'w>(recent: &mut VecDeque<&'s Step<'w>>, step: &'s Step<'w>) {
    if recent.len() == MAX_CYCLE_LENGTH {
        recent.pop_front();
    }
    recent.push_back(step);
}

/// A followed cycle as a problem, when it ran often and long enough and its
/// spans share a parent.
fn cycle_problem(
    walk: &Walk,
    config: &NPlusOneConfig,
    pattern: &[&Step],
    spans: &[&Step],
) -> Option<Problem> {
    // A cycle followed again after a break starts from the last full
    // pattern, which can be the loop two or three times over: counted in
    // records, it is the loop once.
    let period = (1..=pattern.len())
        .find(|&p| {
            pattern.len().is_multiple_of(p)
                && (p..pattern.len()).all(|i| pattern[i].key == pattern[i % p].key)
        })
        .unwrap_or(pattern.len());
    let pattern = &pattern[..period];
    let repeats = spans.len() / pattern.len();
    if repeats < config.min_cycle_repeats {
        return None;
    }
    let offenders = &spans[..pattern.len() * repeats];
    let duration_ms = covered_ms(offenders.iter().map(|s| s.span));
    if duration_ms < config.min_duration_ms {
        return None;
    }
    let queries: Vec<&Step> = offenders
        .iter()
        .copied()
        .filter(|s| is_query_op(&s.span.op) && !s.connection && !s.span.redis)
        .collect();
    let query_ms = covered_ms(queries.iter().map(|s| s.span));
    if duration_ms > 0.0 && query_ms / duration_ms < MIN_QUERY_SHARE {
        return None;
    }
    let parent_span_id = common_parent(walk, offenders)?;
    // The pattern's queries, and the smallest of their shapes as its name.
    let shapes: Vec<u32> = pattern.iter().filter_map(|s| s.shape).collect();
    let named = shapes
        .iter()
        .copied()
        .min_by(|&a, &b| walk.shape(a).cmp(walk.shape(b)))?;
    let op = pattern
        .iter()
        .find(|s| s.shape == Some(named))
        .map(|s| s.span.op.clone())
        .unwrap_or_default();
    Some(Problem {
        query: walk.shape(named).to_string(),
        op,
        pattern: shapes.iter().map(|&s| walk.shape(s).to_string()).collect(),
        fingerprint: walk.fingerprint("mn+1", parent_span_id, &[named]),
        parent_span: walk.parent_label(parent_span_id),
        parent_span_id: parent_span_id.to_string(),
        cause_span_ids: queries.iter().map(|s| s.span.span_id.clone()).collect(),
        offender_span_ids: offenders.iter().map(|s| s.span.span_id.clone()).collect(),
        repeats,
        duration_ms,
    })
}

/// The nearest span every one of `spans` descends from within
/// [`MAX_PARENT_DEPTH`] levels (Sentry's `_find_common_parent_span`, which
/// stops a span's chain at the first parent already shared and so loses the
/// ones above it). The transaction's root counts.
fn common_parent<'a>(walk: &Walk<'a>, spans: &[&Step]) -> Option<&'a str> {
    let mut common: Vec<&str> = Vec::new();
    let mut latest: Vec<&str> = Vec::new();
    for (n, step) in spans.iter().enumerate() {
        let mut chain = Vec::with_capacity(MAX_PARENT_DEPTH);
        let mut current = step.span.span_id.as_str();
        for _ in 0..MAX_PARENT_DEPTH {
            let Some(&Some(parent)) = walk.parents.get(current) else {
                break;
            };
            chain.push(parent);
            current = parent;
        }
        common = if n == 0 {
            chain.clone()
        } else {
            common.into_iter().filter(|p| chain.contains(p)).collect()
        };
        if common.is_empty() {
            return None;
        }
        latest = chain;
    }
    let parent = latest.into_iter().find(|p| common.contains(p))?;
    let known =
        walk.by_id.contains_key(parent) || walk.trace.root_span_id.as_deref() == Some(parent);
    known.then_some(parent)
}
