//! Uptime monitors: CRUD, the checks the server runs and their incidents.
//!
//! Mirrors Sentry's `uptime/` app: the checks are what its `uptime-checker`
//! service does, and the thresholds are its `UptimeDetectorHandler`'s.

use chrono::{DateTime, Duration, Utc};
use futures_util::StreamExt;
use sqlx::types::Json;
use uuid::Uuid;

use crate::db::{Db, DbPool, begin_write};
use crate::error::{AppError, AppResult, FieldErrorCode};
use crate::models::monitor::{MAX_ENVIRONMENT_LENGTH, validate_monitor_name};
use crate::models::uptime::{
    Assertion, CreateUptimeMonitor, UpdateUptimeMonitor, UptimeCheckResponse, UptimeConfig,
    UptimeFailure, UptimeMonitorResponse, UptimeMonitorStatus, UptimeStatus,
};
use crate::services::{egress, hash_grouping_key};

type Tx<'a> = sqlx::Transaction<'a, Db>;

const DEFAULT_ENVIRONMENT: &str = "production";
/// Checks in flight at once.
const MAX_CONCURRENT_CHECKS: usize = 32;
/// Redirects followed, reqwest's default as in Sentry's `uptime-checker`.
const MAX_REDIRECTS: usize = 10;
const USER_AGENT: &str = "RustrakUptimeBot/1.0 (+https://rustrak.dev)";

/// What one request found: Sentry's `CheckResult`.
struct CheckOutcome {
    /// `None` is a success.
    failure: Option<(&'static str, String)>,
    http_status_code: Option<i32>,
    duration_ms: i64,
    trace_id: String,
}

/// A redirect to another origin of a check that carries configured headers.
#[derive(Debug)]
struct CrossOrigin;

impl std::fmt::Display for CrossOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Redirected to another origin, where the configured headers are not sent")
    }
}

impl std::error::Error for CrossOrigin {}

/// Scheme, host and port: where a request goes.
fn origin(url: &url::Url) -> (&str, Option<&str>, Option<u16>) {
    (url.scheme(), url.host_str(), url.port_or_known_default())
}

/// The clients every check goes through. `private` lets them reach loopback
/// and private networks, unlike alerts (#504): watching the services on its
/// own network is what a self-hosted monitor is for. Cloud metadata is never
/// reached, and no part of an answer is kept beyond its status.
///
/// Redirects are followed, up to ten. A check with configured headers
/// (often credentials) stops at a redirect to another origin instead:
/// reqwest drops only the standard sensitive headers there, not custom ones.
fn http_client(same_origin_only: bool, private: bool) -> &'static reqwest::Client {
    static CLIENTS: [std::sync::OnceLock<reqwest::Client>; 4] =
        [const { std::sync::OnceLock::new() }; 4];
    CLIENTS[usize::from(same_origin_only) * 2 + usize::from(private)].get_or_init(|| {
        egress::client_builder()
            .user_agent(USER_AGENT)
            .dns_resolver(std::sync::Arc::new(egress::Resolver(if private {
                || true
            } else {
                || false
            })))
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                let first = attempt.previous().first().map(origin);
                // `previous` holds the original URL too: ten redirects make
                // it eleven long, as `Policy::limited(10)` counts.
                if attempt.previous().len() > MAX_REDIRECTS {
                    attempt.error("Too many redirects")
                } else if same_origin_only && first != Some(origin(attempt.url())) {
                    attempt.error(CrossOrigin)
                } else if let Err(refused) = egress::check_url(attempt.url(), private) {
                    attempt.error(refused)
                } else {
                    attempt.follow()
                }
            }))
            .no_proxy()
            .build()
            .expect("the uptime HTTP client could not be built")
    })
}

/// Requests the URL once, as Sentry's `uptime-checker` does: the configured
/// method, headers and body, a `sentry-trace` header, and a 2xx answer within
/// the timeout counts as up.
async fn perform(config: &UptimeConfig, private: bool) -> CheckOutcome {
    let trace_id = Uuid::new_v4().simple().to_string();
    let span_id = &Uuid::new_v4().simple().to_string()[..16];
    let sampled = if config.trace_sampling { 1 } else { 0 };
    let started = std::time::Instant::now();
    let outcome = |failure, http_status_code| CheckOutcome {
        failure,
        http_status_code,
        duration_ms: started.elapsed().as_millis() as i64,
        trace_id: trace_id.clone(),
    };

    let url = match url::Url::parse(&config.url) {
        Ok(url) => url,
        Err(e) => return outcome(Some(("failure", e.to_string())), None),
    };
    if let Err(refused) = egress::check_url(&url, private) {
        return outcome(Some(("connection_error", refused.to_string())), None);
    }
    let mut request = http_client(!config.headers.is_empty(), private)
        .request(config.method.as_reqwest(), url)
        .timeout(std::time::Duration::from_millis(config.timeout_ms as u64))
        .header("sentry-trace", format!("{trace_id}-{span_id}-{sampled}"));
    for (name, value) in &config.headers {
        request = request.header(name, value);
    }
    if let Some(body) = &config.body {
        request = request.body(body.clone());
    }
    match request.send().await {
        Ok(response) => {
            let code = response.status().as_u16();
            let failure = match &config.assertion {
                None => (!response.status().is_success())
                    .then(|| ("failure", format!("Got non 2xx status: {code}"))),
                Some(assertion) => assert(assertion, response).await,
            };
            outcome(failure, Some(code as i32))
        }
        Err(e) => outcome(Some(classify(&e)), None),
    }
}

/// The uptime-checker's `MAX_BODY_BYTES`: the most of a body an assertion
/// reads. A larger one is cut, so a JSON one no longer parses.
const MAX_BODY_BYTES: usize = 10_000;

/// Sentry's checker on a response with an assertion: the reason it fails,
/// if it does. The body is read only for a `json_path`, within the
/// request's timeout.
async fn assert(
    assertion: &Assertion,
    mut response: reqwest::Response,
) -> Option<(&'static str, String)> {
    let mut body = Vec::new();
    if assertion.requires_body() {
        while body.len() <= MAX_BODY_BYTES {
            match response.chunk().await {
                Ok(Some(chunk)) => body.extend_from_slice(&chunk),
                // A body that stops early is evaluated as far as it got.
                Ok(None) | Err(_) => break,
            }
        }
        // The checker keeps the chunk that crossed the limit; cutting there
        // makes the limit the same whatever the chunks' sizes.
        body.truncate(MAX_BODY_BYTES);
    }
    match assertion.eval(response.status().as_u16(), response.headers(), &body) {
        Ok(Ok(())) => None,
        Ok(Err(decided_by)) => Some((
            "failure",
            format!(
                "Assertion failed: {}",
                serde_json::to_string(&decided_by.root).unwrap_or_default()
            ),
        )),
        Err(e) => Some(("assertion_evaluation_error", e)),
    }
}

/// Sentry's `CheckStatusReasonType` for a request that got no answer.
fn classify(e: &reqwest::Error) -> (&'static str, String) {
    if let Some(refused) = egress::Refused::find(e) {
        return ("connection_error", refused.to_string());
    }
    let mut source = std::error::Error::source(e);
    while let Some(err) = source {
        if err.is::<CrossOrigin>() {
            return ("redirect_error", CrossOrigin.to_string());
        }
        source = err.source();
    }
    if e.is_timeout() {
        return ("timeout", "Request timed out".to_string());
    }
    if e.is_redirect() {
        return ("redirect_error", "Too many redirects".to_string());
    }
    let mut chain = String::new();
    let mut source = std::error::Error::source(e);
    while let Some(err) = source {
        chain.push_str(&err.to_string());
        chain.push_str(": ");
        source = err.source();
    }
    let chain = chain.trim_end_matches(": ").to_string();
    let lower = chain.to_lowercase();
    if lower.contains("dns") || lower.contains("failed to lookup") {
        ("dns_error", chain)
    } else if lower.contains("certificate") || lower.contains("tls") {
        ("tls_error", chain)
    } else if e.is_connect() {
        ("connection_error", chain)
    } else {
        (
            "failure",
            if chain.is_empty() {
                e.to_string()
            } else {
                chain
            },
        )
    }
}

#[derive(sqlx::FromRow)]
struct DueRow {
    id: Uuid,
    project_id: i32,
    environment: String,
    config: Json<UptimeConfig>,
    next_check_at: Option<DateTime<Utc>>,
}

#[derive(sqlx::FromRow)]
struct MonitorRow {
    id: Uuid,
    name: String,
    environment: String,
    config: Json<UptimeConfig>,
    status: String,
    uptime_status: String,
    next_check_at: Option<DateTime<Utc>>,
    last_checked_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

impl From<MonitorRow> for UptimeMonitorResponse {
    fn from(row: MonitorRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            environment: row.environment,
            status: UptimeMonitorStatus::parse(&row.status),
            uptime_status: UptimeStatus::parse(&row.uptime_status),
            // Header values are secrets: no response returns them.
            config: row.config.0.masked(),
            next_check_at: row.next_check_at,
            last_checked_at: row.last_checked_at,
            created_at: row.created_at,
        }
    }
}

fn validate_environment(environment: &str) -> AppResult<String> {
    let environment = environment.trim();
    if environment.is_empty() || environment.chars().count() > MAX_ENVIRONMENT_LENGTH {
        return Err(AppError::Validation(format!(
            "Environment must be 1 to {MAX_ENVIRONMENT_LENGTH} characters"
        ))
        .with_field("environment", FieldErrorCode::Invalid));
    }
    Ok(environment.to_string())
}

fn not_found(id: Uuid) -> AppError {
    AppError::NotFound(format!("Uptime monitor {id} not found"))
}

pub struct UptimeService;

impl UptimeService {
    pub async fn list(pool: &DbPool, project_id: i32) -> AppResult<Vec<UptimeMonitorResponse>> {
        let rows = sqlx::query_as::<_, MonitorRow>(
            "SELECT id, name, environment, config, status, uptime_status, next_check_at, last_checked_at, created_at FROM uptime_monitors WHERE project_id = $1 ORDER BY name, id",
        )
        .bind(project_id)
        .fetch_all(pool)
        .await?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    pub async fn get(pool: &DbPool, project_id: i32, id: Uuid) -> AppResult<UptimeMonitorResponse> {
        Ok(Self::row(pool, project_id, id).await?.into())
    }

    /// The stored monitor, its secrets unmasked.
    async fn row(pool: &DbPool, project_id: i32, id: Uuid) -> AppResult<MonitorRow> {
        sqlx::query_as::<_, MonitorRow>(
            "SELECT id, name, environment, config, status, uptime_status, next_check_at, last_checked_at, created_at FROM uptime_monitors WHERE project_id = $1 AND id = $2",
        )
        .bind(project_id)
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| not_found(id))
    }

    /// Creates a monitor. Its first check runs on the runner's next tick.
    pub async fn create(
        pool: &DbPool,
        project_id: i32,
        input: CreateUptimeMonitor,
    ) -> AppResult<UptimeMonitorResponse> {
        let name = validate_monitor_name(&input.name)?;
        let environment =
            validate_environment(input.environment.as_deref().unwrap_or(DEFAULT_ENVIRONMENT))?;
        let config = input
            .config
            .validate(None)
            .map_err(|e| e.with_field("config", FieldErrorCode::Invalid))?;
        let now = Utc::now();
        let row = sqlx::query_as::<_, MonitorRow>(
            r#"
            INSERT INTO uptime_monitors
                (id, project_id, name, environment, config, status, uptime_status,
                 next_check_at, created_at)
            VALUES ($1, $2, $3, $4, $5, 'active', 'ok', $6, $6)
            RETURNING id, name, environment, config, status, uptime_status, next_check_at, last_checked_at, created_at
            "#,
        )
        .bind(Uuid::new_v4())
        .bind(project_id)
        .bind(&name)
        .bind(&environment)
        .bind(Json(&config))
        .bind(now)
        .fetch_one(pool)
        .await?;
        Ok(row.into())
    }

    /// Renames, reconfigures, enables or disables a monitor. Enabling it runs
    /// a check on the next tick.
    pub async fn update(
        pool: &DbPool,
        project_id: i32,
        id: Uuid,
        input: UpdateUptimeMonitor,
    ) -> AppResult<UptimeMonitorResponse> {
        let current = Self::row(pool, project_id, id).await?;
        let current_status = UptimeMonitorStatus::parse(&current.status);
        let name = match input.name {
            Some(name) => validate_monitor_name(&name)?,
            None => current.name,
        };
        let environment = match input.environment {
            Some(environment) => validate_environment(&environment)?,
            None => current.environment,
        };
        let old_interval = current.config.0.interval_seconds;
        let config = match input.config {
            Some(config) => config
                .validate(Some(&current.config.0))
                .map_err(|e| e.with_field("config", FieldErrorCode::Invalid))?,
            None => current.config.0,
        };
        let status = input.status.unwrap_or(current_status);
        // Enabled again, or on another interval: check at the next tick
        // rather than wait out the old schedule.
        let next_check_at = match (current_status, status) {
            (UptimeMonitorStatus::Disabled, UptimeMonitorStatus::Active) => Some(Utc::now()),
            (_, UptimeMonitorStatus::Active) if config.interval_seconds != old_interval => {
                Some(Utc::now())
            }
            _ => current.next_check_at,
        };
        let row = sqlx::query_as::<_, MonitorRow>(
            r#"
            UPDATE uptime_monitors
            SET name = $3, environment = $4, config = $5, status = $6, next_check_at = $7
            WHERE project_id = $1 AND id = $2
            RETURNING id, name, environment, config, status, uptime_status, next_check_at, last_checked_at, created_at
            "#,
        )
        .bind(project_id)
        .bind(id)
        .bind(&name)
        .bind(&environment)
        .bind(Json(&config))
        .bind(status.as_str())
        .bind(next_check_at)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| not_found(id))?;
        Ok(row.into())
    }

    /// Deletes a monitor and its checks. Its issues stay.
    pub async fn delete(pool: &DbPool, project_id: i32, id: Uuid) -> AppResult<()> {
        let done = sqlx::query("DELETE FROM uptime_monitors WHERE project_id = $1 AND id = $2")
            .bind(project_id)
            .bind(id)
            .execute(pool)
            .await?;
        if done.rows_affected() == 0 {
            return Err(not_found(id));
        }
        Ok(())
    }
}

impl UptimeService {
    /// Runs every check due at `now`, at most [`MAX_CONCURRENT_CHECKS`] at
    /// once, handing each failure to `report` as soon as its check is
    /// recorded rather than after the whole batch. Returns how many checks
    /// ran and how many failures were reported. `private` is
    /// `Config::uptime_allow_private_networks`.
    pub async fn run_due<F, Fut>(
        pool: &DbPool,
        now: DateTime<Utc>,
        private: bool,
        mut report: F,
    ) -> AppResult<(usize, usize)>
    where
        F: FnMut(UptimeFailure) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let due = sqlx::query_as::<_, DueRow>(
            r#"
            SELECT id, project_id, environment, config, next_check_at
            FROM uptime_monitors
            WHERE status = 'active' AND next_check_at <= $1
            "#,
        )
        .bind(now)
        .fetch_all(pool)
        .await?;
        // The probes run in their own task and hand their results over a
        // channel: recording and reporting one never pauses the others,
        // whose timers would otherwise expire unpolled as false timeouts.
        let (sender, mut results) = tokio::sync::mpsc::unbounded_channel();
        let probes = pool.clone();
        let driver = tokio::spawn(async move {
            futures_util::stream::iter(due)
                .map(|monitor| {
                    let pool = probes.clone();
                    async move {
                        // A monitor disabled or deleted while it waited for a slot
                        // is not requested.
                        let still_active = match sqlx::query_scalar::<_, String>(
                            "SELECT status FROM uptime_monitors WHERE id = $1",
                        )
                        .bind(monitor.id)
                        .fetch_optional(&pool)
                        .await
                        {
                            Ok(status) => status.is_some_and(|s| s == "active"),
                            // Left due: the next tick tries it again.
                            Err(e) => {
                                log::error!("Uptime check of monitor {} skipped: {e}", monitor.id);
                                false
                            }
                        };
                        let outcome = match still_active {
                            true => Some(perform(&monitor.config.0, private).await),
                            false => None,
                        };
                        (monitor, outcome)
                    }
                })
                .buffer_unordered(MAX_CONCURRENT_CHECKS)
                .for_each(|result| {
                    let _ = sender.send(result);
                    std::future::ready(())
                })
                .await;
        });
        let (mut ran, mut reported) = (0, 0);
        while let Some((monitor, outcome)) = results.recv().await {
            let Some(outcome) = outcome else { continue };
            ran += 1;
            // Each check commits on its own, so one whose monitor was deleted
            // mid-request is logged and skipped.
            match record(pool, &monitor, outcome, now).await {
                Ok(Some(failure)) => {
                    report(failure).await;
                    reported += 1;
                }
                Ok(None) => {}
                Err(e) => log::error!("Uptime check of monitor {} not recorded: {e}", monitor.id),
            }
        }

        if let Err(e) = driver.await {
            log::error!("Uptime probes stopped: {e}");
        }
        Ok((ran, reported))
    }
}

/// Stores a check, schedules the next one and applies the thresholds.
async fn record(
    pool: &DbPool,
    monitor: &DueRow,
    outcome: CheckOutcome,
    now: DateTime<Utc>,
) -> AppResult<Option<UptimeFailure>> {
    let config = &monitor.config.0;
    let interval = Duration::seconds(config.interval_seconds as i64);
    let scheduled_at = monitor.next_check_at.unwrap_or(now);
    // When it ran: a check that waited for a slot ran after the tick.
    let checked_at = now.max(Utc::now());
    // After downtime, resume from this tick instead of replaying every slot
    // missed. The tick, not the wall clock: the scheduler's clock is whole
    // minutes, and a next time a few seconds past one would skip a tick.
    let next = Some(scheduled_at + interval)
        .filter(|next| *next > now)
        .unwrap_or(now + interval);
    let (reason_type, reason) = match &outcome.failure {
        Some((kind, reason)) => (Some(*kind), Some(reason.clone())),
        None => (None, None),
    };

    let mut tx = begin_write(pool).await?;
    sqlx::query(
        r#"
        INSERT INTO uptime_checks (
            id, project_id, monitor_id, status, status_reason_type, status_reason,
            http_status_code, duration_ms, trace_id, scheduled_at, created_at
        ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
        "#,
    )
    .bind(Uuid::new_v4())
    .bind(monitor.project_id)
    .bind(monitor.id)
    .bind(if outcome.failure.is_some() {
        "failure"
    } else {
        "success"
    })
    .bind(reason_type)
    .bind(&reason)
    .bind(outcome.http_status_code)
    .bind(outcome.duration_ms)
    .bind(&outcome.trace_id)
    .bind(scheduled_at)
    .bind(checked_at)
    .execute(&mut *tx)
    .await?;
    // The streaks live on the monitor, so storage retention deleting old
    // checks never shortens one.
    let failed = reason.is_some();
    let (uptime_status, failures, successes): (String, i32, i32) = sqlx::query_as(
        r#"
        UPDATE uptime_monitors SET last_checked_at = $2, next_check_at = $3,
            consecutive_failures = CASE WHEN $4 THEN consecutive_failures + 1 ELSE 0 END,
            consecutive_successes = CASE WHEN $4 THEN 0 ELSE consecutive_successes + 1 END
        WHERE id = $1
        RETURNING uptime_status, consecutive_failures, consecutive_successes
        "#,
    )
    .bind(monitor.id)
    .bind(checked_at)
    .bind(next)
    .bind(failed)
    .fetch_one(&mut *tx)
    .await?;

    let report = |reason: String| UptimeFailure {
        project_id: monitor.project_id,
        monitor_id: monitor.id,
        url: config.url.clone(),
        environment: monitor.environment.clone(),
        reason,
        occurred_at: checked_at,
    };
    let failure = match (UptimeStatus::parse(&uptime_status), reason) {
        (UptimeStatus::Ok, Some(reason)) => {
            if failures as u32 >= config.downtime_threshold {
                set_uptime_status(&mut tx, monitor.id, UptimeStatus::Failed).await?;
                Some(report(reason))
            } else {
                None
            }
        }
        // One event per outage, as Sentry's detector sends one occurrence
        // when it goes down: its issue is kept out of resolution by age
        // (`UPTIME_ISSUE_TYPE`), so nothing needs to keep it fresh.
        (UptimeStatus::Failed, Some(_)) => None,
        (UptimeStatus::Failed, None) => {
            if successes as u32 >= config.recovery_threshold {
                set_uptime_status(&mut tx, monitor.id, UptimeStatus::Ok).await?;
                resolve_issue(&mut tx, monitor.project_id, monitor.id).await?;
            }
            None
        }
        // Already up: a failure digested after the recovery (a replay) can
        // have left the issue open; close it, as a cron monitor does.
        (UptimeStatus::Ok, None) => {
            resolve_issue(&mut tx, monitor.project_id, monitor.id).await?;
            None
        }
    };
    tx.commit().await?;
    Ok(failure)
}

async fn set_uptime_status(
    tx: &mut Tx<'_>,
    monitor_id: Uuid,
    status: UptimeStatus,
) -> AppResult<()> {
    sqlx::query("UPDATE uptime_monitors SET uptime_status = $2 WHERE id = $1")
        .bind(monitor_id)
        .bind(status.as_str())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Resolves the monitor's issue, as Sentry resolves the uptime issue when the
/// detector goes back to OK.
async fn resolve_issue(tx: &mut Tx<'_>, project_id: i32, monitor_id: Uuid) -> AppResult<()> {
    let key_hash = hash_grouping_key(&UptimeFailure::fingerprint(monitor_id));
    sqlx::query(
        r#"
        UPDATE issues SET status = 'resolved', substatus = NULL, status_details = '{}'
        WHERE status = 'unresolved' AND id IN (
            SELECT issue_id FROM groupings WHERE project_id = $1 AND grouping_key_hash = $2
        )
        "#,
    )
    .bind(project_id)
    .bind(key_hash)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

impl UptimeService {
    /// A monitor's checks, newest first, with their total.
    pub async fn list_checks(
        pool: &DbPool,
        project_id: i32,
        id: Uuid,
        page: i64,
        per_page: i64,
    ) -> AppResult<(Vec<UptimeCheckResponse>, i64)> {
        Self::get(pool, project_id, id).await?;
        let total: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM uptime_checks WHERE monitor_id = $1")
                .bind(id)
                .fetch_one(pool)
                .await?;
        let rows = sqlx::query_as::<_, UptimeCheckResponse>(
            r#"
            SELECT id, status, status_reason_type, status_reason, http_status_code,
                   duration_ms, trace_id, scheduled_at, created_at
            FROM uptime_checks WHERE monitor_id = $1
            ORDER BY created_at DESC, id DESC
            LIMIT $2 OFFSET $3
            "#,
        )
        .bind(id)
        .bind(per_page)
        .bind(crate::pagination::offset(page.max(1), per_page))
        .fetch_all(pool)
        .await?;
        Ok((rows, total))
    }
}
