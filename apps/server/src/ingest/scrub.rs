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

/// The attributes of a log, span or metric that hold one.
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
        other => other,
    }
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
    removed
}

/// A `{"items": [...]}` container whose items carry `attributes`.
fn container(container: &mut Value) -> bool {
    let Some(items) = container.get_mut("items").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut removed = false;
    for attributes in items
        .iter_mut()
        .filter_map(|item| item.get_mut("attributes")?.as_object_mut())
    {
        for key in ATTRIBUTES {
            removed |= attributes.remove(key).is_some();
        }
    }
    removed
}
