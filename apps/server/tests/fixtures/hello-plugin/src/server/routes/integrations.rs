use rustrak_plugin::integrations::{
    EmailMessage, Integration, IntegrationError, IssueLink, NewIssue, SlackMessage, WebhookResponse,
};
use rustrak_plugin::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Deserialize)]
pub struct Op {
    pub op: String,
    /// The integration setting it sends through.
    #[serde(default)]
    pub setting: String,
    /// The shared integration it sends through directly.
    #[serde(default)]
    pub id: u32,
    #[serde(default)]
    pub to: Vec<String>,
    #[serde(default)]
    pub body: Value,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub issue: String,
    pub repository: Option<String>,
}

/// What an op answered, for the test to read.
#[derive(Serialize)]
#[serde(untagged)]
pub enum Answer {
    Webhook(WebhookResponse),
    Integrations(Vec<Integration>),
    Repositories(Vec<String>),
    Link(IssueLink),
    Links(Vec<IssueLink>),
    Done {},
    /// Its settings, as `ctx.settings()` reads them.
    Settings(Value),
    /// The typed error the host answered, as `Debug` shows it.
    Failed {
        error: String,
    },
}

/// Runs one call on an integration, named by `op`: proves each reaches
/// the host, which sends it.
#[post("/integrations")]
fn run(ctx: &Ctx, op: Json<Op>) -> Result<Json<Answer>> {
    Ok(Json(call(ctx, op.0).unwrap_or_else(|e| Answer::Failed {
        error: format!("{e:?}"),
    })))
}

fn email(text: String) -> EmailMessage {
    EmailMessage {
        subject: "From hello".into(),
        body: text,
    }
}

fn call(ctx: &Ctx, op: Op) -> std::result::Result<Answer, IntegrationError> {
    Ok(match op.op.as_str() {
        "webhook" => Answer::Webhook(ctx.webhook(&op.setting).send(&op.body)?),
        "custom-webhook" => Answer::Webhook(ctx.custom_webhook(&op.setting).send(&op.body)?),
        "slack" => {
            ctx.slack(&op.setting).send(&SlackMessage::text(op.text))?;
            Answer::Done {}
        }
        "email" => {
            ctx.email(&op.setting).send(&email(op.text))?;
            Answer::Done {}
        }
        "direct-list" => Answer::Integrations(ctx.direct().list()?),
        "direct-email" => {
            ctx.direct().email(op.id, &op.to, &email(op.text))?;
            Answer::Done {}
        }
        "direct-webhook" => Answer::Webhook(ctx.direct().webhook(op.id, &op.body)?),
        "repositories" => Answer::Repositories(ctx.github().repositories()?),
        "github-issue" => Answer::Link(ctx.github().create_issue(
            &op.issue,
            &NewIssue {
                repository: op.repository,
                title: (!op.text.is_empty()).then_some(op.text),
                ..NewIssue::default()
            },
        )?),
        "gitlab-repositories" => Answer::Repositories(ctx.gitlab().repositories()?),
        "gitlab-issue" => Answer::Link(ctx.gitlab().create_issue(
            &op.issue,
            &NewIssue {
                repository: op.repository,
                title: (!op.text.is_empty()).then_some(op.text),
                ..NewIssue::default()
            },
        )?),
        "gitlab-comment" => Answer::Links(ctx.gitlab().comment(&op.issue, &op.text)?),
        "settings" => Answer::Settings(
            ctx.settings()
                .map_err(|e| IntegrationError::Other(format!("{e:?}")))?,
        ),
        "github-comment" => Answer::Links(ctx.github().comment(&op.issue, &op.text)?),
        other => return Err(IntegrationError::Invalid(format!("no op {other}"))),
    })
}
