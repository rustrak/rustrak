//! Alert routes for managing notification channels and alert rules.

use actix_web::{web, HttpResponse};
use chrono::Utc;
use serde::Deserialize;

use crate::auth::ApiActor;
use crate::config::Config;
use crate::db::DbPool;
use crate::digest::processors::Processors;
use crate::error::{AppError, AppResult};
use crate::models::rbac::{Action, Resource};
#[cfg(feature = "openapi")]
use crate::models::AlertRuleResponse;
use crate::models::{
    AlertIntegration, AlertPayload, CreateAlertIntegration, CreateAlertRule, EmailRoutingOverride,
    IssueInfo, MattermostRoutingOverride, ProjectInfo, ProviderType, SlackRoutingOverride,
    UpdateAlertIntegration, UpdateAlertRule, WebhookRoutingOverride,
};
use crate::services::notification::webhook::validate_headers;
use crate::services::{create_dispatcher, AlertService, ProjectService};

#[cfg(feature = "openapi")]
use utoipa::OpenApi;

// =============================================================================
// Token redaction
// =============================================================================

/// Redacts the bot token in a Slack channel's config before sending the
/// channel over the API. Replaces `config.token` with `"xoxb-****"` when
/// `channel_type == slack` and `config.method == "bot_token"`.
///
/// This prevents live `xoxb-…` tokens from being exposed via GET responses.
pub fn redact_slack_bot_token(channel_type: ProviderType, config: &mut serde_json::Value) {
    if channel_type == ProviderType::Slack
        && config.get("method").and_then(|v| v.as_str()) == Some("bot_token")
    {
        if let Some(obj) = config.as_object_mut() {
            if obj.contains_key("token") {
                obj.insert(
                    "token".to_string(),
                    serde_json::Value::String("xoxb-****".to_string()),
                );
            }
        }
    }
}

/// Validates routing_override for a given provider type and credentials.
///
/// Dispatches to provider-specific rules using the known `provider_type` —
/// NO serde-tagged enum, flat structs only.
pub fn validate_routing_override(
    provider_type: ProviderType,
    credentials: &serde_json::Value,
    routing: &serde_json::Value,
) -> AppResult<()> {
    // Stored and returned as-is, and the spec promises an object.
    if !routing.is_object() {
        return Err(AppError::Validation(
            "routing_override must be a JSON object".to_string(),
        ));
    }
    match provider_type {
        ProviderType::Mattermost => {
            let r: MattermostRoutingOverride =
                serde_json::from_value(routing.clone()).map_err(|e| {
                    AppError::Validation(format!("Invalid Mattermost routing_override: {e}"))
                })?;
            if let Some(channel) = r.channel {
                if channel.trim().is_empty() || channel.trim().chars().any(char::is_whitespace) {
                    return Err(AppError::Validation(
                        "Mattermost channel must be a non-empty channel name without whitespace"
                            .to_string(),
                    ));
                }
            }
        }
        ProviderType::Slack => {
            let method = credentials
                .get("method")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if method == "bot_token" {
                let r: SlackRoutingOverride =
                    serde_json::from_value(routing.clone()).map_err(|e| {
                        AppError::Validation(format!("Invalid Slack routing_override: {e}"))
                    })?;
                // Mirror send_bot_token's fallback: routing.channel ?? credentials.channel
                let cred_channel = credentials
                    .get("channel")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let effective_channel = r.channel.as_deref().unwrap_or(cred_channel);
                if effective_channel.trim().is_empty() {
                    return Err(AppError::Validation(
                        "Slack bot_token requires a non-empty 'channel' in routing_override or credentials"
                            .to_string(),
                    ));
                }
            }
            // webhook method: no routing constraints
        }
        ProviderType::Email => {
            let r: EmailRoutingOverride = serde_json::from_value(routing.clone()).map_err(|e| {
                AppError::Validation(format!("Invalid Email routing_override: {e}"))
            })?;
            if r.recipients.is_empty() {
                return Err(AppError::Validation(
                    "Email routing_override must include at least one recipient".to_string(),
                ));
            }
            for addr in &r.recipients {
                if !addr.contains('@') {
                    return Err(AppError::Validation(format!(
                        "Invalid email address '{addr}': must contain '@'"
                    )));
                }
            }
        }
        // Custom webhook routes exactly like the plain one: same flat
        // `url`/`extra_headers` override shape, same precedence.
        ProviderType::Webhook | ProviderType::CustomWebhook => {
            let cred_url = credentials.get("url").and_then(|v| v.as_str());
            let r: WebhookRoutingOverride =
                serde_json::from_value(routing.clone()).map_err(|e| {
                    AppError::Validation(format!("Invalid Webhook routing_override: {e}"))
                })?;
            if cred_url.is_none() && r.url.is_none() {
                return Err(AppError::Validation(
                    "Webhook requires a URL in credentials or routing_override".to_string(),
                ));
            }
            if let Some(url) = &r.url {
                if !url.starts_with("http://") && !url.starts_with("https://") {
                    return Err(AppError::Validation(format!(
                        "routing_override.url must be http or https, got: {url}"
                    )));
                }
            }
            validate_headers(r.extra_headers.as_ref())?;
        }
    }
    Ok(())
}

/// Request body for the test-integration endpoint.
#[derive(Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TestIntegrationBody {
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub routing_override: Option<serde_json::Value>,
}

fn channel_to_safe_json(channel: &AlertIntegration) -> AlertIntegration {
    let mut safe = channel.clone();
    redact_slack_bot_token(safe.provider_type, &mut safe.credentials);
    safe
}

/// Replaces every string in `value`, however deep, keeping its shape.
fn mask_strings(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(s) => *s = "****".to_string(),
        serde_json::Value::Array(items) => items.iter_mut().for_each(mask_strings),
        serde_json::Value::Object(fields) => fields.values_mut().for_each(mask_strings),
        _ => {}
    }
}

/// A channel as `actor` may see it: what it holds is for who may change it.
fn channel_for(actor: &ApiActor, channel: &AlertIntegration) -> AlertIntegration {
    let mut safe = channel_to_safe_json(channel);
    if !actor
        .access
        .can(Resource::Integrations, Action::Update, None)
    {
        mask_strings(&mut safe.credentials);
    }
    safe
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/integrations",
    operation_id = "alertChannels.list",
    tag = "Alert Channels",
    responses(
        (status = 200, description = "List of notification channels", body = Vec<AlertIntegration>),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 403, description = "Missing integrations:read and every alert-rules permission", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Lists the channels alerts can go through.
///
/// `integrations:read` sees their credentials masked, `integrations:update` in
/// full. Holding an alert-rules permission on any project is enough for the
/// rest, without them: choosing where a rule notifies takes a channel's name,
/// not its secrets.
pub async fn list_channels(pool: web::Data<DbPool>, actor: ApiActor) -> AppResult<HttpResponse> {
    let readable = actor.access.can(Resource::Integrations, Action::Read, None);
    let names_only = [Action::Read, Action::Create, Action::Update]
        .iter()
        .any(|&a| actor.access.can_somewhere(Resource::AlertRules, a));
    if !readable && !names_only {
        actor.require(Resource::Integrations, Action::Read, None)?;
    }
    let channels = AlertService::list_channels(pool.get_ref()).await?;
    let safe: Vec<AlertIntegration> = channels
        .iter()
        .map(|channel| {
            let mut safe = channel_for(&actor, channel);
            if !readable {
                safe.credentials = serde_json::json!({});
            }
            safe
        })
        .collect();
    Ok(HttpResponse::Ok().json(safe))
}

/// Creates a notification integration (webhook, Slack, email…).
#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/integrations",
    operation_id = "alertChannels.create",
    tag = "Alert Channels",
    request_body = CreateAlertIntegration,
    responses(
        (status = 201, description = "Channel created", body = AlertIntegration),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn create_channel(
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    actor: ApiActor,
    body: web::Json<CreateAlertIntegration>,
) -> AppResult<HttpResponse> {
    actor.require(Resource::Integrations, Action::Create, None)?;
    let channel =
        AlertService::create_channel(pool.get_ref(), &config.smtp, body.into_inner()).await?;
    Ok(HttpResponse::Created().json(channel_for(&actor, &channel)))
}

/// Gets one notification integration.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/integrations/{id}",
    operation_id = "alertChannels.get",
    tag = "Alert Channels",
    params(("id" = i32, Path, description = "Channel ID")),
    responses(
        (status = 200, description = "Channel details", body = AlertIntegration),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn get_channel(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    path: web::Path<i32>,
) -> AppResult<HttpResponse> {
    actor.require(Resource::Integrations, Action::Read, None)?;
    let channel = AlertService::get_channel(pool.get_ref(), path.into_inner()).await?;
    Ok(HttpResponse::Ok().json(channel_for(&actor, &channel)))
}

/// Updates a notification integration.
#[cfg_attr(feature = "openapi", utoipa::path(
    patch,
    path = "/api/integrations/{id}",
    operation_id = "alertChannels.update",
    tag = "Alert Channels",
    params(("id" = i32, Path, description = "Channel ID")),
    request_body = UpdateAlertIntegration,
    responses(
        (status = 200, description = "Channel updated", body = AlertIntegration),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn update_channel(
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    actor: ApiActor,
    path: web::Path<i32>,
    body: web::Json<UpdateAlertIntegration>,
) -> AppResult<HttpResponse> {
    actor.require(Resource::Integrations, Action::Update, None)?;
    let channel = AlertService::update_channel(
        pool.get_ref(),
        &config.smtp,
        path.into_inner(),
        body.into_inner(),
    )
    .await?;
    Ok(HttpResponse::Ok().json(channel_to_safe_json(&channel)))
}

/// Deletes a notification integration.
#[cfg_attr(feature = "openapi", utoipa::path(
    delete,
    path = "/api/integrations/{id}",
    operation_id = "alertChannels.delete",
    tag = "Alert Channels",
    params(("id" = i32, Path, description = "Channel ID")),
    responses(
        (status = 204, description = "Channel deleted"),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn delete_channel(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    path: web::Path<i32>,
) -> AppResult<HttpResponse> {
    actor.require(Resource::Integrations, Action::Delete, None)?;
    AlertService::delete_channel(pool.get_ref(), path.into_inner()).await?;
    Ok(HttpResponse::NoContent().finish())
}

/// Body of a template preview request.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PreviewTemplateBody {
    #[schemars(description = "JSON body with {{ field }} expressions")]
    pub template: String,
}

/// `rendered` when `ok`, `error` otherwise.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PreviewTemplateResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rendered: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/integrations/preview-template",
    operation_id = "alertChannels.previewTemplate",
    tag = "Alert Channels",
    request_body = PreviewTemplateBody,
    responses(
        (status = 200, description = "Rendered body, or why it would not render", body = PreviewTemplateResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Renders a Custom Webhook template against a sample payload and hands back
/// the body that would be sent. The dashboard cannot run the template engine,
/// so it asks while the reader types; going through the dispatcher's own
/// renderer is what keeps the preview from disagreeing with a delivery.
pub async fn preview_template(
    actor: ApiActor,
    body: web::Json<PreviewTemplateBody>,
) -> AppResult<HttpResponse> {
    actor.require(Resource::Integrations, Action::Update, None)?;
    let response = match crate::services::notification::CustomWebhookNotifier::preview_template(
        &body.into_inner().template,
    ) {
        Ok(rendered) => PreviewTemplateResponse {
            ok: true,
            rendered: Some(rendered),
            error: None,
        },
        Err(error) => PreviewTemplateResponse {
            ok: false,
            rendered: None,
            error: Some(error),
        },
    };
    Ok(HttpResponse::Ok().json(response))
}

/// Outcome of a test notification.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TestChannelResponse {
    pub success: bool,
    pub message: String,
    /// What the endpoint answered, when it answered anything.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub response_body: Option<String>,
}

/// Sends a test notification through an integration.
#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/integrations/{id}/test",
    operation_id = "alertChannels.test",
    tag = "Alert Channels",
    params(("id" = i32, Path, description = "Channel ID")),
    responses(
        (status = 200, description = "Test notification sent", body = TestChannelResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn test_channel(
    pool: web::Data<DbPool>,
    config: web::Data<Config>,
    actor: ApiActor,
    path: web::Path<i32>,
    body: Option<web::Json<TestIntegrationBody>>,
) -> AppResult<HttpResponse> {
    actor.require(Resource::Integrations, Action::Update, None)?;
    let channel = AlertService::get_channel(pool.get_ref(), path.into_inner()).await?;

    let routing = body
        .and_then(|b| b.into_inner().routing_override)
        .unwrap_or_else(|| serde_json::json!({}));

    validate_routing_override(channel.provider_type, &channel.credentials, &routing)?;

    let test_payload = AlertPayload {
        alert_id: format!("test-{}", Utc::now().timestamp_millis()),
        alert_type: "test".to_string(),
        triggered_at: Utc::now(),
        project: ProjectInfo {
            id: 0,
            name: "Test Project".to_string(),
            slug: "test-project".to_string(),
        },
        issue: IssueInfo {
            id: "00000000-0000-0000-0000-000000000000".to_string(),
            short_id: "TEST-1".to_string(),
            title: "This is a test alert from Rustrak".to_string(),
            level: Some("info".to_string()),
            first_seen: Utc::now(),
            last_seen: Utc::now(),
            event_count: 1,
        },
        issue_url: "https://example.com/test".to_string(),
        actor: "Rustrak Test".to_string(),
    };

    let result = create_dispatcher(channel.provider_type, &config.smtp)
        .send(&channel, &routing, &test_payload)
        .await;

    // The endpoint's own answer rides along on both outcomes. Rustrak judges
    // a delivery by the HTTP status and does not interpret the body, so a
    // reader testing an integration needs to see what came back: a group bot
    // that refused the message answered 200 and said why in here.
    let message = if result.success {
        "Test notification sent successfully".to_string()
    } else {
        result
            .error_message
            .unwrap_or_else(|| "Unknown error".to_string())
    };
    Ok(HttpResponse::Ok().json(TestChannelResponse {
        success: result.success,
        message,
        response_body: result.response_body,
    }))
}

/// Lists a project's alert rules.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/alert-rules",
    operation_id = "alertRules.list",
    tag = "Alert Rules",
    params(("project_id" = i32, Path, description = "Project ID")),
    responses(
        (status = 200, description = "List of alert rules", body = Vec<AlertRuleResponse>),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 404, description = "Project not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn list_rules(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    path: web::Path<i32>,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();

    actor.require(Resource::AlertRules, Action::Read, Some(project_id))?;

    ProjectService::get_by_id(pool.get_ref(), project_id).await?;

    let rules = AlertService::list_rules(pool.get_ref(), project_id).await?;

    let mut responses = Vec::new();
    for rule in rules {
        responses.push(AlertService::rule_response(pool.get_ref(), rule).await?);
    }

    Ok(HttpResponse::Ok().json(responses))
}

/// Creates an alert rule in a project.
#[cfg_attr(feature = "openapi", utoipa::path(
    post,
    path = "/api/projects/{project_id}/alert-rules",
    operation_id = "alertRules.create",
    tag = "Alert Rules",
    params(("project_id" = i32, Path, description = "Project ID")),
    request_body = CreateAlertRule,
    responses(
        (status = 201, description = "Alert rule created", body = AlertRuleResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 404, description = "Project not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn create_rule(
    pool: web::Data<DbPool>,
    processors: web::Data<Processors>,
    actor: ApiActor,
    path: web::Path<i32>,
    body: web::Json<CreateAlertRule>,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();

    actor.require(Resource::AlertRules, Action::Create, Some(project_id))?;

    ProjectService::get_by_id(pool.get_ref(), project_id).await?;

    let body = body.into_inner();

    // Validate routing_override for each channel before linking
    for ch in &body.channels {
        let integration = AlertService::get_channel(pool.get_ref(), ch.integration_id).await?;
        validate_routing_override(
            integration.provider_type,
            &integration.credentials,
            &ch.routing_override,
        )?;
        require_redirect_allowed(&actor, &integration, &ch.routing_override)?;
    }

    let rule = AlertService::create_rule(pool.get_ref(), project_id, body).await?;
    processors.errors.alert_rules().invalidate(project_id);

    Ok(HttpResponse::Created().json(AlertService::rule_response(pool.get_ref(), rule).await?))
}

/// The integration's credential headers and signing secret travel with every
/// delivery, so sending it to another URL is for whoever may change the
/// integration (`integrations:update`), not for anyone who may write a rule.
fn require_redirect_allowed(
    actor: &ApiActor,
    integration: &AlertIntegration,
    routing: &serde_json::Value,
) -> AppResult<()> {
    let url = routing.get("url").and_then(|v| v.as_str());
    if url.is_some() && url != integration.credentials.get("url").and_then(|v| v.as_str()) {
        actor.require(Resource::Integrations, Action::Update, None)?;
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct RulePath {
    pub project_id: i32,
    pub rule_id: i32,
}

/// Gets one alert rule.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/alert-rules/{rule_id}",
    operation_id = "alertRules.get",
    tag = "Alert Rules",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("rule_id" = i32, Path, description = "Alert rule ID"),
    ),
    responses(
        (status = 200, description = "Alert rule details", body = AlertRuleResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn get_rule(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    path: web::Path<RulePath>,
) -> AppResult<HttpResponse> {
    let params = path.into_inner();

    actor.require(Resource::AlertRules, Action::Read, Some(params.project_id))?;

    ProjectService::get_by_id(pool.get_ref(), params.project_id).await?;

    let rule = AlertService::get_rule_in_project(pool.get_ref(), params.project_id, params.rule_id)
        .await?;

    Ok(HttpResponse::Ok().json(AlertService::rule_response(pool.get_ref(), rule).await?))
}

/// Updates an alert rule.
#[cfg_attr(feature = "openapi", utoipa::path(
    patch,
    path = "/api/projects/{project_id}/alert-rules/{rule_id}",
    operation_id = "alertRules.update",
    tag = "Alert Rules",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("rule_id" = i32, Path, description = "Alert rule ID"),
    ),
    request_body = UpdateAlertRule,
    responses(
        (status = 200, description = "Alert rule updated", body = AlertRuleResponse),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn update_rule(
    pool: web::Data<DbPool>,
    processors: web::Data<Processors>,
    actor: ApiActor,
    path: web::Path<RulePath>,
    body: web::Json<UpdateAlertRule>,
) -> AppResult<HttpResponse> {
    let params = path.into_inner();

    actor.require(
        Resource::AlertRules,
        Action::Update,
        Some(params.project_id),
    )?;

    ProjectService::get_by_id(pool.get_ref(), params.project_id).await?;

    AlertService::get_rule_in_project(pool.get_ref(), params.project_id, params.rule_id).await?;

    let body = body.into_inner();

    // Validate routing_override for updated channels
    if let Some(channels) = &body.channels {
        for ch in channels {
            let integration = AlertService::get_channel(pool.get_ref(), ch.integration_id).await?;
            validate_routing_override(
                integration.provider_type,
                &integration.credentials,
                &ch.routing_override,
            )?;
            require_redirect_allowed(&actor, &integration, &ch.routing_override)?;
        }
    }

    let rule = AlertService::update_rule(pool.get_ref(), params.rule_id, body).await?;
    processors
        .errors
        .alert_rules()
        .invalidate(params.project_id);

    Ok(HttpResponse::Ok().json(AlertService::rule_response(pool.get_ref(), rule).await?))
}

/// Deletes an alert rule.
#[cfg_attr(feature = "openapi", utoipa::path(
    delete,
    path = "/api/projects/{project_id}/alert-rules/{rule_id}",
    operation_id = "alertRules.delete",
    tag = "Alert Rules",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("rule_id" = i32, Path, description = "Alert rule ID"),
    ),
    responses(
        (status = 204, description = "Alert rule deleted"),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 404, description = "Not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn delete_rule(
    pool: web::Data<DbPool>,
    processors: web::Data<Processors>,
    actor: ApiActor,
    path: web::Path<RulePath>,
) -> AppResult<HttpResponse> {
    let params = path.into_inner();

    actor.require(
        Resource::AlertRules,
        Action::Delete,
        Some(params.project_id),
    )?;

    ProjectService::get_by_id(pool.get_ref(), params.project_id).await?;

    AlertService::get_rule_in_project(pool.get_ref(), params.project_id, params.rule_id).await?;

    AlertService::delete_rule(pool.get_ref(), params.rule_id).await?;
    processors
        .errors
        .alert_rules()
        .invalidate(params.project_id);

    Ok(HttpResponse::NoContent().finish())
}

#[derive(Deserialize)]
pub struct HistoryQuery {
    #[serde(default = "default_limit")]
    pub limit: i64,
    /// Only this rule's deliveries.
    pub rule_id: Option<i32>,
}

fn default_limit() -> i64 {
    50
}

/// Lists the alerts a project sent, newest first.
#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/alert-history",
    operation_id = "alertRules.listHistory",
    tag = "Alert Rules",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("limit" = Option<i64>, Query, description = "Max records to return (default 50, max 100)"),
        ("rule_id" = Option<i32>, Query, description = "Only this alert rule's deliveries"),
    ),
    responses(
        (status = 200, description = "Alert history", body = Vec<crate::models::AlertHistory>),
        (status = 400, description = "Invalid query parameter", body = String, content_type = "text/plain"),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 404, description = "Project not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
pub async fn list_history(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    path: web::Path<i32>,
    query: web::Query<HistoryQuery>,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();

    actor.require(Resource::AlertRules, Action::Read, Some(project_id))?;

    ProjectService::get_by_id(pool.get_ref(), project_id).await?;

    let limit = query.limit.clamp(1, 100);
    let history =
        AlertService::list_history(pool.get_ref(), project_id, query.rule_id, limit).await?;

    Ok(HttpResponse::Ok().json(history))
}

#[derive(Deserialize)]
pub struct HistoryByDayQuery {
    #[serde(default = "default_days")]
    pub days: i64,
    /// Only this rule's deliveries.
    pub rule_id: Option<i32>,
}

fn default_days() -> i64 {
    14
}

#[cfg_attr(feature = "openapi", utoipa::path(
    get,
    path = "/api/projects/{project_id}/alert-history/daily",
    operation_id = "alertRules.historyByDay",
    tag = "Alert Rules",
    params(
        ("project_id" = i32, Path, description = "Project ID"),
        ("days" = Option<i64>, Query, description = "Days back, today included (default 14, max 90)"),
        ("rule_id" = Option<i32>, Query, description = "Only this alert rule's deliveries"),
    ),
    responses(
        (status = 200, description = "Deliveries per UTC day, oldest first", body = Vec<crate::models::AlertHistoryDay>),
        (status = 400, description = "Invalid query parameter", body = String, content_type = "text/plain"),
        (status = 401, description = "Unauthorized", body = crate::error::ErrorResponse),
        (status = 404, description = "Project not found", body = crate::error::ErrorResponse),
    ),
    security(("bearer_auth" = [])),
))]
/// Count a project's alert deliveries per day, by outcome.
pub async fn history_by_day(
    pool: web::Data<DbPool>,
    actor: ApiActor,
    path: web::Path<i32>,
    query: web::Query<HistoryByDayQuery>,
) -> AppResult<HttpResponse> {
    let project_id = path.into_inner();

    actor.require(Resource::AlertRules, Action::Read, Some(project_id))?;
    ProjectService::get_by_id(pool.get_ref(), project_id).await?;

    let days = query.days.clamp(1, 90);
    let history = AlertService::history_by_day(
        pool.get_ref(),
        project_id,
        query.rule_id,
        days,
        chrono::Utc::now(),
    )
    .await?;
    Ok(HttpResponse::Ok().json(history))
}

#[cfg(feature = "openapi")]
#[derive(OpenApi)]
#[openapi(
    paths(
        list_channels,
        create_channel,
        get_channel,
        update_channel,
        delete_channel,
        test_channel,
        preview_template,
        list_rules,
        create_rule,
        get_rule,
        update_rule,
        delete_rule,
        list_history,
        history_by_day,
    ),
    components(schemas(
        crate::models::AlertIntegration,
        crate::models::CreateAlertIntegration,
        crate::models::UpdateAlertIntegration,
        crate::models::ProviderType,
        crate::models::AlertRuleResponse,
        crate::models::CreateAlertRule,
        crate::models::UpdateAlertRule,
        crate::models::AlertType,
        crate::models::AlertStatus,
        crate::models::AlertHistory,
        crate::models::AlertHistoryDay,
    ))
)]
pub struct AlertsApi;

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::scope("/api/integrations")
            .route("", web::get().to(list_channels))
            .route("", web::post().to(create_channel))
            .route("/{id}", web::get().to(get_channel))
            .route("/{id}", web::patch().to(update_channel))
            .route("/{id}", web::delete().to(delete_channel))
            // Before `/{id}` so the literal segment is not read as an id.
            .route("/preview-template", web::post().to(preview_template))
            .route("/{id}/test", web::post().to(test_channel)),
    );
}

pub fn configure_project(cfg: &mut web::ServiceConfig) {
    cfg.route("/alert-rules", web::get().to(list_rules))
        .route("/alert-rules", web::post().to(create_rule))
        .route("/alert-rules/{rule_id}", web::get().to(get_rule))
        .route("/alert-rules/{rule_id}", web::patch().to(update_rule))
        .route("/alert-rules/{rule_id}", web::delete().to(delete_rule))
        .route("/alert-history", web::get().to(list_history))
        .route("/alert-history/daily", web::get().to(history_by_day));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mattermost_routing_is_optional_but_typed() {
        let creds = serde_json::json!({"method":"webhook", "webhook_url":"https://chat.example.com/hooks/test"});
        for routing in [
            serde_json::json!({}),
            serde_json::json!({"channel":"alerts", "username":"Rustrak", "icon_emoji":":bell:"}),
        ] {
            assert!(validate_routing_override(ProviderType::Mattermost, &creds, &routing).is_ok());
        }
        for routing in [
            serde_json::json!({"channel":" "}),
            serde_json::json!({"channel":42}),
            serde_json::json!({"username":42}),
            serde_json::json!({"channel":"two words"}),
        ] {
            assert!(validate_routing_override(ProviderType::Mattermost, &creds, &routing).is_err());
        }
    }

    #[test]
    fn test_redact_slack_bot_token_replaces_token() {
        let mut config = serde_json::json!({
            "method": "bot_token",
            "token": "xoxb-real-secret-token",
            "channel": "#alerts"
        });
        redact_slack_bot_token(ProviderType::Slack, &mut config);
        assert_eq!(config["token"], "xoxb-****");
        // Other fields untouched
        assert_eq!(config["channel"], "#alerts");
        assert_eq!(config["method"], "bot_token");
    }

    #[test]
    fn test_redact_slack_bot_token_noop_for_webhook_method() {
        let mut config = serde_json::json!({
            "method": "webhook",
            "webhook_url": "https://hooks.slack.com/services/T/B/X"
        });
        redact_slack_bot_token(ProviderType::Slack, &mut config);
        // Must not touch webhook config at all
        assert!(config.get("token").is_none());
        assert_eq!(
            config["webhook_url"],
            "https://hooks.slack.com/services/T/B/X"
        );
    }

    #[test]
    fn test_redact_slack_bot_token_noop_when_token_key_absent() {
        let mut config = serde_json::json!({
            "method": "bot_token",
            "channel": "#alerts"
            // no "token" key — malformed but possible via direct DB insert
        });
        redact_slack_bot_token(ProviderType::Slack, &mut config);
        // must NOT synthesise a fake token key that wasn't there
        assert!(config.get("token").is_none());
    }

    #[test]
    fn test_redact_slack_bot_token_noop_for_non_slack_channel() {
        let mut config = serde_json::json!({
            "method": "bot_token",
            "token": "xoxb-real-secret"
        });
        // Using ProviderType::Webhook — should not redact
        redact_slack_bot_token(ProviderType::Webhook, &mut config);
        assert_eq!(config["token"], "xoxb-real-secret");
    }

    #[test]
    fn test_validate_routing_slack_bot_token_with_channel_ok() {
        let creds = serde_json::json!({"method": "bot_token", "token": "xoxb-123"});
        let routing = serde_json::json!({"channel": "#fe"});
        assert!(validate_routing_override(ProviderType::Slack, &creds, &routing).is_ok());
    }

    #[test]
    fn test_validate_routing_slack_bot_token_missing_channel_fails() {
        let creds = serde_json::json!({"method": "bot_token", "token": "xoxb-123"});
        let routing = serde_json::json!({});
        assert!(validate_routing_override(ProviderType::Slack, &creds, &routing).is_err());
    }

    #[test]
    fn test_validate_routing_slack_bot_token_blank_channel_fails() {
        let creds = serde_json::json!({"method": "bot_token", "token": "xoxb-123"});
        let routing = serde_json::json!({"channel": "   "});
        assert!(validate_routing_override(ProviderType::Slack, &creds, &routing).is_err());
    }

    #[test]
    fn test_validate_routing_slack_webhook_empty_routing_ok() {
        // webhook method has no routing constraints
        let creds = serde_json::json!({"method": "webhook", "webhook_url": "https://hooks.slack.com/services/T/B/X"});
        let routing = serde_json::json!({});
        assert!(validate_routing_override(ProviderType::Slack, &creds, &routing).is_ok());
    }

    #[test]
    fn test_validate_routing_non_object_fails() {
        let slack = serde_json::json!({"method": "webhook", "webhook_url": "https://hooks.slack.com/services/T/B/X"});
        let webhook = serde_json::json!({"url": "https://example.com/hook"});
        for routing in [
            serde_json::json!([]),
            serde_json::json!(null),
            serde_json::json!("x"),
        ] {
            assert!(validate_routing_override(ProviderType::Slack, &slack, &routing).is_err());
            assert!(validate_routing_override(ProviderType::Webhook, &webhook, &routing).is_err());
        }
    }

    #[test]
    fn test_validate_routing_email_with_recipients_ok() {
        let creds = serde_json::json!({"smtp_host": "smtp.example.com"});
        let routing = serde_json::json!({"recipients": ["a@b.com"]});
        assert!(validate_routing_override(ProviderType::Email, &creds, &routing).is_ok());
    }

    #[test]
    fn test_validate_routing_email_empty_recipients_fails() {
        let creds = serde_json::json!({"smtp_host": "smtp.example.com"});
        let routing = serde_json::json!({"recipients": []});
        assert!(validate_routing_override(ProviderType::Email, &creds, &routing).is_err());
    }

    #[test]
    fn test_validate_routing_email_missing_at_fails() {
        let creds = serde_json::json!({"smtp_host": "smtp.example.com"});
        let routing = serde_json::json!({"recipients": ["not-an-email"]});
        assert!(validate_routing_override(ProviderType::Email, &creds, &routing).is_err());
    }

    #[test]
    fn test_validate_routing_webhook_cred_url_only_ok() {
        let creds = serde_json::json!({"url": "https://example.com/hook"});
        let routing = serde_json::json!({});
        assert!(validate_routing_override(ProviderType::Webhook, &creds, &routing).is_ok());
    }

    #[test]
    fn test_validate_routing_webhook_routing_url_only_ok() {
        let creds = serde_json::json!({});
        let routing = serde_json::json!({"url": "https://svc.io/hook"});
        assert!(validate_routing_override(ProviderType::Webhook, &creds, &routing).is_ok());
    }

    #[test]
    fn test_validate_routing_webhook_no_url_anywhere_fails() {
        let creds = serde_json::json!({"secret": "abc"});
        let routing = serde_json::json!({});
        assert!(validate_routing_override(ProviderType::Webhook, &creds, &routing).is_err());
    }

    #[test]
    fn test_validate_routing_webhook_invalid_scheme_fails() {
        let creds = serde_json::json!({});
        let routing = serde_json::json!({"url": "ftp://bad.example.com"});
        assert!(validate_routing_override(ProviderType::Webhook, &creds, &routing).is_err());
    }

    #[test]
    fn test_validate_routing_webhook_http_scheme_ok() {
        let creds = serde_json::json!({});
        let routing = serde_json::json!({"url": "http://internal.example.com/hook"});
        assert!(validate_routing_override(ProviderType::Webhook, &creds, &routing).is_ok());
    }

    #[test]
    fn test_validate_routing_webhook_invalid_extra_headers_fails() {
        let creds = serde_json::json!({"url": "https://example.com/hook"});
        for provider in [ProviderType::Webhook, ProviderType::CustomWebhook] {
            let routing = serde_json::json!({"extra_headers": {"X-Rustrak-Signature": "x"}});
            assert!(validate_routing_override(provider, &creds, &routing).is_err());
            let routing = serde_json::json!({"extra_headers": {"Authorization": "Bearer t"}});
            assert!(validate_routing_override(provider, &creds, &routing).is_ok());
        }
    }

    // Custom Webhook routes exactly like Webhook: same flat override shape.

    #[test]
    fn test_validate_routing_custom_webhook_cred_url_only_ok() {
        let creds =
            serde_json::json!({"url": "https://example.com/hooks/incoming", "template": "{}"});
        let routing = serde_json::json!({});
        assert!(validate_routing_override(ProviderType::CustomWebhook, &creds, &routing).is_ok());
    }

    #[test]
    fn test_validate_routing_custom_webhook_routing_url_only_ok() {
        let creds = serde_json::json!({"template": "{}"});
        let routing = serde_json::json!({"url": "https://example.com/hooks/other"});
        assert!(validate_routing_override(ProviderType::CustomWebhook, &creds, &routing).is_ok());
    }

    #[test]
    fn test_validate_routing_custom_webhook_no_url_anywhere_fails() {
        let creds = serde_json::json!({"template": "{}"});
        let routing = serde_json::json!({});
        assert!(validate_routing_override(ProviderType::CustomWebhook, &creds, &routing).is_err());
    }

    #[test]
    fn test_validate_routing_custom_webhook_invalid_scheme_fails() {
        let creds = serde_json::json!({"template": "{}"});
        let routing = serde_json::json!({"url": "ftp://bad.example.com"});
        assert!(validate_routing_override(ProviderType::CustomWebhook, &creds, &routing).is_err());
    }
}
