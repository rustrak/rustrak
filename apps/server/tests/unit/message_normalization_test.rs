//! Message normalization for grouping.
//!
//! Cases are taken verbatim from Sentry's `standard_cases`
//! (tests/sentry/grouping/test_parameterization.py). Patterns Rustrak does not
//! port — hostname, ip, random_id, multi_part_random_id, traceparent, all of
//! which need a validation callback — are excluded.

use rustrak::services::normalize_message_for_grouping;

const CASES: &[(&str, &str, &str)] = &[
    ("email", "maisey@dogsaregreat.com", "<email>"),
    (
        "email - with period",
        "maisey.thedog@dogsaregreat.com",
        "<email>",
    ),
    (
        "email - with plus sign",
        "maisey+thedog@dogsaregreat.com",
        "<email>",
    ),
    (
        "email - 254-char local part",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa@example.com",
        "<email>",
    ),
    (
        "email - 255-char local part partially matched",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa@example.com",
        "a<email>",
    ),
    ("url - no subdomain", "http://dogsaregreat.com", "<url>"),
    (
        "url - with subdomain",
        "http://dogs.squirrelchasers.net",
        "<url>",
    ),
    (
        "url - with path",
        "http://dogsaregreat.com/adopt/dont/shop",
        "<url>",
    ),
    (
        "url - with path/trailing slash",
        "http://dogsaregreat.com/adopt/dont/shop/",
        "<url>",
    ),
    (
        "url - with internal comma",
        "http://dogsaregreat.com?tricks=spin,kangaroo",
        "<url>",
    ),
    (
        "url - with trailing comma",
        "http://dogsaregreat.com, http://numberonedog.com",
        "<url>, <url>",
    ),
    (
        "url - with path/filename",
        "http://dogsaregreat.com/adopt/dont/shop.js",
        "<url>",
    ),
    (
        "url - with trailing period",
        "The URL is http://dogsaregreat.com.",
        "The URL is <url>.",
    ),
    (
        "url - with querystring",
        "http://dogsaregreat.com/adopt/dont/shop.js?command=sit&trick=spin",
        "<url>",
    ),
    (
        "url - with anchor",
        "http://dogsaregreat.com/adopt/dont/shop.html#shelters",
        "<url>",
    ),
    (
        "url - with username/password",
        "http://charlie:s3cretSqu1rrel@dogsaregreat.com:10",
        "<url>",
    ),
    (
        "url - with encoding",
        "http://dogsaregreat.com/%F0%9F%90%B6",
        "<url>",
    ),
    ("url - localhost", "http://localhost:8000", "<url>"),
    ("url - single-segment domain", "http://dogserver", "<url>"),
    (
        "url - one-character path",
        "http://d ogsaregreat",
        "<url> ogsaregreat",
    ),
    ("url - tcp", "tcp://dogsaregreat.com:10", "<url>"),
    (
        "url - filepath",
        "file:///Users/Maisey/Documents/squirrel_chasing_trophy.jpg",
        "<url>",
    ),
    ("url - postgres", "postgresql:///dogdb", "<url>"),
    (
        "url - app-specific scheme",
        "best-dogs-app://number-one-dog",
        "<url>",
    ),
    ("url - ipv4", "http://11.21.12.31", "<url>"),
    ("url - ipv4 with port", "http://11.21.12.31:12", "<url>"),
    ("url - ipv6", "http://2001:db8::1", "<url>"),
    ("url - ipv6 with port", "http://[2001:db8::1]:80", "<url>"),
    ("uuid", "7c1811ed-e98f-4c9c-a9f9-58c757ff494f", "<uuid>"),
    (
        "uuid - multiple",
        "bea691f2-2e25-4bec-6838-e0c44b03d60a/7c1811ed-e98f-4c9c-a9f9-58c757ff494f",
        "<uuid>/<uuid>",
    ),
    ("sha1", "5fc35719b9cf96ec602dbc748ff31c587a46961d", "<sha1>"),
    ("md5", "0751007cd28df267e8e051b51f918c60", "<md5>"),
    (
        "mac address - lowercase with colons",
        "e4:55:a8:26:1e:2d",
        "<mac_addr>",
    ),
    (
        "mac address - uppercase with colons",
        "E4:55:A8:26:1E:2D",
        "<mac_addr>",
    ),
    (
        "mac address - lowercase with dashes",
        "e4-55-a8-26-1e-2d",
        "<mac_addr>",
    ),
    (
        "mac address - uppercase with dashes",
        "E4-55-A8-26-1E-2D",
        "<mac_addr>",
    ),
    (
        "mac address - lowercase with spaces",
        "e4 55 a8 26 1e 2d",
        "<mac_addr>",
    ),
    (
        "mac address - uppercase with spaces",
        "E4 55 A8 26 1E 2D",
        "<mac_addr>",
    ),
    (
        "mac address - lowercase with dots",
        "e455.a826.1e2d",
        "<mac_addr>",
    ),
    (
        "mac address - uppercase with dots",
        "E455.A826.1E2D",
        "<mac_addr>",
    ),
    ("date", "2024-02-20T22:16:36", "<date>"),
    ("date - RFC822", "Mon, 02 Jan 06 15:04 MST", "<date>"),
    ("date - RFC822Z", "Mon, 02 Jan 06 15:04 -0700", "<date>"),
    (
        "date - RFC850 abbreviated weekday",
        "Mon, 02-Jan-06 15:04:05 MST",
        "<date>",
    ),
    (
        "date - RFC850 full weekday",
        "Monday, 02-Jan-06 15:04:05 MST",
        "<date>",
    ),
    ("date - RFC1123", "Mon, 02 Jan 2006 15:04:05 MST", "<date>"),
    (
        "date - RFC1123Z",
        "Mon, 02 Jan 2006 15:04:05 -0700",
        "<date>",
    ),
    (
        "date - JS minus",
        "Mon Jan 02 2006 14:04:05 GMT-0800 (Pacific Standard Time)",
        "<date>",
    ),
    (
        "date - JS utc",
        "Mon Jan 02 2006 14:04:05 GMT+0000 (UTC)",
        "<date>",
    ),
    (
        "date - JS plus",
        "Mon Jan 02 2006 14:04:05 GMT+0800 (Pacific Standard Time)",
        "<date>",
    ),
    (
        "date - JS minus without tz",
        "Mon Jan 02 2006 14:04:05 GMT-0800",
        "<date>",
    ),
    (
        "date - JS utc without tz",
        "Mon Jan 02 2006 14:04:05 GMT+0000",
        "<date>",
    ),
    (
        "date - JS plus without tz",
        "Mon Jan 02 2006 14:04:05 GMT+0800",
        "<date>",
    ),
    ("date - RFC3339", "2006-01-02T15:04:05Z07:00", "<date>"),
    (
        "date - RFC3339 without offset",
        "2006-01-02T15:04:05Z",
        "<date>",
    ),
    (
        "date - RFC3339Nano",
        "2006-01-02T15:04:05.999999999Z07:00",
        "<date>",
    ),
    (
        "date - RFC3339Nano without offset",
        "2006-01-02T15:04:05.999999999Z",
        "<date>",
    ),
    ("date - plain", "2006-01-02", "<date>"),
    ("date - long", "Jan 18, 2019", "<date>"),
    (
        "date - datetime space-separated",
        "2006-01-02 15:04:05",
        "<date>",
    ),
    (
        "date - datetime space-separated UTC",
        "2006-01-02 15:04:05Z",
        "<date>",
    ),
    (
        "date - datetime space-separated w offset",
        "2006-01-02 15:04:05+01:00",
        "<date>",
    ),
    (
        "date - datetime T-separated",
        "2006-01-02T15:04:05",
        "<date>",
    ),
    (
        "date - datetime T-separated UTC",
        "2006-01-02T15:04:05Z",
        "<date>",
    ),
    (
        "date - datetime T-separated w offset",
        "2006-01-02T15:04:05+01:00",
        "<date>",
    ),
    (
        "date - datetime compressed space-separated",
        "20060102 150405",
        "<date>",
    ),
    (
        "date - datetime compressed space-separated UTC",
        "20060102 150405Z",
        "<date>",
    ),
    (
        "date - datetime compressed space-separated w offset",
        "20060102 150405+0100",
        "<date>",
    ),
    (
        "date - datetime compressed T-separated",
        "20060102T150405",
        "<date>",
    ),
    (
        "date - datetime compressed T-separated UTC",
        "20060102T150405Z",
        "<date>",
    ),
    (
        "date - datetime compressed T-separated w offset",
        "20060102T150405+0100",
        "<date>",
    ),
    ("date - kitchen", "11:21", "<date>"),
    ("date - kitchen with seconds", "12:31:12", "<date>"),
    (
        "date - kitchen with seconds uppercase",
        "11:21:12 AM",
        "<date>",
    ),
    (
        "date - kitchen with seconds lowercase",
        "12:31:12 pm",
        "<date>",
    ),
    (
        "date - kitchen uppercase without space",
        "11:21PM",
        "<date>",
    ),
    ("date - kitchen uppercase with space", "12:31 PM", "<date>"),
    (
        "date - kitchen lowercase without space",
        "11:21pm",
        "<date>",
    ),
    ("date - kitchen lowercase with space", "12:31 pm", "<date>"),
    ("date - kitchen 24-hour", "23:21", "<date>"),
    ("date - kitchen 24-hour with seconds", "23:21:12", "<date>"),
    (
        "date - kitchen 24-hour with leading zero",
        "09:08",
        "<date>",
    ),
    ("date - kitchen 24-hour no leading zero", "9:08", "<date>"),
    (
        "date - kitchen 24-hour midnight with leading zero",
        "00:31",
        "<date>",
    ),
    (
        "date - kitchen 24-hour midnight no leading zero",
        "0:12",
        "<date>",
    ),
    (
        "date - kitchen too many initial digits",
        "908:31",
        "<int>:<int>",
    ),
    (
        "date - kitchen too many final digits",
        "11:2112",
        "<int>:<int>",
    ),
    ("date - kitchen hour too big", "31:21", "<int>:<int>"),
    ("date - kitchen minute too big", "12:99", "<int>:<int>"),
    (
        "date - kitchen second too big",
        "12:31:99",
        "<int>:<int>:<int>",
    ),
    ("date - time", "15:04:05", "<date>"),
    ("date - basic", "Mon Jan 02, 1999", "<date>"),
    (
        "date - datetime compressed date",
        "20240220 11:55:33.546593",
        "<date>",
    ),
    ("date - datestamp", "2024-02-23 02:13:53.418", "<date>"),
    (
        "date - datetime object",
        "datetime.datetime(2025, 6, 24, 18, 33, 0, 447640)",
        "<date>",
    ),
    ("duration - 0ms", "0ms", "<duration>"),
    ("duration - 1ms", "1ms", "<duration>"),
    ("duration - 10ms", "10ms", "<duration>"),
    ("duration - 1000000ms", "1000000ms", "<duration>"),
    ("duration - 0s", "0s", "<duration>"),
    ("duration - 0.100s", "0.100s", "<duration>"),
    ("duration - 1.234s", "1.234s", "<duration>"),
    ("duration - 10s", "10s", "<duration>"),
    ("duration - 100.0000s", "100.0000s", "<duration>"),
    (
        "duration - 20-digit ms",
        "99999999999999999999ms",
        "<duration>",
    ),
    (
        "duration - 20-digit s",
        "99999999999999999999s",
        "<duration>",
    ),
    (
        "duration - 20-digit decimal s",
        "99999999999999999999.99999999999999999999s",
        "<duration>",
    ),
    (
        "duration - 21-digit ms not matched",
        "999999999999999999999ms",
        "999999999999999999999ms",
    ),
    (
        "duration - 21-digit s not matched",
        "999999999999999999999s",
        "999999999999999999999s",
    ),
    (
        "duration - s glued to preceding word",
        "retry10s",
        "retry10s",
    ),
    (
        "duration - ms glued to following word",
        "123msabc",
        "123msabc",
    ),
    (
        "duration - with surrounding spaces",
        "took 500ms to complete",
        "took <duration> to complete",
    ),
    (
        "duration - with surrounding spaces s",
        "took 1.5s to complete",
        "took <duration> to complete",
    ),
    (
        "swift_txn_id - base",
        "tx274a77a8975c4a66aeb24-0052d95365",
        "<swift_txn_id>",
    ),
    (
        "swift_txn_id - with suffix",
        "tx274a77a8975c4a66aeb24-0052d95365-cluster01",
        "<swift_txn_id>",
    ),
    (
        "swift_txn_id - missing prefix",
        "ab274a77a8975c4a66aeb24-0052d95365",
        "<hex>-<hex>",
    ),
    ("hex with prefix - lowercase, 4 digits", "0x9af8", "<hex>"),
    ("hex with prefix - uppercase, 4 digits", "0x9AF8", "<hex>"),
    (
        "hex with prefix - lowercase, 8 digits",
        "0x9af8c3be",
        "<hex>",
    ),
    (
        "hex with prefix - uppercase, 8 digits",
        "0x9AF8C3BE",
        "<hex>",
    ),
    (
        "hex with prefix - lowercase, 10 digits",
        "0x9af8c3be3a",
        "<hex>",
    ),
    (
        "hex with prefix - uppercase, 10 digits",
        "0x9AF8C3BE3A",
        "<hex>",
    ),
    (
        "hex with prefix - lowercase, 16 digits",
        "0x9af8c3be3a1231fe",
        "<hex>",
    ),
    (
        "hex with prefix - uppercase, 16 digits",
        "0x9AF8C3BE3A1231FE",
        "<hex>",
    ),
    (
        "hex with prefix - lowercase, 24 digits",
        "0x9af8c3be3a1231fe1121acb1",
        "<hex>",
    ),
    (
        "hex with prefix - uppercase, 24 digits",
        "0x9AF8C3BE3A1231FE1121ACB1",
        "<hex>",
    ),
    (
        "hex with prefix - lowercase, no numbers",
        "0xdeadbeef",
        "<hex>",
    ),
    (
        "hex with prefix - uppercase, no numbers",
        "0xDEADBEEF",
        "<hex>",
    ),
    ("hex without prefix - lowercase, < 4 digits", "9af", "9af"),
    ("hex without prefix - uppercase, < 4 digits", "9AF", "9AF"),
    ("hex without prefix - lowercase, 4 digits", "9af8", "<hex>"),
    ("hex without prefix - uppercase, 4 digits", "9AF8", "<hex>"),
    (
        "hex without prefix - lowercase, 8 digits",
        "9af8c3be",
        "<hex>",
    ),
    (
        "hex without prefix - uppercase, 8 digits",
        "9AF8C3BE",
        "<hex>",
    ),
    (
        "hex without prefix - lowercase, 10 digits",
        "9af8c3be3a",
        "<hex>",
    ),
    (
        "hex without prefix - uppercase, 10 digits",
        "9AF8C3BE3A",
        "<hex>",
    ),
    (
        "hex without prefix - lowercase, 16 digits",
        "9af8c3be3a1231fe",
        "<hex>",
    ),
    (
        "hex without prefix - uppercase, 16 digits",
        "9AF8C3BE3A1231FE",
        "<hex>",
    ),
    (
        "hex without prefix - lowercase, 24 digits",
        "9af8c3be3a1231fe1121acb1",
        "<hex>",
    ),
    (
        "hex without prefix - uppercase, 24 digits",
        "9AF8C3BE3A1231FE1121ACB1",
        "<hex>",
    ),
    (
        "hex without prefix - lowercase, 128 digits",
        "b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0",
        "<hex>",
    ),
    (
        "hex without prefix - uppercase, 128 digits",
        "B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0B0",
        "<hex>",
    ),
    (
        "hex without prefix - lowercase, no numbers, < 8 digits",
        "deadbee",
        "deadbee",
    ),
    (
        "hex without prefix - uppercase, no numbers, < 8 digits",
        "DEADBEE",
        "DEADBEE",
    ),
    (
        "hex without prefix - lowercase, no numbers, 8 digits",
        "deadbeef",
        "<hex>",
    ),
    (
        "hex without prefix - uppercase, no numbers, 8 digits",
        "DEADBEEF",
        "<hex>",
    ),
    (
        "hex without prefix - lowercase, no numbers until later",
        "cafe 123",
        "cafe <int>",
    ),
    (
        "hex without prefix - uppercase, no numbers until later",
        "CAFE 123",
        "CAFE <int>",
    ),
    (
        "hex without prefix - no letters, < 8 digits, positive",
        "1234567",
        "<int>",
    ),
    (
        "hex without prefix - no letters, < 8 digits, negative",
        "-1234567",
        "<int>",
    ),
    (
        "hex without prefix - no letters, 8+ digits, positive",
        "12345678",
        "<hex>",
    ),
    (
        "hex without prefix - no letters, 8+ digits, negative",
        "-12345678",
        "<hex>",
    ),
    (
        "hex without prefix - leading underscore",
        "img_3f26.jpg",
        "img_<hex>.jpg",
    ),
    (
        "hex without prefix - trailing underscore",
        "3f26_thumbnail.jpg",
        "<hex>_thumbnail.jpg",
    ),
    ("git sha", "commit a93c7d2", "commit <git_sha>"),
    ("git sha - all letters", "commit cabcafe", "commit cabcafe"),
    ("git sha - all numbers", "commit 4150908", "commit <int>"),
    ("random id - too short ", "k9M", "k9M"),
    (
        "random id - insufficient letter/number switches",
        "k92MtdgDcgG",
        "k92MtdgDcgG",
    ),
    ("random id - no capitals, < 6 chars", "k9m2d", "k9m2d"),
    (
        "random id - no capitals until later, < 6 chars",
        "k9m2d DOGS",
        "k9m2d DOGS",
    ),
    ("random id - no lowercase, < 6 chars", "K9M2D", "K9M2D"),
    (
        "random id - no lowercase until later, < 6 chars",
        "K9M2D dogs",
        "K9M2D dogs",
    ),
    ("random id - no numbers", "kMtdgDcgG", "kMtdgDcgG"),
    (
        "random id - no numbers until later",
        "kMtdgDcgG 1121",
        "kMtdgDcgG <int>",
    ),
    (
        "random id - dash-separated, no letters at all",
        "1121-1231-2012",
        "<int>-<int>-<int>",
    ),
    (
        "random id - dash-separated, no numbers at all",
        "dogs-are-great",
        "dogs-are-great",
    ),
    ("float", "0.23", "<float>"),
    (
        "float - postive, too many segments",
        "1.2.3",
        "<int>.<int>.<int>",
    ),
    (
        "float - negative, too many segments",
        "-1.2.3",
        "<int>.<int>.<int>",
    ),
    ("int", "23", "<int>"),
    ("int - negative", "-23", "<int>"),
    ("int - separator", "0:17502", "<int>:<int>"),
    (
        "int - separator negative no space",
        "value:-17502",
        "value:<int>",
    ),
    (
        "int - separator negative with space",
        "value: -17502",
        "value: <int>",
    ),
    (
        "int - in dashed string with numbers",
        "415-908",
        "<int>-<int>",
    ),
    (
        "int - in dashed string with letters",
        "maisey-908",
        "maisey-<int>",
    ),
    ("int - leading underscore", "img_1121.jpg", "img_<int>.jpg"),
    (
        "int - trailing underscore",
        "1231_thumbnail.jpg",
        "<int>_thumbnail.jpg",
    ),
    (
        "int - parens",
        "{\"msg\" => \"(#239323)",
        "{\"msg\" => \"(#<int>)",
    ),
    (
        "int - date - invalid day",
        "2006-01-40",
        "<int>-<int>-<int>",
    ),
    (
        "int - date - invalid month",
        "2006-20-02",
        "<int>-<int>-<int>",
    ),
    (
        "int - date - invalid year",
        "10000-01-02",
        "<int>-<int>-<int>",
    ),
    ("int - date - missing day", "2006-01", "<int>-<int>"),
    ("int - quoted_str whitespace", "b = '1'", "b = '<int>'"),
    ("int - quoted_str whitespace", "b = \"1\"", "b = \"<int>\""),
    ("quoted_str - single", "b='1'", "b=<quoted_str>"),
    ("quoted_str - double", "b=\"1\"", "b=<quoted_str>"),
    (
        "quoted_str - complex",
        "b=\"0.0.0.0 1 a=True\"",
        "b=<quoted_str>",
    ),
    ("quoted_str - mismatch", "b='value\"", "b='value\""),
    ("quoted_str - mismatch", "b=\"value'", "b=\"value'"),
    ("bool", "a=false", "a=<bool>"),
    ("bool", "a=False", "a=<bool>"),
    ("bool", "a=true", "a=<bool>"),
    ("bool", "a=True", "a=<bool>"),
    ("bool - missing equal", "False", "False"),
    ("bool - missing equal", "true", "true"),
    ("bool - whitespace", "a = False", "a = False"),
    ("bool - whitespace", "a = true", "a = true"),
    ("None", "A quick brown fox", "A quick brown fox"),
];

#[test]
fn matches_sentrys_parameterization_corpus() {
    let mut failures = vec![];
    for (name, input, expected) in CASES {
        let got = normalize_message_for_grouping(input);
        if got != *expected {
            failures.push(format!(
                "{name}\n     in: {input:?}\n   want: {expected:?}\n    got: {got:?}"
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n\n{}",
        failures.len(),
        CASES.len(),
        failures.join("\n\n")
    );
}
