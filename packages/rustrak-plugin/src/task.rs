use crate::__private::bindings::Request;
use crate::__private::{JobDef, TaskDef};
use crate::ctx::Ctx;
use crate::http::Error;

/// Runs the task `name`, found among the `#[task]` functions, for `slot`.
pub(crate) fn run(name: &str, scheduled_at: i64) -> Result<(), String> {
    let task = inventory::iter::<TaskDef>
        .into_iter()
        .find(|t| t.name == name)
        .ok_or_else(|| format!("no task {name}"))?;
    let ctx = Ctx {
        request: empty(Vec::new(), None),
        scheduled_at: Some(scheduled_at),
    };
    (task.run)(&ctx).map_err(reason)
}

/// Runs the job `name`, found among the `#[job]` functions. Its payload is
/// the request's body, so `Json<T>` reads it as it reads a route's.
pub(crate) fn run_job(name: &str, payload: String, project_id: Option<u64>) -> Result<(), String> {
    let job = inventory::iter::<JobDef>
        .into_iter()
        .find(|j| j.name == name)
        .ok_or_else(|| format!("no job {name}"))?;
    let ctx = Ctx {
        request: empty(payload.into_bytes(), project_id),
        scheduled_at: None,
    };
    (job.run)(&ctx).map_err(reason)
}

/// A request that came from no one: what a task or a job's `Ctx` holds.
fn empty(body: Vec<u8>, project_id: Option<u64>) -> Request {
    Request {
        method: String::new(),
        path: String::new(),
        query: String::new(),
        headers: Vec::new(),
        body,
        project_id,
        client_ip: None,
    }
}

/// Why a task or a job failed, for Rustrak's log.
fn reason(e: Error) -> String {
    match e {
        Error::BadRequest(m) | Error::Internal(m) | Error::Unavailable(m) => m,
        Error::Forbidden => "Forbidden".into(),
        Error::NotFound => "Not found".into(),
    }
}
