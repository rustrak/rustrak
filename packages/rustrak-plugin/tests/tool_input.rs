//! The JSON Schema `#[derive(ToolInput)]` writes at compile time, which
//! Rustrak hands MCP clients as a tool's arguments.

use rustrak_plugin::ToolInput;
use serde::Deserialize;
use serde_json::{Value, json};

fn schema<T: ToolInput>() -> Value {
    serde_json::from_str(&format!("{{{}}}", T::SCHEMA)).unwrap()
}

#[allow(dead_code)]
#[derive(Deserialize, ToolInput)]
#[serde(deny_unknown_fields)]
struct Range {
    /// From, in seconds.
    from: u64,
    to: Option<u64>,
}

#[allow(dead_code)]
#[derive(Deserialize, ToolInput)]
#[serde(rename_all = "camelCase")]
struct Query {
    /// The report's "name".
    report_name: String,
    #[serde(default)]
    limit: i32,
    ratio: Option<f64>,
    exact: bool,
    tags: Vec<String>,
    /// When.
    range: Range,
    ranges: Option<Vec<Range>>,
    #[serde(rename = "extra")]
    anything: serde_json::Value,
}

#[test]
fn a_struct_reads_as_an_object_of_its_fields() {
    assert_eq!(
        schema::<Query>(),
        json!({
            "type": "object",
            "properties": {
                "reportName": {"description": "The report's \"name\".", "type": "string"},
                "limit": {"type": "integer"},
                "ratio": {"type": "number"},
                "exact": {"type": "boolean"},
                "tags": {"type": "array", "items": {"type": "string"}},
                "range": {
                    "description": "When.",
                    "type": "object",
                    "properties": {
                        "from": {"description": "From, in seconds.", "type": "integer", "minimum": 0},
                        "to": {"type": "integer", "minimum": 0}
                    },
                    "required": ["from"],
                    "additionalProperties": false
                },
                "ranges": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "from": {"description": "From, in seconds.", "type": "integer", "minimum": 0},
                            "to": {"type": "integer", "minimum": 0}
                        },
                        "required": ["from"],
                        "additionalProperties": false
                    }
                },
                "extra": {}
            },
            "required": ["reportName", "exact", "tags", "range", "extra"]
        })
    );
}

#[allow(dead_code)]
#[derive(Deserialize, ToolInput)]
struct Empty {}

#[test]
fn a_struct_with_no_fields_takes_any_object() {
    assert_eq!(
        schema::<Empty>(),
        json!({"type": "object", "properties": {}, "required": []})
    );
}

#[allow(dead_code)]
#[derive(Deserialize, ToolInput)]
#[serde(rename_all = "camelCase")]
struct Edges {
    _leading_underscore: String,
    /// Each one may be null.
    slots: Vec<Option<u32>>,
}

#[test]
fn names_follow_serde_and_null_items_stay_null() {
    assert_eq!(
        schema::<Edges>(),
        json!({
            "type": "object",
            "properties": {
                "leadingUnderscore": {"type": "string"},
                "slots": {
                    "description": "Each one may be null.",
                    "type": "array",
                    "items": {"anyOf": [{"type": "integer", "minimum": 0}, {"type": "null"}]}
                }
            },
            "required": ["leadingUnderscore", "slots"]
        })
    );
}
