#![deny(unused)]
// An event handler compiles natively too, the `rustrak:events` section being
// the component's alone.
use rustrak_plugin::events::IssueEvent;
use rustrak_plugin::prelude::*;

#[on_event("issue.created")]
fn created(ctx: &Ctx, event: Json<IssueEvent>) -> Result<()> {
    ctx.event_id().ok_or(Error::NotFound)?;
    event.0.issue.short_id.is_empty().then_some(()).ok_or(Error::NotFound)
}

#[on_event("monitor.failed")]
fn failed() -> Result<()> {
    Ok(())
}

fn main() {}
