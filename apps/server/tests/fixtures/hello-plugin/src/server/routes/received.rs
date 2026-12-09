use rustrak_plugin::prelude::*;

use crate::Perm;
use crate::models::received::{self, Received};

#[get("/received", requires = Perm::Stats.read())]
fn list(ctx: &Ctx) -> Result<Json<Vec<Received>>> {
    Ok(Json(received::all(ctx)?))
}
