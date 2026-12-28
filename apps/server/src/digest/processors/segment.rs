//! The segment of a span that names only its parent, as an OpenTelemetry one
//! does (#523). A Sentry SDK writes it on every span (`sentry.segment.id`),
//! and it is all a read has to find a transaction's spans by.
//!
//! What holds after every batch of v2 spans: a stored span whose parent is
//! stored, and has a segment, has it too. So a batch only looks one step up,
//! for the parents it came without, and down from what it brought: a root
//! that arrives last, a Sentry SDK's as well, hands its segment to the spans
//! that were waiting for it.

use std::collections::HashMap;

use sqlx::QueryBuilder;

use super::span::SpanRow;
use crate::db::Db;
use crate::error::AppResult;
use crate::services::span_description::hex_id;

type Conn = <Db as sqlx::Database>::Connection;

/// Spans per statement: 3 binds each.
const PER_STATEMENT: usize = 256;

/// The spans waiting for a segment, by their parent. A partial index holds
/// them and no others, so it stays small and other spans pay nothing for it.
#[cfg(feature = "postgres")]
const WAITING_INDEX: &str = "";
#[cfg(not(feature = "postgres"))]
const WAITING_INDEX: &str = "INDEXED BY idx_spans_waiting ";

/// A stored span with a segment, whose children may be waiting for it.
struct Linked {
    trace_id: String,
    span_id: i64,
    segment_id: i64,
}

/// The spans of a batch, by what linking needs of them.
pub(super) struct Links {
    linked: Vec<Linked>,
    /// The `(trace, span)` ids of the parents that are not in the batch.
    parents: Vec<(String, String)>,
    /// The spans that are not stored and have no segment yet.
    dropped: Vec<Dropped>,
}

/// An AI span of a project with agents off. The children waiting for it wait
/// for the nearest span above it instead, since it will not be there.
struct Dropped {
    trace_id: String,
    span_id: i64,
    above: i64,
}

/// Gives each of `rows` its parent's segment, as far as the batch tells, and
/// returns what is left to do once they are stored ([`Links::store`]).
pub(super) fn link(rows: &mut [SpanRow], keep_ai_spans: bool) -> Links {
    let mut at: HashMap<(String, String), usize> = HashMap::with_capacity(rows.len());
    for (n, row) in rows.iter().enumerate() {
        if let (Some(trace_id), Some(span_id)) = (&row.trace_id, &row.span_id) {
            at.entry((trace_id.clone(), span_id.clone())).or_insert(n);
        }
    }
    let parents: Vec<Option<(String, String)>> = rows
        .iter()
        .map(|row| Some((row.trace_id.clone()?, row.parent_span_id.clone()?)))
        .collect();
    let mut missing = Vec::new();
    // Each span is walked over once: one already passed has its segment, or
    // is known to have none here. That ends a circle of parents too.
    let mut passed = vec![false; rows.len()];
    for start in 0..rows.len() {
        let mut path = Vec::new();
        let mut here = start;
        let segment = loop {
            if let Some(segment) = &rows[here].segment_id {
                break Some(segment.clone());
            }
            if std::mem::replace(&mut passed[here], true) {
                break None;
            }
            path.push(here);
            let Some(parent) = &parents[here] else {
                break None;
            };
            match at.get(parent) {
                Some(&n) => here = n,
                None => {
                    missing.push(parent.clone());
                    break None;
                }
            }
        };
        if segment.is_some() {
            for n in path {
                rows[n].segment_id.clone_from(&segment);
            }
        }
    }
    let dropped = match keep_ai_spans {
        true => Vec::new(),
        false => dropped(rows, &parents, &at),
    };
    missing.sort_unstable();
    missing.dedup();
    let linked = rows
        .iter()
        .filter_map(|row| {
            Some(Linked {
                trace_id: row.trace_id.clone()?,
                span_id: hex_id(row.span_id.as_deref()?)?,
                segment_id: hex_id(row.segment_id.as_deref()?)?,
            })
        })
        .collect();
    Links {
        linked,
        parents: missing,
        dropped,
    }
}

/// The AI spans of `rows` with no segment, each with the nearest span above
/// it that is not one of them. Those in a circle have none.
fn dropped(
    rows: &[SpanRow],
    parents: &[Option<(String, String)>],
    at: &HashMap<(String, String), usize>,
) -> Vec<Dropped> {
    let is_dropped = |n: usize| rows[n].segment_id.is_none() && rows[n].is_ai();
    // Each is walked over once, as in `link`.
    let mut above: Vec<Option<i64>> = vec![None; rows.len()];
    let mut passed = vec![false; rows.len()];
    for start in (0..rows.len()).filter(|n| is_dropped(*n)) {
        let mut path = Vec::new();
        let mut here = start;
        let found = loop {
            if std::mem::replace(&mut passed[here], true) {
                break above[here];
            }
            path.push(here);
            let Some(parent) = &parents[here] else {
                break None;
            };
            match at.get(parent) {
                Some(&n) if is_dropped(n) => here = n,
                _ => break hex_id(&parent.1),
            }
        };
        for n in path {
            above[n] = found;
        }
    }
    rows.iter()
        .zip(above)
        .filter_map(|(row, above)| {
            Some(Dropped {
                trace_id: row.trace_id.clone()?,
                span_id: hex_id(row.span_id.as_deref()?)?,
                above: above?,
            })
        })
        .collect()
}

impl Links {
    /// Links the batch, stored earlier in this transaction, with what was
    /// stored before it.
    pub(super) async fn store(self, conn: &mut Conn, project_id: i32) -> AppResult<()> {
        // Two batches of one trace, stored at once, would each miss the
        // other's spans. Held until the commit, so the later one sees them.
        // A batch with every parent it needs, as a Sentry SDK's is, has
        // nothing to find in another such batch: those share the lock.
        // SQLite has one writer.
        #[cfg(feature = "postgres")]
        sqlx::query(match self.parents.is_empty() {
            true => "SELECT pg_advisory_xact_lock_shared(2, $1)",
            false => "SELECT pg_advisory_xact_lock(2, $1)",
        })
        .bind(project_id)
        .execute(&mut *conn)
        .await?;

        // This batch's own spans are stored too, so there is nothing to link
        // in either direction. Usually so where only Sentry SDKs send.
        if !any_waiting(conn, project_id).await? {
            return Ok(());
        }
        pass_over(conn, project_id, &self.dropped).await?;
        let mut linked = self.linked;
        linked.extend(stored_parents(conn, project_id, &self.parents).await?);
        // One generation at a time. Every span is adopted once, since it
        // then no longer waits, so this ends.
        while !linked.is_empty() {
            linked = adopt(conn, project_id, &linked).await?;
        }
        Ok(())
    }
}

/// Whether any span of the project waits for a segment.
async fn any_waiting(conn: &mut Conn, project_id: i32) -> AppResult<bool> {
    let mut query = QueryBuilder::<Db>::new("SELECT 1 FROM spans ");
    query.push(WAITING_INDEX);
    query.push(
        "WHERE transaction_id IS NULL AND segment_id IS NULL AND segment_id_int IS NULL \
         AND parent_span_id_int IS NOT NULL AND project_id = ",
    );
    query.push_bind(project_id).push(" LIMIT 1");
    Ok(query.build().fetch_optional(conn).await?.is_some())
}

/// Has the children waiting for `dropped` wait for the spans above them.
async fn pass_over(conn: &mut Conn, project_id: i32, dropped: &[Dropped]) -> AppResult<()> {
    for dropped in dropped.chunks(PER_STATEMENT) {
        let values = dropped
            .iter()
            .map(|span| (span.trace_id.as_str(), span.span_id, span.above));
        waiting_query("parent_span_id_int", project_id, values)
            .build()
            .persistent(false)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// Those of `parents` that are stored and have a segment.
async fn stored_parents(
    conn: &mut Conn,
    project_id: i32,
    parents: &[(String, String)],
) -> AppResult<Vec<Linked>> {
    let mut found = Vec::new();
    for parents in parents.chunks(PER_STATEMENT) {
        let mut query = QueryBuilder::new("SELECT s.trace_id, s.span_id, s.segment_id_int FROM (");
        query.push_values(parents, |mut row, (trace_id, span_id)| {
            row.push_bind(trace_id).push_bind(span_id);
        });
        // `CROSS JOIN` is an order SQLite keeps: each parent is then one
        // lookup in the index of standalone spans' own ids.
        query.push(
            ") AS p CROSS JOIN spans s WHERE s.trace_id = p.column1 AND s.span_id = p.column2 \
             AND s.transaction_id IS NULL AND s.segment_id_int IS NOT NULL AND s.project_id = ",
        );
        query.push_bind(project_id);
        let rows: Vec<(String, String, i64)> = query
            .build_query_as()
            .persistent(false)
            .fetch_all(&mut *conn)
            .await?;
        found.extend(rows.into_iter().filter_map(linked));
    }
    Ok(found)
}

/// Gives the children waiting for `parents` their segment, and returns them.
async fn adopt(conn: &mut Conn, project_id: i32, parents: &[Linked]) -> AppResult<Vec<Linked>> {
    let mut adopted = Vec::new();
    for parents in parents.chunks(PER_STATEMENT) {
        let mut query = adopt_query(project_id, parents);
        let rows: Vec<(String, String, i64)> = query
            .build_query_as()
            .persistent(false)
            .fetch_all(&mut *conn)
            .await?;
        adopted.extend(rows.into_iter().filter_map(linked));
    }
    Ok(adopted)
}

fn adopt_query(project_id: i32, parents: &[Linked]) -> QueryBuilder<Db> {
    let values = parents
        .iter()
        .map(|span| (span.trace_id.as_str(), span.span_id, span.segment_id));
    let mut query = waiting_query("segment_id_int", project_id, values);
    query.push(" RETURNING trace_id, span_id, segment_id_int");
    query
}

/// Sets `column` of the spans waiting for a parent, by `(trace, parent,
/// value)`.
fn waiting_query<'a>(
    column: &str,
    project_id: i32,
    values: impl Iterator<Item = (&'a str, i64, i64)>,
) -> QueryBuilder<Db> {
    let mut query = QueryBuilder::new("UPDATE spans ");
    query.push(WAITING_INDEX);
    query.push("SET ").push(column).push(" = p.column3 FROM (");
    query.push_values(values, |mut row, (trace_id, parent_id, value)| {
        row.push_bind(trace_id.to_string())
            .push_bind(parent_id)
            .push_bind(value);
    });
    query.push(
        ") AS p WHERE spans.trace_id = p.column1 AND spans.parent_span_id_int = p.column2 \
         AND spans.transaction_id IS NULL AND spans.segment_id IS NULL \
         AND spans.segment_id_int IS NULL AND spans.project_id = ",
    );
    query.push_bind(project_id);
    query
}

fn linked((trace_id, span_id, segment_id): (String, String, i64)) -> Option<Linked> {
    Some(Linked {
        trace_id,
        span_id: hex_id(&span_id)?,
        segment_id,
    })
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;

    /// Without planner statistics too: a trace's other spans are never read.
    #[tokio::test]
    async fn waiting_children_are_found_by_their_parent() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::db::run_migrations(&pool).await.unwrap();
        let parent = Linked {
            trace_id: "t".to_string(),
            span_id: 1,
            segment_id: 1,
        };
        let sql = adopt_query(1, &[parent]).sql().as_str().to_string();
        let rows: Vec<(i64, i64, i64, String)> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
                .fetch_all(&pool)
                .await
                .unwrap();
        let plan: Vec<String> = rows.into_iter().map(|r| r.3).collect();
        let expected = "idx_spans_waiting (project_id=? AND trace_id=? AND parent_span_id_int=?)";
        assert!(plan.iter().any(|p| p.contains(expected)), "{plan:?}");
    }
}
