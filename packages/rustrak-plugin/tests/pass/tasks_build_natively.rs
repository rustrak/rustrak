#![deny(unused)]
// A task compiles natively too, the `rustrak:tasks` section being the
// component's alone.
use rustrak_plugin::prelude::*;

#[task("*/5 * * * *")]
fn sweep(ctx: &Ctx) -> Result<()> {
    ctx.scheduled_at().ok_or(Error::NotFound)?;
    Ok(())
}

#[task("@daily")]
fn daily() -> Result<()> {
    Ok(())
}

#[task(setting = "schedule")]
fn configurable() -> Result<()> {
    Ok(())
}

#[derive(serde::Deserialize, serde::Serialize)]
struct Report {
    to: String,
}

#[job]
fn send(ctx: &Ctx, report: Json<Report>) -> Result<()> {
    ctx.enqueue_after(std::time::Duration::from_secs(60), "send", &report.0)
}

#[job]
fn ping() -> Result<()> {
    Ok(())
}

fn main() {}
