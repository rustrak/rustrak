use rustrak_plugin::prelude::*;
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Later {
    pub path: String,
}

/// Records a hit after the request that queued it: proves a job runs in the
/// project it was queued from, with its payload.
#[job]
fn record(ctx: &Ctx, later: Json<Later>) -> Result<()> {
    ctx.db().execute(
        "INSERT INTO hits (project_id, path) VALUES (?1, ?2)",
        params![ctx.project()?, later.0.path],
    )?;
    Ok(())
}

/// Fails every time: proves a job is retried, then dropped.
#[job]
fn flaky() -> Result<()> {
    Err(Error::Internal("flaky on purpose".into()))
}
