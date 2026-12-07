//! N+1 query detection over one transaction's spans
//! (`services::n_plus_one`): what is an N+1, and the near misses that are not.

use rustrak::config::NPlusOneConfig;
use rustrak::services::n_plus_one::{Problem, Trace, detect};
use serde_json::{Value, json};

const ROOT: &str = "a000000000000000";
const VIEW: &str = "b000000000000000";

/// Builds a transaction's spans one after the other, from `t = 0`.
struct Spans {
    spans: Vec<Value>,
    clock: f64,
    next_id: u32,
}

impl Spans {
    fn new() -> Self {
        Self {
            spans: Vec::new(),
            clock: 1_700_000_000.0,
            next_id: 0,
        }
    }

    /// A span of `ms` milliseconds under `parent`, starting where the last
    /// one ended. Returns its id.
    fn add(&mut self, parent: &str, op: &str, description: &str, ms: f64) -> String {
        self.add_with(parent, op, description, ms, json!({}))
    }

    fn add_with(
        &mut self,
        parent: &str,
        op: &str,
        description: &str,
        ms: f64,
        data: Value,
    ) -> String {
        self.next_id += 1;
        let id = format!("{:016x}", 0xc000_0000_u64 + u64::from(self.next_id));
        let start = self.clock;
        self.clock += ms / 1000.0;
        self.spans.push(json!({
            "span_id": id,
            "parent_span_id": parent,
            "op": op,
            "description": description,
            "start_timestamp": start,
            "timestamp": self.clock,
            "data": data,
        }));
        id
    }

    /// A query under the view.
    fn query(&mut self, sql: &str, ms: f64) -> String {
        self.add(VIEW, "db.sql.active_record", sql, ms)
    }

    /// A cache read of `ms` with `keys` as `cache.key`, and the query that
    /// served it: a sibling under the view starting inside the read, as
    /// sentry-ruby reports a read from a database-backed cache store.
    fn cache_read(&mut self, keys: Value, ms: f64, query_ms: f64) {
        let start = self.clock;
        self.add_with(
            VIEW,
            "cache.get",
            "ActiveSupport::Cache::Store",
            ms,
            json!({ "cache.key": keys, "cache.hit": true }),
        );
        let end = self.clock;
        self.clock = start + (ms - query_ms) / 1000.0;
        self.query(
            r#"SELECT "cache_entries"."key", "cache_entries"."value" FROM "cache_entries" WHERE "cache_entries"."key_hash" IN (42)"#,
            query_ms,
        );
        self.clock = end;
    }

    /// The view span, which every query runs under, first.
    fn with_view() -> Self {
        let mut spans = Self::new();
        spans.spans.push(json!({
            "span_id": VIEW,
            "parent_span_id": ROOT,
            "op": "view.process_action.action_controller",
            "description": "PostsController#index",
            "start_timestamp": spans.clock,
            "timestamp": spans.clock + 10.0,
        }));
        spans
    }

    fn trace(&self) -> Option<Trace> {
        self.trace_of("PostsController#index")
    }

    fn trace_of(&self, transaction: &str) -> Option<Trace> {
        let transaction = json!({
            "transaction": transaction,
            "contexts": { "trace": { "span_id": ROOT, "op": "http.server" } },
        });
        Trace::from_transaction(&transaction, &self.spans)
    }

    /// The fingerprint of the one N+1 found when the transaction is named
    /// `transaction`.
    fn fingerprint_in(&self, transaction: &str) -> String {
        let trace = self.trace_of(transaction).expect("two queries or more");
        let problems = detect(&trace, &NPlusOneConfig::default());
        assert_eq!(problems.len(), 1, "{problems:?}");
        problems[0].fingerprint.clone()
    }

    fn detect(&self) -> Vec<Problem> {
        self.detect_with(&NPlusOneConfig::default())
    }

    fn detect_with(&self, config: &NPlusOneConfig) -> Vec<Problem> {
        self.trace().map_or_else(Vec::new, |t| detect(&t, config))
    }
}

fn author(id: u32) -> String {
    format!(r#"SELECT "authors".* FROM "authors" WHERE "authors"."id" = {id} LIMIT 1"#)
}

const POSTS: &str = r#"SELECT "posts".* FROM "posts" WHERE "posts"."status" = 'published'"#;
const AUTHOR_SHAPE: &str = "SELECT * FROM authors WHERE id = %s LIMIT %s";

#[test]
fn the_same_query_run_once_per_record_is_an_n_plus_one() {
    let mut spans = Spans::with_view();
    let source = spans.query(POSTS, 4.0);
    let repeats: Vec<String> = (1..=6).map(|i| spans.query(&author(i), 12.0)).collect();

    let problems = spans.detect();

    assert_eq!(problems.len(), 1, "{problems:?}");
    let problem = &problems[0];
    assert_eq!(problem.query, AUTHOR_SHAPE);
    assert_eq!(problem.pattern, vec![AUTHOR_SHAPE.to_string()]);
    assert_eq!(problem.op, "db.sql.active_record");
    assert_eq!(problem.repeats, 6);
    assert!(
        (problem.duration_ms - 72.0).abs() < 0.01,
        "{}",
        problem.duration_ms
    );
    assert_eq!(problem.offender_span_ids, repeats);
    assert_eq!(problem.cause_span_ids, vec![source]);
    assert_eq!(problem.parent_span_id, VIEW);
    assert_eq!(
        problem.parent_span,
        "view.process_action.action_controller - PostsController#index"
    );
}

#[test]
fn too_few_repeats_are_not_an_n_plus_one() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    (1..=4).for_each(|i| {
        spans.query(&author(i), 30.0);
    });
    assert_eq!(spans.detect(), vec![]);
}

#[test]
fn repeats_that_take_too_little_time_are_not_an_n_plus_one() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    (1..=20).for_each(|i| {
        spans.query(&author(i), 2.0);
    });
    assert_eq!(spans.detect(), vec![], "40 ms is under the 50 ms default");

    let lower = NPlusOneConfig {
        min_duration_ms: 20.0,
        ..NPlusOneConfig::default()
    };
    assert_eq!(spans.detect_with(&lower).len(), 1);
}

#[test]
fn repeats_that_take_the_threshold_exactly_are_an_n_plus_one() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    (1..=5).for_each(|i| {
        spans.query(&author(i), 10.0);
    });
    assert_eq!(spans.detect().len(), 1);
}

#[test]
fn a_query_is_the_same_whatever_its_op() {
    // Sentry's span hash is of the description alone: the same query under
    // another op is not the query that came before a run of repeats.
    let mut spans = Spans::with_view();
    spans.add(VIEW, "db.sql.query", &author(0), 4.0);
    (1..=6).for_each(|i| {
        spans.query(&author(i), 12.0);
    });
    assert_eq!(spans.detect(), vec![]);

    let mut spans = Spans::with_view();
    spans.add(VIEW, "db.sql.query", POSTS, 4.0);
    (1..=6).for_each(|i| {
        spans.query(&author(i), 12.0);
    });
    assert_eq!(spans.detect().len(), 1, "another query, whatever its op");
}

#[test]
fn a_span_without_a_start_adds_no_time() {
    let mut spans = Spans::with_view();
    for id in 1..=3 {
        spans.query(&author(id), 2.0);
        spans.query(&ATTACHMENTS.replace("= 1", &format!("= {id}")), 2.0);
    }
    // 12 ms in all, one query of 2 ms short of the threshold without it.
    let config = NPlusOneConfig {
        min_duration_ms: 11.0,
        ..NPlusOneConfig::default()
    };
    assert_eq!(
        spans.detect_with(&config).len(),
        1,
        "12 ms of timed queries"
    );

    spans.spans[1]
        .as_object_mut()
        .unwrap()
        .remove("start_timestamp");
    assert_eq!(spans.detect_with(&config), vec![], "10 ms of timed queries");
}

#[test]
fn a_span_that_ends_before_it_starts_adds_no_time() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    (1..=6).for_each(|i| {
        spans.query(&author(i), 10.0);
    });
    let last = spans.spans.last_mut().unwrap();
    last["start_timestamp"] = json!(last["timestamp"].as_f64().unwrap() + 1.0);

    let problems = spans.detect();

    assert_eq!(problems.len(), 1, "50 ms of well timed repeats");
    assert!((problems[0].duration_ms - 50.0).abs() < 0.01);
}

#[test]
fn repeats_under_different_parents_are_not_one_n_plus_one() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    for i in 1..=6 {
        // Every other one runs straight under the transaction.
        let parent = if i % 2 == 0 { VIEW } else { ROOT };
        spans.add(parent, "db.sql.active_record", &author(i), 20.0);
    }
    assert_eq!(spans.detect(), vec![]);
}

#[test]
fn repeats_broken_up_by_other_queries_are_not_an_n_plus_one() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    for i in 1..=6 {
        spans.query(&author(i), 20.0);
        // A different query each time, so no loop repeats either.
        spans.query(&format!("SELECT * FROM t{i} WHERE id = 1"), 1.0);
    }
    assert_eq!(spans.detect(), vec![]);
}

#[test]
fn different_queries_in_a_row_are_not_an_n_plus_one() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    for table in ["a", "b", "c", "d", "e", "f"] {
        spans.query(&format!("SELECT * FROM {table} WHERE id = 1"), 20.0);
    }
    assert_eq!(spans.detect(), vec![]);
}

#[test]
fn repeats_need_a_different_query_before_them() {
    // Sentry's N+1 is a source query and the repeats it led to: the same
    // query over and over with nothing before it is not one.
    let mut spans = Spans::with_view();
    (1..=8).for_each(|i| {
        spans.query(&author(i), 20.0);
    });
    assert_eq!(spans.detect(), vec![]);

    spans.spans.insert(1, spans.spans[1].clone());
    spans.spans[1]["span_id"] = json!("d000000000000000");
    spans.spans[1]["description"] = json!(POSTS);
    assert_eq!(spans.detect().len(), 1);
}

#[test]
fn cached_queries_neither_count_nor_break_a_run() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    for i in 1..=5 {
        spans.query(&author(i), 15.0);
        spans.add_with(
            VIEW,
            "db.sql.active_record",
            &author(i),
            0.0,
            json!({ "cached": true }),
        );
    }
    let problems = spans.detect();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].repeats, 5);

    let mut cached = Spans::with_view();
    cached.query(POSTS, 4.0);
    for i in 1..=8 {
        let data = json!({ "cached": i > 3 });
        cached.add_with(VIEW, "db.sql.active_record", &author(i), 20.0, data);
    }
    assert_eq!(cached.detect(), vec![], "three real queries, five cached");
}

#[test]
fn a_truncated_query_is_not_reported() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    (1..=6).for_each(|i| {
        spans.query(
            &format!("SELECT * FROM authors WHERE id = {i} AND ..."),
            20.0,
        );
    });
    assert_eq!(spans.detect(), vec![]);
}

#[test]
fn redis_commands_are_not_queries() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    (1..=6).for_each(|i| {
        spans.add(VIEW, "db.redis", &format!("GET author:{i}"), 20.0);
    });
    assert_eq!(spans.detect(), vec![]);

    // Nor under a generic op, whichever attribute names the system.
    for data in [
        json!({"db.system.name": "redis"}),
        json!({"db.system": "Redis"}),
    ] {
        let mut spans = Spans::with_view();
        spans.query(POSTS, 4.0);
        (1..=6).for_each(|i| {
            spans.add_with(
                VIEW,
                "db.query",
                &format!("GET author:{i}"),
                20.0,
                data.clone(),
            );
        });
        assert_eq!(spans.detect(), vec![]);
    }
}

#[test]
fn reads_of_different_cache_entries_are_not_a_loop() {
    // A page reading three cache entries, one slow: the same op and the same
    // query three times, but three different reads.
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    spans.cache_read(json!(["production:author_directory"]), 106.0, 4.0);
    spans.cache_read(json!(["production:footer_articles"]), 5.0, 4.0);
    spans.cache_read(json!(["production:post_tag_counts"]), 5.0, 4.0);
    assert_eq!(spans.detect(), vec![]);

    // Nor many of them, by the plain N+1 pass.
    let mut many = Spans::with_view();
    many.query(POSTS, 4.0);
    for name in ["a", "b", "c", "d", "e", "f"] {
        many.cache_read(json!(format!("production:{name}_counts")), 12.0, 10.0);
    }
    assert_eq!(many.detect(), vec![]);
}

#[test]
fn a_cache_read_per_record_is_an_n_plus_one() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    for i in 1..=4 {
        let key =
            format!("production:views/posts/_post:5f1c0e2a9b/posts/{i}-2026112809300{i}000000");
        spans.cache_read(json!([key]), 20.0, 8.0);
    }
    let problems = spans.detect();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].repeats, 4);

    // Records keyed by UUID, the key given as a string.
    let mut uuids = Spans::with_view();
    uuids.query(POSTS, 4.0);
    for uuid in [
        "3f2a9c1e-ab12-4c3d-9e8f-0123456789ab",
        "deadbeef-cafe-face-bead-fedcbafedcba",
        "00000000-0000-4000-8000-000000000000",
    ] {
        uuids.cache_read(json!(format!("production:reports/{uuid}")), 20.0, 8.0);
    }
    assert_eq!(uuids.detect().len(), 1);
}

#[test]
fn a_multi_key_read_is_one_shape_whatever_the_record_count() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    for n in [2, 5, 3] {
        let keys: Vec<String> = (0..n)
            .map(|i| format!("production:author/{}", n * 10 + i))
            .collect();
        spans.cache_read(json!(keys), 20.0, 8.0);
    }
    assert_eq!(spans.detect().len(), 1);
}

#[test]
fn a_multi_key_read_of_two_kinds_of_entry_is_one_shape_too() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    for n in [1, 2, 3] {
        let keys: Vec<String> = (0..n)
            .flat_map(|i| {
                [
                    format!("author/{}", n * 10 + i),
                    format!("post/{}", n * 10 + i),
                ]
            })
            .collect();
        spans.cache_read(json!(keys), 20.0, 8.0);
    }
    assert_eq!(spans.detect().len(), 1);
}

#[test]
fn one_key_holding_a_comma_is_not_two_keys() {
    // One entry whose key reads as two, then the two entries themselves,
    // each served by the same query: different reads, not a loop.
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    for n in [1, 2, 3] {
        let keys = if n == 2 {
            json!([format!("author/{n}"), format!("post/{n}")])
        } else {
            json!(format!("author/{n}, post/{n}"))
        };
        spans.cache_read(keys, 20.0, 8.0);
    }
    assert_eq!(spans.detect(), vec![]);
}

#[test]
fn cache_reads_without_a_key_are_told_apart_by_their_op_alone() {
    // What Sentry does for every span that is not a query.
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    for _ in 0..3 {
        spans.cache_read(Value::Null, 20.0, 8.0);
    }
    assert_eq!(spans.detect().len(), 1);
}

const ATTACHMENTS: &str = r#"SELECT "active_storage_attachments".* FROM "active_storage_attachments" WHERE "active_storage_attachments"."record_id" = 1 AND "active_storage_attachments"."name" = 'image' LIMIT 1"#;

fn image_loop(spans: &mut Spans, records: u32, ms: f64) {
    for i in 0..records {
        spans.query(&ATTACHMENTS.replace("= 1", &format!("= {i}")), ms);
        spans.query(
            &format!(r#"SELECT "active_storage_blobs".* FROM "active_storage_blobs" WHERE "active_storage_blobs"."id" = {} LIMIT 1"#, 100 + i),
            ms,
        );
        spans.query(
            &format!(r#"SELECT "active_storage_variant_records".* FROM "active_storage_variant_records" WHERE "active_storage_variant_records"."blob_id" = {}"#, 100 + i),
            ms,
        );
    }
}

#[test]
fn a_loop_of_several_queries_is_an_n_plus_one() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    image_loop(&mut spans, 4, 6.0);

    let problems = spans.detect();

    assert_eq!(problems.len(), 1, "{problems:?}");
    let problem = &problems[0];
    assert_eq!(problem.repeats, 4);
    assert_eq!(problem.pattern.len(), 3);
    assert!(
        problem
            .query
            .starts_with("SELECT * FROM active_storage_attachments "),
        "named after its smallest shape: {}",
        problem.query
    );
    assert_eq!(problem.offender_span_ids.len(), 12);
    assert_eq!(problem.parent_span_id, VIEW);
    assert!((problem.duration_ms - 72.0).abs() < 0.01);
}

#[test]
fn a_loop_is_named_the_same_whichever_record_it_is_caught_at() {
    let mut aligned = Spans::with_view();
    aligned.query(POSTS, 4.0);
    image_loop(&mut aligned, 4, 6.0);

    // The same loop, entered at its second query.
    let mut shifted = Spans::with_view();
    shifted.query(POSTS, 4.0);
    shifted.query(
        r#"SELECT "active_storage_blobs".* FROM "active_storage_blobs" WHERE "active_storage_blobs"."id" = 7 LIMIT 1"#,
        6.0,
    );
    shifted.query(
        r#"SELECT "active_storage_variant_records".* FROM "active_storage_variant_records" WHERE "active_storage_variant_records"."blob_id" = 7"#,
        6.0,
    );
    image_loop(&mut shifted, 4, 6.0);

    let (a, b) = (aligned.detect(), shifted.detect());
    assert_eq!(a.len(), 1);
    assert_eq!(b.len(), 1);
    assert_eq!(a[0].query, b[0].query);
    assert_eq!(a[0].fingerprint, b[0].fingerprint);
}

#[test]
fn a_loop_run_too_few_times_is_not_an_n_plus_one() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    image_loop(&mut spans, 2, 20.0);
    assert_eq!(spans.detect(), vec![]);
}

#[test]
fn a_loop_right_after_a_run_that_did_not_repeat_is_reported() {
    // A, B, X, A, B, A, B, A, B: the first A after X looks like A, B, X
    // coming round again, until the second A.
    let mut spans = Spans::with_view();
    let pair = |spans: &mut Spans, id: u32| {
        spans.query(&author(id), 10.0);
        spans.query(&ATTACHMENTS.replace("= 1", &format!("= {id}")), 10.0);
    };
    pair(&mut spans, 1);
    spans.add(VIEW, "http.client", "GET https://example.com/rates", 10.0);
    (2..=4).for_each(|id| pair(&mut spans, id));

    let problems = spans.detect();

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].repeats, 3);
    assert_eq!(problems[0].pattern.len(), 2);
    assert!((problems[0].duration_ms - 60.0).abs() < 0.01);
}

#[test]
fn a_loop_followed_again_after_a_break_counts_each_span_once() {
    // (A, B) three times, a stray B, then (A, B, B) three times.
    let mut spans = Spans::with_view();
    let a = |spans: &mut Spans, id: u32| spans.query(&author(id), 10.0);
    let b = |spans: &mut Spans, id: u32| {
        spans.query(&ATTACHMENTS.replace("= 1", &format!("= {id}")), 10.0)
    };
    for id in 1..=3 {
        a(&mut spans, id);
        b(&mut spans, id);
    }
    b(&mut spans, 4);
    for id in 5..=7 {
        a(&mut spans, id);
        b(&mut spans, id);
        b(&mut spans, id);
    }

    let problems = spans.detect();

    assert_eq!(problems.len(), 1, "{problems:?}");
    let offenders = &problems[0].offender_span_ids;
    let unique: std::collections::HashSet<&String> = offenders.iter().collect();
    assert_eq!(unique.len(), offenders.len());
    assert_eq!(problems[0].repeats, 6);
    assert!((problems[0].duration_ms - 150.0).abs() < 0.01);
}

#[test]
fn a_loop_entered_one_level_down_is_reported_under_the_shared_parent() {
    let mut spans = Spans::with_view();
    let partial = spans.add(VIEW, "template.render_partial", "posts/_post.html.erb", 0.0);
    for (id, parent) in [(1, partial.as_str()), (2, VIEW), (3, VIEW)] {
        spans.add(parent, "db.sql.active_record", &author(id), 10.0);
        spans.add(
            parent,
            "db.sql.active_record",
            &ATTACHMENTS.replace("= 1", &format!("= {id}")),
            10.0,
        );
    }

    let problems = spans.detect();

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].parent_span_id, VIEW);
}

#[test]
fn a_loop_straight_under_the_transaction_is_reported() {
    // A background job has no view span: its queries are the root's
    // children, which Sentry's cycle pass never reports.
    let mut spans = Spans::new();
    for author in 0..40 {
        spans.add(
            ROOT,
            "db.sql.active_record",
            &format!(
                r#"SELECT 1 AS one FROM "posts" WHERE "posts"."author_id" = {author} LIMIT 1"#
            ),
            2.5,
        );
        spans.add(
            ROOT,
            "db.sql.active_record",
            &format!(r#"SELECT COUNT(*) FROM "posts" WHERE "posts"."author_id" = {author}"#),
            2.5,
        );
    }
    let problems = spans.detect();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].parent_span_id, ROOT);
    assert_eq!(
        problems[0].parent_span,
        "http.server - PostsController#index"
    );
    assert_eq!(problems[0].repeats, 40);
}

#[test]
fn a_loop_that_skips_a_query_now_and_then_is_counted_in_records() {
    // A feed job: an `exists?` per author, and a `count` only for the
    // authors that have posts, so the two-query loop breaks now and then.
    let mut spans = Spans::new();
    for author in 0..60 {
        spans.add(
            ROOT,
            "db.sql.active_record",
            &format!(
                r#"SELECT 1 AS one FROM "posts" WHERE "posts"."author_id" = {author} LIMIT 1"#
            ),
            6.0,
        );
        if author % 9 != 4 {
            spans.add(
                ROOT,
                "db.sql.active_record",
                &format!(r#"SELECT COUNT(*) FROM "posts" WHERE "posts"."author_id" = {author}"#),
                6.0,
            );
        }
    }
    let problems = spans.detect();
    assert_eq!(problems.len(), 1, "{problems:?}");
    let problem = &problems[0];
    assert_eq!(problem.pattern.len(), 2, "{:?}", problem.pattern);
    assert_eq!(problem.repeats * 2, problem.offender_span_ids.len());
    assert!(problem.repeats >= 30, "{}", problem.repeats);
    let unique: std::collections::HashSet<&String> = problem.offender_span_ids.iter().collect();
    assert_eq!(unique.len(), problem.offender_span_ids.len());
}

#[test]
fn one_query_repeated_in_two_places_is_one_problem() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    (1..=6).for_each(|i| {
        spans.query(&author(i), 12.0);
    });
    spans.add(VIEW, "template.render", "posts/index.html.erb", 5.0);
    spans.query(POSTS, 4.0);
    (7..=12).for_each(|i| {
        spans.query(&author(i), 12.0);
    });

    let problems = spans.detect();

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].repeats, 12);
    assert_eq!(problems[0].offender_span_ids.len(), 12);
    assert!((problems[0].duration_ms - 144.0).abs() < 0.01);
}

/// A view rendering each post's partial, which loads the post's author
/// then the author's comments one by one.
fn partial_n_plus_one(partial: &str, source: &str) -> Spans {
    let mut spans = Spans::with_view();
    let partial = spans.add(VIEW, "template.render_partial", partial, 0.0);
    spans.add(&partial, "db.sql.active_record", source, 4.0);
    (1..=6).for_each(|i| {
        spans.add(&partial, "db.sql.active_record", &author(i), 12.0);
    });
    spans
}

#[test]
fn an_n_plus_one_is_grouped_by_its_parent_and_queries_whatever_the_transaction() {
    let found = partial_n_plus_one("posts/_post.html.erb", POSTS);
    let fingerprint = found.fingerprint_in("PostsController#index");

    assert_eq!(fingerprint, found.fingerprint_in("AuthorsController#show"));
    // Another parent, or another query before the repeats, is another N+1.
    let other_parent = partial_n_plus_one("feed/_entry.html.erb", POSTS);
    assert_ne!(
        fingerprint,
        other_parent.fingerprint_in("PostsController#index")
    );
    let other_source = partial_n_plus_one(
        "posts/_post.html.erb",
        r#"SELECT "posts".* FROM "posts" WHERE "posts"."author_id" = 3"#,
    );
    assert_ne!(
        fingerprint,
        other_source.fingerprint_in("PostsController#index")
    );
}

#[test]
fn queries_straight_under_the_transaction_group_by_its_name() {
    // Sentry hashes the transaction's own span by its name.
    let mut spans = Spans::new();
    spans.add(ROOT, "db.sql.active_record", POSTS, 4.0);
    (1..=6).for_each(|i| {
        spans.add(ROOT, "db.sql.active_record", &author(i), 12.0);
    });

    assert_ne!(
        spans.fingerprint_in("FeedJob"),
        spans.fingerprint_in("DigestJob")
    );
}

#[test]
fn a_query_repeated_in_several_places_is_described_by_its_slowest_run() {
    let mut spans = Spans::with_view();
    let mut partials = Vec::new();
    for ms in [12.0, 14.0, 20.0] {
        let partial = spans.add(VIEW, "template.render_partial", "posts/_post.html.erb", 0.0);
        spans.add(&partial, "db.sql.active_record", POSTS, 4.0);
        (1..=5).for_each(|i| {
            spans.add(&partial, "db.sql.active_record", &author(i), ms);
        });
        partials.push(partial);
    }

    let problems = spans.detect();

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].parent_span_id, partials[2]);
    assert!((problems[0].duration_ms - 230.0).abs() < 0.01);
}

#[test]
fn of_two_spans_with_one_id_the_first_is_the_parent() {
    let mut spans = partial_n_plus_one("posts/_post.html.erb", POSTS);
    let mut twin = spans.spans[1].clone();
    twin["description"] = json!("feed/_entry.html.erb");
    spans.spans.push(twin);

    let problems = spans.detect();

    assert_eq!(
        problems[0].parent_span,
        "template.render_partial - posts/_post.html.erb"
    );
}

#[test]
fn of_two_spans_with_one_id_the_first_gives_the_ancestry() {
    // Each record renders a partial, whose first span has no parent: the
    // walk puts them at the top, so the loop shares no span. A twin of each
    // under the view must not lend them one.
    let mut spans = Spans::with_view();
    let mut twins = Vec::new();
    for id in 1..=3 {
        let partial = spans.add(VIEW, "template.render_partial", "posts/_post.html.erb", 0.0);
        let first = spans.spans.last_mut().unwrap();
        twins.push(first.clone());
        first.as_object_mut().unwrap().remove("parent_span_id");
        spans.add(&partial, "db.sql.active_record", &author(id), 10.0);
        spans.add(
            &partial,
            "db.sql.active_record",
            &ATTACHMENTS.replace("= 1", &format!("= {id}")),
            10.0,
        );
    }
    spans.spans.extend(twins);

    assert_eq!(spans.detect(), vec![]);
}

#[test]
fn one_query_repeated_under_two_parents_is_two_problems() {
    let mut spans = Spans::with_view();
    for partial in ["posts/_post.html.erb", "feed/_entry.html.erb"] {
        let partial = spans.add(VIEW, "template.render_partial", partial, 0.0);
        spans.add(&partial, "db.sql.active_record", POSTS, 4.0);
        (1..=6).for_each(|i| {
            spans.add(&partial, "db.sql.active_record", &author(i), 12.0);
        });
    }

    let problems = spans.detect();

    assert_eq!(problems.len(), 2, "{problems:?}");
    assert_eq!(problems[0].query, problems[1].query);
    assert_ne!(problems[0].fingerprint, problems[1].fingerprint);
}

#[test]
fn a_query_is_shaped_as_the_queries_tab_shapes_it() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    (1..=6).for_each(|i| {
        // MySQL reads a double quote as a string.
        spans.add_with(
            VIEW,
            "db.sql.query",
            &format!(r#"SELECT * FROM authors WHERE name = "author {i}""#),
            12.0,
            json!({ "db.system": "mysql" }),
        );
    });

    let problems = spans.detect();

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].query, "SELECT * FROM authors WHERE name = %s");
}

#[test]
fn commands_of_a_store_that_is_not_sql_are_compared_as_sent() {
    let find = r#"{"find":"authors","filter":{"_id":"?"}}"#;
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    (1..=6).for_each(|_| {
        spans.add_with(VIEW, "db", find, 12.0, json!({ "db.system": "mongodb" }));
    });

    let problems = spans.detect();

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].query, find);
}

/// Three posts, each loading its author then the author's comments one
/// by one: `[R, Q x 5]` three times, a plain N+1 inside a loop.
fn loop_around_an_n_plus_one(record: &str, repeated: impl Fn(u32) -> String) -> Spans {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    for post in 0..3 {
        spans.query(&record.replace("= 1", &format!("= {post}")), 4.0);
        (1..=5).for_each(|i| {
            spans.query(&repeated(post * 10 + i), 12.0);
        });
    }
    spans
}

fn assert_counted_once(problems: &[Problem]) {
    assert_eq!(problems.len(), 1, "{problems:?}");
    let problem = &problems[0];
    assert_eq!(problem.repeats, 15);
    assert!(
        (problem.duration_ms - 180.0).abs() < 0.01,
        "{}",
        problem.duration_ms
    );
    let unique: std::collections::HashSet<&String> = problem.offender_span_ids.iter().collect();
    assert_eq!(problem.offender_span_ids.len(), 15);
    assert_eq!(unique.len(), 15);
}

#[test]
fn an_n_plus_one_inside_a_loop_is_counted_once() {
    // The repeated query sorts before the record's: the loop the second
    // pass sees is named after it.
    let comments = |id: u32| {
        format!(r#"SELECT "comments".* FROM "comments" WHERE "comments"."id" = {id} LIMIT 1"#)
    };
    let posts = r#"SELECT "posts".* FROM "posts" WHERE "posts"."id" = 1 LIMIT 1"#;
    let problems = loop_around_an_n_plus_one(posts, comments).detect();
    assert_counted_once(&problems);
    assert!(problems[0].query.starts_with("SELECT * FROM comments "));

    // The other way round, the loop would be named after the record.
    let users =
        |id: u32| format!(r#"SELECT "users".* FROM "users" WHERE "users"."id" = {id} LIMIT 1"#);
    let problems = loop_around_an_n_plus_one(posts, users).detect();
    assert_counted_once(&problems);
    assert!(problems[0].query.starts_with("SELECT * FROM users "));
}

#[test]
fn spans_are_walked_by_start_time_whatever_order_they_arrive_in() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    (1..=6).for_each(|i| {
        spans.query(&author(i), 12.0);
    });
    // As an SDK that records spans when they finish might send them.
    spans.spans[1..].reverse();
    assert_eq!(spans.detect().len(), 1);
}

#[test]
fn a_transaction_with_fewer_than_two_queries_is_not_looked_at() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    assert!(spans.trace().is_none());
}

#[test]
fn timestamps_may_be_rfc_3339_strings() {
    let mut spans = Spans::with_view();
    spans.query(POSTS, 4.0);
    (1..=6).for_each(|i| {
        spans.query(&author(i), 12.0);
    });
    for span in &mut spans.spans {
        for key in ["start_timestamp", "timestamp"] {
            let epoch = span[key].as_f64().unwrap();
            let micros = (epoch * 1_000_000.0).round() as i64;
            span[key] = json!(
                chrono::DateTime::from_timestamp_micros(micros)
                    .unwrap()
                    .to_rfc3339()
            );
        }
    }
    let problems = spans.detect();
    assert_eq!(problems.len(), 1);
    assert!((problems[0].duration_ms - 72.0).abs() < 0.01);
}

#[test]
fn a_thousand_span_job_is_one_n_plus_one() {
    // A feed job: an `exists?` and a `count` per author, 500 authors.
    let mut spans = Spans::new();
    for author in 0..500 {
        spans.add(
            ROOT,
            "db.sql.active_record",
            &format!(r#"SELECT 1 AS one FROM "posts" WHERE "posts"."author_id" = {author} AND "posts"."status" = 'published' LIMIT 1"#),
            2.5,
        );
        spans.add(
            ROOT,
            "db.sql.active_record",
            &format!(r#"SELECT COUNT(*) FROM "posts" WHERE "posts"."author_id" = {author} AND "posts"."status" = 'published'"#),
            2.5,
        );
    }
    let trace = spans.trace().unwrap();
    assert_eq!(trace.spans.len(), 1000);

    let problems = detect(&trace, &NPlusOneConfig::default());

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].repeats, 500);
    assert_eq!(problems[0].offender_span_ids.len(), 1000);
}
