use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use sqlx::Row;
use uuid::Uuid;

use crate::db::DbPool;
use crate::db::dialect::{
    attribute_compare, attribute_equals, attribute_member, epoch, json_object_members,
    like_pattern, member_type, since,
};
use crate::error::{AppError, AppResult};
use crate::models::{LogAttribute, LogAttributeType, LogResponse, LogVolumePoint};
use crate::search::{AttributeMatch, attribute_filter, is_attribute_key, search_tokens};
use crate::services::scope::bucket_hours;

pub struct LogService;

/// What narrows the log list and its volume. A `None` field matches every
/// row.
#[derive(Debug, Default, Clone)]
pub struct LogFilters {
    /// Exact level (trace/debug/info/warn/error/fatal).
    pub level: Option<String>,
    pub trace_id: Option<String>,
    /// Keeps the logs whose message contains it, ignoring case; a
    /// `key:value` term in it filters on the attribute `key` (see
    /// [`attribute_filter`]).
    pub query: Option<String>,
    /// Exact environment, as the SDK sent it.
    pub environment: Option<String>,
    pub period_hours: Option<i64>,
}

impl LogFilters {
    /// `query` as Sentry's log search reads it: each `key:value` token
    /// filters on an attribute, and the rest searches the message.
    fn search(&self) -> Search<'_> {
        let query = self.query.as_deref().unwrap_or("");
        let mut attributes = Vec::new();
        let mut text = Vec::new();
        for token in search_tokens(query) {
            match attribute_filter(token) {
                Some((key, matches)) => attributes.extend(matches.into_iter().map(|m| (key, m))),
                None => text.push(token),
            }
        }
        // Without filters the message search is the query, spacing and all.
        let text = if attributes.is_empty() {
            query.to_string()
        } else {
            text.join(" ")
        };
        Search {
            like: like_pattern(Some(&text)),
            attributes,
        }
    }

    /// The condition after `project_id = $1`, binding `$2..=$9`: level, trace
    /// id, the message pattern and the environment, each twice; then each
    /// attribute filter's key and its values from `$10` on. Positional
    /// binds, so it reads the same on Postgres and SQLite.
    fn condition(&self, search: &Search) -> String {
        let mut sql = format!(
            "($2 IS NULL OR level = $3) AND ($4 IS NULL OR trace_id = $5) \
             AND ($6 IS NULL OR LOWER(body) LIKE $7 ESCAPE '\\') \
             AND ($8 IS NULL OR environment = $9) AND {}",
            since("timestamp", self.period_hours)
        );
        let mut key = 10;
        for (_, matches) in &search.attributes {
            sql.push_str(" AND ");
            sql.push_str(&match matches {
                AttributeMatch::AnyOf(values) => {
                    let any: Vec<String> = (1..=values.len())
                        .map(|i| attribute_equals("attributes", key, key + i))
                        .collect();
                    format!("({})", any.join(" OR "))
                }
                AttributeMatch::Compare(op, _) => attribute_compare("attributes", key, op, key + 1),
            });
            key += 1 + binds(matches);
        }
        sql
    }
}

/// [`LogFilters::query`] split into the message pattern and the attribute
/// filters.
struct Search<'a> {
    like: Option<String>,
    attributes: Vec<(&'a str, AttributeMatch)>,
}

impl Search<'_> {
    /// The first bind after [`LogFilters::condition`]'s.
    fn next_param(&self) -> usize {
        10 + self
            .attributes
            .iter()
            .map(|(_, matches)| 1 + binds(matches))
            .sum::<usize>()
    }
}

/// How many values a filter binds after its key.
fn binds(matches: &AttributeMatch) -> usize {
    match matches {
        AttributeMatch::AnyOf(values) => values.len(),
        AttributeMatch::Compare(..) => 1,
    }
}

/// The newest `$2` logs of project `$1`: what the attribute suggestions
/// read, so they cost the same however many logs a project keeps.
const RECENT_LOGS: &str =
    "SELECT attributes FROM logs WHERE project_id = $1 ORDER BY timestamp DESC LIMIT $2";
const ATTRIBUTE_SAMPLE: i64 = 1000;

/// Binds the project, then [`LogFilters::condition`]'s binds.
macro_rules! bind_filters {
    ($query:expr, $project_id:expr, $filters:expr, $search:expr) => {{
        let mut query = $query
            .bind($project_id)
            .bind($filters.level.as_deref())
            .bind($filters.level.as_deref())
            .bind($filters.trace_id.as_deref())
            .bind($filters.trace_id.as_deref())
            .bind($search.like.as_deref())
            .bind($search.like.as_deref())
            .bind($filters.environment.as_deref())
            .bind($filters.environment.as_deref());
        for (key, matches) in &$search.attributes {
            query = query.bind(*key);
            match matches {
                AttributeMatch::AnyOf(values) => {
                    for value in values {
                        query = query.bind(value.as_str());
                    }
                }
                AttributeMatch::Compare(_, number) => query = query.bind(*number),
            }
        }
        query
    }};
}

impl LogService {
    /// Lists logs for a project with offset-based pagination (newest first by
    /// log timestamp), narrowed by `filters`. Returns (rows, total).
    pub async fn list_offset(
        pool: &DbPool,
        project_id: i32,
        page: i64,
        per_page: i64,
        filters: &LogFilters,
    ) -> AppResult<(Vec<LogResponse>, i64)> {
        // Clamp at the service boundary so a direct caller passing page <= 0
        // can't produce a negative SQL OFFSET (the HTTP route already guards it).
        let page = page.max(1);
        let offset = crate::pagination::offset(page, per_page);
        let search = filters.search();
        let condition = filters.condition(&search);

        let count_sql = format!("SELECT COUNT(*) FROM logs WHERE project_id = $1 AND {condition}");
        let total_count: (i64,) = bind_filters!(
            sqlx::query_as(sqlx::AssertSqlSafe(&*count_sql)),
            project_id,
            filters,
            search
        )
        .fetch_one(pool)
        .await?;

        let sql = format!(
            "SELECT id, trace_id, span_id, level, severity_number, body, \
                    attributes, environment, timestamp, ingested_at \
             FROM logs WHERE project_id = $1 AND {condition} \
             ORDER BY timestamp DESC, id DESC LIMIT ${} OFFSET ${}",
            search.next_param(),
            search.next_param() + 1
        );
        let rows = bind_filters!(
            sqlx::query(sqlx::AssertSqlSafe(&*sql)),
            project_id,
            filters,
            search
        )
        .bind(per_page)
        .bind(offset)
        .fetch_all(pool)
        .await?;

        Ok((rows.iter().map(log_response).collect(), total_count.0))
    }

    /// The attributes a project's recent logs carry, each key with its type,
    /// sorted by key. Sentry's own `sentry.*` ones are left out: they have
    /// filters of their own.
    pub async fn attributes(pool: &DbPool, project_id: i32) -> AppResult<Vec<LogAttribute>> {
        let sql = format!(
            "SELECT DISTINCT member.key, {} \
             FROM ({RECENT_LOGS}) AS recent, {} AS member",
            member_type("member"),
            json_object_members("recent.attributes")
        );
        let rows: Vec<(String, Option<String>)> = sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(project_id)
            .bind(ATTRIBUTE_SAMPLE)
            .fetch_all(pool)
            .await?;
        let mut attributes: Vec<LogAttribute> = rows
            .into_iter()
            // Only what search can name: a key outside its grammar would be
            // offered and then refused.
            .filter(|(key, _)| !key.starts_with("sentry.") && is_attribute_key(key))
            .filter_map(|(key, kind)| {
                let kind = match kind.as_deref()? {
                    "string" => LogAttributeType::String,
                    "integer" | "double" => LogAttributeType::Number,
                    "boolean" => LogAttributeType::Boolean,
                    _ => return None,
                };
                Some(LogAttribute { key, kind })
            })
            .collect();
        // One field per key: a key sent as a string and as a number is
        // listed as a string, which equality reads for both.
        attributes.sort();
        attributes.dedup_by(|next, kept| next.key == kept.key);
        Ok(attributes)
    }

    /// The values a string attribute takes in a project's recent logs, the
    /// most common first. A number or boolean attribute has none to offer.
    pub async fn attribute_values(
        pool: &DbPool,
        project_id: i32,
        key: &str,
    ) -> AppResult<Vec<String>> {
        if !is_attribute_key(key) {
            return Err(AppError::Validation(format!(
                "Invalid attribute key: {key}"
            )));
        }
        let member = attribute_member("attributes", 3);
        let sql = format!(
            "SELECT {member} ->> 'value' AS value FROM ({RECENT_LOGS}) AS recent \
             WHERE {member} ->> 'type' = 'string' AND {member} ->> 'value' IS NOT NULL \
             GROUP BY value ORDER BY COUNT(*) DESC, value LIMIT 20"
        );
        let values: Vec<(String,)> = sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(project_id)
            .bind(ATTRIBUTE_SAMPLE)
            .bind(key)
            .fetch_all(pool)
            .await?;
        Ok(values.into_iter().map(|(value,)| value).collect())
    }

    /// One of a project's logs by id; `None` if it has no such log.
    pub async fn get(pool: &DbPool, project_id: i32, id: Uuid) -> AppResult<Option<LogResponse>> {
        let row = sqlx::query(
            "SELECT id, trace_id, span_id, level, severity_number, body, \
                    attributes, environment, timestamp, ingested_at \
             FROM logs WHERE project_id = $1 AND id = $2",
        )
        .bind(project_id)
        .bind(id)
        .fetch_optional(pool)
        .await?;
        Ok(row.as_ref().map(log_response))
    }

    /// How many logs `filters` matches, level by level, bucket by bucket with
    /// no gaps. The window is the period, or without one everything since the
    /// oldest matching log; empty when nothing matches at all.
    pub async fn volume(
        pool: &DbPool,
        project_id: i32,
        filters: &LogFilters,
    ) -> AppResult<Vec<LogVolumePoint>> {
        let search = filters.search();
        let condition = filters.condition(&search);
        let epoch = epoch("timestamp");
        let now = Utc::now().timestamp();

        let start = match filters.period_hours {
            Some(hours) => now - hours * 3600,
            None => {
                let sql =
                    format!("SELECT MIN({epoch}) FROM logs WHERE project_id = $1 AND {condition}");
                let (oldest,): (Option<i64>,) = bind_filters!(
                    sqlx::query_as(sqlx::AssertSqlSafe(&*sql)),
                    project_id,
                    filters,
                    search
                )
                .fetch_one(pool)
                .await?;
                match oldest {
                    Some(oldest) => oldest.min(now),
                    None => return Ok(Vec::new()),
                }
            }
        };

        let interval = volume_bucket_hours((now - start) / 3600) * 3600;
        let sql = format!(
            "SELECT ({epoch} / {interval}) * {interval} AS at, level, COUNT(*) \
             FROM logs WHERE project_id = $1 AND {condition} GROUP BY at, level"
        );
        let rows: Vec<(i64, String, i64)> = bind_filters!(
            sqlx::query_as(sqlx::AssertSqlSafe(&*sql)),
            project_id,
            filters,
            search
        )
        .fetch_all(pool)
        .await?;

        let align = |ts: i64| ts.div_euclid(interval) * interval;
        let mut buckets: BTreeMap<i64, LogVolumePoint> = BTreeMap::new();
        let mut at = align(start);
        while at <= align(now) {
            buckets.insert(at, LogVolumePoint::empty(at));
            at += interval;
        }
        for (at, level, count) in rows {
            // A clock running ahead still counts, in the current bucket, as
            // the list counts it.
            if let Some(point) = buckets.get_mut(&at.min(align(now))) {
                point.add(&level, count);
            }
        }
        Ok(buckets.into_values().collect())
    }
}

fn log_response(row: &<crate::db::Db as sqlx::Database>::Row) -> LogResponse {
    let timestamp: DateTime<Utc> = row.get("timestamp");
    let ingested_at: DateTime<Utc> = row.get("ingested_at");
    LogResponse {
        id: row.get("id"),
        trace_id: row.get("trace_id"),
        span_id: row.get("span_id"),
        level: row.get("level"),
        severity_number: row.get("severity_number"),
        body: row.get("body"),
        attributes: row.get("attributes"),
        environment: row.get("environment"),
        timestamp,
        ingested_at,
    }
}

/// [`bucket_hours`] for the dashboard's windows; past them, as many whole
/// days as keep it near sixty buckets.
pub(crate) fn volume_bucket_hours(span_hours: i64) -> i64 {
    if span_hours <= 90 * 24 {
        bucket_hours(span_hours)
    } else {
        (span_hours + 60 * 24 - 1) / (60 * 24) * 24
    }
}

#[cfg(test)]
mod tests {
    use super::volume_bucket_hours;

    #[test]
    fn volume_buckets_stay_near_sixty_past_ninety_days() {
        assert_eq!(volume_bucket_hours(24), 1);
        assert_eq!(volume_bucket_hours(90 * 24), 24);
        assert_eq!(volume_bucket_hours(600 * 24), 240);
        assert_eq!(volume_bucket_hours(601 * 24), 264);
    }
}
