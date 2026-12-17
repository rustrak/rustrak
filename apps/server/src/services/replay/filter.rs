//! Which replays a list keeps, and in what order.

use uuid::Uuid;

use crate::db::Db;
use crate::pagination::{ReplaySort, SortOrder};

/// Which replays a list keeps. Every field narrows it; none keeps them all.
#[derive(Debug, Default)]
pub struct ReplayFilter {
    /// Only those that recorded an error of this issue.
    pub issue_id: Option<Uuid>,
    /// Text in any URL, the user or a tag; or the replay's id.
    pub query: Option<String>,
    /// Only those with a dead click on this element.
    pub selector: Option<String>,
    /// Only those that had any of these: `errors`, `dead_clicks`,
    /// `rage_clicks`. Others are ignored.
    pub has: Vec<String>,
    pub browser: Vec<String>,
    pub os: Vec<String>,
    pub environment: Vec<String>,
    pub release: Vec<String>,
    /// Seconds, at least and at most.
    pub duration: (Option<i64>, Option<i64>),
    pub errors: (Option<i64>, Option<i64>),
    pub dead_clicks: (Option<i64>, Option<i64>),
    pub rage_clicks: (Option<i64>, Option<i64>),
}

/// The whole seconds a replay ran, in SQL. SQLite's `julianday` is a float that can
/// fall a hair short of the second.
#[cfg(feature = "postgres")]
pub(super) const SECONDS: &str = "FLOOR(EXTRACT(EPOCH FROM (finished_at - started_at)))";
#[cfg(not(feature = "postgres"))]
pub(super) const SECONDS: &str =
    "CAST(ROUND((julianday(finished_at) - julianday(started_at)) * 86400, 3) AS INTEGER)";

pub(super) fn order_by(sort: ReplaySort, order: SortOrder) -> String {
    let column = match sort {
        ReplaySort::StartedAt => "started_at",
        ReplaySort::Duration => "seconds",
        ReplaySort::Browser => "browser",
        ReplaySort::Os => "os",
        ReplaySort::CountDeadClicks => "count_dead_clicks",
        ReplaySort::CountRageClicks => "count_rage_clicks",
        ReplaySort::CountErrors => "count_errors",
        ReplaySort::Activity => "count_errors * 25 + count_urls * 5",
    };
    // What has no value comes last in either order, in both databases.
    format!(" ORDER BY ({column}) IS NULL, {column} {order}")
}

impl ReplayFilter {
    pub(super) fn push_where(&self, sql: &mut sqlx::QueryBuilder<Db>, project_id: i32) {
        sql.push(" WHERE project_id = ")
            .push_bind(project_id)
            .push(format!(" AND {}", super::HAS_FIRST_SEGMENT));
        if let Some(issue_id) = self.issue_id {
            sql.push(" AND id IN (SELECT replay_id FROM replay_errors WHERE project_id = ")
                .push_bind(project_id)
                .push(" AND issue_id = ")
                .push_bind(issue_id)
                .push(")");
        }
        if let Some(selector) = &self.selector {
            sql.push(" AND id IN (SELECT replay_id FROM replay_clicks WHERE project_id = ")
                .push_bind(project_id)
                .push(" AND selector = ")
                .push_bind(selector.clone())
                .push(")");
        }
        // Any of them, as the values of one filter combine.
        let had: Vec<&str> = [
            ("errors", "id IN (SELECT replay_id FROM replay_errors WHERE project_id = replays.project_id AND is_error)"),
            ("dead_clicks", "id IN (SELECT replay_id FROM replay_clicks WHERE project_id = replays.project_id)"),
            ("rage_clicks", "id IN (SELECT replay_id FROM replay_clicks WHERE project_id = replays.project_id AND is_rage)"),
        ]
        .into_iter()
        .filter(|(kind, _)| self.has.iter().any(|has| has == kind))
        .map(|(_, condition)| condition)
        .collect();
        if !had.is_empty() {
            sql.push(format!(" AND ({})", had.join(" OR ")));
        }
        if let Some(pattern) = crate::db::dialect::like_pattern(self.query.as_deref()) {
            sql.push(" AND (LOWER(user_label) LIKE ")
                .push_bind(pattern.clone())
                .push(" ESCAPE '\\'");
            for (table, column) in [("replay_urls", "url"), ("replay_tags", "value")] {
                sql.push(format!(
                    " OR EXISTS (SELECT 1 FROM {table} t WHERE t.project_id = replays.project_id \
                     AND t.replay_id = replays.id AND LOWER(t.{column}) LIKE "
                ))
                .push_bind(pattern.clone())
                .push(" ESCAPE '\\')");
            }
            if let Some(id) = self
                .query
                .as_deref()
                .and_then(|q| Uuid::parse_str(q.trim()).ok())
            {
                sql.push(" OR id = ").push_bind(id);
            }
            sql.push(")");
        }
        for (column, values) in [
            ("browser", &self.browser),
            ("os", &self.os),
            ("environment", &self.environment),
            ("release", &self.release),
        ] {
            if values.is_empty() {
                continue;
            }
            sql.push(format!(" AND {column} IN ("));
            let mut list = sql.separated(", ");
            for value in values {
                list.push_bind(value.clone());
            }
            list.push_unseparated(")");
        }
        for (column, (min, max)) in [
            // Whole seconds, as the list shows them.
            ("seconds", self.duration),
            ("count_errors", self.errors),
            ("count_dead_clicks", self.dead_clicks),
            ("count_rage_clicks", self.rage_clicks),
        ] {
            if let Some(min) = min {
                sql.push(format!(" AND {column} >= ")).push_bind(min);
            }
            if let Some(max) = max {
                sql.push(format!(" AND {column} <= ")).push_bind(max);
            }
        }
    }
}
