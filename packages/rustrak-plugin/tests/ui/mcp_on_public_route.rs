use rustrak_plugin::prelude::*;

#[post("/hit", public, mcp = "Record a hit")]
fn hit() -> NoContent {
    NoContent
}

fn main() {}
