//! Data scrubbing (`rustrak::pii`): Sentry's "Data Scrubber" with its
//! defaults, sensitive fields and safe fields, as Relay applies them.

use rustrak::pii::{DataScrubbing, Item, Scrubber};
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
    assert_eq!(out, json!({ "my_field": { "password": "[Filtered]" } }));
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
    assert_eq!(
        out,
        json!({ "server_name": "[Filtered]", "extra": { "a": "[Filtered]" } })
    );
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
