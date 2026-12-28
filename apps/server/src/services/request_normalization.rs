//! An event's `request` put in the shape Relay gives it before it is
//! scrubbed or stored: the query string and fragment out of the URL, the
//! method in capitals, a body sent as text parsed as JSON or a form, and
//! the `Cookie` header read into `cookies`. Scrubbing then reaches each
//! parameter, field and cookie by its name.

use serde_json::{Map, Value, json};
use url::Url;

/// Normalizes `event["request"]`, when there is one.
pub fn normalize_request(event: &mut Value) {
    let Some(request) = event.get_mut("request").and_then(Value::as_object_mut) else {
        return;
    };
    if let Some(Value::String(method)) = request.get_mut("method") {
        method.make_ascii_uppercase();
    }
    // Sent as text, both are read into pairs, as Relay's schema reads them.
    if let Some(Value::String(query)) = request.get("query_string") {
        let pairs = query_pairs(query.strip_prefix('?').unwrap_or(query));
        request.insert("query_string".into(), pairs);
    }
    if let Some(Value::String(text)) = request.get("cookies")
        && let Some(cookies) = cookies(text)
    {
        request.insert("cookies".into(), cookies);
    }
    normalize_url(request);
    normalize_data(request);
    let removed = normalize_cookies(request);
    // Relay stores none of these empty (`skip_serialization = "empty"`).
    for key in ["query_string", "fragment", "cookies"] {
        let empty = match request.get(key) {
            Some(Value::String(text)) => text.is_empty(),
            Some(Value::Array(items)) => items.is_empty(),
            Some(Value::Object(map)) => map.is_empty(),
            _ => false,
        };
        if empty {
            request.remove(key);
        }
    }
    if let Some(removed) = removed {
        shift_header_meta(event, removed);
    }
}

/// The annotations of the headers after the one at `removed` moved down
/// one place with them, as Relay's travel with each value.
fn shift_header_meta(event: &mut Value, removed: usize) {
    let Some(Value::Object(meta)) = event.pointer_mut("/_meta/request/headers") else {
        return;
    };
    *meta = std::mem::take(meta)
        .into_iter()
        .filter_map(|(key, value)| match key.parse::<usize>() {
            Ok(index) if index == removed => None,
            Ok(index) if index > removed => Some(((index - 1).to_string(), value)),
            _ => Some((key, value)),
        })
        .collect();
}

fn normalize_url(request: &mut Map<String, Value>) {
    let Some(Value::String(url)) = request.get("url") else {
        return;
    };
    // The JavaScript SDK once marked a cut URL with an ellipsis.
    let mut url = url.clone();
    if url.ends_with('\u{2026}') {
        url.pop();
        url.push_str("...");
    }
    let (query, fragment) = match Url::parse(&url) {
        Ok(mut parsed) => {
            let query: Vec<Value> = parsed
                .query_pairs()
                .map(|(name, value)| json!([name, value]))
                .collect();
            let fragment = parsed.fragment().map(str::to_owned);
            parsed.set_query(None);
            parsed.set_fragment(None);
            url = parsed.into();
            (query, fragment)
        }
        // Not a URL, but its query string and fragment still come out.
        Err(_) => {
            let fragment = url.find('#').map(|at| {
                let fragment = url[at + 1..].to_owned();
                url.truncate(at);
                fragment
            });
            let query = url.find('?').map_or_else(Vec::new, |at| {
                let query = query_list(&url[at + 1..]);
                url.truncate(at);
                query
            });
            (query, fragment.filter(|fragment| !fragment.is_empty()))
        }
    };
    request.insert("url".into(), Value::String(url));
    // What the SDK set itself wins over what the URL held.
    if !query.is_empty() && is_unset(request, "query_string") {
        request.insert("query_string".into(), Value::Array(query));
    }
    if let Some(fragment) = fragment
        && is_unset(request, "fragment")
    {
        request.insert("fragment".into(), Value::String(fragment));
    }
}

fn is_unset(request: &Map<String, Value>, key: &str) -> bool {
    request.get(key).is_none_or(Value::is_null)
}

fn query_list(text: &str) -> Vec<Value> {
    url::form_urlencoded::parse(text.as_bytes())
        .map(|(name, value)| json!([name, value]))
        .collect()
}

fn query_pairs(text: &str) -> Value {
    Value::Array(query_list(text))
}

/// A body sent as text is parsed, as JSON or else as a form; its content
/// type is what it parsed as, or the `Content-Type` header's.
fn normalize_data(request: &mut Map<String, Value>) {
    let parsed = match request.get("data") {
        Some(Value::String(raw)) => serde_json::from_str::<Value>(raw)
            .ok()
            .map(|json| (json, "application/json"))
            .or_else(|| form(raw).map(|form| (form, "application/x-www-form-urlencoded"))),
        _ => None,
    };
    let content_type = match parsed {
        Some((data, content_type)) => {
            request.insert("data".into(), data);
            Some(content_type.to_owned())
        }
        None => header(request, "Content-Type")
            .map(|value| value.split(';').next().unwrap_or(value).to_owned()),
    };
    match content_type {
        Some(content_type) => {
            request.insert("inferred_content_type".into(), content_type.into());
        }
        // Never what an SDK sent: it is always derived.
        None => {
            request.remove("inferred_content_type");
        }
    }
}

/// A form body, told from other text as Relay tells it.
fn form(raw: &str) -> Option<Value> {
    if !raw.is_ascii() || raw.starts_with("<?xml") || raw.starts_with('{') || raw.starts_with('[') {
        return None;
    }
    let fields: Map<String, Value> = url::form_urlencoded::parse(raw.as_bytes())
        .map(|(name, value)| (name.into_owned(), Value::String(value.into_owned())))
        .collect();
    // "foo" reads as `foo=` and base64 padding as `dA==`: not forms.
    let valid = fields.len() > 1
        || fields
            .values()
            .next()
            .and_then(Value::as_str)
            .is_some_and(|value| !matches!(value, "" | "="));
    valid.then_some(Value::Object(fields))
}

/// The first `Cookie` header read into `cookies`, when they were not
/// sent, and taken out of the headers either way once there are cookies,
/// as Relay does. Where it was in a list of headers, if it was in one.
fn normalize_cookies(request: &mut Map<String, Value>) -> Option<usize> {
    if is_unset(request, "cookies") {
        let parsed = header(request, "Cookie").and_then(cookies)?;
        request.insert("cookies".into(), parsed);
    }
    remove_header(request, "Cookie")
}

/// `name=value; other=value` as pairs, or nothing if a part is not one.
fn cookies(text: &str) -> Option<Value> {
    text.split(';')
        .filter(|part| !part.trim().is_empty())
        .map(|part| {
            let (name, value) = part.split_once('=')?;
            let name = name.trim();
            (!name.is_empty()).then(|| json!([name, value.trim()]))
        })
        .collect::<Option<Vec<_>>>()
        .map(Value::Array)
}

/// The value of the header `name`, headers as pairs or as an object.
fn header<'a>(request: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    match request.get("headers")? {
        Value::Array(pairs) => pairs
            .iter()
            .find_map(|pair| match pair.as_array()?.as_slice() {
                [Value::String(key), Value::String(value)] if key.eq_ignore_ascii_case(name) => {
                    Some(value.as_str())
                }
                _ => None,
            }),
        Value::Object(headers) => headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .and_then(|(_, value)| value.as_str()),
        _ => None,
    }
}

/// Takes out the first header `name`; where it was, in a list of pairs.
fn remove_header(request: &mut Map<String, Value>, name: &str) -> Option<usize> {
    match request.get_mut("headers") {
        Some(Value::Array(pairs)) => {
            let at = pairs.iter().position(|pair| {
                pair.get(0)
                    .and_then(Value::as_str)
                    .is_some_and(|key| key.eq_ignore_ascii_case(name))
            })?;
            pairs.remove(at);
            Some(at)
        }
        Some(Value::Object(headers)) => {
            let key = headers
                .keys()
                .find(|key| key.eq_ignore_ascii_case(name))?
                .clone();
            headers.remove(&key);
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normalized(request: Value) -> Value {
        let mut event = json!({ "request": request });
        normalize_request(&mut event);
        event["request"].take()
    }

    #[test]
    fn the_url_s_query_and_fragment_go_to_their_fields() {
        let request = normalized(json!({ "url": "https://example.com/a?x=1&y=a+b#top" }));
        assert_eq!(request["url"], "https://example.com/a");
        assert_eq!(request["query_string"], json!([["x", "1"], ["y", "a b"]]));
        assert_eq!(request["fragment"], "top");
    }

    #[test]
    fn what_the_sdk_set_wins_over_the_url() {
        let request = normalized(json!({
            "url": "https://example.com/a?x=1#top",
            "query_string": "z=2",
            "fragment": "mine",
        }));
        assert_eq!(request["url"], "https://example.com/a");
        assert_eq!(request["query_string"], json!([["z", "2"]]));
        assert_eq!(request["fragment"], "mine");
    }

    #[test]
    fn a_text_that_is_not_a_url_still_loses_its_query_and_fragment() {
        let request = normalized(json!({ "url": "/checkout?step=2#pay" }));
        assert_eq!(request["url"], "/checkout");
        assert_eq!(request["query_string"], json!([["step", "2"]]));
        assert_eq!(request["fragment"], "pay");
    }

    #[test]
    fn a_cut_url_s_ellipsis_becomes_three_dots() {
        let request = normalized(json!({ "url": "/very/long\u{2026}" }));
        assert_eq!(request["url"], "/very/long...");
    }

    #[test]
    fn the_method_is_in_capitals() {
        assert_eq!(normalized(json!({ "method": "get" }))["method"], "GET");
    }

    #[test]
    fn a_body_of_json_text_is_parsed() {
        let request = normalized(json!({ "data": "{\"a\":1}" }));
        assert_eq!(request["data"], json!({ "a": 1 }));
        assert_eq!(request["inferred_content_type"], "application/json");
    }

    #[test]
    fn a_form_body_is_parsed_into_its_fields() {
        let request = normalized(json!({ "data": "card=4242&plan=pro+plus" }));
        assert_eq!(
            request["data"],
            json!({ "card": "4242", "plan": "pro plus" })
        );
        assert_eq!(
            request["inferred_content_type"],
            "application/x-www-form-urlencoded"
        );
    }

    #[test]
    fn text_that_only_looks_like_a_form_is_kept_as_text() {
        for text in [
            "hello",
            "dGU=",
            "dA==",
            "<?xml a=b&c=d",
            "{a=b&c=d",
            "caf\u{e9}=1&b=2",
        ] {
            let request = normalized(json!({ "data": text }));
            assert_eq!(request["data"], text);
            assert!(request.get("inferred_content_type").is_none(), "{text}");
        }
    }

    #[test]
    fn otherwise_the_content_type_header_names_the_body() {
        let request = normalized(json!({
            "data": { "a": 1 },
            "headers": [["content-type", "multipart/form-data; boundary=x"]],
            "inferred_content_type": "sent/by-sdk",
        }));
        assert_eq!(request["data"], json!({ "a": 1 }));
        assert_eq!(request["inferred_content_type"], "multipart/form-data");
        let request = normalized(json!({ "inferred_content_type": "sent/by-sdk" }));
        assert!(request.get("inferred_content_type").is_none());
    }

    #[test]
    fn the_cookie_header_is_read_into_cookies() {
        let request = normalized(json!({
            "headers": { "Cookie": "a=1; b = 2 ;", "Accept": "*/*" },
        }));
        assert_eq!(request["cookies"], json!([["a", "1"], ["b", "2"]]));
        assert_eq!(request["headers"], json!({ "Accept": "*/*" }));
    }

    #[test]
    fn cookies_sent_take_the_cookie_header_s_place() {
        let request = normalized(json!({
            "cookies": { "a": "1" },
            "headers": [["Cookie", "b=2"], ["Accept", "*/*"]],
        }));
        assert_eq!(request["cookies"], json!({ "a": "1" }));
        assert_eq!(request["headers"], json!([["Accept", "*/*"]]));
    }

    #[test]
    fn a_cookie_header_that_cannot_be_read_stays_a_header() {
        let request = normalized(json!({ "headers": [["Cookie", "a=1; broken"]] }));
        assert!(request.get("cookies").is_none());
        assert_eq!(request["headers"], json!([["Cookie", "a=1; broken"]]));
    }

    #[test]
    fn only_the_first_cookie_header_is_read_as_relay_reads_it() {
        let request = normalized(json!({
            "headers": [["Cookie", "a=1"], ["Cookie", "b=2"]],
        }));
        assert_eq!(request["cookies"], json!([["a", "1"]]));
        assert_eq!(request["headers"], json!([["Cookie", "b=2"]]));
    }

    #[test]
    fn the_annotations_of_later_headers_move_with_them() {
        let remark = json!({ "": { "rem": [["sdk", "x"]] } });
        let mut event = json!({
            "request": { "headers": [["Accept", "*/*"], ["Cookie", "a=1"], ["X-Test", null], ["Y", "z"]] },
            "_meta": { "request": { "headers": {
                "0": { "1": remark }, "1": { "1": remark }, "2": { "1": remark },
            } } },
        });
        normalize_request(&mut event);
        assert_eq!(
            event["_meta"]["request"]["headers"],
            json!({ "0": { "1": remark }, "1": { "1": remark } })
        );
    }

    #[test]
    fn cookies_sent_as_text_are_read_into_pairs() {
        let request = normalized(json!({ "cookies": "a=1; b=2" }));
        assert_eq!(request["cookies"], json!([["a", "1"], ["b", "2"]]));
    }

    #[test]
    fn empty_parts_are_left_out_as_relay_leaves_them() {
        let request = normalized(json!({
            "url": "/a?#",
            "query_string": "",
            "cookies": {},
            "fragment": "",
            "method": "GET",
        }));
        assert_eq!(request, json!({ "url": "/a", "method": "GET" }));
        let request = normalized(json!({ "cookies": "", "query_string": [] }));
        assert_eq!(request, json!({}));
    }

    #[test]
    fn an_event_without_a_request_is_left_alone() {
        let mut event = json!({ "message": "x" });
        normalize_request(&mut event);
        assert_eq!(event, json!({ "message": "x" }));
    }
}
