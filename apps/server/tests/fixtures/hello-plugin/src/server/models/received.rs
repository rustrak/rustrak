//! The core events hello was delivered, kept so tests can read them back.

use rustrak_plugin::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub struct Received {
    pub id: String,
    pub kind: String,
    pub project_id: Option<i64>,
    pub data: String,
    pub deliveries: i64,
}

/// Records the event `ctx` carries, `data` as it came: one row per event
/// id, counting each delivery.
pub fn record(ctx: &Ctx, kind: &str, data: &str) -> Result<()> {
    let id = ctx
        .event_id()
        .ok_or_else(|| Error::Internal("not an event".into()))?;
    ctx.db().execute(
        "INSERT INTO received (id, kind, project_id, data) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (id) DO UPDATE SET deliveries = deliveries + 1",
        params![id, kind, ctx.project_id(), data],
    )?;
    Ok(())
}

pub fn all(ctx: &Ctx) -> Result<Vec<Received>> {
    Ok(ctx.db().query(
        "SELECT id, kind, project_id, data, deliveries FROM received ORDER BY rowid",
        params![],
    )?)
}
