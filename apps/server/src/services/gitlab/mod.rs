//! A GitLab connection authorizes only explicitly listed numeric projects.
//! A binding identifies one uninterrupted connection to a Rustrak project.
mod client;
pub mod sync;
pub mod webhook;

use crate::services::repository::{self, parse_codeowners};
use crate::{
    db::DbPool,
    error::{AppError, AppResult},
    models::{
        Issue,
        github::{IssueLink, IssueTemplate, RepoCommit},
        gitlab::*,
        rbac::Access,
    },
};
use chrono::{DateTime, Utc};
use client::Client;
pub use client::allow_private_url;
use serde_json::json;
use sqlx::FromRow;
use uuid::Uuid;

// REST returns RFC 3339. Issue hooks can also use GitLab's UTC format.
fn revision(value: &serde_json::Value) -> Option<i64> {
    let text = value.as_str()?;
    if let Ok(time) = DateTime::parse_from_rfc3339(text) {
        return Some(time.timestamp_micros());
    }
    chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S%.f UTC")
        .ok()
        .map(|time| time.and_utc().timestamp_micros())
}

// A username alone cannot authorize mirroring an assignment between providers.
async fn assignee_access(pool: &DbPool, id: i32) -> AppResult<Option<Access>> {
    use crate::services::{RoleService, UsersService};
    let Some(user) = UsersService::get_by_id(pool, id)
        .await?
        .filter(|u| u.is_active)
    else {
        return Ok(None);
    };
    Ok(Some(RoleService::access_for(pool, &user).await?))
}

fn invalid(message: &str) -> AppError {
    AppError::Validation(message.to_owned())
}

#[derive(FromRow)]
pub(crate) struct Connection {
    generation: String,
    web_url: String,
    access_token: String,
    bot_id: i64,
    username: String,
    issue_template: String,
    last_webhook_at: Option<DateTime<Utc>>,
}

impl Connection {
    fn client(&self) -> AppResult<Client> {
        Client::new(&self.web_url, &self.access_token)
    }
    async fn ids(&self, pool: &DbPool) -> AppResult<Vec<i64>> {
        Ok(sqlx::query_scalar(
            "SELECT gitlab_project_id
             FROM gitlab_projects
             WHERE generation=$1
             ORDER BY gitlab_project_id",
        )
        .bind(&self.generation)
        .fetch_all(pool)
        .await?)
    }
}

async fn connection(pool: &DbPool) -> AppResult<Connection> {
    sqlx::query_as("SELECT * FROM gitlab_connection")
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("GitLab is not connected".into()))
}

pub(crate) async fn status(pool: &DbPool, webhook_url: String) -> AppResult<GitLabStatus> {
    let Some(c) = sqlx::query_as::<_, Connection>("SELECT * FROM gitlab_connection")
        .fetch_optional(pool)
        .await?
    else {
        return Ok(GitLabStatus {
            webhook_url,
            ..Default::default()
        });
    };
    Ok(GitLabStatus {
        project_ids: c.ids(pool).await?,
        web_url: Some(c.web_url),
        username: Some(c.username),
        webhook_url,
        last_webhook_at: c.last_webhook_at,
        issue_template: IssueTemplate::parse(&c.issue_template),
    })
}

async fn account(client: &Client) -> AppResult<(i64, String)> {
    let user = client.get("user", &[]).await?;
    match (user["id"].as_i64(), user["username"].as_str()) {
        (Some(id), Some(login)) if id > 0 && !login.is_empty() && user["state"] == "active" => {
            Ok((id, login.to_owned()))
        }
        _ => Err(invalid("Invalid GitLab account")),
    }
}

pub(crate) async fn connect(pool: &DbPool, input: ConnectGitLab) -> AppResult<()> {
    let token = input.access_token.trim();
    if token.is_empty() || input.projects.is_empty() || input.projects.len() > 50 {
        return Err(invalid("Provide a token and 1 to 50 GitLab projects"));
    }
    let mut ids = std::collections::HashSet::new();
    let mut keys = std::collections::HashSet::new();
    for p in &input.projects {
        if p.project_id <= 0
            || !ids.insert(p.project_id)
            || !keys.insert(&p.signing_token)
            || webhook::decode_key(&p.signing_token).is_none()
        {
            return Err(invalid("Use unique project IDs and webhook signing tokens"));
        }
    }
    let client = Client::new(&input.web_url, token)?;
    let (id, username) = account(&client).await?;
    for project in &input.projects {
        client.project(project.project_id, id).await?;
    }
    let mut tx = pool.begin().await?;
    let generation = Uuid::new_v4().to_string();
    let inserted = sqlx::query(
        "INSERT INTO gitlab_connection(id, generation, web_url, access_token, bot_id,
         username)
         VALUES (1, $1, $2, $3, $4, $5)
         ON CONFLICT DO NOTHING",
    )
    .bind(&generation)
    .bind(&client.base)
    .bind(token)
    .bind(id)
    .bind(username)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        return Err(AppError::Conflict(
            "Disconnect the existing GitLab account first".into(),
        ));
    }
    for p in input.projects {
        sqlx::query(
            "INSERT INTO gitlab_projects (gitlab_project_id, generation, signing_token)
             VALUES ($1, $2, $3)",
        )
        .bind(p.project_id)
        .bind(&generation)
        .bind(p.signing_token)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn disconnect(pool: &DbPool) -> AppResult<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM gitlab_connection")
        .execute(&mut *tx)
        .await?;
    // Usernames have meaning only on the connected instance.
    sqlx::query("UPDATE users SET gitlab_login=NULL WHERE gitlab_login IS NOT NULL")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn repositories(pool: &DbPool) -> AppResult<Vec<GitLabRepository>> {
    let c = connection(pool).await?;
    let client = c.client()?;
    if account(&client).await?.0 != c.bot_id {
        return Err(invalid("GitLab account changed"));
    }
    let mut repos = Vec::new();
    for id in c.ids(pool).await? {
        repos.push(client.project(id, c.bot_id).await?)
    }
    Ok(repos)
}

#[derive(FromRow)]
struct Binding {
    project_id: i32,
    gitlab_project_id: i64,
    binding: String,
    repo_full_name: String,
    default_branch: String,
    code_mappings: String,
    auto_create_issues: bool,
    auto_create_conditions: String,
    codeowners: Option<String>,
    codeowners_synced_at: Option<DateTime<Utc>>,
    issue_template: String,
    generation: String,
    web_url: String,
}

impl Binding {
    fn url(&self) -> String {
        format!("{}/{}", self.web_url, self.repo_full_name)
    }
    async fn connection(&self, pool: &DbPool) -> AppResult<Connection> {
        sqlx::query_as(
            "SELECT c.*
             FROM gitlab_connection c
             JOIN gitlab_projects p ON c.generation=p.generation
             JOIN gitlab_repositories r ON r.gitlab_project_id=p.gitlab_project_id
             WHERE r.binding=$1
             AND c.generation=$2",
        )
        .bind(&self.binding)
        .bind(&self.generation)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("GitLab repository disconnected".into()))
    }
}

async fn binding(pool: &DbPool, id: i32) -> AppResult<Option<Binding>> {
    Ok(sqlx::query_as(
        "SELECT r.*, c.web_url, c.generation
         FROM gitlab_repositories r
         JOIN gitlab_projects p ON p.gitlab_project_id=r.gitlab_project_id
         JOIN gitlab_connection c ON c.generation=p.generation
         WHERE r.project_id=$1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

async fn required(pool: &DbPool, id: i32) -> AppResult<Binding> {
    binding(pool, id)
        .await?
        .ok_or_else(|| AppError::NotFound("No GitLab repository".into()))
}

pub(crate) async fn repository(
    pool: &DbPool,
    id: i32,
) -> AppResult<Option<GitLabProjectRepository>> {
    let Some(r) = binding(pool, id).await? else {
        return Ok(None);
    };
    Ok(Some(GitLabProjectRepository {
        html_url: r.url(),
        project_id: r.project_id,
        gitlab_project_id: r.gitlab_project_id,
        repo_full_name: r.repo_full_name,
        default_branch: r.default_branch,
        code_mappings: serde_json::from_str(&r.code_mappings).unwrap_or_default(),
        auto_create_issues: r.auto_create_issues,
        auto_create_conditions: serde_json::from_str(&r.auto_create_conditions)
            .unwrap_or_else(|_| json!({})),
        issue_template: IssueTemplate::parse(&r.issue_template),
        codeowners_rules: r.codeowners.as_deref().map(|s| rules(s).count()),
        codeowners_synced_at: r.codeowners_synced_at,
    }))
}

pub(crate) async fn save(pool: &DbPool, id: i32, input: UpdateGitLabRepository) -> AppResult<()> {
    let c = connection(pool).await?;
    let remote = input.gitlab_project_id;
    if !c.ids(pool).await?.contains(&remote) {
        return Err(invalid("GitLab project not allowed"));
    }
    let conditions = input.auto_create_conditions.unwrap_or_else(|| json!({}));
    crate::models::alert::RuleConditions::parse(&conditions)?;
    let template = input
        .issue_template
        .map(repository::savable_template)
        .transpose()?;
    let repo = c.client()?.project(remote, c.bot_id).await?;
    let mut tx = crate::db::begin_write(pool).await?;
    // Replacing the target invalidates pending work and its cached CODEOWNERS.
    sqlx::query(
        "DELETE FROM gitlab_repositories
         WHERE project_id=$1
         AND gitlab_project_id<>$2",
    )
    .bind(id)
    .bind(remote)
    .execute(&mut *tx)
    .await?;
    let result = sqlx::query(
        "INSERT INTO gitlab_repositories(project_id, gitlab_project_id, binding, bound_at,
         repo_full_name, default_branch, code_mappings, auto_create_issues,
         auto_create_conditions, issue_template)
         SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9,COALESCE($10,'{}')
         FROM gitlab_projects
         WHERE gitlab_project_id=$2
         AND generation=$11
         ON CONFLICT(project_id)
         DO UPDATE
         SET repo_full_name=$5, default_branch=$6, code_mappings=$7, auto_create_issues=$8,
         auto_create_conditions=$9, issue_template=COALESCE($10,
         gitlab_repositories.issue_template)
         WHERE gitlab_repositories.gitlab_project_id=$2",
    )
    .bind(id)
    .bind(remote)
    .bind(Uuid::new_v4().to_string())
    .bind(Utc::now().timestamp())
    .bind(&repo.full_name)
    .bind(repo.default_branch)
    .bind(json!(input.code_mappings).to_string())
    .bind(input.auto_create_issues)
    .bind(conditions.to_string())
    .bind(template.map(|t| json!(t).to_string()))
    .bind(c.generation)
    .execute(&mut *tx)
    .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::Conflict("GitLab connection changed".into()));
    }
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn codeowners(pool: &DbPool, id: i32) -> AppResult<()> {
    let r = required(pool, id).await?;
    let client = r.connection(pool).await?.client()?;
    let content = client
        .codeowners(r.gitlab_project_id, &r.default_branch)
        .await?;
    sqlx::query(
        "UPDATE gitlab_repositories
         SET codeowners=$1, codeowners_synced_at=$2
         WHERE binding=$3",
    )
    .bind(content.unwrap_or_default())
    .bind(Utc::now())
    .bind(r.binding)
    .execute(pool)
    .await?;
    Ok(())
}

// Section names can include spaces and an optional approval count. Keep
// file matching shared with GitHub, and handle section defaults here.
fn rules(content: &str) -> impl Iterator<Item = (String, String, Vec<String>)> + '_ {
    let mut section = String::new();
    let mut defaults = Vec::new();
    content.lines().filter_map(move |line| {
        if let Some((name, rest)) = line
            .trim_start()
            .trim_start_matches('^')
            .strip_prefix('[')
            .and_then(|h| h.split_once(']'))
        {
            section = name.trim().to_ascii_lowercase();
            defaults = rest
                .split_whitespace()
                .skip_while(|part| part.starts_with('['))
                .take_while(|part| !part.starts_with('#'))
                .map(String::from)
                .collect();
            return None;
        }
        let (pattern, mut owners) = parse_codeowners(line).pop()?;
        if owners.is_empty() {
            owners.clone_from(&defaults);
        }
        Some((section.clone(), pattern, owners))
    })
}

// The last positive match wins until the section excludes this file.
fn owners(content: &str, file: &str) -> Vec<String> {
    let mut sections = std::collections::BTreeMap::new();
    let mut excluded = std::collections::BTreeSet::new();
    for (section, pattern, owners) in rules(content) {
        if repository::codeowners_matches(pattern.trim_start_matches('!'), file) {
            if pattern.starts_with('!') {
                sections.remove(&section);
                excluded.insert(section);
            } else if !excluded.contains(&section) {
                sections.insert(section, owners);
            }
        }
    }
    sections
        .into_values()
        .flatten()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub(crate) async fn details(pool: &DbPool, issue: &Issue) -> AppResult<IssueGitLab> {
    let mut result = IssueGitLab {
        links: sqlx::query_as::<_, IssueLink>(
            "SELECT * FROM gitlab_links WHERE issue_id=$1 ORDER BY id",
        )
        .bind(issue.id)
        .fetch_all(pool)
        .await?,
        ..Default::default()
    };
    let Some(r) = binding(pool, issue.project_id).await? else {
        return Ok(result);
    };
    let mappings = serde_json::from_str::<Vec<_>>(&r.code_mappings).unwrap_or_default();
    let Some(file) = repository::repo_path(&issue.last_frame_filename, &mappings) else {
        return Ok(result);
    };
    result.owners = owners(r.codeowners.as_deref().unwrap_or_default(), &file);
    let mapped = mappings
        .iter()
        .any(|m| issue.last_frame_filename.starts_with(&m.stack_root));
    use futures_util::TryStreamExt;
    let mut rows = sqlx::query_as::<_, RepoCommit>(
        "SELECT *
         FROM gitlab_commits
         WHERE binding=$1
         AND committed_at BETWEEN $2
         AND $3
         ORDER BY committed_at DESC, sha",
    )
    .bind(r.binding)
    .bind(issue.first_seen - chrono::Duration::days(30))
    .bind(issue.first_seen)
    .fetch(pool);
    while let Some(commit) = rows.try_next().await? {
        if serde_json::from_str::<Vec<String>>(&commit.files)
            .unwrap_or_default()
            .iter()
            .any(|path| {
                if mapped {
                    path == &file
                } else {
                    repository::same_file(path, &file)
                }
            })
        {
            result.suspect_commits.push(commit);
            if result.suspect_commits.len() == 3 {
                break;
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owners_combine_sections_and_respect_defaults() {
        let content = "* @all\n^[App team][2] @app\n/src/\n*.rs @rust\n!src/generated.rs\n[Tests]\n/tests/ @test";
        assert_eq!(rules(content).count(), 5);
        assert_eq!(owners(content, "src/main.rs"), ["@all", "@rust"]);
        assert_eq!(owners(content, "src/main.js"), ["@all", "@app"]);
        assert_eq!(owners(content, "src/generated.rs"), ["@all"]);
        assert_eq!(
            owners(
                "[Team]\n* @team\n!src/generated.rs\n*.rs @rust\n[Docs]\n* @docs",
                "src/generated.rs"
            ),
            ["@docs"]
        );
        assert_eq!(owners(content, "tests/main.rs"), ["@all", "@rust", "@test"]);
    }
}
