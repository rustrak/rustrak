use crate::error::{AppError, AppResult};
use crate::pagination::IssueFilter;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use uuid::Uuid;

/// Canonical issue substatus values (Sentry-compatible). This is the complete
/// seven-value set Sentry defines; the constants below mirror it in full.
pub const SUBSTATUS_ONGOING: &str = "ongoing";
pub const SUBSTATUS_ESCALATING: &str = "escalating";
pub const SUBSTATUS_REGRESSED: &str = "regressed";
pub const SUBSTATUS_NEW: &str = "new";
pub const SUBSTATUS_ARCHIVED_UNTIL_ESCALATING: &str = "archived_until_escalating";
pub const SUBSTATUS_ARCHIVED_UNTIL_CONDITION_MET: &str = "archived_until_condition_met";
pub const SUBSTATUS_ARCHIVED_FOREVER: &str = "archived_forever";

/// Canonical issue status (Sentry-compatible).
pub const STATUS_UNRESOLVED: &str = "unresolved";
pub const STATUS_RESOLVED: &str = "resolved";
pub const STATUS_IGNORED: &str = "ignored";

// Spec-only: the column stays a `String`.
/// Lifecycle status of an issue (Sentry-compatible).
#[cfg(feature = "openapi")]
#[derive(utoipa::ToSchema)]
#[schema(rename_all = "lowercase")]
pub enum IssueStatus {
    Unresolved,
    Resolved,
    Ignored,
}

// Spec-only, like `IssueStatus`.
/// The status an update may set: an [`IssueStatus`], or `resolvedInNextRelease`
/// to resolve until the next release ships.
#[cfg(feature = "openapi")]
#[derive(utoipa::ToSchema)]
#[schema(rename_all = "lowercase")]
pub enum IssueStatusUpdate {
    Unresolved,
    Resolved,
    Ignored,
    #[schema(rename = "resolvedInNextRelease")]
    ResolvedInNextRelease,
}

// Spec-only: what `status_details` holds.
/// Which release a resolved issue was resolved in, as Sentry's group
/// serializer reports it: `inNextRelease` until the next release is known,
/// then `inRelease`. Empty for any other status.
#[cfg(feature = "openapi")]
#[derive(utoipa::ToSchema)]
#[schema(rename_all = "camelCase")]
pub struct StatusDetails {
    pub in_next_release: Option<bool>,
    pub in_release: Option<String>,
}

// Spec-only: the `window` query parameter of the issue stats endpoint.
/// How far back issue stats reach.
#[cfg(feature = "openapi")]
#[derive(utoipa::ToSchema)]
pub enum IssueStatsWindow {
    #[schema(rename = "24h")]
    Day,
    #[schema(rename = "30d")]
    Month,
}

// Spec-only, like `IssueStatus`.
/// Triage priority of an issue.
#[cfg(feature = "openapi")]
#[derive(utoipa::ToSchema)]
#[schema(rename_all = "lowercase")]
pub enum IssuePriority {
    Low,
    Medium,
    High,
}

/// Substatus values valid under `status = "unresolved"`.
const UNRESOLVED_SUBSTATUSES: &[&str] = &[
    SUBSTATUS_NEW,
    SUBSTATUS_ONGOING,
    SUBSTATUS_ESCALATING,
    SUBSTATUS_REGRESSED,
];

/// Substatus values valid under `status = "ignored"`.
const IGNORED_SUBSTATUSES: &[&str] = &[
    SUBSTATUS_ARCHIVED_UNTIL_ESCALATING,
    SUBSTATUS_ARCHIVED_UNTIL_CONDITION_MET,
    SUBSTATUS_ARCHIVED_FOREVER,
];

/// Whether `substatus` is a legal pairing with `status` (Sentry-compatible).
/// `resolved` issues never carry a substatus — Sentry's `GroupSubStatus` is
/// only meaningful under `unresolved` (new/ongoing/escalating/regressed) and
/// `ignored` (the three `archived_*` values).
pub fn substatus_valid_for_status(status: &str, substatus: &str) -> bool {
    match status {
        STATUS_UNRESOLVED => UNRESOLVED_SUBSTATUSES.contains(&substatus),
        STATUS_IGNORED => IGNORED_SUBSTATUSES.contains(&substatus),
        _ => false,
    }
}

/// Issue model - a group of similar events
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Issue {
    pub id: Uuid,
    pub project_id: i32,
    pub digest_order: i32,
    /// Unique across projects: the id the Sentry-compatible API (`/api/0/issues/{id}/`) exposes.
    pub numeric_id: i64,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    pub digested_event_count: i32,
    pub stored_event_count: i32,
    pub calculated_type: String,
    pub calculated_value: String,
    pub transaction: String,
    pub last_frame_filename: String,
    pub last_frame_module: String,
    pub last_frame_function: String,
    pub level: Option<String>,
    pub platform: Option<String>,
    // Status model (replaces the old is_resolved/is_muted booleans).
    pub status: String,
    pub substatus: Option<String>,
    pub priority: Option<String>,
    pub priority_locked_at: Option<DateTime<Utc>>,
    pub culprit: String,
    pub logger: String,
    pub status_details: String,
    pub assigned_to: Option<i32>,
    pub assignee_type: Option<String>,
    pub issue_type: String,
    pub issue_category: String,
    pub first_release: String,
    pub last_release: String,
}

/// A user feedback: its issue's state and what the user submitted
/// (`contexts.feedback`, develop.sentry.dev/sdk/telemetry/feedbacks/).
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FeedbackResponse {
    /// The feedback's issue.
    pub id: Uuid,
    pub project_id: i32,
    #[cfg_attr(feature = "openapi", schema(value_type = IssueStatus))]
    pub status: String,
    pub message: String,
    pub name: String,
    pub contact_email: String,
    /// The page it was sent from.
    pub url: String,
    /// The SDK id of the error event it is about.
    #[cfg_attr(feature = "openapi", schema(required, value_type = Option<String>))]
    pub associated_event_id: Option<String>,
    /// The session replay it was sent from.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub replay_id: Option<String>,
    pub created_at: DateTime<Utc>,
    /// Files sent with it, such as a screenshot.
    pub attachments: Vec<crate::models::AttachmentInfo>,
}

impl FeedbackResponse {
    pub fn new(
        issue: &Issue,
        context: Option<&serde_json::Value>,
        attachments: Vec<crate::models::AttachmentInfo>,
    ) -> Self {
        let text = |key: &str| {
            context
                .and_then(|c| c.get(key))
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string()
        };
        let associated = text("associated_event_id");
        let replay = text("replay_id");
        Self {
            id: issue.id,
            project_id: issue.project_id,
            status: issue.status.clone(),
            message: issue.calculated_value.clone(),
            name: text("name"),
            contact_email: text("contact_email"),
            url: text("url"),
            associated_event_id: (!associated.is_empty()).then_some(associated),
            replay_id: (!replay.is_empty()).then_some(replay),
            created_at: issue.first_seen,
            attachments,
        }
    }
}

/// Response for API
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct IssueResponse {
    pub id: Uuid,
    pub project_id: i32,
    pub short_id: String,
    pub title: String,
    pub value: String,
    pub culprit: String,
    pub logger: String,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    pub event_count: i32,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub level: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub platform: Option<String>,
    #[cfg_attr(feature = "openapi", schema(value_type = IssueStatus))]
    pub status: String,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub substatus: Option<String>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<IssuePriority>))]
    #[cfg_attr(feature = "openapi", schema(required))]
    pub priority: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub assigned_to: Option<i32>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub assignee_type: Option<String>,
    pub issue_type: String,
    pub issue_category: String,
    pub first_release: String,
    pub last_release: String,
    #[cfg_attr(feature = "openapi", schema(value_type = StatusDetails))]
    pub status_details: serde_json::Value,
    /// Only populated by the single-issue GET endpoint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_report_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_bookmarked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_subscribed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_seen: Option<bool>,
    /// Only populated by the issue list endpoint (bulk-computed per page).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_count: Option<i64>,
    /// 24 hourly buckets, oldest to newest. Only populated by the issue list
    /// endpoint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trend: Option<Vec<i64>>,
}

/// Request to update issue state.
///
/// `status`/`substatus`/`priority`/assignment, as in Sentry.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateIssueState {
    #[cfg_attr(feature = "openapi", schema(value_type = Option<IssueStatusUpdate>))]
    pub status: Option<String>,
    pub substatus: Option<String>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<IssuePriority>))]
    pub priority: Option<String>,
    /// `None` when omitted, `Some(None)` when the client sent an explicit
    /// `null` (clears the assignment), `Some(Some(id))` to assign.
    #[serde(default, deserialize_with = "deserialize_some")]
    pub assigned_to: Option<Option<i32>>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub assignee_type: Option<Option<String>>,
    /// Which release a `resolved` status resolves the issue in.
    #[serde(default, rename = "statusDetails")]
    pub status_details: Option<StatusDetailsUpdate>,
}

/// The release fields of Sentry's `StatusDetailsValidator`
/// (`api/helpers/group_index/validators/status_details.py`): read with a
/// `resolved` (or `resolvedInNextRelease`) status, ignored with any other.
#[derive(Debug, Default, Clone, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "camelCase")]
pub struct StatusDetailsUpdate {
    /// Resolve in the release that ships next. Needs a release in the project.
    #[schemars(description = "Resolve in the release that ships next")]
    pub in_next_release: Option<bool>,
    /// Resolve in this release version, or `latest` for the most recent one.
    #[schemars(description = "Resolve in this release version, or latest")]
    pub in_release: Option<String>,
    /// Archive for this many minutes.
    #[schemars(description = "Archive for this many minutes")]
    pub ignore_duration: Option<i64>,
    /// Archive until it occurs this many more times (in `ignoreWindow`).
    #[schemars(description = "Archive until it occurs this many more times")]
    pub ignore_count: Option<i64>,
    /// Minutes `ignoreCount` occurrences must happen in (at most a week).
    #[schemars(description = "Minutes ignoreCount occurrences must happen in")]
    pub ignore_window: Option<i64>,
    /// Archive until it affects this many more users (in `ignoreUserWindow`).
    #[schemars(description = "Archive until it affects this many more users")]
    pub ignore_user_count: Option<i64>,
    /// Minutes `ignoreUserCount` users must be affected in (at most a week).
    #[schemars(description = "Minutes ignoreUserCount users must be affected in")]
    pub ignore_user_window: Option<i64>,
}

impl StatusDetailsUpdate {
    /// The snooze these details ask for, if any.
    pub fn snooze(&self) -> AppResult<Option<crate::models::snooze::SnoozeRequest>> {
        crate::models::snooze::SnoozeRequest {
            duration: self.ignore_duration,
            count: self.ignore_count,
            window: self.ignore_window,
            user_count: self.ignore_user_count,
            user_window: self.ignore_user_window,
        }
        .validated()
    }
}

/// A status change, as Sentry's `update_groups` dispatches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusChange<'a> {
    /// `unresolved`, `resolved` (now) or `ignored`, with its substatus.
    Set(&'static str, Option<&'a str>),
    /// Resolved in a release: `handle_resolve_in_release`.
    ResolveIn(crate::models::resolution::ResolveTarget<'a>),
    /// Archived until a condition is met: `handle_ignored`.
    Snooze(crate::models::snooze::SnoozeRequest),
}

/// The change `status` and `details` ask for: in a release when the status
/// is `resolvedInNextRelease`, or `resolved` with `inNextRelease` or
/// `inRelease` in its details; otherwise the plain status.
pub fn status_change<'a>(
    status: Option<&'a str>,
    details: Option<&'a StatusDetailsUpdate>,
    substatus: Option<&'a str>,
) -> AppResult<Option<StatusChange<'a>>> {
    use crate::models::resolution::ResolveTarget;
    let Some(status) = status else {
        return Ok(None);
    };
    // Sentry's validator turns any `inNextRelease`, `false` included, into a
    // release, and `handle_resolve_in_release` only asks whether one is there.
    let in_next = details.is_some_and(|d| d.in_next_release.is_some());
    let in_release = details.and_then(|d| d.in_release.as_deref());
    Ok(Some(match status {
        crate::services::issue::RESOLVED_IN_NEXT_RELEASE => {
            StatusChange::ResolveIn(ResolveTarget::NextRelease { explicit: in_next })
        }
        STATUS_RESOLVED => match in_release {
            _ if in_next => StatusChange::ResolveIn(ResolveTarget::NextRelease { explicit: true }),
            Some(version) => StatusChange::ResolveIn(ResolveTarget::Release(version)),
            None => StatusChange::Set(STATUS_RESOLVED, substatus),
        },
        STATUS_IGNORED => match details
            .map(StatusDetailsUpdate::snooze)
            .transpose()?
            .flatten()
        {
            Some(snooze) => StatusChange::Snooze(snooze),
            None => StatusChange::Set(STATUS_IGNORED, substatus),
        },
        STATUS_UNRESOLVED => StatusChange::Set(STATUS_UNRESOLVED, substatus),
        other => return Err(AppError::Validation(format!("Invalid status: {}", other))),
    }))
}

/// Wraps a field's normal deserialization in `Some`, so a present JSON value
/// (including explicit `null`) is distinguishable from the field being
/// omitted entirely, which leaves the outer `Option` at its `#[serde(default)]`.
fn deserialize_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// Maximum number of ids accepted by a single bulk mutate/delete request.
/// Matches Sentry's own `BULK_MUTATION_LIMIT`
/// (src/sentry/api/helpers/group_index/__init__.py:12: "Bulk mutations are
/// limited to 1000 items.").
pub const MAX_BULK_IDS: usize = 1000;

/// Rejects a bulk request whose `ids` list exceeds [`MAX_BULK_IDS`].
fn validate_bulk_ids_size(ids: &[Uuid]) -> AppResult<()> {
    if ids.len() > MAX_BULK_IDS {
        return Err(AppError::Validation(format!(
            "Too many ids: {} (max {})",
            ids.len(),
            MAX_BULK_IDS
        )));
    }
    Ok(())
}

/// Bulk mutate request: apply a status (and/or priority) to many issues.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BulkUpdateIssues {
    #[schemars(description = "Issue IDs to update")]
    pub ids: Vec<Uuid>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<IssueStatusUpdate>))]
    #[schemars(description = "unresolved, resolved, ignored or resolvedInNextRelease")]
    pub status: Option<String>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<IssuePriority>))]
    #[schemars(description = "low, medium or high")]
    pub priority: Option<String>,
    /// Which release a `resolved` status resolves the issues in.
    #[serde(default, rename = "statusDetails")]
    #[schemars(description = "inNextRelease or inRelease, with a resolved status")]
    pub status_details: Option<StatusDetailsUpdate>,
    #[schemars(description = "With a status, e.g. archived_until_escalating with ignored")]
    pub substatus: Option<String>,
}

impl BulkUpdateIssues {
    /// Rejects the request if `ids` exceeds [`MAX_BULK_IDS`].
    pub fn validate_size(&self) -> AppResult<()> {
        validate_bulk_ids_size(&self.ids)
    }

    /// As [`UpdateIssueState::validated_substatus`].
    pub fn validated_substatus(&self) -> AppResult<Option<&str>> {
        validated_substatus(self.substatus.as_deref())
    }
}

/// Bulk delete request: the listed `ids`, or every issue matching `filter`.
/// A body with neither or both matches no variant and is rejected, so an empty
/// body can never mean "all".
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(untagged, deny_unknown_fields)]
pub enum BulkDeleteIssues {
    #[cfg_attr(feature = "openapi", schema(max_properties = 1))]
    Ids { ids: Vec<Uuid> },
    #[cfg_attr(feature = "openapi", schema(max_properties = 1))]
    Filter { filter: IssueFilter },
}

impl BulkDeleteIssues {
    /// Rejects an `ids` request larger than [`MAX_BULK_IDS`].
    pub fn validate_size(&self) -> AppResult<()> {
        match self {
            Self::Ids { ids } => validate_bulk_ids_size(ids),
            Self::Filter { .. } => Ok(()),
        }
    }
}

impl UpdateIssueState {
    /// Validates the requested substatus, if present, against the canonical
    /// set of allowed values (Sentry-compatible).
    pub fn validated_substatus(&self) -> AppResult<Option<&str>> {
        validated_substatus(self.substatus.as_deref())
    }
}

fn validated_substatus(substatus: Option<&str>) -> AppResult<Option<&str>> {
    match substatus {
        None => Ok(None),
        Some(
            s @ (SUBSTATUS_ONGOING
            | SUBSTATUS_ESCALATING
            | SUBSTATUS_REGRESSED
            | SUBSTATUS_NEW
            | SUBSTATUS_ARCHIVED_UNTIL_ESCALATING
            | SUBSTATUS_ARCHIVED_UNTIL_CONDITION_MET
            | SUBSTATUS_ARCHIVED_FOREVER),
        ) => Ok(Some(s)),
        Some(other) => Err(AppError::Validation(format!("Invalid substatus: {other}"))),
    }
}

impl Issue {
    /// Whether the issue is resolved (derived from status).
    pub fn is_resolved(&self) -> bool {
        self.status == STATUS_RESOLVED
    }

    /// Whether the issue is muted/ignored (derived from status).
    pub fn is_muted(&self) -> bool {
        self.status == STATUS_IGNORED
    }

    /// Generates the issue title from type and value
    pub fn title(&self) -> String {
        if self.calculated_value.is_empty() {
            self.calculated_type.clone()
        } else {
            match self
                .calculated_value
                .lines()
                .map(|l| l.trim())
                .find(|l| !l.is_empty())
            {
                Some(first_line) => format!("{}: {}", self.calculated_type, first_line),
                None => self.calculated_type.clone(),
            }
        }
    }

    /// Generates the short_id (e.g., "PROJECT-1")
    pub fn short_id(&self, project_slug: &str) -> String {
        format!("{}-{}", project_slug.to_uppercase(), self.digest_order)
    }

    /// Converts to API response format
    pub fn to_response(&self, project_slug: &str) -> IssueResponse {
        let status_details = serde_json::from_str(&self.status_details)
            .unwrap_or(serde_json::Value::Object(Default::default()));

        IssueResponse {
            id: self.id,
            project_id: self.project_id,
            short_id: self.short_id(project_slug),
            title: self.title(),
            value: self.calculated_value.trim().to_string(),
            culprit: self.culprit.clone(),
            logger: self.logger.clone(),
            first_seen: self.first_seen,
            last_seen: self.last_seen,
            event_count: self.digested_event_count,
            level: self.level.clone(),
            platform: self.platform.clone(),
            status: self.status.clone(),
            substatus: self.substatus.clone(),
            priority: self.priority.clone(),
            assigned_to: self.assigned_to,
            assignee_type: self.assignee_type.clone(),
            issue_type: self.issue_type.clone(),
            issue_category: self.issue_category.clone(),
            first_release: self.first_release.clone(),
            last_release: self.last_release.clone(),
            status_details,
            user_report_count: None,
            is_bookmarked: None,
            is_subscribed: None,
            has_seen: None,
            user_count: None,
            trend: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bulk_delete_rejects_ids_over_max() {
        let ids = (0..=MAX_BULK_IDS).map(|_| Uuid::new_v4()).collect();
        let body = BulkDeleteIssues::Ids { ids };
        assert!(body.validate_size().is_err());
    }

    #[test]
    fn test_bulk_delete_needs_exactly_one_of_ids_or_filter() {
        let parse = |body| serde_json::from_value::<BulkDeleteIssues>(body);
        assert!(parse(serde_json::json!({})).is_err());
        assert!(parse(serde_json::json!({ "ids": [], "filter": "all" })).is_err());
        assert!(matches!(
            parse(serde_json::json!({ "filter": "resolved" })),
            Ok(BulkDeleteIssues::Filter {
                filter: IssueFilter::Resolved
            })
        ));
    }

    #[cfg(feature = "openapi")]
    #[test]
    fn test_bulk_delete_schema_limits_each_selector_to_one_property() {
        use utoipa::PartialSchema;

        let schema = serde_json::to_value(BulkDeleteIssues::schema()).unwrap();
        let branches = schema["oneOf"].as_array().unwrap();
        assert_eq!(branches.len(), 2);
        for branch in branches {
            // With one required selector, a second property (including an invalid
            // other selector) must never validate against either branch.
            assert_eq!(branch["required"].as_array().unwrap().len(), 1);
            assert_eq!(branch["maxProperties"], 1);
        }
    }

    #[test]
    fn test_bulk_update_accepts_1000_ids_matching_sentry_limit() {
        // Real Sentry's BULK_MUTATION_LIMIT is 1000
        // (src/sentry/api/helpers/group_index/__init__.py:12).
        let ids = (0..1000).map(|_| Uuid::new_v4()).collect();
        let body = BulkUpdateIssues {
            ids,
            status: None,
            priority: None,
            status_details: None,
            substatus: None,
        };
        assert!(body.validate_size().is_ok());
    }

    /// Sentry's `update_groups`: a release resolution comes from
    /// `resolvedInNextRelease`, or `resolved` with `inNextRelease` (which wins)
    /// or `inRelease`; any other status ignores the details.
    #[test]
    fn test_status_change_reads_the_release_details() {
        use crate::models::resolution::ResolveTarget;
        let details = |next: Option<bool>, release: Option<&str>| StatusDetailsUpdate {
            in_next_release: next,
            in_release: release.map(str::to_string),
            ..Default::default()
        };
        fn change<'a>(status: &'a str, d: Option<&'a StatusDetailsUpdate>) -> StatusChange<'a> {
            status_change(Some(status), d, None).unwrap().unwrap()
        }
        let next = |explicit| StatusChange::ResolveIn(ResolveTarget::NextRelease { explicit });

        assert_eq!(change("resolvedInNextRelease", None), next(false));
        let explicit = details(Some(true), None);
        assert_eq!(change("resolvedInNextRelease", Some(&explicit)), next(true));
        assert_eq!(change("resolved", Some(&explicit)), next(true));
        let both = details(Some(true), Some("1.0"));
        assert_eq!(change("resolved", Some(&both)), next(true));
        // Any `inNextRelease`, as Sentry's validator reads it.
        let declined = details(Some(false), Some("1.0"));
        assert_eq!(change("resolved", Some(&declined)), next(true));
        let release = details(None, Some("1.0"));
        assert_eq!(
            change("resolved", Some(&release)),
            StatusChange::ResolveIn(ResolveTarget::Release("1.0"))
        );
        assert_eq!(
            change("resolved", Some(&details(None, None))),
            StatusChange::Set("resolved", None)
        );
        assert_eq!(
            change("unresolved", Some(&release)),
            StatusChange::Set("unresolved", None)
        );
        assert_eq!(status_change(None, Some(&release), None).unwrap(), None);
        assert!(status_change(Some("bogus"), None, None).is_err());
    }

    /// The body field is `statusDetails`, its keys camelCase as in Sentry.
    #[test]
    fn test_status_details_deserialize_from_sentrys_shape() {
        let body: UpdateIssueState = serde_json::from_value(serde_json::json!({
            "status": "resolved",
            "statusDetails": { "inRelease": "app@1.0", "ignoreCount": 3 }
        }))
        .unwrap();
        let details = body.status_details.unwrap();
        assert_eq!(details.in_release.as_deref(), Some("app@1.0"));
        assert_eq!(details.in_next_release, None);
    }

    #[test]
    fn test_bulk_update_rejects_1001_ids() {
        let ids = (0..1001).map(|_| Uuid::new_v4()).collect();
        let body = BulkUpdateIssues {
            ids,
            status: None,
            priority: None,
            status_details: None,
            substatus: None,
        };
        assert!(body.validate_size().is_err());
    }

    /// Sentry's pairings: each substatus belongs to exactly one status, and
    /// `resolved` takes none.
    #[test]
    fn test_substatus_valid_for_status() {
        let unresolved = ["new", "ongoing", "escalating", "regressed"];
        let ignored = [
            "archived_until_escalating",
            "archived_until_condition_met",
            "archived_forever",
        ];
        for s in unresolved {
            assert!(substatus_valid_for_status("unresolved", s), "{s}");
            assert!(!substatus_valid_for_status("ignored", s), "{s}");
            assert!(!substatus_valid_for_status("resolved", s), "{s}");
        }
        for s in ignored {
            assert!(substatus_valid_for_status("ignored", s), "{s}");
            assert!(!substatus_valid_for_status("unresolved", s), "{s}");
            assert!(!substatus_valid_for_status("resolved", s), "{s}");
        }
    }
}
