//! Gitea and Forgejo, whose API and webhooks are the same. One account of one
//! instance; a project points at a repository that account can write to.
//!
//! A webhook is only a signed hint of what changed. It carries no time and can
//! be sent again, so what it is about is always read back from the API.
mod client;
mod codeowners;
pub mod sync;
pub mod webhook;

use crate::{
    db::DbPool,
    error::{AppError, AppResult},
    models::{
        Issue,
        gitea::*,
        github::{IssueLink, IssueTemplate, RepoCommit},
        token::generate_token,
    },
    services::repository::{self, http::RequestError},
};
use chrono::{DateTime, Utc};
pub use client::allow_private_url;
use client::{Client, Repo};
use serde_json::json;
use sqlx::FromRow;

fn invalid(message: &str) -> AppError {
    AppError::Validation(message.to_owned())
}

#[derive(FromRow)]
struct Connection {
    web_url: String,
    access_token: String,
    webhook_secret: String,
    username: String,
    issue_template: String,
    last_webhook_at: Option<DateTime<Utc>>,
}

impl Connection {
    fn client(&self) -> AppResult<Client> {
        Client::new(&self.web_url, &self.access_token)
    }

    /// The repository as it is now. A rename seen here is kept.
    async fn repo(&self, pool: &DbPool, id: i64) -> AppResult<Repo> {
        let repo = self.client()?.repository(id).await?;
        sqlx::query(
            "UPDATE gitea_repositories SET repo_full_name=$1, html_url=$2, default_branch=$3
             WHERE repo_id=$4 AND (repo_full_name<>$1 OR html_url<>$2 OR default_branch<>$3)",
        )
        .bind(&repo.full_name)
        .bind(&repo.html_url)
        .bind(&repo.default_branch)
        .bind(id)
        .execute(pool)
        .await?;
        Ok(repo)
    }
}

async fn find_connection(pool: &DbPool) -> AppResult<Option<Connection>> {
    Ok(sqlx::query_as("SELECT * FROM gitea_connection")
        .fetch_optional(pool)
        .await?)
}

async fn connection(pool: &DbPool) -> AppResult<Connection> {
    find_connection(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("Gitea is not connected".into()))
}

pub(crate) async fn status(
    pool: &DbPool,
    webhook_url: String,
    webhook_secret: Option<String>,
) -> AppResult<GiteaStatus> {
    let Some(c) = find_connection(pool).await? else {
        return Ok(GiteaStatus {
            webhook_url,
            ..Default::default()
        });
    };
    Ok(GiteaStatus {
        web_url: Some(c.web_url),
        username: Some(c.username),
        webhook_url,
        webhook_secret,
        last_webhook_at: c.last_webhook_at,
        issue_template: IssueTemplate::parse(&c.issue_template),
    })
}

/// Connects an instance, or replaces the token of the one connected. Returns
/// the webhook secret when it made one.
pub(crate) async fn connect(pool: &DbPool, input: ConnectGitea) -> AppResult<Option<String>> {
    let token = input.access_token.trim();
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(invalid("Invalid access token"));
    }
    let client = Client::new(&input.web_url, token)?;
    let username = client.account().await?;
    let secret = generate_token();
    let kept: Option<String> = sqlx::query_scalar(
        "INSERT INTO gitea_connection(id, web_url, access_token, webhook_secret, username)
         VALUES (1, $1, $2, $3, $4)
         ON CONFLICT(id) DO UPDATE SET access_token=$2, username=$4
         WHERE gitea_connection.web_url=$1
         RETURNING webhook_secret",
    )
    .bind(client.base())
    .bind(token)
    .bind(&secret)
    .bind(username)
    .fetch_optional(pool)
    .await?;
    let kept = kept.ok_or_else(|| {
        AppError::Conflict("Disconnect the current Gitea instance before connecting another".into())
    })?;
    Ok((kept == secret).then_some(secret))
}

pub(crate) async fn new_webhook_secret(pool: &DbPool) -> AppResult<String> {
    sqlx::query_scalar("UPDATE gitea_connection SET webhook_secret=$1 RETURNING webhook_secret")
        .bind(generate_token())
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("Gitea is not connected".into()))
}

/// Whether the token works, and can still write to every project's repository.
pub(crate) async fn test_connection(pool: &DbPool) -> AppResult<()> {
    let c = connection(pool).await?;
    c.client()?.account().await?;
    let bound: Vec<(i64, String)> =
        sqlx::query_as("SELECT DISTINCT repo_id, repo_full_name FROM gitea_repositories")
            .fetch_all(pool)
            .await?;
    for (id, name) in bound {
        match c.repo(pool, id).await {
            Ok(repo) if repo.writable => {}
            Ok(_) | Err(AppError::NotFound(_)) => {
                return Err(AppError::Validation(format!(
                    "The Gitea account can no longer write to {name}"
                )));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

pub(crate) async fn disconnect(pool: &DbPool) -> AppResult<()> {
    let mut tx = crate::db::begin_write(pool).await?;
    sqlx::query("DELETE FROM gitea_connection")
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE users SET gitea_login=NULL WHERE gitea_login IS NOT NULL")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn repositories(pool: &DbPool) -> AppResult<Vec<GiteaRepository>> {
    let repos = connection(pool).await?.client()?.repositories().await?;
    Ok(repos
        .into_iter()
        .map(|repo| GiteaRepository {
            repo_id: repo.id,
            full_name: repo.full_name,
            default_branch: repo.default_branch,
            private: repo.private,
            html_url: repo.html_url,
        })
        .collect())
}

#[derive(FromRow)]
struct Binding {
    project_id: i32,
    repo_id: i64,
    repo_full_name: String,
    html_url: String,
    default_branch: String,
    code_mappings: String,
    auto_create_issues: bool,
    auto_create_conditions: String,
    issue_template: String,
    codeowners: Option<String>,
    codeowners_synced_at: Option<DateTime<Utc>>,
}

async fn binding(pool: &DbPool, project: i32) -> AppResult<Option<Binding>> {
    Ok(
        sqlx::query_as("SELECT * FROM gitea_repositories WHERE project_id=$1")
            .bind(project)
            .fetch_optional(pool)
            .await?,
    )
}

async fn required(pool: &DbPool, project: i32) -> AppResult<Binding> {
    binding(pool, project)
        .await?
        .ok_or_else(|| AppError::NotFound("No Gitea repository".into()))
}

pub(crate) async fn repository(
    pool: &DbPool,
    project: i32,
) -> AppResult<Option<GiteaProjectRepository>> {
    Ok(binding(pool, project)
        .await?
        .map(|r| GiteaProjectRepository {
            project_id: r.project_id,
            repo_id: r.repo_id,
            repo_full_name: r.repo_full_name,
            html_url: r.html_url,
            default_branch: r.default_branch,
            code_mappings: serde_json::from_str(&r.code_mappings).unwrap_or_default(),
            auto_create_issues: r.auto_create_issues,
            auto_create_conditions: serde_json::from_str(&r.auto_create_conditions)
                .unwrap_or_else(|_| json!({})),
            issue_template: IssueTemplate::parse(&r.issue_template),
            codeowners_rules: r.codeowners.as_deref().map(|s| codeowners::rules(s).len()),
            codeowners_synced_at: r.codeowners_synced_at,
        }))
}

pub(crate) async fn save(
    pool: &DbPool,
    project: i32,
    input: UpdateGiteaRepository,
) -> AppResult<()> {
    let conditions = input.auto_create_conditions.unwrap_or_else(|| json!({}));
    crate::models::alert::RuleConditions::parse(&conditions)?;
    let template = input
        .issue_template
        .map(repository::savable_template)
        .transpose()?;
    let c = connection(pool).await?;
    let repo = match c.client()?.repository(input.repo_id).await {
        Ok(repo) if repo.writable => repo,
        Ok(_) | Err(RequestError::Http(404)) => {
            return Err(invalid(
                "Choose a repository with issues that the Gitea account can write to",
            ));
        }
        Err(error) => return Err(error.into()),
    };
    let mut tx = crate::db::begin_write(pool).await?;
    // Another repository starts over: its commits and CODEOWNERS are its own.
    sqlx::query("DELETE FROM gitea_repositories WHERE project_id=$1 AND repo_id<>$2")
        .bind(project)
        .bind(repo.id)
        .execute(&mut *tx)
        .await?;
    let saved = sqlx::query(
        "INSERT INTO gitea_repositories(project_id, repo_id, repo_full_name, html_url,
           default_branch, code_mappings, auto_create_issues, auto_create_conditions,
           issue_template)
         SELECT $1, $2, $3, $4, $5, $6, $7, $8, COALESCE($9, '{}')
         FROM gitea_connection WHERE web_url=$10
         ON CONFLICT(project_id) DO UPDATE SET repo_full_name=$3, html_url=$4,
           default_branch=$5, code_mappings=$6, auto_create_issues=$7,
           auto_create_conditions=$8,
           issue_template=COALESCE($9, gitea_repositories.issue_template)",
    )
    .bind(project)
    .bind(repo.id)
    .bind(repo.full_name)
    .bind(repo.html_url)
    .bind(repo.default_branch)
    .bind(json!(input.code_mappings).to_string())
    .bind(input.auto_create_issues)
    .bind(conditions.to_string())
    .bind(template.map(|t| json!(t).to_string()))
    .bind(c.web_url)
    .execute(&mut *tx)
    .await?;
    if saved.rows_affected() == 0 {
        return Err(AppError::Conflict("The Gitea connection changed".into()));
    }
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn sync_codeowners(pool: &DbPool, project: i32) -> AppResult<()> {
    let r = required(pool, project).await?;
    let c = connection(pool).await?;
    let repo = c.repo(pool, r.repo_id).await?;
    let content = c.client()?.codeowners(&repo).await?;
    sqlx::query(
        "UPDATE gitea_repositories SET codeowners=$1, codeowners_synced_at=$2
         WHERE project_id=$3 AND repo_id=$4",
    )
    .bind(content.unwrap_or_default())
    .bind(Utc::now())
    .bind(project)
    .bind(r.repo_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn details(pool: &DbPool, issue: &Issue) -> AppResult<IssueGitea> {
    let mut result = IssueGitea {
        links: sqlx::query_as::<_, IssueLink>(
            "SELECT * FROM gitea_links WHERE issue_id=$1 ORDER BY id",
        )
        .bind(issue.id)
        .fetch_all(pool)
        .await?,
        ..Default::default()
    };
    let Some(r) = binding(pool, issue.project_id).await? else {
        return Ok(result);
    };
    result.repository_bound = true;
    let mappings = serde_json::from_str::<Vec<_>>(&r.code_mappings).unwrap_or_default();
    let Some(file) = repository::repo_path(&issue.last_frame_filename, &mappings) else {
        return Ok(result);
    };
    result.owners = codeowners::owners(r.codeowners.as_deref().unwrap_or_default(), &file);
    let commits = sqlx::query_as::<_, RepoCommit>(
        "SELECT * FROM gitea_commits
         WHERE project_id=$1 AND committed_at BETWEEN $2 AND $3
         ORDER BY committed_at DESC, sha",
    )
    .bind(r.project_id)
    .bind(issue.first_seen - chrono::Duration::days(30))
    .bind(issue.first_seen)
    .fetch(pool);
    result.suspect_commits = repository::suspects(commits, issue, &mappings, &file).await?;
    Ok(result)
}
