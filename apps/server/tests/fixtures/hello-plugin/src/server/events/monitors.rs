use rustrak_plugin::events::MonitorEvent;
use rustrak_plugin::prelude::*;

use crate::models::received;

/// Reads the data with the SDK's types: proves they match what Rustrak sends.
#[on_event("monitor.failed")]
fn failed(ctx: &Ctx, event: Json<MonitorEvent>, body: Body) -> Result<()> {
    if event.0.monitor.slug.is_empty() {
        return Err(Error::Internal("no monitor".into()));
    }
    received::record(ctx, "monitor.failed", &body.text())
}
