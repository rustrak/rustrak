//! Sentry Spans Protocol v2 model (`application/vnd.sentry.items.span.v2+json`).
//!
//! Modern Sentry SDKs (verified: `@sentry/node` 10.65 + Vercel AI SDK's
//! `vercelAIIntegration()`) send OTel-instrumented spans — including every
//! AI Agent Monitoring span — in this batched, typed-attribute wire format,
//! not the legacy one-span-per-item format (`models::transaction`'s inline
//! span handling / `SpanProcessor`).
//!
//! Wire shape: `{"version":2,"items":[SpanV2Entry, ...]}`. Schema mirrors
//! `relay-event-schema/src/protocol/span_v2/mod.rs` — notably there is no
//! top-level `op` (it lives in `attributes["sentry.op"]`) and `end_timestamp`
//! replaces the legacy `timestamp` field name.

use crate::error::{AppError, AppResult};
use crate::protocol::infer_span_op;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Map, Value};

/// One span entry from a Spans Protocol v2 container.
#[derive(Debug, Clone, Deserialize)]
pub struct SpanV2Entry {
    #[serde(default, deserialize_with = "crate::models::lenient")]
    pub trace_id: String,
    #[serde(default, deserialize_with = "crate::models::lenient")]
    pub span_id: String,
    #[serde(default, deserialize_with = "crate::models::lenient")]
    pub parent_span_id: Option<String>,
    /// Human-readable span label (maps to Rustrak's `description` column —
    /// v2 has no separate `op`/`description` split at the top level).
    #[serde(default, deserialize_with = "crate::models::lenient")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "crate::models::lenient")]
    pub status: Option<String>,
    #[serde(default, deserialize_with = "crate::models::lenient")]
    pub is_segment: bool,
    /// Required on the wire. `None` (absent) is a discard condition, not a
    /// default — mirrors Relay's `validate_timestamps`, which rejects a span
    /// with a missing start or end
    /// (relay-server/src/processing/spans/process.rs:367).
    #[serde(default, deserialize_with = "crate::models::deserialize_timestamp")]
    pub start_timestamp: Option<DateTime<Utc>>,
    #[serde(default, deserialize_with = "crate::models::deserialize_timestamp")]
    pub end_timestamp: Option<DateTime<Utc>>,
    /// Typed attribute map: `{"key": {"value": ..., "type": "string"|...}}`.
    /// Use [`Self::flat_attributes`] to unwrap into the plain `{key: value}`
    /// shape the rest of Rustrak's span-storage/gen_ai code expects.
    #[serde(default, deserialize_with = "crate::models::lenient")]
    pub attributes: Map<String, Value>,
}

/// Whether an attribute's declared type admits its value.
///
/// The pairs are Relay's, from `normalize_attribute_types`
/// (relay-event-normalization/src/eap/mod.rs). Two are easy to get wrong:
/// `double` also admits a whole JSON number, because a value like `3` carries
/// no fractional part on the wire; and an unrecognized type is rejected rather
/// than passed through, even though `AttributeType::Unknown` exists for
/// forward compatibility — Relay removes those outright.
///
/// There is deliberately no arm for an object: `AttributeType` has no object
/// variant, so no well-formed v2 attribute is one.
fn type_matches_value(declared: Option<&str>, value: &Value) -> bool {
    match declared {
        Some("boolean") => value.is_boolean(),
        Some("integer") => value.is_i64() || value.is_u64(),
        Some("double") => value.is_f64() || value.is_i64() || value.is_u64(),
        Some("string") => value.is_string(),
        Some("array") => value.is_array(),
        _ => false,
    }
}

/// The names sentry-conventions deprecates, sorted, each with its current one:
/// those of the attributes Rustrak reads, but for the messages of an AI span,
/// which the dashboard reads under either name. `true` for one Relay moves
/// rather than copies (`normalize` and not `backfill` in the attribute's
/// `deprecation`).
const DEPRECATED_NAMES: &[(&str, &str, bool)] = &[
    (
        "ai.completion_tokens.used",
        "gen_ai.usage.output_tokens",
        false,
    ),
    ("ai.model.id", "gen_ai.request.model", false),
    ("ai.model_id", "gen_ai.request.model", false),
    ("ai.prompt_tokens.used", "gen_ai.usage.input_tokens", false),
    ("ai.response.model", "gen_ai.response.model", false),
    ("ai.total_tokens.used", "gen_ai.usage.total_tokens", false),
    ("ai.usage.tokens", "gen_ai.usage.total_tokens", false),
    ("aws.request.url", "url.full", false),
    ("cls", "browser.web_vital.cls.value", false),
    ("db.statement", "db.query.text", true),
    ("db.system", "db.system.name", false),
    (
        "effectiveConnectionType",
        "network.connection.effective_type",
        false,
    ),
    ("environment", "sentry.environment", true),
    ("fcp", "browser.web_vital.fcp.value", false),
    ("fp", "browser.web_vital.fp.value", false),
    (
        "gen_ai.usage.completion_tokens",
        "gen_ai.usage.output_tokens",
        false,
    ),
    (
        "gen_ai.usage.prompt_tokens",
        "gen_ai.usage.input_tokens",
        false,
    ),
    ("http.method", "http.request.method", false),
    ("http.request_method", "http.request.method", false),
    ("http.url", "url.full", false),
    ("http.user_agent", "user_agent.original", false),
    ("inp", "browser.web_vital.inp.value", false),
    ("lcp", "browser.web_vital.lcp.value", false),
    ("mcp.tool.name", "gen_ai.tool.name", false),
    ("messaging.url", "url.full", false),
    ("method", "http.request.method", true),
    ("query", "db.query.text", false),
    ("release", "sentry.release", true),
    (
        "resource.deployment.environment",
        "sentry.environment",
        false,
    ),
    (
        "resource.deployment.environment.name",
        "sentry.environment",
        false,
    ),
    ("sentry.browser.name", "browser.name", false),
    ("sentry.request.method", "http.request.method", false),
    ("sentry.request.url", "url.full", false),
    ("sentry.segment_id", "sentry.segment.id", false),
    ("sentry.transaction", "sentry.segment.name", false),
    ("sentry.user.email", "user.email", false),
    ("sentry.user.id", "user.id", false),
    ("sentry.user.ip", "user.ip_address", false),
    ("sentry.user.username", "user.name", false),
    ("transaction", "sentry.segment.name", true),
    ("ttfb", "browser.web_vital.ttfb.value", false),
    ("url", "url.full", false),
];

/// Gives each attribute of a deprecated name its current one, as Relay's
/// `normalize_attribute_names` does: in the names' order, and never over a
/// value that is there. An empty one is not copied: Relay does not store it.
/// The values can be typed (`{"type", "value"}`) or bare.
pub(crate) fn rename_deprecated(attributes: &mut Map<String, Value>) {
    for (old, new, moved) in DEPRECATED_NAMES {
        let value = match moved {
            true => attributes.remove(*old),
            false => attributes.get(*old).cloned(),
        };
        if let Some(value) = value.filter(|value| value.get("value").unwrap_or(value) != "")
            && !attributes.contains_key(*new)
        {
            attributes.insert(new.to_string(), value);
        }
    }
}

impl SpanV2Entry {
    /// Unwraps the typed attribute map into a flat `{key: value}` object,
    /// dropping the `{"value":..., "type":...}` wrapper.
    ///
    /// An attribute whose declared `type` disagrees with its `value` is
    /// dropped, as is one with a `type` the protocol does not define. This
    /// mirrors Relay's `normalize_attribute_types`
    /// (relay-event-normalization/src/eap/mod.rs), which removes the whole
    /// attribute rather than repairing it — its comment gives the reason, and
    /// it is not the Kafka-schema concern an earlier version of this comment
    /// claimed: downstream consumers need attribute shapes they can rely on.
    /// Rustrak has such a consumer in `models::transaction::span_attributes`,
    /// which reads a nested object as a legacy attribute bag; letting an
    /// object-valued attribute through would let one key masquerade as the
    /// whole bag and hide every sibling.
    ///
    /// A missing `value` is likewise omitted. What is left is found under the
    /// current names ([`DEPRECATED_NAMES`]). One dropped here still holds its
    /// name until then, as in Relay: what a scrubbing rule removed must not
    /// come back from its older name.
    pub fn flat_attributes(&self) -> Value {
        let mut flat = Map::with_capacity(self.attributes.len());
        for (key, attr) in &self.attributes {
            let declared = attr.get("type").and_then(Value::as_str);
            let value = attr
                .get("value")
                .filter(|value| type_matches_value(declared, value));
            flat.insert(key.clone(), value.cloned().unwrap_or(Value::Null));
        }
        rename_deprecated(&mut flat);
        flat.retain(|_, value| !value.is_null());
        Value::Object(flat)
    }

    /// Derives the semantic operation for this span from its (already
    /// flattened) attributes: `sentry.op`, or the one Relay infers where the
    /// span has no such attribute (`normalize_sentry_op`,
    /// relay-event-normalization/src/eap/mod.rs). A `sentry.op` that is there
    /// with no usable value is left alone, so that span has no op.
    pub fn op(&self, flat_attributes: &Value) -> Option<String> {
        if self.attributes.contains_key("sentry.op") {
            return flat_attributes
                .get("sentry.op")?
                .as_str()
                .map(str::to_string);
        }
        // Relay does not store an empty attribute.
        Some(infer_span_op(|name| flat_attributes.get(name))).filter(|op| !op.is_empty())
    }

    /// Reads a string-valued `sentry.*` attribute.
    ///
    /// v2 carries as attributes what the legacy schema kept as top-level span
    /// fields: Relay's own v1→v2 conversion promotes them with a `sentry.`
    /// prefix (relay-spans/src/v1_to_v2.rs:55-61), and the OTel→v2 path passes
    /// the same keys straight through (relay-spans/src/otel_to_sentry_v2.rs).
    fn attr_str(flat_attributes: &Value, key: &str) -> Option<String> {
        flat_attributes
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::to_string)
    }

    /// Self time in milliseconds, from `sentry.exclusive_time`.
    ///
    /// Relay never *computes* this for v2 — the v1-only
    /// `compute_span_exclusive_time` has no EAP counterpart — so an absent
    /// attribute simply means no self time, never a value to derive.
    pub fn exclusive_time_ms(flat_attributes: &Value) -> Option<f64> {
        flat_attributes
            .get("sentry.exclusive_time")
            .and_then(|v| v.as_f64())
    }

    pub fn platform(flat_attributes: &Value) -> Option<String> {
        Self::attr_str(flat_attributes, "sentry.platform")
    }

    pub fn release(flat_attributes: &Value) -> Option<String> {
        Self::attr_str(flat_attributes, "sentry.release")
    }

    pub fn environment(flat_attributes: &Value) -> Option<String> {
        Self::attr_str(flat_attributes, "sentry.environment")
    }

    /// Segment root this span belongs to.
    ///
    /// Prefers the SDK-sent `sentry.segment.id` — v2 has no `segment_id` field,
    /// so a non-root span's link to its segment lives only here. Falls back to
    /// self-identification for a root, matching the legacy pipeline's
    /// "if is_segment { segment_id = span_id }"
    /// (relay-server/src/processing/legacy_spans/normalize.rs).
    ///
    /// One that is no span id is read as absent, so that the segment is found
    /// from the span's parent. Relay drops the span (`validate_segment_id`).
    pub fn segment_id(&self, flat_attributes: &Value) -> Option<String> {
        Self::attr_str(flat_attributes, "sentry.segment.id")
            .filter(|id| {
                id.len() == 16
                    && id.bytes().all(|b| b.is_ascii_hexdigit())
                    && id.bytes().any(|b| b != b'0')
            })
            .or_else(|| self.is_segment.then(|| self.span_id.clone()))
    }
}

/// Wire shape of a Spans Protocol v2 container: `{"version":2,"items":[...]}`.
///
/// `version` is intentionally not modeled: Relay's own `ContainerMetadata`
/// treats it as optional and purely advisory (client-IP/UA inference hints),
/// never a rejection gate — a missing `version` is a documented-valid state,
/// and Relay's own tests round-trip arbitrary values (e.g. `123`) unrejected
/// (relay-event-schema/src/protocol/span_v2/container.rs). The content-type
/// (`application/vnd.sentry.items.span.v2+json`) is what pins this item to
/// the v2 wire format, not the inner field.
#[derive(Debug, Deserialize)]
struct SpanV2Container<'a> {
    #[serde(
        borrow,
        default,
        deserialize_with = "crate::models::deserialize_bounded_items"
    )]
    items: Vec<&'a serde_json::value::RawValue>,
}

impl SpanV2Container<'_> {
    /// Parses a v2 container body into individual [`SpanV2Entry`]s.
    pub fn parse(body: &[u8]) -> AppResult<Vec<SpanV2Entry>> {
        let container: SpanV2Container = serde_json::from_slice(body)
            .map_err(|e| AppError::Validation(format!("Invalid span v2 container JSON: {}", e)))?;
        Ok(crate::models::container_entries(
            container.items,
            crate::protocol::MAX_SPAN_SIZE,
        ))
    }
}

/// Parses a Spans Protocol v2 container body into its entries.
pub fn parse_span_v2_container(body: &[u8]) -> AppResult<Vec<SpanV2Entry>> {
    SpanV2Container::parse(body)
}

#[cfg(test)]
mod tests {
    use super::parse_span_v2_container;
    use crate::models::MAX_CONTAINER_ITEMS;

    /// Past the cap the rest are dropped, not the spans already read.
    #[test]
    fn keeps_the_first_spans_of_a_container_over_its_cap() {
        let item = r#"{"span_id":"s","trace_id":"t"}"#;
        let body = format!(
            r#"{{"items":[{}]}}"#,
            std::iter::repeat_n(item, MAX_CONTAINER_ITEMS + 1)
                .collect::<Vec<_>>()
                .join(",")
        );

        let spans = parse_span_v2_container(body.as_bytes()).unwrap();
        assert_eq!(spans.len(), MAX_CONTAINER_ITEMS);
    }

    /// Relay checks each span against its own 10 MiB limit too.
    #[test]
    fn a_span_over_its_size_limit_is_dropped_alone() {
        let span = |name: String| {
            serde_json::json!({
                "trace_id": "0123456789abcdef0123456789abcdef", "span_id": "0123456789abcdef",
                "name": name
            })
        };
        let body = serde_json::json!({ "items": [
            span("x".repeat(10 * 1024 * 1024)),
            span("small".to_string()),
        ]})
        .to_string();
        let spans = parse_span_v2_container(body.as_bytes()).expect("the batch parses");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].name.as_deref(), Some("small"));
    }

    /// Relay reads each span on its own: a `null` or mistyped field leaves
    /// that field empty instead of failing the batch.
    #[test]
    fn a_bad_span_does_not_fail_its_batch() {
        let body = br#"{"items":[
            {"trace_id":"0123456789abcdef0123456789abcdef","span_id":123,"name":7},
            {"trace_id":"0123456789abcdef0123456789abcdef","span_id":"0123456789abcdef","is_segment":null,"attributes":[]},
            "not a span"
        ]}"#;
        let spans = parse_span_v2_container(body).expect("the batch parses");
        assert_eq!(spans.len(), 2);
        assert_eq!(
            (spans[0].span_id.as_str(), spans[0].name.as_deref()),
            ("", None)
        );
        assert!(!spans[1].is_segment);
        assert!(spans[1].attributes.is_empty());
    }
}
