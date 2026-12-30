//! Alert models for the notification system.
//!
//! This module contains models for alert integrations (global credentials),
//! alert rules (per-project triggers), and alert history (audit log).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use std::collections::HashMap;
use uuid::Uuid;

/// Type of notification provider (replaces ChannelType)
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, schemars::JsonSchema,
)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[sqlx(type_name = "text", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum ProviderType {
    Webhook,
    Email,
    Slack,
    // Explicit renames: the container-level `lowercase` would silently produce
    // "customwebhook" from the variant name. The wire/DB string is
    // `custom_webhook` everywhere (CHECK constraints, client enum, i18n).
    #[serde(rename = "custom_webhook")]
    #[sqlx(rename = "custom_webhook")]
    CustomWebhook,
}

impl std::fmt::Display for ProviderType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProviderType::Webhook => write!(f, "webhook"),
            ProviderType::Email => write!(f, "email"),
            ProviderType::Slack => write!(f, "slack"),
            ProviderType::CustomWebhook => write!(f, "custom_webhook"),
        }
    }
}

/// What a response shows in place of a secret.
pub const SECRET_MASK: &str = "****";

impl ProviderType {
    /// Credential keys that are write-only, like Sentry's `"type": "secret"`
    /// integration fields: no response returns them, and an update that leaves
    /// one out keeps the stored value. `headers` is an object: its names stay
    /// visible, its values (usually tokens) do not.
    fn secret_fields(self) -> &'static [&'static str] {
        match self {
            ProviderType::Email => &["smtp_password"],
            ProviderType::Slack => &["token"],
            ProviderType::Webhook | ProviderType::CustomWebhook => &["secret", "headers"],
        }
    }

    /// Replaces every secret in `credentials` with [`SECRET_MASK`].
    pub fn mask_secrets(self, credentials: &mut serde_json::Value) {
        let Some(fields) = credentials.as_object_mut() else {
            return;
        };
        for &key in self.secret_fields() {
            match fields.get_mut(key) {
                Some(serde_json::Value::Object(headers)) => {
                    headers.values_mut().for_each(|v| *v = SECRET_MASK.into())
                }
                Some(v) if !v.is_null() => *v = SECRET_MASK.into(),
                _ => {}
            }
        }
    }

    /// Fills the secrets an update left out, or sent back as the mask it read,
    /// from `stored`. Not across a change of Slack `method`, where the old
    /// method's secret means nothing. A mask with nothing stored behind it is
    /// refused, never saved: it would go out in place of the credential.
    pub fn keep_secrets(
        self,
        stored: &serde_json::Value,
        credentials: &mut serde_json::Value,
    ) -> crate::error::AppResult<()> {
        let unresolved = |key: &str| {
            crate::error::AppError::Validation(format!(
                "credentials.{key}: \"{SECRET_MASK}\" stands for a stored value and there is none; send the real value"
            ))
        };
        let stored = stored
            .as_object()
            .filter(|_| stored.get("method") == credentials.get("method"));
        let Some(fields) = credentials.as_object_mut() else {
            return Ok(());
        };
        for &key in self.secret_fields() {
            let old = stored.and_then(|s| s.get(key));
            match (fields.get_mut(key), old) {
                (None, Some(old)) => {
                    fields.insert(key.to_string(), old.clone());
                }
                (Some(v), Some(old)) if *v == SECRET_MASK && !old.is_object() => *v = old.clone(),
                (Some(serde_json::Value::Object(headers)), old) => {
                    for (name, v) in headers.iter_mut() {
                        if *v != SECRET_MASK {
                            continue;
                        }
                        // Header names are case-insensitive.
                        *v = old
                            .and_then(|o| o.as_object())
                            .and_then(|o| o.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)))
                            .map(|(_, old)| old.clone())
                            .ok_or_else(|| unresolved(key))?;
                    }
                }
                (Some(v), _) if *v == SECRET_MASK => return Err(unresolved(key)),
                _ => {}
            }
        }
        Ok(())
    }
}

/// Type of alert trigger
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, schemars::JsonSchema,
)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[sqlx(type_name = "varchar", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum AlertType {
    NewIssue,
    Regression,
    /// A user feedback was submitted (each feedback is its own issue).
    NewFeedback,
    /// Any event of an issue, new or not: Sentry's "The event occurs".
    NewEvent,
    /// An issue archived until escalating escalated: Sentry's "An issue
    /// escalates".
    Escalating,
    /// An issue was resolved, by hand or by Rustrak: Sentry's "An issue is
    /// resolved".
    Resolved,
}

impl std::fmt::Display for AlertType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AlertType::NewIssue => write!(f, "new_issue"),
            AlertType::Regression => write!(f, "regression"),
            AlertType::NewFeedback => write!(f, "new_feedback"),
            AlertType::NewEvent => write!(f, "new_event"),
            AlertType::Escalating => write!(f, "escalating"),
            AlertType::Resolved => write!(f, "resolved"),
        }
    }
}

/// Status of an alert delivery attempt
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[sqlx(type_name = "varchar", rename_all = "lowercase")]
#[serde(rename_all = "lowercase")]
pub enum AlertStatus {
    Pending,
    Sent,
    Failed,
    Skipped,
}

/// Global alert integration record — stores credentials only, no routing.
#[derive(Debug, Clone, Serialize, FromRow)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AlertIntegration {
    pub id: i32,
    pub name: String,
    pub provider_type: ProviderType,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub credentials: serde_json::Value,
    pub is_enabled: bool,
    pub failure_count: i32,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub last_failure_at: Option<DateTime<Utc>>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub last_failure_message: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub last_success_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// DTO for creating an alert integration
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateAlertIntegration {
    #[schemars(description = "Channel name, unique")]
    pub name: String,
    #[schemars(description = "Provider: slack, email, webhook or custom_webhook")]
    pub provider_type: ProviderType,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    #[schemars(description = "Provider-specific credentials")]
    pub credentials: serde_json::Value,
    #[serde(default = "default_true")]
    #[schemars(description = "Whether alerts are delivered to it (default true)")]
    pub is_enabled: bool,
}

/// DTO for updating an alert integration
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateAlertIntegration {
    #[schemars(description = "New name")]
    pub name: Option<String>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    #[schemars(description = "Replacement credentials")]
    pub credentials: Option<serde_json::Value>,
    #[schemars(description = "Enable or disable")]
    pub is_enabled: Option<bool>,
}

fn default_true() -> bool {
    true
}

// =============================================================================
// Routing Override Flat Structs (NO serde tag)
//
// routing_override JSON never carries a `provider_type` discriminator field.
// validate_routing_override uses `match provider_type` and deserializes into
// the appropriate flat struct. These structs must NOT use #[serde(tag)].
// =============================================================================

/// Per-rule routing override for Slack integrations.
///
/// For bot_token method: channel is required; username and icon_emoji are optional.
/// For webhook method: routing_override is always `{}`.
///
/// **No `provider_type` field in JSON** — deserialized using known provider type.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlackRoutingOverride {
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub icon_emoji: Option<String>,
}

/// Per-rule routing override for Email integrations.
///
/// recipients is required and must contain at least one valid address.
///
/// **No `provider_type` field in JSON** — deserialized using known provider type.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmailRoutingOverride {
    #[serde(default)]
    pub recipients: Vec<String>,
}

/// Per-rule routing override for Webhook and Custom Webhook integrations.
///
/// url overrides the credential-level url when present.
/// extra_headers are merged with (and override) credential-level headers.
///
/// **No `provider_type` field in JSON** — deserialized using known provider type.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookRoutingOverride {
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub extra_headers: Option<HashMap<String, String>>,
}

/// Junction record linking an alert rule to an integration with per-rule routing.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AlertRuleChannel {
    pub alert_rule_id: i32,
    pub integration_id: i32,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub routing_override: serde_json::Value,
}

/// Webhook integration credentials
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookConfig {
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub secret: Option<String>,
    #[serde(default)]
    pub headers: Option<HashMap<String, String>>,
}

/// Custom Webhook integration credentials.
///
/// Same delivery as [`WebhookConfig`] plus a user-supplied Minijinja template
/// that renders the request body from the [`AlertPayload`] context. The
/// rendered result must be valid JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomWebhookConfig {
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub secret: Option<String>,
    #[serde(default)]
    pub headers: Option<HashMap<String, String>>,
    pub template: String,
}

/// Email integration credentials
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmailConfig {
    #[serde(default)]
    pub smtp_host: Option<String>,
    #[serde(default)]
    pub smtp_port: Option<u16>,
    #[serde(default)]
    pub smtp_username: Option<String>,
    #[serde(default)]
    pub smtp_password: Option<String>,
    #[serde(default)]
    pub from_address: Option<String>,
}

/// Slack credentials — tagged enum over delivery method.
///
/// Serialises as `{"method":"webhook",...}` or `{"method":"bot_token",...}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum SlackConfig {
    Webhook(SlackWebhookConfig),
    BotToken(SlackBotTokenConfig),
}

/// Config for the Incoming Webhook delivery method.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlackWebhookConfig {
    pub webhook_url: String,
}

/// Config for the Bot Token (chat.postMessage) delivery method.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlackBotTokenConfig {
    pub token: String,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub icon_emoji: Option<String>,
}

/// Per-project alert rule configuration
#[derive(Debug, Clone, Serialize, FromRow)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AlertRule {
    pub id: i32,
    pub project_id: i32,
    pub name: String,
    /// Any of these fires the rule.
    #[sqlx(json)]
    pub alert_types: Vec<AlertType>,
    pub is_enabled: bool,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub conditions: serde_json::Value,
    pub cooldown_minutes: i32,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub last_triggered_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// DTO for creating an alert rule
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateAlertRule {
    #[schemars(description = "Rule name")]
    pub name: String,
    /// Any of these fires the rule, once per event. A single one is also
    /// taken under its old name, `alert_type`.
    #[serde(alias = "alert_type", deserialize_with = "one_or_many")]
    #[schemars(
        description = "What fires the rule, any of: new_issue, regression, new_feedback, new_event (any event of an issue), escalating, resolved"
    )]
    pub alert_types: Vec<AlertType>,
    #[serde(default = "default_conditions")]
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    #[schemars(
        description = "Narrows what fires: { min_level?, environments?, min_events?, issue_type?: { include, value } }"
    )]
    pub conditions: serde_json::Value,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(minimum = 0))]
    #[schemars(description = "Minutes to wait before the rule fires again for the same issue")]
    pub cooldown_minutes: i32,
    #[serde(default)]
    #[schemars(description = "Alert channels the rule notifies")]
    pub channels: Vec<AlertRuleChannelInput>,
}

/// A list of triggers, or the single one rules had before.
#[derive(Deserialize)]
#[serde(
    untagged,
    expecting = "expected alert types: new_issue, regression, new_feedback, new_event, escalating or resolved"
)]
enum OneOrMany {
    One(AlertType),
    Many(Vec<AlertType>),
}

impl From<OneOrMany> for Vec<AlertType> {
    fn from(given: OneOrMany) -> Self {
        match given {
            OneOrMany::One(one) => vec![one],
            OneOrMany::Many(many) => many,
        }
    }
}

fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<AlertType>, D::Error> {
    OneOrMany::deserialize(d).map(Into::into)
}

fn some_one_or_many<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<AlertType>>, D::Error> {
    Ok(Option::<OneOrMany>::deserialize(d)?.map(Into::into))
}

fn default_conditions() -> serde_json::Value {
    serde_json::json!({})
}

/// DTO for a channel with routing override in rule create/update
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AlertRuleChannelInput {
    #[schemars(description = "Alert channel ID")]
    pub integration_id: i32,
    #[serde(default = "default_empty_object")]
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    #[schemars(
        description = "Per-rule routing for this channel. email needs { recipients: [...] }; slack bot_token takes { channel }, required unless the channel sets one; webhook and custom_webhook take { url?, extra_headers? }. {} keeps the channel's own settings, except for email."
    )]
    pub routing_override: serde_json::Value,
}

fn default_empty_object() -> serde_json::Value {
    serde_json::json!({})
}

/// DTO for updating an alert rule
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateAlertRule {
    #[schemars(description = "Rule name")]
    pub name: Option<String>,
    /// What the rule fires on, replaced whole. A single one is also taken
    /// under its old name, `alert_type`.
    #[serde(default, alias = "alert_type", deserialize_with = "some_one_or_many")]
    pub alert_types: Option<Vec<AlertType>>,
    #[schemars(description = "false pauses the rule without deleting it")]
    pub is_enabled: Option<bool>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    #[schemars(
        description = "Narrows what fires: { min_level?, environments?, min_events?, issue_type?: { include, value } }"
    )]
    pub conditions: Option<serde_json::Value>,
    #[cfg_attr(feature = "openapi", schema(minimum = 0))]
    #[schemars(description = "Minutes to wait before the rule fires again for the same issue")]
    pub cooldown_minutes: Option<i32>,
    #[schemars(description = "Alert channels the rule notifies; replaces the linked ones whole")]
    pub channels: Option<Vec<AlertRuleChannelInput>>,
}

/// Response for alert rule including linked integration info
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AlertRuleResponse {
    pub id: i32,
    pub project_id: i32,
    pub name: String,
    /// Any of these fires the rule.
    pub alert_types: Vec<AlertType>,
    pub is_enabled: bool,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub conditions: serde_json::Value,
    pub cooldown_minutes: i32,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub last_triggered_at: Option<DateTime<Utc>>,
    /// All linked integrations including routing_override per channel.
    pub channels: Vec<AlertRuleChannelInput>,
    /// Flat list of integration IDs (backward compat, derived from channels).
    pub integration_ids: Vec<i32>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl AlertRule {
    /// Converts to response. `channels` includes routing_override per integration;
    /// `integration_ids` is derived from it for backward compat.
    pub fn to_response(&self, channels: Vec<AlertRuleChannelInput>) -> AlertRuleResponse {
        let integration_ids = channels.iter().map(|c| c.integration_id).collect();
        AlertRuleResponse {
            id: self.id,
            project_id: self.project_id,
            name: self.name.clone(),
            alert_types: self.alert_types.clone(),
            is_enabled: self.is_enabled,
            conditions: self.conditions.clone(),
            cooldown_minutes: self.cooldown_minutes,
            last_triggered_at: self.last_triggered_at,
            channels,
            integration_ids,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

/// Levels from quietest to loudest, the order `min_level` compares in.
const LEVELS: [&str; 5] = ["debug", "info", "warning", "error", "fatal"];

/// The `issues.issue_type`s a rule can filter on. Feedback has its own
/// trigger, `new_feedback`, so it is not one of them.
const ISSUE_TYPES: [&str; 2] = ["error", super::uptime::UPTIME_ISSUE_TYPE];

/// The filters a rule's `conditions` hold. Every one is optional; a rule with
/// none fires the way rules always did.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct RuleConditions {
    /// The quietest level that still fires.
    pub min_level: Option<String>,
    /// When non-empty, the only environments that fire.
    #[serde(default)]
    pub environments: Vec<String>,
    /// A new issue fires on the event that brings it to this count instead of
    /// on its first one.
    pub min_events: Option<i32>,
    /// The issue's type is (or, with `include: false`, is not) this one.
    pub issue_type: Option<IssueTypeCondition>,
}

/// Sentry's `IssueTypeFilter`: `{ "include": true, "value": "<type>" }`.
#[derive(Debug, Serialize, Deserialize)]
pub struct IssueTypeCondition {
    #[serde(default = "default_true")]
    pub include: bool,
    pub value: String,
}

impl RuleConditions {
    pub fn parse(value: &serde_json::Value) -> crate::error::AppResult<Self> {
        let invalid = |e: String| crate::error::AppError::Validation(format!("conditions: {e}"));
        let conditions: Self =
            serde_json::from_value(value.clone()).map_err(|e| invalid(e.to_string()))?;
        if let Some(level) = &conditions.min_level
            && !LEVELS.contains(&level.as_str())
        {
            return Err(invalid(format!("unknown level '{level}'")));
        }
        if conditions.min_events.is_some_and(|n| n < 1) {
            return Err(invalid("min_events must be at least 1".into()));
        }
        if let Some(t) = &conditions.issue_type
            && !ISSUE_TYPES.contains(&t.value.as_str())
        {
            return Err(invalid(format!("unknown issue type '{}'", t.value)));
        }
        Ok(conditions)
    }

    /// Conditions read back from storage. They were validated on the way in;
    /// one that no longer parses filters nothing rather than silencing what
    /// it guards, and says so in the log.
    pub fn from_stored(value: &serde_json::Value) -> Self {
        Self::parse(value).unwrap_or_else(|e| {
            log::warn!("Stored conditions {value} no longer parse ({e}); filtering nothing");
            Self::default()
        })
    }

    /// Whether an event with this level and environment, being the issue's
    /// `event_count`th, fires a rule of `alert_type` for an issue of
    /// `issue_type`.
    pub fn matches(
        &self,
        alert_type: AlertType,
        issue_type: &str,
        level: Option<&str>,
        environment: Option<&str>,
        event_count: i32,
    ) -> bool {
        let rank = |l: &str| LEVELS.iter().position(|x| *x == l);
        // An event without a level is an error, as Sentry stores it.
        // A resolution is not an event and has no level to compare, so the
        // filter never passes one, as in Sentry's `LevelConditionHandler`.
        let level_ok = self.min_level.as_deref().is_none_or(|min| {
            alert_type != AlertType::Resolved && rank(level.unwrap_or("error")) >= rank(min)
        });
        let environment_ok = self.environments.is_empty()
            || environment.is_some_and(|e| self.environments.iter().any(|x| x == e));
        let count_ok =
            alert_type != AlertType::NewIssue || event_count == self.min_events.unwrap_or(1).max(1);
        let type_ok = self
            .issue_type
            .as_ref()
            .is_none_or(|t| (t.value == issue_type) == t.include);
        level_ok && environment_ok && count_ok && type_ok
    }
}

/// Alert delivery history record (audit log and retry queue)
#[derive(Debug, Clone, Serialize, FromRow)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AlertHistory {
    pub id: i64,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub alert_rule_id: Option<i32>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub integration_id: Option<i32>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub issue_id: Option<Uuid>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub project_id: Option<i32>,
    pub alert_type: String,
    pub channel_type: String,
    pub channel_name: String,
    #[serde(skip_serializing)]
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub payload: serde_json::Value,
    pub status: AlertStatus,
    pub attempt_count: i32,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub next_retry_at: Option<DateTime<Utc>>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub error_message: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub http_status_code: Option<i32>,
    pub idempotency_key: String,
    pub created_at: DateTime<Utc>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub sent_at: Option<DateTime<Utc>>,
}

/// One UTC day of deliveries, by outcome: one rule's when the request named
/// a rule, the whole project's otherwise.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AlertHistoryDay {
    /// Midnight UTC.
    pub day: DateTime<Utc>,
    pub sent: i64,
    pub failed: i64,
    pub skipped: i64,
}

/// Payload sent to notification integrations
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertPayload {
    /// Unique alert ID for idempotency
    pub alert_id: String,
    /// Type of alert (new_issue, regression, new_feedback)
    pub alert_type: String,
    /// Timestamp when alert was triggered
    pub triggered_at: DateTime<Utc>,
    /// Project information
    pub project: ProjectInfo,
    /// Issue information
    pub issue: IssueInfo,
    /// URL to view the issue in the dashboard
    pub issue_url: String,
    /// The event that fired the alert. Empty in a retry queued before
    /// alerts carried it.
    #[serde(default)]
    pub event: EventInfo,
    /// Actor that triggered the alert
    pub actor: String,
}

/// Project information for alert payload
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectInfo {
    pub id: i32,
    pub name: String,
    pub slug: String,
}

/// The event an alert fired on, like Sentry's `error.created` data.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EventInfo {
    /// The id its SDK reported, 32 hex digits.
    pub id: String,
    /// The event in the dashboard.
    pub url: String,
}

/// Issue information for alert payload
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssueInfo {
    pub id: String,
    pub short_id: String,
    pub title: String,
    pub level: Option<String>,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    pub event_count: i32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use serde_json::json;

    #[test]
    fn custom_webhook_provider_type_is_snake_case_everywhere() {
        // The wire string must match the DB CHECK, the client enum and i18n
        // lookups. Container-level `lowercase` alone would produce
        // "customwebhook"; the explicit variant renames must win.
        assert_eq!(
            serde_json::to_value(ProviderType::CustomWebhook).unwrap(),
            json!("custom_webhook")
        );
        assert_eq!(
            serde_json::from_value::<ProviderType>(json!("custom_webhook")).unwrap(),
            ProviderType::CustomWebhook
        );
        assert_eq!(ProviderType::CustomWebhook.to_string(), "custom_webhook");
    }

    #[test]
    fn alert_history_payload_is_internal_only() {
        let now = Utc::now();
        let history = AlertHistory {
            id: 1,
            alert_rule_id: None,
            integration_id: None,
            issue_id: None,
            project_id: None,
            alert_type: "new_issue".into(),
            channel_type: "webhook".into(),
            channel_name: "test".into(),
            payload: json!({"secret": true}),
            status: AlertStatus::Pending,
            attempt_count: 0,
            next_retry_at: None,
            error_message: None,
            http_status_code: None,
            idempotency_key: "key".into(),
            created_at: now,
            sent_at: None,
        };
        assert!(
            !serde_json::to_value(history)
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("payload")
        );
    }

    fn conditions(value: serde_json::Value) -> RuleConditions {
        RuleConditions::parse(&value).expect("valid conditions")
    }

    #[test]
    fn empty_conditions_fire_new_issues_on_their_first_event() {
        let c = conditions(json!({}));
        assert!(c.matches(AlertType::NewIssue, "error", Some("info"), None, 1));
        assert!(!c.matches(AlertType::NewIssue, "error", Some("info"), None, 2));
        assert!(c.matches(AlertType::Regression, "error", None, None, 40));
    }

    #[test]
    fn min_events_fires_a_new_issue_once_when_it_reaches_the_count() {
        let c = conditions(json!({ "min_events": 10 }));
        assert!(!c.matches(AlertType::NewIssue, "error", None, None, 1));
        assert!(c.matches(AlertType::NewIssue, "error", None, None, 10));
        assert!(!c.matches(AlertType::NewIssue, "error", None, None, 11));
        // A regression is already an issue that matters: the count is not its gate.
        assert!(c.matches(AlertType::Regression, "error", None, None, 3));
    }

    #[test]
    fn min_level_drops_quieter_events_and_unlevelled_ones_count_as_error() {
        let c = conditions(json!({ "min_level": "error" }));
        assert!(c.matches(AlertType::NewIssue, "error", Some("fatal"), None, 1));
        assert!(c.matches(AlertType::NewIssue, "error", Some("error"), None, 1));
        assert!(c.matches(AlertType::NewIssue, "error", None, None, 1));
        assert!(!c.matches(AlertType::NewIssue, "error", Some("warning"), None, 1));
    }

    /// Sentry's `LevelConditionHandler` reads the level of an event, and a
    /// resolution is not one: the filter never passes.
    #[test]
    fn min_level_never_passes_a_resolution() {
        let c = conditions(json!({ "min_level": "debug" }));
        assert!(!c.matches(AlertType::Resolved, "error", Some("fatal"), None, 1));
        assert!(conditions(json!({})).matches(AlertType::Resolved, "error", None, None, 1));
    }

    #[test]
    fn environments_keep_only_the_listed_ones() {
        let c = conditions(json!({ "environments": ["production"] }));
        assert!(c.matches(AlertType::NewIssue, "error", None, Some("production"), 1));
        assert!(!c.matches(AlertType::NewIssue, "error", None, Some("staging"), 1));
        assert!(!c.matches(AlertType::NewIssue, "error", None, None, 1));
    }

    #[test]
    fn issue_type_keeps_only_that_type_or_every_other_one() {
        let only = conditions(json!({ "issue_type": { "value": "uptime_domain_failure" } }));
        assert!(only.matches(AlertType::NewIssue, "uptime_domain_failure", None, None, 1));
        assert!(!only.matches(AlertType::NewIssue, "error", None, None, 1));

        let not = conditions(json!({
            "issue_type": { "include": false, "value": "uptime_domain_failure" }
        }));
        assert!(!not.matches(
            AlertType::Regression,
            "uptime_domain_failure",
            None,
            None,
            2
        ));
        assert!(not.matches(AlertType::Regression, "error", None, None, 2));
    }

    #[test]
    fn invalid_conditions_are_rejected() {
        assert!(RuleConditions::parse(&json!({ "min_level": "loud" })).is_err());
        assert!(RuleConditions::parse(&json!({ "min_events": 0 })).is_err());
        assert!(RuleConditions::parse(&json!({ "environments": "production" })).is_err());
        assert!(RuleConditions::parse(&json!({ "issue_type": { "value": "outage" } })).is_err());
    }
}
