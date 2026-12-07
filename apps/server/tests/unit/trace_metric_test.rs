//! Unit tests for the Sentry trace metric item-container model.
//!
//! Metrics arrive batched in an item container: `{"items":[TraceMetric, ...]}`.
//! Validation and normalization mirror Relay's `TraceMetricsProcessor`
//! (relay-server/src/processing/trace_metrics/).

use rustrak::models::trace_metric::{MetricType, TraceMetricContainer};

const TRACE: &str = "5b8efff798038103d269b633813fc60c";

fn container(items: &[String]) -> Vec<u8> {
    format!(r#"{{"items":[{}]}}"#, items.join(",")).into_bytes()
}

fn metric(fields: &str) -> String {
    format!(r#"{{"timestamp":1544719860.0,"trace_id":"{TRACE}",{fields}}}"#)
}

#[test]
fn parses_every_metric_type_with_its_fields() {
    let body = container(&[
        metric(
            r#""name":"jobs.processed","type":"counter","value":1,"span_id":"b0e6f15b45c36b12","attributes":{"queue":{"value":"emails","type":"string"}}"#,
        ),
        metric(r#""name":"queue.depth","type":"gauge","value":42"#),
        metric(
            r#""name":"api.response_time","type":"distribution","value":125.5,"unit":"millisecond""#,
        ),
    ]);

    let metrics = TraceMetricContainer::parse(&body).unwrap();

    assert_eq!(metrics.len(), 3);
    let counter = &metrics[0];
    assert_eq!(counter.name, "jobs.processed");
    assert_eq!(counter.metric_type, MetricType::Counter);
    assert_eq!(counter.value, 1.0);
    assert_eq!(counter.trace_id, TRACE);
    assert_eq!(counter.span_id.as_deref(), Some("b0e6f15b45c36b12"));
    assert_eq!(counter.timestamp.timestamp(), 1544719860);
    assert_eq!(counter.attributes["queue"]["value"], "emails");
    assert_eq!(metrics[1].metric_type, MetricType::Gauge);
    assert_eq!(metrics[1].value, 42.0);
    assert_eq!(metrics[2].metric_type, MetricType::Distribution);
    assert_eq!(metrics[2].unit.as_deref(), Some("millisecond"));
}

#[test]
fn drops_invalid_metrics_alone() {
    let body = container(&[
        metric(r#""name":"ok","type":"counter","value":1"#),
        // Relay: an unknown or missing type is `InvalidTraceMetric`.
        metric(r#""name":"a","type":"set","value":1"#),
        metric(r#""name":"b","value":1"#),
        // Relay's store only takes a numeric value.
        metric(r#""name":"c","type":"counter","value":"1""#),
        metric(r#""name":"d","type":"counter","value":true"#),
        metric(r#""name":"e","type":"counter""#),
        // An empty or blank name is `InvalidMetricName`.
        metric(r#""name":"","type":"counter","value":1"#),
        metric(r#""name":"   ","type":"counter","value":1"#),
        metric(r#""type":"counter","value":1"#),
        // trace_id and timestamp are required.
        r#"{"timestamp":1544719860.0,"trace_id":"","name":"f","type":"counter","value":1}"#
            .to_string(),
        r#"{"timestamp":1544719860.0,"name":"g","type":"counter","value":1}"#.to_string(),
        format!(r#"{{"trace_id":"{TRACE}","name":"h","type":"counter","value":1}}"#),
        r#""not an object""#.to_string(),
    ]);

    let metrics = TraceMetricContainer::parse(&body).unwrap();

    let names: Vec<&str> = metrics.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["ok"]);
}

#[test]
fn normalizes_names_as_relay_does() {
    // relay-event-normalization/src/eap/trace_metric.rs tests.
    let cases = [
        ("foo.bar123", "foo.bar123"),
        ("foo bar", "foo_bar"),
        ("foo!@#bar", "foo_bar"),
        ("   foo.bar    ", "_foo.bar_"),
        ("unicøøde", "unic_de"),
        ("foo-bar", "foo_bar"),
        // `_` is allowed, so only the run after it is replaced.
        ("a_ b", "a__b"),
    ];
    let body = container(
        &cases
            .iter()
            .map(|(name, _)| metric(&format!(r#""name":"{name}","type":"counter","value":1"#)))
            .collect::<Vec<_>>(),
    );

    let metrics = TraceMetricContainer::parse(&body).unwrap();

    let names: Vec<&str> = metrics.iter().map(|m| m.name.as_str()).collect();
    let expected: Vec<&str> = cases.iter().map(|(_, normalized)| *normalized).collect();
    assert_eq!(names, expected);
}

#[test]
fn keeps_known_units_only_in_their_canonical_name() {
    // relay-base-schema MetricUnit: aliases parse to the canonical unit, and
    // Relay's processing mode strips custom units.
    let cases = [
        (r#","unit":"ms""#, Some("millisecond")),
        (r#","unit":"s""#, Some("second")),
        (r#","unit":"ns""#, Some("nanosecond")),
        (r#","unit":"byte""#, Some("byte")),
        (r#","unit":"percent""#, Some("percent")),
        (r#","unit":"usd""#, None),
        (r#","unit":"none""#, None),
        (r#","unit":"""#, None),
        (r#","unit":5"#, None),
        ("", None),
    ];
    let body = container(
        &cases
            .iter()
            .map(|(unit, _)| metric(&format!(r#""name":"m","type":"gauge","value":1{unit}"#)))
            .collect::<Vec<_>>(),
    );

    let metrics = TraceMetricContainer::parse(&body).unwrap();

    let units: Vec<Option<&str>> = metrics.iter().map(|m| m.unit.as_deref()).collect();
    let expected: Vec<Option<&str>> = cases.iter().map(|(_, unit)| *unit).collect();
    assert_eq!(units, expected);
}

#[test]
fn non_object_attributes_become_an_empty_map() {
    let body = container(&[metric(
        r#""name":"m","type":"gauge","value":1,"attributes":[1,2]"#,
    )]);

    let metrics = TraceMetricContainer::parse(&body).unwrap();

    assert_eq!(metrics[0].attributes, serde_json::json!({}));
}

#[test]
fn rejects_a_malformed_container() {
    assert!(TraceMetricContainer::parse(b"not json").is_err());
    assert!(TraceMetricContainer::parse(br#"{"items":{}}"#).is_err());
}

#[test]
fn trace_and_span_ids_are_read_as_relay_reads_them() {
    let body = container(&[
        // A UUID in any form is the same trace, stored as 32 lowercase hex.
        r#"{"timestamp":1544719860.0,"trace_id":"5B8EFFF7-9803-8103-D269-B633813FC60C","span_id":"B0E6F15B45C36B12","name":"a","type":"counter","value":1}"#.to_string(),
        // Not a trace id: the metric is dropped.
        r#"{"timestamp":1544719860.0,"trace_id":"not-a-trace","name":"b","type":"counter","value":1}"#.to_string(),
        // The nil trace becomes a random one; a zero or short span id is none.
        r#"{"timestamp":1544719860.0,"trace_id":"00000000000000000000000000000000","span_id":"0000000000000000","name":"c","type":"counter","value":1}"#.to_string(),
        metric(r#""span_id":"b0e6","name":"d","type":"counter","value":1"#),
        // `from_str_radix` takes a sign; Relay's hex digits do not.
        metric(r#""span_id":"+000000000000001","name":"e","type":"counter","value":1"#),
    ]);

    let metrics = TraceMetricContainer::parse(&body).unwrap();

    let names: Vec<_> = metrics.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["a", "c", "d", "e"]);
    assert_eq!(metrics[0].trace_id, TRACE);
    assert_eq!(metrics[0].span_id.as_deref(), Some("b0e6f15b45c36b12"));
    assert_eq!(metrics[1].trace_id.len(), 32);
    assert_ne!(metrics[1].trace_id, "00000000000000000000000000000000");
    assert_eq!(metrics[1].span_id, None);
    assert_eq!(metrics[2].span_id, None);
    assert_eq!(metrics[3].span_id, None);
}

#[test]
fn an_attribute_whose_value_is_not_its_type_is_removed() {
    let body = container(&[metric(
        r#""name":"a","type":"counter","value":1,"attributes":{
            "ok":{"type":"string","value":"x"},
            "count":{"type":"integer","value":3},
            "ratio":{"type":"double","value":3},
            "flag":{"type":"boolean","value":true},
            "tags":{"type":"array","value":["a","b"]},
            "nums":{"type":"array","value":[1,2.5]},
            "mixed":{"type":"array","value":["a",1]},
            "nested":{"type":"array","value":[["a"]]},
            "lies":{"type":"integer","value":"3"},
            "fraction":{"type":"integer","value":1.5},
            "untyped":{"value":"x"},
            "unknown":{"type":"date","value":"x"},
            "empty":{"type":"string"}
        }"#,
    )]);

    let metrics = TraceMetricContainer::parse(&body).unwrap();

    let mut kept: Vec<_> = metrics[0]
        .attributes
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    kept.sort();
    assert_eq!(kept, ["count", "flag", "nums", "ok", "ratio", "tags"]);
}

mod arrival {
    use super::*;
    use chrono::{DateTime, Duration};
    use rustrak::models::trace_metric::Arrival;

    fn at(arrival: &Arrival, offset: Duration, fields: &str) -> Vec<u8> {
        let ts = (arrival.received_at + offset).timestamp() as f64;
        format!(
            r#"{{"items":[{{"timestamp":{ts},"trace_id":"{TRACE}","name":"m","type":"counter","value":1{fields}}}]}}"#
        )
        .into_bytes()
    }

    fn arrival(sent_at: Option<Duration>, client_ip: Option<&str>) -> Arrival {
        let received_at = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        Arrival {
            received_at,
            sent_at: sent_at.map(|d| received_at + d),
            client_ip: client_ip.map(str::to_owned),
        }
    }

    fn one(
        body: &[u8],
        arrival: &Arrival,
    ) -> Option<rustrak::models::trace_metric::TraceMetricItem> {
        let mut metrics = TraceMetricContainer::parse_arrived(body, arrival).unwrap();
        assert!(metrics.len() <= 1);
        metrics.pop()
    }

    #[test]
    fn a_device_clock_off_by_an_hour_or_more_is_corrected() {
        // Sent "two hours ago" by its own clock: every timestamp moves by two.
        let a = arrival(Some(-Duration::hours(2)), None);
        let m = one(&at(&a, -Duration::hours(2) - Duration::minutes(5), ""), &a).unwrap();
        assert_eq!(m.timestamp, a.received_at - Duration::minutes(5));

        // Under Relay's 55 minutes, nothing moves.
        let a = arrival(Some(-Duration::minutes(30)), None);
        let m = one(&at(&a, -Duration::minutes(35), ""), &a).unwrap();
        assert_eq!(m.timestamp, a.received_at - Duration::minutes(35));
    }

    #[test]
    fn a_timestamp_far_in_the_future_moves_to_its_arrival() {
        let a = arrival(None, None);
        let m = one(&at(&a, Duration::days(1), ""), &a).unwrap();
        assert_eq!(m.timestamp, a.received_at);
        // Ahead by less than Relay's 55 minutes of drift: kept as sent.
        let m = one(&at(&a, Duration::minutes(30), ""), &a).unwrap();
        assert_eq!(m.timestamp, a.received_at + Duration::minutes(30));
    }

    #[test]
    fn a_timestamp_older_than_any_window_is_dropped() {
        let a = arrival(None, None);
        assert!(one(&at(&a, -Duration::days(91), ""), &a).is_none());
        assert!(one(&at(&a, -Duration::days(89), ""), &a).is_some());
    }

    #[test]
    fn auto_addresses_become_the_client_ip() {
        let auto = r#","attributes":{"client.address":{"type":"string","value":"{{auto}}"},"user.ip_address":{"type":"string","value":"{{auto}}"}}"#;
        let a = arrival(None, Some("203.0.113.7:5123"));
        let m = one(&at(&a, Duration::zero(), auto), &a).unwrap();
        assert_eq!(m.attributes["client.address"]["value"], "203.0.113.7");
        assert_eq!(m.attributes["user.ip_address"]["value"], "203.0.113.7");

        // No client ip known: the placeholders go.
        let a = arrival(None, None);
        let m = one(&at(&a, Duration::zero(), auto), &a).unwrap();
        assert!(m.attributes.get("client.address").is_none());
        assert!(m.attributes.get("user.ip_address").is_none());
    }

    #[test]
    fn version_two_infers_the_client_ip_when_asked_to() {
        let a = arrival(None, Some("203.0.113.7"));
        let item = format!(
            r#"{{"timestamp":{},"trace_id":"{TRACE}","name":"m","type":"counter","value":1}}"#,
            a.received_at.timestamp()
        );
        let asked =
            format!(r#"{{"version":2,"ingest_settings":{{"infer_ip":"auto"}},"items":[{item}]}}"#);
        let m = one(asked.as_bytes(), &a).unwrap();
        assert_eq!(m.attributes["client.address"]["value"], "203.0.113.7");

        for not_asked in [
            format!(r#"{{"items":[{item}]}}"#),
            format!(r#"{{"version":2,"ingest_settings":{{"infer_ip":"never"}},"items":[{item}]}}"#),
            format!(r#"{{"version":1,"ingest_settings":{{"infer_ip":"auto"}},"items":[{item}]}}"#),
        ] {
            let m = one(not_asked.as_bytes(), &a).unwrap();
            assert!(m.attributes.get("client.address").is_none(), "{not_asked}");
        }
    }
}
