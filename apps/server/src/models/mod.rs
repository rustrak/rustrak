use serde::de::{Deserializer, SeqAccess, Visitor};
use std::{fmt, marker::PhantomData};

/// Bound allocations from nested log/span/metric containers inside one
/// envelope item: the entries past it are dropped.
pub(crate) const MAX_CONTAINER_ITEMS: usize = 1024;

pub(crate) fn deserialize_bounded_items<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    struct BoundedItems<T>(PhantomData<T>);

    impl<'de, T> Visitor<'de> for BoundedItems<T>
    where
        T: serde::Deserialize<'de>,
    {
        type Value = Vec<T>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a bounded sequence")
        }

        fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
        where
            A: SeqAccess<'de>,
        {
            let mut items = Vec::new();
            while let Some(item) = sequence.next_element()? {
                items.push(item);
                if items.len() == MAX_CONTAINER_ITEMS {
                    // Relay keeps every entry; past the cap the rest are
                    // read without allocating and dropped, not the whole
                    // container with the ones already kept.
                    while sequence.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                    break;
                }
            }
            Ok(items)
        }
    }

    deserializer.deserialize_seq(BoundedItems(PhantomData))
}

/// A Relay `Timestamp` field: epoch seconds or RFC 3339. An unparseable value
/// is `None`, as Relay annotates it away instead of failing the whole item, and
/// so is one at or before 1970, far past what Relay's `eap::time::normalize`
/// lets through for logs and spans (relay-event-normalization/src/eap/time.rs).
pub(crate) fn deserialize_timestamp<'de, D>(
    deserializer: D,
) -> Result<Option<chrono::DateTime<chrono::Utc>>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = <Option<serde_json::Value> as serde::Deserialize>::deserialize(deserializer)?;
    Ok(raw
        .as_ref()
        .and_then(crate::protocol::timestamp_from_value)
        .filter(|dt| *dt > chrono::DateTime::UNIX_EPOCH))
}

/// A timestamp Relay requires: missing, `null` or unreadable fails the entry
/// it belongs to, which its container then drops alone.
pub(crate) fn required_timestamp<'de, D>(
    deserializer: D,
) -> Result<chrono::DateTime<chrono::Utc>, D::Error>
where
    D: Deserializer<'de>,
{
    deserialize_timestamp(deserializer)?
        .ok_or_else(|| serde::de::Error::custom("invalid timestamp"))
}

/// A field Relay reads leniently: `null` or a value of the wrong type leaves
/// the field empty, the way `FromValue` records the error in meta, instead of
/// failing the whole container it arrived in.
pub(crate) fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let raw = <serde_json::Value as serde::Deserialize>::deserialize(deserializer)?;
    Ok(serde_json::from_value(raw).unwrap_or_default())
}

/// The entries of an item container that read as `T`. Relay parses each one
/// on its own, so an entry that is not an object, or is over `max_size` (the
/// parser only checked the container's average), is dropped alone. Each entry
/// is read straight from its slice of the body, with no tree in between.
pub(crate) fn container_entries<T: serde::de::DeserializeOwned>(
    items: Vec<&serde_json::value::RawValue>,
    max_size: usize,
) -> Vec<T> {
    items
        .into_iter()
        .filter(|item| item.get().len() <= max_size)
        .filter_map(|item| serde_json::from_str(item.get()).ok())
        .collect()
}

pub mod alert;
pub mod auth_token;
pub mod event;
pub mod gen_ai;
pub mod github;
pub mod grouping;
pub mod installation;
pub mod invitation;
pub mod issue;
pub mod log;
pub mod metric_monitor;
pub mod monitor;
pub mod project;
pub mod rbac;
pub mod release;
pub mod resolution;
pub mod role;
pub mod saved_view;
pub mod schedule;
pub mod session;
pub mod sidebar;
pub mod source_file;
pub mod span_v2;
pub mod stats;
pub mod storage;
pub mod token;
pub mod trace_metric;
pub mod transaction;
pub mod uptime;
pub mod uptime_assertion;
pub mod user;
pub mod web_vital;

pub use alert::{
    AlertHistory, AlertHistoryDay, AlertIntegration, AlertPayload, AlertRule, AlertRuleChannel,
    AlertRuleChannelInput, AlertRuleResponse, AlertStatus, AlertType, CreateAlertIntegration,
    CreateAlertRule, CustomWebhookConfig, EmailConfig, EmailRoutingOverride, IssueInfo,
    ProjectInfo, ProviderType, SlackBotTokenConfig, SlackConfig, SlackRoutingOverride,
    SlackWebhookConfig, UpdateAlertIntegration, UpdateAlertRule, WebhookConfig,
    WebhookRoutingOverride,
};
pub use auth_token::{AuthToken, AuthTokenCreatedResponse, AuthTokenResponse, CreateAuthToken};
pub use event::{AttachmentInfo, Event, EventDetailResponse, EventResponse, EventSummary};
pub use gen_ai::{
    AgentConversation, AgentConversationSummary, AgentDurationPoint, AgentModelRow, AgentSummary,
    AgentTimeseriesPoint, AgentToolRow, AgentTraceSummary, ConversationSpan, GenAiBreakdownRow,
};
pub use grouping::Grouping;
pub use installation::{Installation, QuotaWindows};
pub use invitation::{
    AcceptInvitation, CreateInvitation, Invitation, InvitationResponse, InvitationStatus,
};
pub use issue::{
    status_change, substatus_valid_for_status, BulkDeleteIssues, BulkUpdateIssues,
    FeedbackResponse, Issue, IssueResponse, StatusChange, StatusDetailsUpdate, UpdateIssueState,
    STATUS_IGNORED, STATUS_RESOLVED, STATUS_UNRESOLVED,
};
pub use log::{LogAttribute, LogAttributeType, LogResponse, LogVolumePoint};
pub use project::{
    CreateProject, Product, Project, ProjectResponse, UpdateProject, MAX_RESOLVE_AGE_HOURS,
    SELECTABLE_PLATFORMS, VALID_PLATFORMS,
};
pub use release::{
    is_valid_environment, is_valid_version, CommitAuthor, CommitInput, CommitResponse,
    CreateDeploy, CreateOrgRelease, CreateRelease, DeployResponse, Detail, FieldErrors,
    OrgReleaseResponse, ProjectRef, RefInput, Release, ReleaseProject, ReleaseResponse,
    ReleaseSummary, UpdateOrgRelease, UpdateRelease,
};
pub use role::{grants_of, Permission, PersonalAccess, PluginGrant, Role, RoleAssignment};
pub use span_v2::{parse_span_v2_container, SpanV2Entry};
pub use stats::{EventTimeseriesPoint, MetricDelta, ProjectStatsSummary};
pub use storage::{
    CleanupCounts, CleanupFilter, CleanupFrequency, CleanupKind, CleanupRequest, CleanupState,
    CleanupStatus, CompactedTable, Compaction, KindAge, ProjectAge, ProjectRetention,
    ProjectStorage, RetentionResponse, RetentionRun, RetentionSettings, RetentionWindows,
    SourceMapGcResult, SourceMapStorage, StorageAge, StorageSummary, TableSize, AGE_BUCKET_DAYS,
};
pub use transaction::{
    span_attributes, OverviewFigures, QueryCall, QueryDetailResponse, QueryStatsResponse,
    QueryTransaction, SpanColumns, SpanDetailResponse, SpanResponse, TimeBreakdownResponse,
    TransactionDetailResponse, TransactionOverviewResponse, TransactionPerformanceIssue,
    TransactionResponse, TransactionStatsResponse, TransactionTimeseriesPoint,
};
pub use user::{ChangePasswordRequest, CreateUserRequest, LoginRequest, User, UserRole};
