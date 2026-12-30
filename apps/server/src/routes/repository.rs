//! Shared project and issue checks for repository integrations.
use crate::{
    auth::ApiActor,
    db::DbPool,
    error::AppResult,
    models::{
        Issue, Project,
        rbac::{Action, Resource},
    },
    services::{IssueService, ProjectService},
};
use uuid::Uuid;

pub(super) async fn require_project(
    pool: &DbPool,
    actor: &ApiActor,
    project_id: i32,
    resource: Resource,
    action: Action,
) -> AppResult<()> {
    actor.require(resource, action, Some(project_id))?;
    ProjectService::get_by_id(pool, project_id).await?;
    Ok(())
}

pub(super) async fn require_issue(
    pool: &DbPool,
    actor: &ApiActor,
    project_id: i32,
    issue_id: Uuid,
    resource: Resource,
    action: Action,
) -> AppResult<(Project, Issue)> {
    actor.require(resource, action, Some(project_id))?;
    let project = ProjectService::get_by_id(pool, project_id).await?;
    let issue = IssueService::get_in_project(pool, project_id, issue_id).await?;
    Ok((project, issue))
}
