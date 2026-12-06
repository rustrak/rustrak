//! Validation of an uptime monitor's configuration. Limits mirror Sentry's
//! `uptime/endpoints/validators.py` and `uptime/types.py`.

use rustrak::models::uptime::{UptimeConfigInput, UptimeMethod};
use serde_json::json;

fn input(value: serde_json::Value) -> UptimeConfigInput {
    serde_json::from_value(value).unwrap()
}

fn minimal() -> serde_json::Value {
    json!({"url": "https://example.com/health", "interval_seconds": 60, "timeout_ms": 5000})
}

#[test]
fn missing_fields_take_sentry_defaults() {
    let c = input(minimal()).validate(None).unwrap();
    assert_eq!(c.url, "https://example.com/health");
    assert_eq!(c.method, UptimeMethod::Get);
    assert!(c.headers.is_empty());
    assert_eq!(c.body, None);
    assert_eq!(c.downtime_threshold, 3);
    assert_eq!(c.recovery_threshold, 1);
    assert!(!c.trace_sampling);
}

#[test]
fn url_interval_and_timeout_are_required_on_create() {
    for field in ["url", "interval_seconds", "timeout_ms"] {
        let mut v = minimal();
        v.as_object_mut().unwrap().remove(field);
        assert!(input(v).validate(None).is_err(), "{field} must be required");
    }
}

#[test]
fn interval_must_be_one_of_sentrys() {
    for ok in [60, 300, 600, 1200, 1800, 3600] {
        let mut v = minimal();
        v["interval_seconds"] = json!(ok);
        assert!(input(v).validate(None).is_ok(), "{ok}s is allowed");
    }
    for bad in [0, 30, 61, 120, 7200] {
        let mut v = minimal();
        v["interval_seconds"] = json!(bad);
        assert!(input(v).validate(None).is_err(), "{bad}s is refused");
    }
}

#[test]
fn timeout_is_between_one_and_sixty_seconds() {
    for (ms, ok) in [(999, false), (1000, true), (60_000, true), (60_001, false)] {
        let mut v = minimal();
        v["timeout_ms"] = json!(ms);
        assert_eq!(input(v).validate(None).is_ok(), ok, "timeout {ms}ms");
    }
}

#[test]
fn url_must_be_http_and_at_most_255_characters() {
    for (url, ok) in [
        ("http://example.com", true),
        ("ftp://example.com", false),
        ("not a url", false),
        ("javascript:alert(1)", false),
        // Credentials belong in a masked header, never in the URL that
        // the issue, its alerts and every response show.
        ("https://user:secret@example.com/health", false),
        ("https://user@example.com/health", false),
        ("http://10.0.0.5:8080/health?x=1", true),
    ] {
        let mut v = minimal();
        v["url"] = json!(url);
        assert_eq!(input(v).validate(None).is_ok(), ok, "{url}");
    }
    let mut v = minimal();
    v["url"] = json!(format!("https://example.com/{}", "a".repeat(240)));
    assert!(input(v).validate(None).is_err());
}

#[test]
fn thresholds_are_at_least_one() {
    for field in ["downtime_threshold", "recovery_threshold"] {
        let mut v = minimal();
        v[field] = json!(0);
        assert!(input(v).validate(None).is_err(), "{field} 0 is refused");
    }
}

#[test]
fn method_is_one_of_sentrys() {
    let mut v = minimal();
    v["method"] = json!("POST");
    assert_eq!(input(v).validate(None).unwrap().method, UptimeMethod::Post);
    let mut v = minimal();
    v["method"] = json!("TRACE");
    assert!(serde_json::from_value::<UptimeConfigInput>(v).is_err());
}

#[test]
fn headers_must_be_valid_http_headers() {
    let mut v = minimal();
    v["headers"] = json!([["Authorization", "Bearer x"]]);
    assert_eq!(input(v).validate(None).unwrap().headers.len(), 1);
    let mut v = minimal();
    v["headers"] = json!([["Bad Header", "x"]]);
    assert!(input(v).validate(None).is_err());
}

#[test]
fn update_keeps_the_fields_it_leaves_out() {
    let mut v = minimal();
    v["method"] = json!("HEAD");
    v["downtime_threshold"] = json!(5);
    let existing = input(v).validate(None).unwrap();

    let updated = input(json!({"timeout_ms": 2000}))
        .validate(Some(&existing))
        .unwrap();
    assert_eq!(updated.timeout_ms, 2000);
    assert_eq!(updated.method, UptimeMethod::Head);
    assert_eq!(updated.downtime_threshold, 5);
    assert_eq!(updated.url, existing.url);
}

#[test]
fn an_empty_body_clears_it() {
    let mut v = minimal();
    v["body"] = json!("ping");
    let existing = input(v).validate(None).unwrap();
    assert_eq!(existing.body.as_deref(), Some("ping"));

    let kept = input(json!({})).validate(Some(&existing)).unwrap();
    assert_eq!(kept.body.as_deref(), Some("ping"));
    let cleared = input(json!({"body": ""}))
        .validate(Some(&existing))
        .unwrap();
    assert_eq!(cleared.body, None);
}

/// Header values are secrets, like an alert webhook's: an update that sends
/// back the mask it read keeps the stored value.
#[test]
fn a_masked_header_keeps_its_stored_value() {
    let mut v = minimal();
    v["headers"] = json!([["Authorization", "Bearer secret"], ["X-Env", "prod"]]);
    let existing = input(v).validate(None).unwrap();

    let updated = input(json!({"headers": [["authorization", "****"], ["X-Env", "staging"]]}))
        .validate(Some(&existing))
        .unwrap();
    assert_eq!(
        updated.headers,
        vec![
            ("authorization".to_string(), "Bearer secret".to_string()),
            ("X-Env".to_string(), "staging".to_string()),
        ]
    );
}

#[test]
fn a_mask_with_nothing_stored_behind_it_is_refused() {
    let mut v = minimal();
    v["headers"] = json!([["Authorization", "****"]]);
    assert!(input(v.clone()).validate(None).is_err());

    let existing = input(minimal()).validate(None).unwrap();
    let mut update = json!({});
    update["headers"] = v["headers"].clone();
    assert!(input(update).validate(Some(&existing)).is_err());
}

#[test]
fn the_config_masks_header_values_for_responses() {
    let mut v = minimal();
    v["headers"] = json!([["Authorization", "Bearer secret"]]);
    let masked = input(v).validate(None).unwrap().masked();
    assert_eq!(
        masked.headers,
        vec![("Authorization".to_string(), "****".to_string())]
    );
}

/// Sentry's `MAX_REQUEST_SIZE_BYTES`: request line, headers and body.
#[test]
fn the_request_is_at_most_1000_bytes() {
    let mut v = minimal();
    v["body"] = json!("x".repeat(900));
    assert!(input(v).validate(None).is_ok());
    let mut v = minimal();
    v["body"] = json!("x".repeat(1000));
    assert!(input(v).validate(None).is_err());
    let mut v = minimal();
    v["headers"] = json!([["X-Big", "y".repeat(1000)]]);
    assert!(input(v).validate(None).is_err());
}

#[test]
fn thresholds_are_at_most_720() {
    for field in ["downtime_threshold", "recovery_threshold"] {
        let mut v = minimal();
        v[field] = json!(720);
        assert!(input(v.clone()).validate(None).is_ok());
        v[field] = json!(721);
        assert!(input(v).validate(None).is_err(), "{field} 721 is refused");
    }
}

/// Each masked occurrence of a repeated header keeps its own stored value.
#[test]
fn repeated_masked_headers_keep_their_own_values() {
    let mut v = minimal();
    v["headers"] = json!([["X-Tag", "a"], ["X-Tag", "b"]]);
    let existing = input(v).validate(None).unwrap();
    let updated = input(json!({"headers": [["X-Tag", "****"], ["X-Tag", "****"]]}))
        .validate(Some(&existing))
        .unwrap();
    assert_eq!(updated.headers, existing.headers);
}

/// Stored header values never follow the monitor to another origin: someone
/// who cannot read them could otherwise send them to a server of theirs.
#[test]
fn a_new_origin_needs_the_header_values_again() {
    let mut v = minimal();
    v["headers"] = json!([["Authorization", "Bearer secret"]]);
    let existing = input(v).validate(None).unwrap();

    // Same origin, another path: the masks still resolve.
    let same =
        input(json!({"url": "https://example.com/other", "headers": [["Authorization", "****"]]}))
            .validate(Some(&existing))
            .unwrap();
    assert_eq!(same.headers[0].1, "Bearer secret");

    for update in [
        json!({"url": "https://attacker.example/x", "headers": [["Authorization", "****"]]}),
        json!({"url": "https://attacker.example/x"}),
        json!({"url": "http://example.com/health"}),
        json!({"url": "https://example.com:8443/health"}),
    ] {
        assert!(
            input(update.clone()).validate(Some(&existing)).is_err(),
            "{update}"
        );
    }

    let fresh = input(
        json!({"url": "https://other.example", "headers": [["Authorization", "Bearer new"]]}),
    )
    .validate(Some(&existing))
    .unwrap();
    assert_eq!(fresh.headers[0].1, "Bearer new");
}

/// Removing one of two same-named headers would shift the masks onto the
/// wrong stored values: the remaining ones must be sent again.
#[test]
fn removing_a_repeated_header_needs_the_others_again() {
    let mut v = minimal();
    v["headers"] = json!([["X-Key", "a"], ["X-Key", "b"]]);
    let existing = input(v).validate(None).unwrap();
    assert!(
        input(json!({"headers": [["X-Key", "****"]]}))
            .validate(Some(&existing))
            .is_err()
    );
    let resent = input(json!({"headers": [["X-Key", "b"]]}))
        .validate(Some(&existing))
        .unwrap();
    assert_eq!(resent.headers[0].1, "b");
}

/// Rustrak sends its own `sentry-trace`; a second one would split the trace.
#[test]
fn a_sentry_trace_header_is_refused() {
    let mut v = minimal();
    v["headers"] = json!([["Sentry-Trace", "abc"]]);
    assert!(input(v).validate(None).is_err());
}

/// A `Host` header would send stored values to another virtual host behind
/// the same address, as alert webhooks refuse it.
#[test]
fn a_host_header_is_refused() {
    let mut v = minimal();
    v["headers"] = json!([["host", "other.example"]]);
    assert!(input(v).validate(None).is_err());
}

/// The uptime-checker's own round-trip fixture (`assertions/mod.rs`): every
/// op, comparison and operand Sentry sends.
fn sentry_assertion() -> serde_json::Value {
    json!({"root": {"op": "or", "children": [
        {"op": "and", "children": [
            {"op": "json_path", "value": "$[?length(@.prop1) > 4]",
             "operator": {"cmp": "always"}, "operand": {"jsonpath_op": "none"}},
            {"op": "header_check",
             "key_op": {"cmp": "equals"},
             "key_operand": {"header_op": "glob", "pattern": {"value": "x-header-[a-zA-Z]*-[1-9]*"}},
             "value_op": {"cmp": "not_equal"},
             "value_operand": {"header_op": "literal", "value": "2"}},
            {"op": "status_code_check", "value": 0, "operator": {"cmp": "greater_than"}},
            {"op": "status_code_check", "value": 100, "operator": {"cmp": "less_than"}}
        ]},
        {"op": "not", "operand": {"op": "and", "children": [
            {"op": "status_code_check", "value": 200, "operator": {"cmp": "not_equal"}}
        ]}},
        {"op": "or", "children": [
            {"op": "status_code_check", "value": 201, "operator": {"cmp": "equals"}},
            {"op": "json_path", "value": "$.data.status",
             "operator": {"cmp": "equals"}, "operand": {"jsonpath_op": "glob", "pattern": {"value": "ok*"}}}
        ]}
    ]}})
}

#[test]
fn an_assertion_is_kept_in_sentrys_shape() {
    let mut v = minimal();
    v["assertion"] = sentry_assertion();
    let c = input(v).validate(None).unwrap();
    assert_eq!(
        serde_json::to_value(&c).unwrap()["assertion"],
        sentry_assertion()
    );
}

#[test]
fn no_assertion_is_none() {
    let c = input(minimal()).validate(None).unwrap();
    assert_eq!(serde_json::to_value(&c).unwrap()["assertion"], json!(null));
}

#[test]
fn update_keeps_the_assertion_and_null_removes_it() {
    let mut v = minimal();
    v["assertion"] = sentry_assertion();
    let stored = input(v).validate(None).unwrap();

    let kept = input(json!({"timeout_ms": 3000}))
        .validate(Some(&stored))
        .unwrap();
    assert_eq!(kept.assertion, stored.assertion);

    let removed = input(json!({"assertion": null}))
        .validate(Some(&stored))
        .unwrap();
    assert_eq!(removed.assertion, None);
}

#[test]
fn a_json_path_json_shape_without_operator_is_existence() {
    // The uptime-checker defaults operator and operand: Sentry's older shape.
    let mut v = minimal();
    v["assertion"] = json!({"root": {"op": "json_path", "value": "$.ok"}});
    let c = input(v).validate(None).unwrap();
    assert_eq!(
        serde_json::to_value(&c).unwrap()["assertion"]["root"],
        json!({"op": "json_path", "value": "$.ok", "operator": {"cmp": "always"}, "operand": {"jsonpath_op": "none"}})
    );
}

fn with_assertion(
    root: serde_json::Value,
) -> Result<rustrak::models::uptime::UptimeConfig, String> {
    let mut v = minimal();
    v["assertion"] = json!({"root": root});
    input(v).validate(None).map_err(|e| e.to_string())
}

#[test]
fn an_invalid_json_path_is_refused_naming_its_node() {
    let err = with_assertion(json!({"op": "and", "children": [
        {"op": "status_code_check", "value": 200, "operator": {"cmp": "equals"}},
        {"op": "json_path", "value": "$.data[", "operator": {"cmp": "always"}}
    ]}))
    .unwrap_err();
    assert!(err.contains("root.children[1]"), "{err}");
    assert!(err.contains("JSONPath"), "{err}");
}

fn path_check(path: &str) -> Result<rustrak::models::uptime::UptimeConfig, String> {
    with_assertion(json!({"op": "json_path", "value": path, "operator": {"cmp": "always"}}))
}

#[test]
fn a_json_path_that_can_multiply_its_matches_is_refused() {
    // Each `[0,0]` selects every node twice: 2^n copies on a nested body.
    let err = path_check(&format!("${}", "[0,0]".repeat(30))).unwrap_err();
    assert!(err.contains("root") && err.contains("JSONPath"), "{err}");
    // Descendants of descendants: every node once per ancestor, per segment.
    assert!(path_check("$..*..*").is_err());
    assert!(path_check("$[?@..a..b]").is_err());
}

#[test]
fn ordinary_json_paths_are_accepted() {
    for path in [
        "$.status",
        "$.items[*].status",
        "$..id",
        "$['a.b', 'c,d']",
        "$[0,1,2]",
        "$[?@.price > 10 && @.name == 'x..y']",
    ] {
        assert!(path_check(path).is_ok(), "{path}");
    }
}

#[test]
fn an_invalid_glob_is_refused_naming_its_node() {
    let err = with_assertion(json!({"op": "not", "operand":
        {"op": "header_check", "key_op": {"cmp": "equals"},
         "key_operand": {"header_op": "glob", "pattern": {"value": "x-[a"}},
         "value_op": {"cmp": "always"}, "value_operand": {"header_op": "none"}}
    }))
    .unwrap_err();
    assert!(err.contains("root.operand"), "{err}");
    assert!(err.contains("glob"), "{err}");
}

#[test]
fn at_most_sixteen_operations() {
    let check = json!({"op": "status_code_check", "value": 200, "operator": {"cmp": "equals"}});
    // The `and` is one of them, as in the uptime-checker's count.
    assert!(with_assertion(json!({"op": "and", "children": vec![check.clone(); 15]})).is_ok());
    let err = with_assertion(json!({"op": "and", "children": vec![check; 16]})).unwrap_err();
    assert!(err.contains("16"), "{err}");
}
