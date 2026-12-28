//! Data scrubbing (`rustrak::pii`): Sentry's "Data Scrubber" with its
//! defaults, sensitive fields and safe fields, as Relay applies them.

use rustrak::pii::{
    DataScrubbing, Item, Scrubber, selector_suggestions, validate_pii_config, validate_selector,
};
use serde_json::{Value, json};

/// `payload` as an `item` after the default settings of a new project.
fn scrubbed(item: Item, payload: Value) -> Value {
    scrubbed_with(&DataScrubbing::default(), item, payload)
}

fn scrubbed_with(settings: &DataScrubbing, item: Item, mut payload: Value) -> Value {
    if let Some(scrubber) = Scrubber::new(settings) {
        scrubber.scrub(item, &mut payload);
    }
    payload
}

#[test]
fn a_password_in_extra_is_filtered() {
    let event = scrubbed(
        Item::Event,
        json!({ "extra": { "password": "hello", "foo": "bar" } }),
    );
    assert_eq!(
        event["extra"],
        json!({ "password": "[Filtered]", "foo": "bar" })
    );
}

fn extra_with_password() -> Value {
    json!({ "extra": { "password": "hello" } })
}

#[test]
fn nothing_is_scrubbed_with_the_scrubber_off() {
    let off = DataScrubbing {
        scrub_data: false,
        ..DataScrubbing::default()
    };
    assert!(Scrubber::new(&off).is_none());
}

/// `dataScrubberDefaults` alone does nothing without `dataScrubber`.
#[test]
fn the_defaults_need_the_scrubber() {
    let off = DataScrubbing {
        scrub_data: false,
        scrub_defaults: true,
        sensitive_fields: vec!["mystuff".into()],
        ..DataScrubbing::default()
    };
    assert!(Scrubber::new(&off).is_none());
}

#[test]
fn without_the_defaults_a_password_is_kept() {
    let settings = DataScrubbing {
        scrub_defaults: false,
        sensitive_fields: vec!["mystuff".into()],
        ..DataScrubbing::default()
    };
    let event = scrubbed_with(&settings, Item::Event, extra_with_password());
    assert_eq!(event, extra_with_password());
}

#[test]
fn without_the_defaults_or_fields_nothing_is_scrubbed() {
    let settings = DataScrubbing {
        scrub_defaults: false,
        ..DataScrubbing::default()
    };
    let event = scrubbed_with(&settings, Item::Event, extra_with_password());
    assert_eq!(event, extra_with_password());
}

fn extra(payload: Value) -> Value {
    scrubbed(Item::Event, json!({ "extra": payload }))["extra"].clone()
}

#[test]
fn keys_that_name_a_secret_are_filtered() {
    let out = extra(json!({
        "foo": "bar",
        "password": "hello",
        "the_secret": "hello",
        "a_password_here": "hello",
        "api_key": "secret_key",
        "apiKey": "secret_key",
        "x-api-key": "sk-ant-secret-value",
        "X-Api-Key": "v",
        "api-key": "v",
        "apikey": "v",
        "authorization": "foobar",
        "auth": "foobar",
        "MYSQL_PWD": "the one",
        "mysql_pwd": "the one",
        "otp": "otp_code",
        "two-factor": "otp_code",
        "two_factor": "otp_code",
        "credentials": "x",
        "private_key": "x",
        "passwd": "x",
    }));
    for (key, value) in out.as_object().unwrap() {
        let expected = if key == "foo" { "bar" } else { "[Filtered]" };
        assert_eq!(value, expected, "{key}");
    }
}

#[test]
fn keys_that_only_contain_the_words_are_kept() {
    let kept = json!({
        "auXth": "foobar",
        "not-a-two-factor": "I am okay",
        "not_a_two_factor": "I am okay",
        "footpath": "I am okay",
        "idiotproof": "I am okay",
    });
    assert_eq!(extra(kept.clone()), kept);
}

/// Any key with `token` in it, as Relay's `TOKEN_KEY_REGEX`.
#[test]
fn keys_with_token_are_filtered() {
    let out = extra(json!({
        "github_token": "bar",
        "my-token": "secret",
        "new_token": "hidden",
        "stripetoken": "baz",
    }));
    assert!(
        out.as_object().unwrap().values().all(|v| v == "[Filtered]"),
        "{out}"
    );
}

/// A value that mentions a password or a secret is filtered whole.
#[test]
fn values_that_mention_a_secret_are_filtered_whole() {
    let out = extra(json!({
        "test1": { "is_authenticated": "foobar" },
        "message": "the password is hunter2",
        "list": ["my_password", "abc"],
    }));
    assert_eq!(
        out,
        json!({
            "test1": { "is_authenticated": "[Filtered]" },
            "message": "[Filtered]",
            "list": ["[Filtered]", "abc"],
        })
    );
}

#[test]
fn values_that_are_words_or_booleans_are_kept() {
    let kept = json!({
        "test2": { "is_authenticated": "null" },
        "test3": { "is_authenticated": true },
        "password": "",
        "secret": "undefined",
    });
    assert_eq!(extra(kept.clone()), kept);
}

/// A number, list or object under a secret's key cannot be filtered in
/// place: it is taken out.
#[test]
fn a_secret_that_is_not_a_string_is_taken_out() {
    let out = extra(json!({
        "a_password_number": 42,
        "a_password_array": [42, 43],
        "credentials": { "user": "jane", "pass": "x" },
        "foo": 1,
    }));
    assert_eq!(
        out,
        json!({
            "a_password_number": null,
            "a_password_array": null,
            "credentials": null,
            "foo": 1,
        })
    );
}

#[test]
fn a_bearer_token_is_filtered() {
    let out = extra(json!({ "header": "b'Bearer A1BBC234QWERTY0987MNBV012765HJKL'" }));
    // `[^\s]+` takes the closing quote with it, as in Relay.
    assert_eq!(out["header"], "b'[Filtered]");
}

fn extra_value(value: &str) -> Value {
    extra(json!({ "foo": value }))["foo"].clone()
}

#[test]
fn card_numbers_are_filtered() {
    for card in [
        "4571234567890112",
        "378282246310005",
        "6011111111111117",
        "4111111111111111",
        "5555555555554444",
        "4111-1111-1111-1111",
        "4111 1111 1111 1111",
    ] {
        assert_eq!(extra_value(card), "[Filtered]", "{card}");
    }
    assert_eq!(extra_value("'4571234567890112'"), "'[Filtered]'");
    assert_eq!(extra_value("foo 4571234567890112"), "foo [Filtered]");
}

/// Sixteen digits that fail the Luhn check, or are part of a decimal
/// number, are not a card.
#[test]
fn numbers_that_only_look_like_a_card_are_kept() {
    for kept in [
        "1453843029218310",
        "4111111111111112",
        "1.4111111111111111",
        "4111111111111111.5",
    ] {
        assert_eq!(extra_value(kept), kept);
    }
}

#[test]
fn a_url_keeps_all_but_its_password() {
    let cases = [
        (
            "pg://matt:pass@localhost/1",
            "pg://matt:[Filtered]@localhost/1",
        ),
        (
            "foo 'redis://redis:foo@localhost:6379/0' bar",
            "foo 'redis://redis:[Filtered]@localhost:6379/0' bar",
        ),
        (
            "foo redis://redis:foo@localhost:6379/0 bar pg://matt:foo@localhost/1",
            "foo redis://redis:[Filtered]@localhost:6379/0 bar pg://matt:[Filtered]@localhost/1",
        ),
        ("postgres:///path", "postgres:///path"),
        (
            r#"{"a":"https://localhost","b":"foo@localhost","c":"pg://matt:pass@localhost/1","d":"lol"}"#,
            r#"{"a":"https://localhost","b":"foo@localhost","c":"pg://matt:[Filtered]@localhost/1","d":"lol"}"#,
        ),
    ];
    for (value, expected) in cases {
        assert_eq!(extra_value(value), expected, "{value}");
    }
}

#[test]
fn a_pem_key_keeps_its_armour() {
    for kind in [
        "PUBLIC KEY",
        "PRIVATE KEY",
        "ENCRYPTED PRIVATE KEY",
        "RSA PRIVATE KEY",
    ] {
        let pem = format!(
            "-----BEGIN {kind}-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA\n-----END {kind}-----"
        );
        assert_eq!(
            extra_value(&pem),
            format!("-----BEGIN {kind}-----\n[Filtered]\n-----END {kind}-----")
        );
    }
}

#[test]
fn a_us_social_security_number_is_filtered() {
    assert_eq!(extra_value("123-45-6789"), "[Filtered]");
}

#[test]
fn an_iban_is_filtered() {
    assert_eq!(
        extra_value("pay to DE89370400440532013000 now"),
        "pay to [Filtered] now"
    );
}

/// `@common:filter` names `@userpath:filter`, a rule Relay never defined:
/// home directories are kept.
#[test]
fn a_home_directory_is_kept() {
    for kept in [
        "/Users/jane/project/app.js",
        "/home/jane/app.py",
        r"C:\Users\jane\app.cs",
    ] {
        assert_eq!(extra_value(kept), kept);
    }
}

#[test]
fn a_jwt_is_filtered() {
    assert_eq!(
        extra_value("prefs=eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiI0MiJ9.SflKxwRJSMeKKF2QT4;"),
        "prefs=[Filtered];"
    );
}

/// An e-mail address, an IP address or a UUID is not among the defaults.
#[test]
fn what_the_defaults_leave_alone() {
    for kept in [
        "jane@example.com",
        "73.133.27.120",
        "550e8400-e29b-41d4-a716-446655440000",
    ] {
        assert_eq!(extra_value(kept), kept);
    }
}

fn with_fields(sensitive: &[&str], safe: &[&str]) -> DataScrubbing {
    DataScrubbing {
        sensitive_fields: sensitive.iter().map(|s| s.to_string()).collect(),
        safe_fields: safe.iter().map(|s| s.to_string()).collect(),
        ..DataScrubbing::default()
    }
}

fn extra_with(settings: &DataScrubbing, payload: Value) -> Value {
    scrubbed_with(settings, Item::Event, json!({ "extra": payload }))["extra"].clone()
}

#[test]
fn sensitive_fields_are_filtered() {
    let settings = with_fields(&["fieldy_field", "moar_other_field"], &[]);
    let out = extra_with(
        &settings,
        json!({ "fieldy_field": "value", "moar_other_field": "another value", "foo": "bar" }),
    );
    assert_eq!(
        out,
        json!({ "fieldy_field": "[Filtered]", "moar_other_field": "[Filtered]", "foo": "bar" })
    );
}

#[test]
fn a_sensitive_field_matches_any_case_and_part_of_a_key() {
    let settings = with_fields(&["myStuff"], &[]);
    let out = extra_with(
        &settings,
        json!({ "MYSTUFF": "x", "all_mystuff_here": "y" }),
    );
    assert_eq!(
        out,
        json!({ "MYSTUFF": "[Filtered]", "all_mystuff_here": "[Filtered]" })
    );
}

/// The field is matched as text, never as a regex.
#[test]
fn a_sensitive_field_with_odd_characters_is_matched_as_written() {
    let field = "special ,./<>?!@#$%^&*())'gärbage'";
    let settings = with_fields(&[field], &[]);
    let out = extra_with(&settings, json!({ field: "bar", "special": "kept" }));
    assert_eq!(out, json!({ field: "[Filtered]", "special": "kept" }));
}

#[test]
fn blank_fields_are_ignored() {
    let settings = with_fields(&["", " "], &["", " "]);
    assert_eq!(
        extra_with(&settings, json!({ "foobar": "xxx" })),
        json!({ "foobar": "xxx" })
    );
}

#[test]
fn a_safe_field_is_never_scrubbed() {
    let settings = with_fields(&[], &["foobar", "GITHUB_TOKEN", "access_token"]);
    let kept = json!({ "foobar": "123-45-6789", "github_token": "bar", "access_token": "quz" });
    assert_eq!(extra_with(&settings, kept.clone()), kept);
}

/// A safe field wins over a sensitive field of the same name.
#[test]
fn a_safe_field_wins_over_a_sensitive_one() {
    let settings = with_fields(&["email", "password"], &["email"]);
    let out = extra_with(
        &settings,
        json!({ "email": "foo@bar.de", "password": "kkee" }),
    );
    assert_eq!(
        out,
        json!({ "email": "foo@bar.de", "password": "[Filtered]" })
    );
}

/// A safe field names the value itself: what is inside a safe object is
/// still scrubbed unless the field says `.**`.
#[test]
fn a_safe_object_keeps_scrubbing_what_it_holds() {
    let settings = with_fields(&[], &["credentials"]);
    let out = extra_with(
        &settings,
        json!({ "credentials": { "password": "test", "email": "a@b.c" } }),
    );
    assert_eq!(
        out,
        json!({ "credentials": { "password": "[Filtered]", "email": "a@b.c" } })
    );
}

#[test]
fn a_safe_field_can_be_a_path() {
    let settings = with_fields(
        &[],
        &[
            "do_not_scrub_1",
            "do_not_scrub_2.**",
            "extra.'do_not_scrub.dot'.**",
        ],
    );
    let kept = json!({
        "do_not_scrub_1": "password",
        "do_not_scrub_2": ["password"],
        "do_not_scrub.dot": ["password"],
    });
    assert_eq!(extra_with(&settings, kept.clone()), kept);
    let out = extra_with(&settings, json!({ "other": ["password"] }));
    assert_eq!(out, json!({ "other": ["[Filtered]"] }));
}

/// What does not parse as a selector is taken as a key, as written.
#[test]
fn a_safe_field_that_is_not_a_selector_is_a_key() {
    let field = "do not ,./<>?!@#$%^&*())'ßtrip'";
    let settings = with_fields(&[], &[field, "2abc"]);
    let kept = json!({ field: "a password", "2abc": "a password" });
    assert_eq!(extra_with(&settings, kept.clone()), kept);
}

fn event(payload: Value) -> Value {
    scrubbed(Item::Event, payload)
}

/// What the defaults would filter, in each field that is never touched.
const SECRET: &str = "the password is hunter2";

#[test]
fn fields_that_carry_no_personal_data_are_kept() {
    let kept = json!({
        "event_id": "a".repeat(32),
        "message": SECRET,
        "logentry": { "message": SECRET, "formatted": SECRET },
        "transaction": SECRET,
        "release": SECRET,
        "environment": SECRET,
        "fingerprint": [SECRET],
        "modules": { "password": "1.0" },
        "tags": { "password": SECRET },
        "culprit": SECRET,
        "exception": { "values": [{
            "type": "PasswordError",
            "value": SECRET,
            "module": SECRET,
            "stacktrace": { "frames": [{
                "function": "check_password",
                "filename": "/Users/jane/auth.py",
                "abs_path": "/Users/jane/auth.py",
                "module": "auth",
                "context_line": "password = 'hunter2'",
                "pre_context": [SECRET],
                "post_context": [SECRET],
            }] },
        }] },
        "debug_meta": { "images": [{ "type": "macho", "code_file": "auth/password.dylib" }] },
        "sdk": { "name": "sentry.python", "settings": { "infer_ip": "auto" } },
        "request": {
            "url": "https://example.com/password/reset",
            "method": "POST",
            "headers": { "User-Agent": "Mozilla/5.0 (auth)" },
        },
        "contexts": {
            "os": { "type": "os", "name": "Linux", "password": SECRET },
            "browser": { "type": "browser", "name": "Firefox", "secret": SECRET },
        },
    });
    assert_eq!(event(kept.clone()), kept);
}

#[test]
fn an_unknown_top_level_field_is_scrubbed() {
    let out = event(json!({ "my_field": { "password": "x" } }));
    assert_eq!(out["my_field"], json!({ "password": "[Filtered]" }));
}

/// `exception` and `breadcrumbs` come as a list or as `{"values": [...]}`.
#[test]
fn breadcrumbs_and_stack_locals_are_scrubbed() {
    let crumbs = json!([
        { "message": "User authenticated", "data": { "token": "abc", "url": "/x" } },
        { "message": "SELECT session_key FROM django_session" },
    ]);
    let vars = json!({ "password": "hunter2", "user_id": 42 });
    let input = json!({
        "breadcrumbs": { "values": crumbs },
        "exception": [{ "type": "E", "stacktrace": { "frames": [{ "vars": vars }] } }],
        "threads": { "values": [{ "stacktrace": { "frames": [{ "vars": vars }] } }] },
        "stacktrace": { "frames": [{ "vars": vars }] },
    });
    let settings = with_fields(&["session_key"], &[]);
    let out = scrubbed_with(&settings, Item::Event, input);
    let expected_vars = json!({ "password": "[Filtered]", "user_id": 42 });
    assert_eq!(
        out["breadcrumbs"]["values"],
        json!([
            { "message": "[Filtered]", "data": { "token": "[Filtered]", "url": "/x" } },
            { "message": "[Filtered]" },
        ])
    );
    assert_eq!(
        out["exception"][0]["stacktrace"]["frames"][0]["vars"],
        expected_vars
    );
    assert_eq!(
        out["threads"]["values"][0]["stacktrace"]["frames"][0]["vars"],
        expected_vars
    );
    assert_eq!(out["stacktrace"]["frames"][0]["vars"], expected_vars);
}

#[test]
fn a_mechanism_s_description_and_data_are_scrubbed() {
    let out = event(json!({ "exception": { "values": [{
        "type": "E",
        "mechanism": { "type": "generic", "description": SECRET, "data": { "secret": "x" } },
    }] } }));
    let mechanism = &out["exception"]["values"][0]["mechanism"];
    assert_eq!(
        mechanism,
        &json!({ "type": "generic", "description": "[Filtered]", "data": { "secret": "[Filtered]" } })
    );
}

#[test]
fn the_parameters_of_a_message_are_scrubbed() {
    let out =
        event(json!({ "logentry": { "message": "login %s", "params": ["secret-thing", "ok"] } }));
    assert_eq!(
        out["logentry"],
        json!({ "message": "login %s", "params": ["[Filtered]", "ok"] })
    );
}

#[test]
fn the_request_s_data_headers_cookies_and_env_are_scrubbed() {
    let input = json!({ "request": {
        "url": "https://example.com/login",
        "data": { "email": "zzzz@gmail.com", "password": "zzzzz" },
        "headers": { "Authorization": "Basic abc", "Accept": "text/html" },
        "cookies": { "session": "abc", "theme": "dark", "password": "x" },
        "env": { "SECRET_KEY": "x", "PATH": "/usr/bin" },
        "fragment": "token:abc",
        "my_field": { "api_key": "x" },
    } });
    let out = event(input);
    assert_eq!(
        out["request"],
        json!({
            "url": "https://example.com/login",
            "data": { "email": "zzzz@gmail.com", "password": "[Filtered]" },
            "headers": { "Authorization": "[Filtered]", "Accept": "text/html" },
            "cookies": { "session": "[Filtered]", "theme": "dark", "password": "[Filtered]" },
            "env": { "SECRET_KEY": "[Filtered]", "PATH": "/usr/bin" },
            "fragment": "[Filtered]",
            "my_field": { "api_key": "[Filtered]" },
        })
    );
}

/// A body sent as JSON or as a form is scrubbed field by field, as Relay
/// parses it first, and keeps its form; other text is one value.
#[test]
fn a_text_body_is_scrubbed_by_field_when_it_parses() {
    let out = event(json!({ "request": { "data": "user=jane&password=x" } }));
    assert_eq!(out["request"]["data"], "user=jane&password=[Filtered]");

    let out = event(json!({ "request": { "data": r#"{"email":"a@b.c","password":"zzzzz"}"# } }));
    let body: Value = serde_json::from_str(out["request"]["data"].as_str().unwrap()).unwrap();
    assert_eq!(body, json!({ "email": "a@b.c", "password": "[Filtered]" }));

    let out = event(json!({ "request": { "data": "my password is hunter2" } }));
    assert_eq!(out["request"]["data"], "[Filtered]");
}

/// Relay moves a `Cookie` header into `cookies`, so each cookie is
/// scrubbed by its name.
#[test]
fn a_cookie_header_is_scrubbed_cookie_by_cookie() {
    let out = event(json!({ "request": { "headers": { "Cookie": "theme=dark; sessionid=abc" } } }));
    assert_eq!(
        out["request"]["headers"]["Cookie"],
        "theme=dark; sessionid=[Filtered]"
    );
    let out = event(json!({ "request": { "headers": [["cookie", "theme=dark; sessionid=abc"]] } }));
    assert_eq!(
        out["request"]["headers"][0][1],
        "theme=dark; sessionid=[Filtered]"
    );
}

/// Pairs (`[["key", "value"], ...]`) are scrubbed by their key, as headers
/// and query strings are sent by some SDKs.
#[test]
fn pairs_are_scrubbed_by_key() {
    let out = event(json!({ "request": {
        "headers": [["Authorization", "Basic abc"], ["Accept", "text/html"]],
        "query_string": [["foo", "bar"], ["password", "hello"], ["api_key", "secret_key"], ["empty", ""]],
        "cookies": [["sessionid", "abc"], ["theme", "dark"]],
    }, "extra": { "pairs": [["secret", "A1BBC234"], ["some_random_value", "my_password"], ["x", "abc"]] } }));
    assert_eq!(
        out["request"]["headers"],
        json!([["Authorization", "[Filtered]"], ["Accept", "text/html"]])
    );
    assert_eq!(
        out["request"]["query_string"],
        json!([
            ["foo", "bar"],
            ["password", "[Filtered]"],
            ["api_key", "[Filtered]"],
            ["empty", ""]
        ])
    );
    assert_eq!(
        out["request"]["cookies"],
        json!([["sessionid", "[Filtered]"], ["theme", "dark"]])
    );
    assert_eq!(
        out["extra"]["pairs"],
        json!([
            ["secret", "[Filtered]"],
            ["some_random_value", "[Filtered]"],
            ["x", "abc"]
        ])
    );
}

/// A query string or a cookie header sent as text keeps its form; only
/// the values that are personal change.
#[test]
fn a_query_string_and_cookies_sent_as_text_are_scrubbed_by_key() {
    let out = event(json!({ "request": {
        "query_string": "foo=bar&password=hello&the_secret=hello&empty&baz=bar",
        "cookies": "theme=dark; sessionid=abc; csrftoken=xyz",
    } }));
    assert_eq!(
        out["request"]["query_string"],
        "foo=bar&password=[Filtered]&the_secret=[Filtered]&empty&baz=bar"
    );
    assert_eq!(
        out["request"]["cookies"],
        "theme=dark; sessionid=[Filtered]; csrftoken=[Filtered]"
    );
}

#[test]
fn the_user_s_fields_are_scrubbed() {
    let out = event(json!({ "user": {
        "id": "42",
        "username": "secret",
        "email": "jane@example.com",
        "data": { "password": "x", "plan": "pro" },
        "geo": { "city": "Vienna" },
    } }));
    assert_eq!(
        out["user"],
        json!({
            "id": "42",
            "username": "[Filtered]",
            "email": "jane@example.com",
            "data": { "password": "[Filtered]", "plan": "pro" },
            "geo": { "city": "Vienna" },
        })
    );
}

#[test]
fn extra_and_the_server_name_are_scrubbed() {
    let settings = with_fields(&["db-7"], &[]);
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "server_name": "db-7.internal", "extra": { "a": "db-7" } }),
    );
    assert_eq!(out["server_name"], "[Filtered]");
    assert_eq!(out["extra"], json!({ "a": "[Filtered]" }));
}

/// A context Relay does not know is scrubbed like `extra`; the known ones
/// keep their fields, but for the few that are personal.
#[test]
fn contexts_are_scrubbed_unless_relay_knows_them() {
    let out = event(json!({ "contexts": {
        "secret": { "foo": "bar" },
        "biz": { "type": "biz", "password": "hello", "foo": "bar" },
        "device": { "type": "device", "name": "Jane's phone", "device_unique_identifier": "secret-id" },
        "response": {
            "type": "response",
            "status_code": 200,
            "headers": { "Set-Cookie": "sessionid=abc" },
            "data": { "token": "abc" },
        },
        "trace": { "type": "trace", "trace_id": "a".repeat(32), "data": { "password": "x" } },
    } }));
    let contexts = &out["contexts"];
    assert_eq!(contexts["secret"], Value::Null);
    assert_eq!(
        contexts["biz"],
        json!({ "type": "biz", "password": "[Filtered]", "foo": "bar" })
    );
    assert_eq!(contexts["device"]["name"], "Jane's phone");
    assert_eq!(contexts["device"]["device_unique_identifier"], "[Filtered]");
    assert_eq!(
        contexts["response"]["data"],
        json!({ "token": "[Filtered]" })
    );
    assert_eq!(contexts["response"]["status_code"], 200);
    assert_eq!(
        contexts["trace"]["data"],
        json!({ "password": "[Filtered]" })
    );
}

/// A context's kind comes from its `type`, and failing that its key.
#[test]
fn a_context_s_kind_is_its_type() {
    let out = event(json!({ "contexts": {
        "my_os": { "type": "os", "secret": "x" },
        "os": { "type": "custom", "secret": "x" },
    } }));
    assert_eq!(out["contexts"]["my_os"]["secret"], "x");
    assert_eq!(out["contexts"]["os"]["secret"], "[Filtered]");
}

#[test]
fn a_template_s_file_is_scrubbed() {
    let settings = with_fields(&["jane"], &[]);
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "template": { "filename": "jane/t.html", "lineno": 3 } }),
    );
    assert_eq!(
        out["template"],
        json!({ "filename": "[Filtered]", "lineno": 3 })
    );
}

#[test]
fn the_sdk_s_client_ip_is_scrubbed_but_not_its_settings() {
    let settings = with_fields(&["198.51"], &[]);
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "sdk": { "client_ip": "198.51.100.3", "name": "198.51" } }),
    );
    assert_eq!(
        out["sdk"],
        json!({ "client_ip": "[Filtered]", "name": "198.51" })
    );
}

/// The message is kept for grouping and reading: the defaults only replace
/// what they recognise in it, never filter it whole.
#[test]
fn a_message_only_has_what_is_recognised_replaced() {
    let text = "password reset for jane@example.com, card 4111-1111-1111-1111, ssn 123-45-6789, Bearer abc.def";
    let expected = "password reset for [email], card [creditcard], ssn [us-ssn], Bearer [token]";
    let out = event(json!({ "logentry": { "formatted": text } }));
    assert_eq!(out["logentry"]["formatted"], expected);
    let out = event(json!({ "message": text }));
    assert_eq!(out["message"], expected);
    let out = event(
        json!({ "logentry": { "formatted": "iban DE89370400440532013000 jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiI0MiJ9.Sfl" } }),
    );
    assert_eq!(out["logentry"]["formatted"], "iban [iban] jwt [jwt]");
}

#[test]
fn a_safe_field_does_not_stop_the_message_s_replacements() {
    let settings = with_fields(&[], &["formatted"]);
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "logentry": { "formatted": "mail jane@example.com" } }),
    );
    assert_eq!(out["logentry"]["formatted"], "mail [email]");
}

fn scrub_ip() -> DataScrubbing {
    DataScrubbing {
        scrub_ip_addresses: true,
        ..DataScrubbing::default()
    }
}

/// `scrubIPAddresses` also replaces any address found in a personal field.
#[test]
fn ip_scrubbing_replaces_addresses_in_personal_fields() {
    let out = scrubbed_with(
        &scrub_ip(),
        Item::Event,
        json!({
            "user": { "username": "73.133.27.120" },
            "breadcrumbs": { "values": [{ "message": "from 73.133.27.120 and 2001:db8::1, also ::ffff:192.0.2.128." }] },
            "extra": { "list": "10.0.0.1,10.0.0.2" },
            "tags": { "ip": "73.133.27.120" },
        }),
    );
    assert_eq!(out["user"]["username"], "[ip]");
    assert_eq!(
        out["breadcrumbs"]["values"][0]["message"],
        "from [ip] and [ip], also [ip]."
    );
    assert_eq!(out["extra"]["list"], "[ip],[ip]");
    assert_eq!(out["tags"]["ip"], "73.133.27.120");
}

/// Alone, without the data scrubber.
#[test]
fn ip_scrubbing_works_without_the_data_scrubber() {
    let settings = DataScrubbing {
        scrub_data: false,
        ..scrub_ip()
    };
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": { "a": "1.2.3.4", "password": "x" } }),
    );
    assert_eq!(out["extra"], json!({ "a": "[ip]", "password": "x" }));
}

#[test]
fn ip_scrubbing_leaves_versions_and_times_alone() {
    let out = scrubbed_with(
        &scrub_ip(),
        Item::Event,
        json!({ "extra": { "v": "1.2.3", "t": "12:30:45", "h": "dead:beef" } }),
    );
    assert_eq!(
        out["extra"],
        json!({ "v": "1.2.3", "t": "12:30:45", "h": "dead:beef" })
    );
}

fn attr(value: Value) -> Value {
    json!({ "type": "string", "value": value })
}

/// Logs, spans and metrics hold their data in attributes, each as personal
/// as `sentry-conventions` says its key is (unknown keys are).
#[test]
fn a_log_s_attributes_are_scrubbed_as_the_conventions_say() {
    let out = scrubbed(
        Item::Logs,
        json!({ "items": [{
        "body": "login failed for jane@example.com, password hunter2",
        "level": "warn",
        "attributes": {
            "password": attr(json!("hunter2")),
            "my.secret": attr(json!("x")),
            "user.name": attr(json!("my_password")),
            "sentry.release": attr(json!("password-reset@1.0")),
            "sentry.message.parameter.0": attr(json!("token=abc")),
            "count": { "type": "integer", "value": 3 },
        },
    }] }),
    );
    let log = &out["items"][0];
    assert_eq!(log["body"], "login failed for [email], password hunter2");
    assert_eq!(log["level"], "warn");
    assert_eq!(
        log["attributes"],
        json!({
            "password": attr(json!("[Filtered]")),
            "my.secret": attr(json!("[Filtered]")),
            "user.name": attr(json!("[Filtered]")),
            "sentry.release": attr(json!("password-reset@1.0")),
            "sentry.message.parameter.0": attr(json!("[Filtered]")),
            "count": { "type": "integer", "value": 3 },
        })
    );
}

/// The AI attributes the product shows only get the replacements.
#[test]
fn a_span_s_ai_attributes_only_get_the_replacements() {
    let out = scrubbed(
        Item::Spans,
        json!({ "items": [{
        "name": "chat",
        "attributes": {
            "gen_ai.prompt": attr(json!("my password is hunter2, mail jane@example.com")),
            "http.request.header.authorization": attr(json!("Basic abc")),
            "http.request.header.cookie": attr(json!("theme=dark; sessionid=abc")),
        },
    }] }),
    );
    let attributes = &out["items"][0]["attributes"];
    assert_eq!(
        attributes["gen_ai.prompt"]["value"],
        "my password is hunter2, mail [email]"
    );
    assert_eq!(
        attributes["http.request.header.authorization"]["value"],
        "[Filtered]"
    );
    assert_eq!(
        attributes["http.request.header.cookie"]["value"],
        "theme=dark; sessionid=[Filtered]"
    );
}

#[test]
fn a_metric_s_attributes_are_scrubbed_but_not_its_value() {
    let out = scrubbed(
        Item::TraceMetrics,
        json!({ "items": [{
        "name": "password.resets",
        "value": 4111111111111111u64,
        "attributes": { "auth_token": attr(json!("abc")) },
    }] }),
    );
    let metric = &out["items"][0];
    assert_eq!(metric["name"], "password.resets");
    assert_eq!(metric["value"], 4111111111111111u64);
    assert_eq!(metric["attributes"]["auth_token"]["value"], "[Filtered]");
}

/// A transaction's spans and a span sent alone: their `data`, by key.
#[test]
fn a_span_s_data_is_scrubbed_by_key() {
    let span = json!({
        "op": "db",
        "description": "SELECT password FROM users",
        "data": { "db.statement": "password = 'x'", "db.system": "postgresql", "my_token": "abc" },
    });
    let expected = json!({ "db.statement": "[Filtered]", "db.system": "postgresql", "my_token": "[Filtered]" });
    let out = scrubbed(Item::Span, span.clone());
    assert_eq!(out["data"], expected);
    assert_eq!(out["description"], "SELECT password FROM users");
    let out = event(json!({ "type": "transaction", "spans": [span] }));
    assert_eq!(out["spans"][0]["data"], expected);
    assert_eq!(out["spans"][0]["description"], "SELECT password FROM users");
}

/// A replay's URLs, segment names and tags are personal, and its user,
/// request and contexts are an event's. There is nothing else to it.
#[test]
fn a_replay_is_scrubbed_like_an_event() {
    let out = scrubbed(
        Item::Replay,
        json!({
            "replay_id": "a".repeat(32),
            "urls": ["https://example.com/reset?token=abc", "https://example.com/home"],
            "segment_names": ["password"],
            "tags": { "secret": "x" },
            "user": { "username": "secret" },
            "request": { "headers": { "Authorization": "Basic abc" } },
            "contexts": { "biz": { "password": "x" } },
            "my_field": { "password": "x" },
            "release": "password@1",
        }),
    );
    assert_eq!(
        out["urls"],
        json!(["[Filtered]", "https://example.com/home"])
    );
    assert_eq!(out["segment_names"], json!(["[Filtered]"]));
    assert_eq!(out["tags"]["secret"], "[Filtered]");
    assert_eq!(out["user"]["username"], "[Filtered]");
    assert_eq!(out["request"]["headers"]["Authorization"], "[Filtered]");
    assert_eq!(out["contexts"]["biz"]["password"], "[Filtered]");
    assert_eq!(out["my_field"], json!({ "password": "x" }));
    assert_eq!(out["release"], "password@1");
}

fn graphql(data: Value, response: Value) -> Value {
    json!({
        "request": { "api_target": "graphql", "data": data },
        "contexts": { "response": { "type": "response", "data": response } },
    })
}

/// A GraphQL request's variables are filtered, and so are the fields of
/// the response that share their names.
#[test]
fn graphql_variables_and_the_answers_named_after_them_are_filtered() {
    let input = graphql(
        json!({ "query": "mutation Login($pin: String!)", "variables": { "pin": "1234", "remember": true } }),
        json!({ "data": { "login": { "pin": "1234", "name": "Jane" }, "remember": false } }),
    );
    let settings = DataScrubbing {
        scrub_defaults: false,
        ..DataScrubbing::default()
    };
    let out = scrubbed_with(&settings, Item::Event, input);
    assert_eq!(
        out["request"]["data"]["variables"],
        json!({ "pin": "[Filtered]", "remember": "[Filtered]" })
    );
    assert_eq!(
        out["contexts"]["response"]["data"]["data"],
        json!({ "login": { "pin": "[Filtered]", "name": "Jane" }, "remember": "[Filtered]" })
    );
}

/// With no variables the query had its values written in: the whole
/// answer goes.
#[test]
fn a_graphql_answer_without_variables_is_dropped() {
    let out = event(graphql(
        json!({ "query": "{ me { name } }" }),
        json!({ "data": { "me": { "name": "Jane" } }, "errors": [] }),
    ));
    assert_eq!(out["contexts"]["response"]["data"], json!({ "errors": [] }));
}

#[test]
fn graphql_is_left_alone_without_the_scrubber_or_its_target() {
    let input = graphql(
        json!({ "variables": { "pin": "1234" } }),
        json!({ "data": { "pin": "1234" } }),
    );
    let off = DataScrubbing {
        scrub_data: false,
        ..DataScrubbing::default()
    };
    assert_eq!(scrubbed_with(&off, Item::Event, input.clone()), input);
    let mut rest = input.clone();
    rest["request"]["api_target"] = json!("rest");
    assert_eq!(event(rest.clone()), rest);
}

/// Built once per settings, and each settings gets its own.
#[test]
fn a_scrubber_is_built_once_for_the_same_settings() {
    let settings = with_fields(&["cached_pin"], &[]);
    let a = Scrubber::cached(&settings).unwrap();
    let b = Scrubber::cached(&settings.clone()).unwrap();
    assert!(std::sync::Arc::ptr_eq(&a, &b));
    let other = Scrubber::cached(&with_fields(&["other_pin"], &[])).unwrap();
    assert!(!std::sync::Arc::ptr_eq(&a, &other));
    let mut payload = json!({ "extra": { "cached_pin": "1" } });
    a.scrub(Item::Event, &mut payload);
    assert_eq!(payload["extra"]["cached_pin"], "[Filtered]");
    let off = DataScrubbing {
        scrub_data: false,
        ..DataScrubbing::default()
    };
    assert!(Scrubber::cached(&off).is_none());
}

/// Relay moves a response's `Set-Cookie` header into its `cookies`, so a
/// session cookie the server set is filtered like one the browser sent.
#[test]
fn a_set_cookie_header_is_scrubbed_cookie_by_cookie() {
    let out = event(json!({ "contexts": { "response": { "type": "response",
        "headers": { "Set-Cookie": "sessionid=abc; Path=/; HttpOnly" } } } }));
    assert_eq!(
        out["contexts"]["response"]["headers"]["Set-Cookie"],
        "sessionid=[Filtered]; Path=/; HttpOnly"
    );
}

// Advanced Data Scrubbing: `relayPiiConfig`, the rules and the selectors
// they apply to, run before the data scrubber's.

fn with_config(config: Value) -> DataScrubbing {
    DataScrubbing {
        scrub_data: false,
        scrub_defaults: false,
        pii_config: Some(config.to_string()),
        ..DataScrubbing::default()
    }
}

#[test]
fn a_custom_rule_replaces_the_value_its_selector_names() {
    let settings = with_config(json!({
        "rules": { "0": { "type": "anything", "redaction": { "method": "replace", "text": "[x]" } } },
        "applications": { "extra.order": ["0"] },
    }));
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": { "order": "1234", "plan": "pro" } }),
    );
    assert_eq!(out["extra"], json!({ "order": "[x]", "plan": "pro" }));
}

/// Relay's `remove`, also what a rule does with no method: all of a value
/// for `anything`, only what a pattern finds otherwise.
#[test]
fn remove_takes_out_the_value_or_what_a_pattern_finds() {
    let settings = with_config(json!({
        "rules": {
            "all": { "type": "anything", "redaction": { "method": "remove" } },
            "default": { "type": "anything" },
            "email": { "type": "email", "redaction": { "method": "remove" } },
        },
        "applications": { "extra.a": ["all"], "extra.b": ["default"], "extra.c": ["email"] },
    }));
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": { "a": "x", "b": { "deep": 1 }, "c": "mail jane@example.com now" } }),
    );
    assert_eq!(
        out["extra"],
        json!({ "a": null, "b": null, "c": "mail  now" })
    );
}

/// `mask` puts a `*` for each character found; `hash` its HMAC-SHA1
/// with an empty key, in upper-case hex, as Relay does.
#[test]
fn mask_and_hash_redact_what_a_rule_finds() {
    let settings = with_config(json!({
        "rules": {
            "mask": { "type": "email", "redaction": { "method": "mask" } },
            "hash": { "type": "email", "redaction": { "method": "hash" } },
        },
        "applications": { "extra.a": ["mask"], "extra.b": ["hash"] },
    }));
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": { "a": "to jane@example.com", "b": "to jane@example.com" } }),
    );
    assert_eq!(out["extra"]["a"], "to ****************");
    assert_eq!(
        out["extra"]["b"],
        "to F928C1B59170A978137BB69D2EF993131D4CCDC2"
    );
}

/// Each built-in rule, by its id, on the cases Relay's own tests check.
#[test]
fn the_built_in_rules_redact_as_relay_s() {
    let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiI0MiJ9.SflKxwRJSMeKKF2QT4";
    let cases = [
        (
            "@ip",
            "before 127.0.0.1 after",
            "before [ip] after".to_string(),
        ),
        (
            "@ip:hash",
            "before 127.0.0.1 after",
            "before AE12FE3B5F129B5CC4CDD2B136B7B7947C4D2741 after".into(),
        ),
        (
            "@ip:replace",
            "2001:db8::1,::ffff:192.0.2.1,192.0.2.2",
            "[ip],[ip],[ip]".into(),
        ),
        (
            "@imei",
            "before 356938035643809 after",
            "before [imei] after".into(),
        ),
        (
            "@mac",
            "ether 4a:00:04:10:9b:50",
            "ether *****************".into(),
        ),
        (
            "@mac:replace",
            "ether 4a:00:04:10:9b:50",
            "ether [mac]".into(),
        ),
        (
            "@uuid",
            "user id ceee0822-ed8f-4622-b2a3-789e73e75cd1",
            format!("user id {}", "*".repeat(36)),
        ),
        (
            "@uuid:replace",
            "user id ceee0822-ed8f-4622-b2a3-789e73e75cd1",
            "user id [uuid]".into(),
        ),
        (
            "@email",
            "John Appleseed <john@appleseed.com>",
            "John Appleseed <[email]>".into(),
        ),
        (
            "@email:hash",
            "John Appleseed <john@appleseed.com>",
            "John Appleseed <33835528AC0FFF1B46D167C35FEAAA6F08FD3F46>".into(),
        ),
        (
            "@iban",
            "some iban: DE89370400440532013000!",
            "some iban: [iban]!".into(),
        ),
        (
            "@creditcard",
            "John Appleseed 4571234567890112!",
            "John Appleseed [creditcard]!".into(),
        ),
        (
            "@creditcard",
            "project 4510944073809921 failed",
            "project 4510944073809921 failed".into(),
        ),
        (
            "@creditcard:mask",
            "John Appleseed 4571234567890112!",
            "John Appleseed ****************!".into(),
        ),
        (
            "@urlauth",
            "https://username:password@example.com/",
            "https://[auth]@example.com/".into(),
        ),
        (
            "@urlauth:legacy",
            "https://username:password@example.com/",
            "https://username:[Filtered]@example.com/".into(),
        ),
        (
            "@usssn",
            "my SSN is 078-05-1120",
            "my SSN is ***********".into(),
        ),
        (
            "@usssn:replace",
            "my SSN is 078-05-1120",
            "my SSN is [us-ssn]".into(),
        ),
        (
            "@jwt",
            &format!("token {jwt} after"),
            "token [jwt] after".into(),
        ),
        (
            "@jwt:remove",
            &format!("token {jwt} after"),
            "token  after".into(),
        ),
        (
            "@bearer",
            "Authorization: Bearer abc.def",
            "Authorization: Bearer [token]".into(),
        ),
        (
            "@userpath",
            r"C:\Users\mitsuhiko\Desktop",
            r"C:\Users\[user]\Desktop".into(),
        ),
        (
            "@userpath:replace",
            "File in /Users/mitsuhiko/Development/x",
            "File in /Users/[user]/Development/x".into(),
        ),
        (
            "@userpath:hash",
            "File in /Users/mitsuhiko/Development/x",
            "File in /Users/A8791A1A8D11583E0200CC1B9AB971B4D78B8A69/Development/x".into(),
        ),
        ("@anything:mask", "abc", "***".into()),
        ("@anything:filter", "abc", "[Filtered]".into()),
    ];
    for (rule, input, expected) in cases {
        let settings = with_config(json!({ "applications": { "extra.v": [rule] } }));
        let out = scrubbed_with(&settings, Item::Event, json!({ "extra": { "v": input } }));
        assert_eq!(out["extra"]["v"], expected, "{rule} on {input}");
    }
}

/// `@password` takes out a value under a password's key; the `pemkey`
/// rules leave the armour lines.
#[test]
fn key_and_group_rules_redact_as_relay_s() {
    let settings = with_config(json!({ "applications": {
        "extra.password": ["@password"],
        "extra.pem": ["@pemkey"],
        "extra.secret": ["@password:replace"],
    } }));
    let pem = "-----BEGIN EC PRIVATE KEY-----\nMIHbAgEB\n-----END EC PRIVATE KEY-----";
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": { "password": "hunter2", "pem": pem, "secret": "x" } }),
    );
    assert_eq!(out["extra"]["password"], Value::Null);
    assert_eq!(
        out["extra"]["pem"],
        "-----BEGIN EC PRIVATE KEY-----\n[pemkey]\n-----END EC PRIVATE KEY-----"
    );
    assert_eq!(out["extra"]["secret"], "[password]");
}

/// What the rules editor writes: a regex and the groups of it to redact,
/// and a key pattern whose values are redacted whole.
#[test]
fn pattern_and_redact_pair_rules_redact_what_they_say() {
    let settings = with_config(json!({
        "rules": {
            "order": {
                "type": "pattern",
                "pattern": r"(ord)-(\d+)",
                "replaceGroups": [2],
                "redaction": { "method": "replace", "text": "[order]" },
            },
            "whole": { "type": "pattern", "pattern": r"\d{4}", "redaction": { "method": "mask" } },
            "pair": { "type": "redact_pair", "keyPattern": "^api_", "redaction": { "method": "replace", "text": "[key]" } },
        },
        "applications": { "extra.note": ["order", "whole"], "extra.*": ["pair"] },
    }));
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": { "note": "ord-77 pin 1234", "api_key": "abc", "plan": "pro" } }),
    );
    assert_eq!(
        out["extra"],
        json!({ "note": "ord-[order] pin ****", "api_key": "[key]", "plan": "pro" })
    );
}

/// A `multiple` rule applies the ones it names; one that hides them gives
/// them its own redaction, as an alias does.
#[test]
fn multiple_and_alias_rules_apply_the_rules_they_name() {
    let settings = with_config(json!({
        "rules": {
            "both": { "type": "multiple", "rules": ["@email", "@ip"] },
            "hidden": {
                "type": "multiple",
                "rules": ["@email", "@ip"],
                "hideInner": true,
                "redaction": { "method": "replace", "text": "[gone]" },
            },
            "same": { "type": "alias", "rule": "@email:mask" },
        },
        "applications": { "extra.a": ["both"], "extra.b": ["hidden"], "extra.c": ["same"] },
    }));
    let text = "jane@example.com at 10.0.0.1";
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": { "a": text, "b": text, "c": text } }),
    );
    assert_eq!(out["extra"]["a"], "[email] at [ip]");
    assert_eq!(out["extra"]["b"], "[gone] at [gone]");
    assert_eq!(out["extra"]["c"], "**************** at 10.0.0.1");
}

/// Selectors combine paths with `&&`, `||`, `!` and parentheses, and the
/// one-character spellings Relay also reads (`&`, `|`, `~`).
#[test]
fn selectors_combine_with_boolean_operators() {
    let settings = with_config(json!({
        "rules": { "x": { "type": "anything", "redaction": { "method": "replace", "text": "x" } } },
        "applications": {
            "extra.a || extra.b": ["x"],
            "extra.nested.* && !extra.nested.keep": ["x"],
            "(extra.c | extra.d) & ~extra.d": ["x"],
        },
    }));
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": {
            "a": "1", "b": "2", "c": "3", "d": "4", "e": "5",
            "nested": { "drop": "6", "keep": "7" },
        } }),
    );
    assert_eq!(
        out["extra"],
        json!({ "a": "x", "b": "x", "c": "x", "d": "4", "e": "5", "nested": { "drop": "x", "keep": "7" } })
    );
}

/// What saving a project refuses, as Sentry does: a config that does not
/// parse, a pattern that does not compile, a selector that is not one.
#[test]
fn an_invalid_config_or_selector_is_refused() {
    let valid = json!({
        "rules": { "0": { "type": "pattern", "pattern": "a+", "redaction": { "method": "mask" } } },
        "applications": { "$string && !extra.keep": ["0", "@ip"] },
    });
    assert_eq!(validate_pii_config(&valid.to_string()), Ok(()));
    for invalid in [
        "not json".to_string(),
        json!({ "rules": { "0": { "type": "pattern", "pattern": "(" } }, "applications": { "$string": ["0"] } }).to_string(),
        json!({ "rules": { "0": { "type": "nope" } } }).to_string(),
        json!({ "applications": { "extra.(": ["@ip"] } }).to_string(),
    ] {
        assert!(validate_pii_config(&invalid).is_err(), "{invalid}");
    }
    for selector in [
        "extra.a",
        "$frame.abs_path",
        "**",
        "extra.'a b'.*",
        "!(a || b)",
    ] {
        assert_eq!(validate_selector(selector), Ok(()), "{selector}");
    }
    assert_eq!(
        validate_selector("*"),
        Err("wildcard must be part of a path".to_string())
    );
    assert_eq!(
        validate_selector("$frame.**.foo.**"),
        Err("deep wildcard used more than once".to_string())
    );
    for selector in ["", "a.", "a &&", "(a", "$nope", "a b"] {
        assert!(validate_selector(selector).is_err(), "{selector}");
    }
}

/// Relay reads a few old names as selectors in a config's applications.
#[test]
fn old_selector_names_are_read_as_types() {
    let settings = with_config(
        json!({ "applications": { "freeform": ["@email"], "databag": ["@anything:remove"] } }),
    );
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": { "note": "jane@example.com" }, "tags": [["a", "b"]] }),
    );
    assert_eq!(out["extra"], Value::Null);
}

/// A frame's path is scrubbed without its file name, which symbolication
/// and grouping need: taken out, the file name is what is left.
#[test]
fn a_frame_s_path_keeps_its_file_name() {
    let settings = with_config(json!({ "applications": {
        "$frame.abs_path": ["@anything:replace"],
        "$frame.filename": ["@anything:remove"],
        "$frame.module": ["@userpath"],
    } }));
    let frame = json!({
        "abs_path": "/Users/jane/shop/src/app.js",
        "filename": r"C:\Users\jane\app.js",
        "module": "/home/jane/shop/app.js",
        "function": "/Users/jane/x",
    });
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "exception": { "values": [{ "stacktrace": { "frames": [frame] } }] } }),
    );
    let frame = &out["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["abs_path"], "[Filtered]/app.js");
    assert_eq!(frame["filename"], "app.js");
    assert_eq!(frame["module"], "/home/[user]/shop/app.js");
    assert_eq!(frame["function"], "/Users/jane/x");
}

/// The instance's advanced rules run with the project's, as Sentry merges
/// an organization's into a project's: each config's own rules stay its
/// own, even under the same id, and a selector in both gets both lists.
#[test]
fn the_instance_s_advanced_rules_run_with_the_project_s() {
    let replace = |text: &str| json!({ "type": "anything", "redaction": { "method": "replace", "text": text } });
    let settings = DataScrubbing {
        instance_pii_config: Some(
            json!({
                "rules": { "0": replace("[instance]"), "both": { "type": "multiple", "rules": ["0"] } },
                "applications": { "extra.a": ["both"], "extra.c": ["@email"] },
            })
            .to_string(),
        ),
        pii_config: Some(
            json!({
                "rules": { "0": replace("[project]"), "same": { "type": "alias", "rule": "0" } },
                "applications": { "extra.b": ["same"], "extra.c": ["@ip"] },
            })
            .to_string(),
        ),
        ..with_config(json!({}))
    };
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": { "a": "x", "b": "y", "c": "jane@example.com 10.0.0.1" } }),
    );
    assert_eq!(
        out["extra"],
        json!({ "a": "[instance]", "b": "[project]", "c": "[email] [ip]" })
    );
}

/// Relay runs a selector's rules by id, and Sentry names a project's own
/// `project:<id>`: after the built-in ones, whatever their own id.
#[test]
fn a_project_s_own_rules_run_after_the_built_in_ones() {
    let settings = with_config(json!({
        "rules": { "0": { "type": "pattern", "pattern": "@b", "redaction": { "method": "replace", "text": "[own]" } } },
        "applications": { "extra.a": ["0", "@email"] },
    }));
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": { "a": "a@b.co" } }),
    );
    assert_eq!(out["extra"]["a"], "[email]");
}

/// A native image's files keep their names, as a frame's path does, and a
/// source map's `code_file` is never scrubbed: it has to match the frames'
/// paths. Relay types them so (`NativeImagePath`, `SourceMapDebugImage`),
/// and nothing else in `debug_meta` is personal.
#[test]
fn a_debug_image_s_files_keep_their_names() {
    let settings = with_config(json!({
        "applications": {
            "debug_meta.images.*.code_file || debug_meta.images.*.debug_file": ["@anything:remove"],
        },
    }));
    let image = |ty: &str| json!({ "type": ty, "code_file": "/Users/jane/app/Shop.dylib", "debug_file": "/Users/jane/app/Shop.dSYM" });
    let event =
        json!({ "debug_meta": { "images": [image("macho"), image("sourcemap"), image("jvm")] } });
    let out = scrubbed_with(&settings, Item::Event, event);
    assert_eq!(
        out["debug_meta"]["images"],
        json!([
            { "type": "macho", "code_file": "Shop.dylib", "debug_file": "Shop.dSYM" },
            { "type": "sourcemap", "code_file": "/Users/jane/app/Shop.dylib", "debug_file": null },
            { "type": "jvm", "code_file": "/Users/jane/app/Shop.dylib", "debug_file": "/Users/jane/app/Shop.dSYM" },
        ])
    );
}

/// A selector nested deeper than anyone writes is refused, not parsed until
/// the stack runs out.
#[test]
fn a_selector_nested_too_deep_is_refused() {
    let deep = format!("{}extra.a{}", "(".repeat(50_000), ")".repeat(50_000));
    assert!(validate_selector(&deep).is_err());
    assert!(validate_selector(&"!".repeat(50_000)).is_err());
    let config = json!({ "applications": { deep: ["@ip"] } }).to_string();
    assert!(validate_pii_config(&config).is_err());
    assert!(validate_selector(&format!("{}extra.a{}", "(".repeat(20), ")".repeat(20))).is_ok());
}

/// Groups are redacted where they are in the text, whatever their number:
/// a later group found first is not left behind.
#[test]
fn groups_are_redacted_in_the_order_they_appear() {
    let settings = with_config(json!({
        "rules": { "0": {
            "type": "pattern",
            "pattern": r"(?:public=(\w+);|secret=(\w+);)+",
            "replaceGroups": [1, 2],
            "redaction": { "method": "replace", "text": "[x]" },
        } },
        "applications": { "extra.a": ["0"] },
    }));
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": { "a": "secret=TOKEN;public=hello;" } }),
    );
    assert_eq!(out["extra"]["a"], "secret=[x];public=[x];");
}

/// The selectors an event's personal fields can be named by, with their
/// values, as Relay suggests them (`generate_selectors.rs`, `test_full`).
#[test]
fn an_event_suggests_the_selectors_of_its_personal_fields() {
    let event = json!({
        "message": "hi",
        "exception": { "values": [
            { "type": "ZeroDivisionError", "value": "Divided by zero",
              "stacktrace": { "frames": [{ "abs_path": "foo/bar/baz", "filename": "baz", "vars": { "foo": "bar" } }] } },
            { "type": "BrokenException", "value": "Something failed",
              "stacktrace": { "frames": [{ "vars": { "bam": "bar" } }] } },
        ] },
        "extra": { "My Custom Value": "123" },
        "request": { "headers": { "Authorization": "not really" } },
    });
    let found: Vec<(String, Option<String>)> = selector_suggestions(&event)
        .into_iter()
        .map(|s| (s.path, s.value))
        .collect();
    let expected = [
        ("$string", Some("123")),
        ("$string", Some("Divided by zero")),
        ("$string", Some("Something failed")),
        ("$string", Some("bar")),
        ("$string", Some("hi")),
        ("$string", Some("not really")),
        ("$error.value", Some("Divided by zero")),
        ("$error.value", Some("Something failed")),
        ("$frame.abs_path", Some("foo/bar/baz")),
        ("$frame.filename", Some("baz")),
        ("$frame.vars", None),
        ("$frame.vars.bam", Some("bar")),
        ("$frame.vars.foo", Some("bar")),
        ("$http.headers", None),
        ("$http.headers.Authorization", Some("not really")),
        ("$message", Some("hi")),
        ("extra", None),
        ("extra.'My Custom Value'", Some("123")),
    ];
    let expected: Vec<(String, Option<String>)> = expected
        .iter()
        .map(|(p, v)| (p.to_string(), v.map(str::to_string)))
        .collect();
    assert_eq!(found, expected);
}

/// An event with nothing personal suggests nothing (Relay's `test_empty`).
#[test]
fn an_event_with_nothing_personal_suggests_nothing() {
    assert!(selector_suggestions(&json!({ "logentry": { "message": "hi" } })).is_empty());
}

/// Why a config is refused starts as Relay's does, so the editor can put it
/// on the field at fault, as Sentry's does: `invalid selector: …` for a
/// selector, the regex crate's own `regex parse error: …` for a pattern.
#[test]
fn a_refused_config_says_which_part_is_at_fault() {
    let pattern = json!({
        "rules": { "0": { "type": "pattern", "pattern": "(", "redaction": { "method": "mask" } } },
        "applications": { "$string": ["0"] },
    });
    let error = validate_pii_config(&pattern.to_string()).unwrap_err();
    assert!(error.starts_with("regex parse error:"), "{error}");
    assert!(error.contains("error: unclosed group"), "{error}");

    let selector = json!({ "applications": { "extra.(": ["@ip"] } });
    let error = validate_pii_config(&selector.to_string()).unwrap_err();
    assert!(error.starts_with("invalid selector: "), "{error}");
}

// `_meta`: what was scrubbed, where and by which rule, as Relay records it.

#[test]
fn a_filtered_value_is_annotated_with_its_rule_and_range() {
    let event = scrubbed(Item::Event, json!({ "extra": { "password": "hello" } }));
    assert_eq!(
        event["_meta"],
        json!({ "extra": { "password": { "": {
            "rem": [["@password:filter", "s", 0, 10]],
            "len": 5
        } } } })
    );
}

#[test]
fn a_value_taken_out_is_annotated_without_a_range() {
    let event = scrubbed(Item::Event, json!({ "extra": { "a_password_number": 42 } }));
    assert_eq!(event["extra"]["a_password_number"], Value::Null);
    assert_eq!(
        event["_meta"]["extra"]["a_password_number"],
        json!({ "": { "rem": [["@password:filter", "x"]] } })
    );
}

/// A project's rule is named as Sentry names it, `project:<id>`, and each
/// redaction holds its range in the scrubbed text.
#[test]
fn a_custom_rule_annotates_each_part_it_redacts() {
    let settings = with_config(json!({
        "rules": { "0": {
            "type": "pattern", "pattern": "[0-9]+",
            "redaction": { "method": "mask" },
        } },
        "applications": { "extra.order": ["0"] },
    }));
    let event = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": { "order": "ab12cd345" } }),
    );
    assert_eq!(event["extra"]["order"], "ab**cd***");
    assert_eq!(
        event["_meta"]["extra"]["order"],
        json!({ "": {
            "rem": [["project:0", "m", 2, 4], ["project:0", "m", 6, 9]],
            "len": 9
        } })
    );
}

/// A rule that hides its inner rules is the one their redactions name,
/// as Relay names it, so the dashboard points at the rule that was set.
#[test]
fn a_rule_that_hides_its_inner_rules_is_the_one_annotated() {
    let settings = with_config(json!({
        "rules": {
            "digits": { "type": "pattern", "pattern": "[0-9]+", "redaction": { "method": "remove" } },
            "all": {
                "type": "multiple", "rules": ["digits"], "hideInner": true,
                "redaction": { "method": "replace", "text": "#" },
            },
            "shown": { "type": "alias", "rule": "@email", "redaction": { "method": "mask" } },
        },
        "applications": { "extra.a": ["all"], "extra.b": ["shown"] },
    }));
    let event = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": { "a": "x1", "b": "me@x.io" } }),
    );
    assert_eq!(
        event["_meta"]["extra"]["a"][""]["rem"],
        json!([["project:all", "s", 1, 2]])
    );
    assert_eq!(event["_meta"]["extra"]["b"][""]["rem"][0][0], "@email");
}

/// `_meta` already in the event is not the event's data: it is kept as it
/// came, and what scrubbing records is added to it.
#[test]
fn the_meta_an_event_brings_is_kept() {
    let sent = json!({ "": { "err": ["invalid_data"] } });
    let event = scrubbed(
        Item::Event,
        json!({
            "extra": { "password": "x" },
            "_meta": { "extra": { "other": sent }, "user": { "password": sent } },
        }),
    );
    assert_eq!(event["_meta"]["extra"]["other"], sent);
    assert_eq!(event["_meta"]["user"]["password"], sent);
    assert_eq!(
        event["_meta"]["extra"]["password"][""]["rem"][0][0],
        "@password:filter"
    );
}

/// A header is annotated where Relay annotates it, as the value of its
/// pair; text scrubbed part by part (a query string, a body) keeps its
/// form, so its remarks are the whole value's, without ranges.
#[test]
fn headers_and_text_scrubbed_in_parts_are_annotated() {
    let event = scrubbed(
        Item::Event,
        json!({ "request": {
            "headers": [["Accept", "*/*"], ["Authorization", "Bearer abc"]],
            "query_string": "a=1&password=secret",
            "data": "{\"password\":\"x\",\"n\":1}",
        } }),
    );
    let meta = &event["_meta"]["request"];
    assert_eq!(meta["headers"]["1"]["1"][""]["rem"][0][0], "@bearer:filter");
    assert!(meta["headers"].get("0").is_none());
    assert_eq!(
        meta["query_string"],
        json!({ "": { "rem": [["@password:filter", "s"]], "len": 19 } })
    );
    assert_eq!(
        meta["data"],
        json!({ "": { "rem": [["@password:filter", "s"]], "len": 22 } })
    );
}

/// A value one rule redacts in part and a later one takes out keeps both
/// remarks, as Relay keeps them.
#[test]
fn a_value_taken_out_after_a_redaction_keeps_both_remarks() {
    let settings = with_config(json!({
        "rules": {
            "a": { "type": "pattern", "pattern": "[0-9]", "redaction": { "method": "replace", "text": "#" } },
            "b": { "type": "anything", "redaction": { "method": "remove" } },
        },
        "applications": { "extra.x": ["a", "b"] },
    }));
    let event = scrubbed_with(&settings, Item::Event, json!({ "extra": { "x": "7up" } }));
    assert_eq!(event["extra"]["x"], Value::Null);
    assert_eq!(
        event["_meta"]["extra"]["x"],
        json!({ "": { "rem": [["project:a", "s", 0, 1], ["project:b", "x"]], "len": 3 } })
    );
}

/// Ranges are bytes of the scrubbed text, as Relay counts them; the length
/// is the original's in characters.
#[test]
fn ranges_count_bytes_and_the_length_characters() {
    let settings = with_config(json!({
        "rules": { "0": { "type": "pattern", "pattern": "[0-9]+", "redaction": { "method": "mask" } } },
        "applications": { "extra.note": ["0"] },
    }));
    let event = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": { "note": "café 42" } }),
    );
    assert_eq!(event["extra"]["note"], "café **");
    assert_eq!(
        event["_meta"]["extra"]["note"],
        json!({ "": { "rem": [["project:0", "m", 6, 8]], "len": 7 } })
    );
}

/// A `_meta` that is not an object holds nothing to keep.
#[test]
fn a_meta_that_is_not_an_object_is_replaced() {
    let event = scrubbed(
        Item::Event,
        json!({ "extra": { "password": "x" }, "_meta": "junk" }),
    );
    assert_eq!(
        event["_meta"]["extra"]["password"][""]["rem"][0][0],
        "@password:filter"
    );
}

/// `scrubIPAddresses` takes out the fields that hold the client's address,
/// as Relay does: each stays, `null`, with what took it out, after the
/// address `@ip:replace` found in it (Relay's `http_remote_addr_stripped`).
#[test]
fn the_client_s_address_is_taken_out_and_annotated() {
    let event = scrubbed_with(
        &scrub_ip(),
        Item::Event,
        json!({
            "request": { "env": { "REMOTE_ADDR": "127.0.0.1" } },
            "user": { "id": "42", "ip_address": "{{auto}}" },
            "sdk": { "name": "sentry.python", "client_ip": "127.0.0.1" },
        }),
    );
    assert_eq!(event["request"]["env"]["REMOTE_ADDR"], Value::Null);
    assert_eq!(event["user"], json!({ "id": "42", "ip_address": null }));
    assert_eq!(event["sdk"]["client_ip"], Value::Null);
    assert_eq!(
        event["_meta"]["request"]["env"]["REMOTE_ADDR"],
        json!({ "": {
            "rem": [["@ip:replace", "s", 0, 4], ["@anything:remove", "x"]],
            "len": 9
        } })
    );
    assert_eq!(
        event["_meta"]["user"]["ip_address"],
        json!({ "": { "rem": [["@anything:remove", "x"]] } })
    );
}

/// Relay runs the applications in the order of their parsed selectors, not
/// of their text: `$string` (a type) before `$error.value` (a type and a
/// key), whatever config each came from.
#[test]
fn applications_run_in_the_order_relay_sorts_their_selectors() {
    // A path, and an `||`, which Relay sorts before any path.
    for first in ["$string", "$string || $number"] {
        let settings = DataScrubbing {
        instance_pii_config: Some(
            json!({
                "rules": { "tok": { "type": "pattern", "pattern": "tok_[a-z0-9]+", "redaction": { "method": "replace", "text": "<12>" } } },
                "applications": { first: ["tok"] },
            })
            .to_string(),
        ),
        ..with_config(json!({
            "rules": { "digits": { "type": "pattern", "pattern": "[0-9]+", "redaction": { "method": "mask" } } },
            "applications": { "$error.value": ["digits"] },
        }))
    };
        let event = scrubbed_with(
            &settings,
            Item::Event,
            json!({ "exception": { "values": [{ "type": "E", "value": "for tok_a1 now" }] } }),
        );
        // Replaced first; the mask that runs after it finds no digit left, as
        // Relay leaves what a rule put in alone. The other way round, the mask
        // would take the `1` and leave `<12>*`.
        assert_eq!(
            event["exception"]["values"][0]["value"], "for <12> now",
            "{first}"
        );
    }
}

/// Remarks the SDK recorded for a value stay, the server's after them, and
/// so does the length it recorded, as Relay adds to a value's `Meta`.
#[test]
fn the_sdk_s_remarks_on_a_value_come_first() {
    let event = scrubbed(
        Item::Event,
        json!({
            "extra": { "password": "abc" },
            "_meta": { "extra": { "password": { "": {
                "rem": [["sdk-rule", "s", 0, 3]], "len": 20, "err": ["x"]
            } } } },
        }),
    );
    assert_eq!(
        event["_meta"]["extra"]["password"][""],
        json!({
            "rem": [["sdk-rule", "s", 0, 3], ["@password:filter", "s", 0, 10]],
            "len": 20,
            "err": ["x"],
        })
    );
}

/// A parameter that comes twice keeps what each of its values went through.
#[test]
fn a_repeated_parameter_keeps_the_remarks_of_each_value() {
    let settings = with_config(json!({
        "rules": {
            "a": { "type": "pattern", "pattern": "^one$", "redaction": { "method": "mask" } },
            "b": { "type": "pattern", "pattern": "^two$", "redaction": { "method": "mask" } },
        },
        "applications": { "$string": ["a", "b"] },
    }));
    let event = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "request": { "query_string": "x=one&x=two" } }),
    );
    assert_eq!(event["request"]["query_string"], "x=***&x=***");
    assert_eq!(
        event["_meta"]["request"]["query_string"][""]["rem"],
        json!([["project:a", "m"], ["project:b", "m"]])
    );
}

/// A field named like a key of `_meta`'s own (`len`, `rem`) is a field:
/// its meta merges like any other.
#[test]
fn a_field_named_len_takes_the_meta_of_its_value() {
    let settings = with_config(json!({
        "rules": { "digits": { "type": "pattern", "pattern": "[0-9]+", "redaction": { "method": "mask" } } },
        "applications": { "extra.len": ["digits"] },
    }));
    let event = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "extra": { "len": "12" }, "_meta": { "extra": { "len": 0 } } }),
    );
    assert_eq!(event["extra"]["len"], "**");
    assert_eq!(
        event["_meta"]["extra"]["len"][""]["rem"][0][0],
        "project:digits"
    );
}

/// Relay types a list of pairs (a query string, cookies, headers) as an
/// object, so a rule for `$object` there takes all of it.
#[test]
fn pairs_of_the_request_are_objects_to_a_rule() {
    let settings = with_config(json!({
        "rules": { "0": { "type": "anything", "redaction": { "method": "remove" } } },
        "applications": {
            "$http.cookies && $object": ["0"],
            "$http.query_string && $object": ["0"],
            "$http.headers && $object": ["0"],
        },
    }));
    let out = scrubbed_with(
        &settings,
        Item::Event,
        json!({ "request": {
            "cookies": [["a", "1"]],
            "query_string": [["b", "2"]],
            "headers": [["C", "3"]],
        } }),
    );
    let request = &out["request"];
    assert_eq!(request["cookies"], Value::Null, "{request}");
    assert_eq!(request["query_string"], Value::Null, "{request}");
    assert_eq!(request["headers"], Value::Null, "{request}");
}
