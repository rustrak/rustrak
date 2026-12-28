//! Personal data taken out of an item before anything stores it: the data
//! scrubber ([`crate::pii`]), and with "Prevent Storing of IP Addresses"
//! the fields Relay removes with `scrubIpAddresses` (`relay-pii`
//! `KNOWN_IP_FIELDS`). An error's or a transaction's are the scrubber's,
//! which empties them and records it in `_meta`; here go the rest.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::Value;

use super::EnvelopeItemKind;
use super::envelope::Attachment;
use crate::models::span_v2::rename_deprecated;
use crate::pii::{DataScrubbing, Item, Scrubber};

/// Where an event holds an address: the object, and its key.
const EVENT_FIELDS: [(&str, &str); 3] = [
    ("/user", "ip_address"),
    ("/request/env", "REMOTE_ADDR"),
    ("/sdk", "client_ip"),
];

/// The attributes of a log, span or metric that hold one, and the keys of
/// a legacy span's `data` that do. Relay's `@ip:replace` also catches these
/// in span data; until that runs here (#662), they are removed by name.
/// The last two are their older names, which a v2 span keeps beside them.
const ATTRIBUTES: [&str; 4] = [
    "client.address",
    "user.ip_address",
    "http.client_ip",
    "sentry.user.ip",
];

/// What is taken out of an item before it is stored: the data scrubber's
/// work and, with `scrub_ip_addresses`, the client's address.
#[derive(Clone, Default)]
pub struct Scrub {
    scrub_ip: bool,
    scrubber: Option<Arc<Scrubber>>,
}

impl Scrub {
    pub fn new(settings: &DataScrubbing) -> Self {
        Self {
            scrub_ip: settings.scrub_ip_addresses,
            scrubber: Scrubber::cached(settings),
        }
    }

    /// Scrubs `json`, an item of kind `item`, where it is parsed anyway:
    /// errors in the digest, transactions and spans where they are stored.
    /// Says whether anything changed.
    pub fn value(&self, item: Item, json: &mut Value) -> bool {
        let removed = self.scrub_ip
            && match item {
                // An event's own fields are the data scrubber's, which
                // leaves them empty and says so in `_meta`, as Relay does.
                Item::Event => event_spans(json),
                Item::Replay => event(json),
                Item::Span => span(json),
                Item::Logs | Item::Spans | Item::TraceMetrics => container(json),
            };
        let scrubbed = self
            .scrubber
            .as_deref()
            .is_some_and(|s| s.scrub(item, json));
        removed || scrubbed
    }

    /// `item` scrubbed, for the kinds whose processors read typed structs
    /// rather than JSON: logs, metrics and v2 spans. The others are
    /// scrubbed with [`Self::value`] where they are parsed.
    pub fn item(&self, item: EnvelopeItemKind) -> EnvelopeItemKind {
        use EnvelopeItemKind::*;
        match item {
            Log(p) => Log(self.edit(p, Item::Logs)),
            TraceMetric(p) => TraceMetric(self.edit(p, Item::TraceMetrics)),
            SpanV2Batch(p) => SpanV2Batch(self.edit(p, Item::Spans)),
            other => other,
        }
    }

    /// `attachment` scrubbed, as Relay scrubs one with Advanced Data
    /// Scrubbing rules (see [`Scrubber::attachment`]).
    pub fn attachment(&self, mut attachment: Attachment) -> Attachment {
        let kind = attachment.attachment_type.as_deref();
        // One too large to be kept is dropped later on, unread.
        let fits = attachment.payload.len() <= super::MAX_ATTACHMENT_SIZE;
        let Some(scrubber) = self
            .scrubber
            .as_deref()
            .filter(|s| fits && s.scrubs_attachment(kind))
        else {
            return attachment;
        };
        let mut data = attachment.payload.to_vec();
        let name = attachment.filename.as_deref().unwrap_or_default();
        if scrubber.attachment(name, attachment.attachment_type.as_deref(), &mut data) {
            attachment.payload = data.into();
        }
        attachment
    }

    /// What scrubs a replay's recording, which is read where it is stored.
    pub fn scrubber(&self) -> Option<Arc<Scrubber>> {
        self.scrubber.clone()
    }

    /// A `replay_event`, or the one in a `replay_video`, scrubbed.
    pub fn replay_event(&self, payload: Bytes) -> Bytes {
        self.edit(payload, Item::Replay)
    }

    /// `payload` scrubbed as `item`, or as it was when there is nothing to
    /// do, it is not JSON (it is rejected later) or nothing changed.
    fn edit(&self, payload: Bytes, item: Item) -> Bytes {
        if !self.scrub_ip && self.scrubber.is_none() {
            return payload;
        }
        let Ok(mut json) = serde_json::from_slice::<Value>(&payload) else {
            return payload;
        };
        // Before it is scrubbed, as Relay does: a rule names the current ones.
        if item == Item::Spans
            && let Some(spans) = json.get_mut("items").and_then(Value::as_array_mut)
        {
            for span in spans {
                if let Some(attributes) = span.get_mut("attributes").and_then(Value::as_object_mut)
                {
                    rename_deprecated(attributes);
                }
            }
        }
        if !self.value(item, &mut json) {
            return payload;
        }
        serde_json::to_vec(&json).map_or(payload, Bytes::from)
    }
}

fn event(event: &mut Value) -> bool {
    let mut removed = false;
    for (object, key) in EVENT_FIELDS {
        if let Some(object) = event.pointer_mut(object).and_then(Value::as_object_mut) {
            removed |= object.remove(key).is_some();
        }
    }
    event_spans(event) || removed
}

/// A transaction's own span and its children.
fn event_spans(event: &mut Value) -> bool {
    let mut removed = false;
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
