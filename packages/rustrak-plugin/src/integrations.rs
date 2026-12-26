//! Sending through the integrations configured in Rustrak:
//! `ctx.slack("alerts")`, `ctx.email(..)`, `ctx.webhook(..)`,
//! `ctx.custom_webhook(..)`, `ctx.direct()`, `ctx.github()` and `ctx.gitlab()`.
//!
//! A plugin sends through integration settings: `type: 'integration'` in
//! `rustrak.config.ts`, with the kind it takes. The admin picks one of
//! Rustrak's integrations for it and where it sends, the Slack channel, the
//! email recipients, the URL, for the instance or one project; the plugin
//! names the setting and what to send. Rustrak sends it the way it sends
//! alerts, so the plugin never sees a token, a password or a signing secret.
//! A setting nobody has set answers [`IntegrationError::NotSet`].
//!
//! A plugin whose own users choose where each message goes (an automation's
//! step) declares `integrations: { direct: [...] }` instead, and sends
//! through [`Direct`]: the integrations the owner shares with it.
//!
//! One attempt per call: a plugin that wants to try again queues a job
//! (`ctx.enqueue`). The types are WIT's (`rustrak:plugin@0.1.4`).
//!
//! ```ignore
//! use rustrak_plugin::events::IssueEvent;
//! use rustrak_plugin::integrations::SlackMessage;
//!
//! #[on_event("issue.created")]
//! fn tell_slack(ctx: &Ctx, event: Json<IssueEvent>) -> Result<()> {
//!     let issue = event.0.issue;
//!     ctx.slack("alerts").send(&SlackMessage::text(format!("New: {}", issue.title)))?;
//!     Ok(())
//! }
//! ```

use serde::{Deserialize, Serialize};

use crate::__private::bindings::rustrak::plugin::{
    custom_webhook, direct, email, github as gh, gitlab as gl, integration_types as it, slack,
    webhook, webhook_types as wt,
};
use crate::http::Error;

/// Why sending failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntegrationError {
    /// On GitHub, an issue that does not exist or is in a project the
    /// plugin is not active in.
    NotFound,
    /// Not an integration setting of this kind, an integration not shared
    /// with the plugin or not of this kind, or, on GitHub, an issue the
    /// person calling its route may not change.
    Forbidden,
    /// An integration setting nobody has set, where the call runs.
    NotSet,
    /// The integration is turned off.
    Disabled,
    /// Not something this integration can send, and why.
    Invalid(String),
    /// The provider refused it: its HTTP status, when it answered over
    /// HTTP, and what it said, without the integration's secrets.
    Provider {
        status: Option<u16>,
        message: String,
    },
    /// The provider did not answer in time.
    Timeout,
    /// No connection, or a destination Rustrak does not send to.
    Connection(String),
    Other(String),
}

impl std::fmt::Display for IntegrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("not found"),
            Self::Forbidden => f.write_str("not allowed"),
            Self::NotSet => f.write_str("the integration setting is not set"),
            Self::Disabled => f.write_str("the integration is turned off"),
            Self::Invalid(m) | Self::Connection(m) | Self::Other(m) => f.write_str(m),
            Self::Provider {
                status: Some(s),
                message,
            } => write!(f, "the provider answered {s}: {message}"),
            Self::Provider { message, .. } => write!(f, "the provider refused it: {message}"),
            Self::Timeout => f.write_str("the provider did not answer in time"),
        }
    }
}

impl std::error::Error for IntegrationError {}

/// So `?` works in a route: not found is a 404, forbidden a 403, invalid a
/// 400, and the rest a 500.
impl From<IntegrationError> for Error {
    fn from(e: IntegrationError) -> Self {
        match e {
            IntegrationError::NotFound => Error::NotFound,
            IntegrationError::Forbidden => Error::Forbidden,
            IntegrationError::Invalid(m) => Error::BadRequest(m),
            e => Error::Internal(e.to_string()),
        }
    }
}

impl From<it::IntegrationError> for IntegrationError {
    fn from(e: it::IntegrationError) -> Self {
        match e {
            it::IntegrationError::NotFound => Self::NotFound,
            it::IntegrationError::Forbidden => Self::Forbidden,
            it::IntegrationError::NotSet => Self::NotSet,
            it::IntegrationError::Disabled => Self::Disabled,
            it::IntegrationError::Invalid(m) => Self::Invalid(m),
            it::IntegrationError::Provider(p) => Self::Provider {
                status: p.status,
                message: p.message,
            },
            it::IntegrationError::Timeout => Self::Timeout,
            it::IntegrationError::Connection(m) => Self::Connection(m),
            it::IntegrationError::Other(m) => Self::Other(m),
        }
    }
}

type Sent<T> = Result<T, IntegrationError>;

fn json(value: &impl Serialize) -> Sent<String> {
    serde_json::to_string(value).map_err(|e| IntegrationError::Invalid(e.to_string()))
}

/// What a webhook's endpoint answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookResponse {
    pub status: u16,
    pub body: String,
}

impl From<wt::WebhookResponse> for WebhookResponse {
    fn from(r: wt::WebhookResponse) -> Self {
        Self {
            status: r.status,
            body: r.body,
        }
    }
}

/// A Slack message.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SlackMessage {
    /// The text, and the notification's when `blocks` is set.
    pub text: String,
    /// Block Kit blocks, a JSON array.
    pub blocks: Option<serde_json::Value>,
}

impl SlackMessage {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}

impl SlackMessage {
    fn wit(&self) -> Sent<slack::Message> {
        Ok(slack::Message {
            text: self.text.clone(),
            blocks: self.blocks.as_ref().map(json).transpose()?,
        })
    }
}

/// `ctx.slack(setting)`: posted where the setting says.
pub struct Slack(pub(crate) String);

impl Slack {
    pub fn send(&self, message: &SlackMessage) -> Sent<()> {
        Ok(slack::send(&self.0, &message.wit()?)?)
    }
}

/// A plain-text email.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EmailMessage {
    pub subject: String,
    pub body: String,
}

impl EmailMessage {
    fn wit(&self) -> email::Message {
        email::Message {
            subject: self.subject.clone(),
            body: self.body.clone(),
        }
    }
}

/// `ctx.email(setting)`: to the recipients the setting names.
pub struct Email(pub(crate) String);

impl Email {
    pub fn send(&self, message: &EmailMessage) -> Sent<()> {
        Ok(email::send(&self.0, &message.wit())?)
    }
}

/// `ctx.webhook(setting)`: the body is POSTed as JSON where the setting
/// says, signed as alerts are (`x-rustrak-signature`).
pub struct Webhook(pub(crate) String);

impl Webhook {
    pub fn send(&self, body: &impl Serialize) -> Sent<WebhookResponse> {
        Ok(webhook::send(&self.0, &json(body)?)?.into())
    }
}

/// `ctx.custom_webhook(setting)`: the integration's template renders the
/// body from `context`, then it is sent as a webhook's is.
pub struct CustomWebhook(pub(crate) String);

impl CustomWebhook {
    /// `context` is what the template reads, a JSON object
    /// (`{{ issue.title }}` reads `{"issue": {"title": ...}}`).
    pub fn send(&self, context: &impl Serialize) -> Sent<WebhookResponse> {
        Ok(custom_webhook::send(&self.0, &json(context)?)?.into())
    }
}

/// A kind of integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationKind {
    Slack,
    Email,
    Webhook,
    CustomWebhook,
}

/// An integration the owner shares with the plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Integration {
    pub id: u32,
    /// Its name in Rustrak.
    pub name: String,
    pub kind: IntegrationKind,
}

/// `ctx.direct()`: the integrations the owner shares with the plugin, of
/// the kinds `integrations.direct` declares, each message sent where the
/// plugin says. Any other id is [`IntegrationError::Forbidden`].
pub struct Direct;

impl Direct {
    pub fn list(&self) -> Sent<Vec<Integration>> {
        Ok(direct::list()?
            .into_iter()
            .map(|i| Integration {
                id: i.id,
                name: i.name,
                kind: match i.kind {
                    it::IntegrationKind::Slack => IntegrationKind::Slack,
                    it::IntegrationKind::Email => IntegrationKind::Email,
                    it::IntegrationKind::Webhook => IntegrationKind::Webhook,
                    it::IntegrationKind::CustomWebhook => IntegrationKind::CustomWebhook,
                },
            })
            .collect())
    }

    /// To `channel` with a bot; an incoming webhook posts to its own.
    pub fn slack(&self, id: u32, channel: Option<&str>, message: &SlackMessage) -> Sent<()> {
        Ok(direct::slack(id, channel, &message.wit()?)?)
    }

    pub fn email(&self, id: u32, to: &[String], message: &EmailMessage) -> Sent<()> {
        Ok(direct::email(id, to, &message.wit())?)
    }

    /// To the integration's own URL.
    pub fn webhook(&self, id: u32, body: &impl Serialize) -> Sent<WebhookResponse> {
        Ok(direct::webhook(id, &json(body)?)?.into())
    }

    pub fn custom_webhook(&self, id: u32, context: &impl Serialize) -> Sent<WebhookResponse> {
        Ok(direct::custom_webhook(id, &json(context)?)?.into())
    }
}

/// Fields for creating a repository issue. Omitted fields come from the
/// project's issue template, as the issue page's button does.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NewIssue {
    /// Full project path. None: the project's repository.
    pub repository: Option<String>,
    pub title: Option<String>,
    pub body: Option<String>,
    pub labels: Option<Vec<String>>,
    /// A username on the selected provider.
    pub assignee: Option<String>,
}

/// A repository issue linked to a Rustrak issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueLink {
    pub repository: String,
    pub number: u64,
    pub url: String,
}

impl From<gh::IssueLink> for IssueLink {
    fn from(l: gh::IssueLink) -> Self {
        Self {
            repository: l.repository,
            number: l.number,
            url: l.url,
        }
    }
}

/// `ctx.github()`: the GitHub App connected to Rustrak. What the plugin
/// writes on GitHub says it came from the plugin.
pub struct GitHub;

impl GitHub {
    /// `owner/repo` of every repository the GitHub App reaches.
    pub fn repositories(&self) -> Sent<Vec<String>> {
        Ok(gh::repositories()?)
    }

    /// Opens a GitHub issue for the Rustrak issue `issue_id` and links them.
    pub fn create_issue(&self, issue_id: &str, issue: &NewIssue) -> Sent<IssueLink> {
        Ok(gh::create_issue(
            issue_id,
            &gh::NewIssue {
                repository: issue.repository.clone(),
                title: issue.title.clone(),
                body: issue.body.clone(),
                labels: issue.labels.clone(),
                assignee: issue.assignee.clone(),
            },
        )?
        .into())
    }

    /// Comments on the GitHub issues linked to `issue_id`: those commented on.
    pub fn comment(&self, issue_id: &str, text: &str) -> Sent<Vec<IssueLink>> {
        Ok(gh::comment(issue_id, text)?
            .into_iter()
            .map(Into::into)
            .collect())
    }
}

impl From<gl::IssueLink> for IssueLink {
    fn from(l: gl::IssueLink) -> Self {
        Self {
            repository: l.repository,
            number: l.number,
            url: l.url,
        }
    }
}

/// `ctx.gitlab()`: the GitLab account connected to Rustrak. What the plugin
/// writes on GitLab says it came from the plugin.
pub struct GitLab;

impl GitLab {
    /// Full paths of the GitLab projects available to the plugin.
    pub fn repositories(&self) -> Sent<Vec<String>> {
        Ok(gl::repositories()?)
    }

    /// Opens a GitLab issue for the Rustrak issue `issue_id` and links them.
    pub fn create_issue(&self, issue_id: &str, issue: &NewIssue) -> Sent<IssueLink> {
        Ok(gl::create_issue(
            issue_id,
            &gl::NewIssue {
                repository: issue.repository.clone(),
                title: issue.title.clone(),
                body: issue.body.clone(),
                labels: issue.labels.clone(),
                assignee: issue.assignee.clone(),
            },
        )?
        .into())
    }

    /// Comments on the GitLab issues linked to `issue_id`: those commented on.
    pub fn comment(&self, issue_id: &str, text: &str) -> Sent<Vec<IssueLink>> {
        Ok(gl::comment(issue_id, text)?
            .into_iter()
            .map(Into::into)
            .collect())
    }
}
