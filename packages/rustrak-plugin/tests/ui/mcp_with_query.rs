use rustrak_plugin::prelude::*;

#[derive(serde::Deserialize)]
struct Page {
    page: u32,
}

#[post("/stats", requires = "stats:read", mcp = "Read the stats")]
fn stats(page: Query<Page>) -> NoContent {
    let _ = page.0.page;
    NoContent
}

fn main() {}
