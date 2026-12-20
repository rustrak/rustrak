use rustrak_plugin::prelude::*;

#[post("/stats", mcp = "Read the stats")]
fn stats() -> NoContent {
    NoContent
}

fn main() {}
