use rustrak_plugin::prelude::*;

#[post("/stats", requires = "stats:read", mcp = " ")]
fn stats() -> NoContent {
    NoContent
}

fn main() {}
