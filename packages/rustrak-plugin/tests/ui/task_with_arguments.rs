use rustrak_plugin::prelude::*;

#[task("@hourly")]
fn sweep(_ctx: &Ctx, _body: Body) -> Result<()> {
    Ok(())
}

fn main() {}
