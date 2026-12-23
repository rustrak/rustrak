//! Data scrubbing in a replay's recording (`Scrubber::recording`): as
//! Relay scrubs one, only the strings of the SDK's own events (`type` 5)
//! under `data.payload.description` and `data.payload.data`.

use rustrak::pii::{DataScrubbing, Scrubber};
use serde_json::{Value, json};

/// `rrweb` scrubbed with `settings`: `None` when nothing changed.
fn recording(settings: &DataScrubbing, rrweb: &Value) -> Option<Value> {
    let scrubber = Scrubber::new(settings).expect("settings that scrub");
    let bytes = serde_json::to_vec(rrweb).unwrap();
    let out = scrubber.recording(&bytes).expect("a valid recording")?;
    Some(serde_json::from_slice(&out).expect("JSON"))
}

fn defaults() -> DataScrubbing {
    DataScrubbing::default()
}

fn span(description: &str, data: Value) -> Value {
    json!({
        "type": 5,
        "timestamp": 1,
        "data": {
            "tag": "performanceSpan 127.0.0.1",
            "payload": {
                "op": "resource.fetch 4111 1111 1111 1111",
                "description": description,
                "startTimestamp": 1.5,
                "data": data,
            }
        }
    })
}

#[test]
fn a_card_in_a_span_s_description_is_filtered() {
    let rrweb = json!([span(
        "https://api.example.com/?card=4111 1111 1111 1111",
        json!({})
    )]);
    let out = recording(&defaults(), &rrweb).expect("changed");
    assert_eq!(
        out[0]["data"]["payload"]["description"],
        "https://api.example.com/?card=[Filtered]"
    );
    // Neither the tag nor the op is under the scrubbed paths.
    assert_eq!(out[0]["data"]["tag"], "performanceSpan 127.0.0.1");
    assert_eq!(
        out[0]["data"]["payload"]["op"],
        "resource.fetch 4111 1111 1111 1111"
    );
}

#[test]
fn a_request_s_body_and_headers_are_scrubbed_by_key_and_value() {
    let settings = DataScrubbing {
        scrub_ip_addresses: true,
        ..defaults()
    };
    let rrweb = json!([span(
        "https://api.example.com/login",
        json!({
            "method": "POST 127.0.0.1",
            "statusCode": 200,
            "request": {
                "size": 10,
                "headers": { "authorization": "Basic abc" },
                "body": { "api_key": "secret", "items": [{ "password": "a" }, "ok"], "ip": "my IP: 10.0.0.1", "secret": ["a", "b"] }
            }
        })
    )]);
    let out = recording(&settings, &rrweb).expect("changed");
    let data = &out[0]["data"]["payload"]["data"];
    assert_eq!(data["method"], "POST [ip]");
    assert_eq!(data["statusCode"], 200);
    assert_eq!(data["request"]["size"], 10);
    assert_eq!(data["request"]["headers"]["authorization"], "[Filtered]");
    assert_eq!(data["request"]["body"]["api_key"], "[Filtered]");
    // An array's items are at the array's own key.
    assert_eq!(
        data["request"]["body"]["items"],
        json!([{ "password": "[Filtered]" }, "ok"])
    );
    assert_eq!(data["request"]["body"]["ip"], "my IP: [ip]");
    assert_eq!(
        data["request"]["body"]["secret"],
        json!(["[Filtered]", "[Filtered]"])
    );
}

#[test]
fn a_breadcrumb_s_message_is_kept() {
    let rrweb = json!([{
        "type": 5,
        "timestamp": 1,
        "data": {
            "tag": "breadcrumb",
            "payload": {
                "category": "console",
                "message": "card 4111 1111 1111 1111",
                "data": { "arguments": ["card 4111 1111 1111 1111"] }
            }
        }
    }]);
    let out = recording(&defaults(), &rrweb).expect("changed");
    let payload = &out[0]["data"]["payload"];
    assert_eq!(payload["message"], "card 4111 1111 1111 1111");
    assert_eq!(payload["data"]["arguments"], json!(["card [Filtered]"]));
}

#[test]
fn the_page_itself_is_left_alone() {
    // A full snapshot and an input: what the SDK masks, never Relay.
    let rrweb = json!([
        {
            "type": 2,
            "timestamp": 1,
            "data": { "node": { "type": 3, "textContent": "card 4111 1111 1111 1111", "id": 1 } }
        },
        {
            "type": 3,
            "timestamp": 2,
            "data": { "source": 5, "text": "password 4111 1111 1111 1111", "id": 1 }
        },
        { "type": 4, "timestamp": 3, "data": { "href": "https://a.example.com/?card=4111 1111 1111 1111" } },
        // Only the SDK's own events are read for the paths below.
        { "type": 6, "timestamp": 4, "data": { "payload": { "description": "4111 1111 1111 1111" } } }
    ]);
    assert_eq!(recording(&defaults(), &rrweb), None);
}

#[test]
fn an_unchanged_recording_is_kept_as_it_was() {
    let rrweb = json!([span("https://api.example.com/", json!({ "size": 1 }))]);
    assert_eq!(recording(&defaults(), &rrweb), None);
}

#[test]
fn the_events_around_a_scrubbed_one_keep_their_bytes() {
    let scrubber = Scrubber::new(&defaults()).unwrap();
    let raw = concat!(
        r#"[{"type":2, "timestamp":1,"data":{"z":1, "a":"4111 1111 1111 1111"}},"#,
        r#"{"type":5,"timestamp":2,"data":{"payload":{"description":"4111 1111 1111 1111"}}}]"#
    );
    let out = String::from_utf8(
        scrubber
            .recording(raw.as_bytes())
            .unwrap()
            .expect("changed"),
    )
    .unwrap();
    let kept = r#"[{"type":2, "timestamp":1,"data":{"z":1, "a":"4111 1111 1111 1111"}},"#;
    assert!(out.starts_with(kept), "{out}");
    let events: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(events[1]["data"]["payload"]["description"], "[Filtered]");
}

#[test]
fn a_value_a_rule_removes_is_left_empty() {
    let settings = DataScrubbing {
        scrub_data: false,
        scrub_defaults: false,
        pii_config: Some(
            json!({ "applications": { "$string": ["@anything:remove"] } }).to_string(),
        ),
        ..defaults()
    };
    let rrweb = json!([span(
        "https://api.example.com/",
        json!({ "n": 1, "s": "x" })
    )]);
    let out = recording(&settings, &rrweb).expect("changed");
    assert_eq!(out[0]["data"]["payload"]["description"], "");
    assert_eq!(
        out[0]["data"]["payload"]["data"],
        json!({ "n": 1, "s": "" })
    );
}

#[test]
fn a_selector_names_the_path_from_the_event() {
    let settings = DataScrubbing {
        scrub_data: false,
        scrub_defaults: false,
        pii_config: Some(
            json!({
                "rules": { "x": { "type": "anything", "redaction": { "method": "replace", "text": "[x]" } } },
                "applications": { "data.payload.data.request.body.name": ["x"] }
            })
            .to_string(),
        ),
        ..defaults()
    };
    let rrweb = json!([span(
        "https://api.example.com/",
        json!({ "request": { "body": { "name": "Ada", "other": "Bob" } }, "name": "Eve" })
    )]);
    let out = recording(&settings, &rrweb).expect("changed");
    let data = &out[0]["data"]["payload"]["data"];
    assert_eq!(
        data["request"]["body"],
        json!({ "name": "[x]", "other": "Bob" })
    );
    assert_eq!(data["name"], "Eve");
}

#[test]
fn an_event_without_a_type_is_not_a_recording() {
    let scrubber = Scrubber::new(&defaults()).unwrap();
    for bad in [
        r#"[{"timestamp":1}]"#,
        r#"[1]"#,
        r#"[{"type":300}]"#,
        r#"[{"type":"5"}]"#,
    ] {
        assert!(scrubber.recording(bad.as_bytes()).is_err(), "{bad}");
    }
    assert!(scrubber.recording(b"{}").is_err());
    // Valid events, then more: not one JSON array.
    assert!(scrubber.recording(br#"[{"type":4}] [{"type":4}]"#).is_err());
}

#[test]
fn the_plain_words_are_left_alone() {
    let settings = DataScrubbing {
        scrub_data: false,
        scrub_defaults: false,
        pii_config: Some(
            json!({ "applications": { "$string": ["@anything:remove"] } }).to_string(),
        ),
        ..defaults()
    };
    let rrweb = json!([span(
        "null",
        json!({ "a": "true", "b": "undefined", "c": "" })
    )]);
    assert_eq!(recording(&settings, &rrweb), None);
}

#[test]
fn only_the_scrubbed_event_is_written_again() {
    let scrubber = Scrubber::new(&defaults()).unwrap();
    let event = serde_json::to_string(&span("card=4111 1111 1111 1111", json!({}))).unwrap();
    let rrweb = format!("[ {{\"type\":4,  \"data\":{{}}}} ,\n {event} ,{{\"type\":3}}\n]");
    let out = String::from_utf8(scrubber.recording(rrweb.as_bytes()).unwrap().unwrap()).unwrap();
    assert!(
        out.starts_with("[ {\"type\":4,  \"data\":{}} ,\n {"),
        "{out}"
    );
    assert!(out.ends_with("} ,{\"type\":3}\n]"), "{out}");
    assert!(out.contains("[Filtered]"), "{out}");
}
