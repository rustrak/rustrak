//! Alert service for managing integrations, rules, and dispatching alerts.
//!
//! This service handles:
//! - CRUD operations for alert integrations (global credentials)
//! - CRUD operations for alert rules (per-project)
//! - Alert triggering and dispatching

use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

use crate::config::SmtpSettings;
use crate::db::DbPool;
use crate::error::{AppError, AppResult, FieldErrorCode};
use crate::models::alert::RuleConditions;
use crate::models::{
    AlertHistory, AlertHistoryDay, AlertIntegration, AlertPayload, AlertRule, AlertRuleChannel,
    AlertRuleChannelInput, AlertRuleResponse, AlertType, CreateAlertIntegration, CreateAlertRule,
    EventInfo, Issue, IssueInfo, Project, ProjectInfo, UpdateAlertIntegration, UpdateAlertRule,
};
use crate::services::ProjectService;
use crate::services::notification::create_dispatcher;

fn event_alert_id(project_id: i32, event_id: Uuid, alert_type: &AlertType) -> String {
    format!("event-{project_id}-{event_id}-{alert_type}")
}

/// A rule's triggers, each once. At least one: a rule with none never fires.
fn distinct_triggers(types: &[AlertType]) -> AppResult<Vec<AlertType>> {
    let mut distinct = Vec::with_capacity(types.len());
    for &alert_type in types {
        if !distinct.contains(&alert_type) {
            distinct.push(alert_type);
        }
    }
    if distinct.is_empty() {
        return Err(AppError::Validation(
            "alert_types must name at least one trigger".into(),
        ));
    }
    Ok(distinct)
}

/// Refuses a negative cooldown. 0 is valid: the rule notifies every time.
fn check_cooldown(minutes: i32) -> AppResult<()> {
    if minutes < 0 {
        return Err(AppError::Validation(
            "cooldown_minutes must be 0 or more".into(),
        ));
    }
    Ok(())
}

/// What a rule's filters read from the event that triggered it.
#[derive(Debug, Default, Clone, Copy)]
pub struct EventFacts<'a> {
    pub level: Option<&'a str>,
    pub environment: Option<&'a str>,
}

pub struct AlertService;

/// The alert types each project has an enabled rule for, so a digest skips
/// the rules query for a project with none. The rows themselves are still
/// read fresh whenever one exists. One process per database, so the API
/// handlers that write rules keep it current with [`Self::invalidate`].
/// Deleting a project needs nothing: a stale entry there only costs a query.
#[derive(Default)]
pub struct AlertRuleCache {
    /// (generation, project id → enabled types). The generation keeps a read
    /// that raced an invalidation from storing what it read.
    inner: std::sync::Mutex<(u64, std::collections::HashMap<i32, Vec<AlertType>>)>,
}

impl AlertRuleCache {
    fn lock(
        &self,
    ) -> std::sync::MutexGuard<'_, (u64, std::collections::HashMap<i32, Vec<AlertType>>)> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether `project_id` has an enabled rule for `alert_type`.
    pub async fn has_enabled(
        &self,
        pool: &DbPool,
        project_id: i32,
        alert_type: AlertType,
    ) -> AppResult<bool> {
        let generation = {
            let inner = self.lock();
            if let Some(types) = inner.1.get(&project_id) {
                return Ok(types.contains(&alert_type));
            }
            inner.0
        };
        let rules: Vec<sqlx::types::Json<Vec<AlertType>>> = sqlx::query_scalar(
            "SELECT alert_types FROM alert_rules WHERE project_id = $1 AND is_enabled = TRUE",
        )
        .bind(project_id)
        .fetch_all(pool)
        .await?;
        let types: Vec<AlertType> = rules.into_iter().flat_map(|types| types.0).collect();
        let found = types.contains(&alert_type);
        let mut inner = self.lock();
        if inner.0 == generation {
            inner.1.insert(project_id, types);
        }
        Ok(found)
    }

    /// Forgets what `project_id` has, after one of its rules was written.
    pub fn invalidate(&self, project_id: i32) {
        let mut inner = self.lock();
        inner.0 += 1;
        inner.1.remove(&project_id);
    }
}

pub const MAX_ALERT_RETRIES: i32 = 5;

/// How long a claimed pending row stays invisible to other claimers. Must
/// exceed the longest single dispatch (30s webhook timeout plus DB writes) so
/// an in-flight delivery is never re-claimed and double-sent; a crashed
/// claimer's rows become eligible again once the lease expires.
const RETRY_CLAIM_LEASE_SECS: i64 = 120;

impl AlertService {
    pub async fn list_channels(pool: &DbPool) -> AppResult<Vec<AlertIntegration>> {
        let integrations = sqlx::query_as::<_, AlertIntegration>(
            r#"
            SELECT id, name, provider_type, credentials, is_enabled, failure_count,
                   last_failure_at, last_failure_message, last_success_at,
                   created_at, updated_at
            FROM alert_integrations
            ORDER BY created_at DESC
            "#,
        )
        .fetch_all(pool)
        .await?;

        Ok(integrations)
    }

    pub async fn get_channel(pool: &DbPool, id: i32) -> AppResult<AlertIntegration> {
        sqlx::query_as::<_, AlertIntegration>(
            r#"
            SELECT id, name, provider_type, credentials, is_enabled, failure_count,
                   last_failure_at, last_failure_message, last_success_at,
                   created_at, updated_at
            FROM alert_integrations
            WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Integration {} not found", id)))
    }

    pub async fn create_channel(
        pool: &DbPool,
        smtp: &SmtpSettings,
        input: CreateAlertIntegration,
    ) -> AppResult<AlertIntegration> {
        create_dispatcher(input.provider_type, smtp).validate_config(&input.credentials)?;

        let integration = sqlx::query_as::<_, AlertIntegration>(
            r#"
            INSERT INTO alert_integrations (name, provider_type, credentials, is_enabled)
            VALUES ($1, $2, $3, $4)
            RETURNING id, name, provider_type, credentials, is_enabled, failure_count,
                      last_failure_at, last_failure_message, last_success_at,
                      created_at, updated_at
            "#,
        )
        .bind(&input.name)
        .bind(input.provider_type.to_string())
        .bind(&input.credentials)
        .bind(input.is_enabled)
        .fetch_one(pool)
        .await
        .map_err(|e| {
            if let sqlx::Error::Database(ref db_err) = e
                && db_err.is_unique_violation()
            {
                return AppError::Conflict(format!("Integration '{}' already exists", input.name))
                    .with_field("name", FieldErrorCode::AlreadyExists);
            }
            AppError::Database(e)
        })?;

        Ok(integration)
    }

    pub async fn update_channel(
        pool: &DbPool,
        smtp: &SmtpSettings,
        id: i32,
        input: UpdateAlertIntegration,
    ) -> AppResult<AlertIntegration> {
        // Read, merge and write in one transaction: the secrets an update keeps
        // are the ones stored when it writes, not ones another save replaced
        // in between. BEGIN IMMEDIATE serializes this on SQLite.
        let mut tx = crate::db::begin_write(pool).await?;
        #[cfg(feature = "postgres")]
        const SELECT: &str =
            "SELECT provider_type, credentials FROM alert_integrations WHERE id = $1 FOR UPDATE";
        #[cfg(not(feature = "postgres"))]
        const SELECT: &str =
            "SELECT provider_type, credentials FROM alert_integrations WHERE id = $1";
        let (provider_type, stored): (crate::models::ProviderType, serde_json::Value) =
            sqlx::query_as(SELECT)
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::NotFound(format!("Integration {} not found", id)))?;
        let mut input = input;
        if let Some(ref mut credentials) = input.credentials {
            provider_type.keep_secrets(&stored, credentials)?;
            create_dispatcher(provider_type, smtp).validate_config(credentials)?;
        }

        let integration = sqlx::query_as::<_, AlertIntegration>(
            r#"
            UPDATE alert_integrations
            SET name = COALESCE($2, name),
                credentials = COALESCE($3, credentials),
                is_enabled = COALESCE($4, is_enabled),
                updated_at = CURRENT_TIMESTAMP
            WHERE id = $1
            RETURNING id, name, provider_type, credentials, is_enabled, failure_count,
                      last_failure_at, last_failure_message, last_success_at,
                      created_at, updated_at
            "#,
        )
        .bind(id)
        .bind(&input.name)
        .bind(&input.credentials)
        .bind(input.is_enabled)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| {
            if let sqlx::Error::Database(ref db_err) = e
                && db_err.is_unique_violation()
            {
                return AppError::Conflict("Integration name already exists".to_string())
                    .with_field("name", FieldErrorCode::AlreadyExists);
            }
            AppError::Database(e)
        })?;
        tx.commit().await?;

        Ok(integration)
    }

    pub async fn delete_channel(pool: &DbPool, id: i32) -> AppResult<()> {
        let result = sqlx::query("DELETE FROM alert_integrations WHERE id = $1")
            .bind(id)
            .execute(pool)
            .await?;

        if result.rows_affected() == 0 {
            return Err(AppError::NotFound(format!("Integration {} not found", id)));
        }

        Ok(())
    }

    pub async fn list_rules(pool: &DbPool, project_id: i32) -> AppResult<Vec<AlertRule>> {
        let rules = sqlx::query_as::<_, AlertRule>(
            r#"
            SELECT id, project_id, name, alert_types, is_enabled, conditions,
                   cooldown_minutes, last_triggered_at, created_at, updated_at
            FROM alert_rules
            WHERE project_id = $1
            ORDER BY created_at DESC
            "#,
        )
        .bind(project_id)
        .fetch_all(pool)
        .await?;

        Ok(rules)
    }

    pub async fn get_rule(pool: &DbPool, id: i32) -> AppResult<AlertRule> {
        sqlx::query_as::<_, AlertRule>(
            r#"
            SELECT id, project_id, name, alert_types, is_enabled, conditions,
                   cooldown_minutes, last_triggered_at, created_at, updated_at
            FROM alert_rules
            WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Alert rule {} not found", id)))
    }

    /// Gets all integration_ids linked to a rule (regardless of is_enabled).
    ///
    /// Returns all links so clients can round-trip without silently losing
    /// disabled integrations.
    pub async fn get_rule_channels(pool: &DbPool, rule_id: i32) -> AppResult<Vec<i32>> {
        let rows: Vec<(i32,)> = sqlx::query_as(
            "SELECT integration_id FROM alert_rule_channels WHERE alert_rule_id = $1",
        )
        .bind(rule_id)
        .fetch_all(pool)
        .await?;

        Ok(rows.into_iter().map(|(id,)| id).collect())
    }

    /// The rule, if it belongs to `project_id`.
    pub async fn get_rule_in_project(
        pool: &DbPool,
        project_id: i32,
        rule_id: i32,
    ) -> AppResult<AlertRule> {
        let rule = Self::get_rule(pool, rule_id).await?;
        if rule.project_id != project_id {
            return Err(AppError::NotFound(
                "Alert rule not found in this project".to_string(),
            ));
        }
        Ok(rule)
    }

    /// The rule as the API returns it, with every channel link regardless of
    /// whether the integration is enabled, so clients can round-trip without
    /// silently losing links to disabled integrations.
    pub async fn rule_response(pool: &DbPool, rule: AlertRule) -> AppResult<AlertRuleResponse> {
        let channels: Vec<AlertRuleChannel> = sqlx::query_as(
            "SELECT alert_rule_id, integration_id, routing_override FROM alert_rule_channels WHERE alert_rule_id = $1",
        )
        .bind(rule.id)
        .fetch_all(pool)
        .await?;
        Ok(rule.to_response(
            channels
                .into_iter()
                .map(|r| AlertRuleChannelInput {
                    integration_id: r.integration_id,
                    routing_override: r.routing_override,
                })
                .collect(),
        ))
    }

    pub async fn create_rule(
        pool: &DbPool,
        project_id: i32,
        input: CreateAlertRule,
    ) -> AppResult<AlertRule> {
        RuleConditions::parse(&input.conditions)?;
        check_cooldown(input.cooldown_minutes)?;
        let alert_types = distinct_triggers(&input.alert_types)?;
        // Write-first (INSERT opens the tx) — deferred BEGIN deliberate, see db::begin_write.
        let mut tx = pool.begin().await?;

        let rule = sqlx::query_as::<_, AlertRule>(
            r#"
            INSERT INTO alert_rules (project_id, name, alert_types, conditions, cooldown_minutes)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING id, project_id, name, alert_types, is_enabled, conditions,
                      cooldown_minutes, last_triggered_at, created_at, updated_at
            "#,
        )
        .bind(project_id)
        .bind(&input.name)
        .bind(sqlx::types::Json(alert_types))
        .bind(&input.conditions)
        .bind(input.cooldown_minutes)
        .fetch_one(&mut *tx)
        .await?;

        // Dedup by integration_id to prevent PK constraint violation (ECH-4).
        let channels_to_link: Vec<AlertRuleChannelInput> = {
            let mut seen = std::collections::HashSet::new();
            input
                .channels
                .clone()
                .into_iter()
                .filter(|ch| seen.insert(ch.integration_id))
                .collect()
        };

        for ch in &channels_to_link {
            sqlx::query(
                r#"
                INSERT INTO alert_rule_channels (alert_rule_id, integration_id, routing_override)
                VALUES ($1, $2, $3)
                "#,
            )
            .bind(rule.id)
            .bind(ch.integration_id)
            .bind(&ch.routing_override)
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                if let sqlx::Error::Database(ref db_err) = e
                    && db_err.is_foreign_key_violation()
                {
                    return AppError::NotFound(format!(
                        "Integration {} not found",
                        ch.integration_id
                    ));
                }
                AppError::Database(e)
            })?;
        }

        tx.commit().await?;

        Ok(rule)
    }

    pub async fn update_rule(
        pool: &DbPool,
        id: i32,
        input: UpdateAlertRule,
    ) -> AppResult<AlertRule> {
        if let Some(conditions) = &input.conditions {
            RuleConditions::parse(conditions)?;
        }
        input.cooldown_minutes.map(check_cooldown).transpose()?;
        let alert_types = input
            .alert_types
            .as_deref()
            .map(distinct_triggers)
            .transpose()?;
        // Write-first (UPDATE opens the tx) — deferred BEGIN deliberate, see db::begin_write.
        let mut tx = pool.begin().await?;

        let rule = sqlx::query_as::<_, AlertRule>(
            r#"
            UPDATE alert_rules
            SET name = COALESCE($2, name),
                is_enabled = COALESCE($3, is_enabled),
                conditions = COALESCE($4, conditions),
                cooldown_minutes = COALESCE($5, cooldown_minutes),
                alert_types = COALESCE($6, alert_types),
                updated_at = CURRENT_TIMESTAMP
            WHERE id = $1
            RETURNING id, project_id, name, alert_types, is_enabled, conditions,
                      cooldown_minutes, last_triggered_at, created_at, updated_at
            "#,
        )
        .bind(id)
        .bind(&input.name)
        .bind(input.is_enabled)
        .bind(&input.conditions)
        .bind(input.cooldown_minutes)
        .bind(alert_types.map(sqlx::types::Json))
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Alert rule {} not found", id)))?;

        let channels_update = input.channels;

        if let Some(ref channels) = channels_update {
            sqlx::query("DELETE FROM alert_rule_channels WHERE alert_rule_id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await?;

            // Dedup by integration_id before inserting (ECH-4)
            let mut seen = std::collections::HashSet::new();
            let channels: Vec<_> = channels
                .iter()
                .filter(|ch| seen.insert(ch.integration_id))
                .collect();

            // Add new links with routing_override
            for ch in channels {
                sqlx::query(
                    r#"
                    INSERT INTO alert_rule_channels (alert_rule_id, integration_id, routing_override)
                    VALUES ($1, $2, $3)
                    "#,
                )
                .bind(id)
                .bind(ch.integration_id)
                .bind(&ch.routing_override)
                .execute(&mut *tx)
                .await
                .map_err(|e| {
                    if let sqlx::Error::Database(ref db_err) = e
                        && db_err.is_foreign_key_violation() {
                            return AppError::NotFound(format!(
                                "Integration {} not found",
                                ch.integration_id
                            ));
                        }
                    AppError::Database(e)
                })?;
            }
        }

        tx.commit().await?;

        Ok(rule)
    }

    pub async fn delete_rule(pool: &DbPool, id: i32) -> AppResult<()> {
        let result = sqlx::query("DELETE FROM alert_rules WHERE id = $1")
            .bind(id)
            .execute(pool)
            .await?;

        if result.rows_affected() == 0 {
            return Err(AppError::NotFound(format!("Alert rule {} not found", id)));
        }

        Ok(())
    }

    /// Builds the dashboard URL for viewing an issue.
    pub(crate) fn build_issue_url(
        dashboard_url: &str,
        project_id: i32,
        issue_id: uuid::Uuid,
    ) -> String {
        format!(
            "{}/projects/{}/issues/{}",
            dashboard_url, project_id, issue_id
        )
    }

    /// Reserves `rule`'s cooldown for `issue_id`, Sentry's action interval:
    /// per issue, so one noisy issue never silences another's alert. `false`
    /// while that issue is in cooldown, or when the rule is gone. Shared by
    /// the production transaction and deterministic database tests.
    async fn reserve_cooldown(
        tx: &mut sqlx::Transaction<'_, crate::db::Db>,
        rule: &AlertRule,
        issue_id: Uuid,
        now: chrono::DateTime<Utc>,
    ) -> AppResult<bool> {
        // The rule row owns both the zero bypass and expiry: an administrator
        // may have changed the cooldown since trigger_alert loaded the rule.
        #[cfg(feature = "postgres")]
        let updated = sqlx::query(
            r#"
            INSERT INTO alert_rule_issue_cooldowns (alert_rule_id, issue_id, last_triggered_at)
            SELECT id, $2, CURRENT_TIMESTAMP FROM alert_rules WHERE id = $1
            ON CONFLICT (alert_rule_id, issue_id) DO UPDATE
            SET last_triggered_at = EXCLUDED.last_triggered_at
            WHERE (SELECT cooldown_minutes <= 0
                          OR alert_rule_issue_cooldowns.last_triggered_at
                             < $3::timestamptz - make_interval(mins => cooldown_minutes)
                   FROM alert_rules WHERE id = $1)
            "#,
        )
        .bind(rule.id)
        .bind(issue_id)
        .bind(now)
        .execute(&mut **tx)
        .await?;

        #[cfg(feature = "sqlite")]
        let updated = sqlx::query(
            r#"
            INSERT INTO alert_rule_issue_cooldowns (alert_rule_id, issue_id, last_triggered_at)
            SELECT id, $2, datetime('now') FROM alert_rules WHERE id = $1
            ON CONFLICT (alert_rule_id, issue_id) DO UPDATE
            SET last_triggered_at = excluded.last_triggered_at
            WHERE (SELECT cooldown_minutes <= 0
                          OR datetime(alert_rule_issue_cooldowns.last_triggered_at)
                             < datetime($3, '-' || cooldown_minutes || ' minutes')
                   FROM alert_rules WHERE id = $1)
            "#,
        )
        .bind(rule.id)
        .bind(issue_id)
        .bind(now.naive_utc())
        .execute(&mut **tx)
        .await?;

        let reserved = updated.rows_affected() != 0;
        if reserved {
            // What the rule list shows as its last alert.
            sqlx::query(
                "UPDATE alert_rules SET last_triggered_at = CURRENT_TIMESTAMP WHERE id = $1",
            )
            .bind(rule.id)
            .execute(&mut **tx)
            .await?;
        }
        Ok(reserved)
    }

    /// Runs the production reservation with a controlled clock and rule snapshot.
    #[cfg(feature = "test-seams")]
    #[doc(hidden)]
    pub async fn reserve_cooldown_at_for_test(
        pool: &DbPool,
        rule: &AlertRule,
        issue_id: Uuid,
        now: chrono::DateTime<Utc>,
    ) -> AppResult<bool> {
        let mut tx = pool.begin().await?;
        let reserved = Self::reserve_cooldown(&mut tx, rule, issue_id, now).await?;
        tx.commit().await?;
        Ok(reserved)
    }

    /// Enqueues the alert for one durable event with a retry-stable identity.
    /// `smtp` is `Config::smtp`, the fallback of email integrations.
    #[allow(clippy::too_many_arguments)]
    pub async fn trigger_event_alert(
        pool: &DbPool,
        project: &Project,
        issue: &Issue,
        alert_type: AlertType,
        event_id: Uuid,
        facts: EventFacts<'_>,
        dashboard_url: &str,
        smtp: &SmtpSettings,
    ) -> AppResult<()> {
        Self::fire_rules(
            pool,
            project,
            issue,
            alert_type,
            &event_alert_id(project.id, event_id, &alert_type),
            Some(event_id),
            facts,
            dashboard_url,
            smtp,
        )
        .await
    }

    /// Fires every enabled rule of `alert_type`. `alert_id` names what
    /// triggered them: run again with the same one, a rule fires once.
    #[allow(clippy::too_many_arguments)]
    async fn fire_rules(
        pool: &DbPool,
        project: &Project,
        issue: &Issue,
        alert_type: AlertType,
        alert_id: &str,
        event_id: Option<Uuid>,
        facts: EventFacts<'_>,
        dashboard_url: &str,
        smtp: &SmtpSettings,
    ) -> AppResult<()> {
        // Every enabled rule for this trigger. Rules are independent: each
        // has its own filters, cooldown and channels, and fires on its own.
        let mut rules: Vec<AlertRule> = sqlx::query_as(
            r#"
            SELECT id, project_id, name, alert_types, is_enabled, conditions,
                   cooldown_minutes, last_triggered_at, created_at, updated_at
            FROM alert_rules
            WHERE project_id = $1 AND is_enabled = TRUE
            ORDER BY id
            "#,
        )
        .bind(project.id)
        .fetch_all(pool)
        .await?;
        rules.retain(|rule| rule.alert_types.contains(&alert_type));

        if rules.is_empty() {
            log::debug!(
                "No enabled alert rule for {:?} in project {}",
                alert_type,
                project.id
            );
        }
        // One rule's failure must not cost the others their alert; the first
        // error still reaches the caller, so the event is retried.
        let mut first_error = None;
        for rule in rules {
            let rule_id = rule.id;
            if let Err(error) = Self::fire_rule(
                pool,
                project,
                issue,
                alert_type,
                rule,
                dashboard_url,
                alert_id,
                event_id,
                facts,
                smtp,
            )
            .await
            {
                log::error!("Alert rule {rule_id} failed to fire: {error}");
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Fires the `resolved` rules for the issues resolved since the last run,
    /// which the database queues whoever resolved them. An issue reopened
    /// meanwhile fires nothing, as Sentry checks the status when it evaluates
    /// the trigger.
    pub async fn fire_resolved(
        pool: &DbPool,
        dashboard_url: &str,
        smtp: &SmtpSettings,
    ) -> AppResult<()> {
        let mut after = 0;
        loop {
            let queued: Vec<(i64, Uuid)> = sqlx::query_as(
                "SELECT id, issue_id FROM issue_resolutions_to_alert WHERE id > $1 \
                 ORDER BY id LIMIT 100",
            )
            .bind(after)
            .fetch_all(pool)
            .await?;
            let Some(&(last, _)) = queued.last() else {
                return Ok(());
            };
            after = last;
            for (id, issue_id) in queued {
                // Left queued: the next run tries it again, and a rule that
                // did fire skips what it recorded.
                if let Err(error) =
                    Self::fire_resolution(pool, id, issue_id, dashboard_url, smtp).await
                {
                    log::error!("Resolved alert of issue {issue_id} failed to fire: {error}");
                    continue;
                }
                crate::failpoint!("alerts.after_resolved_before_delete");
                sqlx::query("DELETE FROM issue_resolutions_to_alert WHERE id = $1")
                    .bind(id)
                    .execute(pool)
                    .await?;
            }
        }
    }

    async fn fire_resolution(
        pool: &DbPool,
        id: i64,
        issue_id: Uuid,
        dashboard_url: &str,
        smtp: &SmtpSettings,
    ) -> AppResult<()> {
        let issue: Option<Issue> = sqlx::query_as(
            "SELECT * FROM issues WHERE id = $1 AND status = 'resolved' AND EXISTS \
             (SELECT 1 FROM alert_rules r JOIN projects p ON p.id = r.project_id \
              WHERE r.project_id = issues.project_id AND \
              CAST(r.alert_types AS TEXT) LIKE '%resolved%' \
              AND r.is_enabled = TRUE AND p.deleted_at IS NULL)",
        )
        .bind(issue_id)
        .fetch_optional(pool)
        .await?;
        let Some(issue) = issue else {
            return Ok(());
        };
        let project = ProjectService::get_by_id(pool, issue.project_id).await?;
        // A resolution has no event of its own: the alert carries the issue's
        // last one, if retention left any.
        let event_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT event_id FROM events WHERE issue_id = $1 ORDER BY digested_at DESC LIMIT 1",
        )
        .bind(issue_id)
        .fetch_optional(pool)
        .await?;
        // Nor an environment: it takes the issue's when there is exactly one,
        // Sentry's `_get_environment_by_group`.
        let environments: Vec<String> = sqlx::query_scalar(
            "SELECT environment FROM issue_environments WHERE issue_id = $1 LIMIT 2",
        )
        .bind(issue_id)
        .fetch_all(pool)
        .await?;
        let environment = match environments.as_slice() {
            [only] => Some(only.as_str()),
            _ => None,
        };
        Self::fire_rules(
            pool,
            &project,
            &issue,
            AlertType::Resolved,
            &format!("resolved-{}-{id}", project.id),
            event_id,
            EventFacts {
                level: None,
                environment,
            },
            dashboard_url,
            smtp,
        )
        .await
    }

    /// One rule's share of a trigger: its filters, its cooldown, its
    /// channels, its history rows.
    #[allow(clippy::too_many_arguments)]
    async fn fire_rule(
        pool: &DbPool,
        project: &Project,
        issue: &Issue,
        alert_type: AlertType,
        rule: AlertRule,
        dashboard_url: &str,
        alert_id: &str,
        event_id: Option<Uuid>,
        facts: EventFacts<'_>,
        smtp: &SmtpSettings,
    ) -> AppResult<()> {
        let conditions = RuleConditions::from_stored(&rule.conditions);
        if !conditions.matches(
            alert_type,
            &issue.issue_type,
            facts.level,
            facts.environment,
            issue.digested_event_count,
        ) {
            return Ok(());
        }
        // One alert per event, whichever of the rule's triggers it met first:
        // the ids of an event's alerts differ only in the trigger they end in.
        let occurrence = alert_id
            .strip_suffix(&alert_type.to_string())
            .map_or_else(|| format!("{alert_id}-%"), |event| format!("{event}%"));
        // A replayed event fires only the rules that have not recorded it:
        // rules commit one by one, so a crash can leave some done and some not.
        // Keys written before alert ids carried the project
        // (`event-{event_id}-{type}-…`) were one per trigger and still count.
        let legacy = alert_id
            .strip_prefix(&format!("event-{}-", project.id))
            .map(|rest| format!("event-{rest}-%"));
        let recorded: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM alert_history WHERE \
             (alert_rule_id = $1 AND idempotency_key LIKE $2) \
             OR (project_id = $3 AND idempotency_key LIKE $4))",
        )
        .bind(rule.id)
        .bind(occurrence)
        .bind(project.id)
        .bind(legacy)
        .fetch_one(pool)
        .await?;
        if recorded {
            return Ok(());
        }
        // A rule fires once per new issue. Retention lowers an issue's count,
        // so a later event can bring it back to `min_events`; its history
        // (never pruned) says the rule already fired.
        if alert_type == AlertType::NewIssue {
            let fired: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM alert_history WHERE alert_rule_id = $1 AND issue_id = $2 AND alert_type = $3)",
            )
            .bind(rule.id)
            .bind(issue.id)
            .bind(alert_type.to_string())
            .fetch_one(pool)
            .await?;
            if fired {
                return Ok(());
            }
        }

        // Only enabled integrations get the alert.
        let rule_channels: Vec<AlertRuleChannel> = sqlx::query_as(
            r#"
            SELECT arc.alert_rule_id, arc.integration_id, arc.routing_override
            FROM alert_rule_channels arc
            INNER JOIN alert_integrations i ON arc.integration_id = i.id
            WHERE arc.alert_rule_id = $1 AND i.is_enabled = TRUE
            "#,
        )
        .bind(rule.id)
        .fetch_all(pool)
        .await?;

        if rule_channels.is_empty() {
            log::debug!("No enabled integrations for alert rule {}", rule.id);
            return Ok(());
        }

        let mut channels = Vec::with_capacity(rule_channels.len());
        for rule_channel in rule_channels {
            let integration = Self::get_channel(pool, rule_channel.integration_id).await?;
            channels.push((rule_channel, integration));
        }

        let payload = AlertPayload {
            alert_id: alert_id.to_string(),
            alert_type: alert_type.to_string(),
            triggered_at: Utc::now(),
            project: ProjectInfo {
                id: project.id,
                name: project.name.clone(),
                slug: project.slug.clone(),
            },
            issue: IssueInfo {
                id: issue.id.to_string(),
                short_id: issue.short_id(&project.slug),
                title: issue.title(),
                level: issue.level.clone(),
                first_seen: issue.first_seen,
                last_seen: issue.last_seen,
                event_count: issue.digested_event_count,
            },
            issue_url: Self::build_issue_url(dashboard_url, project.id, issue.id),
            event: event_id.map_or_else(EventInfo::default, |id| EventInfo {
                id: id.simple().to_string(),
                url: format!(
                    "{dashboard_url}/projects/{}/events/sentry/{}",
                    project.id,
                    id.simple()
                ),
            }),
            actor: "Rustrak".to_string(),
        };

        log::info!(
            "Triggering {} alert for issue {} in project {}",
            alert_type,
            issue.id,
            project.name
        );

        // Reserve the cooldown and record every delivery atomically.
        // Zero disables suppression, including same-second SQLite timestamps or
        // a backward clock adjustment. Event idempotency still prevents replays.
        let mut tx = pool.begin().await?;
        let cooldown_suppressed =
            !Self::reserve_cooldown(&mut tx, &rule, issue.id, Utc::now()).await?;
        if cooldown_suppressed {
            log::debug!("Alert rule {} not found or in cooldown period", rule.id);
        }
        let history_status = if cooldown_suppressed {
            "skipped"
        } else {
            "pending"
        };

        // Pending rows are born leased to the dispatch task spawned below:
        // the retry worker only claims rows whose next_retry_at has passed, so
        // it cannot double-send a delivery that is still in flight. Skipped
        // (cooldown) rows never dispatch and carry no lease.
        let dispatch_lease =
            (!cooldown_suppressed).then(|| Utc::now() + Duration::seconds(RETRY_CLAIM_LEASE_SECS));

        let mut history_ids = Vec::with_capacity(channels.len());
        for (rule_channel, integration) in &channels {
            // The rule is in the key: two rules sharing a channel are two
            // deliveries, while a replay of the same event is still one.
            let idempotency_key = format!("{}-{}-{}", payload.alert_id, rule.id, integration.id);
            let issue_uuid = Uuid::parse_str(&payload.issue.id).ok();
            let history_id: Option<(i64,)> = sqlx::query_as(
                r#"
                INSERT INTO alert_history (
                    alert_rule_id, integration_id, issue_id, project_id,
                    alert_type, channel_type, channel_name, payload,
                    status, idempotency_key, next_retry_at
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
                ON CONFLICT (idempotency_key) DO NOTHING
                RETURNING id
                "#,
            )
            .bind(rule.id)
            .bind(rule_channel.integration_id)
            .bind(issue_uuid)
            .bind(payload.project.id)
            .bind(&payload.alert_type)
            .bind(integration.provider_type.to_string())
            .bind(&integration.name)
            .bind(serde_json::to_value(&payload).map_err(|e| AppError::Internal(e.to_string()))?)
            .bind(history_status)
            .bind(&idempotency_key)
            .bind(dispatch_lease)
            .fetch_optional(&mut *tx)
            .await?;

            if !cooldown_suppressed && let Some(history_id) = history_id {
                history_ids.push((history_id.0, rule_channel.clone()));
            }
        }
        tx.commit().await?;

        if cooldown_suppressed {
            return Ok(());
        }

        // Deliver off the caller's path. The committed pending rows are the
        // durability guarantee (they survive a crash and the retry worker picks
        // them up once the lease expires); the caller — the digest pipeline —
        // must not stall on notification I/O, matching Relay, which never
        // couples ingestion to delivery.
        let dispatch_pool = pool.clone();
        let smtp = smtp.clone();
        tokio::spawn(async move {
            for (history_id, rule_channel) in history_ids {
                if let Err(error) = Self::dispatch_history(
                    &dispatch_pool,
                    &smtp,
                    history_id,
                    0,
                    &payload,
                    &rule_channel,
                    MAX_ALERT_RETRIES,
                )
                .await
                {
                    log::error!(
                        "Alert dispatch for history {history_id} failed; the retry worker owns it after the lease expires: {error}"
                    );
                }
            }
        });

        Ok(())
    }

    async fn dispatch_existing_history(
        pool: &DbPool,
        smtp: &SmtpSettings,
        history: &AlertHistory,
        rule_channel: &AlertRuleChannel,
        max_retries: i32,
    ) -> AppResult<()> {
        let payload: AlertPayload = match serde_json::from_value(history.payload.clone()) {
            Ok(payload) => payload,
            Err(error) => {
                let message = format!("invalid alert payload: {error}");
                sqlx::query(
                    "UPDATE alert_history SET status = 'failed', next_retry_at = NULL, error_message = $2 WHERE id = $1",
                )
                .bind(history.id)
                .bind(message)
                .execute(pool)
                .await?;
                return Ok(());
            }
        };
        Self::dispatch_history(
            pool,
            smtp,
            history.id,
            history.attempt_count,
            &payload,
            rule_channel,
            max_retries,
        )
        .await
    }

    async fn dispatch_history(
        pool: &DbPool,
        smtp: &SmtpSettings,
        history_id: i64,
        previous_attempt_count: i32,
        payload: &AlertPayload,
        rule_channel: &AlertRuleChannel,
        max_retries: i32,
    ) -> AppResult<()> {
        let integration = Self::get_channel(pool, rule_channel.integration_id).await?;
        // Disabled after the delivery was queued: nothing is sent, and the row
        // says so instead of claiming a delivery.
        if !integration.is_enabled {
            sqlx::query(
                "UPDATE alert_history SET status = 'skipped', next_retry_at = NULL WHERE id = $1",
            )
            .bind(history_id)
            .execute(pool)
            .await?;
            return Ok(());
        }
        let result = create_dispatcher(integration.provider_type, smtp)
            .send(&integration, &rule_channel.routing_override, payload)
            .await;
        let attempt_count = next_attempt_count(previous_attempt_count);

        if !result.success {
            crate::telemetry::Counters::global()
                .alert_failed(&integration.provider_type.to_string());
        }
        if result.success {
            sqlx::query(
                "UPDATE alert_history SET status = 'sent', sent_at = CURRENT_TIMESTAMP, http_status_code = $2 WHERE id = $1",
            )
            .bind(history_id)
            .bind(result.http_status.map(|s| s as i32))
            .execute(pool)
            .await?;
            sqlx::query(
                "UPDATE alert_integrations SET last_success_at = CURRENT_TIMESTAMP, failure_count = 0 WHERE id = $1",
            )
            .bind(integration.id)
            .execute(pool)
            .await?;
        } else if attempt_count >= max_retries {
            sqlx::query(
                "UPDATE alert_history SET status = 'failed', attempt_count = $2, error_message = $3, http_status_code = $4 WHERE id = $1",
            )
            .bind(history_id)
            .bind(attempt_count)
            .bind(&result.error_message)
            .bind(result.http_status.map(|s| s as i32))
            .execute(pool)
            .await?;
        } else {
            let delay_secs = retry_delay(attempt_count, history_id);
            let next_retry = Utc::now() + Duration::seconds(delay_secs);
            sqlx::query(
                "UPDATE alert_history SET status = 'pending', attempt_count = $2, error_message = $3, http_status_code = $4, next_retry_at = $5 WHERE id = $1",
            )
            .bind(history_id)
            .bind(attempt_count)
            .bind(&result.error_message)
            .bind(result.http_status.map(|s| s as i32))
            .bind(next_retry)
            .execute(pool)
            .await?;
        }

        if !result.success {
            sqlx::query(
                "UPDATE alert_integrations SET last_failure_at = CURRENT_TIMESTAMP, last_failure_message = $2, failure_count = failure_count + 1 WHERE id = $1",
            )
            .bind(integration.id)
            .bind(&result.error_message)
            .execute(pool)
            .await?;
        }

        Ok(())
    }

    /// Lists alert history for a project
    /// A project's deliveries, newest first; with `rule_id`, only that rule's.
    pub async fn list_history(
        pool: &DbPool,
        project_id: i32,
        rule_id: Option<i32>,
        limit: i64,
    ) -> AppResult<Vec<AlertHistory>> {
        let history = sqlx::query_as::<_, AlertHistory>(
            r#"
            SELECT id, alert_rule_id, integration_id, issue_id, project_id,
                   alert_type, channel_type, channel_name, payload, status,
                   attempt_count, next_retry_at, error_message,
                   http_status_code, idempotency_key, created_at, sent_at
            FROM alert_history
            WHERE project_id = $1 AND ($2 IS NULL OR alert_rule_id = $2)
            ORDER BY created_at DESC
            LIMIT $3
            "#,
        )
        .bind(project_id)
        .bind(rule_id)
        .bind(limit)
        .fetch_all(pool)
        .await?;

        Ok(history)
    }

    /// Deliveries per UTC day over the `days` days up to `now`, oldest first,
    /// the empty days included; with `rule_id`, only that rule's.
    pub async fn history_by_day(
        pool: &DbPool,
        project_id: i32,
        rule_id: Option<i32>,
        days: i64,
        now: DateTime<Utc>,
    ) -> AppResult<Vec<AlertHistoryDay>> {
        const DAY: i64 = 86_400;
        let first = now.timestamp().div_euclid(DAY) * DAY - (days - 1) * DAY;
        let epoch = crate::db::dialect::epoch("created_at");
        let sql = format!(
            "SELECT ({epoch} / {DAY}) * {DAY} AS day, status, COUNT(*) \
             FROM alert_history \
             WHERE project_id = $1 AND ($2 IS NULL OR alert_rule_id = $2) AND {epoch} >= $3 \
             GROUP BY day, status"
        );
        let rows: Vec<(i64, String, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(project_id)
            .bind(rule_id)
            .bind(first)
            .fetch_all(pool)
            .await?;

        let mut out: Vec<AlertHistoryDay> = (0..days)
            .map(|i| AlertHistoryDay {
                day: DateTime::from_timestamp(first + i * DAY, 0).unwrap_or_default(),
                sent: 0,
                failed: 0,
                skipped: 0,
            })
            .collect();
        for (day, status, count) in rows {
            let Some(bucket) = usize::try_from((day - first) / DAY)
                .ok()
                .and_then(|i| out.get_mut(i))
            else {
                continue;
            };
            match status.as_str() {
                "sent" => bucket.sent += count,
                "failed" => bucket.failed += count,
                "skipped" => bucket.skipped += count,
                _ => {}
            }
        }
        Ok(out)
    }

    /// Atomically leases due pending history rows for dispatch.
    ///
    /// Each returned row had its `next_retry_at` pushed into the future in the
    /// same statement that selected it, so a concurrent claimer (another worker
    /// tick, or another server process sharing the database) cannot pick up the
    /// same row and double-deliver the alert.
    pub async fn claim_due_retries(
        pool: &DbPool,
        max_retries: i32,
        limit: i64,
    ) -> AppResult<Vec<AlertHistory>> {
        #[cfg(feature = "postgres")]
        let claimed: Vec<AlertHistory> = sqlx::query_as(
            r#"
            UPDATE alert_history
            SET next_retry_at = CURRENT_TIMESTAMP + ($3 * INTERVAL '1 second')
            WHERE id IN (
                SELECT id FROM alert_history
                WHERE status = 'pending'
                  AND (next_retry_at IS NULL OR next_retry_at <= CURRENT_TIMESTAMP)
                  AND attempt_count < $1
                ORDER BY next_retry_at
                LIMIT $2
                FOR UPDATE SKIP LOCKED
            )
              AND status = 'pending'
              AND (next_retry_at IS NULL OR next_retry_at <= CURRENT_TIMESTAMP)
            RETURNING id, alert_rule_id, integration_id, issue_id, project_id,
                      alert_type, channel_type, channel_name, payload, status,
                      attempt_count, next_retry_at, error_message,
                      http_status_code, idempotency_key, created_at, sent_at
            "#,
        )
        .bind(max_retries)
        .bind(limit)
        .bind(RETRY_CLAIM_LEASE_SECS)
        .fetch_all(pool)
        .await?;

        #[cfg(feature = "sqlite")]
        let claimed: Vec<AlertHistory> = sqlx::query_as(
            r#"
            UPDATE alert_history
            SET next_retry_at = datetime('now', '+' || $3 || ' seconds')
            WHERE id IN (
                SELECT id FROM alert_history
                WHERE status = 'pending'
                  AND (next_retry_at IS NULL OR datetime(next_retry_at) <= datetime('now'))
                  AND attempt_count < $1
                ORDER BY next_retry_at
                LIMIT $2
            )
            RETURNING id, alert_rule_id, integration_id, issue_id, project_id,
                      alert_type, channel_type, channel_name, payload, status,
                      attempt_count, next_retry_at, error_message,
                      http_status_code, idempotency_key, created_at, sent_at
            "#,
        )
        .bind(max_retries)
        .bind(limit)
        .bind(RETRY_CLAIM_LEASE_SECS)
        .fetch_all(pool)
        .await?;

        Ok(claimed)
    }

    /// Delivers the pending retries that are due.
    pub async fn process_retry_queue(
        pool: &DbPool,
        smtp: &SmtpSettings,
        max_retries: i32,
    ) -> AppResult<u32> {
        let pending = Self::claim_due_retries(pool, max_retries, 100).await?;

        let mut processed = 0u32;

        for history in pending {
            // Mark as failed if integration deleted
            if history.integration_id.is_none() {
                sqlx::query(
                    "UPDATE alert_history SET status = 'failed', error_message = 'Integration deleted' WHERE id = $1",
                )
                .bind(history.id)
                .execute(pool)
                .await?;
                processed += 1;
                continue;
            }

            let (Some(rule_id), Some(integration_id)) =
                (history.alert_rule_id, history.integration_id)
            else {
                sqlx::query(
                    "UPDATE alert_history SET status = 'failed', error_message = 'Alert rule deleted' WHERE id = $1",
                )
                .bind(history.id)
                .execute(pool)
                .await?;
                processed += 1;
                continue;
            };

            let channel: Option<AlertRuleChannel> = sqlx::query_as(
                "SELECT alert_rule_id, integration_id, routing_override FROM alert_rule_channels WHERE alert_rule_id = $1 AND integration_id = $2",
            )
            .bind(rule_id)
            .bind(integration_id)
            .fetch_optional(pool)
            .await?;
            let Some(channel) = channel else {
                sqlx::query(
                    "UPDATE alert_history SET status = 'failed', error_message = 'Alert channel deleted' WHERE id = $1",
                )
                .bind(history.id)
                .execute(pool)
                .await?;
                processed += 1;
                continue;
            };

            if let Err(e) =
                Self::dispatch_existing_history(pool, smtp, &history, &channel, max_retries).await
            {
                log::error!("Failed to retry alert history {}: {}", history.id, e);
            }

            processed += 1;
        }

        Ok(processed)
    }
}

fn retry_delay(attempt_count: i32, history_id: i64) -> i64 {
    let exponent = attempt_count.saturating_sub(1).clamp(0, 6) as u32;
    let base = 60 * 2_i64.pow(exponent);
    let jitter = history_id.rem_euclid(30);
    std::cmp::min(base + jitter, 3600)
}

fn next_attempt_count(previous: i32) -> i32 {
    previous.max(0).saturating_add(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_issue_url_uses_numeric_project_id_not_slug() {
        let url = AlertService::build_issue_url("http://localhost:3000", 42, uuid::Uuid::nil());
        assert!(
            url.contains("/projects/42/"),
            "URL must use numeric project id, got: {}",
            url
        );
    }

    #[test]
    fn event_alert_id_is_stable_across_retries() {
        let event_id = Uuid::nil();
        assert_eq!(
            event_alert_id(1, event_id, &AlertType::NewIssue),
            event_alert_id(1, event_id, &AlertType::NewIssue)
        );
        assert_ne!(
            event_alert_id(1, event_id, &AlertType::NewIssue),
            event_alert_id(1, event_id, &AlertType::Regression)
        );
        assert_ne!(
            event_alert_id(1, event_id, &AlertType::NewIssue),
            event_alert_id(2, event_id, &AlertType::NewIssue)
        );
    }

    #[test]
    fn alert_payload_round_trips_for_retry_storage() {
        let stored = json!({
            "alert_id": "alert-1", "alert_type": "new_issue",
            "triggered_at": "2026-08-21T10:00:00Z",
            "project": {"id": 1, "name": "Project", "slug": "project"},
            "issue": {"id": Uuid::new_v4().to_string(), "short_id": "PROJECT-1",
                "title": "Issue", "level": "error", "first_seen": "2026-08-21T10:00:00Z",
                "last_seen": "2026-08-21T10:00:00Z", "event_count": 1},
            "issue_url": "http://localhost/issues/1", "actor": "Rustrak"
        });
        // A retry queued before alerts named their event still sends.
        let legacy: AlertPayload = serde_json::from_value(stored.clone()).unwrap();
        assert_eq!(legacy.event.id, "");

        let mut stored = stored;
        stored["event"] = json!({"id": "a".repeat(32), "url": "http://localhost/events/a"});
        let payload: AlertPayload = serde_json::from_value(stored.clone()).unwrap();
        assert_eq!(serde_json::to_value(payload).unwrap(), stored);
    }

    #[test]
    fn retry_delay_is_bounded_for_large_attempt_counts() {
        assert_eq!(retry_delay(1, 0), 60);
        assert_eq!(retry_delay(1, 29), 89);
        assert_eq!(retry_delay(-1, 0), 60);
        assert_eq!(retry_delay(i32::MAX, i64::MAX), 3600);
    }

    #[test]
    fn next_attempt_count_is_bounded() {
        assert_eq!(next_attempt_count(-1), 1);
        assert_eq!(next_attempt_count(i32::MAX), i32::MAX);
    }
}
