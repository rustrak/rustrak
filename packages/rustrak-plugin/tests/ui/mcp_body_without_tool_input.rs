use rustrak_plugin::prelude::*;
// Renamed on import: the body is still found by its type.
use rustrak_plugin::Json as Body;

#[derive(serde::Deserialize)]
struct Search {
    text: String,
}

#[post("/search", requires = "stats:read", mcp = "Search the stats")]
fn search(body: Body<Search>) -> NoContent {
    let _ = body.0.text;
    NoContent
}

fn main() {}
