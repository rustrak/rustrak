//! Application metric model (Sentry "trace_metric" item type).
//!
//! Metrics arrive batched inside an item container
//! (`{"version":2,"items":[TraceMetric, ...]}`). [`TraceMetricContainer::parse`]
//! expands it into the individual [`TraceMetricItem`]s Relay would store,
//! validated and normalized as `TraceMetricsProcessor` does
//! (relay-server/src/processing/trace_metrics/). Each one is a sample: SDKs
//! batch metrics, they never pre-aggregate them.

use crate::error::{AppError, AppResult, FieldErrorCode};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Relay's `MetricType`. An unknown type is `InvalidTraceMetric`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum MetricType {
    Counter,
    Gauge,
    Distribution,
}

impl MetricType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Counter => "counter",
            Self::Gauge => "gauge",
            Self::Distribution => "distribution",
        }
    }

    /// The `type` query parameter, or a field error on `type`.
    pub fn parse(s: &str) -> AppResult<Self> {
        serde_json::from_value(serde_json::Value::from(s)).map_err(|_| {
            AppError::Validation(format!("unknown metric type `{s}`"))
                .with_field("type", FieldErrorCode::Invalid)
        })
    }
}

/// How a metric's samples are folded into one value per bucket: Sentry's
/// Explore → Metrics aggregations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum MetricAggregate {
    Sum,
    PerSecond,
    PerMinute,
    Min,
    Max,
    Avg,
    Count,
    P50,
    P75,
    P90,
    P95,
    P99,
}

impl MetricAggregate {
    /// The `aggregate` query parameter for a metric of `ty`, or a field error
    /// on `aggregate`. Sentry offers counters `sum` and the rates, gauges
    /// everything but the percentiles, distributions everything.
    pub fn parse(s: &str, ty: MetricType) -> AppResult<Self> {
        use MetricAggregate::*;
        let invalid = || {
            AppError::Validation(format!("`{s}` is not an aggregate of a {}", ty.as_str()))
                .with_field("aggregate", FieldErrorCode::Invalid)
        };
        let aggregate: Self =
            serde_json::from_value(serde_json::Value::from(s)).map_err(|_| invalid())?;
        let allowed = match ty {
            MetricType::Counter => matches!(aggregate, Sum | PerSecond | PerMinute),
            MetricType::Gauge => aggregate.quantile().is_none(),
            MetricType::Distribution => true,
        };
        if allowed {
            Ok(aggregate)
        } else {
            Err(invalid())
        }
    }

    /// A comma-separated list of [`Self::parse`]: Sentry draws several
    /// aggregates of one metric on one chart. Each must be the type's; a
    /// repeat is read once.
    pub fn parse_list(s: &str, ty: MetricType) -> AppResult<Vec<Self>> {
        let mut aggregates = Vec::new();
        for one in s.split(',') {
            let aggregate = Self::parse(one.trim(), ty)?;
            if !aggregates.contains(&aggregate) {
                aggregates.push(aggregate);
            }
        }
        Ok(aggregates)
    }

    /// The quantile of a percentile aggregate.
    pub fn quantile(self) -> Option<f64> {
        Some(match self {
            Self::P50 => 0.5,
            Self::P75 => 0.75,
            Self::P90 => 0.9,
            Self::P95 => 0.95,
            Self::P99 => 0.99,
            _ => return None,
        })
    }
}

/// One metric a project sends, as the metric picker lists it. A name sent
/// as two types is two metrics, as in Sentry.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MetricSummary {
    pub name: String,
    pub metric_type: MetricType,
    /// Its unit; null for samples sent without one. A name sent in two
    /// units is two metrics, as in Sentry.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub unit: Option<String>,
    /// Samples in the window.
    pub count: i64,
    /// The latest sample's timestamp.
    pub last_seen: DateTime<Utc>,
}

/// One bucket of a metric series.
#[derive(Debug, Serialize, PartialEq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MetricPoint {
    /// Where the bucket starts.
    pub bucket: DateTime<Utc>,
    /// The aggregate over the bucket's samples. A sum, count or rate of an
    /// empty bucket is 0; any other aggregate of one is null, a gap.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub value: Option<f64>,
}

/// One line of the chart: all the samples, or those of one group.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MetricSeries {
    /// The aggregate this line folds the samples into.
    pub aggregate: MetricAggregate,
    /// The `group_by` attribute's value; null for the samples without it,
    /// and for the one series of an ungrouped query.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub group: Option<String>,
    pub points: Vec<MetricPoint>,
}

/// A metric's aggregate over time.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MetricTimeseries {
    /// The buckets' width.
    pub interval_seconds: i64,
    /// One series, or with `group_by` the five groups with most samples.
    pub series: Vec<MetricSeries>,
}

/// Each of a metric's aggregates over the whole window, one row per group.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MetricAggregates {
    /// One row, or with `group_by` the groups with most samples, most first.
    pub rows: Vec<MetricAggregateRow>,
}

/// One group's aggregates.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MetricAggregateRow {
    /// The attribute's value; null for the samples without it, or with no
    /// `group_by`.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub group: Option<String>,
    /// One value per distinct aggregate requested, in the order each was
    /// first asked for: a repeat is read once.
    pub values: Vec<Option<f64>>,
}

/// A project's metrics at a glance: the window against the one before it,
/// the samples per bucket by type, and each metric's samples per bucket.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MetricsOverview {
    /// The buckets' width, the same as a timeseries over the window.
    pub interval_seconds: i64,
    /// The window.
    pub current: MetricsWindow,
    /// The window of the same length just before it.
    pub previous: MetricsWindow,
    /// Every bucket of the window, the empty ones too.
    pub series: Vec<MetricsVolumePoint>,
    /// One per metric seen in the window, ordered as the list; each count is
    /// the bucket of `series` at the same index.
    pub trends: Vec<MetricTrend>,
}

/// What a window received.
#[derive(Debug, Serialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MetricsWindow {
    /// Distinct metrics (name, type and unit).
    pub metrics: i64,
    pub samples: i64,
    /// The latest sample's timestamp; null when the window has none.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub last_seen: Option<DateTime<Utc>>,
}

/// One bucket's samples by metric type.
#[derive(Debug, Serialize, Clone)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MetricsVolumePoint {
    /// Where the bucket starts.
    pub bucket: DateTime<Utc>,
    pub counter: i64,
    pub gauge: i64,
    pub distribution: i64,
}

/// One metric's samples per bucket.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MetricTrend {
    pub name: String,
    pub metric_type: MetricType,
    /// Its unit; null for samples sent without one.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub unit: Option<String>,
    /// Samples per bucket, aligned with the overview's `series`.
    pub counts: Vec<i64>,
}

/// The order of a metric's samples.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum MetricSampleSort {
    #[default]
    #[serde(rename = "-timestamp")]
    NewestFirst,
    #[serde(rename = "timestamp")]
    OldestFirst,
    #[serde(rename = "-value")]
    LargestFirst,
    #[serde(rename = "value")]
    SmallestFirst,
}

/// One sample as the SDK sent it.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MetricSample {
    pub id: uuid::Uuid,
    pub name: String,
    pub metric_type: MetricType,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub unit: Option<String>,
    pub value: f64,
    pub trace_id: String,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub span_id: Option<String>,
    /// The typed attribute map (`{"key":{"value":x,"type":"string"}}`).
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub attributes: serde_json::Value,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub environment: Option<String>,
    pub timestamp: DateTime<Utc>,
}

/// One metric sample, as Relay hands it to storage.
#[derive(Debug, Clone, Deserialize)]
pub struct TraceMetricItem {
    #[serde(deserialize_with = "crate::models::required_timestamp")]
    pub timestamp: DateTime<Utc>,
    pub trace_id: String,
    #[serde(default, deserialize_with = "crate::models::lenient")]
    pub span_id: Option<String>,
    pub name: String,
    #[serde(rename = "type")]
    pub metric_type: MetricType,
    /// Relay's store takes an integer or a float, nothing else.
    pub value: f64,
    #[serde(default, deserialize_with = "crate::models::lenient")]
    pub unit: Option<String>,
    /// The typed attribute map (`{"key":{"value":x,"type":"string"}}`), kept
    /// verbatim; anything but an object becomes `{}`.
    #[serde(default, deserialize_with = "crate::models::lenient")]
    pub attributes: serde_json::Value,
    /// How many samples this one stands for: 1 / `sentry.client_sample_rate`,
    /// read as Relay's `extract_client_sample_rate` does (in (0, 1], else 1).
    #[serde(skip)]
    pub weight: f64,
}

/// Wire shape of a trace metric item container.
#[derive(Debug, Deserialize)]
pub struct TraceMetricContainer<'a> {
    #[serde(
        borrow,
        default,
        deserialize_with = "crate::models::deserialize_bounded_items"
    )]
    items: Vec<&'a serde_json::value::RawValue>,
    /// Relay's `ContainerMetadata`: from version 2, `ingest_settings` may ask
    /// for the client ip to be inferred.
    #[serde(default, deserialize_with = "crate::models::lenient")]
    version: Option<u16>,
    #[serde(default, deserialize_with = "crate::models::lenient")]
    ingest_settings: serde_json::Value,
}

/// How a container reached the server: what Relay's `eap::time::normalize`
/// and its client address normalizers read.
#[derive(Debug, Clone)]
pub struct Arrival {
    pub received_at: DateTime<Utc>,
    /// The envelope's `sent_at` header, by the device's own clock.
    pub sent_at: Option<DateTime<Utc>>,
    /// The connection's address, with or without a port.
    pub client_ip: Option<String>,
}

/// Relay's `MINIMUM_CLOCK_DRIFT`: a device clock off by less is trusted.
const MIN_CLOCK_DRIFT: chrono::Duration = chrono::Duration::minutes(55);
/// Relay's `max_secs_in_future`: a timestamp further ahead is read as drift.
const MAX_IN_FUTURE: chrono::Duration = chrono::Duration::seconds(60);
/// Relay rejects a timestamp older than the retention. Rustrak's retention
/// counts from arrival, so this is the longest window anything reads
/// metrics over: older than that, nothing could ever show it.
const MAX_IN_PAST: chrono::Duration =
    chrono::Duration::hours(crate::routes::period::MAX_WINDOW_HOURS);

impl TraceMetricContainer<'_> {
    /// The container's valid metrics, normalized; each invalid one is dropped
    /// alone. A body that is not a container is an error. What depends on
    /// the arrival is left to [`Self::parse_arrived`].
    pub fn parse(body: &[u8]) -> AppResult<Vec<TraceMetricItem>> {
        Ok(Self::read(body)?.0)
    }

    /// [`Self::parse`], then what Relay does with the arrival: the device
    /// clock's drift corrected, a sample too old dropped, and the client ip
    /// filled in where the SDK asked for it.
    pub fn parse_arrived(body: &[u8], arrival: &Arrival) -> AppResult<Vec<TraceMetricItem>> {
        let (metrics, infer_ip) = Self::read(body)?;
        let client_ip = arrival.client_ip.as_deref().and_then(ip_of);
        Ok(metrics
            .into_iter()
            .filter_map(|mut m| {
                m.timestamp = corrected(m.timestamp, arrival)?;
                arrive_attributes(&mut m.attributes, client_ip, infer_ip);
                Some(m)
            })
            .collect())
    }

    fn read(body: &[u8]) -> AppResult<(Vec<TraceMetricItem>, bool)> {
        let container: TraceMetricContainer = serde_json::from_slice(body).map_err(|e| {
            AppError::Validation(format!("Invalid trace_metric container JSON: {e}"))
        })?;
        let infer_ip = container.version == Some(2)
            && container.ingest_settings.get("infer_ip") == Some(&"auto".into());
        let metrics: Vec<TraceMetricItem> = crate::models::container_entries(
            container.items,
            crate::protocol::MAX_TRACE_METRIC_SIZE,
        );
        let metrics = metrics
            .into_iter()
            .filter(|m| !m.name.trim().is_empty())
            .filter_map(|mut m| {
                m.trace_id = trace_id(&m.trace_id)?;
                m.span_id = m.span_id.as_deref().and_then(span_id);
                m.name = normalize_name(&m.name);
                m.unit = m.unit.as_deref().and_then(known_unit).map(str::to_owned);
                match m.attributes.as_object_mut() {
                    Some(attributes) => attributes.retain(|_, a| typed_attribute(a)),
                    None => m.attributes = serde_json::json!({}),
                }
                m.weight = m
                    .attributes
                    .pointer("/sentry.client_sample_rate/value")
                    .and_then(|r| r.as_f64())
                    .filter(|r| *r > 0.0 && *r <= 1.0)
                    .map(|r| 1.0 / r)
                    // A rate so small its inverse overflows would make every
                    // sum over it infinite.
                    .filter(|w| w.is_finite())
                    .unwrap_or(1.0);
                Some(m)
            })
            .collect();
        Ok((metrics, infer_ip))
    }
}

/// Relay's `TraceId`: any UUID form, stored as 32 lowercase hex; the nil
/// trace becomes a random one, anything else is not a trace id.
fn trace_id(raw: &str) -> Option<String> {
    let uuid = uuid::Uuid::parse_str(raw).ok()?;
    let uuid = if uuid.is_nil() {
        uuid::Uuid::new_v4()
    } else {
        uuid
    };
    Some(uuid.simple().to_string())
}

/// Relay's `SpanId`: 16 hex digits, not all zero, stored lowercase.
fn span_id(raw: &str) -> Option<String> {
    if raw.len() != 16 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let id = u64::from_str_radix(raw, 16).ok()?;
    (id > 0).then(|| format!("{id:016x}"))
}

/// Relay's `normalize_attribute_types`: an attribute whose value is not of
/// its declared type, of an unknown type, or missing either, is removed.
fn typed_attribute(attribute: &serde_json::Value) -> bool {
    use serde_json::Value::*;
    let ty = attribute.get("type").and_then(|t| t.as_str());
    match (ty, attribute.get("value")) {
        (Some("boolean"), Some(Bool(_))) | (Some("string"), Some(String(_))) => true,
        (Some("integer"), Some(Number(n))) => n.is_i64(),
        (Some("double"), Some(Number(_))) => true,
        (Some("array"), Some(Array(items))) => homogeneous(items),
        _ => false,
    }
}

/// Relay's `is_supported_array`: nulls, then one scalar kind (any numbers
/// mix), and nothing nested.
fn homogeneous(items: &[serde_json::Value]) -> bool {
    use serde_json::Value::*;
    let mut kind = None;
    items.iter().all(|item| {
        let this = match item {
            Null => return true,
            String(_) => 0,
            Bool(_) => 1,
            Number(_) => 2,
            Array(_) | Object(_) => return false,
        };
        *kind.get_or_insert(this) == this
    })
}

/// The timestamp Relay's `eap::time::normalize` keeps: shifted by the
/// device clock's drift when that is 55 minutes or more (a timestamp over a
/// minute ahead is its own measure of it), and none when older than
/// anything reads.
fn corrected(timestamp: DateTime<Utc>, arrival: &Arrival) -> Option<DateTime<Utc>> {
    let received = arrival.received_at;
    let sent = if timestamp > received + MAX_IN_FUTURE {
        Some(timestamp)
    } else {
        arrival.sent_at
    };
    let drift = sent
        .map(|sent| received - sent)
        .filter(|drift| drift.abs() >= MIN_CLOCK_DRIFT)
        .unwrap_or_default();
    let timestamp = timestamp + drift;
    (timestamp >= received - MAX_IN_PAST).then_some(timestamp)
}

/// The ip of a connection's address, which may carry a port.
fn ip_of(addr: &str) -> Option<std::net::IpAddr> {
    addr.parse()
        .ok()
        .or_else(|| addr.parse::<std::net::SocketAddr>().ok().map(|a| a.ip()))
}

/// Relay's `normalize_client_address` and `normalize_inject_client_address`.
/// Its `normalize_received` is the `ingested_at` column here.
fn arrive_attributes(
    attributes: &mut serde_json::Value,
    client_ip: Option<std::net::IpAddr>,
    infer_ip: bool,
) {
    let Some(attributes) = attributes.as_object_mut() else {
        return;
    };
    let string = |value: String| serde_json::json!({"type": "string", "value": value});
    for key in ["client.address", "user.ip_address"] {
        if attributes.get(key).and_then(|a| a.get("value")) == Some(&"{{auto}}".into()) {
            match client_ip {
                Some(ip) => attributes.insert(key.into(), string(ip.to_string())),
                None => attributes.remove(key),
            };
        }
    }
    if let (true, Some(ip)) = (infer_ip, client_ip) {
        attributes
            .entry("client.address")
            .or_insert_with(|| string(ip.to_string()));
    }
}

/// Relay's `normalize_metric_name`: every run of characters outside
/// `[a-zA-Z0-9_.]` becomes one `_`.
pub(crate) fn normalize_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut in_run = false;
    for c in name.chars() {
        let allowed = c.is_ascii_alphanumeric() || c == '_' || c == '.';
        if allowed {
            out.push(c);
        } else if !in_run {
            out.push('_');
        }
        in_run = !allowed;
    }
    out
}

/// The canonical name of a unit Relay knows (`relay-base-schema` `MetricUnit`).
/// A custom unit is stripped, as Relay's processing mode does, and so is
/// `none`.
fn known_unit(unit: &str) -> Option<&'static str> {
    Some(match unit {
        "nanosecond" | "ns" => "nanosecond",
        "microsecond" => "microsecond",
        "millisecond" | "ms" => "millisecond",
        "second" | "s" => "second",
        "minute" => "minute",
        "hour" => "hour",
        "day" => "day",
        "week" => "week",
        "bit" => "bit",
        "byte" => "byte",
        "kilobyte" => "kilobyte",
        "kibibyte" => "kibibyte",
        "megabyte" => "megabyte",
        "mebibyte" => "mebibyte",
        "gigabyte" => "gigabyte",
        "gibibyte" => "gibibyte",
        "terabyte" => "terabyte",
        "tebibyte" => "tebibyte",
        "petabyte" => "petabyte",
        "pebibyte" => "pebibyte",
        "exabyte" => "exabyte",
        "exbibyte" => "exbibyte",
        "ratio" => "ratio",
        "percent" => "percent",
        _ => return None,
    })
}
