use rustrak_plugin::prelude::*;

#[get("/stats", requires = "stats:read", mcp = "Read the stats")]
fn stats() -> NoContent {
    NoContent
}

fn main() {}
