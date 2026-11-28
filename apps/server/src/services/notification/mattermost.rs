//! Mattermost incoming webhooks use text and attachments, never Slack Block Kit.
use async_trait::async_trait;
use serde_json::json;

use super::{deliver, NotificationDispatcher, NotificationResult};
use crate::error::{AppError, AppResult};
use crate::models::{AlertIntegration, AlertPayload, MattermostConfig, MattermostRoutingOverride};

pub struct MattermostNotifier {
    client: reqwest::Client,
}

impl MattermostNotifier {
    pub fn new() -> Self {
        Self {
            client: super::shared_http_client().clone(),
        }
    }

    fn format_message(
        config: &MattermostConfig,
        routing: &MattermostRoutingOverride,
        payload: &AlertPayload,
    ) -> serde_json::Value {
        let summary = format!(
            "{} in {}: {} ({}, {} events)",
            payload.alert_type.replace('_', " "),
            payload.project.name,
            payload.issue.title,
            payload.issue.short_id,
            payload.issue.event_count
        );
        let color = match payload.issue.level.as_deref() {
            Some("fatal" | "error") => "#d32f2f",
            Some("warning") => "#ed9c28",
            _ => "#166de0",
        };
        let mut body = json!({
            "text": format!("{}\n{}", summary, payload.issue_url),
            "attachments": [{
                "title": payload.issue.short_id,
                "title_link": payload.issue_url,
                "text": payload.issue.title,
                "color": color
            }]
        });
        for (name, route, credential) in [
            ("channel", &routing.channel, &config.channel),
            ("username", &routing.username, &config.username),
            ("icon_emoji", &routing.icon_emoji, &config.icon_emoji),
        ] {
            if let Some(value) = route
                .as_deref()
                .or(credential.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                body[name] = json!(value);
            }
        }
        body
    }
}

impl Default for MattermostNotifier {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl NotificationDispatcher for MattermostNotifier {
    async fn send(
        &self,
        integration: &AlertIntegration,
        routing: &serde_json::Value,
        payload: &AlertPayload,
    ) -> NotificationResult {
        if let Err(error) = self.validate_config(&integration.credentials) {
            return NotificationResult::failure(error.to_string(), None);
        }
        let config: MattermostConfig = match serde_json::from_value(integration.credentials.clone())
        {
            Ok(config) => config,
            Err(error) => {
                return NotificationResult::failure(
                    format!("Invalid Mattermost credentials: {error}"),
                    None,
                )
            }
        };
        let routing: MattermostRoutingOverride = match serde_json::from_value(routing.clone()) {
            Ok(routing) => routing,
            Err(error) => {
                return NotificationResult::failure(
                    format!("Invalid Mattermost routing: {error}"),
                    None,
                )
            }
        };
        let body = Self::format_message(&config, &routing, payload);
        match deliver(self.client.post(&config.webhook_url).json(&body)).await {
            Ok((status, _)) if (200..=299).contains(&status) => {
                NotificationResult::success(Some(status))
            }
            Ok((status, _)) => NotificationResult::failure(
                format!("Mattermost webhook returned HTTP {status}"),
                Some(status),
            ),
            Err(failure) => failure,
        }
    }

    fn validate_config(&self, config: &serde_json::Value) -> AppResult<()> {
        if config.get("method").and_then(|v| v.as_str()) != Some("webhook") {
            return Err(AppError::Validation(
                "Mattermost method must be webhook".to_string(),
            ));
        }
        let config: MattermostConfig = serde_json::from_value(config.clone())
            .map_err(|e| AppError::Validation(format!("Invalid Mattermost config: {e}")))?;
        if config.webhook_url.trim().is_empty() {
            return Err(AppError::Validation(
                "Mattermost webhook URL is required".to_string(),
            ));
        }
        let url = url::Url::parse(&config.webhook_url)
            .map_err(|_| AppError::Validation("Invalid Mattermost webhook URL".to_string()))?;
        if url.scheme() != "https" || url.host_str().is_none() {
            return Err(AppError::Validation(
                "Mattermost webhook URL must use HTTPS".to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn config_deserializes_and_requires_https() {
        let notifier = MattermostNotifier::new();
        for url in [
            "https://chat.example.com/hooks/test",
            "https://mattermost.internal/hooks/test",
        ] {
            let value = json!({"method":"webhook", "webhook_url":url});
            assert!(serde_json::from_value::<MattermostConfig>(value.clone()).is_ok());
            assert!(notifier.validate_config(&value).is_ok());
        }
        for value in [
            json!({"method":"webhook"}),
            json!({"webhook_url":"https://chat.example.com/hooks/test"}),
            json!({"method":"bot_token", "webhook_url":"https://chat.example.com/hooks/test"}),
            json!({"method":"webhook", "webhook_url":""}),
            json!({"method":"webhook", "webhook_url":"http://chat.example.com/hooks/test"}),
            json!({"method":"webhook", "webhook_url":"invalid"}),
        ] {
            assert!(notifier.validate_config(&value).is_err());
        }
    }

    #[test]
    fn message_uses_attachments_and_routing_precedence() {
        let config = serde_json::from_value(json!({"method":"webhook", "webhook_url":"https://chat.example.com/hooks/test", "channel":"default", "username":"default", "icon_emoji":":bell:"})).unwrap();
        let routing = MattermostRoutingOverride {
            channel: Some("alerts".into()),
            username: Some("Rustrak".into()),
            icon_emoji: Some(" ".into()),
        };
        let payload = AlertPayload {
            alert_id: "test".into(),
            alert_type: "new_issue".into(),
            triggered_at: Utc::now(),
            project: crate::models::ProjectInfo {
                id: 1,
                name: "Test".into(),
                slug: "test".into(),
            },
            issue: crate::models::IssueInfo {
                id: "test".into(),
                short_id: "TEST-1".into(),
                title: "Test error".into(),
                level: Some("error".into()),
                first_seen: Utc::now(),
                last_seen: Utc::now(),
                event_count: 5,
            },
            issue_url: "https://example.com/issues/test".into(),
            actor: "Rustrak".into(),
        };
        let body = MattermostNotifier::format_message(&config, &routing, &payload);
        assert!(body["text"].as_str().unwrap().contains("Test error"));
        assert_eq!(body["attachments"][0]["title_link"], payload.issue_url);
        assert!(body.get("blocks").is_none());
        assert_eq!(body["channel"], "alerts");
        assert_eq!(body["username"], "Rustrak");
        assert!(body.get("icon_emoji").is_none());
        let body = MattermostNotifier::format_message(
            &config,
            &MattermostRoutingOverride::default(),
            &payload,
        );
        assert_eq!(body["channel"], "default");
        assert_eq!(body["icon_emoji"], ":bell:");
    }
}
