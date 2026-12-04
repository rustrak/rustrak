use rustrak_plugin::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
struct Queue {
    job: String,
    path: String,
    #[serde(default)]
    delay: u32,
}

#[derive(Serialize)]
struct Payload {
    path: String,
}

/// Queues `job` with `path`, `delay` seconds from now.
#[post("/later")]
fn later(ctx: &Ctx, q: Json<Queue>) -> Result<NoContent> {
    let payload = Payload { path: q.0.path };
    ctx.enqueue_after(std::time::Duration::from_secs(q.0.delay.into()), &q.0.job, &payload)?;
    Ok(NoContent)
}
