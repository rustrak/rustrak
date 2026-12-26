//! Outbound writes use numeric project IDs and Issue IIDs exclusively.
use super::{Binding, Client, binding, client::safe_text, invalid, required};
use crate::{
    db::DbPool,
    error::{AppError, AppResult},
    models::{
        Issue, Project,
        github::{IssueLink, IssueTemplate},
        gitlab::{CreateGitLabIssue, GitLabIssueDraft},
    },
    services::{AlertService, IssueService, issue_social, repository},
};
use chrono::Utc;
use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

pub(crate) async fn login(pool: &DbPool, user: i32) -> AppResult<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT gitlab_login FROM users WHERE id=$1")
            .bind(user)
            .fetch_optional(pool)
            .await?
            .flatten(),
    )
}

async fn defaults(
    pool: &DbPool,
    r: &Binding,
    project: &Project,
    issue: &Issue,
    url: &str,
) -> AppResult<GitLabIssueDraft> {
    let c = r.connection(pool).await?;
    let template =
        IssueTemplate::parse(&c.issue_template).with(&IssueTemplate::parse(&r.issue_template));
    let body = repository::draft_body(pool, project, issue, url, &template).await?;
    let assignee = match (issue.assigned_to, issue.assignee_type.as_deref()) {
        (Some(user), None | Some("user")) => login(pool, user).await?,
        _ => None,
    };
    Ok(GitLabIssueDraft {
        title: format!("{}{}", template.title_prefix, issue.title())
            .chars()
            .take(255)
            .collect(),
        body,
        labels: template.labels,
        assignee,
        assignees: vec![],
    })
}

pub(crate) async fn draft(
    pool: &DbPool,
    project: &Project,
    issue: &Issue,
    url: &str,
) -> AppResult<GitLabIssueDraft> {
    let r = required(pool, project.id).await?;
    let mut d = defaults(pool, &r, project, issue, url).await?;
    d.assignees = r
        .connection(pool)
        .await?
        .client()?
        .members(r.gitlab_project_id)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    Ok(d)
}

fn reference(r: &Binding, input: &str) -> AppResult<i64> {
    let input = input.trim();
    let number = input
        .strip_prefix(&format!("{}/-/issues/", r.url()))
        .or_else(|| input.strip_prefix(&format!("{}#", r.repo_full_name)))
        .or_else(|| input.strip_prefix('#'))
        .unwrap_or(input);
    number
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0 && number.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| invalid("Use an issue IID, path#IID or issue URL in this GitLab project"))
}

async fn store(
    pool: &DbPool,
    r: &Binding,
    id: Uuid,
    user: Option<i32>,
    remote: &Value,
    expected: Option<i64>,
) -> AppResult<IssueLink> {
    let number = remote["iid"].as_i64().unwrap_or_default();
    if number <= 0
        || expected.is_some_and(|n| n != number)
        || remote["project_id"] != r.gitlab_project_id
        || remote["confidential"] != false
        || remote["web_url"]
            .as_str()
            .is_some_and(|url| url.contains("/merge_requests/"))
        || remote["type"] == "MergeRequest"
    {
        return Err(invalid(
            "Expected a non-confidential GitLab issue in the selected project",
        ));
    }
    let state = match remote["state"].as_str() {
        Some("closed") => "closed",
        Some("opened") => "open",
        _ => return Err(invalid("Unexpected issue state")),
    };
    let url = format!("{}/-/issues/{number}", r.url());
    let link = sqlx::query_as::<_, IssueLink>(
        "INSERT INTO gitlab_links (binding, issue_id, repo_full_name, number, title, url,
         state, created_at)
         SELECT binding, $2, repo_full_name, $3, $4, $5, $6, $7
         FROM gitlab_repositories
         WHERE binding=$1
         ON CONFLICT DO NOTHING
         RETURNING *",
    )
    .bind(&r.binding)
    .bind(id)
    .bind(number)
    .bind(remote["title"].as_str().unwrap_or_default())
    .bind(url)
    .bind(state)
    .bind(Utc::now())
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::Conflict("Issue already linked or repository disconnected".into()))?;
    repository::record_link(
        "gitlab_link",
        pool,
        id,
        user,
        &link,
        if expected.is_some() {
            "linked"
        } else {
            "created"
        },
    )
    .await;
    Ok(link)
}

pub(crate) async fn link(
    pool: &DbPool,
    project: &Project,
    issue: &Issue,
    input: &str,
    user: Option<i32>,
    url: &str,
) -> AppResult<IssueLink> {
    let r = required(pool, project.id).await?;
    let n = reference(&r, input)?;
    let client = r.connection(pool).await?.client()?;
    let remote = client
        .get(&format!("projects/{}/issues/{n}", r.gitlab_project_id), &[])
        .await?;
    let link = store(pool, &r, issue.id, user, &remote, Some(n)).await?;
    let back = AlertService::build_issue_url(url, project.id, issue.id);
    let note = format!(
        "Linked to Rustrak issue [{}]({back}).",
        issue.short_id(&project.slug)
    );
    if client.note(r.gitlab_project_id, n, &note).await.is_err() {
        log::warn!("Could not add GitLab backlink")
    }
    Ok(link)
}

pub(crate) async fn unlink(
    pool: &DbPool,
    id: Uuid,
    link_id: i32,
    user: Option<i32>,
) -> AppResult<()> {
    let link = sqlx::query_as::<_, IssueLink>(
        "DELETE FROM gitlab_links WHERE issue_id=$1 AND id=$2 RETURNING *",
    )
    .bind(id)
    .bind(link_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("No such GitLab link".into()))?;
    repository::record_link("gitlab_link", pool, id, user, &link, "unlinked").await;
    Ok(())
}

async fn member_id(client: &Client, id: i64, login: &str) -> AppResult<Option<i64>> {
    Ok(client
        .members(id)
        .await?
        .into_iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(login.trim().trim_start_matches('@')))
        .map(|(_, id)| id))
}

async fn payload(
    client: &Client,
    r: &Binding,
    d: GitLabIssueDraft,
    input: CreateGitLabIssue,
) -> AppResult<Value> {
    let mut description = input.body.unwrap_or(d.body);
    if let Some(plugin) = issue_social::acting_plugin() {
        description.push_str(&format!("\n\n_Opened by the {plugin} plugin in Rustrak._"))
    }
    let title = input
        .title
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(d.title);
    let labels = repository::clean_template(IssueTemplate {
        labels: input.labels.unwrap_or(d.labels),
        ..Default::default()
    })
    .labels;
    if title.chars().count() > 255 || labels.iter().any(|s| s.contains(',')) {
        return Err(invalid("Invalid GitLab title or labels"));
    }
    let mut data =
        json!({"title":title,"description":safe_text(&description),"labels":labels.join(",")});
    let explicit = input.assignee.is_some();
    if let Some(login) = input
        .assignee
        .or(d.assignee)
        .filter(|s| !s.trim().is_empty())
    {
        if let Some(id) = member_id(client, r.gitlab_project_id, &login).await? {
            data["assignee_ids"] = json!([id])
        } else if explicit {
            return Err(invalid("Unknown GitLab project member"));
        }
    }
    Ok(data)
}

pub(crate) async fn create(
    pool: &DbPool,
    project: &Project,
    issue: &Issue,
    input: CreateGitLabIssue,
    repository: Option<&str>,
    user: Option<i32>,
    url: &str,
) -> AppResult<IssueLink> {
    let r = required(pool, project.id).await?;
    if repository.is_some_and(|path| !path.is_empty() && path != r.repo_full_name) {
        return Err(invalid("Use this project's GitLab repository"));
    }
    let draft = defaults(pool, &r, project, issue, url).await?;
    let client = r.connection(pool).await?.client()?;
    let body = payload(&client, &r, draft, input).await?;
    let remote = client
        .write(
            Method::POST,
            &format!("projects/{}/issues", r.gitlab_project_id),
            body,
        )
        .await?;
    let link = store(pool, &r, issue.id, user, &remote, None).await?;
    if IssueService::get_by_id(pool, issue.id).await?.status != issue.status {
        repository::spawn("status sync", mirror_status(pool.clone(), issue.id));
    }
    Ok(link)
}

async fn active_links(pool: &DbPool, r: &Binding, id: Uuid) -> AppResult<Vec<IssueLink>> {
    Ok(
        sqlx::query_as("SELECT * FROM gitlab_links WHERE binding=$1 AND issue_id=$2")
            .bind(&r.binding)
            .bind(id)
            .fetch_all(pool)
            .await?,
    )
}

// A disconnect or unlink during a slow request cancels the remaining writes.
async fn active(pool: &DbPool, r: &Binding, id: i32) -> AppResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1
         FROM gitlab_links l
         JOIN gitlab_repositories r ON r.binding=l.binding
         WHERE l.id=$1
         AND l.binding=$2)",
    )
    .bind(id)
    .bind(&r.binding)
    .fetch_one(pool)
    .await?)
}

pub(crate) async fn mirror_comment(
    pool: &DbPool,
    id: Uuid,
    user: Option<i32>,
    plugin: Option<&str>,
    text: &str,
    direct: bool,
) -> AppResult<Vec<IssueLink>> {
    let issue = IssueService::get_by_id(pool, id).await?;
    let Some(r) = binding(pool, issue.project_id).await? else {
        return if direct {
            Err(invalid("No active GitLab links"))
        } else {
            Ok(vec![])
        };
    };
    let links = active_links(pool, &r, id).await?;
    let client = r.connection(pool).await?.client()?;
    let login = match user {
        Some(user) => login(pool, user).await?.map(|l| format!("@{l}")),
        None => None,
    };
    let body = repository::comment_body(login, plugin, text);
    let mut sent = Vec::new();
    for link in links {
        if !active(pool, &r, link.id).await? {
            continue;
        }
        if client
            .note(r.gitlab_project_id, link.number, &body)
            .await
            .is_ok()
        {
            sent.push(link)
        } else {
            log::warn!("Could not post GitLab note")
        }
    }
    if sent.is_empty() && direct {
        return Err(invalid("No GitLab comment delivered"));
    }
    Ok(sent)
}

pub(crate) async fn mirror_status(pool: DbPool, id: Uuid) -> AppResult<()> {
    repository::reconcile::<GitLab>(pool, id, repository::Field::Status, None).await
}

pub(crate) async fn mirror_assignee(pool: DbPool, id: Uuid, except: Option<i64>) -> AppResult<()> {
    repository::reconcile::<GitLab>(pool, id, repository::Field::Assignee, except).await
}

struct GitLab;

impl repository::Adapter for GitLab {
    // A binding has exactly one remote project.
    type Remote = i64;

    async fn apply(
        pool: &DbPool,
        issue: &Issue,
        change: repository::Change,
        except: Option<&i64>,
    ) -> AppResult<()> {
        use repository::Change;
        let Some(r) = binding(pool, issue.project_id).await? else {
            return Ok(());
        };
        let links = active_links(pool, &r, issue.id).await?;
        if links.is_empty() {
            return Ok(());
        }
        let client = r.connection(pool).await?.client()?;
        let body = match change {
            Change::Assign(None) => json!({"assignee_ids":[]}),
            Change::Assign(Some(uid)) => {
                let Some(name) = login(pool, uid).await? else {
                    return Ok(());
                };
                let Some(user) = member_id(&client, r.gitlab_project_id, &name).await? else {
                    return Ok(());
                };
                json!({"assignee_ids":[user]})
            }
            Change::State(state) => {
                json!({"state_event":if state=="closed"{"close"}else{"reopen"}})
            }
        };
        for link in links {
            if Some(&link.number) == except
                || matches!(change,Change::State(state) if link.state==state)
            {
                continue;
            }
            if !active(pool, &r, link.id).await? {
                continue;
            }
            if client
                .write(
                    Method::PUT,
                    &format!("projects/{}/issues/{}", r.gitlab_project_id, link.number),
                    body.clone(),
                )
                .await
                .is_err()
            {
                log::warn!("Could not update GitLab issue");
                continue;
            }
            if let Change::State(state) = change {
                sqlx::query("UPDATE gitlab_links SET state=$1 WHERE binding=$2 AND number=$3")
                    .bind(state)
                    .bind(&r.binding)
                    .bind(link.number)
                    .execute(pool)
                    .await?;
            }
        }
        Ok(())
    }
}

pub(crate) async fn auto_create(
    pool: &DbPool,
    project: &Project,
    issue: &Issue,
    level: Option<&str>,
    environment: Option<&str>,
    url: &str,
) -> AppResult<()> {
    let Some(r) = binding(pool, project.id).await? else {
        return Ok(());
    };
    if !r.auto_create_issues
        || !repository::matches(&r.auto_create_conditions, issue, level, environment)
    {
        return Ok(());
    }
    let any_link = || async {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM gitlab_links WHERE issue_id=$1 AND binding=$2)",
        )
        .bind(issue.id)
        .bind(&r.binding)
        .fetch_one(pool)
        .await
    };
    if any_link().await? {
        return Ok(());
    }
    let draft = defaults(pool, &r, project, issue, url).await?;
    let client = r.connection(pool).await?.client()?;
    let mut body = payload(&client, &r, draft, CreateGitLabIssue::default()).await?;
    let path = format!("projects/{}/issues", r.gitlab_project_id);
    // A durable single writer. An ambiguous POST is only ever reconciled by
    // looking up its random marker, including after a restart or digest replay.
    let marker = Uuid::new_v4().simple().to_string();
    let claimed = sqlx::query(
        "INSERT INTO gitlab_openings(binding, issue_id, marker) VALUES($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(&r.binding)
    .bind(issue.id)
    .bind(&marker)
    .execute(pool)
    .await?
    .rows_affected()
        > 0;
    let key: String =
        sqlx::query_scalar("SELECT marker FROM gitlab_openings WHERE binding=$1 AND issue_id=$2")
            .bind(&r.binding)
            .bind(issue.id)
            .fetch_one(pool)
            .await?;
    let tag = format!("<!-- rustrak-{key} -->");
    body["description"] = json!(format!(
        "{}\n\n{tag}",
        body["description"].as_str().unwrap_or_default()
    ));
    let mut post = claimed;
    let mut known = None;
    for delay in [0, 1, 2] {
        tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
        if any_link().await? {
            return Ok(());
        }
        let c = r.connection(pool).await?;
        if post {
            match client.write(Method::POST, &path, body.clone()).await {
                Ok(remote) => known = Some(remote),
                Err(AppError::Validation(_) | AppError::NotFound(_)) => continue,
                Err(_) => {}
            }
            post = false;
        } else if known.is_none()
            && let Ok(list) = client
                .pages(
                    &path,
                    &[("scope", "all"), ("search", &key), ("in", "description")],
                )
                .await
        {
            known = list.into_iter().find(|v| {
                v["author"]["id"] == c.bot_id
                    && v["description"].as_str().is_some_and(|d| d.contains(&tag))
            });
        }
        if let Some(ref remote) = known
            && store(pool, &r, issue.id, None, remote, None).await.is_ok()
        {
            return mirror_status(pool.clone(), issue.id).await;
        }
    }
    if post {
        sqlx::query("DELETE FROM gitlab_openings WHERE marker=$1")
            .bind(marker)
            .execute(pool)
            .await?;
    }
    Err(AppError::Internal(
        "GitLab auto-create could not confirm a link".into(),
    ))
}
