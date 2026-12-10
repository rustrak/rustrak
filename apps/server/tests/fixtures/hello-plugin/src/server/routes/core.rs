use rustrak_plugin::events::{Issue, Project};
use rustrak_plugin::issues::{
    Changes, Event, IssueFilter, IssuePage, IssueQuery, Priority, StatusChange,
};
use rustrak_plugin::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct Op {
    pub op: String,
    #[serde(default)]
    pub issue: String,
    pub project: Option<i64>,
    pub text: Option<String>,
    /// For `list`: `resolved`, `all`, or the default.
    pub filter: Option<String>,
    pub per_page: Option<u32>,
}

/// What an op answered, for the test to read.
#[derive(Serialize)]
#[serde(untagged)]
pub enum Answer {
    Issue(Issue),
    Page(IssuePage),
    Event(Option<Event>),
    Project(Project),
    Projects(Vec<Project>),
    Done {},
}

/// Runs one call on Rustrak's data, named by `op`: proves each reaches the
/// core, as the person calling this route.
#[post("/core")]
fn run(ctx: &Ctx, op: Json<Op>) -> Result<Json<Answer>> {
    Ok(Json(call(ctx, op.0)?))
}

pub fn call(ctx: &Ctx, op: Op) -> Result<Answer> {
    let issues = ctx.issues();
    let id = op.issue.as_str();
    let text = op.text.as_deref().unwrap_or_default();
    Ok(match op.op.as_str() {
        "get" => Answer::Issue(issues.get(id)?),
        "resolve" => Answer::Issue(issues.resolve(id)?),
        "ignore" => Answer::Issue(issues.ignore(id)?),
        "reopen" => Answer::Issue(issues.reopen(id)?),
        "priority-high" => Answer::Issue(issues.set_priority(id, Priority::High)?),
        "resolve-in-next-release" => Answer::Issue(issues.update(
            id,
            Changes {
                status: Some(StatusChange::ResolvedInNextRelease),
                ..Changes::default()
            },
        )?),
        "assign" => Answer::Issue(issues.assign(id, text)?),
        "unassign" => Answer::Issue(issues.unassign(id)?),
        "comment" => {
            issues.comment(id, text)?;
            Answer::Done {}
        }
        "latest-event" => Answer::Event(issues.latest_event(id)?),
        "list" => Answer::Page(
            issues.list(
                op.project
                    .or(ctx.project_id())
                    .unwrap_or_default(),
                &IssueQuery {
                    filter: op.filter.as_deref().map(|f| match f {
                        "resolved" => IssueFilter::Resolved,
                        "all" => IssueFilter::All,
                        _ => IssueFilter::Open,
                    }),
                    per_page: op.per_page,
                    ..IssueQuery::default()
                },
            )?,
        ),
        "project" => Answer::Project(ctx.projects().get(op.project.unwrap_or_default())?),
        "projects" => Answer::Projects(ctx.projects().list()?),
        other => return Err(Error::BadRequest(format!("no op {other}"))),
    })
}
