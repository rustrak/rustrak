//! OpenTelemetry traces (OTLP/HTTP) as an envelope of v2 spans, so they go
//! through what every other span does: the quota, the project's products, the
//! data scrubber and [`SpanV2Processor`](crate::digest::processors::SpanV2Processor).
//!
//! The mapping is Relay's (`relay-spans/src/otel_to_sentry_v2.rs` and
//! `relay-otel/src/lib.rs`), but for `release`, which Relay leaves empty: it is
//! read here from the resource's `service.version`, or no OTLP trace would
//! answer to the dashboard's filter. The environment is found as in Relay, when
//! the span's attributes are read (`models::span_v2`). A span's events and
//! links are not kept.

use actix_web::http::{StatusCode, header};
use actix_web::{HttpRequest, HttpResponse, HttpResponseBuilder};
use bytes::Bytes;
use chrono::{DateTime, SecondsFormat};
use opentelemetry_proto::tonic::common::v1::any_value::Value as Any;
use opentelemetry_proto::tonic::common::v1::{InstrumentationScope, KeyValue};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::{Span, SpanFlags, TracesData, span::SpanKind};
use prost::Message;
use prost::encoding::{WireType, decode_key, decode_varint};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::ingest::envelope::SPAN_V2_CONTENT_TYPE;
use crate::models::MAX_CONTAINER_ITEMS;

/// Relay's `max_container_size`, which it holds an OTLP request to.
pub const MAX_BODY_SIZE: usize = 12 * 1024 * 1024;

/// The most messages (spans, attributes and the like) in one request. An
/// empty one is two bytes on the wire and hundreds once decoded, so they are
/// counted first, as Relay does (`decode_bounded`). An OpenTelemetry
/// Collector's default batch, 8,192 spans, fits with 29 attributes on each.
const MAX_MESSAGES: usize = 250_000;

/// The most bytes of spans one request becomes, and of shared attributes
/// copied on the way: every span repeats those of its resource and its scope.
const MAX_EXPANDED_SIZE: usize = 32 * 1024 * 1024;

/// The size at which a container is closed and another begun, with room for
/// a last span of any size kept under the parser's limit for a container.
const CONTAINER_SIZE: usize = 2 * 1024 * 1024;

/// The encoding of a request, which its answer has too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Protobuf,
    Json,
}

impl Format {
    /// From the request's `Content-Type`; `None` when it is neither.
    pub fn of(req: &HttpRequest) -> Option<Self> {
        let value = req.headers().get(header::CONTENT_TYPE)?.to_str().ok()?;
        match value
            .split(';')
            .next()?
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "application/x-protobuf" => Some(Self::Protobuf),
            "application/json" => Some(Self::Json),
            _ => None,
        }
    }

    fn answer<M: Message>(
        self,
        mut response: HttpResponseBuilder,
        message: &M,
        json: Value,
    ) -> HttpResponse {
        match self {
            Self::Protobuf => response
                .content_type("application/x-protobuf")
                .body(message.encode_to_vec()),
            Self::Json => response.json(json),
        }
    }

    /// The answer to an accepted request: an empty `ExportTraceServiceResponse`.
    pub fn accepted(self) -> HttpResponse {
        self.answer(HttpResponse::Ok(), &(), json!({}))
    }

    /// A refusal, with the `google.rpc.Status` body OTLP asks for.
    pub fn refused(self, status: StatusCode, message: String) -> HttpResponse {
        let status_message = RpcStatus {
            code: rpc_code(status),
            message,
        };
        let json = json!({ "code": status_message.code, "message": status_message.message });
        self.answer(HttpResponse::build(status), &status_message, json)
    }
}

/// The part of `google.rpc.Status` Relay answers with.
#[derive(Clone, PartialEq, Message)]
struct RpcStatus {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    message: String,
}

/// The gRPC code of an HTTP status, as Relay maps them
/// (`relay-server/src/endpoints/integrations/otlp.rs`).
fn rpc_code(status: StatusCode) -> i32 {
    match status.as_u16() {
        400 | 415 => 3,  // INVALID_ARGUMENT
        504 => 4,        // DEADLINE_EXCEEDED
        404 => 5,        // NOT_FOUND
        403 => 7,        // PERMISSION_DENIED
        413 | 429 => 8,  // RESOURCE_EXHAUSTED
        502 | 503 => 14, // UNAVAILABLE
        401 => 16,       // UNAUTHENTICATED
        500..=599 => 13, // INTERNAL
        _ => 2,          // UNKNOWN
    }
}

/// The envelope of the spans in `body`, an `ExportTraceServiceRequest`.
pub fn envelope(body: &[u8], format: Format) -> AppResult<Bytes> {
    let traces = decode(body, format)?;
    let mut envelope = Containers::new();
    // Counted apart from the envelope, which a span's own attributes can keep
    // small by replacing large shared ones.
    let mut copied = 0;
    for resource_spans in &traces.resource_spans {
        let resource = resource_attributes(resource_spans.resource.as_ref());
        for scope_spans in &resource_spans.scope_spans {
            let mut spans = scope_spans
                .spans
                .iter()
                .filter(|span| id(&span.span_id, 8).is_some())
                .peekable();
            // A scope without spans copies nothing, however many there are.
            if spans.peek().is_none() {
                continue;
            }
            let shared = shared_attributes(&resource, scope_spans.scope.as_ref());
            let size = json!(shared).to_string().len();
            for span in spans {
                copied += size;
                if copied > MAX_EXPANDED_SIZE {
                    return Err(expands_too_far());
                }
                if let Some(span) = span_v2(span, &shared) {
                    envelope.push(&span)?;
                }
            }
        }
    }
    Ok(envelope.finish())
}

fn expands_too_far() -> AppError {
    AppError::PayloadTooLarge(format!(
        "OTLP request holds over {} MiB of spans",
        MAX_EXPANDED_SIZE / 1024 / 1024
    ))
}

fn decode(body: &[u8], format: Format) -> AppResult<TracesData> {
    let invalid = |e: &dyn std::fmt::Display| AppError::Validation(format!("Invalid OTLP: {e}"));
    let messages = match format {
        Format::Protobuf => count_messages(body, Kind::Traces).map_err(|e| invalid(&e))?,
        // Every message is an object. A brace in a string counts as well,
        // which only makes the limit a little lower.
        Format::Json => body.iter().filter(|&&b| b == b'{').count(),
    };
    if messages > MAX_MESSAGES {
        return Err(AppError::PayloadTooLarge(format!(
            "OTLP request holds over {MAX_MESSAGES} spans and attributes"
        )));
    }
    match format {
        Format::Protobuf => TracesData::decode(body).map_err(|e| invalid(&e)),
        Format::Json => serde_json::from_slice(body).map_err(|e| invalid(&e)),
    }
}

/// The messages that hold others, by what is needed to walk them.
#[derive(Clone, Copy)]
enum Kind {
    Traces,
    ResourceSpans,
    ScopeSpans,
    Span,
    /// A resource or a scope: `(tag of its attributes)`.
    Attributes(u32),
    KeyValue,
    AnyValue,
    /// An array of values or a list of pairs.
    Values,
    Pairs,
}

impl Kind {
    /// The kind of the message in field `tag`, if there is one there.
    fn field(self, tag: u32) -> Option<Self> {
        Some(match (self, tag) {
            (Self::Traces, 1) => Self::ResourceSpans,
            (Self::ResourceSpans, 1) => Self::Attributes(1),
            (Self::ResourceSpans, 2) => Self::ScopeSpans,
            (Self::ScopeSpans, 1) => Self::Attributes(3),
            (Self::ScopeSpans, 2) => Self::Span,
            (Self::Span, 9) => Self::KeyValue,
            (Self::Span, 11) => Self::Attributes(3), // Event
            (Self::Span, 13) => Self::Attributes(4), // Link
            (Self::Attributes(at), tag) if at == tag => Self::KeyValue,
            (Self::KeyValue, 2) => Self::AnyValue,
            (Self::AnyValue, 5) => Self::Values,
            (Self::AnyValue, 6) => Self::Pairs,
            (Self::Values, 1) => Self::AnyValue,
            (Self::Pairs, 1) => Self::KeyValue,
            _ => return None,
        })
    }
}

/// How many messages `body`, one of `kind`, holds once decoded, without
/// decoding it. The one in a `KeyValue` is part of it and not counted.
/// Stops soon after [`MAX_MESSAGES`].
fn count_messages(body: &[u8], kind: Kind) -> Result<usize, prost::DecodeError> {
    let mut count = 0;
    let mut open = vec![(body, kind)];
    while let Some((mut rest, kind)) = open.pop() {
        while !rest.is_empty() && count <= MAX_MESSAGES {
            let (tag, wire_type) = decode_key(&mut rest)?;
            let skip = match wire_type {
                WireType::LengthDelimited => {
                    let len = decode_varint(&mut rest)?;
                    usize::try_from(len).unwrap_or(usize::MAX)
                }
                WireType::Varint => {
                    decode_varint(&mut rest)?;
                    0
                }
                WireType::SixtyFourBit => 8,
                WireType::ThirtyTwoBit => 4,
                // Groups: in no OTLP message, and `decode` reads past them.
                WireType::StartGroup | WireType::EndGroup => 0,
            };
            // A body cut short: `decode` says what is wrong with it.
            let Some((field, after)) = rest.split_at_checked(skip) else {
                break;
            };
            rest = after;
            if let (WireType::LengthDelimited, Some(inner)) = (wire_type, kind.field(tag)) {
                count += usize::from(!matches!(kind, Kind::KeyValue));
                open.push((field, inner));
            }
        }
    }
    Ok(count)
}

/// An OTLP value as a v2 attribute, `{"type", "value"}`. A list of pairs is
/// written out as JSON; a list inside another is left out, as is a value
/// that is not one (bytes that are not text, a float that is not finite).
fn attribute(value: &Any) -> Option<Value> {
    let (kind, value) = match value {
        Any::ArrayValue(array) => (
            "array",
            array
                .values
                .iter()
                .filter_map(|v| scalar(v.value.as_ref()?))
                .map(|(_, value)| value)
                .collect(),
        ),
        Any::KvlistValue(list) => {
            let pairs: Map<String, Value> = list
                .values
                .iter()
                .filter_map(|kv| Some((kv.key.clone(), scalar(any(kv)?)?.1)))
                .collect();
            ("string", Value::String(Value::Object(pairs).to_string()))
        }
        value => scalar(value)?,
    };
    Some(json!({ "type": kind, "value": value }))
}

fn scalar(value: &Any) -> Option<(&'static str, Value)> {
    Some(match value {
        Any::StringValue(s) => ("string", s.as_str().into()),
        Any::BoolValue(b) => ("boolean", (*b).into()),
        Any::IntValue(i) => ("integer", (*i).into()),
        Any::DoubleValue(d) => ("double", serde_json::Number::from_f64(*d)?.into()),
        Any::BytesValue(bytes) => ("string", std::str::from_utf8(bytes).ok()?.into()),
        _ => return None,
    })
}

fn any(kv: &KeyValue) -> Option<&Any> {
    kv.value.as_ref()?.value.as_ref()
}

fn text<'a>(attributes: &'a [KeyValue], key: &str) -> Option<&'a str> {
    let kv = attributes.iter().find(|kv| kv.key == key)?;
    match any(kv)? {
        Any::StringValue(s) if !s.is_empty() => Some(s),
        _ => None,
    }
}

fn string(value: &str) -> Value {
    json!({ "type": "string", "value": value })
}

fn insert_all(into: &mut Map<String, Value>, prefix: &str, attributes: &[KeyValue]) {
    for kv in attributes {
        if let Some(value) = any(kv).and_then(attribute) {
            into.insert(format!("{prefix}.{}", kv.key), value);
        }
    }
}

/// The attributes every span of a resource has.
fn resource_attributes(resource: Option<&Resource>) -> Map<String, Value> {
    let mut all = Map::new();
    let resource = resource.map_or(&[][..], |r| &r.attributes);
    insert_all(&mut all, "resource", resource);
    all.insert("sentry.origin".into(), string("auto.otlp.spans"));
    // The names OpenTelemetry and Sentry have for a platform.
    let platform = text(resource, "telemetry.sdk.language").map(|language| match language {
        "dotnet" => "csharp",
        "nodejs" => "node",
        "js" | "webjs" => "javascript",
        language => language,
    });
    let release = text(resource, "service.version");
    for (key, value) in [("sentry.platform", platform), ("sentry.release", release)] {
        if let Some(value) = value {
            all.insert(key.into(), string(value));
        }
    }
    all
}

/// The attributes every span of a scope has: its resource's and its own.
fn shared_attributes(
    resource: &Map<String, Value>,
    scope: Option<&InstrumentationScope>,
) -> Map<String, Value> {
    let mut all = resource.clone();
    if let Some(scope) = scope {
        insert_all(&mut all, "instrumentation", &scope.attributes);
        all.insert("instrumentation.name".into(), string(&scope.name));
        all.insert("instrumentation.version".into(), string(&scope.version));
    }
    all
}

/// `bytes` in hex, if they are an id of `len`: all zeros are none.
fn id(bytes: &[u8], len: usize) -> Option<String> {
    (bytes.len() == len && bytes.iter().any(|b| *b != 0)).then(|| hex::encode(bytes))
}

/// The rate a span was sampled at, from the threshold OpenTelemetry's
/// consistent sampling writes in its trace state (`ot=th:<hex>`): the share of
/// 2^56 below which a trace is dropped, without its trailing zeros. None when
/// there is not exactly one, or it is malformed.
fn sample_rate(trace_state: &str) -> Option<f64> {
    let ot = trace_state
        .split(',')
        .find_map(|member| member.trim().strip_prefix("ot="))?;
    let mut thresholds = ot.split(';').filter_map(|pair| pair.strip_prefix("th:"));
    let (Some(threshold), None) = (thresholds.next(), thresholds.next()) else {
        return None;
    };
    let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    if !(1..=14).contains(&threshold.len()) || !threshold.bytes().all(hex) {
        return None;
    }
    let dropped = u64::from_str_radix(&format!("{threshold:0<14}"), 16).ok()?;
    let all = 1u64 << 56;
    Some((all - dropped) as f64 / all as f64)
}

/// `span` as an entry of a v2 container, or `None` for one without a valid id.
/// One without a valid trace is given a trace of its own.
///
/// It is a segment when it has no parent, or its parent is known to have run
/// in another process. The segment of any other span is not on the wire, and
/// is found from its parents once stored (`digest::processors::segment`).
fn span_v2(span: &Span, shared: &Map<String, Value>) -> Option<Value> {
    let span_id = id(&span.span_id, 8)?;
    let trace_id = id(&span.trace_id, 16).unwrap_or_else(|| Uuid::new_v4().simple().to_string());
    let parent_span_id = id(&span.parent_span_id, 8);

    let mut attributes = shared.clone();
    for kv in &span.attributes {
        if let Some(value) = any(kv).and_then(attribute) {
            attributes.insert(kv.key.clone(), value);
        }
    }
    let kind = match SpanKind::try_from(span.kind) {
        Ok(SpanKind::Internal) => Some("internal"),
        Ok(SpanKind::Server) => Some("server"),
        Ok(SpanKind::Client) => Some("client"),
        Ok(SpanKind::Producer) => Some("producer"),
        Ok(SpanKind::Consumer) => Some("consumer"),
        Ok(SpanKind::Unspecified) | Err(_) => None,
    };
    if let Some(kind) = kind {
        attributes.insert("sentry.kind".into(), string(kind));
    }
    let status = span.status.as_ref();
    if let Some(message) = status.map(|s| &s.message).filter(|m| !m.is_empty()) {
        attributes.insert("sentry.status.message".into(), string(message));
    }
    if let Some(rate) = sample_rate(&span.trace_state) {
        attributes
            .entry("sentry.client_sample_rate")
            .or_insert_with(|| json!({ "type": "double", "value": rate }));
    }
    let flag = |mask: SpanFlags| span.flags & mask as u32 != 0;
    let is_remote =
        flag(SpanFlags::ContextHasIsRemoteMask).then(|| flag(SpanFlags::ContextIsRemoteMask));
    if let Some(is_remote) = is_remote {
        attributes.insert(
            "sentry.is_remote".into(),
            json!({ "type": "boolean", "value": is_remote }),
        );
    }
    let is_segment = parent_span_id.is_none() || is_remote == Some(true);

    // Relay names a span without one after what it can tell it does.
    let name = match (span.name.as_str(), kind) {
        ("", _) if attributes.keys().any(|key| key.starts_with("db")) => "db",
        ("", kind)
            if ["http.request.method", "http.method"]
                .iter()
                .any(|key| attributes.contains_key(*key)) =>
        {
            match kind {
                Some("server") => "http.server",
                Some("client") => "http.client",
                _ => "http",
            }
        }
        ("", _) => "unknown",
        (name, _) => name,
    };
    if is_segment {
        attributes.insert("sentry.segment.id".into(), string(&span_id));
        attributes.insert("sentry.segment.name".into(), string(name));
    }
    // Written with every digit both databases keep, which a float of
    // seconds would round.
    let time = |nanos: u64| {
        i64::try_from(nanos).ok().map(|nanos| {
            DateTime::from_timestamp_nanos(nanos).to_rfc3339_opts(SecondsFormat::Micros, true)
        })
    };
    Some(json!({
        "trace_id": trace_id,
        "span_id": span_id,
        "is_segment": is_segment,
        "parent_span_id": parent_span_id,
        "name": name,
        // Unset, or set to OK, is not an error.
        "status": if status.is_some_and(|s| s.code > 1) { "error" } else { "ok" },
        "start_timestamp": time(span.start_time_unix_nano),
        "end_timestamp": time(span.end_time_unix_nano),
        "attributes": attributes,
    }))
}

/// Writes spans into an envelope, in as many containers as they need: a
/// container over the parser's limits is refused or cut short.
struct Containers {
    envelope: Vec<u8>,
    /// The spans of the open container, separated by commas.
    items: Vec<u8>,
    count: usize,
}

impl Containers {
    fn new() -> Self {
        Self {
            envelope: b"{}\n".to_vec(),
            items: Vec::new(),
            count: 0,
        }
    }

    fn push(&mut self, span: &Value) -> AppResult<()> {
        if self.count > 0 {
            self.items.push(b',');
        }
        serde_json::to_writer(&mut self.items, span)
            .map_err(|e| AppError::Internal(format!("OTLP span not written: {e}")))?;
        self.count += 1;
        if self.envelope.len() + self.items.len() > MAX_EXPANDED_SIZE {
            return Err(expands_too_far());
        }
        if self.count == MAX_CONTAINER_ITEMS || self.items.len() > CONTAINER_SIZE {
            self.close();
        }
        Ok(())
    }

    fn close(&mut self) {
        const OPEN: &[u8] = br#"{"version":2,"items":["#;
        const END: &[u8] = b"]}";
        let header = json!({
            "type": "span",
            "content_type": SPAN_V2_CONTENT_TYPE,
            "item_count": self.count,
            "length": OPEN.len() + self.items.len() + END.len(),
        });
        self.envelope.extend(header.to_string().into_bytes());
        for part in [b"\n", OPEN, &self.items, END, b"\n"] {
            self.envelope.extend_from_slice(part);
        }
        self.items.clear();
        self.count = 0;
    }

    fn finish(mut self) -> Bytes {
        if self.count > 0 {
            self.close();
        }
        self.envelope.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentelemetry_proto::tonic::common::v1::{AnyValue, ArrayValue, KeyValueList};

    fn value(value: Any) -> AnyValue {
        AnyValue { value: Some(value) }
    }

    fn pair(key: &str, of: Any) -> KeyValue {
        KeyValue {
            key: key.to_string(),
            value: Some(value(of)),
            ..Default::default()
        }
    }

    fn valid_span() -> Span {
        Span {
            trace_id: vec![1; 16],
            span_id: vec![2; 8],
            name: "work".to_string(),
            start_time_unix_nano: 1_766_500_000_123_456_789,
            end_time_unix_nano: 1_766_500_001_000_000_000,
            ..Default::default()
        }
    }

    /// Relay's `otel_value_to_attribute`.
    #[test]
    fn every_kind_of_value_is_an_attribute() {
        let list = || {
            vec![
                value(Any::IntValue(1)),
                value(Any::ArrayValue(ArrayValue::default())),
                value(Any::StringValue("two".to_string())),
            ]
        };
        let cases = [
            (
                Any::StringValue("a".into()),
                json!({ "type": "string", "value": "a" }),
            ),
            (
                Any::BoolValue(true),
                json!({ "type": "boolean", "value": true }),
            ),
            (Any::IntValue(-7), json!({ "type": "integer", "value": -7 })),
            (
                Any::DoubleValue(0.5),
                json!({ "type": "double", "value": 0.5 }),
            ),
            (
                Any::BytesValue(b"b".to_vec()),
                json!({ "type": "string", "value": "b" }),
            ),
            (
                Any::ArrayValue(ArrayValue { values: list() }),
                json!({ "type": "array", "value": [1, "two"] }),
            ),
            (
                Any::KvlistValue(KeyValueList {
                    values: vec![pair("k", Any::IntValue(1))],
                }),
                json!({ "type": "string", "value": "{\"k\":1}" }),
            ),
        ];
        for (from, to) in cases {
            assert_eq!(attribute(&from), Some(to), "{from:?}");
        }
        assert_eq!(attribute(&Any::BytesValue(vec![0xff])), None);
        assert_eq!(attribute(&Any::DoubleValue(f64::NAN)), None);
    }

    #[test]
    fn a_span_keeps_its_times_to_the_microsecond() {
        let span = span_v2(&valid_span(), &Map::new()).unwrap();
        assert_eq!(span["start_timestamp"], "2025-12-23T14:26:40.123456Z");
        assert_eq!(span["end_timestamp"], "2025-12-23T14:26:41.000000Z");
    }

    /// Relay's `SpanId::try_from`, and `TraceId::try_from_slice_or_random`.
    #[test]
    fn a_span_needs_a_valid_id_and_gets_a_trace() {
        let of = |trace_id: Vec<u8>, span_id: Vec<u8>| {
            let span = Span {
                trace_id,
                span_id,
                ..valid_span()
            };
            span_v2(&span, &Map::new())
        };
        for span_id in [vec![], vec![2; 4], vec![0; 8]] {
            assert!(of(vec![1; 16], span_id.clone()).is_none(), "{span_id:?}");
        }
        assert_eq!(
            of(vec![1; 16], vec![2; 8]).unwrap()["trace_id"],
            "01".repeat(16)
        );
        for trace_id in [vec![], vec![0; 16], vec![1; 4]] {
            let span = of(trace_id.clone(), vec![2; 8]).unwrap();
            let given = span["trace_id"].as_str().unwrap();
            assert_eq!(given.len(), 32, "{trace_id:?}");
            assert_ne!(given, "0".repeat(32));
        }
    }

    #[test]
    fn a_segment_is_named_after_its_own_span() {
        let named = |parent: Vec<u8>, flags| {
            let span = Span {
                parent_span_id: parent,
                flags,
                attributes: vec![
                    pair("sentry.segment.id", Any::StringValue("03".repeat(8))),
                    pair("sentry.segment.name", Any::StringValue("other".into())),
                ],
                ..valid_span()
            };
            span_v2(&span, &Map::new()).unwrap()["attributes"].clone()
        };
        let root = named(vec![], 0);
        assert_eq!(root["sentry.segment.id"]["value"], "02".repeat(8));
        assert_eq!(root["sentry.segment.name"]["value"], "work");
        assert_eq!(root.get("sentry.is_remote"), None);
        let remote = named(vec![3; 8], 0x300);
        assert_eq!(remote["sentry.segment.id"]["value"], "02".repeat(8));
        assert_eq!(remote["sentry.is_remote"]["value"], true);
        let child = named(vec![3; 8], 0x100);
        assert_eq!(child["sentry.segment.id"]["value"], "03".repeat(8));
        assert_eq!(child["sentry.is_remote"]["value"], false);
    }

    #[test]
    fn the_sample_rate_is_read_from_the_trace_state() {
        for (state, rate) in [
            ("ot=th:8", Some(0.5)),
            ("other=1, ot=rv:1;th:c", Some(0.25)),
            ("ot=th:0", Some(1.0)),
            ("", None),
            ("ot=th:", None),
            ("ot=th:C", None),
            ("ot=th:8;th:c", None),
            ("ot=th:800000000000000", None),
        ] {
            assert_eq!(sample_rate(state), rate, "{state}");
        }
        let mut span = Span {
            trace_state: "ot=th:8".into(),
            ..valid_span()
        };
        let rate = |span: &Span| {
            span_v2(span, &Map::new()).unwrap()["attributes"]["sentry.client_sample_rate"]["value"]
                .clone()
        };
        assert_eq!(rate(&span), 0.5);
        span.attributes = vec![pair("sentry.client_sample_rate", Any::DoubleValue(0.1))];
        assert_eq!(rate(&span), 0.1);
    }

    /// An all-zero parent is no parent, and an unknown one is a local one.
    #[test]
    fn a_segment_has_no_parent_or_a_remote_one() {
        for (parent, flags, expected) in [
            (vec![], 0, true),
            (vec![0; 8], 0, true),
            (vec![3; 8], 0, false),
            (vec![3; 8], 0x100, false),
            (vec![3; 8], 0x200, false),
            (vec![3; 8], 0x301, true),
        ] {
            let span = Span {
                parent_span_id: parent,
                flags,
                ..valid_span()
            };
            let v2 = span_v2(&span, &Map::new()).unwrap();
            assert_eq!(v2["is_segment"], expected, "{span:?}");
        }
    }

    #[test]
    fn a_spans_own_attributes_win_over_its_resources() {
        let resource = Resource {
            attributes: vec![pair("service.version", Any::StringValue("2.0".into()))],
            ..Default::default()
        };
        let shared = shared_attributes(&resource_attributes(Some(&resource)), None);
        assert_eq!(shared["sentry.release"]["value"], "2.0");
        let span = Span {
            attributes: vec![pair("sentry.release", Any::StringValue("mine".into()))],
            ..valid_span()
        };
        let v2 = span_v2(&span, &shared).unwrap();
        assert_eq!(v2["attributes"]["sentry.release"]["value"], "mine");
    }

    /// 100,000 scopes of a 1 MB resource: a copy for each would be 100 GB.
    #[test]
    fn a_scope_without_valid_spans_copies_nothing() {
        use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans};
        let empty = ScopeSpans::default();
        let invalid = ScopeSpans {
            spans: vec![Span::default()],
            ..Default::default()
        };
        let traces = TracesData {
            resource_spans: vec![ResourceSpans {
                resource: Some(Resource {
                    attributes: vec![pair("big", Any::StringValue("x".repeat(1_000_000)))],
                    ..Default::default()
                }),
                scope_spans: [vec![empty; 50_000], vec![invalid; 50_000]].concat(),
                ..Default::default()
            }],
        };
        let start = std::time::Instant::now();
        let envelope = envelope(&traces.encode_to_vec(), Format::Protobuf).unwrap();
        assert_eq!(&envelope[..], b"{}\n");
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    }

    #[test]
    fn messages_are_counted_wherever_they_are_nested() {
        let nested = Any::KvlistValue(KeyValueList {
            values: vec![pair(
                "list",
                Any::ArrayValue(ArrayValue {
                    values: vec![AnyValue::default(); 5],
                }),
            )],
        });
        let traces = TracesData {
            resource_spans: vec![opentelemetry_proto::tonic::trace::v1::ResourceSpans {
                scope_spans: vec![opentelemetry_proto::tonic::trace::v1::ScopeSpans {
                    spans: vec![Span {
                        attributes: vec![pair("nested", nested)],
                        ..valid_span()
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            }],
        };
        // The resource's and the scope's spans, the span, its attribute, its
        // list of pairs, the pair in it, its array and the 5 values of that.
        let count = count_messages(&traces.encode_to_vec(), Kind::Traces).unwrap();
        assert_eq!(count, 12);
    }
}
