use rustrak_plugin::prelude::*;
// Renamed on import: the check is on the type, not its name.
use rustrak_plugin::Query as Params;

#[derive(serde::Deserialize)]
struct Page {
    page: u32,
}

#[post("/stats", requires = "stats:read", mcp = "Read the stats")]
fn stats(page: Params<Page>) -> NoContent {
    let _ = page.0.page;
    NoContent
}

fn main() {}
