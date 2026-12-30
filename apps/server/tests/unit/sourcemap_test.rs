use crate::common::fixtures::shop_event;
use crate::common::{BuildFiles, shop_files};
use async_trait::async_trait;
use bytes::Bytes;
use rustrak::error::AppResult;
use rustrak::services::sourcemap::{
    SourceMapEntry, SourceMapProvider, normalize_sentry_position, rewrite_frames,
};
use rustrak::services::{calculate_grouping_key, calculate_grouping_key_v3};
use serde_json::json;

// ---------------------------------------------------------------------------
// FakeSourceMapProvider — returns a fixed source map regardless of debug_id
// ---------------------------------------------------------------------------

struct FakeSourceMapProvider {
    data: Option<Bytes>,
}

impl FakeSourceMapProvider {
    fn with_data(data: Bytes) -> Self {
        Self { data: Some(data) }
    }

    fn empty() -> Self {
        Self { data: None }
    }
}

#[async_trait]
impl SourceMapProvider for FakeSourceMapProvider {
    async fn fetch_sourcemap(
        &self,
        _project_id: i32,
        _debug_id: &str,
        file_type: &str,
    ) -> AppResult<Option<SourceMapEntry>> {
        Ok(self
            .data
            .as_ref()
            .filter(|_| file_type == "source_map")
            .map(|d| SourceMapEntry { data: d.clone() }))
    }
}

// ---------------------------------------------------------------------------
// Source map fixtures
// ---------------------------------------------------------------------------

/// Simple 1-source, 5-line source map.
///
/// Generated lines 0-4 map to "src/app/page.tsx" lines 0-4 respectively.
/// sourcesContent: "line 1\nline 2\nline 3\nline 4\nline 5"
fn make_simple_sourcemap() -> Bytes {
    let json = r#"{
        "version": 3,
        "sources": ["src/app/page.tsx"],
        "sourcesContent": ["line 1\nline 2\nline 3\nline 4\nline 5"],
        "mappings": "AAAA;AACA;AACA;AACA;AACA"
    }"#;
    Bytes::from(json)
}

/// Source map with 20 sources, where generated line 4 → source index 15.
///
/// VLQ ";;;;AeAA":
///   4 semicolons skip generated lines 0-3,
///   "AeAA" = [col_delta=0, src_idx_delta=15, src_line_delta=0, src_col_delta=0]
///
/// sourcesContent[0]  = "wrong content at source 0\n..."
/// sourcesContent[15] = "correct line from source 15\nother line"
/// All other entries  = null
fn make_multi_source_sourcemap() -> Bytes {
    let mut sources = Vec::new();
    let mut contents = Vec::new();
    for i in 0..20usize {
        sources.push(format!("\"src/{i}.ts\""));
        match i {
            0 => contents.push("\"wrong content at source 0\\nline 2\"".to_string()),
            15 => contents.push("\"correct line from source 15\\nother line\"".to_string()),
            _ => contents.push("null".to_string()),
        }
    }
    let json = format!(
        r#"{{"version":3,"sources":[{}],"sourcesContent":[{}],"mappings":";;;;AeAA"}}"#,
        sources.join(","),
        contents.join(",")
    );
    Bytes::from(json)
}

/// Source map with null sourcesContent — get_source_contents returns None.
fn make_null_contents_sourcemap() -> Bytes {
    let json = r#"{
        "version": 3,
        "sources": ["src/app/page.tsx"],
        "sourcesContent": [null],
        "mappings": "AAAA;AACA;AACA;AACA;AACA"
    }"#;
    Bytes::from(json)
}

/// Source map mapping generated line 0 to source line 0 — tests pre_context at file start.
fn make_line_zero_sourcemap() -> Bytes {
    let json = r#"{
        "version": 3,
        "sources": ["src/app/page.tsx"],
        "sourcesContent": ["const x = 1;\nconst y = 2;"],
        "mappings": "AAAA"
    }"#;
    Bytes::from(json)
}

/// Builds a minimal event JSON with debug_meta + one frame.
fn make_event(code_file: &str, debug_id: &str, lineno: u64, colno: u64) -> serde_json::Value {
    json!({
        "debug_meta": {
            "images": [{"code_file": code_file, "debug_id": debug_id}]
        },
        "exception": {
            "values": [{
                "stacktrace": {
                    "frames": [{
                        "filename": code_file,
                        "lineno": lineno,
                        "colno": colno
                    }]
                }
            }]
        }
    })
}

// ---------------------------------------------------------------------------
// normalize_sentry_position tests
// ---------------------------------------------------------------------------

#[test]
fn test_normalize_lineno_none() {
    assert_eq!(normalize_sentry_position(None, None), None);
}

#[test]
fn test_normalize_lineno_zero() {
    assert_eq!(normalize_sentry_position(Some(0), Some(5)), None);
}

#[test]
fn test_normalize_lineno_one() {
    assert_eq!(normalize_sentry_position(Some(1), Some(0)), Some((0, 0)));
}

#[test]
fn test_normalize_lineno_valid() {
    assert_eq!(normalize_sentry_position(Some(5), Some(10)), Some((4, 9)));
}

#[test]
fn test_normalize_colno_absent() {
    assert_eq!(normalize_sentry_position(Some(3), None), Some((2, 0)));
}

#[test]
fn test_normalize_colno_zero() {
    assert_eq!(normalize_sentry_position(Some(5), Some(0)), Some((4, 0)));
}

#[test]
fn test_normalize_large_lineno_no_overflow() {
    assert_eq!(
        normalize_sentry_position(Some(u32::MAX), Some(0)),
        Some((u32::MAX - 1, 0))
    );
}

// ---------------------------------------------------------------------------
// rewrite_frames tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_rewrite_hit() {
    let provider = FakeSourceMapProvider::with_data(make_simple_sourcemap());
    let mut event = make_event("_next/static/chunks/app.js", "abc123", 5, 0);

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["filename"].as_str().unwrap(), "src/app/page.tsx");
    assert_eq!(frame["lineno"].as_u64().unwrap(), 5);
    let ctx = frame["context_line"].as_str().unwrap_or("");
    assert!(
        !ctx.is_empty(),
        "context_line must be non-empty after rewrite"
    );
    assert_eq!(ctx, "line 5");
}

#[tokio::test]
async fn test_rewrite_miss() {
    let provider = FakeSourceMapProvider::empty();
    let mut event = make_event("_next/static/chunks/app.js", "abc123", 5, 0);
    let orig = event["exception"]["values"][0]["stacktrace"]["frames"][0].clone();

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["filename"], orig["filename"]);
    assert_eq!(frame["lineno"], orig["lineno"]);
}

#[tokio::test]
async fn test_rewrite_unmapped_token() {
    // ";;;;A" = 4 semicolons (skip lines 0-3) + single-part segment at line 4 col 0.
    // A single-part segment has no source info → token with src_line == u32::MAX.
    let sm_json = r#"{"version":3,"sources":["src/app.js"],"mappings":";;;;A"}"#;
    let provider = FakeSourceMapProvider::with_data(Bytes::from(sm_json));
    let mut event = make_event("bundle.js", "abc123", 5, 0);
    let orig_filename =
        event["exception"]["values"][0]["stacktrace"]["frames"][0]["filename"].clone();

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    // Frame unchanged — unmapped token must be skipped
    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["filename"], orig_filename);
}

#[tokio::test]
async fn test_rewrite_lineno_zero() {
    let provider = FakeSourceMapProvider::with_data(make_simple_sourcemap());
    // lineno: 0 → normalize returns None → frame left unchanged
    let mut event = make_event("_next/static/chunks/app.js", "abc123", 0, 0);
    let orig = event["exception"]["values"][0]["stacktrace"]["frames"][0].clone();

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["filename"], orig["filename"]);
    assert_eq!(frame["lineno"], orig["lineno"]);
}

#[tokio::test]
async fn test_rewrite_lineno_none() {
    let provider = FakeSourceMapProvider::with_data(make_simple_sourcemap());
    let mut event = json!({
        "debug_meta": {
            "images": [{"code_file": "bundle.js", "debug_id": "abc123"}]
        },
        "exception": {
            "values": [{
                "stacktrace": {
                    "frames": [{"filename": "bundle.js", "colno": 0}]
                }
            }]
        }
    });
    let orig = event["exception"]["values"][0]["stacktrace"]["frames"][0].clone();

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["filename"], orig["filename"]);
}

#[tokio::test]
async fn test_rewrite_multi_source() {
    let provider = FakeSourceMapProvider::with_data(make_multi_source_sourcemap());
    // lineno=5 → normalize → (4,0) → maps to source index 15
    let mut event = make_event("bundle.js", "abc123", 5, 0);

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    let ctx = frame["context_line"].as_str().unwrap_or("");
    assert_eq!(
        ctx, "correct line from source 15",
        "context_line must come from source index 15, not index 0"
    );
    assert_ne!(ctx, "wrong content at source 0");
}

/// Two transforms can both call their input "shared.ts". Each mapping
/// still identifies its own source, even when only one has embedded text.
#[rstest::rstest]
#[case::both_embedded(Some("before\nfirst();\nafter"), "first();")]
#[case::first_missing(None, "")]
#[tokio::test]
async fn duplicate_source_paths_keep_their_own_context(
    #[case] first: Option<&str>,
    #[case] first_line: &str,
) {
    let map = json!({
        "version": 3,
        "sources": ["shared.ts", "shared.ts"],
        "sourcesContent": [first, "start\nsecond();\nend"],
        "mappings": "AACA;ACAA"
    });
    let provider = FakeSourceMapProvider::with_data(map.to_string().into());
    let mut event = make_event("bundle.js", "abc123", 1, 1);
    let frames = &mut event["exception"]["values"][0]["stacktrace"]["frames"];
    frames.as_array_mut().unwrap().push(json!({
        "filename": "bundle.js", "lineno": 2, "colno": 1
    }));

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frames = &event["exception"]["values"][0]["stacktrace"]["frames"];
    assert_eq!(frames[0]["context_line"], first_line);
    assert_eq!(frames[1]["pre_context"], json!(["start"]));
    assert_eq!(frames[1]["context_line"], "second();");
    assert_eq!(frames[1]["post_context"], json!(["end"]));
}

/// Every section of an index map counts its sources from zero.
#[tokio::test]
async fn sections_keep_their_own_context() {
    let section = |line: u32, text: &str| {
        json!({"offset": {"line": line, "column": 0}, "map": {
            "version": 3, "sources": ["shared.ts"], "sourcesContent": [text], "mappings": "AAAA"
        }})
    };
    let map = json!({"version": 3, "sections": [section(0, "first();"), section(1, "second();")]});
    let provider = FakeSourceMapProvider::with_data(map.to_string().into());
    let mut event = make_event("bundle.js", "abc123", 1, 1);
    let frames = &mut event["exception"]["values"][0]["stacktrace"]["frames"];
    frames.as_array_mut().unwrap().push(json!({
        "filename": "bundle.js", "lineno": 2, "colno": 1
    }));

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frames = &event["exception"]["values"][0]["stacktrace"]["frames"];
    assert_eq!(frames[0]["context_line"], "first();");
    assert_eq!(frames[1]["context_line"], "second();");
}

#[tokio::test]
async fn test_rewrite_cross_project() {
    struct ProjectOneOnlyProvider {
        data: Bytes,
    }

    #[async_trait]
    impl SourceMapProvider for ProjectOneOnlyProvider {
        async fn fetch_sourcemap(
            &self,
            project_id: i32,
            _debug_id: &str,
            _file_type: &str,
        ) -> AppResult<Option<SourceMapEntry>> {
            if project_id == 1 {
                Ok(Some(SourceMapEntry {
                    data: self.data.clone(),
                }))
            } else {
                Ok(None)
            }
        }
    }

    let provider = ProjectOneOnlyProvider {
        data: make_simple_sourcemap(),
    };
    let mut event = make_event("_next/static/chunks/app.js", "abc123", 5, 0);
    let orig_filename =
        event["exception"]["values"][0]["stacktrace"]["frames"][0]["filename"].clone();
    let orig_lineno = event["exception"]["values"][0]["stacktrace"]["frames"][0]["lineno"].clone();

    // project_id=2 → provider returns None → frame unchanged
    rewrite_frames(&provider, 2, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["filename"], orig_filename);
    assert_eq!(frame["lineno"], orig_lineno);
}

#[tokio::test]
async fn test_rewrite_null_sourcescontent_entry() {
    let provider = FakeSourceMapProvider::with_data(make_null_contents_sourcemap());
    let mut event = make_event("bundle.js", "abc123", 5, 0);

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    // No panic; context_line is absent or empty
    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    let ctx = frame["context_line"].as_str().unwrap_or("");
    assert_eq!(
        ctx, "",
        "context_line must be empty when sourcesContent is null"
    );
}

#[tokio::test]
async fn test_rewrite_parse_error() {
    let provider =
        FakeSourceMapProvider::with_data(Bytes::from_static(b"not a valid source map {{{{"));
    let mut event = make_event("bundle.js", "abc123", 5, 0);
    let orig = event["exception"]["values"][0]["stacktrace"]["frames"][0].clone();

    // Must return Ok(()) — parse errors are non-fatal
    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    // Frame unchanged after parse failure
    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["filename"], orig["filename"]);
    assert_eq!(frame["lineno"], orig["lineno"]);
}

#[tokio::test]
async fn test_rewrite_pre_context_at_file_start() {
    let provider = FakeSourceMapProvider::with_data(make_line_zero_sourcemap());
    // lineno=1 → normalize → (0, 0) → token at src_line=0 → l=0, pre_start=0.saturating_sub(3)=0
    let mut event = make_event("bundle.js", "abc123", 1, 0);

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    let pre: &Vec<serde_json::Value> = frame["pre_context"].as_array().unwrap();
    assert!(
        pre.is_empty(),
        "pre_context must be empty when token is at line 0"
    );
    // Rewrite still succeeded
    assert_eq!(frame["filename"].as_str().unwrap(), "src/app/page.tsx");
}

#[tokio::test]
async fn test_rewrite_no_debug_meta() {
    let provider = FakeSourceMapProvider::with_data(make_simple_sourcemap());
    let mut event = json!({
        "exception": {
            "values": [{
                "stacktrace": {
                    "frames": [{"filename": "bundle.js", "lineno": 5, "colno": 0}]
                }
            }]
        }
    });
    let orig = event["exception"]["values"][0]["stacktrace"]["frames"][0].clone();

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["filename"], orig["filename"]);
}

// ---------------------------------------------------------------------------
// abs_path cleared after rewrite
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_rewrite_clears_abs_path() {
    // After a successful rewrite, abs_path must become null.
    // Sentry clears it so the UI shows the original source file, not the minified URL.
    let provider = FakeSourceMapProvider::with_data(make_simple_sourcemap());
    let mut event = json!({
        "debug_meta": {
            "images": [{"code_file": "https://cdn.example.com/bundle.min.js", "debug_id": "abc123"}]
        },
        "exception": {
            "values": [{
                "stacktrace": {
                    "frames": [{
                        "filename": "https://cdn.example.com/bundle.min.js",
                        "abs_path": "https://cdn.example.com/bundle.min.js",
                        "lineno": 5,
                        "colno": 0
                    }]
                }
            }]
        }
    });

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(
        frame["filename"].as_str().unwrap(),
        "src/app/page.tsx",
        "filename must be rewritten to original source"
    );
    assert!(
        frame["abs_path"].is_null(),
        "abs_path must be null after rewrite; got: {}",
        frame["abs_path"]
    );
}

// ---------------------------------------------------------------------------
// frame.data.sourcemap set after rewrite
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_rewrite_sets_data_sourcemap() {
    // After rewrite, frame["data"]["sourcemap"] must be set to the debug_id.
    // Sentry uses this for UI observability (which source map was applied).
    let debug_id = "550e8400-e29b-41d4-a716-446655440000";
    let provider = FakeSourceMapProvider::with_data(make_simple_sourcemap());
    let mut event = make_event("_next/static/chunks/app.js", debug_id, 5, 0);

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(
        frame["data"]["sourcemap"].as_str(),
        Some(debug_id),
        "frame.data.sourcemap must be set to the debug_id after rewrite"
    );
}

#[tokio::test]
async fn test_rewrite_data_sourcemap_not_set_on_miss() {
    // When no source map found, frame.data.sourcemap must NOT be set.
    let provider = FakeSourceMapProvider::empty();
    let mut event = make_event("bundle.js", "abc123", 5, 0);

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    // data.sourcemap should not be present when no rewrite happened
    let sourcemap_field = frame.get("data").and_then(|d| d.get("sourcemap"));
    assert!(
        sourcemap_field.is_none() || sourcemap_field.unwrap().is_null(),
        "frame.data.sourcemap must not be set when no source map found"
    );
}

// ---------------------------------------------------------------------------
// test_rewrite_image_missing_code_file (existing)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_rewrite_image_missing_code_file() {
    let provider = FakeSourceMapProvider::with_data(make_simple_sourcemap());
    // images entry has debug_id but no code_file → filter_map returns None → skipped
    let mut event = json!({
        "debug_meta": {
            "images": [{"debug_id": "abc123"}]
        },
        "exception": {
            "values": [{
                "stacktrace": {
                    "frames": [{"filename": "bundle.js", "lineno": 5, "colno": 0}]
                }
            }]
        }
    });
    let orig = event["exception"]["values"][0]["stacktrace"]["frames"][0].clone();

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["filename"], orig["filename"]);
}

// ---------------------------------------------------------------------------
// Hermes / Metro maps (`x_facebook_sources`)
// ---------------------------------------------------------------------------

/// Minimal Hermes map: generated line 0 / col 0 → `src/App.tsx` line 4,
/// function name `foo` from `x_facebook_sources`.
///
/// Adapted from getsentry/rust-sourcemap tests/fixtures/react-native-hermes.
fn make_hermes_sourcemap() -> Bytes {
    let json = r#"{
        "version": 3,
        "sources": ["src/App.tsx"],
        "sourcesContent": ["line 1\nline 2\nline 3\nline 4\nfunction foo() {\n  throw new Error('boom');\n}"],
        "names": [],
        "mappings": "AAIA",
        "x_facebook_sources": [[{"names": ["foo"], "mappings": "AAA"}]]
    }"#;
    Bytes::from(json)
}

/// Index map shaped like Turbopack's output: embedded sections, the second
/// starting at generated line 3 and the third further along that same line.
fn make_index_sourcemap() -> Bytes {
    let json = r#"{
        "version": 3,
        "sections": [
            {
                "offset": {"line": 0, "column": 0},
                "map": {
                    "version": 3,
                    "sources": ["src/a.ts"],
                    "sourcesContent": ["a line 1\na line 2"],
                    "names": [],
                    "mappings": "AAAA;AACA"
                }
            },
            {
                "offset": {"line": 3, "column": 0},
                "map": {
                    "version": 3,
                    "sources": ["src/b.ts"],
                    "sourcesContent": ["b line 1\nb line 2\nb line 3"],
                    "names": [],
                    "mappings": "AAEA"
                }
            },
            {
                "offset": {"line": 3, "column": 40},
                "map": {
                    "version": 3,
                    "sources": ["src/c.ts"],
                    "sourcesContent": ["c line 1"],
                    "names": [],
                    "mappings": "AAAA"
                }
            }
        ]
    }"#;
    Bytes::from(json)
}

#[tokio::test]
async fn test_rewrite_index_map_line_offset() {
    let provider = FakeSourceMapProvider::with_data(make_index_sourcemap());
    // Generated line 4 (1-based) is the second section's first line.
    let mut event = make_event("_next/server/chunks/app.js", "abc123", 4, 5);

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["filename"].as_str().unwrap(), "src/b.ts");
    assert_eq!(frame["lineno"].as_u64().unwrap(), 3);
    assert_eq!(frame["context_line"].as_str().unwrap(), "b line 3");
}

#[tokio::test]
async fn test_rewrite_index_map_column_offset() {
    let provider = FakeSourceMapProvider::with_data(make_index_sourcemap());
    let mut event = make_event("_next/server/chunks/app.js", "abc123", 4, 45);

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["filename"].as_str().unwrap(), "src/c.ts");
    assert_eq!(frame["context_line"].as_str().unwrap(), "c line 1");
}

#[tokio::test]
async fn test_rewrite_index_map_first_section() {
    let provider = FakeSourceMapProvider::with_data(make_index_sourcemap());
    let mut event = make_event("_next/server/chunks/app.js", "abc123", 2, 0);

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["filename"].as_str().unwrap(), "src/a.ts");
    assert_eq!(frame["context_line"].as_str().unwrap(), "a line 2");
}

/// Index map whose second section maps nothing before column 20 of its
/// first line, and whose third section maps nothing at all.
fn make_index_sourcemap_with_unmapped_sections() -> Bytes {
    let json = r#"{
        "version": 3,
        "sections": [
            {
                "offset": {"line": 0, "column": 0},
                "map": {
                    "version": 3,
                    "sources": ["src/a.ts"],
                    "sourcesContent": ["a line 1\na line 2\na line 3"],
                    "names": [],
                    "mappings": "AAAA;AACA;AACA"
                }
            },
            {
                "offset": {"line": 3, "column": 0},
                "map": {
                    "version": 3,
                    "sources": ["src/b.ts"],
                    "sourcesContent": ["b line 1"],
                    "names": [],
                    "mappings": "oBAAA"
                }
            },
            {
                "offset": {"line": 5, "column": 0},
                "map": {"version": 3, "sources": [], "names": [], "mappings": ""}
            }
        ]
    }"#;
    Bytes::from(json)
}

#[tokio::test]
async fn test_rewrite_index_map_does_not_borrow_preceding_section() {
    let provider = FakeSourceMapProvider::with_data(make_index_sourcemap_with_unmapped_sections());

    // Line 4, column 5: inside section two, before its first mapping.
    let mut before_first_mapping = make_event("_next/server/chunks/app.js", "abc123", 4, 5);
    rewrite_frames(&provider, 1, &mut before_first_mapping)
        .await
        .unwrap();
    let frame = &before_first_mapping["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(
        frame["filename"].as_str().unwrap(),
        "_next/server/chunks/app.js"
    );
    assert!(frame.get("context_line").is_none());

    // Line 6: inside section three, which maps nothing.
    let mut empty_section = make_event("_next/server/chunks/app.js", "abc123", 6, 0);
    rewrite_frames(&provider, 1, &mut empty_section)
        .await
        .unwrap();
    let frame = &empty_section["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(
        frame["filename"].as_str().unwrap(),
        "_next/server/chunks/app.js"
    );

    // Line 4, column 25: section two's own mapping still resolves.
    let mut mapped = make_event("_next/server/chunks/app.js", "abc123", 4, 25);
    rewrite_frames(&provider, 1, &mut mapped).await.unwrap();
    let frame = &mapped["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["filename"].as_str().unwrap(), "src/b.ts");
    assert_eq!(frame["context_line"].as_str().unwrap(), "b line 1");
}

#[tokio::test]
async fn test_rewrite_hermes_map() {
    let provider = FakeSourceMapProvider::with_data(make_hermes_sourcemap());
    // Hermes frames are reported as lineno=1, colno=bytecode_offset (here 0).
    let mut event = json!({
        "debug_meta": {
            "images": [{"code_file": "index.android.bundle", "debug_id": "abc123"}]
        },
        "exception": {
            "values": [{
                "stacktrace": {
                    "frames": [{
                        "filename": "index.android.bundle",
                        "lineno": 1,
                        "colno": 0,
                        "function": "?anon_0_"
                    }]
                }
            }]
        }
    });

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(
        frame["filename"].as_str().unwrap(),
        "src/App.tsx",
        "Hermes map must rewrite filename to the original source"
    );
    assert_eq!(
        frame["lineno"].as_u64().unwrap(),
        5,
        "Hermes map must rewrite lineno (src_line 4 + 1)"
    );
    assert_eq!(
        frame["function"].as_str().unwrap(),
        "foo",
        "Hermes map must resolve the original function name from x_facebook_sources"
    );
    assert_eq!(
        frame["context_line"].as_str().unwrap(),
        "function foo() {",
        "context_line must come from the original Hermes source"
    );
}

// ---------------------------------------------------------------------------
// One fetch per source map per event, however many frames point at it
// ---------------------------------------------------------------------------

struct CountingProvider {
    data: Option<Bytes>,
    fetches: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl SourceMapProvider for CountingProvider {
    async fn fetch_sourcemap(
        &self,
        _project_id: i32,
        _debug_id: &str,
        file_type: &str,
    ) -> AppResult<Option<SourceMapEntry>> {
        self.fetches
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(self
            .data
            .as_ref()
            .filter(|_| file_type == "source_map")
            .map(|d| SourceMapEntry { data: d.clone() }))
    }
}

#[tokio::test]
async fn test_rewrite_fetches_each_sourcemap_once_per_event() {
    let provider = CountingProvider {
        data: Some(make_simple_sourcemap()),
        fetches: std::sync::atomic::AtomicUsize::new(0),
    };
    let frame = |lineno: u64| json!({"filename": "app.js", "lineno": lineno, "colno": 0});
    let mut event = json!({
        "debug_meta": {"images": [{"code_file": "app.js", "debug_id": "abc123"}]},
        "exception": {"values": [
            {"stacktrace": {"frames": [frame(1), frame(2), frame(3)]}},
            {"stacktrace": {"frames": [frame(4), frame(5)]}}
        ]},
        "threads": {"values": [
            {"stacktrace": {"frames": [frame(1), frame(2)]}}
        ]}
    });

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    assert_eq!(
        provider.fetches.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "a debug_id's map and minified file must be fetched and parsed once per event"
    );
    // Every frame still gets rewritten.
    for (v, n) in [(0, 3), (1, 2)] {
        for i in 0..n {
            let f = &event["exception"]["values"][v]["stacktrace"]["frames"][i];
            assert_eq!(f["filename"], "src/app/page.tsx", "exception frame {v}/{i}");
        }
    }
    for i in 0..2 {
        let f = &event["threads"]["values"][0]["stacktrace"]["frames"][i];
        assert_eq!(f["filename"], "src/app/page.tsx", "thread frame {i}");
    }
}

#[tokio::test]
async fn test_rewrite_asks_once_per_event_for_a_missing_sourcemap() {
    let provider = CountingProvider {
        data: None,
        fetches: std::sync::atomic::AtomicUsize::new(0),
    };
    let frame = |lineno: u64| json!({"filename": "app.js", "lineno": lineno, "colno": 0});
    let mut event = json!({
        "debug_meta": {"images": [{"code_file": "app.js", "debug_id": "missing"}]},
        "exception": {"values": [
            {"stacktrace": {"frames": [frame(1), frame(2), frame(3), frame(4), frame(5)]}}
        ]}
    });

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    assert_eq!(
        provider.fetches.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "a miss is remembered for the rest of the event"
    );
    let f = &event["exception"]["values"][0]["stacktrace"]["frames"][4];
    assert_eq!(f["filename"], "app.js", "frames stay untouched on a miss");
}

// ---------------------------------------------------------------------------
// in_app
// ---------------------------------------------------------------------------

/// Sentry's `is_in_app` (sentry/lang/javascript/processing.py): the SDK can
/// only tell the bundle's URL, which its packages share.
#[rstest::rstest]
#[case::exception("exception")]
#[case::thread("threads")]
#[tokio::test]
async fn a_frame_mapped_into_a_package_is_not_in_app(#[case] root: &str) {
    let mut event = shop_event();
    event[root] = event["exception"].take();

    rewrite_frames(&shop_files(), 1, &mut event).await.unwrap();

    let frames = &event[root]["values"][0]["stacktrace"]["frames"];
    let in_app: Vec<_> = frames
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["filename"].as_str().unwrap(),
                f["in_app"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        in_app,
        [
            ("src/cart.ts", true),
            ("src/cart.ts", true),
            ("src/cart.ts", true),
            ("src/cart.ts", true),
            ("node_modules/list-kit/index.js", false),
            ("src/cart.ts", true),
            ("src/cart.ts", true),
        ]
    );
}

/// A frame a source map resolves to `source`, in a script at `script`.
#[rstest::rstest]
#[case::relative("../../node_modules/list-kit/index.js", json!(true), false)]
#[case::bare("node_modules/list-kit/index.js", json!(true), false)]
#[case::webpack("webpack://shop/./node_modules/list-kit/index.js", json!(true), false)]
#[case::turbopack("turbopack:///[project]/node_modules/list-kit/index.js", json!(true), false)]
#[case::webpack_1("webpack:///./~/list-kit/index.js", json!(true), false)]
#[case::windows("..\\node_modules\\list-kit\\index.js", json!(true), false)]
#[case::other_case("../Node_Modules/list-kit/index.js", json!(true), false)]
#[case::webpack_app("webpack:///./src/cart.ts", json!(true), true)]
#[case::webpack_app_marked_out("webpack:///./src/cart.ts", json!(false), true)]
#[case::webpack_app_unmarked("webpack:///./src/cart.ts", json!(null), true)]
#[case::app_keeps_the_sdk_value("../src/cart.ts", json!(false), false)]
#[case::similar_name("src/my_node_modules/cart.ts", json!(true), true)]
#[case::a_file("src/node_modules", json!(true), true)]
#[tokio::test]
async fn a_mapped_frame_is_in_app_by_its_source(
    #[case] source: &str,
    #[case] sdk: serde_json::Value,
    #[case] in_app: bool,
) {
    let frame = mapped_frame("https://shop.example/assets/app.js", source, sdk).await;
    assert_eq!(
        (&frame["filename"], &frame["in_app"]),
        (&json!(source), &json!(in_app))
    );
}

/// A relative source belongs where its script is.
#[rstest::rstest]
#[case("app:///main.jsbundle", "/shop/src/cart.ts", json!(false), true)]
#[case("app:///main.jsbundle", "/shop/node_modules/list-kit/index.js", json!(true), false)]
#[case("https://cdn.example/node_modules/kit/dist/kit.js", "../src/kit.ts", json!(true), false)]
#[case("https://cdn.example/node_modules/kit/dist/kit.js", "webpack://kit/./src/kit.ts", json!(true), true)]
#[case("app:///main.jsbundle", "C:\\shop\\src\\cart.ts", json!(false), true)]
#[case("https://cdn.example/node_modules/kit/dist/kit.js", "~/src/kit.ts", json!(true), true)]
#[tokio::test]
async fn a_mapped_frame_is_in_app_by_where_its_script_is(
    #[case] script: &str,
    #[case] source: &str,
    #[case] sdk: serde_json::Value,
    #[case] in_app: bool,
) {
    let frame = mapped_frame(script, source, sdk).await;
    assert_eq!(frame["in_app"], in_app);
}

async fn mapped_frame(script: &str, source: &str, in_app: serde_json::Value) -> serde_json::Value {
    let files = BuildFiles {
        source_map: json!({"version": 3, "sources": [source], "mappings": "AAAA"}).to_string(),
        minified_source: None,
    };
    let mut event = make_event(script, "abc123", 1, 0);
    event["exception"]["values"][0]["stacktrace"]["frames"][0]["in_app"] = in_app;
    rewrite_frames(&files, 1, &mut event).await.unwrap();
    event["exception"]["values"][0]["stacktrace"]["frames"][0].take()
}

/// A map's `ignoreList` names the sources its author marked as generated code
/// to skip over, as a bundler's runtime is. The SDK sends those frames as part
/// of the bundle it runs from, so only the map can tell they are not the app.
#[rstest::rstest]
#[case::listed(json!([0]), false)]
#[case::another_source_listed(json!([1]), true)]
#[case::empty(json!([]), true)]
#[case::absent(serde_json::Value::Null, true)]
#[tokio::test]
async fn a_listed_source_is_not_in_app(
    #[case] ignore_list: serde_json::Value,
    #[case] in_app: bool,
) {
    let mut map = json!({
        "version": 3,
        // Both sources start with `webpack:`, which alone would be in-app.
        "sources": ["webpack://shop/./webpack/bootstrap", "webpack://shop/./src/cart.ts"],
        "sourcesContent": ["runPage();", "throw new Error('test');"],
        "mappings": "AAAA;ACAA"
    });
    if !ignore_list.is_null() {
        map["ignoreList"] = ignore_list;
    }
    let files = BuildFiles {
        source_map: map.to_string(),
        minified_source: None,
    };
    let mut event = make_event("https://shop.example/cart.min.js", "abc123", 1, 0);
    event["platform"] = json!("javascript");
    event["exception"]["values"][0]["stacktrace"]["frames"][0]["in_app"] = json!(true);
    let before = rewrite_frames(&files, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["filename"], "webpack://shop/./webpack/bootstrap");
    assert_eq!(frame["in_app"], in_app);
    let changed = "/exception/values/0/stacktrace/frames/0/in_app".to_string();
    let expected: Vec<_> = if in_app {
        vec![]
    } else {
        vec![(changed, json!(true))]
    };
    // 0.41 and 0.40 both read the map's URL alone, so both still send the
    // frame as in-app; the value only differs from the SDK's where the list
    // said otherwise.
    assert_eq!(
        before.in_0_41, expected,
        "the key of 0.41, which read the source and not the list"
    );
    assert_eq!(
        before.in_0_40, expected,
        "the key of 0.40, which never corrected in_app"
    );
}

/// A runtime frame the map lists leaves the app view of the stack, so an issue
/// groups by the application frames whether or not the bundler ran its
/// bootstrap before the error.
#[tokio::test]
async fn a_listed_source_does_not_change_what_an_issue_groups_by() {
    let map = json!({
        "version": 3,
        "sources": ["webpack://shop/./webpack/bootstrap", "webpack://shop/./src/cart.ts"],
        "sourcesContent": ["runPage();", "throw new Error('test');"],
        "mappings": "AAAA;ACAA",
        "ignoreList": [0]
    });
    let files = BuildFiles {
        source_map: map.to_string(),
        minified_source: None,
    };
    let stack = |with_bootstrap: bool| {
        let mut frames = vec![json!({
            "filename": "https://shop.example/cart.min.js",
            "function": "pay",
            "lineno": 2,
            "colno": 0,
            "in_app": true
        })];
        if with_bootstrap {
            frames.insert(
                0,
                json!({
                    "filename": "https://shop.example/cart.min.js",
                    "function": "webpackJsonpCallback",
                    "lineno": 1,
                    "colno": 0,
                    "in_app": true
                }),
            );
        }
        json!({
            "platform": "javascript",
            "debug_meta": { "images": [{
                "type": "sourcemap",
                "code_file": "https://shop.example/cart.min.js",
                "debug_id": "abc123"
            }]},
            "exception": { "values": [{
                "type": "TypeError",
                "value": "boom",
                "stacktrace": { "frames": frames }
            }]}
        })
    };
    let mut with_bootstrap = stack(true);
    let mut without = stack(false);
    rewrite_frames(&files, 1, &mut with_bootstrap)
        .await
        .unwrap();
    rewrite_frames(&files, 1, &mut without).await.unwrap();

    let bootstrap = &with_bootstrap["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(
        (&bootstrap["filename"], &bootstrap["in_app"]),
        (&json!("webpack://shop/./webpack/bootstrap"), &json!(false)),
        "the runtime frame stays in the full stack, out of the app"
    );
    assert_eq!(
        calculate_grouping_key(&with_bootstrap),
        calculate_grouping_key(&without),
        "a runtime frame beside the app frames is not what the issue is about"
    );
}

/// 0.41 corrected `in_app` from the map's URL whether or not the SDK sent a
/// value, so an ignored frame it made in-app needs the 0.41 key put back even
/// when the SDK's value already agreed with the list. Otherwise an issue
/// opened under that key, whose stack holds the frame beside an app frame,
/// loses its next event and opens a duplicate.
#[rstest::rstest]
#[case::sdk_said_in_app(json!(true))]
#[case::sdk_said_not_in_app(json!(false))]
#[case::sdk_sent_nothing(serde_json::Value::Null)]
#[tokio::test]
async fn an_ignored_frame_puts_back_the_041_key_the_sdk_value_hid(#[case] sdk: serde_json::Value) {
    let map = json!({
        "version": 3,
        "sources": ["webpack://shop/./webpack/bootstrap", "webpack://shop/./src/cart.ts"],
        "sourcesContent": ["runPage();", "throw new Error('test');"],
        "mappings": "AAAA;ACAA",
        "ignoreList": [0]
    });
    let files = BuildFiles {
        source_map: map.to_string(),
        minified_source: None,
    };
    let frame = |lineno: u64, function: &str, in_app: &serde_json::Value| {
        let mut frame = json!({
            "filename": "https://shop.example/cart.min.js",
            "function": function,
            "lineno": lineno,
            "colno": 0
        });
        if !in_app.is_null() {
            frame["in_app"] = in_app.clone();
        }
        frame
    };
    let mut event = json!({
        "platform": "javascript",
        "debug_meta": { "images": [{
            "type": "sourcemap",
            "code_file": "https://shop.example/cart.min.js",
            "debug_id": "abc123"
        }]},
        "exception": { "values": [{
            "type": "TypeError",
            "value": "boom",
            "stacktrace": { "frames": [
                frame(1, "webpackJsonpCallback", &sdk),
                frame(2, "pay", &json!(true))
            ]}
        }]}
    });
    let sent = event.clone();
    let mut before = rewrite_frames(&files, 1, &mut event).await.unwrap();
    let resolved = event.clone();

    // Where 0.41 landed: the frame resolved by its map, but in the app from its
    // URL, which the list did not overrule until now.
    let mut in_0_41 = resolved.clone();
    in_0_41["exception"]["values"][0]["stacktrace"]["frames"][0]["in_app"] = json!(true);

    let bootstrap = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(
        bootstrap["filename"],
        json!("webpack://shop/./webpack/bootstrap"),
        "the map still places the bootstrap frame"
    );
    assert_eq!(bootstrap["in_app"], json!(false), "the list takes it out");
    assert_ne!(
        calculate_grouping_key(&resolved),
        calculate_grouping_key(&in_0_41),
        "so the two keys differ, since the stack holds another app frame"
    );
    assert_eq!(
        calculate_grouping_key_v3(&mut event, &mut before.in_0_41),
        calculate_grouping_key(&in_0_41),
        "the 0.41 key has to still put the ignored frame back in the app"
    );
    assert_eq!(
        before.in_0_41,
        vec![(
            "/exception/values/0/stacktrace/frames/0/in_app".to_string(),
            // What 0.41 held: its own URL answer, not the SDK's ignored value.
            json!(true)
        )],
        "one entry, holding 0.41's answer rather than the SDK's"
    );
    // 0.40 kept the SDK's value: only a frame the SDK had called in-app needs
    // putting back, and a missing value was never in-app.
    let sdk = &sent["exception"]["values"][0]["stacktrace"]["frames"][0]["in_app"];
    let expected_0_40: Vec<_> = if sdk == &json!(false) || sdk.is_null() {
        vec![]
    } else {
        vec![(
            "/exception/values/0/stacktrace/frames/0/in_app".to_string(),
            sdk.clone(),
        )]
    };
    assert_eq!(before.in_0_40, expected_0_40);
}

/// The other way round: a listed source the URL rules call a package. 0.41 made
/// that frame out-app from the URL alone, so it holds `false` even where the SDK
/// said `true`, and the new answer agrees with it rather than with the SDK.
#[rstest::rstest]
#[case::sdk_said_in_app(json!(true))]
#[case::sdk_said_not_in_app(json!(false))]
#[tokio::test]
async fn a_listed_package_keeps_what_041_made_of_it(#[case] sdk: serde_json::Value) {
    let map = json!({
        "version": 3,
        "sources": ["webpack://shop/./node_modules/kit/runtime.js", "webpack://shop/./src/cart.ts"],
        "sourcesContent": ["runPage();", "throw new Error('test');"],
        "mappings": "AAAA;ACAA",
        "ignoreList": [0]
    });
    let files = BuildFiles {
        source_map: map.to_string(),
        minified_source: None,
    };
    let mut event = json!({
        "platform": "javascript",
        "debug_meta": { "images": [{
            "type": "sourcemap",
            "code_file": "https://shop.example/cart.min.js",
            "debug_id": "abc123"
        }]},
        "exception": { "values": [{
            "type": "TypeError",
            "value": "boom",
            "stacktrace": { "frames": [
                {"filename": "https://shop.example/cart.min.js", "function": "kitBootstrap",
                 "lineno": 1, "colno": 0, "in_app": sdk},
                {"filename": "https://shop.example/cart.min.js", "function": "pay",
                 "lineno": 2, "colno": 0, "in_app": true}
            ]}
        }]}
    });
    let before = rewrite_frames(&files, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["in_app"], json!(false), "out of the app either way");
    // The URL already made it a package for 0.41, so nothing changed there, and
    // the SDK's `true` is all 0.40 has to put back.
    assert!(
        before.in_0_41.is_empty(),
        "0.41 already said false: {:?}",
        before.in_0_41
    );
    let expected_0_40: Vec<_> = if sdk == json!(true) {
        vec![(
            "/exception/values/0/stacktrace/frames/0/in_app".to_string(),
            json!(true),
        )]
    } else {
        vec![]
    };
    assert_eq!(before.in_0_40, expected_0_40);
}

/// A listed source whose URL tells `is_in_app` nothing — a plain `https:` path,
/// as a Next.js server component's source is. 0.41 kept the SDK's value there,
/// so the list alone still has to put that value back.
#[rstest::rstest]
#[case::sdk_said_in_app(json!(true), true)]
#[case::sdk_said_not_in_app(json!(false), false)]
#[case::sdk_sent_nothing(serde_json::Value::Null, false)]
#[tokio::test]
async fn a_listed_source_with_an_unclassified_url_keeps_the_sdk_value(
    #[case] sdk: serde_json::Value,
    #[case] held_by_041: bool,
) {
    let map = json!({
        "version": 3,
        "sources": ["https://shop.example/src/bootstrap.ts", "https://shop.example/src/cart.ts"],
        "sourcesContent": ["runPage();", "throw new Error('test');"],
        "mappings": "AAAA;ACAA",
        "ignoreList": [0]
    });
    let files = BuildFiles {
        source_map: map.to_string(),
        minified_source: None,
    };
    let frame = |lineno: u64, in_app: &serde_json::Value| {
        let mut frame = json!({
            "filename": "https://shop.example/cart.min.js",
            "function": "f",
            "lineno": lineno,
            "colno": 0
        });
        if !in_app.is_null() {
            frame["in_app"] = in_app.clone();
        }
        frame
    };
    let mut event = json!({
        "platform": "javascript",
        "debug_meta": { "images": [{
            "type": "sourcemap",
            "code_file": "https://shop.example/cart.min.js",
            "debug_id": "abc123"
        }]},
        "exception": { "values": [{
            "type": "TypeError",
            "value": "boom",
            "stacktrace": { "frames": [
                frame(1, &sdk),
                frame(2, &json!(true))
            ]}
        }]}
    });
    let before = rewrite_frames(&files, 1, &mut event).await.unwrap();

    let bootstrap = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(bootstrap["in_app"], json!(false), "the list takes it out");

    // What 0.41 held for that frame, which is the SDK's value here.
    let expected_0_41: Vec<_> = if held_by_041 {
        vec![(
            "/exception/values/0/stacktrace/frames/0/in_app".to_string(),
            json!(true),
        )]
    } else {
        vec![]
    };
    assert_eq!(before.in_0_41, expected_0_41);
}
#[rstest::rstest]
#[case::dev_server(
    "javascript",
    "http://localhost:5173/node_modules/.vite/deps/react.js?v=1",
    true,
    false
)]
#[case::dev_server_app("javascript", "http://localhost:5173/src/cart.ts", true, true)]
#[case::native("javascript", "[native code]", true, false)]
#[case::node_builtin("node", "node:internal/timers", true, false)]
#[case::node_app("node", "/srv/shop/cart.js", true, true)]
#[case::react_native("javascript", "app:///main.jsbundle", false, true)]
#[case::not_javascript("python", "/srv/node_modules/tool.py", true, true)]
#[tokio::test]
async fn an_unmapped_frame_is_in_app_by_its_path(
    #[case] platform: &str,
    #[case] path: &str,
    #[case] sdk: bool,
    #[case] in_app: bool,
) {
    let mut event = json!({
        "platform": platform,
        "exception": { "values": [{ "stacktrace": { "frames": [
            { "filename": path, "function": "f", "lineno": 3, "in_app": sdk }
        ]}}]}
    });
    let before = rewrite_frames(&shop_files(), 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["in_app"], in_app);
    let changed = "/exception/values/0/stacktrace/frames/0/in_app".to_string();
    let expected = if sdk == in_app {
        vec![]
    } else {
        vec![(changed, json!(sdk))]
    };
    assert_eq!(
        before.in_0_40, expected,
        "the older grouping key needs the old value"
    );
}

// ---------------------------------------------------------------------------
// Columns
// ---------------------------------------------------------------------------

/// An SDK counts columns from 1 and a source map from 0. Firefox and Safari
/// put a call at its `(`, right before the first argument: here `f(a)`, from a
/// call on two lines.
#[rstest::rstest]
#[case::exception("exception")]
#[case::thread("threads")]
#[tokio::test]
async fn a_call_is_found_at_its_own_line_and_column(#[case] root: &str) {
    let files = BuildFiles {
        source_map: json!({
            "version": 3,
            "sources": ["src/pay.ts"],
            "sourcesContent": ["  charge(\n    card);"],
            "mappings": "AAAE,EACE"
        })
        .to_string(),
        minified_source: None,
    };
    let mut event = make_event("bundle.js", "abc123", 1, 2);
    event[root] = event["exception"].take();

    rewrite_frames(&files, 1, &mut event).await.unwrap();

    let frame = &event[root]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(
        (&frame["lineno"], &frame["colno"], &frame["context_line"]),
        (&json!(1), &json!(3), &json!("  charge("))
    );
}

/// The first column of a section belongs to it, and the one before does not.
#[rstest::rstest]
#[case(40, "src/b.ts")]
#[case(41, "src/c.ts")]
#[tokio::test]
async fn a_section_starts_at_its_own_column(#[case] colno: u64, #[case] source: &str) {
    let provider = FakeSourceMapProvider::with_data(make_index_sourcemap());
    let mut event = make_event("bundle.js", "abc123", 4, colno);

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["filename"], source);
}

/// Hermes counts bytecode offsets from 1 too: the second function starts at
/// offset 11.
#[rstest::rstest]
#[case(11, "foo")]
#[case(12, "bar")]
#[tokio::test]
async fn a_hermes_offset_counts_from_one(#[case] colno: u64, #[case] function: &str) {
    let map = json!({
        "version": 3,
        "sources": ["src/App.tsx"],
        "names": [],
        "mappings": "AAAA,WACA",
        "x_facebook_sources": [[{"names": ["foo", "bar"], "mappings": "AAA;ACC"}]]
    });
    let provider = FakeSourceMapProvider::with_data(map.to_string().into());
    let mut event = make_event("index.android.bundle", "abc123", 1, colno);

    rewrite_frames(&provider, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(frame["function"], function);
}

/// A frame can move to another file and out of the app at once: the older key
/// puts both back, and leaves the event as it was.
#[tokio::test]
async fn the_older_key_leaves_a_moved_frame_as_it_was() {
    let files = BuildFiles {
        source_map: json!({
            "version": 3,
            "sources": ["node_modules/list-kit/index.js", "src/cart.ts"],
            "mappings": "AAAA,CCAA"
        })
        .to_string(),
        minified_source: None,
    };
    let mut event = make_event("bundle.js", "abc123", 1, 1);
    event["platform"] = json!("javascript");
    let frame = &mut event["exception"]["values"][0]["stacktrace"]["frames"][0];
    frame["function"] = json!("pay");
    frame["in_app"] = json!(true);
    let mut before = rewrite_frames(&files, 1, &mut event).await.unwrap();
    let resolved = event.clone();
    let mut in_0_40 = event.clone();
    in_0_40["exception"]["values"][0]["stacktrace"]["frames"][0] = json!({
        "filename": "src/cart.ts", "function": "pay", "lineno": 1, "colno": 1, "in_app": true
    });

    let key = calculate_grouping_key_v3(&mut event, &mut before.in_0_40);

    assert_eq!(key, calculate_grouping_key(&in_0_40));
    assert_ne!(key, calculate_grouping_key(&resolved));
    assert_eq!(event, resolved);
}

/// A position before its line's first token belongs to none, as in Symbolicator:
/// it is not in the code the line above ends with. Up to 0.40 it was resolved
/// there, so the older key still is.
#[rstest::rstest]
#[case::before_the_first_token("AAAA;IACA", 3)]
#[case::a_line_without_tokens("AAAA;;AACA", 1)]
#[tokio::test]
async fn a_position_before_its_lines_first_token_stays_unmapped(
    #[case] mappings: &str,
    #[case] colno: u64,
) {
    let files = BuildFiles {
        source_map: json!({
            "version": 3,
            "sources": ["src/pay.ts"],
            "sourcesContent": ["charge(\ncard);"],
            "mappings": mappings
        })
        .to_string(),
        minified_source: None,
    };
    let mut event = make_event("bundle.js", "abc123", 2, colno);
    event["exception"]["values"][0]["stacktrace"]["frames"][0]["function"] = json!("pay");
    let sent = event.clone();
    let mut in_0_40 = event.clone();
    in_0_40["exception"]["values"][0]["stacktrace"]["frames"][0] = json!({
        "filename": "src/pay.ts", "function": "pay", "lineno": 1, "colno": 0,
        "context_line": "charge("
    });

    let mut before = rewrite_frames(&files, 1, &mut event).await.unwrap();

    assert_eq!(event, sent);
    assert_eq!(
        calculate_grouping_key_v3(&mut event, &mut before.in_0_40),
        calculate_grouping_key(&in_0_40)
    );
    assert_eq!(event, sent);
}

/// The first token of a line starts at its own column.
#[tokio::test]
async fn a_lines_first_token_is_found_at_its_column() {
    let files = BuildFiles {
        source_map: json!({
            "version": 3,
            "sources": ["src/pay.ts"],
            "mappings": "AAAA;IACA"
        })
        .to_string(),
        minified_source: None,
    };
    let mut event = make_event("bundle.js", "abc123", 2, 5);

    rewrite_frames(&files, 1, &mut event).await.unwrap();

    let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!((&frame["lineno"], &frame["colno"]), (&json!(2), &json!(1)));
}

// ---------------------------------------------------------------------------
// Function names
// ---------------------------------------------------------------------------

fn functions(event: &serde_json::Value) -> Vec<&str> {
    let frames = &event["exception"]["values"][0]["stacktrace"]["frames"];
    let frames = frames.as_array().unwrap().iter();
    frames.map(|f| f["function"].as_str().unwrap()).collect()
}

#[tokio::test]
async fn a_frame_has_the_name_of_the_function_it_stopped_in() {
    let mut event = shop_event();

    rewrite_frames(&shop_files(), 1, &mut event).await.unwrap();

    assert_eq!(
        functions(&event),
        [
            "?",
            "openShop",
            "handlers.checkout",
            "Cart.total",
            "exports.eachItem",
            "visit",
            "priceOf",
        ]
    );
}

/// Without the minified file there is no telling the function, and the SDK's
/// name is at least of the right one.
#[tokio::test]
async fn a_frame_keeps_the_sdks_name_without_the_minified_file() {
    let mut files = shop_files();
    files.minified_source = None;
    let mut event = shop_event();
    let sent = event.clone();

    rewrite_frames(&files, 1, &mut event).await.unwrap();

    assert_eq!(functions(&event), functions(&sent));
}

/// Not even the ones that say little, or that would be written another way had
/// they come from the minified file.
#[rstest::rstest]
#[case("foo.foo.foo")]
#[case("$async$load$0")]
#[case("<anonymous>")]
#[tokio::test]
async fn any_name_of_the_sdk_is_kept_without_the_minified_file(#[case] name: &str) {
    let files = BuildFiles {
        source_map: json!({
            "version": 3, "sources": ["src/a.ts"], "names": ["called"], "mappings": "AAAAA,IAAAA"
        })
        .to_string(),
        minified_source: None,
    };
    let mut event = make_event("bundle.js", "abc123", 1, 1);
    let frame = |colno: u64| json!({"filename": "bundle.js", "function": name, "lineno": 1, "colno": colno});
    event["exception"]["values"][0]["stacktrace"]["frames"] = json!([frame(1), frame(5)]);

    rewrite_frames(&files, 1, &mut event).await.unwrap();

    assert_eq!(functions(&event), [name, name]);
}

/// The code Dart generates is told by the minified file. A name of the SDK for
/// code outside its functions is not.
#[tokio::test]
async fn an_sdk_name_that_looks_like_darts_is_kept() {
    let files = BuildFiles {
        source_map: json!({
            "version": 3, "sources": ["lib/main.dart"], "names": ["called"], "mappings": "AAAAA"
        })
        .to_string(),
        minified_source: Some("g();1/2".to_string()),
    };
    let mut event = make_event("bundle.js", "abc123", 1, 5);
    event["exception"]["values"][0]["stacktrace"]["frames"][0]["function"] = json!("$async$load$0");

    rewrite_frames(&files, 1, &mut event).await.unwrap();

    assert_eq!(functions(&event), ["$async$load$0"]);
}

/// Turbopack writes a section for each module.
#[tokio::test]
async fn an_index_map_with_many_sections_is_read_in_time() {
    const SECTIONS: usize = 100_000;
    let code = "function a(){1/2}";
    let sections = (0..SECTIONS).map(|index| {
        json!({
            "offset": {"line": 0, "column": index * code.len()},
            "map": {"version": 3, "sources": ["src/a.ts"], "names": [format!("f{index}")], "mappings": "AAAA,SAASA"}
        })
    });
    let map = json!({"version": 3, "sections": sections.collect::<Vec<_>>()});
    let started = std::time::Instant::now();

    let stop = ((SECTIONS - 1) * code.len() + 14) as u64;
    let names = resolved(map, &code.repeat(SECTIONS), &[14, stop]).await;

    assert_eq!(names, ["f0", "f99999"]);
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}

/// The name of a frame the SDK calls `sdk`, stopped at the `stop` of a file
/// whose map renames nothing.
async fn function_at_stop(minified: &str) -> String {
    let files = BuildFiles {
        source_map: IDENTITY_MAP.to_string(),
        minified_source: Some(minified.to_string()),
    };
    let before = &minified[..minified.find("stop").unwrap()];
    // The line breaks browsers count.
    let before = before.replace("\r\n", "\n");
    let lines: Vec<&str> = before.split(['\n', '\r', '\u{2028}', '\u{2029}']).collect();
    let line = lines.len() as u64;
    let column = lines[lines.len() - 1].encode_utf16().count() as u64 + 1;
    let mut event = make_event("bundle.js", "abc123", line, column);
    event["exception"]["values"][0]["stacktrace"]["frames"][0]["function"] = json!("sdk");
    rewrite_frames(&files, 1, &mut event).await.unwrap();
    functions(&event)[0].to_string()
}

const IDENTITY_MAP: &str = r#"{"version":3,"sources":["src/a.ts"],"mappings":"AAAA;AACA"}"#;

#[tokio::test]
async fn code_is_in_the_innermost_function_around_it() {
    assert_eq!(function_at_stop("function f(){stop}").await, "f");
    assert_eq!(
        function_at_stop("const a={b(){f(()=>1);stop}}").await,
        "a.b"
    );
    assert_eq!(function_at_stop("function f(){}stop").await, "sdk");
}

/// Following such a file by recursion would overflow the stack and take the
/// server down.
#[rstest::rstest]
#[case::brackets("[", "]")]
#[case::functions("()=>{", "}")]
#[case::templates("`${", "}`")]
#[tokio::test]
async fn deeply_nested_code_leaves_the_sdks_name(#[case] open: &str, #[case] close: &str) {
    const LEVELS: usize = 200_000;
    let nested = format!("{}1{}", open.repeat(LEVELS), close.repeat(LEVELS));
    let minified = format!("function f(){{stop}}{nested}");
    assert_eq!(function_at_stop(&minified).await, "sdk");
    assert_eq!(function_at_stop("function f(){stop}").await, "f");
}

/// The position of a frame counts every line break JavaScript has.
#[rstest::rstest]
#[case::unix("\n")]
#[case::windows("\r\n")]
#[case::carriage_return("\r")]
#[case::line_separator("\u{2028}")]
#[case::paragraph_separator("\u{2029}")]
#[tokio::test]
async fn every_line_break_counts(#[case] line_break: &str) {
    let minified = format!("function e(){{1;{line_break}function f(){{stop}}function g(){{1}}}}");
    assert_eq!(function_at_stop(&minified).await, "f");
}

/// Columns count UTF-16 units.
#[tokio::test]
async fn text_outside_ascii_does_not_move_a_function() {
    let minified = "a('\u{1f600}\u{e9}\u{4e2d}');function f(){stop}function g(){1}";
    assert_eq!(function_at_stop(minified).await, "f");
}

/// Code before its line's first token is unmapped, whatever function it is in.
#[tokio::test]
async fn an_unmapped_frame_keeps_the_sdks_name() {
    let map = json!({"version": 3, "sources": ["src/a.ts"], "mappings": "eAAA"});
    let names = resolved(map, "function f(){1/2;3/4}", &[14, 18]).await;
    assert_eq!(names, ["sdk", "f"]);
}

#[tokio::test]
async fn a_file_that_is_not_javascript_leaves_the_sdks_name() {
    assert_eq!(function_at_stop("<!doctype html><p>stop").await, "sdk");
}

/// Frames of `bundle.js`, on line 1 at these columns, resolved with a build's
/// files. The SDK calls every function `sdk`.
async fn resolved(source_map: serde_json::Value, minified: &str, columns: &[u64]) -> Vec<String> {
    let files = BuildFiles {
        source_map: source_map.to_string(),
        minified_source: Some(minified.to_string()),
    };
    let mut event = make_event("bundle.js", "abc123", 1, 1);
    let frames = columns.iter().map(
        |colno| json!({"filename": "bundle.js", "function": "sdk", "lineno": 1, "colno": colno}),
    );
    event["exception"]["values"][0]["stacktrace"]["frames"] = frames.collect();
    rewrite_frames(&files, 1, &mut event).await.unwrap();
    functions(&event).into_iter().map(String::from).collect()
}

#[tokio::test]
async fn an_index_map_names_the_functions_of_each_section() {
    let section = |column: u32, name: &str| {
        json!({
            "offset": {"line": 0, "column": column},
            "map": {"version": 3, "sources": ["src/a.ts"], "names": [name], "mappings": "AAAA,SAASA"}
        })
    };
    let map = json!({"version": 3, "sections": [section(0, "first"), section(18, "second")]});
    let names = resolved(map, "function a(){1/2;}function b(){1/2;}", &[14, 32]).await;
    assert_eq!(names, ["first", "second"]);
}

/// Some generators put a name right after the identifier.
#[tokio::test]
async fn a_name_can_be_on_the_token_after_the_function() {
    let map = json!({
        "version": 3, "sources": ["src/a.ts"], "names": ["original"], "mappings": "AAAA,SAAA,CAAAA"
    });
    let names = resolved(map, "function a(){1/2;}", &[14]).await;
    assert_eq!(names, ["original"]);
}

/// TypeScript puts a function's name on its `function`.
#[tokio::test]
async fn a_name_can_be_on_the_token_before_the_function() {
    let map = json!({
        "version": 3, "sources": ["src/a.ts"], "names": ["original"], "mappings": "AAAAA,SAAA"
    });
    let names = resolved(map, "function a(){1/2;}", &[14]).await;
    assert_eq!(names, ["original"]);
}

/// webpack's own functions say nothing, and what their caller calls does.
#[rstest::rstest]
#[case::anonymous("(()=>{1/2})")]
#[case::require("function __webpack_require__(){1/2}")]
#[case::modules("var __webpack_modules__={},b=__webpack_modules__=()=>{1/2}")]
#[tokio::test]
async fn a_function_without_a_name_has_the_one_its_caller_calls(#[case] callee: &str) {
    // The caller's token, at column 0, is named.
    let minified = format!("g();{callee}");
    let map = json!({
        "version": 3, "sources": ["src/a.ts"], "names": ["called"], "mappings": "AAAAA,IAAA"
    });
    let stop = minified.find("1/2").unwrap() as u64 + 1;
    let names = resolved(map.clone(), &minified, &[1, stop]).await;
    assert_eq!(names, ["sdk", "called"]);
    assert_eq!(resolved(map, &minified, &[stop]).await, ["sdk"]);
}

#[tokio::test]
async fn an_unmapped_frame_does_not_pass_on_its_callers_name() {
    let map = json!({
        "version": 3, "sources": ["src/a.ts"], "names": ["called"], "mappings": "IAAAA,IAAA"
    });
    let minified = "1/2;g();(()=>{1/2})";
    let names = resolved(map.clone(), minified, &[5, 15]).await;
    assert_eq!(names, ["sdk", "called"]);
    let names = resolved(map, minified, &[5, 1, 15]).await;
    assert_eq!(names, ["sdk", "sdk", "sdk"]);
}

#[tokio::test]
async fn an_unmapped_frame_does_not_pass_on_the_name_of_another_line() {
    let files = BuildFiles {
        source_map: json!({
            "version": 3, "sources": ["src/a.ts"], "names": ["above"],
            "mappings": "AAAAA;IAAA,IAAA"
        })
        .to_string(),
        minified_source: Some("g();\n1/2;g();(()=>{1/2})".to_string()),
    };
    let mut event = make_event("bundle.js", "abc123", 2, 1);
    let frame = |colno: u64| json!({"filename": "bundle.js", "function": "sdk", "lineno": 2, "colno": colno});
    event["exception"]["values"][0]["stacktrace"]["frames"] = json!([frame(1), frame(15)]);

    rewrite_frames(&files, 1, &mut event).await.unwrap();

    assert_eq!(functions(&event), ["sdk", "sdk"]);
}

#[tokio::test]
async fn a_function_ends_after_its_last_character() {
    let map = json!({"version": 3, "sources": ["src/a.ts"], "mappings": "AAAA"});
    let names = resolved(map, "var g=()=>x;1", &[11, 12]).await;
    assert_eq!(names, ["g", "sdk"]);
}

/// Hermes stops at a bytecode offset, which is no place in the JavaScript.
#[tokio::test]
async fn a_hermes_frame_is_not_looked_up_in_the_minified_file() {
    let map = json!({
        "version": 3, "sources": ["src/a.ts"], "names": [], "mappings": "AAAA",
        "x_facebook_sources": [null]
    });
    let names = resolved(map, "function wrong(){1/2}", &[18]).await;
    assert_eq!(names, ["sdk"]);
}

/// A name the source map has makes a function's only when its identifier is
/// there, not when it is of the code before.
#[tokio::test]
async fn a_name_further_to_the_left_is_of_something_else() {
    let map = json!({
        "version": 3, "sources": ["src/a.ts"], "names": ["other"], "mappings": "AAAAA"
    });
    let names = resolved(map, "x(1);function a(){1/2}", &[19]).await;
    assert_eq!(names, ["a"]);
}

/// `#o` is `#secret` in some maps and `secret` in others.
#[rstest::rstest]
#[case("#secret")]
#[case("secret")]
#[tokio::test]
async fn a_private_name_has_one_hash(#[case] original: &str) {
    let map = json!({
        "version": 3, "sources": ["src/a.ts"], "names": [original], "mappings": "AAAA,QAAAA,EAAA"
    });
    let names = resolved(map, "class A{#o(){1/2}}", &[14]).await;
    assert_eq!(names, ["A.#secret"]);
}

/// Dart's compiler names a function on its last character, and calls the body
/// of an async one after the code it generates.
#[tokio::test]
async fn a_dart_function_has_its_own_name() {
    let map = json!({
        "version": 3, "sources": ["lib/main.dart"], "names": ["Counter.increment"],
        "mappings": "AAAA,gBAAAA,CAAA"
    });
    let names = resolved(map, "function a(){1/2}", &[14]).await;
    assert_eq!(names, ["Counter.increment"]);

    let map = json!({
        "version": 3, "sources": ["lib/main.dart"], "names": ["load"],
        "mappings": "AAAA,yBAAA"
    });
    let names = resolved(map, "function $async$load$0(){1/2}", &[26]).await;
    assert_eq!(names, ["$async$load$0"], "the token there has no name");
    let map = json!({
        "version": 3, "sources": ["lib/main.dart"], "names": ["load"], "mappings": "AAAA,yBAAAA"
    });
    let names = resolved(map, "function $async$load$0(){1/2}", &[26]).await;
    assert_eq!(names, ["load"]);
}

/// The last character of `a=>a` is a name, but not the function's.
#[tokio::test]
async fn an_arrow_function_is_not_named_after_what_it_returns() {
    let map = json!({
        "version": 3, "sources": ["src/a.ts"], "names": ["item"], "mappings": "AAAA,SAAAA,CAAA"
    });
    let names = resolved(map, "var g=a=>a;", &[10]).await;
    assert_eq!(names, ["g"]);
}

/// The name on the last character of a function is its own only when the code
/// after it has a token of its own.
#[rstest::rstest]
#[case::nothing_after("AAAA,gBAAAA")]
#[case::further_to_the_left("AAAA,aAAAA,IAAA")]
#[tokio::test]
async fn a_name_near_the_end_of_a_function_is_not_its_own(#[case] mappings: &str) {
    let map = json!({
        "version": 3, "sources": ["src/a.ts"], "names": ["other"], "mappings": mappings
    });
    let names = resolved(map, "function a(){1/2}", &[14]).await;
    assert_eq!(names, ["a"]);
}

#[tokio::test]
async fn a_name_on_the_line_before_is_of_something_else() {
    let files = BuildFiles {
        source_map: json!({
            "version": 3, "sources": ["src/a.ts"], "names": ["other"], "mappings": "WAAAA;aAAA"
        })
        .to_string(),
        minified_source: Some("x(1);;;;;;;y\nfunction a(){1/2}".to_string()),
    };
    let mut event = make_event("bundle.js", "abc123", 2, 14);

    rewrite_frames(&files, 1, &mut event).await.unwrap();

    assert_eq!(functions(&event), ["a"]);
}

/// Every method repeats the name of its class, so a small file could make names
/// that fill the memory.
#[tokio::test]
async fn names_that_take_too_much_leave_the_sdks_name() {
    let class = "A".repeat(1024 * 1024);
    let minified = |methods: usize| {
        format!(
            "function f(){{stop}}class {class}{{{}}}",
            "a(){}".repeat(methods)
        )
    };
    assert_eq!(function_at_stop(&minified(10)).await, "f");
    assert_eq!(function_at_stop(&minified(40)).await, "sdk");
}

/// Browsers name some functions `<anonymous>`, which is no name.
#[tokio::test]
async fn an_anonymous_frame_outside_functions_has_the_name_its_caller_calls() {
    let files = BuildFiles {
        source_map: json!({
            "version": 3, "sources": ["src/a.ts"], "names": ["called"], "mappings": "AAAAA,IAAA"
        })
        .to_string(),
        minified_source: Some("g();1/2".to_string()),
    };
    let mut event = make_event("bundle.js", "abc123", 1, 1);
    let frame = |colno: u64| json!({"filename": "bundle.js", "function": "<anonymous>", "lineno": 1, "colno": colno});
    event["exception"]["values"][0]["stacktrace"]["frames"] = json!([frame(1), frame(5)]);

    rewrite_frames(&files, 1, &mut event).await.unwrap();

    assert_eq!(functions(&event), ["<anonymous>", "called"]);
}

/// The same cases as Symbolicator's `fold_function_name`.
#[rstest::rstest]
#[case("foo", "foo")]
#[case("foo.foo", "foo.foo")]
#[case("foo.foo.foo", "{foo#2}.foo")]
#[case("bar.foo.foo", "bar.foo.foo")]
#[case("bar.foo.foo.foo", "bar.{foo#2}.foo")]
#[case("bar.foo.foo.onError", "bar.{foo#2}.onError")]
#[case("bar.bar.bar.foo.foo.onError", "{bar#3}.{foo#2}.onError")]
#[case("bar.foo.foo.bar.bar.onError", "bar.{foo#2}.{bar#2}.onError")]
#[tokio::test]
async fn repeated_names_are_folded(#[case] name: &str, #[case] folded: &str) {
    let map = json!({
        "version": 3, "sources": ["src/a.ts"], "names": [name], "mappings": "AAAA,SAAAA"
    });
    let names = resolved(map, "function a(){1/2}", &[14]).await;
    assert_eq!(names, [folded]);
}
