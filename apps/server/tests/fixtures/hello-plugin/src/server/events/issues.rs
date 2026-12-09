use rustrak_plugin::prelude::*;

use crate::models::received;

/// Keeps the data as it came, so tests read the exact payload.
#[on_event("issue.created")]
fn created(ctx: &Ctx, body: Body) -> Result<()> {
    received::record(ctx, "issue.created", &body.text())
}

#[on_event("issue.unresolved")]
fn unresolved(ctx: &Ctx, body: Body) -> Result<()> {
    received::record(ctx, "issue.unresolved", &body.text())
}
