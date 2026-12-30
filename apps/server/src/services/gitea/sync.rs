//! What Rustrak writes to Gitea. Every write reads the issue first, so one
//! Gitea already has is never sent again.
use super::{
    Binding, Repo, binding,
    client::{Client, rfc3339},
    connection, invalid, required,
};
use crate::{
    db::DbPool,
    error::{AppError, AppResult},
    models::{
        Issue, Project,
        gitea::{CreateGiteaIssue, GiteaIssueDraft},
        github::{IssueLink, IssueTemplate},
        rbac::{Action, Resource},
    },
    services::{
        AlertService,
        repository::{self, Change, LinkAction, PendingTarget, http::RequestError, outbox},
    },
};
use chrono::Utc;
use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

pub(crate) async fn login(pool: &DbPool, user: i32) -> AppResult<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT gitea_login FROM users WHERE id=$1")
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
) -> AppResult<GiteaIssueDraft> {
    let instance = connection(pool).await?.issue_template;
    let template = IssueTemplate::parse(&instance).with(&IssueTemplate::parse(&r.issue_template));
    let assignee = match (issue.assigned_to, issue.assignee_type.as_deref()) {
        (Some(user), None | Some("user")) => login(pool, user).await?,
        _ => None,
    };
    Ok(GiteaIssueDraft {
        title: format!("{}{}", template.title_prefix, issue.title())
            .chars()
            .take(255)
            .collect(),
        body: repository::draft_body(pool, project, issue, url, &template).await?,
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
) -> AppResult<GiteaIssueDraft> {
    let r = required(pool, project.id).await?;
    let mut draft = defaults(pool, &r, project, issue, url).await?;
    let c = connection(pool).await?;
    // The form still works without the list.
    if let Ok(repo) = c.repo(pool, r.repo_id).await {
        let assignees = c.client()?.assignees(&repo.full_name).await;
        draft.assignees = assignees.unwrap_or_default();
    }
    Ok(draft)
}

/// The number `input` names in `repo`: `7`, `#7`, `owner/repo#7` or a URL.
fn reference(repo: &Repo, input: &str) -> AppResult<i64> {
    let input = input.trim().to_ascii_lowercase();
    let url = format!("{}/issues/", repo.html_url.to_ascii_lowercase());
    let number = if let Some(rest) = input.strip_prefix(&url) {
        // A comment's URL names its issue too.
        rest.split(['#', '?', '/']).next().unwrap_or_default()
    } else {
        input
            .strip_prefix(&repo.full_name.to_ascii_lowercase())
            .filter(|rest| rest.starts_with('#'))
            .unwrap_or(&input)
            .trim_start_matches('#')
    };
    Some(number)
        .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|n| n.parse().ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| {
            AppError::Validation(format!(
                "Use an issue number, {0}#number or an issue URL of {0}",
                repo.full_name
            ))
        })
}

/// The logins an issue is assigned to. Gitea sends `null` for nobody.
pub(super) fn assignees(remote: &Value) -> impl Iterator<Item = &str> {
    remote["assignees"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|user| user["login"].as_str())
}

pub(super) fn state(remote: &Value) -> Result<&'static str, RequestError> {
    match remote["state"].as_str() {
        Some("open") => Ok("open"),
        Some("closed") => Ok("closed"),
        _ => Err(RequestError::InvalidResponse),
    }
}

async fn insert_link(
    conn: &mut repository::Conn,
    issue: &Issue,
    repo: &Repo,
    remote: &Value,
) -> AppResult<IssueLink> {
    if !remote["pull_request"].is_null() {
        return Err(invalid("That is a pull request, not an issue"));
    }
    let number = remote["number"]
        .as_i64()
        .filter(|n| *n > 0)
        .ok_or(RequestError::InvalidResponse)?;
    sqlx::query_as(
        "INSERT INTO gitea_links(issue_id, web_url, repo_id, repo_full_name, number, title,
           url, state, created_at)
         SELECT $1, c.web_url, r.repo_id, $4, $5, $6, $7, $8, $9
         FROM gitea_repositories r JOIN gitea_connection c ON c.id=r.connection_id
         WHERE r.project_id=$2 AND r.repo_id=$3
         ON CONFLICT DO NOTHING RETURNING *",
    )
    .bind(issue.id)
    .bind(issue.project_id)
    .bind(repo.id)
    .bind(&repo.full_name)
    .bind(number)
    .bind(remote["title"].as_str().unwrap_or_default())
    .bind(format!("{}/issues/{number}", repo.html_url))
    .bind(state(remote)?)
    .bind(Utc::now())
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| AppError::Conflict("Issue already linked or repository disconnected".into()))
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
    let c = connection(pool).await?;
    let repo = c.repo(pool, r.repo_id).await?;
    let number = reference(&repo, input)?;
    let path = format!("repos/{}/issues/{number}", repo.full_name);
    let remote = c.client()?.get(&path).await?;
    let back = AlertService::build_issue_url(url, project.id, issue.id);
    let note = outbox::marked(&format!(
        "Linked to Rustrak issue [{}]({back}).",
        issue.short_id(&project.slug)
    ));
    let mut tx = crate::db::begin_write(pool).await?;
    let link = insert_link(&mut tx, issue, &repo, &remote).await?;
    let pending: i64 = sqlx::query_scalar(
        "INSERT INTO repository_outbox(issue_id, gitea_link, kind, value)
         VALUES ($1, $2, 'backlink', $3) RETURNING id",
    )
    .bind(issue.id)
    .bind(link.id)
    .bind(note)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    repository::record_link("gitea_link", pool, issue.id, user, &link, "linked").await;
    repository::catch_up(pool, issue, LinkAction::Link).await?;
    if let Err(error) = outbox::deliver(pool, issue.id, pending, 0).await {
        log::warn!("Gitea backlink queued for link {}: {error}", link.id);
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
        "DELETE FROM gitea_links WHERE issue_id=$1 AND id=$2 RETURNING *",
    )
    .bind(id)
    .bind(link_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("No such Gitea link".into()))?;
    repository::record_link("gitea_link", pool, id, user, &link, "unlinked").await;
    Ok(())
}

/// Opens an issue from `draft` with `input` on top. `tag` goes last in the
/// body.
async fn open(
    client: &Client,
    repo: &Repo,
    draft: GiteaIssueDraft,
    input: CreateGiteaIssue,
    tag: Option<&str>,
) -> AppResult<Value> {
    let title = input
        .title
        .filter(|title| !title.trim().is_empty())
        .unwrap_or(draft.title);
    if title.chars().count() > 255 {
        return Err(invalid("The title is longer than 255 characters"));
    }
    let mut body = input.body.unwrap_or(draft.body);
    if let Some(tag) = tag {
        body.push_str(&format!("\n\n{tag}"));
    }
    let template = repository::clean_template(IssueTemplate {
        labels: input.labels.unwrap_or(draft.labels),
        ..Default::default()
    });
    let explicit = input.assignee.is_some();
    let wanted = input.assignee.or(draft.assignee).unwrap_or_default();
    let wanted = wanted.trim().trim_start_matches('@');
    let mut assignees = vec![];
    if !wanted.is_empty() {
        assignees = client.assignees(&repo.full_name).await?;
        assignees.retain(|login| login.eq_ignore_ascii_case(wanted));
        if assignees.is_empty() && explicit {
            return Err(invalid("That user cannot be assigned in the repository"));
        }
    }
    let labels = client.labels(&repo.full_name, &template.labels).await?;
    let issue = json!({"title": title, "body": body, "labels": labels, "assignees": assignees});
    let path = format!("repos/{}/issues", repo.full_name);
    Ok(client.write(Method::POST, &path, issue).await?)
}

pub(crate) async fn create(
    pool: &DbPool,
    project: &Project,
    issue: &Issue,
    input: CreateGiteaIssue,
    user: Option<i32>,
    url: &str,
) -> AppResult<IssueLink> {
    let r = required(pool, project.id).await?;
    let c = connection(pool).await?;
    let repo = c.repo(pool, r.repo_id).await?;
    let draft = defaults(pool, &r, project, issue, url).await?;
    let remote = open(&c.client()?, &repo, draft, input, None).await?;
    let link = insert_link(&mut *pool.acquire().await?, issue, &repo, &remote).await?;
    repository::record_link("gitea_link", pool, issue.id, user, &link, "created").await;
    repository::catch_up(pool, issue, LinkAction::Create).await?;
    Ok(link)
}

/// A link that syncs, and the repository it is in.
#[derive(sqlx::FromRow)]
pub(super) struct ActiveLink {
    #[sqlx(flatten)]
    pub link: IssueLink,
    pub project_id: i32,
    pub repo_id: i64,
}

pub(super) async fn active_link(pool: &DbPool, id: i32) -> AppResult<Option<ActiveLink>> {
    Ok(
        sqlx::query_as("SELECT * FROM gitea_active_links WHERE id=$1")
            .bind(id)
            .fetch_optional(pool)
            .await?,
    )
}

/// Posts a queued comment to its one link.
pub(in crate::services) async fn send_comment(
    pool: &DbPool,
    job: PendingTarget,
    text: &str,
    retry: bool,
) -> AppResult<()> {
    let Some(ActiveLink { link, repo_id, .. }) = active_link(pool, job.link).await? else {
        return Ok(());
    };
    let c = connection(pool).await?;
    let repo = c.repo(pool, repo_id).await?.full_name;
    let client = c.client()?;
    let mark = text.lines().last().unwrap_or_default();
    if retry && client.commented(&repo, link.number, mark).await? {
        return Ok(());
    }
    if job.active(pool).await? {
        let path = format!("repos/{repo}/issues/{}/comments", link.number);
        client
            .write(Method::POST, &path, json!({"body": text}))
            .await?;
    }
    Ok(())
}

/// The login a Rustrak user is assigned as, unless they no longer see the
/// project or gave none.
async fn assignee_login(pool: &DbPool, user: i32, project: i32) -> AppResult<Option<String>> {
    match repository::assignee_access(pool, user).await? {
        Some(access) if access.can(Resource::Issues, Action::Read, Some(project)) => {
            login(pool, user).await
        }
        _ => Ok(None),
    }
}

/// Writes a queued value to its one link.
pub(in crate::services) async fn apply(
    pool: &DbPool,
    issue: &Issue,
    change: Change,
    job: PendingTarget,
) -> AppResult<()> {
    let Some(ActiveLink { link, repo_id, .. }) = active_link(pool, job.link).await? else {
        return Ok(());
    };
    let login = match change {
        Change::Assign(Some(user)) => match assignee_login(pool, user, issue.project_id).await? {
            Some(login) => Some(login),
            None => return Ok(()),
        },
        _ => None,
    };
    let c = connection(pool).await?;
    let repo = c.repo(pool, repo_id).await?.full_name;
    let client = c.client()?;
    let path = format!("repos/{repo}/issues/{}", link.number);
    let remote = client.get(&path).await?;
    let edit = match change {
        Change::State(state) => (remote["state"] != state).then(|| json!({ "state": state })),
        Change::Assign(None) => assignees(&remote).next().map(|_| json!({"assignees": []})),
        Change::Assign(Some(_)) => {
            let login = login.unwrap_or_default();
            let same = |other: &str| other.eq_ignore_ascii_case(&login);
            if assignees(&remote).next().is_some_and(same) {
                None
            } else {
                // Gitea refuses anyone who cannot be assigned here.
                let known = client.assignees(&repo).await?;
                known
                    .into_iter()
                    .find(|other| same(other))
                    .map(|login| json!({"assignees": [login]}))
            }
        }
    };
    if let Some(edit) = edit {
        if !job.active(pool).await? {
            return Ok(());
        }
        client.write(Method::PATCH, &path, edit).await?;
    }
    // What the webhook of this very write is compared with.
    if let Change::State(state) = change {
        sqlx::query("UPDATE gitea_links SET state=$1 WHERE id=$2")
            .bind(state)
            .bind(link.id)
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// Opens an issue for a new error when the project asked for it and the event
/// passes its filters.
///
/// Only this event reaches the count, so a failure is tried again here, not
/// left for a later event. A failed attempt may still have opened the issue,
/// so each one first looks for it: the marker is the Rustrak issue's own, and
/// a digest repeated after a crash finds it too.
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
    // One at a time: a second event waits here, then finds the link.
    let opened = outbox::serialized(issue.id, async {
        let mut result = Ok(false);
        for delay in [0, 1, 2] {
            tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
            result = open_once(pool, &r, project, issue, url).await;
            match &result {
                Ok(_) => break,
                Err(error) => log::warn!("Gitea issue for {} not opened: {error}", issue.id),
            }
        }
        result
    })
    .await?;
    if opened {
        repository::catch_up(pool, issue, LinkAction::AutoCreate).await?;
    }
    Ok(())
}

/// Whether it linked an issue, opened now or by an earlier attempt.
async fn open_once(
    pool: &DbPool,
    r: &Binding,
    project: &Project,
    issue: &Issue,
    url: &str,
) -> AppResult<bool> {
    let linked: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM gitea_active_links WHERE issue_id=$1)")
            .bind(issue.id)
            .fetch_one(pool)
            .await?;
    if linked {
        return Ok(false);
    }
    let c = connection(pool).await?;
    let repo = c.repo(pool, r.repo_id).await?;
    let client = c.client()?;
    let tag = format!("<!-- rustrak-{} -->", issue.id.simple());
    let since = rfc3339(Utc::now().min(issue.first_seen) - chrono::Duration::hours(1));
    let query = [
        ("state", "all"),
        ("type", "issues"),
        ("created_by", c.username.as_str()),
        ("since", since.as_str()),
    ];
    let path = format!("repos/{}/issues", repo.full_name);
    let recent = client.pages(&path, &query, usize::MAX).await?;
    let found = recent
        .into_iter()
        .find(|v| v["body"].as_str().is_some_and(|body| body.contains(&tag)));
    let remote = match found {
        Some(remote) => remote,
        None => {
            let draft = defaults(pool, r, project, issue, url).await?;
            let input = CreateGiteaIssue::default();
            open(&client, &repo, draft, input, Some(&tag)).await?
        }
    };
    let link = insert_link(&mut *pool.acquire().await?, issue, &repo, &remote).await?;
    repository::record_link("gitea_link", pool, issue.id, None, &link, "created").await;
    Ok(true)
}
