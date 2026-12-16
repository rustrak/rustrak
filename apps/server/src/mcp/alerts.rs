use actix_web::web;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::schemars::{self, JsonSchema};
use rmcp::{tool, tool_router};
use serde::Deserialize;

use super::{InProject, NoArgs, ProjectArgs, RustrakMcp, done, reply};
use crate::models::{
    CreateAlertIntegration, CreateAlertRule, UpdateAlertIntegration, UpdateAlertRule,
};
use crate::routes::alerts;

#[derive(Deserialize, JsonSchema)]
pub struct UpdateChannelArgs {
    /// Alert channel ID
    channel_id: i32,
    #[serde(flatten)]
    changes: UpdateAlertIntegration,
}

#[derive(Deserialize, JsonSchema)]
pub struct ChannelArgs {
    /// Alert channel ID to test
    channel_id: i32,
}

#[derive(Deserialize, JsonSchema)]
pub struct RuleArgs {
    /// Project ID
    project_id: i32,
    /// Alert rule ID
    rule_id: i32,
}

impl RuleArgs {
    fn path(&self) -> web::Path<alerts::RulePath> {
        web::Path::from(alerts::RulePath {
            project_id: self.project_id,
            rule_id: self.rule_id,
        })
    }
}

#[derive(Deserialize, JsonSchema)]
pub struct UpdateRuleArgs {
    #[serde(flatten)]
    rule: RuleArgs,
    #[serde(flatten)]
    changes: UpdateAlertRule,
}

#[tool_router(router = alert_tools, vis = "pub(super)")]
impl RustrakMcp {
    #[tool(
        description = "List all configured alert notification channels (Slack, email, webhook, custom webhook, etc.).",
        annotations(read_only_hint = true)
    )]
    async fn list_alert_channels(&self, Parameters(_): Parameters<NoArgs>) -> CallToolResult {
        reply(alerts::list_channels(self.pool(), self.actor())).await
    }

    #[tool(
        description = "Create an alert notification channel. provider_type is one of slack, email, webhook, custom_webhook. credentials is provider-specific: a custom_webhook takes { template, url?, secret?, headers? } where template is the JSON body with alert fields written as {{ issue.title }}; values are escaped for wherever they sit. The server validates the credentials and renders the template against a sample alert before saving.",
        annotations(destructive_hint = false)
    )]
    async fn create_alert_channel(
        &self,
        Parameters(a): Parameters<CreateAlertIntegration>,
    ) -> CallToolResult {
        reply(async {
            alerts::create_channel(self.pool(), self.config(), self.actor(), web::Json(a)).await
        })
        .await
    }

    #[tool(
        description = "Update an alert notification channel. credentials, when given, replace the stored ones whole, so send every field the provider needs (for a custom_webhook, at least template).",
        annotations(destructive_hint = false)
    )]
    async fn update_alert_channel(
        &self,
        Parameters(a): Parameters<UpdateChannelArgs>,
    ) -> CallToolResult {
        reply(async {
            alerts::update_channel(
                self.pool(),
                self.config(),
                self.actor(),
                web::Path::from(a.channel_id),
                web::Json(a.changes),
            )
            .await
        })
        .await
    }

    #[tool(
        description = "Render a custom_webhook body template against a sample alert and return the exact body that would be sent, or the reason it would be refused (invalid JSON, unknown field, syntax error). Use it before creating or updating a custom_webhook channel.",
        annotations(read_only_hint = true)
    )]
    async fn preview_alert_template(
        &self,
        Parameters(a): Parameters<alerts::PreviewTemplateBody>,
    ) -> CallToolResult {
        reply(alerts::preview_template(self.actor(), web::Json(a))).await
    }

    #[tool(
        description = "Send a test notification to an alert channel to verify it is configured correctly.",
        annotations(destructive_hint = false)
    )]
    async fn test_alert_channel(&self, Parameters(a): Parameters<ChannelArgs>) -> CallToolResult {
        reply(alerts::test_channel(
            self.pool(),
            self.config(),
            self.actor(),
            web::Path::from(a.channel_id),
            None,
        ))
        .await
    }

    #[tool(
        description = "List all alert rules configured for a project.",
        annotations(read_only_hint = true)
    )]
    async fn list_alert_rules(&self, Parameters(a): Parameters<ProjectArgs>) -> CallToolResult {
        reply(alerts::list_rules(
            self.pool(),
            self.actor(),
            web::Path::from(a.project_id),
        ))
        .await
    }

    #[tool(
        description = "Get one alert rule with its channels.",
        annotations(read_only_hint = true)
    )]
    async fn get_alert_rule(&self, Parameters(a): Parameters<RuleArgs>) -> CallToolResult {
        reply(alerts::get_rule(self.pool(), self.actor(), a.path())).await
    }

    #[tool(
        description = "Create an alert rule for a project: alert_types is what fires it, any of new_issue, regression, new_feedback, new_event (any event of an issue), escalating and resolved; channels are the alert channels it notifies, each { integration_id, routing_override? }. Without channels the rule fires but sends nothing.",
        annotations(destructive_hint = false)
    )]
    async fn create_alert_rule(
        &self,
        Parameters(a): Parameters<InProject<CreateAlertRule>>,
    ) -> CallToolResult {
        reply(alerts::create_rule(
            self.pool(),
            self.processors(),
            self.actor(),
            web::Path::from(a.project_id),
            web::Json(a.rest),
        ))
        .await
    }

    #[tool(
        description = "Update an alert rule: any of name, alert_types, is_enabled, conditions, cooldown_minutes, channels. channels, when given, replace the linked channels whole.",
        annotations(destructive_hint = false)
    )]
    async fn update_alert_rule(&self, Parameters(a): Parameters<UpdateRuleArgs>) -> CallToolResult {
        reply(alerts::update_rule(
            self.pool(),
            self.processors(),
            self.actor(),
            a.rule.path(),
            web::Json(a.changes),
        ))
        .await
    }

    #[tool(
        description = "Delete an alert rule. Its delivery history is kept.",
        annotations(destructive_hint = true)
    )]
    async fn delete_alert_rule(&self, Parameters(a): Parameters<RuleArgs>) -> CallToolResult {
        done(
            alerts::delete_rule(self.pool(), self.processors(), self.actor(), a.path()),
            format!("Alert rule {} deleted successfully.", a.rule_id),
        )
        .await
    }

    #[tool(
        description = "List a project's recent alert deliveries, newest first, with their status and error, to check whether an alert was sent and why one failed. rule_id narrows to one rule.",
        annotations(read_only_hint = true)
    )]
    async fn list_alert_history(
        &self,
        Parameters(a): Parameters<InProject<alerts::HistoryQuery>>,
    ) -> CallToolResult {
        reply(alerts::list_history(
            self.pool(),
            self.actor(),
            web::Path::from(a.project_id),
            web::Query(a.rest),
        ))
        .await
    }
}
