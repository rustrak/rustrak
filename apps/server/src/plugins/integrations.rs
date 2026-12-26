//! A plugin's sends through the integrations configured in Rustrak: `slack`,
//! `email`, `webhook`, `custom-webhook`, `direct`, `github` and `gitlab` in
//! `wit/plugin.wit` (0.1.4), `ctx.slack("alerts")` and the rest in the SDK.
//!
//! Most plugins send through integration settings: an admin picks one of the
//! instance's integrations and where it sends, as an alert rule's channel,
//! for the instance or a project; the plugin names the setting. A plugin
//! whose own users pick (an automation's step) declares
//! `capabilities.direct_integrations` instead and sends through the ones the
//! owner shares with it, wherever it says. Either way the host reads the
//! credentials and sends with the alert notifiers, so the timeout, the
//! signature and the destinations Rustrak refuses are the alerts'. Nothing
//! the plugin receives back carries a secret. One attempt per call:
//! retrying is the plugin's, with a job.
//!
//! GitHub needs neither, the App is the instance's one: code that calls it
//! declares `capabilities.github` or is refused at install, and it acts on an
//! issue in a project the plugin is active in and, on a route, one the person
//! calling it may change. GitLab has its own independent capability and
//! restricts calls to the project's active GitLab binding.

use serde_json::Value;
use uuid::Uuid;

use super::core_api::{Caller, CoreAnswer, CoreCall, CoreFailure, Via, failure};
use super::runtime::{github as gh, gitlab as gl, integration_types as it, webhook_types as wt};
use crate::error::AppError;
use crate::models::alert::SECRET_MASK;
use crate::models::github::{CreateGitHubIssue, IssueLink};
use crate::models::rbac::{Action, Resource};
use crate::models::{
    AlertIntegration, AlertRuleChannelInput, CustomWebhookConfig, EmailConfig,
    EmailRoutingOverride, ProviderType, SlackConfig, SlackRoutingOverride, WebhookConfig,
    WebhookRoutingOverride,
};
use crate::services::github::{GitHubService, sync};
use crate::services::notification::{
    CustomWebhookNotifier, EmailNotifier, NotificationResult, SlackNotifier, WebhookNotifier,
};
use crate::services::{AlertService, IssueService, ProjectService};

impl Caller {
    /// Runs one of the integration calls.
    pub(super) async fn integration(&self, call: CoreCall) -> Result<CoreAnswer, CoreFailure> {
        match call {
            CoreCall::GitLabRepositories
            | CoreCall::GitLabCreateIssue(..)
            | CoreCall::GitLabComment(..)
                if !self.gitlab =>
            {
                Err(CoreFailure::Forbidden)
            }
            CoreCall::Slack(via, message) => {
                let (integration, routed) = self.through(ProviderType::Slack, via).await?;
                let config: SlackConfig = read(&integration, &integration.credentials)?;
                let routing: SlackRoutingOverride = read(&integration, &routed)?;
                let mut body = serde_json::json!({ "text": message.text });
                if let Some(blocks) = message.blocks {
                    body["blocks"] = serde_json::from_str(&blocks)
                        .map_err(|e| CoreFailure::Invalid(format!("blocks is not JSON: {e}")))?;
                }
                let sent = SlackNotifier::new()
                    .send_message(&config, &routing, body)
                    .await;
                delivered(&integration, &routed, sent).map(|_| CoreAnswer::Done)
            }
            CoreCall::Email(via, message) => {
                let (integration, routed) = self.through(ProviderType::Email, via).await?;
                let config: EmailConfig = read(&integration, &integration.credentials)?;
                let routing: EmailRoutingOverride = read(&integration, &routed)?;
                let sent = EmailNotifier::new(self.smtp.clone())
                    .send_text(
                        &config,
                        &routing.recipients,
                        &message.subject,
                        &message.body,
                        &self.plugin,
                    )
                    .await;
                delivered(&integration, &routed, sent).map(|_| CoreAnswer::Done)
            }
            CoreCall::Webhook(via, body) => {
                let (integration, routed) = self.through(ProviderType::Webhook, via).await?;
                let config: WebhookConfig = read(&integration, &integration.credentials)?;
                let routing: WebhookRoutingOverride = read(&integration, &routed)?;
                serde_json::from_str::<serde::de::IgnoredAny>(&body)
                    .map_err(|e| CoreFailure::Invalid(format!("the body is not JSON: {e}")))?;
                let sent = WebhookNotifier::new()
                    .send_body(
                        &config,
                        &routing,
                        body.into_bytes(),
                        &Uuid::new_v4().to_string(),
                        Some(&self.plugin),
                    )
                    .await;
                delivered(&integration, &routed, sent).map(CoreAnswer::Webhook)
            }
            CoreCall::CustomWebhook(via, context) => {
                let (integration, routed) = self.through(ProviderType::CustomWebhook, via).await?;
                let config: CustomWebhookConfig = read(&integration, &integration.credentials)?;
                let routing: WebhookRoutingOverride = read(&integration, &routed)?;
                let context: Value = serde_json::from_str(&context)
                    .ok()
                    .filter(Value::is_object)
                    .ok_or_else(|| {
                        CoreFailure::Invalid("the context is not a JSON object".into())
                    })?;
                let sent = CustomWebhookNotifier::new()
                    .send_rendered(
                        &config,
                        &routing,
                        &context,
                        &Uuid::new_v4().to_string(),
                        Some(&self.plugin),
                    )
                    .await
                    .map_err(|e| CoreFailure::Invalid(redact(&integration, &routed, &e)))?;
                delivered(&integration, &routed, sent).map(CoreAnswer::Webhook)
            }
            CoreCall::Shared => {
                let mut shared = Vec::new();
                for id in self.shared().await? {
                    let integration = AlertService::get_channel(&self.pool, id)
                        .await
                        .map_err(failure)?;
                    if !self.direct.contains(&integration.provider_type) {
                        continue;
                    }
                    let kind = match integration.provider_type {
                        ProviderType::Slack => it::IntegrationKind::Slack,
                        ProviderType::Email => it::IntegrationKind::Email,
                        ProviderType::Webhook => it::IntegrationKind::Webhook,
                        ProviderType::CustomWebhook => it::IntegrationKind::CustomWebhook,
                    };
                    shared.push(it::Integration {
                        id: id.unsigned_abs(),
                        name: integration.name,
                        kind,
                    });
                }
                Ok(CoreAnswer::Integrations(shared))
            }
            CoreCall::GitLabRepositories => {
                let rows: Vec<(i32, String)> = sqlx::query_as(
                    "SELECT project_id, repo_full_name
                     FROM gitlab_repositories
                     ORDER BY repo_full_name",
                )
                .fetch_all(&self.pool)
                .await
                .map_err(|e| failure(e.into()))?;
                let mut repos = Vec::new();
                for (id, name) in rows {
                    if self.active(id).await?
                        && self.person.as_ref().is_none_or(|(_, access)| {
                            access.can(Resource::ProjectGitlab, Action::Read, Some(id))
                        })
                        && repos.last() != Some(&name)
                    {
                        repos.push(name);
                    }
                }
                Ok(CoreAnswer::Repositories(repos))
            }
            CoreCall::GitLabCreateIssue(id, new) => {
                let issue = self.repository_issue(&id).await?;
                let project = ProjectService::get_by_id(&self.pool, issue.project_id)
                    .await
                    .map_err(failure)?;
                let input = crate::models::gitlab::CreateGitLabIssue {
                    title: new.title,
                    body: new.body,
                    labels: new.labels,
                    assignee: new.assignee,
                };
                let link = crate::services::gitlab::sync::create(
                    &self.pool,
                    &project,
                    &issue,
                    input,
                    new.repository.as_deref(),
                    self.user_id(),
                    &self.dashboard_url,
                )
                .await
                .map_err(failure)?;
                Ok(CoreAnswer::GitLabLinks(vec![gitlab_link(link)]))
            }
            CoreCall::GitLabComment(id, text) => {
                let issue = self.repository_issue(&id).await?;
                let links = crate::services::gitlab::sync::mirror_comment(
                    &self.pool,
                    issue.id,
                    self.user_id(),
                    Some(&self.plugin),
                    &text,
                    true,
                )
                .await
                .map_err(failure)?;
                Ok(CoreAnswer::GitLabLinks(
                    links.into_iter().map(gitlab_link).collect(),
                ))
            }
            CoreCall::GitHubRepositories => {
                let repos = GitHubService::repositories(&self.pool)
                    .await
                    .map_err(failure)?
                    .into_iter()
                    .map(|r| r.full_name)
                    .collect();
                Ok(CoreAnswer::Repositories(repos))
            }
            CoreCall::GitHubCreateIssue(id, new) => {
                let issue = self.repository_issue(&id).await?;
                let project = ProjectService::get_by_id(&self.pool, issue.project_id)
                    .await
                    .map_err(failure)?;
                let input = CreateGitHubIssue {
                    title: new.title,
                    body: new.body,
                    labels: new.labels,
                    assignee: new.assignee,
                };
                let link = sync::create_issue(
                    &self.pool,
                    &project,
                    &issue,
                    input,
                    new.repository.as_deref(),
                    self.user_id(),
                    &self.dashboard_url,
                )
                .await
                .map_err(failure)?;
                Ok(CoreAnswer::Links(vec![link_record(link)]))
            }
            CoreCall::GitHubComment(id, text) => {
                let issue = self.repository_issue(&id).await?;
                let links =
                    sync::comment(&self.pool, issue.id, self.user_id(), &self.plugin, &text)
                        .await
                        .map_err(failure)?;
                Ok(CoreAnswer::Links(
                    links.into_iter().map(link_record).collect(),
                ))
            }
            _ => Err(CoreFailure::Other("not an integration call".into())),
        }
    }

    /// The integration a send of `kind` goes through, turned on, and where
    /// it sends.
    async fn through(
        &self,
        kind: ProviderType,
        via: Via,
    ) -> Result<(AlertIntegration, Value), CoreFailure> {
        let (integration, routing) = match via {
            Via::Setting(key, value) => {
                if self.settings.get(&key) != Some(&kind) {
                    return Err(CoreFailure::Forbidden);
                }
                // Checked when it was written; unreadable now is unset.
                let set: AlertRuleChannelInput = value
                    .and_then(|v| serde_json::from_value(v).ok())
                    .ok_or(CoreFailure::NotSet)?;
                match AlertService::get_channel(&self.pool, set.integration_id).await {
                    Ok(i) if i.provider_type == kind => (i, set.routing_override),
                    Ok(_) | Err(AppError::NotFound(_)) => return Err(CoreFailure::NotSet),
                    Err(e) => return Err(failure(e)),
                }
            }
            Via::Direct(id, routing) => {
                let id = i32::try_from(id).map_err(|_| CoreFailure::Forbidden)?;
                if !self.direct.contains(&kind) || !self.shared().await?.contains(&id) {
                    return Err(CoreFailure::Forbidden);
                }
                let integration = AlertService::get_channel(&self.pool, id)
                    .await
                    .map_err(failure)?;
                if integration.provider_type != kind {
                    return Err(CoreFailure::Forbidden);
                }
                crate::routes::alerts::validate_routing_override(
                    kind,
                    &integration.credentials,
                    &routing,
                )
                .map_err(failure)?;
                (integration, routing)
            }
        };
        if !integration.is_enabled {
            return Err(CoreFailure::Disabled);
        }
        Ok((integration, routing))
    }

    /// The ids of the integrations the owner shares with it.
    async fn shared(&self) -> Result<Vec<i32>, CoreFailure> {
        sqlx::query_scalar(
            "SELECT integration_id
         FROM plugin_integrations
         WHERE plugin_id = $1 \
         ORDER BY integration_id",
        )
        .bind(&*self.plugin)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| failure(e.into()))
    }

    /// The issue `id`, once the plugin may act on it: active in its
    /// project, and on a route, the person calling it may change it.
    async fn repository_issue(&self, id: &str) -> Result<crate::models::Issue, CoreFailure> {
        let id: Uuid = id
            .parse()
            .map_err(|_| CoreFailure::Invalid(format!("{id} is not an issue id")))?;
        let issue = IssueService::get_by_id(&self.pool, id)
            .await
            .map_err(failure)?;
        if !self.active(issue.project_id).await? {
            return Err(CoreFailure::NotFound);
        }
        if let Some((_, access)) = &self.person {
            if !access.can(Resource::Project, Action::Read, Some(issue.project_id)) {
                return Err(CoreFailure::NotFound);
            }
            if !access.can(Resource::Issues, Action::Update, Some(issue.project_id)) {
                return Err(CoreFailure::Forbidden);
            }
        }
        Ok(issue)
    }

    fn user_id(&self) -> Option<i32> {
        self.person
            .as_ref()
            .and_then(|(user, _)| user.as_ref().map(|u| u.id))
    }
}

/// The integration's credentials, or where it sends, as its provider reads
/// them.
fn read<T: serde::de::DeserializeOwned>(
    integration: &AlertIntegration,
    value: &Value,
) -> Result<T, CoreFailure> {
    serde_json::from_value(value.clone()).map_err(|_| {
        CoreFailure::Other(format!(
            "the {} integration is configured in a way Rustrak cannot read",
            integration.provider_type
        ))
    })
}

/// What a notifier answered, as the plugin sees it: the endpoint's answer,
/// or why it failed with the integration's secrets, and its routing's,
/// taken out.
fn delivered(
    integration: &AlertIntegration,
    routed: &Value,
    sent: NotificationResult,
) -> Result<wt::WebhookResponse, CoreFailure> {
    if sent.success {
        return Ok(wt::WebhookResponse {
            status: sent.http_status.unwrap_or(200),
            body: redact(integration, routed, &sent.response_body.unwrap_or_default()),
        });
    }
    let message = redact(integration, routed, &sent.error_message.unwrap_or_default());
    Err(match (sent.http_status, message.as_str()) {
        (Some(status), _) => CoreFailure::Provider(Some(status), message),
        (None, "Request timed out") => CoreFailure::Timeout,
        (None, m) if m == "Connection failed" || m.starts_with("Destination not allowed") => {
            CoreFailure::Connection(message)
        }
        (None, _) => CoreFailure::Provider(None, message),
    })
}

/// `text` with every value of the integration's credentials and of its
/// routing masked, as written or as JSON escapes it: a webhook URL or a
/// token a provider's answer quotes back.
fn redact(integration: &AlertIntegration, routed: &Value, text: &str) -> String {
    fn values(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) if s.len() >= 4 => {
                let escaped = Value::from(s.as_str()).to_string();
                out.push(escaped[1..escaped.len() - 1].to_string());
                out.push(s.clone());
            }
            Value::Object(map) => map.values().for_each(|v| values(v, out)),
            Value::Array(items) => items.iter().for_each(|v| values(v, out)),
            _ => {}
        }
    }
    let mut secrets = Vec::new();
    values(&integration.credentials, &mut secrets);
    values(routed, &mut secrets);
    // The longest first, so a secret inside another is masked whole.
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    secrets.into_iter().fold(text.to_string(), |text, secret| {
        text.replace(&secret, SECRET_MASK)
    })
}

fn link_record(link: IssueLink) -> gh::IssueLink {
    gh::IssueLink {
        repository: link.repo_full_name,
        number: u64::try_from(link.number).unwrap_or_default(),
        url: link.url,
    }
}

fn gitlab_link(link: IssueLink) -> gl::IssueLink {
    gl::IssueLink {
        repository: link.repo_full_name,
        number: u64::try_from(link.number).unwrap_or_default(),
        url: link.url,
    }
}
