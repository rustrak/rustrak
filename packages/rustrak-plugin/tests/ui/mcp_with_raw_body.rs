use rustrak_plugin::prelude::*;

#[derive(serde::Deserialize, ToolInput)]
struct Search {
    text: String,
}

// The tool's schema is its Json body's: a raw body beside it would hide it.
#[post("/search", requires = "stats:read", mcp = "Search the stats")]
fn search(raw: Body, input: Json<Search>) -> NoContent {
    let _ = (raw.text(), input.0.text);
    NoContent
}

fn main() {}
