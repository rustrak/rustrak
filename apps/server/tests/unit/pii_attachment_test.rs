//! Data scrubbing in an event's attachments (`Scrubber::attachment`), as
//! Relay scrubs them: only with Advanced Data Scrubbing rules, each file a
//! `$binary` at `$attachments.'<filename>'`, searched as UTF-8 and as
//! UTF-16LE, and never changing its length.

use rustrak::pii::{DataScrubbing, Scrubber};
use serde_json::{Value, json};

fn settings(config: Value) -> DataScrubbing {
    DataScrubbing {
        pii_config: Some(config.to_string()),
        ..DataScrubbing::default()
    }
}

/// `data`, the file `filename` of `attachment_type`, scrubbed with
/// `config`, and whether it changed.
fn scrubbed_as(
    config: Value,
    filename: &str,
    attachment_type: Option<&str>,
    data: &[u8],
) -> (Vec<u8>, bool) {
    let scrubber = Scrubber::new(&settings(config)).unwrap();
    let mut data = data.to_vec();
    let changed = scrubber.attachment(filename, attachment_type, &mut data);
    (data, changed)
}

fn scrubbed(selector: &str, rule: &str, data: &[u8]) -> Vec<u8> {
    let config = json!({ "applications": { selector: [rule] } });
    scrubbed_as(config, "foo.txt", None, data).0
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

#[test]
fn an_address_is_replaced_and_padded_to_its_length() {
    let out = scrubbed("$attachments.'foo.txt'", "@ip", b"before 127.0.0.1 after");
    assert_eq!(out, b"before [ip]***** after");
}

#[test]
fn each_redaction_keeps_the_length() {
    let file = "$attachments.'foo.txt'";
    assert_eq!(
        scrubbed(file, "@ip:mask", b"a 127.0.0.1 b"),
        b"a ********* b"
    );
    assert_eq!(
        scrubbed(file, "@ip:remove", b"a 127.0.0.1 b"),
        b"a ********* b"
    );
    // The hash, cut to the length of what it stands for.
    assert_eq!(
        scrubbed(file, "@ip:hash", b"a 127.0.0.1 b"),
        b"a AE12FE3B5 b"
    );
}

#[test]
fn a_replacement_longer_than_the_match_is_cut() {
    let config = json!({
        "rules": { "r": { "type": "pattern", "pattern": "ab", "redaction": { "method": "replace", "text": "[long]" } } },
        "applications": { "$attachments.'foo.txt'": ["r"] }
    });
    let (out, changed) = scrubbed_as(config, "foo.txt", None, b"xx ab xx");
    assert_eq!(out, b"xx [l xx");
    assert!(changed);
}

#[test]
fn only_a_card_that_passes_luhn_is_masked() {
    let out = scrubbed(
        "$attachments.'foo.txt'",
        "@creditcard:mask",
        b"a 4510944073809921 b 4111 1111 1111 1111 d",
    );
    assert_eq!(out, b"a 4510944073809921 b ******************* d");
}

#[test]
fn utf_16_text_is_scrubbed_too() {
    let out = scrubbed(
        "$attachments.'foo.txt'",
        "@ip",
        &utf16("before 127.0.0.1 after"),
    );
    assert_eq!(out, utf16("before [ip]***** after"));
    let out = scrubbed(
        "$attachments.'foo.txt'",
        "@creditcard:mask",
        &utf16("a 4510944073809921 b 4111 1111 1111 1111 d"),
    );
    assert_eq!(out, utf16("a 4510944073809921 b ******************* d"));
}

#[test]
fn utf_16_text_among_other_bytes_is_found() {
    // Text at an odd offset is not UTF-16 to Relay; past a lone surrogate
    // it is again.
    let mut data = b"\x01".to_vec();
    data.extend(b"\x00\xd8"); // a lone high surrogate
    data.extend(utf16("ip 127.0.0.1"));
    let mut expected = b"\x01\x00\xd8".to_vec();
    expected.extend(utf16("ip *********"));
    // Odd: the text starts at byte 3, so it is searched from byte 4.
    let out = scrubbed("$attachments.'foo.txt'", "@ip:mask", &data);
    assert_ne!(out, expected);

    let mut data = b"\x00\xd8".to_vec();
    data.extend(utf16("ip 127.0.0.1"));
    let mut expected = b"\x00\xd8".to_vec();
    expected.extend(utf16("ip *********"));
    assert_eq!(
        scrubbed("$attachments.'foo.txt'", "@ip:mask", &data),
        expected
    );
}

#[test]
fn utf_16_text_shorter_than_five_characters_is_not_read() {
    let config = json!({
        "rules": { "w": { "type": "pattern", "pattern": "abcd", "redaction": { "method": "mask" } } },
        "applications": { "$attachments.'foo.txt'": ["w"] }
    });
    let (out, changed) = scrubbed_as(config.clone(), "foo.txt", None, &utf16("abcd"));
    assert_eq!(out, utf16("abcd"));
    assert!(!changed);
    let (out, _) = scrubbed_as(config, "foo.txt", None, &utf16("abcde"));
    assert_eq!(out, utf16("****e"));
}

#[test]
fn utf_16_after_a_utf_8_match_is_read_from_an_even_byte() {
    // The UTF-8 address ends at byte 9; the UTF-16 text starts at byte 10.
    let mut data = b"127.0.0.1\0".to_vec();
    data.extend(utf16("ip 10.0.0.1"));
    let mut expected = b"*********\0".to_vec();
    expected.extend(utf16("ip ********"));
    assert_eq!(
        scrubbed("$attachments.'foo.txt'", "@ip:mask", &data),
        expected
    );
}

#[test]
fn any_byte_can_be_matched() {
    let all: Vec<u8> = (0..=255).collect();
    let config = json!({
        "rules": { "all": { "type": "anything", "redaction": { "method": "mask" } } },
        "applications": { "$attachments.'foo.txt'": ["all"] }
    });
    let (out, changed) = scrubbed_as(config, "foo.txt", None, &all);
    assert_eq!(out, vec![b'*'; 256]);
    assert!(changed);
}

#[test]
fn a_rule_by_key_takes_the_whole_file() {
    let out = scrubbed(
        "$attachments.'foo.txt'",
        "@password",
        br#"{"password": "x", "a": 1}"#,
    );
    assert_eq!(out, vec![b'*'; 25]);
}

#[test]
fn only_the_named_file_is_scrubbed() {
    let config = json!({ "applications": { "$attachments.'foo.txt'": ["@ip:mask"] } });
    let (out, changed) = scrubbed_as(config, "bar.txt", None, b"127.0.0.1");
    assert_eq!(out, b"127.0.0.1");
    assert!(!changed);
}

#[test]
fn once_a_file_is_named_any_selector_of_a_binary_applies() {
    for selector in ["$binary", "$attachments.*", "**", "$attachments.**"] {
        let config = json!({ "applications": {
            "$attachments.'never.txt'": ["@email"],
            selector: ["@ip:mask"],
        } });
        let (out, _) = scrubbed_as(config, "foo.txt", None, b"127.0.0.1");
        assert_eq!(out, b"*********", "{selector}");
    }
}

#[test]
fn without_a_file_named_plain_attachments_are_left_alone() {
    // As Relay: no rule names one with `$attachments.'<name>'`, so no file
    // is read at all.
    for selector in ["$binary", "**", "$attachments.**", "$attachments.*"] {
        let config = json!({ "applications": { selector: ["@ip:mask"] } });
        let (out, changed) = scrubbed_as(config, "foo.txt", None, b"127.0.0.1");
        assert_eq!(out, b"127.0.0.1", "{selector}");
        assert!(!changed);
    }
}

#[test]
fn selectors_that_name_no_binary_do_nothing() {
    for selector in ["$string", "$number", "$attachments", "** && !$binary"] {
        let config = json!({ "applications": {
            "$attachments.'never.txt'": ["@email"],
            selector: ["@ip:mask"],
        } });
        let (out, _) = scrubbed_as(config, "foo.txt", None, b"127.0.0.1");
        assert_eq!(out, b"127.0.0.1", "{selector}");
    }
}

#[test]
fn the_defaults_alone_leave_attachments_alone() {
    let scrubber = Scrubber::new(&DataScrubbing {
        scrub_ip_addresses: true,
        ..DataScrubbing::default()
    })
    .unwrap();
    let mut data = b"password=hunter2 127.0.0.1 4111 1111 1111 1111".to_vec();
    assert!(!scrubber.attachment("foo.txt", None, &mut data));
    assert_eq!(data, b"password=hunter2 127.0.0.1 4111 1111 1111 1111");
    let mut hierarchy = br#"{"identifier":"127.0.0.1"}"#.to_vec();
    assert!(!scrubber.attachment(
        "view-hierarchy.json",
        Some("event.view_hierarchy"),
        &mut hierarchy
    ));
}

#[test]
fn a_view_hierarchy_is_scrubbed_as_json() {
    let config = json!({ "applications": { "$string": ["@ip"] } });
    let (out, changed) = scrubbed_as(
        config,
        "view-hierarchy.json",
        Some("event.view_hierarchy"),
        br#"{"rendering_system":"UIKIT","identifier":"192.45.128.54","windows":[{"type":"UIWindow","identifier":"123.123.123.123","width":414,"visible":true,"children":[]}]}"#,
    );
    assert!(changed);
    let out: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(out["identifier"], "[ip]");
    assert_eq!(out["windows"][0]["identifier"], "[ip]");
    assert_eq!(out["windows"][0]["width"], 414);
    assert_eq!(out["rendering_system"], "UIKIT");
}

#[test]
fn a_view_hierarchy_value_taken_out_is_left_empty() {
    let config = json!({ "applications": { "identifier": ["@anything:remove"] } });
    let (out, _) = scrubbed_as(
        config,
        "view-hierarchy.json",
        Some("event.view_hierarchy"),
        br#"{"identifier":"x","windows":[{"identifier":"y"}]}"#,
    );
    let out: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        out,
        json!({ "identifier": "", "windows": [{ "identifier": "" }] })
    );
}

#[test]
fn a_view_hierarchy_is_not_named_by_its_file() {
    let config = json!({ "applications": { "$attachments.'view-hierarchy.json'": ["@ip:mask"] } });
    let data = br#"{"identifier":"127.0.0.1"}"#;
    let (out, changed) = scrubbed_as(
        config,
        "view-hierarchy.json",
        Some("event.view_hierarchy"),
        data,
    );
    assert_eq!(out, data);
    assert!(!changed);
}

#[test]
fn a_view_hierarchy_that_is_not_json_is_kept() {
    let config = json!({ "applications": { "$string": ["@ip:mask"], "$attachments.'v.json'": ["@ip:mask"] } });
    let data = b"{\"identifier\": \"127.0.0.1\"";
    let (out, changed) = scrubbed_as(config, "v.json", Some("event.view_hierarchy"), data);
    assert_eq!(out, data);
    assert!(!changed);
}

#[test]
fn a_rule_that_takes_the_file_writes_it_once() {
    // A match for every line: rewriting the whole file for each would
    // never end.
    let data = b"password\n".repeat(1_000_000);
    let out = scrubbed("$attachments.'foo.txt'", "@password", &data);
    assert_eq!(out, vec![b'*'; data.len()]);
}

#[test]
fn many_matches_in_utf_16_text_are_found_in_one_pass() {
    let data = utf16(&"ip 1.2.3.4 ".repeat(100_000));
    let out = scrubbed("$attachments.'foo.txt'", "@ip:mask", &data);
    assert_eq!(out, utf16(&"ip ******* ".repeat(100_000)));
}

#[test]
fn which_attachments_a_rule_can_reach() {
    let fields =
        Scrubber::new(&settings(json!({ "applications": { "$string": ["@ip"] } }))).unwrap();
    assert!(!fields.scrubs_attachment(None));
    assert!(!fields.scrubs_attachment(Some("event.attachment")));
    assert!(fields.scrubs_attachment(Some("event.minidump")));
    assert!(fields.scrubs_attachment(Some("event.view_hierarchy")));

    let file = Scrubber::new(&settings(
        json!({ "applications": { "$attachments.'a.txt'": ["@ip"] } }),
    ))
    .unwrap();
    assert!(file.scrubs_attachment(None));

    let defaults = Scrubber::new(&DataScrubbing::default()).unwrap();
    assert!(!defaults.scrubs_attachment(Some("event.minidump")));
}

#[test]
fn an_attachment_too_large_to_be_kept_is_not_read() {
    use rustrak::ingest::{MAX_ATTACHMENT_SIZE, envelope::Attachment, scrub::Scrub};
    let scrub = Scrub::new(&settings(
        json!({ "applications": { "$attachments.'big.txt'": ["@ip:mask"] } }),
    ));
    let attachment = |size: usize| {
        let mut data = b"127.0.0.1 ".to_vec();
        data.resize(size, b' ');
        Attachment {
            filename: Some("big.txt".into()),
            content_type: None,
            attachment_type: None,
            payload: data.into(),
        }
    };
    // It is dropped later on: scrubbing it would be wasted.
    let large = scrub.attachment(attachment(MAX_ATTACHMENT_SIZE + 1));
    assert!(large.payload.starts_with(b"127.0.0.1 "));
    let kept = scrub.attachment(attachment(MAX_ATTACHMENT_SIZE));
    assert!(kept.payload.starts_with(b"********* "));
}
