//! Metric monitors (#613): Sentry's metric monitors over application
//! metrics. A threshold on a metric query, evaluated over its window as
//! often as Sentry's resolution for it says ([`resolution`]); crossing it
//! opens an issue through the regular digest, and going back resolves it,
//! as cron monitors do.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult, FieldErrorCode};
use crate::models::trace_metric::{MetricAggregate, MetricType};

/// The windows a monitor reads over, in minutes: Sentry's for trace metrics
/// (`snuba_query_validator.py`), which start at 5 so samples still on their
/// way in do not read as a drop.
pub const WINDOWS: [i64; 11] = [5, 10, 15, 30, 60, 120, 180, 240, 360, 720, 1440];

/// How often a window is read: Sentry's `get_alert_resolution`, every
/// minute up to half an hour, coarser for longer windows, which change
/// slowly and cost the most to read.
pub fn resolution(window_minutes: i64) -> chrono::Duration {
    chrono::Duration::minutes(match window_minutes {
        ..30 => 1,
        30..60 => 2,
        60..240 => 3,
        240..1440 => 5,
        _ => 15,
    })
}

/// Which side of the threshold is the problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum ThresholdComparison {
    Above,
    Below,
}

impl ThresholdComparison {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Above => "above",
            Self::Below => "below",
        }
    }

    pub fn breached(self, value: f64, threshold: f64) -> bool {
        match self {
            Self::Above => value > threshold,
            Self::Below => value < threshold,
        }
    }
}

/// Where a monitor stood at its last evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum MetricMonitorStatus {
    Ok,
    Triggered,
}

/// A monitor as the API reads and writes it: the query, the rule, and (read
/// only) where it stands.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MetricMonitor {
    pub id: uuid::Uuid,
    pub project_id: i32,
    pub name: String,
    pub metric_name: String,
    pub metric_type: MetricType,
    /// The metric's unit, `none` for samples sent without one; null reads
    /// any unit.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub metric_unit: Option<String>,
    pub aggregate: MetricAggregate,
    /// `key:value` attribute filters, all of which must hold.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub query: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub environment: Option<String>,
    pub window_minutes: i64,
    pub comparison: ThresholdComparison,
    pub threshold: f64,
    pub status: MetricMonitorStatus,
    /// The aggregate at the last evaluation; null before the first. A window
    /// with no samples reads 0 for a sum, a count or a rate, and null for
    /// the rest (min, max, avg, percentiles).
    #[cfg_attr(feature = "openapi", schema(required))]
    pub last_value: Option<f64>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub last_evaluated_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// What a monitor is: the body of a create, and of an update, which
/// replaces it whole.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MetricMonitorInput {
    pub name: String,
    pub metric_name: String,
    /// `counter`, `gauge` or `distribution`.
    #[cfg_attr(feature = "openapi", schema(value_type = MetricType))]
    pub metric_type: String,
    /// The metric's unit, `none` for samples sent without one; any unit if
    /// absent.
    #[serde(default)]
    pub metric_unit: Option<String>,
    /// One the metric type offers, as in the metrics timeseries.
    #[cfg_attr(feature = "openapi", schema(value_type = MetricAggregate))]
    pub aggregate: String,
    /// `key:value` attribute filters, space separated.
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub environment: Option<String>,
    /// 5, 10, 15, 30, 60, 120, 180, 240, 360, 720 or 1440.
    pub window_minutes: i64,
    /// `above` or `below`.
    #[cfg_attr(feature = "openapi", schema(value_type = ThresholdComparison))]
    pub comparison: String,
    pub threshold: f64,
}

/// [`MetricMonitorInput`] once every field is known good.
#[derive(Debug, Clone)]
pub struct ValidMonitor {
    pub name: String,
    pub metric_name: String,
    pub metric_type: MetricType,
    pub metric_unit: Option<String>,
    pub aggregate: MetricAggregate,
    pub query: Option<String>,
    pub environment: Option<String>,
    pub window_minutes: i64,
    pub comparison: ThresholdComparison,
    pub threshold: f64,
}

impl MetricMonitorInput {
    /// Refuses, naming the field, anything the evaluator could not run.
    pub fn validate(self) -> AppResult<ValidMonitor> {
        let invalid = |field: &str, message: String| {
            AppError::Validation(message).with_field(field, FieldErrorCode::Invalid)
        };
        let name = self.name.trim().to_string();
        if name.is_empty() {
            return Err(AppError::Validation("a monitor needs a name".into())
                .with_field("name", FieldErrorCode::Required));
        }
        let metric_name = self.metric_name.trim().to_string();
        if metric_name.is_empty() {
            return Err(AppError::Validation("a monitor needs a metric".into())
                .with_field("metric_name", FieldErrorCode::Required));
        }
        // Ingest stores names as Relay normalizes them: one it would rewrite
        // never matches a sample, and the editor cannot round-trip a `:`.
        if crate::models::trace_metric::normalize_name(&metric_name) != metric_name {
            return Err(invalid(
                "metric_name",
                "a metric name holds only letters, digits, `_` and `.`".into(),
            ));
        }
        let metric_type = MetricType::parse(&self.metric_type).map_err(|_| {
            invalid(
                "metric_type",
                format!("unknown metric type `{}`", self.metric_type),
            )
        })?;
        let aggregate = MetricAggregate::parse(&self.aggregate, metric_type)?;
        let query = self.query.filter(|q| !q.trim().is_empty());
        crate::services::trace_metric::parse_query(query.as_deref())?;
        if !WINDOWS.contains(&self.window_minutes) {
            return Err(invalid(
                "window_minutes",
                format!("the window is one of {WINDOWS:?} minutes"),
            ));
        }
        let comparison: ThresholdComparison = serde_json::from_value(serde_json::Value::from(
            self.comparison.as_str(),
        ))
        .map_err(|_| invalid("comparison", "the comparison is `above` or `below`".into()))?;
        if !self.threshold.is_finite() {
            return Err(invalid("threshold", "the threshold is a number".into()));
        }
        Ok(ValidMonitor {
            name,
            metric_name,
            metric_type,
            metric_unit: self
                .metric_unit
                .filter(|u| !u.is_empty())
                .map(|u| crate::protocol::clamp(&u, 32)),
            aggregate,
            query,
            environment: self
                .environment
                .filter(|e| !e.is_empty())
                .map(|e| crate::protocol::clamp(&e, 64)),
            window_minutes: self.window_minutes,
            comparison,
            threshold: self.threshold,
        })
    }
}

/// A monitor that just crossed its threshold: what the issue is opened with.
#[derive(Debug, Clone)]
pub struct MetricMonitorBreach {
    pub project_id: i32,
    pub monitor_id: uuid::Uuid,
    pub name: String,
    pub aggregate: MetricAggregate,
    pub metric_name: String,
    pub value: f64,
    pub comparison: ThresholdComparison,
    pub threshold: f64,
    pub window_minutes: i64,
    pub environment: Option<String>,
    pub occurred_at: DateTime<Utc>,
}

impl MetricMonitorBreach {
    /// One fingerprint per monitor: every breach of it lands in the same
    /// issue, reopened as a regression after a recovery.
    pub fn fingerprint(monitor_id: uuid::Uuid) -> String {
        format!("metric-monitor:{monitor_id}")
    }

    /// "p95 of checkout.duration was 812.4, above 500 over the last 5 minutes"
    pub fn describe(&self) -> String {
        let aggregate = serde_json::to_value(self.aggregate)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        format!(
            "{aggregate} of {} was {}, {} {} over the last {} minutes",
            self.metric_name,
            round(self.value),
            self.comparison.as_str(),
            round(self.threshold),
            self.window_minutes,
        )
    }

    /// The synthetic error event that carries the breach through the regular
    /// digest: grouping, issue creation, regressions and alerts.
    pub fn to_event(&self, event_id: uuid::Uuid) -> serde_json::Value {
        serde_json::json!({
            "event_id": event_id.simple().to_string(),
            "timestamp": self.occurred_at.timestamp() as f64,
            "platform": "other",
            "level": "error",
            "environment": self.environment,
            "transaction": self.metric_name,
            "fingerprint": [Self::fingerprint(self.monitor_id)],
            "exception": {"values": [{
                "type": format!("Metric monitor: {}", self.name),
                "value": self.describe(),
                "mechanism": {"type": "metric_monitor", "handled": false},
            }]},
            "tags": {
                "metric_monitor.id": self.monitor_id.to_string(),
                "metric.name": self.metric_name,
            },
        })
    }
}

/// A value as a reader reads it: at most two decimals, none when whole.
fn round(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    if rounded.fract() == 0.0 {
        format!("{rounded:.0}")
    } else {
        format!("{rounded}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_metric_name_ingest_would_never_store_is_refused() {
        let input = |metric_name: &str| -> MetricMonitorInput {
            serde_json::from_value(serde_json::json!({
                "name": "Cache",
                "metric_name": metric_name,
                "metric_type": "counter",
                "aggregate": "sum",
                "window_minutes": 5,
                "comparison": "above",
                "threshold": 1,
            }))
            .unwrap()
        };
        assert!(input("cache.hit_rate").validate().is_ok());
        // The editor reads `counter:cache:hit` as the metric `cache` in `hit`.
        assert!(input("cache:hit").validate().is_err());
        assert!(input("jobs processed").validate().is_err());
    }

    #[test]
    fn a_breach_reads_as_a_sentence() {
        let breach = MetricMonitorBreach {
            project_id: 1,
            monitor_id: uuid::Uuid::nil(),
            name: "Slow checkout".into(),
            aggregate: MetricAggregate::P95,
            metric_name: "checkout.duration".into(),
            value: 812.4123,
            comparison: ThresholdComparison::Above,
            threshold: 500.0,
            window_minutes: 5,
            environment: None,
            occurred_at: Utc::now(),
        };
        assert_eq!(
            breach.describe(),
            "p95 of checkout.duration was 812.41, above 500 over the last 5 minutes"
        );
    }

    #[test]
    fn a_window_is_read_as_often_as_sentry_reads_it() {
        for (window, minutes) in [
            (5, 1),
            (15, 1),
            (30, 2),
            (60, 3),
            (180, 3),
            (240, 5),
            (720, 5),
            (1440, 15),
        ] {
            assert_eq!(
                resolution(window),
                chrono::Duration::minutes(minutes),
                "{window}"
            );
        }
    }

    #[test]
    fn a_threshold_is_crossed_strictly() {
        assert!(ThresholdComparison::Above.breached(5.1, 5.0));
        assert!(!ThresholdComparison::Above.breached(5.0, 5.0));
        assert!(ThresholdComparison::Below.breached(4.9, 5.0));
        assert!(!ThresholdComparison::Below.breached(5.0, 5.0));
    }
}
