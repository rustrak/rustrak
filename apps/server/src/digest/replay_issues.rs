//! The issues Sentry raises from a replay: a rage click and a React
//! hydration error, from the breadcrumbs the browser SDK puts in the
//! recording. Rage clicks group by the element's selector; every hydration
//! error of a project is one issue.

use crate::digest::occurrence::{HYDRATION_ERROR, Kind, RAGE_CLICK};
use crate::ingest::parser::strip_nul_escapes;
use crate::protocol::clamp;
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const SLOW_CLICK: &str = "ui.slowClickDetected";
const HYDRATE_ERROR: &str = "replay.hydrate-error";

/// Events one segment may raise. A segment covers a few seconds and a rage
/// click takes seven; more than this is not a person clicking.
const MAX_PER_SEGMENT: usize = 100;

/// The longest an rrweb event is read as a breadcrumb. One is a few KB; a
/// page's snapshot, tens of MB, only mentions what it looks like.
const MAX_CRUMB: usize = 1024 * 1024;

/// The breadcrumbs in a segment that count as clicks nothing answered or as
/// hydration errors.
pub fn breadcrumbs(rrweb: &[u8]) -> Vec<Value> {
    let holds = |json: &[u8]| {
        [SLOW_CLICK, HYDRATE_ERROR].iter().any(|category| {
            json.windows(category.len())
                .any(|w| w == category.as_bytes())
        })
    };
    // Most segments have none, and most events of those that do are others:
    // a parsed one takes many times its text.
    if !holds(rrweb) {
        return Vec::new();
    }
    let Ok(events) = serde_json::from_slice::<Vec<&RawValue>>(rrweb) else {
        return Vec::new();
    };
    events
        .into_iter()
        .map(|event| event.get().as_bytes())
        .filter(|event| event.len() <= MAX_CRUMB && holds(event))
        .filter_map(|event| serde_json::from_slice::<Value>(&strip_nul_escapes(event)).ok())
        .filter(|event| event["data"]["tag"] == "breadcrumb")
        .filter_map(|mut event| Some(event.pointer_mut("/data/payload")?.take()))
        .filter(|crumb| crumb["category"] == SLOW_CLICK || crumb["category"] == HYDRATE_ERROR)
        .collect()
}

/// A click nothing answered: its selector, and whether it was a rage click.
/// Sentry's rules for `ui.slowClickDetected`: a link, button or input with
/// no change for 7 seconds is dead, and clicked 5 times or more, rage.
pub fn dead_click(crumb: &Value) -> Option<(&str, bool)> {
    if crumb["category"] != SLOW_CLICK {
        return None;
    }
    let data = &crumb["data"];
    let tag = data
        .pointer("/node/tagName")?
        .as_str()?
        .to_ascii_lowercase();
    let dead = data["endReason"] == "timeout"
        && matches!(tag.as_str(), "a" | "button" | "input")
        && data["timeAfterClickMs"].as_f64()? >= 7000.0;
    let selector = crumb["message"].as_str()?;
    dead.then(|| (selector, data["clickCount"].as_u64() >= Some(5)))
}

/// The occurrence events the `crumbs` of a segment raise. `replay_event`
/// describes who was recorded and where, which each event repeats.
pub fn occurrences(
    replay_id: Uuid,
    segment: u16,
    replay_event: &Value,
    crumbs: &[Value],
) -> Vec<(Uuid, Value)> {
    crumbs
        .iter()
        .enumerate()
        .filter_map(|(at, crumb)| {
            let url = crumb
                .pointer("/data/url")
                .and_then(Value::as_str)
                .filter(|url| !url.is_empty());
            let timestamp = crumb["timestamp"].as_f64()?;
            let (kind, fingerprint, subtitle, evidence) = match dead_click(crumb) {
                Some((selector, true)) => {
                    url?;
                    let evidence = click_evidence(selector, &crumb["data"]["node"]);
                    (&RAGE_CLICK, selector, selector, evidence)
                }
                Some((_, false)) => return None,
                None if crumb["category"] == HYDRATE_ERROR => (
                    &HYDRATION_ERROR,
                    "1",
                    "Hydration failed - the server rendered HTML didn't match the client.",
                    json!({}),
                ),
                None => return None,
            };
            let mut event = event_of(kind, replay_id, replay_event, url, timestamp);
            event["occurrence"] = json!({
                "type": kind.issue_type,
                "fingerprint": [fingerprint],
                "title": kind.title,
                "subtitle": subtitle,
                "evidence": evidence,
            });
            let id = occurrence_id(replay_id, segment, at);
            event["event_id"] = json!(id.simple().to_string());
            Some((id, event))
        })
        .take(MAX_PER_SEGMENT)
        .collect()
}

/// The id of the event the breadcrumb `at` of a segment raises: the same for
/// a retry, so it is stored once.
fn occurrence_id(replay_id: Uuid, segment: u16, at: usize) -> Uuid {
    let digest = Sha256::new()
        .chain_update(replay_id.as_bytes())
        .chain_update(segment.to_le_bytes())
        .chain_update((at as u64).to_le_bytes())
        .finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    Uuid::from_bytes(bytes)
}

/// An event of `kind` with what the replay says of where it happened.
fn event_of(
    kind: &Kind,
    replay_id: Uuid,
    replay_event: &Value,
    url: Option<&str>,
    timestamp: f64,
) -> Value {
    let replay_id = replay_id.simple().to_string();
    // The SDK's own contexts first, so none takes the place of the replay.
    let mut contexts = match replay_event.get("contexts") {
        Some(Value::Object(own)) => own.clone(),
        _ => Map::new(),
    };
    contexts.insert("replay".into(), json!({ "replay_id": replay_id }));
    if let Some(trace_id) = replay_event.pointer("/trace_ids/0") {
        contexts.insert("trace".into(), json!({ "trace_id": trace_id }));
    }
    let mut tags = Map::new();
    tags.insert("replayId".into(), json!(replay_id));
    if let Some(url) = url {
        tags.insert("url".into(), json!(url));
    }
    tags.extend(
        crate::services::replay::own_tags(replay_event)
            .into_iter()
            .map(|(key, value)| (key, json!(value))),
    );

    let mut event = json!({
        "type": kind.event_type,
        "timestamp": timestamp,
        "level": "error",
        "environment": "production",
        "culprit": url.unwrap_or_default(),
        "contexts": contexts,
        "tags": tags,
    });
    for key in ["platform", "environment", "release", "dist", "user", "sdk"] {
        if let Some(value) = replay_event.get(key).filter(|value| !value.is_null()) {
            event[key] = value.clone();
        }
    }
    event
}

/// What Sentry shows of a rage click: the element, its selector and the
/// React component it belongs to when the SDK knows it.
fn click_evidence(selector: &str, node: &Value) -> Value {
    let attribute = |key: &str, max: usize| {
        node["attributes"][key]
            .as_str()
            .map(|value| clamp(value.trim(), max))
            .filter(|value| !value.is_empty())
    };
    let mut element = clamp(node["tagName"].as_str().unwrap_or_default(), 32);
    if let Some(id) = attribute("id", 64) {
        element.push_str(&format!("#{id}"));
    }
    if let Some(classes) = attribute("class", 1024) {
        for class in classes.split_whitespace().take(10) {
            element.push_str(&format!(".{class}"));
        }
    }
    for (label, key) in [
        ("aria", "aria-label"),
        ("role", "role"),
        ("alt", "alt"),
        ("data-test-id", "data-testid"),
        ("data-test-id", "data-test-id"),
        ("title", "title"),
        ("data-sentry-component", "data-sentry-component"),
    ] {
        if let Some(value) = attribute(key, 64) {
            element.push_str(&format!("[{label}=\"{value}\"]"));
        }
    }
    let mut evidence = json!({ "clicked_element": element, "selector": selector });
    if let Some(name) = attribute("data-sentry-component", 64) {
        evidence["component_name"] = json!(name);
    }
    evidence
}
