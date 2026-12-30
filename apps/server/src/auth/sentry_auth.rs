use std::collections::HashMap;

/// Parses the X-Sentry-Auth header value
/// Format: "Sentry sentry_key=xxx, sentry_version=7, sentry_client=..."
pub fn parse_sentry_auth_header(header_value: &str) -> HashMap<String, String> {
    // In any case, as Relay reads it: OpenTelemetry exporters are commonly set
    // up with `sentry`.
    let Some((scheme, pairs)) = header_value.split_once(' ') else {
        return HashMap::new();
    };
    if !scheme.eq_ignore_ascii_case("sentry") {
        return HashMap::new();
    }

    pairs
        .split(',')
        .filter_map(|pair| {
            let pair = pair.trim();
            let mut parts = pair.splitn(2, '=');
            let key = parts.next()?.trim().to_string();
            let value = parts.next()?.trim().to_string();
            Some((key, value))
        })
        .collect()
}
