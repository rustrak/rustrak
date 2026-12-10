use rustrak_plugin::events::IssueEvent;
use rustrak_plugin::prelude::*;

use crate::models::received;

/// Keeps the data as it came, so tests read the exact payload. Resolves an
/// issue whose message asks for it: proves a plugin acts on its own.
#[on_event("issue.created")]
fn created(ctx: &Ctx, body: Body) -> Result<()> {
    received::record(ctx, "issue.created", &body.text())?;
    let event: IssueEvent =
        serde_json::from_str(&body.text()).map_err(|e| Error::BadRequest(e.to_string()))?;
    if event.issue.value.contains("auto-resolve") {
        ctx.issues().resolve(&event.issue.id)?;
    }
    Ok(())
}

#[on_event("issue.unresolved")]
fn unresolved(ctx: &Ctx, body: Body) -> Result<()> {
    received::record(ctx, "issue.unresolved", &body.text())
}
