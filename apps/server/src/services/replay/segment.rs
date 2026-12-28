//! One segment as an envelope brings it, read the way Relay and Sentry's
//! consumer read it.

use std::collections::HashMap;
use std::io::Read;
use std::net::IpAddr;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use serde::de::IgnoredAny;
use serde_json::Value;
use uuid::Uuid;

use crate::digest::replay_issues;
use crate::error::{AppError, AppResult};
use crate::ingest::parser::strip_nul_escapes;
use crate::models::trace_metric::{Arrival, ip_of};
use crate::protocol::{clamp, clock_drift, extract_timestamp};

/// Relay's `max_replay_uncompressed_size`: a recording inflating past it is
/// dropped, so a small zlib body cannot make the server allocate gigabytes.
const MAX_UNCOMPRESSED: u64 = 100 * 1024 * 1024;

/// The longest a tag, its key or a selector may be: what Relay cuts a tag to,
/// and short enough for Postgres to index.
const MAX_TAG: usize = 200;
/// Longer than any selector the SDK writes (it stops at 80 characters or so),
/// and short enough to index.
const MAX_SELECTOR: usize = 500;
/// What Relay cuts a request's URL to.
const MAX_URL: usize = 2048;

/// One segment of a replay as an envelope brings it.
pub struct ReplaySegment {
    /// The `replay_event` JSON; absent for a standalone recording.
    pub event: Option<Bytes>,
    /// The `replay_recording`: a header line and the rrweb JSON.
    pub recording: Bytes,
    /// The MP4 of the screen, from a mobile SDK.
    pub video: Option<Bytes>,
    /// What scrubs the recording before it is stored, if anything does.
    pub scrubber: Option<std::sync::Arc<crate::pii::Scrubber>>,
}

impl ReplaySegment {
    /// Reads a `replay_video` item: a msgpack map of the other two items and
    /// the video, each as bytes.
    pub fn from_video(payload: &Bytes) -> AppResult<Self> {
        let invalid = || AppError::Validation("invalid replay_video".into());
        let mut entries = msgpack_bytes_map(payload).ok_or_else(invalid)?;
        let mut take = |key: &[u8]| entries.remove(key).ok_or_else(invalid);
        let segment = Self {
            // The parser's own pass leaves what is inside a package alone.
            event: Some(
                strip_nul_escapes(&take(b"replay_event")?)
                    .into_owned()
                    .into(),
            ),
            recording: take(b"replay_recording")?,
            video: Some(take(b"replay_video")?),
            scrubber: None,
        };
        if segment.video.as_ref().is_some_and(|video| video.is_empty()) {
            return Err(AppError::Validation("replay_video without a video".into()));
        }
        Ok(segment)
    }
}

/// A segment read: what is stored of it.
pub(super) struct Segment {
    pub number: u16,
    pub rrweb: Vec<u8>,
    pub video: Option<Bytes>,
    pub started: DateTime<Utc>,
    pub finished: DateTime<Utc>,
    pub about: About,
    pub tags: Vec<(String, String)>,
    pub traces: Vec<String>,
    pub urls: Vec<String>,
    /// The selector of each dead click, and whether it was a rage click.
    pub clicks: Vec<(String, bool)>,
    /// The events of the issues it raises.
    pub raised: Vec<(Uuid, Value)>,
}

impl Segment {
    /// Reads a segment of the replay `id`. CPU work, up to a second for a
    /// large one. A malformed segment is a `Validation` error.
    pub fn read(id: Uuid, sent: ReplaySegment, arrival: &Arrival) -> AppResult<Self> {
        // The scrubber reads it as a list of events, which tells a broken
        // one apart too: it is read once, not twice.
        let (number, mut rrweb) = recording_json(&sent.recording, sent.scrubber.is_none())?;
        if let Some(scrubber) = &sent.scrubber {
            match scrubber.recording(&rrweb) {
                Ok(Some(scrubbed)) => rrweb = scrubbed,
                Ok(None) => {}
                Err(e) => {
                    return Err(AppError::Validation(format!(
                        "invalid replay_recording: {e}"
                    )));
                }
            }
        }
        let mut event = match sent.event {
            Some(event) => replay_event(&event)?,
            None => Value::Null,
        };
        fill_address(&mut event, arrival.client_ip.as_deref().and_then(ip_of));
        let timestamp = extract_timestamp(&event, "timestamp");
        let received = arrival.received_at;
        let drift = clock_drift(timestamp.unwrap_or(received), arrival.sent_at, received);
        let finished = timestamp.map_or(received, |at| at + drift);
        let started =
            extract_timestamp(&event, "replay_start_timestamp").map_or(finished, |at| at + drift);
        let crumbs = replay_issues::breadcrumbs(&rrweb);
        Ok(Self {
            number,
            rrweb,
            video: sent.video,
            started,
            finished,
            about: About::of(&event),
            tags: tags_of(&event)
                .iter()
                .map(|(key, value)| (clamp(key, MAX_TAG), clamp(value, MAX_TAG)))
                .collect(),
            traces: strings(&event, "trace_ids", 64),
            urls: strings(&event, "urls", MAX_URL),
            clicks: crumbs
                .iter()
                .filter_map(replay_issues::dead_click)
                .map(|(selector, is_rage)| (clamp(selector, MAX_SELECTOR), is_rage))
                .collect(),
            // Sentry raises none without a `replay_event` to describe them.
            raised: if event.is_null() {
                Vec::new()
            } else {
                replay_issues::occurrences(id, number, &event, &crumbs)
            },
        })
    }
}

/// A `replay_event` with the two fields Relay requires of one.
fn replay_event(payload: &[u8]) -> AppResult<Value> {
    let invalid = |what: &str| AppError::Validation(format!("invalid replay_event: {what}"));
    let event: Value = serde_json::from_slice(payload).map_err(|e| invalid(&e.to_string()))?;
    if event["replay_id"].as_str().is_none() {
        return Err(invalid("no replay_id"));
    }
    if segment_number(&event["segment_id"]).is_none() {
        return Err(invalid("no valid segment_id"));
    }
    Ok(event)
}

/// A segment's number, which an SDK may send as text.
fn segment_number(value: &Value) -> Option<u16> {
    match value {
        Value::Number(n) => n.as_u64()?.try_into().ok(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// A `replay_recording` payload: the segment's number, from its header line,
/// and its rrweb JSON, the body inflated when it is zlib (Relay: a body
/// starting with `[` is plain JSON). With `validate`, one that is not a JSON
/// array, which would break the player's reading of every other segment,
/// is an error.
fn recording_json(payload: &[u8], validate: bool) -> AppResult<(u16, Vec<u8>)> {
    let invalid = |what: &str| AppError::Validation(format!("invalid replay_recording: {what}"));
    let newline = payload
        .iter()
        .position(|&b| b == b'\n')
        .ok_or_else(|| invalid("no headers found"))?;
    let number = serde_json::from_slice::<Value>(&payload[..newline])
        .ok()
        .and_then(|header| segment_number(header.get("segment_id")?))
        .ok_or_else(|| invalid("no valid segment_id"))?;
    let body = &payload[newline + 1..];
    let json = match body.first() {
        None => return Err(invalid("no body found")),
        Some(b'[') => body.to_vec(),
        Some(_) => {
            let mut json = Vec::new();
            flate2::read::ZlibDecoder::new(body)
                .take(MAX_UNCOMPRESSED + 1)
                .read_to_end(&mut json)
                .map_err(|e| invalid(&e.to_string()))?;
            json
        }
    };
    if json.len() as u64 > MAX_UNCOMPRESSED {
        return Err(invalid("too large"));
    }
    if validate {
        serde_json::from_slice::<Vec<IgnoredAny>>(&json).map_err(|e| invalid(&e.to_string()))?;
    }
    Ok((number, json))
}

const AUTO: &str = "{{auto}}";

/// Relay's `normalize_ip_addresses`: `{{auto}}` stands for the connection's
/// address, and so does none at all from a browser or an Apple SDK. The SDK
/// decides with `sdk.settings.infer_ip`; without it, `REMOTE_ADDR` fills in a
/// missing one too.
fn fill_address(event: &mut Value, client: Option<IpAddr>) {
    let infer = match event.pointer("/sdk/settings/infer_ip") {
        None | Some(Value::Null) => "legacy",
        Some(Value::String(s)) if s == "auto" || s == "legacy" => s,
        Some(_) => "never",
    }
    .to_string();
    let client = client.filter(|_| infer != "never").map(|ip| ip.to_string());

    let mut remote = None;
    if let Some(env) = event
        .pointer_mut("/request/env")
        .and_then(Value::as_object_mut)
    {
        match env.get("REMOTE_ADDR").and_then(Value::as_str) {
            Some(AUTO) => {
                match &client {
                    Some(ip) => env.insert("REMOTE_ADDR".into(), ip.as_str().into()),
                    None => env.remove("REMOTE_ADDR"),
                };
                remote = client.clone();
            }
            Some(ip) => remote = ip.parse::<IpAddr>().ok().map(|ip| ip.to_string()),
            None => {}
        }
    }

    let sent = event.pointer("/user/ip_address").and_then(Value::as_str);
    let auto = sent == Some(AUTO);
    if sent.is_some() && !auto {
        return;
    }
    let browser_or_apple = matches!(
        event["platform"].as_str(),
        Some("javascript" | "cocoa" | "objc")
    );
    let address = match infer.as_str() {
        "never" => None,
        "legacy" if !auto && !browser_or_apple => remote,
        _ => remote.or(client),
    };
    match address {
        Some(ip) => {
            let Some(event) = event.as_object_mut() else {
                return;
            };
            let user = event.entry("user").or_insert(Value::Null);
            if user.is_null() {
                *user = serde_json::json!({});
            }
            if let Some(user) = user.as_object_mut() {
                user.insert("ip_address".into(), ip.into());
            }
        }
        None if auto => {
            if let Some(user) = event["user"].as_object_mut() {
                user.remove("ip_address");
            }
        }
        None => {}
    }
}

/// A tag's value as text; an empty one is no tag.
fn tag_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// The tags a `replay_event` was sent with, as an object or as pairs.
pub(crate) fn own_tags(event: &Value) -> Vec<(String, String)> {
    let mut tags = Vec::new();
    match event.get("tags") {
        Some(Value::Object(map)) => {
            tags.extend(
                map.iter()
                    .filter_map(|(k, v)| Some((k.clone(), tag_text(v)?))),
            );
        }
        Some(Value::Array(pairs)) => {
            tags.extend(pairs.iter().filter_map(|pair| {
                Some((pair.get(0)?.as_str()?.to_string(), tag_text(pair.get(1)?)?))
            }));
        }
        _ => {}
    }
    tags
}

/// What Sentry's Tags tab lists for a `replay_event`: its own tags, sent as
/// an object or as pairs, and the fields it merges in
/// (`mapResponseToReplayRecord`): browser, device, os, sdk, user, release
/// (as `releases`), environment, platform and the replay's type.
fn tags_of(event: &Value) -> Vec<(String, String)> {
    let mut tags = own_tags(event);
    let fields = [
        ("browser.name", "/contexts/browser/name"),
        ("browser.version", "/contexts/browser/version"),
        ("device.brand", "/contexts/device/brand"),
        ("device.family", "/contexts/device/family"),
        ("device.model", "/contexts/device/model"),
        ("device.model_id", "/contexts/device/model_id"),
        ("device.name", "/contexts/device/name"),
        ("os.name", "/contexts/os/name"),
        ("os.version", "/contexts/os/version"),
        ("sdk.name", "/sdk/name"),
        ("sdk.version", "/sdk/version"),
        ("environment", "/environment"),
        ("platform", "/platform"),
        ("releases", "/release"),
        ("replayType", "/replay_type"),
        ("user.id", "/user/id"),
        ("user.username", "/user/username"),
        ("user.email", "/user/email"),
        ("user.ip", "/user/ip_address"),
        ("user.geo.city", "/user/geo/city"),
        ("user.geo.country_code", "/user/geo/country_code"),
        ("user.geo.region", "/user/geo/region"),
        ("user.geo.subdivision", "/user/geo/subdivision"),
    ];
    for (key, pointer) in fields {
        if let Some(value) = event.pointer(pointer).and_then(tag_text) {
            tags.push((key.to_string(), value));
        }
    }
    // Relay fills browser and os in from the User-Agent when the SDK sent
    // no context, as the list's own columns do.
    for (key, value) in [
        (
            "browser.name",
            crate::services::web_vitals::event_browser(event),
        ),
        ("os.name", crate::services::web_vitals::event_os(event)),
    ] {
        if let Some(value) = value.filter(|_| !tags.iter().any(|(k, _)| k == key)) {
            tags.push((key.to_string(), value));
        }
    }
    tags
}

/// The texts in `event`'s list `key`, each cut at `max`.
fn strings(event: &Value, key: &str, max: usize) -> Vec<String> {
    event
        .get(key)
        .and_then(|list| list.as_array())
        .into_iter()
        .flatten()
        .filter_map(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .map(|value| clamp(value, max))
        .collect()
}

/// What a `replay_event` says about where it was recorded, as the list
/// shows it.
pub(super) struct About {
    pub url: Option<String>,
    pub user: Option<String>,
    pub browser: Option<String>,
    pub os: Option<String>,
    pub release: Option<String>,
    pub environment: Option<String>,
}

impl About {
    fn of(event: &Value) -> Self {
        // A user id may be sent as a number.
        let text = |pointer: &str| match event.pointer(pointer)? {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        };
        Self {
            url: text("/urls/0").or_else(|| text("/request/url")),
            // Sentry's replay list names a user by the first of these.
            user: text("/user/email")
                .or_else(|| text("/user/username"))
                .or_else(|| text("/user/id"))
                .or_else(|| text("/user/ip_address")),
            browser: crate::services::web_vitals::event_browser(event),
            os: crate::services::web_vitals::event_os(event),
            release: text("/release"),
            environment: text("/environment"),
        }
    }
}

/// A msgpack map whose keys and values are all strings or bytes, the only
/// kind a `replay_video` is. The values share `payload`'s buffer.
fn msgpack_bytes_map(payload: &Bytes) -> Option<HashMap<Vec<u8>, Bytes>> {
    fn take(rest: &mut Bytes, len: usize) -> Option<Bytes> {
        (len <= rest.len()).then(|| rest.split_to(len))
    }
    /// A big-endian length of `width` bytes.
    fn length(rest: &mut Bytes, width: usize) -> Option<usize> {
        Some(
            take(rest, width)?
                .iter()
                .fold(0, |len, &byte| len << 8 | usize::from(byte)),
        )
    }
    fn bytes(rest: &mut Bytes) -> Option<Bytes> {
        let len = match length(rest, 1)? {
            fixstr @ 0xa0..=0xbf => fixstr & 0x1f,
            0xc4 | 0xd9 => length(rest, 1)?,
            0xc5 | 0xda => length(rest, 2)?,
            0xc6 | 0xdb => length(rest, 4)?,
            _ => return None,
        };
        take(rest, len)
    }
    let mut rest = payload.clone();
    let entries = match length(&mut rest, 1)? {
        fixmap @ 0x80..=0x8f => fixmap & 0x0f,
        0xde => length(&mut rest, 2)?,
        0xdf => length(&mut rest, 4)?,
        _ => return None,
    };
    (0..entries)
        .map(|_| Some((bytes(&mut rest)?.to_vec(), bytes(&mut rest)?)))
        .collect()
}
