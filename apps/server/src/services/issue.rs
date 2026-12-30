use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::db::dialect::{
    bucket, compare_utc, epoch, in_list, json_member, push_compare_utc, push_in_list, since,
};
use crate::db::payload::{self, Column, Decompress};
use crate::db::{Db, DbPool};
use crate::error::{AppError, AppResult};
use crate::models::StatusChange;
use crate::models::rbac::ProjectScope;
use crate::models::resolution::{self, ProjectReleases, ResolveTarget};
use crate::models::{Grouping, Issue};
use crate::pagination::{IssueCategory, IssueFilter, IssueSort, SortOrder};
use crate::services::grouping::DenormalizedFields;
use crate::services::repository::{self, Field};
use crate::services::resolution::DbConn;
use crate::services::scope::Scope;
use crate::services::{IssueSocialService, ResolutionService};
use futures_util::TryStreamExt;
use serde::Serialize;
use sqlx::QueryBuilder;
use std::collections::HashMap;

/// A tag value with its event count within an issue.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TagValueCount {
    pub value: String,
    pub count: i64,
}

/// A single tag value's usage within an issue — the shape `GET
/// /issues/{id}/tags/{key}` returns per entry, matching Sentry's
/// `TagValueSerializerResponse` (src/sentry/tagstore/types.py:166-173):
/// a bare list of these, not `{key, values}`.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct IssueTagValue {
    pub key: String,
    /// Display name for the tag key. Real Sentry has a reserved-key display
    /// name table; Rustrak doesn't, so this currently just mirrors `key`.
    pub name: String,
    pub value: String,
    pub count: i64,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
}

/// A tag key with its most common values within an issue.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TagSummary {
    pub key: String,
    /// The scanned events carrying the tag, whatever its value: Sentry's
    /// `totalValues` (`GroupTagKey.count`), so each top value's share is its
    /// `count` over this.
    pub total_values: usize,
    pub top_values: Vec<TagValueCount>,
}

/// Per-issue aggregates computed from recent events (capped scan).
#[derive(Debug, Serialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct IssueAggregates {
    pub user_count: i64,
    pub tags: Vec<TagSummary>,
}

/// Max events scanned when computing per-issue aggregates (tags, user count).
const AGGREGATE_SCAN_CAP: i64 = 1000;

/// The members of an event's payload the aggregates read.
#[derive(serde::Deserialize)]
struct Members {
    tags: Option<serde_json::Value>,
    user: Option<serde_json::Value>,
    contexts: Option<serde_json::Value>,
}

/// `Members` of event `id`, whose payload is compressed where SQL cannot
/// reach (a row in the old format has its members selected by the query).
/// `None` when it cannot be decoded: logged and left out, so one bad row
/// does not fail the page.
///
/// ponytail: decodes each compressed payload in full (zstd and a skipping
/// parse, tens of microseconds for a typical event), one row at a time as
/// they stream, up to `AGGREGATE_SCAN_CAP` per call. Keep the members in
/// columns at digest time if aggregates over large events get slow.
fn compressed_members(
    decompress: &mut Decompress<'_>,
    id: Uuid,
    payload: &[u8],
) -> Option<Members> {
    decompress
        .read(payload)
        .inspect_err(|e| log::error!("Event {id} left out of its issue's aggregates: {e}"))
        .ok()
}

/// `issues.numeric_id` of a new row. Postgres has an identity column; SQLite
/// reads a counter that a trigger advances on insert (single writer, so the
/// read and the advance cannot interleave). Neither reuses a deleted id.
#[cfg(feature = "postgres")]
pub(crate) const NEXT_NUMERIC_ID: &str = "DEFAULT";
#[cfg(feature = "sqlite")]
pub(crate) const NEXT_NUMERIC_ID: &str = "(SELECT value + 1 FROM issue_numeric_id_counter)";

/// Per-issue supplementary stats for the issue list (unique user count + a
/// compact 24h hourly trend), computed from a single capped scan per issue.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct IssueListStats {
    pub user_count: i64,
    /// 24 hourly buckets covering the last 24h, oldest to newest.
    pub trend: Vec<i64>,
}

/// Events deleted per transaction when an issue is deleted on SQLite.
#[cfg(feature = "sqlite")]
const ISSUE_DELETE_BATCH: i64 = 1_000;

/// Hourly buckets in the issue-list trend column (Sentry's default "24h" window).
const LIST_TREND_BUCKETS: i64 = 24;
const LIST_TREND_BUCKET_SECS: i64 = 3600;

/// Who an issue list is narrowed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Assignee {
    Nobody,
    User(i32),
}

/// The issue table's own filters, beyond status and scope. Empty narrows
/// nothing, which is what every caller but the table passes.
#[derive(Debug, Default, Clone)]
pub struct IssueFilters {
    pub levels: Vec<String>,
    pub priorities: Vec<String>,
    pub assigned: Option<Assignee>,
    pub first_seen_hours: Option<i64>,
    pub last_seen_hours: Option<i64>,
    pub events_min: Option<i64>,
    pub events_max: Option<i64>,
}

/// The status an update sets to resolve an issue until the next release.
pub const RESOLVED_IN_NEXT_RELEASE: &str = "resolvedInNextRelease";

pub struct IssueService;

/// Derives an initial issue priority from the event level, mirroring Sentry's
/// default priority assignment (high for errors/fatal, medium for warnings,
/// low otherwise).
pub(crate) fn derive_priority(level: Option<&str>) -> &'static str {
    match level {
        Some("fatal") | Some("error") => "high",
        Some("warning") => "medium",
        Some("info") | Some("debug") => "low",
        // Missing or unrecognized level: Sentry's `_get_priority_for_group`
        // (event_manager.py:2099-2134) falls through to MEDIUM here, not
        // HIGH and not LOW.
        _ => "medium",
    }
}

/// Extracts (key, value) tag pairs from an event payload. Handles both the
/// object form (`tags: {k: v}`) and the normalized array form
/// (`tags: [[k, v]]` or `tags: [{"key": k, "value": v}]`).
///
/// Each key once, the first occurrence kept: Relay deduplicates an event's
/// tags the same way (`normalize_event_tags`), so a key sent twice counts as
/// one event carrying it, not two.
fn extract_tags(tags: Option<&serde_json::Value>) -> Vec<(String, String)> {
    let mut seen = std::collections::HashSet::new();
    let mut tags = tags.map(extract_raw_tags).unwrap_or_default();
    tags.retain(|(key, _)| seen.insert(key.clone()));
    tags
}

/// The pairs of an event's `tags` member.
fn extract_raw_tags(tags: &serde_json::Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    match tags {
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                if let Some(s) = value_to_tag_string(v) {
                    out.push((k.clone(), s));
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                if let Some(arr) = item.as_array() {
                    if arr.len() == 2
                        && let (Some(k), Some(v)) = (arr[0].as_str(), value_to_tag_string(&arr[1]))
                    {
                        out.push((k.to_string(), v));
                    }
                } else if let Some(obj) = item.as_object()
                    && let (Some(k), Some(v)) = (
                        obj.get("key").and_then(|k| k.as_str()),
                        obj.get("value").and_then(value_to_tag_string_opt),
                    )
                {
                    out.push((k.to_string(), v));
                }
            }
        }
        _ => {}
    }
    out
}

fn value_to_tag_string(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Bool(b) => Some(b.to_string()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn value_to_tag_string_opt(v: &serde_json::Value) -> Option<String> {
    value_to_tag_string(v)
}

/// Extracts a stable user identity string from an already-extracted `user`
/// sub-object (as opposed to a full event `data` blob) — split out so
/// `list_stats`'s SQL can project just `data->'user'` instead of hydrating
/// the entire event payload for every event on the issue-list hot path.
pub(crate) fn user_identity_from_user_field(user: &serde_json::Value) -> Option<String> {
    for (field, key) in [
        ("id", "id"),
        ("username", "username"),
        ("email", "email"),
        ("ip_address", "ip"),
    ] {
        if let Some(s) = user.get(field).and_then(|v| v.as_str())
            && !s.is_empty()
        {
            return Some(format!("{key}:{s}"));
        }
    }
    None
}

/// Sorts a value->count map into descending-count order (ties broken by value).
fn sort_counts(counts: HashMap<String, i64>) -> Vec<TagValueCount> {
    let mut v: Vec<TagValueCount> = counts
        .into_iter()
        .map(|(value, count)| TagValueCount { value, count })
        .collect();
    v.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
    v
}

impl IssueService {
    /// Lists issues first seen in a given release, most recently introduced first.
    /// Powers the "New Issues" section of a release detail page.
    pub async fn top_issues_for_release(
        pool: &DbPool,
        project_id: i32,
        release: &str,
        limit: i64,
    ) -> AppResult<Vec<Issue>> {
        let issues = sqlx::query_as::<_, Issue>(
            r#"
            SELECT * FROM issues
            WHERE project_id = $1 AND first_release = $2 AND issue_category = 'error'
            ORDER BY first_seen DESC
            LIMIT $3
            "#,
        )
        .bind(project_id)
        .bind(release)
        .bind(limit)
        .fetch_all(pool)
        .await?;

        Ok(issues)
    }

    /// Lists issues with offset-based pagination
    ///
    /// Returns (issues, total_count) where total_count is the total matching issues.
    #[allow(clippy::too_many_arguments)]
    pub async fn list_offset(
        pool: &DbPool,
        projects: &ProjectScope,
        sort: IssueSort,
        order: SortOrder,
        filter: IssueFilter,
        category: IssueCategory,
        page: i64,
        per_page: i64,
        search: Option<&str>,
        scope: Scope<'_>,
        filters: &IssueFilters,
    ) -> AppResult<(Vec<Issue>, i64)> {
        crate::pagination::page(page)?;
        crate::pagination::per_page(per_page)?;
        let offset = crate::pagination::offset(page, per_page);

        let order_clause = match (sort, order) {
            (IssueSort::DigestOrder, SortOrder::Desc) => "digest_order DESC, id DESC",
            (IssueSort::DigestOrder, SortOrder::Asc) => "digest_order ASC, id ASC",
            (IssueSort::LastSeen, SortOrder::Desc) => "last_seen DESC, id DESC",
            (IssueSort::LastSeen, SortOrder::Asc) => "last_seen ASC, id ASC",
            (IssueSort::EventCount, SortOrder::Desc) => "digested_event_count DESC, id DESC",
            (IssueSort::EventCount, SortOrder::Asc) => "digested_event_count ASC, id ASC",
            (IssueSort::FirstSeen, SortOrder::Desc) => "first_seen DESC, id DESC",
            (IssueSort::FirstSeen, SortOrder::Asc) => "first_seen ASC, id ASC",
            (IssueSort::Priority, SortOrder::Desc) => {
                "CASE priority WHEN 'high' THEN 3 WHEN 'medium' THEN 2 WHEN 'low' THEN 1 \
                 ELSE 0 END DESC, last_seen DESC, id DESC"
            }
            (IssueSort::Priority, SortOrder::Asc) => {
                "CASE priority WHEN 'high' THEN 3 WHEN 'medium' THEN 2 WHEN 'low' THEN 1 \
                 ELSE 0 END ASC, last_seen DESC, id DESC"
            }
        };

        Self::list_window(
            pool,
            projects,
            order_clause,
            filter,
            category,
            offset,
            per_page,
            search,
            scope,
            filters,
        )
        .await
    }

    /// One window of the issues of `projects`: `filter`, `category`, `search`
    /// and `scope` as in [`Self::list_offset`], ordered by a trusted
    /// `order_clause`.
    ///
    /// Returns (issues, total_count) where total_count is the total matching issues.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn list_window(
        pool: &DbPool,
        projects: &ProjectScope,
        order_clause: &str,
        filter: IssueFilter,
        category: IssueCategory,
        offset: i64,
        per_page: i64,
        search: Option<&str>,
        scope: Scope<'_>,
        filters: &IssueFilters,
    ) -> AppResult<(Vec<Issue>, i64)> {
        let status_clause = filter_clause(filter, category, projects);
        // Bound from `$1`, in order.
        let mut binds: Vec<String> = Vec::new();

        // In an environment, only the issues seen there, with that
        // environment's first/last seen and count (Sentry's
        // `GroupEnvironment` and `__seen_stats_impl`). The rows read as
        // `issues`, so every clause below applies unchanged.
        // In several, an issue is listed once with its numbers added up
        // across them.
        let env_param = scope.environments().map(|envs| {
            binds.push(envs);
            binds.len()
        });
        let source = match env_param {
            Some(n) => format!(
                "(SELECT {ENV_SCOPED_COLUMNS} FROM issues i \
                 JOIN issue_environments e ON e.issue_id = i.id \
                 WHERE {} AND {} GROUP BY i.id) AS issues",
                project_clause("e.project_id", projects),
                in_list("e.environment", n)
            ),
            None => "issues".to_string(),
        };

        // Normalize the search term into a case-insensitive LIKE pattern (works
        // on both Postgres and SQLite, unlike Postgres-only ILIKE). Literal
        // `%`/`_`/`\` in the user's term are escaped first so they match
        // themselves instead of acting as LIKE wildcards (the `%` added here
        // for the prefix/suffix match are the only real wildcards).
        let pattern = search.map(str::trim).filter(|s| !s.is_empty()).map(|s| {
            let escaped = s
                .to_lowercase()
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            format!("%{}%", escaped)
        });
        // A short id (`MY-API-12`, see `Issue::short_id`) also finds its
        // issue, as Sentry's issue search does. The number is parsed, so it
        // is inlined; the slug is bound.
        let short_id = search
            .and_then(parse_short_id)
            .map(|(slug, n)| {
                binds.push(slug);
                format!(
                    "OR (digest_order = {n} AND project_id IN \
                     (SELECT id FROM projects WHERE LOWER(slug) = ${}))",
                    binds.len()
                )
            })
            .unwrap_or_default();
        let search_clause = match pattern {
            Some(pattern) => {
                binds.push(pattern);
                let n = binds.len();
                format!(
                    r#"AND (
                LOWER(calculated_type) LIKE ${n} ESCAPE '\'
                OR LOWER(calculated_value) LIKE ${n} ESCAPE '\'
                OR LOWER("transaction") LIKE ${n} ESCAPE '\'
                OR LOWER(culprit) LIKE ${n} ESCAPE '\'
                OR LOWER(last_frame_filename) LIKE ${n} ESCAPE '\'
                OR LOWER(last_frame_module) LIKE ${n} ESCAPE '\'
                OR LOWER(last_frame_function) LIKE ${n} ESCAPE '\'
                {short_id}
            )"#
                )
            }
            None => String::new(),
        };
        // In a release, only the issues that had an event in it -- in the
        // environment too when there is one: an issue seen in production on
        // 1.0 and in staging on 2.0 was never in production on 2.0.
        let release_clause = match scope.releases() {
            Some(releases) => {
                binds.push(releases);
                let env_clause = env_param
                    .map(|n| format!(" AND {}", in_list("environment", n)))
                    .unwrap_or_default();
                format!(
                    "AND id IN (SELECT issue_id FROM events \
                     WHERE {} AND {}{env_clause})",
                    project_clause("project_id", projects),
                    in_list("release", binds.len())
                )
            }
            None => String::new(),
        };
        let filter_clause = narrowing_clause(filters, &mut binds);
        let from = format!(
            "FROM {source} WHERE {status_clause} {search_clause} {release_clause} {filter_clause}"
        );

        let count_query = format!("SELECT COUNT(*) {from}");
        let mut count = sqlx::query_as::<_, (i64,)>(sqlx::AssertSqlSafe(&*count_query));
        for b in &binds {
            count = count.bind(b);
        }
        let total_count = count.fetch_one(pool).await?;

        let select_query = format!(
            "SELECT * {from} ORDER BY {order_clause} LIMIT ${} OFFSET ${}",
            binds.len() + 1,
            binds.len() + 2
        );
        let mut select = sqlx::query_as::<_, Issue>(sqlx::AssertSqlSafe(&*select_query));
        for b in &binds {
            select = select.bind(b);
        }
        let issues = select.bind(per_page).bind(offset).fetch_all(pool).await?;

        Ok((issues, total_count.0))
    }

    /// The environments a project has seen, by name: its issues', and its
    /// sessions' -- a healthy environment has sessions and no issue at all.
    /// Sentry's environments are the project's, not its issues'.
    ///
    /// Logs' environments are read by stepping from one name to the next
    /// along `idx_logs_project_environment`: one index seek per environment,
    /// where a plain `SELECT` would read one entry per log.
    pub async fn environments(pool: &DbPool, project_id: i32) -> AppResult<Vec<String>> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "WITH RECURSIVE log_env(environment) AS ( \
               SELECT MIN(environment) FROM logs WHERE project_id = $1 \
               UNION ALL \
               SELECT (SELECT MIN(environment) FROM logs \
                       WHERE project_id = $1 AND environment > log_env.environment) \
               FROM log_env WHERE log_env.environment IS NOT NULL \
             ) \
             SELECT environment FROM issue_environments WHERE project_id = $1 \
             UNION \
             SELECT environment FROM session_counts \
             WHERE project_id = $1 AND environment <> '' \
             UNION \
             SELECT environment FROM log_env WHERE environment IS NOT NULL \
             ORDER BY environment",
        )
        .bind(project_id)
        .fetch_all(pool)
        .await?;
        Ok(rows.into_iter().map(|(env,)| env).collect())
    }

    pub async fn get_by_id(pool: &DbPool, id: Uuid) -> AppResult<Issue> {
        let issue = sqlx::query_as::<_, Issue>("SELECT * FROM issues WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("Issue {} not found", id)))?;

        Ok(issue)
    }

    /// The issue a short id (`MY-API-12`) names in `projects`, whatever its
    /// category or status: Sentry's `by_qualified_short_id`.
    pub async fn get_by_short_id(
        pool: &DbPool,
        projects: &ProjectScope,
        short_id: &str,
    ) -> AppResult<Option<Issue>> {
        let Some((slug, n)) = parse_short_id(short_id) else {
            return Ok(None);
        };
        let query = format!(
            "SELECT * FROM issues WHERE digest_order = $1 AND project_id IN \
             (SELECT id FROM projects WHERE LOWER(slug) = $2) AND {}",
            project_clause("project_id", projects)
        );
        Ok(sqlx::query_as::<_, Issue>(sqlx::AssertSqlSafe(&*query))
            .bind(n)
            .bind(slug)
            .fetch_optional(pool)
            .await?)
    }

    /// The issue, if it belongs to `project_id`. Another project's issue is
    /// the same 404 as a missing one, so ids cannot be probed across projects.
    pub async fn get_in_project(pool: &DbPool, project_id: i32, id: Uuid) -> AppResult<Issue> {
        let issue = Self::get_by_id(pool, id).await?;
        if issue.project_id != project_id {
            return Err(AppError::NotFound(format!("Issue {} not found", id)));
        }
        Ok(issue)
    }

    /// Gets an issue by its numeric id (the Sentry-compatible API's id)
    pub async fn get_by_numeric_id(pool: &DbPool, numeric_id: i64) -> AppResult<Issue> {
        let issue = sqlx::query_as::<_, Issue>("SELECT * FROM issues WHERE numeric_id = $1")
            .bind(numeric_id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("Issue {} not found", numeric_id)))?;

        Ok(issue)
    }

    /// Creates an issue for its first event, with the default category.
    pub async fn create(
        pool: &DbPool,
        project_id: i32,
        timestamp: DateTime<Utc>,
        denormalized: &DenormalizedFields,
        level: Option<&str>,
        platform: Option<&str>,
    ) -> AppResult<Issue> {
        let mut conn = pool.acquire().await?;
        let category = IssueCategory::Error.as_str();
        Self::create_in(
            &mut conn,
            project_id,
            timestamp,
            denormalized,
            level,
            platform,
            (category, category),
            None,
        )
        .await
    }

    /// Creates an issue for its first event on the caller's connection, so
    /// the digest creates it in the transaction that groups the event. The
    /// caller serialises writers per project: `digest_order` is the next one.
    /// `priority` is what its type starts at; without one, the level says.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_in(
        conn: &mut <Db as sqlx::Database>::Connection,
        project_id: i32,
        timestamp: DateTime<Utc>,
        denormalized: &DenormalizedFields,
        level: Option<&str>,
        platform: Option<&str>,
        (category, issue_type): (&str, &str),
        priority: Option<&str>,
    ) -> AppResult<Issue> {
        let max_order: Option<i32> =
            sqlx::query_scalar("SELECT MAX(digest_order) FROM issues WHERE project_id = $1")
                .bind(project_id)
                .fetch_one(&mut *conn)
                .await?;
        Ok(sqlx::query_as::<_, Issue>(sqlx::AssertSqlSafe(format!(
            r#"
            INSERT INTO issues (
                id, project_id, digest_order, first_seen, last_seen,
                digested_event_count, stored_event_count,
                calculated_type, calculated_value, "transaction",
                last_frame_filename, last_frame_module, last_frame_function,
                level, platform, status, substatus, priority, culprit, logger,
                first_release, last_release, issue_type, issue_category, numeric_id
            )
            VALUES (
                $1, $2, $3, $4, $4, 1, 1, $5, $6, $7, $8, $9, $10, $11, $12,
                'unresolved', 'new', $13, $14, $15, $16, $16, $18, $17, {NEXT_NUMERIC_ID}
            )
            RETURNING *
            "#,
        )))
        .bind(Uuid::new_v4())
        .bind(project_id)
        .bind(max_order.unwrap_or(0) + 1)
        .bind(timestamp)
        .bind(&denormalized.calculated_type)
        .bind(&denormalized.calculated_value)
        .bind(&denormalized.transaction)
        .bind(&denormalized.last_frame_filename)
        .bind(&denormalized.last_frame_module)
        .bind(&denormalized.last_frame_function)
        .bind(level)
        .bind(platform)
        .bind(priority.unwrap_or_else(|| derive_priority(level)))
        .bind(&denormalized.culprit)
        .bind(&denormalized.logger)
        .bind(&denormalized.release)
        .bind(category)
        .bind(issue_type)
        .fetch_one(&mut *conn)
        .await?)
    }

    /// Sets an issue's status. `substatus_override` takes precedence when
    /// given (e.g. a client-supplied canonical substatus), but only if it is
    /// a legal pairing with `status` (see [`substatus_valid_for_status`]);
    /// otherwise the matching default substatus for `status` is used.
    ///
    /// Leaving `resolved` removes the issue's release resolution and its
    /// `statusDetails` (Sentry's `handle_other_status_updates`); resolving
    /// an issue that already is keeps the release it was resolved in.
    ///
    /// Accepted statuses: `unresolved`, `resolved`, `ignored`.
    ///
    /// [`substatus_valid_for_status`]: crate::models::substatus_valid_for_status
    pub async fn set_status(
        pool: &DbPool,
        id: Uuid,
        status: &str,
        substatus_override: Option<&str>,
    ) -> AppResult<Issue> {
        // Write-first (UPDATE opens the tx) — deferred BEGIN deliberate, see db::begin_write.
        let mut tx = pool.begin().await?;
        let issue = Self::set_status_on(&mut tx, id, None, status, substatus_override)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("Issue {} not found", id)))?;
        repository::queue(&mut tx, id, Field::Status).await?;
        tx.commit().await?;
        Ok(issue)
    }

    /// [`Self::set_status`] on the caller's transaction, limited to
    /// `project_id` when given; `None` when no such issue.
    pub(crate) async fn set_status_on(
        conn: &mut DbConn,
        id: Uuid,
        project_id: Option<i32>,
        status: &str,
        substatus_override: Option<&str>,
    ) -> AppResult<Option<Issue>> {
        let default_substatus: Option<&str> = match status {
            crate::models::STATUS_UNRESOLVED => Some("ongoing"),
            crate::models::STATUS_RESOLVED => None,
            crate::models::STATUS_IGNORED => Some("archived_forever"),
            other => {
                return Err(AppError::Validation(format!("Invalid status: {}", other)));
            }
        };
        let substatus = match substatus_override {
            Some(s) if crate::models::substatus_valid_for_status(status, s) => Some(s),
            Some(s) => {
                return Err(AppError::Validation(format!(
                    "substatus '{}' is not valid for status '{}'",
                    s, status
                )));
            }
            None => default_substatus,
        };

        let issue = sqlx::query_as::<_, Issue>(
            r#"
            UPDATE issues
            SET status = $2, substatus = $3,
                status_details = CASE WHEN status = 'resolved' AND $5
                                      THEN status_details ELSE '{}' END
            WHERE id = $1 AND ($4 IS NULL OR project_id = $4)
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(status)
        .bind(substatus)
        .bind(project_id)
        .bind(status == crate::models::STATUS_RESOLVED)
        .fetch_optional(&mut *conn)
        .await?;
        if issue.is_some() && status != crate::models::STATUS_RESOLVED {
            ResolutionService::delete(conn, &[id]).await?;
        }
        // Any change of status ends a snooze; a new one is saved after.
        if issue.is_some() {
            crate::services::snooze::SnoozeService::delete(conn, id).await?;
        }
        // Sentry's `handle_archived_until_escalating`.
        if substatus == Some(crate::models::issue::SUBSTATUS_ARCHIVED_UNTIL_ESCALATING)
            && issue.is_some()
        {
            crate::services::escalation::EscalationService::save_forecast(conn, id, Utc::now())
                .await?;
        }
        Ok(issue)
    }

    /// Archives an issue until `snooze`'s condition is met (Sentry's
    /// `handle_ignored`), in `project_id` when given.
    async fn snooze_on(
        conn: &mut DbConn,
        id: Uuid,
        project_id: Option<i32>,
        snooze: crate::models::snooze::SnoozeRequest,
    ) -> AppResult<Option<Issue>> {
        let issue = Self::set_status_on(
            conn,
            id,
            project_id,
            crate::models::STATUS_IGNORED,
            Some(crate::models::issue::SUBSTATUS_ARCHIVED_UNTIL_CONDITION_MET),
        )
        .await?;
        if issue.is_some() {
            crate::services::snooze::SnoozeService::save(conn, id, snooze, Utc::now()).await?;
        }
        Ok(issue)
    }

    /// Marks an issue as resolved
    pub async fn resolve(pool: &DbPool, id: Uuid) -> AppResult<Issue> {
        Self::set_status(pool, id, crate::models::STATUS_RESOLVED, None).await
    }

    /// Auto resolve (Sentry's `auto_resolve_project_issues`): resolves, in
    /// every project with a `resolve_age`, the unresolved errors and
    /// performance issues (never a feedback) last seen that many hours
    /// before `now`, `batch` per transaction so the write lock is never held
    /// for long. Returns how many it resolved.
    pub async fn resolve_by_age(pool: &DbPool, now: DateTime<Utc>, batch: i64) -> AppResult<u64> {
        let projects: Vec<(i32, i64)> =
            sqlx::query_as("SELECT id, resolve_age FROM projects WHERE resolve_age IS NOT NULL AND deleted_at IS NULL")
                .fetch_all(pool)
                .await?;
        let mut resolved = 0;
        for (project_id, age) in projects {
            let cutoff = now - chrono::Duration::hours(age);
            // Reopened by hand since the cutoff: it gets a full age again.
            // Each batch rechecks the project: deleted, or its age changed
            // mid-run, it waits for the next run and its current setting.
            // The outer status and last_seen repeat the subquery's on
            // purpose: under Postgres' READ COMMITTED only they are rechecked
            // against a row a new event or an archive changed meanwhile.
            let sql = format!(
                "UPDATE issues SET status = 'resolved', substatus = NULL, status_details = '{{}}' \
                 WHERE status = 'unresolved' AND {} AND id IN (SELECT id FROM issues \
                     WHERE project_id = $1 AND status = 'unresolved' \
                     AND issue_category IN ('error', 'performance', 'frontend') \
                     AND issue_type <> 'uptime_domain_failure' \
                     AND EXISTS (SELECT 1 FROM projects p WHERE p.id = $1 AND p.deleted_at IS NULL \
                         AND p.resolve_age = $4) \
                     AND {} AND NOT EXISTS (SELECT 1 FROM issue_activity a \
                         WHERE a.issue_id = issues.id AND a.type = 'set_status' \
                         AND a.data LIKE '%\"status\":\"unresolved\"%' AND {}) \
                     LIMIT $3) \
                 RETURNING id",
                compare_utc("last_seen", "<", 2),
                compare_utc("last_seen", "<", 2),
                compare_utc("a.created_at", ">=", 2),
            );
            let data = serde_json::json!({ "age": age }).to_string();
            loop {
                let mut tx = pool.begin().await?;
                let ids: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(&*sql))
                    .bind(project_id)
                    .bind(cutoff)
                    .bind(batch)
                    .bind(age)
                    .fetch_all(&mut *tx)
                    .await?;
                for &id in &ids {
                    IssueSocialService::add_activity_on(
                        &mut tx,
                        id,
                        None,
                        "set_resolved_by_age",
                        &data,
                    )
                    .await?;
                    repository::queue(&mut tx, id, Field::Status).await?;
                }
                tx.commit().await?;
                // Synced in the background, so a slow provider never holds up
                // the next batch or project; one batch at a time, one issue at
                // a time, so a large backlog never floods a provider.
                static SYNC: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
                let synced = ids.clone();
                let sync_pool = pool.clone();
                repository::spawn("status sync", async move {
                    let _turn = SYNC.acquire().await;
                    for id in synced {
                        if let Err(error) = repository::mirror_status(sync_pool.clone(), id).await {
                            log::warn!("repository status sync failed: {error}");
                        }
                    }
                    Ok(())
                });
                resolved += ids.len() as u64;
                if (ids.len() as i64) < batch {
                    break;
                }
            }
        }
        Ok(resolved)
    }

    /// Reopens an issue
    pub async fn unresolve(pool: &DbPool, id: Uuid) -> AppResult<Issue> {
        Self::set_status(pool, id, crate::models::STATUS_UNRESOLVED, None).await
    }

    /// Mutes (ignores) an issue
    pub async fn mute(pool: &DbPool, id: Uuid) -> AppResult<Issue> {
        Self::set_status(pool, id, crate::models::STATUS_IGNORED, None).await
    }

    /// Unmutes an issue (back to unresolved)
    pub async fn unmute(pool: &DbPool, id: Uuid) -> AppResult<Issue> {
        Self::set_status(pool, id, crate::models::STATUS_UNRESOLVED, None).await
    }

    /// Resolves an issue in a release (Sentry's `handle_resolve_in_release`),
    /// recording it in the activity. An issue that is already resolved is
    /// left as it is, as Sentry skips it. Returns the issue as it stands and
    /// whether it changed.
    pub async fn resolve_in(
        pool: &DbPool,
        id: Uuid,
        target: ResolveTarget<'_>,
        user_id: Option<i32>,
    ) -> AppResult<(Issue, bool)> {
        let issue = Self::get_by_id(pool, id).await?;
        // Reads the releases before it writes.
        let mut tx = crate::db::begin_write(pool).await?;
        ResolutionService::lock_project(&mut tx, issue.project_id).await?;
        let releases = ResolutionService::project_releases(&mut tx, issue.project_id).await?;
        let resolved = Self::resolve_in_on(
            &mut tx,
            &releases,
            id,
            issue.project_id,
            target,
            user_id,
            false,
        )
        .await?;
        if resolved.is_some() {
            repository::queue(&mut tx, id, Field::Status).await?;
        }
        tx.commit().await?;
        Ok(match resolved {
            Some(resolved) => (resolved, true),
            // Resolved meanwhile, or already: the issue as it stands now.
            None => (Self::get_by_id(pool, id).await?, false),
        })
    }

    /// [`Self::resolve_in`] on the caller's transaction against the
    /// project's `releases`: `None` when the issue is not in `project_id` or
    /// was already resolved. The target is validated first, so a refused one
    /// changes nothing. `bulk` marks the activity as one of several issues.
    async fn resolve_in_on(
        conn: &mut DbConn,
        releases: &ProjectReleases,
        id: Uuid,
        project_id: i32,
        target: ResolveTarget<'_>,
        user_id: Option<i32>,
        bulk: bool,
    ) -> AppResult<Option<Issue>> {
        resolution::target_release(releases, target)
            .map_err(|message| AppError::Validation(message.to_string()))?;
        let Some(mut issue) = sqlx::query_as::<_, Issue>(
            r#"
            UPDATE issues SET status = 'resolved', substatus = NULL, status_details = '{}'
            WHERE id = $1 AND project_id = $2 AND status <> 'resolved'
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(project_id)
        .fetch_optional(&mut *conn)
        .await?
        else {
            return Ok(None);
        };
        let current = Self::latest_release_seen(conn, &issue).await?;
        let mut decision = resolution::decide(releases, target, &current)
            .map_err(|message| AppError::Validation(message.to_string()))?;
        if bulk {
            decision.activity_data["bulk"] = true.into();
        }
        match &decision.plan {
            Some(plan) => {
                ResolutionService::write(conn, id, project_id, plan, user_id).await?;
                issue.status_details =
                    resolution::status_details(Some(plan.kind), &plan.release.version);
            }
            None => ResolutionService::delete(conn, &[id]).await?,
        }
        ResolutionService::record_activity(conn, id, user_id, &decision.activity_data).await?;
        Ok(Some(issue))
    }

    /// Sets an issue's priority (low/medium/high).
    pub async fn set_priority(pool: &DbPool, id: Uuid, priority: &str) -> AppResult<Issue> {
        if !matches!(priority, "low" | "medium" | "high") {
            return Err(AppError::Validation(format!(
                "Invalid priority: {}",
                priority
            )));
        }
        sqlx::query_as::<_, Issue>(
            "UPDATE issues SET priority = $2, priority_locked_at = $3 WHERE id = $1 RETURNING *",
        )
        .bind(id)
        .bind(priority)
        .bind(Utc::now())
        .fetch_one(pool)
        .await
        .map_err(|error| match error {
            sqlx::Error::RowNotFound => AppError::NotFound(format!("Issue {} not found", id)),
            other => other.into(),
        })
    }

    /// Assigns an issue to a user (or clears the assignment when `None`).
    pub async fn assign(
        pool: &DbPool,
        id: Uuid,
        assigned_to: Option<i32>,
        assignee_type: Option<&str>,
    ) -> AppResult<Issue> {
        let mut tx = pool.begin().await?;
        let issue = sqlx::query_as::<_, Issue>(
            "UPDATE issues SET assigned_to = $2, assignee_type = $3 WHERE id = $1 RETURNING *",
        )
        .bind(id)
        .bind(assigned_to)
        .bind(assignee_type)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Issue {} not found", id)))?;
        repository::queue(&mut tx, id, Field::Assignee).await?;
        tx.commit().await?;
        Ok(issue)
    }

    /// Lists the grouping hashes that map to an issue.
    pub async fn list_hashes(pool: &DbPool, issue_id: Uuid) -> AppResult<Vec<Grouping>> {
        let hashes = sqlx::query_as::<_, Grouping>(
            "SELECT * FROM groupings WHERE issue_id = $1 ORDER BY id ASC",
        )
        .bind(issue_id)
        .fetch_all(pool)
        .await?;
        Ok(hashes)
    }

    /// The release of the issue's newest event by timestamp that has a
    /// release row: Sentry's `GroupRelease` with the highest `last_seen`
    /// (`get_current_release_version_of_group`). An event that arrives late
    /// from an older build does not make that build current. With no such
    /// event left (retention), the issue's last release.
    async fn latest_release_seen(conn: &mut DbConn, issue: &Issue) -> AppResult<String> {
        let latest: Option<(String,)> = sqlx::query_as(
            r#"
            SELECT e.release FROM events e
            JOIN releases r ON r.project_id = e.project_id AND r.version = e.release
            WHERE e.issue_id = $1 AND e.release <> ''
            ORDER BY e.timestamp DESC, e.id DESC
            LIMIT 1
            "#,
        )
        .bind(issue.id)
        .fetch_optional(&mut *conn)
        .await?;
        Ok(latest.map_or_else(|| issue.last_release.clone(), |(release,)| release))
    }

    /// Sets an issue's status the way a person does: recorded in its
    /// activity and mirrored to the repository issues linked to it. Resolving
    /// an issue that is already resolved changes nothing, as in Sentry.
    pub async fn change_status(
        pool: &DbPool,
        id: Uuid,
        change: StatusChange<'_>,
        user_id: Option<i32>,
    ) -> AppResult<Issue> {
        let issue = match change {
            StatusChange::ResolveIn(target) => {
                let (issue, changed) = Self::resolve_in(pool, id, target, user_id).await?;
                if !changed {
                    return Ok(issue);
                }
                issue
            }
            StatusChange::Snooze(snooze) => {
                let mut tx = pool.begin().await?;
                Self::snooze_on(&mut tx, id, None, snooze)
                    .await?
                    .ok_or_else(|| AppError::NotFound(format!("Issue {} not found", id)))?;
                IssueSocialService::record_status_change_on(
                    &mut tx,
                    id,
                    user_id,
                    crate::models::STATUS_IGNORED,
                )
                .await?;
                repository::queue(&mut tx, id, Field::Status).await?;
                tx.commit().await?;
                Self::get_by_id(pool, id).await?
            }
            StatusChange::Set(status, substatus) => {
                let before = Self::get_by_id(pool, id).await?;
                if status == crate::models::STATUS_RESOLVED && before.is_resolved() {
                    return Ok(before);
                }
                // The change and its activity together, so a failed insert
                // leaves the issue as it was for a retry.
                // Write-first (UPDATE opens the tx) — deferred BEGIN deliberate, see db::begin_write.
                let mut tx = pool.begin().await?;
                let issue = Self::set_status_on(&mut tx, id, None, status, substatus)
                    .await?
                    .ok_or_else(|| AppError::NotFound(format!("Issue {} not found", id)))?;
                IssueSocialService::record_status_change_on(&mut tx, id, user_id, status).await?;
                repository::queue(&mut tx, id, Field::Status).await?;
                tx.commit().await?;
                issue
            }
        };
        repository::spawn("status sync", repository::mirror_status(pool.clone(), id));
        Ok(issue)
    }

    /// The bulk form of [`Self::change_status`] and of setting the priority:
    /// both in one transaction, so a request that sets both never leaves
    /// issues with the new status but the old priority. Ids of other projects
    /// are skipped. Returns the number of issues updated.
    pub async fn bulk_update(
        pool: &DbPool,
        project_id: i32,
        ids: &[Uuid],
        change: Option<StatusChange<'_>>,
        priority: Option<&str>,
        user_id: Option<i32>,
    ) -> AppResult<u64> {
        // Resolving in a release reads the project's releases first.
        let mut tx = crate::db::begin_write(pool).await?;
        // The project before the issues, in the digest's order.
        if let Some(StatusChange::ResolveIn(_)) = change {
            ResolutionService::lock_project(&mut tx, project_id).await?;
        }
        // The issues first, in id order, as `ResolutionService::clear_expired`
        // locks them: in request order the two deadlock on Postgres.
        #[cfg(feature = "postgres")]
        if !ids.is_empty() {
            let mut lock = QueryBuilder::<Db>::new("SELECT id FROM issues WHERE project_id = ");
            lock.push_bind(project_id).push(" AND id IN (");
            let mut list = lock.separated(", ");
            for id in ids {
                list.push_bind(*id);
            }
            lock.push(") ORDER BY id FOR NO KEY UPDATE");
            lock.build().execute(&mut *tx).await?;
        }
        let mut updated = 0u64;
        if let Some(change) = change {
            updated = Self::bulk_set_status(&mut tx, project_id, ids, change, user_id).await?;
        }
        if let Some(priority) = priority {
            let priority_updated =
                Self::bulk_set_priority(&mut tx, project_id, ids, priority).await?;
            // Every issue the priority reached was updated, including those
            // a resolve skipped as already resolved.
            updated = updated.max(priority_updated);
        }
        tx.commit().await?;

        if change.is_some() {
            for &id in ids {
                let pool = pool.clone();
                repository::spawn("status sync", async move {
                    if Self::get_by_id(&pool, id).await?.project_id == project_id {
                        repository::mirror_status(pool, id).await?;
                    }
                    Ok(())
                });
            }
        }
        Ok(updated)
    }

    /// Bulk-sets the status of multiple issues in one project, recording
    /// each change in the issue's activity. Issues already resolved are
    /// skipped by a resolve, as Sentry skips them. Returns the number of
    /// issues updated.
    pub async fn bulk_set_status(
        tx: &mut sqlx::Transaction<'_, Db>,
        project_id: i32,
        ids: &[Uuid],
        change: StatusChange<'_>,
        user_id: Option<i32>,
    ) -> AppResult<u64> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut updated = 0u64;
        match change {
            StatusChange::ResolveIn(target) => {
                ResolutionService::lock_project(tx, project_id).await?;
                let releases = ResolutionService::project_releases(tx, project_id).await?;
                // Refused once for all of them, before any is changed.
                resolution::target_release(&releases, target)
                    .map_err(|message| AppError::Validation(message.to_string()))?;
                // Sentry's `is_bulk`: more than one of the project's issues.
                let mut count =
                    QueryBuilder::<Db>::new("SELECT COUNT(*) FROM issues WHERE project_id = ");
                count.push_bind(project_id).push(" AND id IN (");
                let mut list = count.separated(", ");
                for id in ids {
                    list.push_bind(*id);
                }
                count.push(")");
                let in_project: i64 = count.build_query_scalar().fetch_one(&mut **tx).await?;
                let bulk = in_project > 1;
                for &id in ids {
                    if Self::resolve_in_on(tx, &releases, id, project_id, target, user_id, bulk)
                        .await?
                        .is_some()
                    {
                        repository::queue(tx, id, Field::Status).await?;
                        updated += 1;
                    }
                }
            }
            StatusChange::Snooze(snooze) => {
                for &id in ids {
                    if Self::snooze_on(tx, id, Some(project_id), snooze)
                        .await?
                        .is_some()
                    {
                        IssueSocialService::record_status_change_on(
                            tx,
                            id,
                            user_id,
                            crate::models::STATUS_IGNORED,
                        )
                        .await?;
                        repository::queue(tx, id, Field::Status).await?;
                        updated += 1;
                    }
                }
            }
            StatusChange::Set(status, substatus) => {
                for &id in ids {
                    if status == crate::models::STATUS_RESOLVED {
                        let resolved: Option<(String,)> = sqlx::query_as(
                            "SELECT status FROM issues WHERE id = $1 AND project_id = $2",
                        )
                        .bind(id)
                        .bind(project_id)
                        .fetch_optional(&mut **tx)
                        .await?;
                        if resolved.is_some_and(|(s,)| s == crate::models::STATUS_RESOLVED) {
                            continue;
                        }
                    }
                    if Self::set_status_on(tx, id, Some(project_id), status, substatus)
                        .await?
                        .is_some()
                    {
                        IssueSocialService::record_status_change_on(tx, id, user_id, status)
                            .await?;
                        repository::queue(tx, id, Field::Status).await?;
                        updated += 1;
                    }
                }
            }
        }
        Ok(updated)
    }

    /// Bulk-sets the priority of multiple issues in one project, in a single
    /// query. Ids that don't exist or belong to another project are silently
    /// not counted, matching [`bulk_set_status`]'s semantics.
    ///
    /// Takes an open transaction so [`Self::bulk_update`] commits it together
    /// with the status.
    ///
    /// [`bulk_set_status`]: Self::bulk_set_status
    pub async fn bulk_set_priority(
        tx: &mut sqlx::Transaction<'_, Db>,
        project_id: i32,
        ids: &[Uuid],
        priority: &str,
    ) -> AppResult<u64> {
        if !matches!(priority, "low" | "medium" | "high") {
            return Err(AppError::Validation(format!(
                "Invalid priority: {}",
                priority
            )));
        }
        if ids.is_empty() {
            return Ok(0);
        }

        let mut qb = QueryBuilder::new("UPDATE issues SET priority = ");
        qb.push_bind(priority);
        qb.push(", priority_locked_at = ");
        qb.push_bind(Utc::now());
        qb.push(" WHERE project_id = ");
        qb.push_bind(project_id);
        qb.push(" AND id IN (");
        let mut sep = qb.separated(", ");
        for id in ids {
            sep.push_bind(*id);
        }
        qb.push(")");
        Ok(qb.build().execute(&mut **tx).await?.rows_affected())
    }

    /// Bulk-deletes multiple issues in one project. Returns the number deleted.
    ///
    /// Not atomic: each issue is deleted independently (reusing [`delete`],
    /// whose postgres/sqlite paths differ enough that wrapping the whole loop
    /// in one transaction isn't safe to do generically here). If a delete
    /// fails partway through, the ids processed so far are already gone and
    /// the caller only learns the count actually deleted, not which ones.
    pub async fn bulk_delete(
        pool: &DbPool,
        project_id: i32,
        ids: &[Uuid],
        errors: &crate::digest::processors::ErrorProcessor,
    ) -> AppResult<u64> {
        let mut deleted = 0u64;
        for id in ids {
            // Reuse the single-issue delete so project counters stay consistent.
            // Skip rows belonging to other projects.
            let belongs: Option<(i32,)> =
                sqlx::query_as("SELECT project_id FROM issues WHERE id = $1")
                    .bind(id)
                    .fetch_optional(pool)
                    .await?;
            if belongs.map(|(p,)| p) != Some(project_id) {
                continue;
            }
            Self::delete(pool, *id, errors).await?;
            deleted += 1;
        }
        Ok(deleted)
    }

    /// Deletes every issue in the project matching `filter`, with their events
    /// (CASCADE), in one statement rather than one round trip per issue.
    pub async fn delete_by_filter(
        pool: &DbPool,
        project_id: i32,
        filter: IssueFilter,
    ) -> AppResult<u64> {
        // `filter_clause` returns fixed SQL with the project id written in.
        // Bulk deletes act on the error list, never on feedback.
        let clause = filter_clause(
            filter,
            IssueCategory::Error,
            &ProjectScope::Only(vec![project_id]),
        );

        #[cfg(feature = "postgres")]
        let deleted = {
            let query = format!(
                "WITH deleted AS (
                    DELETE FROM issues WHERE {clause}
                    RETURNING stored_event_count, digested_event_count
                ), totals AS (
                    SELECT COUNT(*) AS issues,
                           COALESCE(SUM(stored_event_count), 0) AS stored,
                           COALESCE(SUM(digested_event_count), 0) AS digested
                    FROM deleted
                ), updated AS (
                    UPDATE projects SET
                        stored_event_count   = GREATEST(0, projects.stored_event_count   - totals.stored),
                        digested_event_count = GREATEST(0, projects.digested_event_count - totals.digested)
                    FROM totals
                    WHERE projects.id = $1
                )
                -- Count from `totals`, not the UPDATE: an admin can target a
                -- project id with no row, which must be 0 deleted, not an error.
                SELECT issues FROM totals"
            );
            let issues: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(&*query))
                .bind(project_id)
                .fetch_one(pool)
                .await?;
            issues as u64
        };

        #[cfg(feature = "sqlite")]
        let deleted = {
            // Same reason as `delete`: read-then-write needs BEGIN IMMEDIATE.
            let mut tx = crate::db::begin_write(pool).await?;
            let totals = format!(
                "SELECT COALESCE(SUM(stored_event_count), 0), COALESCE(SUM(digested_event_count), 0)
                 FROM issues WHERE {clause}"
            );
            let (stored, digested): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(&*totals))
                .fetch_one(&mut *tx)
                .await?;
            let delete = format!("DELETE FROM issues WHERE {clause}");
            let deleted = sqlx::query(sqlx::AssertSqlSafe(&*delete))
                .execute(&mut *tx)
                .await?
                .rows_affected();
            sqlx::query(
                "UPDATE projects SET
                    stored_event_count    = MAX(0, stored_event_count    - $1),
                    digested_event_count  = MAX(0, digested_event_count  - $2)
                WHERE id = $3",
            )
            .bind(stored)
            .bind(digested)
            .bind(project_id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            deleted
        };

        Ok(deleted)
    }

    /// Aggregates the distinct values (with counts) for a single tag key across
    /// an issue's recent events. Dialect-safe: reads each event's `tags` and
    /// counts them in Rust.
    pub async fn tag_values(
        pool: &DbPool,
        issue_id: Uuid,
        key: &str,
    ) -> AppResult<Vec<IssueTagValue>> {
        // Only the member of a row in the old format, never the whole
        // payload: an event can be megabytes.
        let sql = format!(
            "SELECT id, {}, timestamp, payload FROM events WHERE issue_id = $1 ORDER BY digested_at DESC LIMIT $2",
            json_member("data", &["tags"])
        );
        type Row = (
            Uuid,
            Option<serde_json::Value>,
            DateTime<Utc>,
            Option<Vec<u8>>,
        );
        let dictionaries = payload::decoders(pool, Column::Events).await?;
        let mut decompress = Decompress::new(&dictionaries)?;
        let mut stream = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql))
            .bind(issue_id)
            .bind(AGGREGATE_SCAN_CAP)
            .fetch(pool);
        let mut rows = Vec::new();
        while let Some((id, tags, timestamp, payload)) = stream.try_next().await? {
            let tags = match payload {
                None => tags,
                Some(bytes) => match compressed_members(&mut decompress, id, &bytes) {
                    Some(members) => members.tags,
                    None => continue,
                },
            };
            rows.push((tags, timestamp));
        }

        struct Acc {
            count: i64,
            first_seen: DateTime<Utc>,
            last_seen: DateTime<Utc>,
        }
        let mut acc: HashMap<String, Acc> = HashMap::new();
        for (tags, timestamp) in &rows {
            for (k, v) in extract_tags(tags.as_ref()) {
                if k != key {
                    continue;
                }
                acc.entry(v)
                    .and_modify(|a| {
                        a.count += 1;
                        a.first_seen = a.first_seen.min(*timestamp);
                        a.last_seen = a.last_seen.max(*timestamp);
                    })
                    .or_insert(Acc {
                        count: 1,
                        first_seen: *timestamp,
                        last_seen: *timestamp,
                    });
            }
        }

        let mut values: Vec<IssueTagValue> = acc
            .into_iter()
            .map(|(value, a)| IssueTagValue {
                key: key.to_string(),
                name: key.to_string(),
                value,
                count: a.count,
                first_seen: a.first_seen,
                last_seen: a.last_seen,
            })
            .collect();
        values.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
        Ok(values)
    }

    /// Computes per-issue aggregates (unique user count + top tags) from a
    /// capped scan of recent events. Dialect-safe.
    ///
    /// The user comes from `data.user`, not `user_identity`: that column is
    /// only filled for events digested since it was added.
    pub async fn aggregates(pool: &DbPool, issue_id: Uuid) -> AppResult<IssueAggregates> {
        let sql = format!(
            "SELECT id, {}, {}, payload FROM events WHERE issue_id = $1 ORDER BY digested_at DESC LIMIT $2",
            json_member("data", &["tags"]),
            json_member("data", &["user"])
        );
        type Row = (
            Uuid,
            Option<serde_json::Value>,
            Option<serde_json::Value>,
            Option<Vec<u8>>,
        );
        let dictionaries = payload::decoders(pool, Column::Events).await?;
        let mut decompress = Decompress::new(&dictionaries)?;
        let mut stream = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql))
            .bind(issue_id)
            .bind(AGGREGATE_SCAN_CAP)
            .fetch(pool);
        let mut rows = Vec::new();
        while let Some((id, tags, user, payload)) = stream.try_next().await? {
            rows.push(match payload {
                None => (tags, user),
                Some(bytes) => match compressed_members(&mut decompress, id, &bytes) {
                    Some(members) => (members.tags, members.user),
                    None => continue,
                },
            });
        }

        let mut tag_counts: HashMap<String, HashMap<String, i64>> = HashMap::new();
        let mut users: std::collections::HashSet<String> = std::collections::HashSet::new();

        for (tags, user) in &rows {
            for (k, v) in extract_tags(tags.as_ref()) {
                *tag_counts.entry(k).or_default().entry(v).or_insert(0) += 1;
            }
            if let Some(id) = user.as_ref().and_then(user_identity_from_user_field) {
                users.insert(id);
            }
        }

        let mut tags: Vec<TagSummary> = tag_counts
            .into_iter()
            .map(|(key, values)| {
                let total_values = values.values().sum::<i64>().max(0) as usize;
                let mut top_values = sort_counts(values);
                top_values.truncate(10);
                TagSummary {
                    key,
                    total_values,
                    top_values,
                }
            })
            .collect();
        tags.sort_by(|a, b| a.key.cmp(&b.key));

        Ok(IssueAggregates {
            user_count: users.len() as i64,
            tags,
        })
    }

    /// Event counts of each issue in the last `segments` buckets of `interval`
    /// seconds, oldest first, as `[bucket_start_unix, count]`: Sentry's issue
    /// stats series, whose buckets are aligned to the epoch
    /// (`tsdb/base.py::normalize_to_epoch`) and end at the current one.
    pub async fn event_series(
        pool: &DbPool,
        issue_ids: &[Uuid],
        segments: i64,
        interval: i64,
        environment: Option<&str>,
    ) -> AppResult<HashMap<Uuid, Vec<[i64; 2]>>> {
        let last = Utc::now().timestamp() / interval * interval;
        let first = last - (segments - 1) * interval;
        let first_dt = DateTime::<Utc>::from_timestamp(first, 0).unwrap_or_else(Utc::now);

        let mut out: HashMap<Uuid, Vec<[i64; 2]>> = issue_ids
            .iter()
            .map(|id| {
                let series = (0..segments).map(|i| [first + i * interval, 0]).collect();
                (*id, series)
            })
            .collect();
        if issue_ids.is_empty() {
            return Ok(out);
        }

        let mut qb = QueryBuilder::new(format!(
            "SELECT issue_id, {} AS bucket, COUNT(*) FROM events WHERE issue_id IN (",
            bucket("timestamp", interval)
        ));
        let mut sep = qb.separated(", ");
        for id in issue_ids {
            sep.push_bind(*id);
        }
        qb.push(") AND ");
        push_compare_utc(&mut qb, "timestamp", ">=", first_dt);
        if let Some(env) = environment {
            qb.push(" AND environment = ");
            qb.push_bind(env);
        }
        qb.push(" GROUP BY issue_id, bucket");
        let rows: Vec<(Uuid, i64, i64)> = qb.build_query_as().fetch_all(pool).await?;

        for (issue_id, bucket, count) in rows {
            let idx = (bucket - first) / interval;
            if let Some(slot) = out
                .get_mut(&issue_id)
                .and_then(|series| series.get_mut(idx as usize))
            {
                slot[1] = count;
            }
        }
        Ok(out)
    }

    /// Each feedback issue's `contexts.feedback`, from its one event.
    pub async fn feedback_contexts(
        pool: &DbPool,
        issue_ids: &[Uuid],
    ) -> AppResult<HashMap<Uuid, serde_json::Value>> {
        if issue_ids.is_empty() {
            return Ok(HashMap::new());
        }
        // Only the context, not the whole event: a feedback event is small,
        // but this runs once per page of up to 100.
        let mut qb = QueryBuilder::new(format!(
            "SELECT issue_id, id, {}, payload FROM events WHERE issue_id IN (",
            json_member("data", &["contexts", "feedback"])
        ));
        let mut sep = qb.separated(", ");
        for id in issue_ids {
            sep.push_bind(*id);
        }
        qb.push(")");
        let dictionaries = payload::decoders(pool, Column::Events).await?;
        let mut decompress = Decompress::new(&dictionaries)?;
        let mut stream = qb
            .build_query_as::<(Uuid, Uuid, Option<serde_json::Value>, Option<Vec<u8>>)>()
            .fetch(pool);

        let mut contexts = HashMap::new();
        while let Some((id, event_id, context, payload)) = stream.try_next().await? {
            let context = match payload {
                None => context,
                Some(bytes) => match compressed_members(&mut decompress, event_id, &bytes) {
                    Some(members) => members.contexts.and_then(|c| c.get("feedback").cloned()),
                    None => continue,
                },
            };
            if let Some(context) = context {
                contexts.insert(id, context);
            }
        }
        Ok(contexts)
    }

    /// Bulk-computes [`IssueListStats`] (user_count + 24h trend) for the given
    /// issues in two aggregate queries over the last 24h, so the issue list
    /// shows per-row Users/Trend columns in one request.
    ///
    /// Both are answered from `idx_events_issue_ingested` alone: the user is
    /// counted by its `user_identity` column, never by reading the payload,
    /// and the buckets are counted in SQL. Reading `data` here cost seconds
    /// per page on a busy project.
    pub async fn list_stats(
        pool: &DbPool,
        issue_ids: &[Uuid],
        scope: Scope<'_>,
    ) -> AppResult<HashMap<Uuid, IssueListStats>> {
        if issue_ids.is_empty() {
            return Ok(HashMap::new());
        }

        let now = Utc::now().timestamp();
        let start = now - LIST_TREND_BUCKET_SECS * LIST_TREND_BUCKETS;
        let start_dt = DateTime::<Utc>::from_timestamp(start, 0).unwrap_or_else(Utc::now);

        let scoped = |select: String, group_by: &str| {
            let mut qb = QueryBuilder::<Db>::new(select);
            qb.push(" FROM events WHERE issue_id IN (");
            let mut sep = qb.separated(", ");
            for id in issue_ids {
                sep.push_bind(*id);
            }
            qb.push(") AND ");
            push_compare_utc(&mut qb, "ingested_at", ">=", start_dt);
            if let Some(envs) = scope.environments() {
                qb.push(" AND ");
                push_in_list(&mut qb, "environment", envs);
            }
            if let Some(releases) = scope.releases() {
                qb.push(" AND ");
                push_in_list(&mut qb, "release", releases);
            }
            qb.push(group_by);
            qb
        };
        // `start` is computed, never request text.
        let buckets: Vec<(Uuid, i64, i64)> = scoped(
            format!(
                "SELECT issue_id, ({} - {start}) / {LIST_TREND_BUCKET_SECS}, COUNT(*)",
                epoch("ingested_at")
            ),
            " GROUP BY 1, 2",
        )
        .build_query_as()
        .fetch_all(pool)
        .await?;
        let users: Vec<(Uuid, i64)> = scoped(
            "SELECT issue_id, COUNT(DISTINCT user_identity)".to_string(),
            " GROUP BY 1",
        )
        .build_query_as()
        .fetch_all(pool)
        .await?;

        let mut out: HashMap<Uuid, IssueListStats> = issue_ids
            .iter()
            .map(|id| {
                (
                    *id,
                    IssueListStats {
                        user_count: 0,
                        trend: vec![0i64; LIST_TREND_BUCKETS as usize],
                    },
                )
            })
            .collect();
        for (issue_id, raw, count) in buckets {
            if let (Some(stats), true) = (out.get_mut(&issue_id), raw >= 0) {
                // Fold the exclusive upper edge (ts == now) into the last bucket.
                let idx = (raw as usize).min(stats.trend.len() - 1);
                stats.trend[idx] += count;
            }
        }
        for (issue_id, count) in users {
            if let Some(stats) = out.get_mut(&issue_id) {
                stats.user_count = count;
            }
        }

        Ok(out)
    }

    /// Computes a zero-filled event-count timeseries for an issue.
    ///
    /// Returns `buckets` points of `(bucket_start_unix, count)` covering
    /// `[now - bucket_secs*buckets, now]`, counted in SQL from
    /// `idx_events_issue_ingested` alone, as [`Self::list_stats`] does. The
    /// whole window, not a row cap: this is an exact series.
    pub async fn stats(
        pool: &DbPool,
        issue_id: Uuid,
        bucket_secs: i64,
        buckets: i64,
    ) -> AppResult<Vec<(i64, i64)>> {
        let now = Utc::now().timestamp();
        let start = now - bucket_secs * buckets;
        let start_dt = DateTime::<Utc>::from_timestamp(start, 0).unwrap_or_else(Utc::now);

        // `start` and `bucket_secs` are computed integers, never request text.
        let sql = format!(
            "SELECT ({} - {start}) / {bucket_secs}, COUNT(*) FROM events \
             WHERE issue_id = $1 AND {} GROUP BY 1",
            epoch("ingested_at"),
            compare_utc("ingested_at", ">=", 2)
        );
        let rows: Vec<(i64, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(issue_id)
            .bind(start_dt)
            .fetch_all(pool)
            .await?;

        let mut series: Vec<(i64, i64)> =
            (0..buckets).map(|i| (start + i * bucket_secs, 0)).collect();
        for (raw, count) in rows {
            if raw < 0 {
                continue; // before the window
            }
            // Fold the exclusive upper edge (ts == now) into the last bucket.
            let idx = (raw as usize).min(series.len() - 1);
            series[idx].1 += count;
        }
        Ok(series)
    }

    /// Hard-deletes an issue and all associated events and groupings (via
    /// CASCADE). On SQLite each write takes `errors`' write turn, the queue
    /// the digests wait in for the one writer.
    #[cfg_attr(feature = "postgres", allow(unused_variables))]
    pub async fn delete(
        pool: &DbPool,
        id: Uuid,
        errors: &crate::digest::processors::ErrorProcessor,
    ) -> AppResult<()> {
        #[cfg(feature = "postgres")]
        {
            let result = sqlx::query(
                "WITH deleted AS (
                    DELETE FROM issues WHERE id = $1
                    RETURNING project_id, stored_event_count, digested_event_count
                )
                UPDATE projects SET
                    stored_event_count    = GREATEST(0, projects.stored_event_count    - deleted.stored_event_count),
                    digested_event_count  = GREATEST(0, projects.digested_event_count  - deleted.digested_event_count)
                FROM deleted
                WHERE projects.id = deleted.project_id",
            )
            .bind(id)
            .execute(pool)
            .await?;

            if result.rows_affected() == 0 {
                return Err(AppError::NotFound(format!("Issue {} not found", id)));
            }
        }

        #[cfg(feature = "sqlite")]
        {
            // The events first, a batch per transaction, so a large issue
            // never holds the one write lock long enough to stall the digest.
            // Each batch takes the digests' write turn and takes its rows off
            // the stored counts in the same transaction, so a delete that
            // stops part-way leaves counts matching the rows left.
            loop {
                let turn = errors.write_turn().await;
                let mut tx = crate::db::begin_write(pool).await?;
                let deleted = sqlx::query(
                    "DELETE FROM events WHERE rowid IN \
                     (SELECT rowid FROM events WHERE issue_id = $1 LIMIT $2)",
                )
                .bind(id)
                .bind(ISSUE_DELETE_BATCH)
                .execute(&mut *tx)
                .await?
                .rows_affected() as i64;
                sqlx::query(
                    "UPDATE issues SET stored_event_count = MAX(0, stored_event_count - $1) \
                     WHERE id = $2",
                )
                .bind(deleted)
                .bind(id)
                .execute(&mut *tx)
                .await?;
                sqlx::query(
                    "UPDATE projects SET stored_event_count = MAX(0, stored_event_count - $1) \
                     WHERE id = (SELECT project_id FROM issues WHERE id = $2)",
                )
                .bind(deleted)
                .bind(id)
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
                drop(turn);
                if deleted < ISSUE_DELETE_BATCH {
                    break;
                }
                crate::db::maintenance::yield_to_writers().await;
            }

            let _turn = errors.write_turn().await;
            // BEGIN IMMEDIATE: this tx reads counters before it writes, so a
            // deferred BEGIN could hit SQLITE_BUSY_SNAPSHOT on the upgrade.
            let mut tx = crate::db::begin_write(pool).await?;

            let row = sqlx::query_as::<_, (i32, i32, i32)>(
                "SELECT project_id, stored_event_count, digested_event_count FROM issues WHERE id = $1",
            )
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;

            let (project_id, stored, digested) = match row {
                Some(r) => r,
                None => return Err(AppError::NotFound(format!("Issue {} not found", id))),
            };

            let delete_result = sqlx::query("DELETE FROM issues WHERE id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await?;

            if delete_result.rows_affected() == 0 {
                return Err(AppError::NotFound(format!("Issue {} not found", id)));
            }

            sqlx::query(
                "UPDATE projects SET
                    stored_event_count    = MAX(0, stored_event_count    - $1),
                    digested_event_count  = MAX(0, digested_event_count  - $2)
                WHERE id = $3",
            )
            .bind(stored)
            .bind(digested)
            .bind(project_id)
            .execute(&mut *tx)
            .await?;

            tx.commit().await?;
        }

        Ok(())
    }
}

/// An issue's columns with first/last seen and count taken from its rows in
/// `issue_environments` (`e`) instead of its own (`i`): the earliest, the
/// latest and the sum over the environments asked for, grouped by `i.id`.
const ENV_SCOPED_COLUMNS: &str = "i.id, i.project_id, i.digest_order, i.numeric_id, \
    MIN(e.first_seen) AS first_seen, MAX(e.last_seen) AS last_seen, \
    CAST(SUM(e.event_count) AS INTEGER) AS digested_event_count, i.stored_event_count, \
    i.calculated_type, i.calculated_value, i.\"transaction\", i.last_frame_filename, \
    i.last_frame_module, i.last_frame_function, i.level, i.platform, i.status, i.substatus, \
    i.priority, i.priority_locked_at, i.culprit, i.logger, i.status_details, i.assigned_to, \
    i.assignee_type, i.issue_type, i.issue_category, i.first_release, i.last_release";

/// A short id read as Sentry's `parse_short_id` (`models/group.py`) reads
/// one: an optional `issue:`, the slug, a space, `_` or `-`, and the number,
/// split at the last separator. The number is decimal here, where Sentry's
/// is base32, because `Issue::short_id` writes it in decimal.
fn parse_short_id(search: &str) -> Option<(String, i32)> {
    let search = search.trim();
    let search = search.strip_prefix("issue:").unwrap_or(search);
    let (slug, n) = search.rsplit_once(|c: char| c.is_whitespace() || c == '_' || c == '-')?;
    if slug.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((slug.to_lowercase(), n.parse().ok()?))
}

/// The `AND ...` for the table's own filters. Text values are bound, in
/// order after whatever `binds` already holds; numbers are inlined, which is
/// safe because an `i32`/`i64` can only render as digits and a sign.
fn narrowing_clause(filters: &IssueFilters, binds: &mut Vec<String>) -> String {
    let mut clause = String::new();

    // An issue stored without a level is an error, as Sentry reads an event
    // that sent none and as the list shows it: the filter has to agree.
    for (column, values) in [
        ("COALESCE(level, 'error')", &filters.levels),
        ("priority", &filters.priorities),
    ] {
        if values.is_empty() {
            continue;
        }
        let placeholders: Vec<String> = values
            .iter()
            .map(|value| {
                binds.push(value.clone());
                format!("${}", binds.len())
            })
            .collect();
        clause.push_str(&format!(" AND {column} IN ({})", placeholders.join(", ")));
    }

    match filters.assigned {
        Some(Assignee::Nobody) => clause.push_str(" AND assigned_to IS NULL"),
        Some(Assignee::User(id)) => clause.push_str(&format!(" AND assigned_to = {id}")),
        None => {}
    }

    for (column, hours) in [
        ("first_seen", filters.first_seen_hours),
        ("last_seen", filters.last_seen_hours),
    ] {
        if hours.is_some() {
            clause.push_str(&format!(" AND {}", since(column, hours)));
        }
    }

    if let Some(min) = filters.events_min {
        clause.push_str(&format!(" AND digested_event_count >= {min}"));
    }
    if let Some(max) = filters.events_max {
        clause.push_str(&format!(" AND digested_event_count <= {max}"));
    }

    clause
}

/// `column` within `projects`. The ids are written into the SQL, not bound:
/// they are integers the server resolved from the reader's access, and a
/// literal keeps the `(project_id, ...)` indexes usable on both backends.
///
/// Never a project being deleted: its issues are still there for the minutes
/// its removal takes, and a list across projects would go on showing them.
fn project_clause(column: &str, projects: &ProjectScope) -> String {
    let reachable = match projects {
        ProjectScope::All => "1 = 1".to_string(),
        ProjectScope::Only(ids) if ids.is_empty() => return "1 = 0".to_string(),
        ProjectScope::Only(ids) => {
            let ids: Vec<String> = ids.iter().map(i32::to_string).collect();
            format!("{column} IN ({})", ids.join(", "))
        }
    };
    format!(
        "({reachable} AND {column} NOT IN (SELECT id FROM projects WHERE deleted_at IS NOT NULL))"
    )
}

/// WHERE clause for an issue filter within `projects`.
fn filter_clause(filter: IssueFilter, category: IssueCategory, projects: &ProjectScope) -> String {
    let status = match filter {
        IssueFilter::Open => " AND status = 'unresolved'",
        IssueFilter::Resolved => " AND status = 'resolved'",
        IssueFilter::Muted => " AND status = 'ignored'",
        IssueFilter::All => "",
    };
    format!(
        "{}{status} AND issue_category = '{}'",
        project_clause("project_id", projects),
        category.as_str()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_derive_priority_fatal_is_high() {
        assert_eq!(derive_priority(Some("fatal")), "high");
    }

    #[test]
    fn test_derive_priority_error_is_high() {
        assert_eq!(derive_priority(Some("error")), "high");
    }

    #[test]
    fn test_derive_priority_warning_is_medium() {
        assert_eq!(derive_priority(Some("warning")), "medium");
    }

    #[test]
    fn test_derive_priority_info_is_low() {
        assert_eq!(derive_priority(Some("info")), "low");
    }

    #[test]
    fn test_derive_priority_debug_is_low() {
        assert_eq!(derive_priority(Some("debug")), "low");
    }

    #[test]
    fn test_derive_priority_missing_level_is_medium() {
        // Real Sentry's `_get_priority_for_group` (event_manager.py:2099-2134)
        // falls through to PriorityLevel.MEDIUM when the level is absent —
        // not HIGH.
        assert_eq!(derive_priority(None), "medium");
    }

    #[test]
    fn test_derive_priority_unrecognized_level_is_medium() {
        // Same fallthrough as the missing-level case, for a level string
        // Sentry doesn't recognize either.
        assert_eq!(derive_priority(Some("critical")), "medium");
    }

    #[test]
    fn test_user_identity_from_user_field_prefers_id() {
        let user = serde_json::json!({"id": "u1", "email": "a@b.com"});
        assert_eq!(
            user_identity_from_user_field(&user),
            Some("id:u1".to_string())
        );
    }

    #[test]
    fn test_user_identity_from_user_field_falls_back_to_email() {
        let user = serde_json::json!({"email": "a@b.com"});
        assert_eq!(
            user_identity_from_user_field(&user),
            Some("email:a@b.com".to_string())
        );
    }

    #[test]
    fn test_user_identity_from_user_field_follows_sentry_order() {
        let user =
            serde_json::json!({"email": "a@b.com", "username": "bob", "ip_address": "1.2.3.4"});
        assert_eq!(
            user_identity_from_user_field(&user),
            Some("username:bob".to_string())
        );
        let user = serde_json::json!({"ip_address": "1.2.3.4"});
        assert_eq!(
            user_identity_from_user_field(&user),
            Some("ip:1.2.3.4".to_string())
        );
    }

    #[test]
    fn test_user_identity_from_user_field_skips_empty_strings() {
        let user = serde_json::json!({"id": "", "username": "bob"});
        assert_eq!(
            user_identity_from_user_field(&user),
            Some("username:bob".to_string())
        );
    }

    #[test]
    fn test_user_identity_from_user_field_none_when_no_recognized_field() {
        let user = serde_json::json!({"segment": "beta"});
        assert_eq!(user_identity_from_user_field(&user), None);
    }
}
