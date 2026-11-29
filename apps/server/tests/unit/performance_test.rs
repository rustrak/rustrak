//! The arithmetic behind the performance overview and the slow queries:
//! how a transaction's time is split by category, how raw statements merge
//! into shapes, and the figures of a window and the one before it.

use chrono::{Duration, TimeZone, Utc};
use rustrak::services::performance::{
    attribute, overview_of, query_id, Category, RawGroup, Shapes, SlowQuerySort, TransactionSample,
};

const DB: Category = Category::Database;
const HTTP: Category = Category::Http;
const CACHE: Category = Category::Cache;
const VIEW: Category = Category::View;

#[test]
fn ops_fall_into_their_category() {
    assert_eq!(Category::of("db"), Some(DB));
    assert_eq!(Category::of("db.sql.active_record"), Some(DB));
    assert_eq!(Category::of("http.client"), Some(HTTP));
    assert_eq!(Category::of("cache.get"), Some(CACHE));
    assert_eq!(
        Category::of("template.render_template.action_view"),
        Some(VIEW)
    );
    // Rails' whole controller action is the application's own time.
    assert_eq!(Category::of("view.process_action.action_controller"), None);
    assert_eq!(Category::of("http.server"), None);
    assert_eq!(Category::of("dbx"), None);
}

/// sentry-ruby puts a template and the queries it runs side by side under
/// the controller action: the queries' time is the database's, not the
/// template's, though no span says one runs inside the other.
#[test]
fn time_goes_to_what_ran_then_not_to_the_parent() {
    let time = attribute(
        100.0,
        &[
            (VIEW, 40.0, 90.0),
            (DB, 50.0, 60.0),
            (DB, 70.0, 75.0),
            (DB, 10.0, 20.0),
        ],
    );
    assert_eq!(time.database_ms, 25.0);
    assert_eq!(time.view_ms, 35.0);
    assert_eq!(time.other_ms, 40.0);
    assert_eq!(time.http_ms + time.cache_ms, 0.0);
}

#[test]
fn the_parts_add_up_to_the_duration() {
    let time = attribute(
        200.0,
        &[
            // Overlapping queries (a thread pool) count once.
            (DB, 0.0, 50.0),
            (DB, 25.0, 75.0),
            // A request inside a cache fetch is the request's.
            (CACHE, 100.0, 150.0),
            (HTTP, 110.0, 140.0),
            // Cut to the transaction.
            (VIEW, 180.0, 400.0),
        ],
    );
    assert_eq!(time.database_ms, 75.0);
    assert_eq!(time.http_ms, 30.0);
    assert_eq!(time.cache_ms, 20.0);
    assert_eq!(time.view_ms, 20.0);
    assert_eq!(time.other_ms, 55.0);
    let sum = time.database_ms + time.http_ms + time.cache_ms + time.view_ms + time.other_ms;
    assert_eq!(sum, 200.0);
}

#[test]
fn a_transaction_with_no_spans_is_all_its_own_time() {
    let time = attribute(42.0, &[]);
    assert_eq!(time.other_ms, 42.0);
    assert_eq!(time.database_ms, 0.0);
}

fn group(op: &str, calls: i64, total_ms: f64, max_ms: f64) -> RawGroup {
    RawGroup {
        op: op.to_string(),
        calls,
        total_ms,
        max_ms,
    }
}

/// The same statement with other values, stored inline or by reference,
/// is one shape; its share is of every database call, described or not.
#[test]
fn raw_statements_merge_into_their_shape() {
    let mut shapes = Shapes::default();
    let by_id = "SELECT * FROM posts WHERE id = ?";
    shapes.add(by_id, &group("db.sql.active_record", 3, 30.0, 20.0));
    shapes.add(by_id, &group("db.sql.active_record", 1, 50.0, 50.0));
    shapes.add(by_id, &group("db", 1, 5.0, 5.0));
    shapes.add("SELECT COUNT(*) FROM posts", &group("db", 10, 10.0, 2.0));
    shapes.add("", &group("db", 7, 7.0, 1.0));
    shapes.database_ms = 30.0 + 50.0 + 5.0 + 10.0 + 7.0 + 98.0;

    let ranked = shapes.ranked(SlowQuerySort::Impact, 60.0);
    assert_eq!(ranked.len(), 2);
    let first = &ranked[0];
    assert_eq!(first.query, by_id);
    assert_eq!(first.id, query_id(by_id));
    assert_eq!(first.calls, 5);
    assert_eq!(first.total_ms, 85.0);
    assert_eq!(first.mean_ms, 17.0);
    assert_eq!(first.max_ms, 50.0);
    assert_eq!(first.op, "db.sql.active_record");
    assert_eq!(first.impact, 85.0 / 200.0);
    assert_eq!(first.per_minute, 5.0 / 60.0);

    let by_calls = shapes.ranked(SlowQuerySort::Throughput, 60.0);
    assert_eq!(by_calls[0].query, "SELECT COUNT(*) FROM posts");
    let by_max = shapes.ranked(SlowQuerySort::Max, 60.0);
    assert_eq!(by_max[0].query, by_id);
}

#[test]
fn a_shape_id_is_short_and_stable() {
    let id = query_id("SELECT ?");
    assert_eq!(id.len(), 16);
    assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(id, query_id("SELECT ?"));
    assert_ne!(id, query_id("SELECT ? FROM t"));
}

#[test]
fn the_window_and_the_one_before_are_counted_apart() {
    let now = Utc.with_ymd_and_hms(2026, 11, 28, 12, 30, 0).unwrap();
    let at = |hours_ago: i64, duration_ms: f64, failed: bool| TransactionSample {
        at: now - Duration::hours(hours_ago),
        duration_ms,
        failed,
    };
    let samples = [
        at(1, 100.0, false),
        at(2, 300.0, true),
        at(3, 200.0, false),
        // A clock two hours ahead.
        at(-2, 200.0, false),
        // The day before.
        at(30, 1000.0, false),
    ];

    let overview = overview_of(&samples, now, 24, true);
    assert_eq!(overview.current.count, 4);
    assert_eq!(overview.current.failures, 1);
    assert_eq!(overview.current.p50_ms, 200.0);
    assert_eq!(overview.current.total_ms, 800.0);
    assert_eq!(overview.current.avg_ms, 200.0);
    assert_eq!(overview.current.per_minute, 4.0 / (24.0 * 60.0));
    let previous = overview.previous.expect("a day fits twice in 90");
    assert_eq!(previous.count, 1);
    assert_eq!(previous.p95_ms, 1000.0);

    // Hourly buckets over the day, the one an hour ago holding one call
    // and the current one the call from the clock ahead.
    assert_eq!(overview.points.len(), 25);
    assert_eq!(overview.points.iter().map(|p| p.count).sum::<i64>(), 4);
    assert_eq!(overview.points[24].count, 1);
    let failed: Vec<_> = overview.points.iter().filter(|p| p.failures > 0).collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].p50_ms, 300.0);
}

#[test]
fn an_empty_window_is_zeros_and_ninety_days_have_no_previous() {
    let now = Utc::now();
    let overview = overview_of(&[], now, 90 * 24, false);
    assert!(overview.previous.is_none());
    let current = overview.current;
    assert_eq!(current.count, 0);
    // Zero, not -0.0 or NaN: both read as a broken number in JSON.
    for value in [current.p50_ms, current.avg_ms, current.total_ms] {
        assert!(value == 0.0 && value.is_sign_positive(), "{value}");
    }
    assert!(overview.points.iter().all(|p| p.count == 0));
}
