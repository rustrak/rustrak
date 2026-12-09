use rustrak_plugin::events::ReleaseEvent;
use rustrak_plugin::prelude::*;

use crate::models::received;

/// Fails every release whose version starts with "fail": proves a failed
/// event is retried, then dropped, without holding back the others.
#[on_event("release.created")]
fn created(ctx: &Ctx, event: Json<ReleaseEvent>, body: Body) -> Result<()> {
    if event.0.release.version.starts_with("trap") {
        panic!("trapping on purpose");
    }
    if event.0.release.version.starts_with("fail") {
        return Err(Error::Internal("failing on purpose".into()));
    }
    received::record(ctx, "release.created", &body.text())
}
