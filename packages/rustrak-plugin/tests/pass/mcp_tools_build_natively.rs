#![deny(unused)]
// A plugin's own unit tests build it natively: its MCP tools must compile
// there too, on macOS included, whose sections need a `segment,section` name.
use rustrak_plugin::prelude::*;

#[derive(serde::Deserialize, ToolInput)]
struct Search {
    /// What to look for.
    text: String,
}

#[post("/search", requires = "stats:read", mcp = "Search the stats")]
fn search(body: Json<Search>) -> Json<String> {
    Json(body.0.text)
}

#[post("/count", instance, requires = "stats:read", mcp = "Count everything")]
fn count() -> NoContent {
    NoContent
}

fn main() {}
