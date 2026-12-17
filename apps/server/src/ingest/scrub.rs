//! Sentry's "Prevent Storing of IP Addresses": the fields Relay removes with
//! `scrubIpAddresses` (`relay-pii` `KNOWN_IP_FIELDS`), taken out of an item
//! before anything stores it.

use bytes::Bytes;
use serde_json::Value;

use super::EnvelopeItemKind;

/// Where an event holds an address: the object, and its key.
const EVENT_FIELDS: [(&str, &str); 3] = [
    ("/user", "ip_address"),
    ("/request/env", "REMOTE_ADDR"),
    ("/sdk", "client_ip"),
];

/// The attributes of a log, span or metric that hold one, and the keys of
/// a legacy span's `data` that do. Relay's `@ip:replace` also catches these
/// in span data; until that runs here (#662), they are removed by name.
const ATTRIBUTES: [&str; 2] = ["client.address", "user.ip_address"];

/// `item` without the client's IP address.
pub fn item(item: EnvelopeItemKind) -> EnvelopeItemKind {
    use EnvelopeItemKind::*;
    match item {
        Event(p) => Event(edit(p, event)),
        Transaction(p) => Transaction(edit(p, event)),
        Feedback(p) => Feedback(edit(p, event)),
        Log(p) => Log(edit(p, container)),
        TraceMetric(p) => TraceMetric(edit(p, container)),
        SpanV2Batch(p) => SpanV2Batch(edit(p, container)),
        Span(p) => Span(edit(p, span)),
        other => other,
    }
}

/// A `replay_event`, or the one in a `replay_video`, without it. The
/// recording is left alone, as Relay leaves it.
pub fn replay_event(payload: Bytes) -> Bytes {
    edit(payload, event)
}

/// `payload` after `remove`, or as it was when it is not JSON (it is
/// rejected later) or `remove` found nothing.
fn edit(payload: Bytes, remove: fn(&mut Value) -> bool) -> Bytes {
    let Ok(mut json) = serde_json::from_slice::<Value>(&payload) else {
        return payload;
    };
    if !remove(&mut json) {
        return payload;
    }
    serde_json::to_vec(&json).map_or(payload, Bytes::from)
}

fn event(event: &mut Value) -> bool {
    let mut removed = false;
    for (object, key) in EVENT_FIELDS {
        if let Some(object) = event.pointer_mut(object).and_then(Value::as_object_mut) {
            removed |= object.remove(key).is_some();
        }
    }
    // A transaction's own span and its children.
    removed |= without_attributes(event.pointer_mut("/contexts/trace/data"));
    if let Some(spans) = event.get_mut("spans").and_then(Value::as_array_mut) {
        for child in spans {
            removed |= span(child);
        }
    }
    removed
}

fn span(span: &mut Value) -> bool {
    without_attributes(span.get_mut("data"))
}

/// `attributes` without the [`ATTRIBUTES`] keys.
fn without_attributes(attributes: Option<&mut Value>) -> bool {
    let Some(attributes) = attributes.and_then(Value::as_object_mut) else {
        return false;
    };
    let mut removed = false;
    for key in ATTRIBUTES {
        removed |= attributes.remove(key).is_some();
    }
    removed
}

/// A `{"items": [...]}` container whose items carry `attributes`.
fn container(container: &mut Value) -> bool {
    let Some(items) = container.get_mut("items").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut removed = false;
    for item in items {
        removed |= without_attributes(item.get_mut("attributes"));
    }
    removed
}
