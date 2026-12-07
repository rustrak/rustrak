//! Evaluating an uptime assertion against a response, as Sentry's
//! uptime-checker does (`src/assertions/compiled.rs`).

use reqwest::header::HeaderMap;
use rustrak::models::uptime_assertion::Assertion;
use serde_json::json;

fn assertion(root: serde_json::Value) -> Assertion {
    serde_json::from_value(json!({ "root": root })).unwrap()
}

fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (k, v) in pairs {
        map.append(
            reqwest::header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
            v.parse().unwrap(),
        );
    }
    map
}

/// Whether it passes; panics on an evaluation error.
fn passes(a: &Assertion, status: u16, headers: &HeaderMap, body: &str) -> bool {
    a.eval(status, headers, body.as_bytes()).unwrap().is_ok()
}

fn status(cmp: &str, value: u16) -> serde_json::Value {
    json!({"op": "status_code_check", "value": value, "operator": {"cmp": cmp}})
}

fn json_path(path: &str, cmp: &str, operand: serde_json::Value) -> serde_json::Value {
    json!({"op": "json_path", "value": path, "operator": {"cmp": cmp}, "operand": operand})
}

fn literal(value: &str) -> serde_json::Value {
    json!({"jsonpath_op": "literal", "value": value})
}

#[test]
fn status_code_comparisons() {
    let none = HeaderMap::new();
    let exactly_204 = assertion(status("equals", 204));
    assert!(passes(&exactly_204, 204, &none, ""));
    assert!(!passes(&exactly_204, 200, &none, ""));

    let not_500 = assertion(status("not_equal", 500));
    assert!(passes(&not_500, 404, &none, ""));
    assert!(!passes(&not_500, 500, &none, ""));

    let two_xx = assertion(json!({"op": "and", "children": [
        status("greater_than", 199), status("less_than", 300)
    ]}));
    assert!(passes(&two_xx, 299, &none, ""));
    assert!(!passes(&two_xx, 300, &none, ""));
    assert!(!passes(&two_xx, 199, &none, ""));

    assert!(passes(&assertion(status("always", 0)), 500, &none, ""));
    assert!(!passes(&assertion(status("never", 0)), 200, &none, ""));
}

#[test]
fn or_and_not() {
    let none = HeaderMap::new();
    let either =
        assertion(json!({"op": "or", "children": [status("equals", 200), status("equals", 204)]}));
    assert!(passes(&either, 204, &none, ""));
    assert!(!passes(&either, 201, &none, ""));
    let not_200 = assertion(json!({"op": "not", "operand": status("equals", 200)}));
    assert!(passes(&not_200, 201, &none, ""));
    assert!(!passes(&not_200, 200, &none, ""));
    // An empty `and` passes and an empty `or` fails, as the checker's.
    assert!(passes(
        &assertion(json!({"op": "and", "children": []})),
        500,
        &none,
        ""
    ));
    assert!(!passes(
        &assertion(json!({"op": "or", "children": []})),
        200,
        &none,
        ""
    ));
}

#[test]
fn json_path_equals_compares_numbers_booleans_and_strings() {
    let none = HeaderMap::new();
    let body = r#"{"status":"error","data":null,"count":3,"ratio":0.5,"ok":false}"#;
    assert!(!passes(
        &assertion(json_path("$.status", "equals", literal("ok"))),
        200,
        &none,
        body
    ));
    assert!(passes(
        &assertion(json_path("$.status", "equals", literal("error"))),
        200,
        &none,
        body
    ));
    assert!(passes(
        &assertion(json_path("$.status", "not_equal", literal("ok"))),
        200,
        &none,
        body
    ));
    assert!(passes(
        &assertion(json_path("$.count", "equals", literal("3"))),
        200,
        &none,
        body
    ));
    assert!(passes(
        &assertion(json_path("$.count", "greater_than", literal("2"))),
        200,
        &none,
        body
    ));
    assert!(passes(
        &assertion(json_path("$.ratio", "less_than", literal("1"))),
        200,
        &none,
        body
    ));
    assert!(passes(
        &assertion(json_path("$.ok", "equals", literal("false"))),
        200,
        &none,
        body
    ));
}

#[test]
fn json_path_without_a_match_fails_and_every_match_must_pass() {
    let none = HeaderMap::new();
    let body = r#"{"items":[{"up":true},{"up":false}]}"#;
    // The older shape: a path alone checks that it selects something.
    let exists = assertion(json!({"op": "json_path", "value": "$.items"}));
    assert!(passes(&exists, 200, &none, body));
    let missing = assertion(json!({"op": "json_path", "value": "$.missing"}));
    assert!(!passes(&missing, 200, &none, body));
    let all_up = assertion(json_path("$.items[*].up", "equals", literal("true")));
    assert!(!passes(&all_up, 200, &none, body));
    let filter = assertion(json!({"op": "json_path", "value": "$.items[?@.up == true]"}));
    assert!(passes(&filter, 200, &none, body));
}

#[test]
fn json_path_glob() {
    let none = HeaderMap::new();
    let a = assertion(json_path(
        "$.version",
        "equals",
        json!({"jsonpath_op": "glob", "pattern": {"value": "{v1,v2}.*"}}),
    ));
    assert!(passes(&a, 200, &none, r#"{"version":"v2.14"}"#));
    assert!(!passes(&a, 200, &none, r#"{"version":"v3.0"}"#));
}

/// A glob on `$.c`, the way Sentry's relay-pattern reads character classes.
fn class_matches(pattern: &str, value: &str) -> bool {
    let a = assertion(json_path(
        "$.c",
        "equals",
        json!({"jsonpath_op": "glob", "pattern": {"value": pattern}}),
    ));
    passes(
        &a,
        200,
        &HeaderMap::new(),
        &json!({ "c": value }).to_string(),
    )
}

#[test]
fn a_backslash_in_a_class_escapes_the_next_character() {
    assert!(class_matches(r"[\]]", "]"));
    assert!(!class_matches(r"[\]]", r"\]"));
    // An escaped dash is the dash, not a range.
    assert!(class_matches(r"[a\-z]", "-"));
    assert!(!class_matches(r"[a\-z]", "m"));
    assert!(class_matches("[a-z]", "m"));
}

#[test]
fn only_a_bang_negates_a_class_and_a_caret_is_literal() {
    assert!(class_matches("[^a]", "^"));
    assert!(class_matches("[^a]", "a"));
    assert!(!class_matches("[^a]", "b"));
    assert!(class_matches("[!a]", "b"));
    assert!(!class_matches("[!a]", "a"));
}

#[test]
fn a_body_that_is_not_json_is_an_evaluation_error() {
    let a = assertion(json!({"op": "json_path", "value": "$.ok"}));
    assert!(a.eval(200, &HeaderMap::new(), b"<html>").is_err());
}

#[test]
fn comparing_an_object_with_a_literal_is_an_evaluation_error() {
    let a = assertion(json_path("$.data", "equals", literal("x")));
    assert!(
        a.eval(200, &HeaderMap::new(), br#"{"data":{"a":1}}"#)
            .is_err()
    );
}

#[test]
fn header_check_needs_one_header_passing_name_and_value() {
    let h = headers(&[
        ("content-type", "application/json; charset=utf-8"),
        ("x-version", "7"),
    ]);
    let json_ct = assertion(json!({"op": "header_check",
        "key_op": {"cmp": "equals"}, "key_operand": {"header_op": "literal", "value": "content-type"},
        "value_op": {"cmp": "equals"}, "value_operand": {"header_op": "glob", "pattern": {"value": "application/json*"}}}));
    assert!(passes(&json_ct, 200, &h, ""));
    assert!(!passes(
        &json_ct,
        200,
        &headers(&[("content-type", "text/html")]),
        ""
    ));

    let present = assertion(json!({"op": "header_check",
        "key_op": {"cmp": "equals"}, "key_operand": {"header_op": "glob", "pattern": {"value": "x-*"}},
        "value_op": {"cmp": "always"}, "value_operand": {"header_op": "none"}}));
    assert!(passes(&present, 200, &h, ""));
    assert!(!passes(&present, 200, &HeaderMap::new(), ""));

    let version_above_5 = assertion(json!({"op": "header_check",
        "key_op": {"cmp": "equals"}, "key_operand": {"header_op": "literal", "value": "x-version"},
        "value_op": {"cmp": "greater_than"}, "value_operand": {"header_op": "literal", "value": "5"}}));
    assert!(passes(&version_above_5, 200, &h, ""));
}

#[test]
fn a_failure_names_the_node_that_decided_it() {
    // The checker's `extract_failure_data`: the failing branch, pruned.
    let a = assertion(json!({"op": "and", "children": [
        status("equals", 200),
        json_path("$.status", "equals", literal("ok")),
    ]}));
    let failed = a
        .eval(200, &HeaderMap::new(), br#"{"status":"error"}"#)
        .unwrap()
        .unwrap_err();
    assert_eq!(
        serde_json::to_value(failed).unwrap(),
        json!({"root": {"op": "and", "children": [json_path("$.status", "equals", literal("ok"))]}})
    );
}
