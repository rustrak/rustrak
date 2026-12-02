use rustrak_plugin::prelude::*;

#[task("@daily", setting = "schedule")]
fn sweep() -> Result<()> {
    Ok(())
}

fn main() {}
