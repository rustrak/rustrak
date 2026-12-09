use rustrak_plugin::prelude::*;

#[on_event("issue.deleted")]
fn deleted(_ctx: &Ctx) -> Result<()> {
    Ok(())
}

fn main() {}
