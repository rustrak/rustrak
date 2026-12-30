//! What Gitea says changed. The signature proves who sent a delivery, not
//! that it is new: it has no time, and an administrator can send it again. So
//! a payload only says what to read, and what is read back is what applies.
use super::{
    Connection, connection,
    sync::{ActiveLink, active_link, assignees, state},
};
use crate::{
    db::DbPool,
    error::{AppError, AppResult},
    models::{
        github::RepoCommit,
        rbac::{Action, Resource},
    },
    services::{
        IssueService, IssueSocialService,
        github::verify_signature,
        repository::{self, Field, http::RequestError, outbox},
    },
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

pub(crate) async fn handle(
    pool: &DbPool,
    event: &str,
    signature: &str,
    body: &[u8],
) -> AppResult<()> {
    let c = connection(pool).await?;
    if !verify_signature(&c.webhook_secret, body, &format!("sha256={signature}")) {
        return Err(AppError::Unauthorized("Invalid Gitea webhook".into()));
    }
    let payload: Value = serde_json::from_slice(body).map_err(|_| {
        AppError::Validation("Set the webhook's content type to application/json".into())
    })?;
    sqlx::query("UPDATE gitea_connection SET last_webhook_at=$1")
        .bind(Utc::now())
        .execute(pool)
        .await?;
    let Some(repo) = payload["repository"]["id"].as_i64() else {
        return Ok(());
    };
    let work = Delivery {
        pool: pool.clone(),
        connection: c,
        repo,
        payload,
    };
    let event = event.to_owned();
    // Gitea hangs up after five seconds and does not try again, so the work
    // goes on without it.
    tokio::spawn(async move {
        match event.as_str() {
            "issues" => work.issue().await,
            "issue_comment" => work.comment().await,
            "push" => work.push().await,
            _ => Ok(()),
        }
    })
    .await
    .map_err(|_| AppError::Internal("Gitea webhook failed".into()))?
}

struct Delivery {
    pool: DbPool,
    connection: Connection,
    repo: i64,
    payload: Value,
}

impl Delivery {
    /// The links to the issue this is about, with its number.
    async fn links(&self) -> AppResult<(i64, Vec<(i32, Uuid)>)> {
        let number = self.payload["issue"]["number"].as_i64().unwrap_or_default();
        let links = sqlx::query_as(
            "SELECT id, issue_id FROM gitea_active_links WHERE repo_id=$1 AND number=$2 ORDER BY id",
        )
        .bind(self.repo)
        .bind(number)
        .fetch_all(&self.pool)
        .await?;
        Ok((number, links))
    }

    async fn issue(&self) -> AppResult<()> {
        let (number, links) = self.links().await?;
        if links.is_empty() {
            return Ok(());
        }
        let repo = self.connection.repo(&self.pool, self.repo).await?;
        let path = format!("repos/{}/issues/{number}", repo.full_name);
        let client = self.connection.client()?;
        for (link, issue) in links {
            // Read under the lock Rustrak's own writes hold, so this never
            // sees one of them half done.
            outbox::serialized(issue, async {
                match client.get(&path).await {
                    Ok(remote) => self.follow(link, &remote).await,
                    Err(RequestError::Http(404)) => Ok(()),
                    Err(error) => Err(error.into()),
                }
            })
            .await?;
        }
        Ok(())
    }

    /// Who the issue should be assigned to in Rustrak: `None` leaves it. As
    /// with GitHub the first assignee counts, and only an empty list clears.
    async fn assignee(&self, remote: &Value, project: i32) -> AppResult<Option<Option<i32>>> {
        if !matches!(text(&self.payload["action"]), "assigned" | "unassigned") {
            return Ok(None);
        }
        let Some(login) = assignees(remote).next() else {
            return Ok(Some(None));
        };
        let user: Option<i32> =
            sqlx::query_scalar("SELECT id FROM users WHERE LOWER(gitea_login)=LOWER($1)")
                .bind(login)
                .fetch_optional(&self.pool)
                .await?;
        let Some(user) = user else {
            return Ok(None);
        };
        let access = repository::assignee_access(&self.pool, user).await?;
        Ok(access
            .is_some_and(|a| a.can(Resource::Issues, Action::Read, Some(project)))
            .then_some(Some(user)))
    }

    async fn follow(&self, id: i32, remote: &Value) -> AppResult<()> {
        let Some(ActiveLink {
            link, project_id, ..
        }) = active_link(&self.pool, id).await?
        else {
            return Ok(());
        };
        let state = state(remote)?;
        let assignee = self.assignee(remote, project_id).await?;
        let data = json!({
            "source": "gitea", "author": text(&self.payload["sender"]["login"]), "url": link.url,
        });
        let activity = |key: &str, value: Value| {
            let mut data = data.clone();
            data[key] = value;
            data.to_string()
        };
        let mut changed = vec![];
        let mut tx = crate::db::begin_write(&self.pool).await?;
        // An edit still on its way to Gitea is newer than what was read.
        let waiting: Vec<String> =
            sqlx::query_scalar("SELECT kind FROM repository_outbox WHERE gitea_link=$1")
                .bind(id)
                .fetch_all(&mut *tx)
                .await?;
        let waits = |field: Field| waiting.iter().any(|kind| kind == field.kind());
        sqlx::query("UPDATE gitea_links SET title=$1 WHERE id=$2")
            .bind(text(&remote["title"]))
            .bind(id)
            .execute(&mut *tx)
            .await?;
        if state != link.state && !waits(Field::Status) {
            sqlx::query("UPDATE gitea_links SET state=$1 WHERE id=$2")
                .bind(state)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            let next = if state == "closed" {
                crate::models::STATUS_RESOLVED
            } else {
                crate::models::STATUS_UNRESOLVED
            };
            let status: String = sqlx::query_scalar("SELECT status FROM issues WHERE id=$1")
                .bind(link.issue_id)
                .fetch_one(&mut *tx)
                .await?;
            if status != next {
                IssueService::set_status_on(&mut tx, link.issue_id, Some(project_id), next, None)
                    .await?;
                let data = activity("status", json!(next));
                IssueSocialService::add_activity_on(
                    &mut tx,
                    link.issue_id,
                    None,
                    "set_status",
                    &data,
                )
                .await?;
                outbox::local(&mut tx, link.issue_id, Field::Status, Some(id)).await?;
                changed.push(Field::Status);
            }
        }
        if let Some(user) = assignee
            && !waits(Field::Assignee)
            && repository::assign_on(&mut tx, link.issue_id, user, Some(id)).await?
        {
            let data = activity("assigned_to", json!(user));
            IssueSocialService::add_activity_on(
                &mut tx,
                link.issue_id,
                None,
                "gitea_assign",
                &data,
            )
            .await?;
            changed.push(Field::Assignee);
        }
        tx.commit().await?;
        for field in changed {
            let sync = repository::mirror(self.pool.clone(), link.issue_id, field, None);
            repository::spawn("Gitea webhook sync", sync);
        }
        Ok(())
    }

    async fn comment(&self) -> AppResult<()> {
        let (number, links) = self.links().await?;
        let Some(id) = self.payload["comment"]["id"].as_i64() else {
            return Ok(());
        };
        if links.is_empty() || self.payload["action"] != "created" {
            return Ok(());
        }
        let repo = self.connection.repo(&self.pool, self.repo).await?;
        let path = format!("repos/{}/issues/comments/{id}", repo.full_name);
        let comment = match self.connection.client()?.get(&path).await {
            Err(RequestError::Http(404)) => return Ok(()),
            comment => comment?,
        };
        let body = text(&comment["body"]);
        let own = body
            .trim_end()
            .lines()
            .last()
            .is_some_and(|line| line.starts_with("<!-- rustrak-"));
        if own || !text(&comment["issue_url"]).ends_with(&format!("/issues/{number}")) {
            return Ok(());
        }
        let data = json!({
            "source": "gitea", "text": body, "author": text(&comment["user"]["login"]),
            "url": text(&comment["html_url"]),
        })
        .to_string();
        let mut tx = crate::db::begin_write(&self.pool).await?;
        for (link, issue) in links {
            // Copied already, or unlinked while the comment was read.
            let new = sqlx::query(
                "INSERT INTO gitea_comments(link_id, comment_id)
                 SELECT id, $2 FROM gitea_links WHERE id=$1 ON CONFLICT DO NOTHING",
            )
            .bind(link)
            .bind(id)
            .execute(&mut *tx)
            .await?;
            if new.rows_affected() == 1 {
                IssueSocialService::add_activity_on(&mut tx, issue, None, "note", &data).await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// Keeps the commits pushed to the default branch, and resolves the
    /// issues they say they fix.
    async fn push(&self) -> AppResult<()> {
        let projects: Vec<(i32, String)> = sqlx::query_as(
            "SELECT r.project_id, UPPER(p.slug) FROM gitea_repositories r
             JOIN projects p ON p.id=r.project_id WHERE r.repo_id=$1 ORDER BY r.project_id",
        )
        .bind(self.repo)
        .fetch_all(&self.pool)
        .await?;
        let total = self.payload["total_commits"].as_u64().unwrap_or_default() as usize;
        let (before, after) = (text(&self.payload["before"]), text(&self.payload["after"]));
        if projects.is_empty() || total == 0 || after.bytes().all(|b| b == b'0') {
            return Ok(());
        }
        let repo = self.connection.repo(&self.pool, self.repo).await?;
        if self.payload["ref"] != format!("refs/heads/{}", repo.default_branch) {
            return Ok(());
        }
        let client = self.connection.client()?;
        let commits = client.pushed(&repo.full_name, before, after, total).await?;
        let commits = commits
            .iter()
            .map(|c| commit(c, &repo.full_name).ok_or(RequestError::InvalidResponse))
            .collect::<Result<Vec<_>, _>>()?;
        let mut resolved = vec![];
        let mut tx = crate::db::begin_write(&self.pool).await?;
        for project in &projects {
            for c in &commits {
                let new = sqlx::query(
                    "INSERT INTO gitea_commits(project_id, repo_full_name, sha, message,
                       author_name, author_login, url, files, committed_at)
                     SELECT project_id, $3, $4, $5, $6, $7, $8, $9, $10
                     FROM gitea_repositories WHERE project_id=$1 AND repo_id=$2
                     ON CONFLICT DO NOTHING",
                )
                .bind(project.0)
                .bind(self.repo)
                .bind(&c.repo_full_name)
                .bind(&c.sha)
                .bind(&c.message)
                .bind(&c.author_name)
                .bind(&c.author_login)
                .bind(&c.url)
                .bind(&c.files)
                .bind(c.committed_at)
                .execute(&mut *tx)
                .await?;
                // Seen before: a delivery sent again resolves nothing again.
                if new.rows_affected() == 1 {
                    let targets = std::slice::from_ref(project);
                    let fixed = repository::resolve_fixed("gitea", &mut tx, targets, c).await?;
                    resolved.extend(fixed);
                }
            }
        }
        tx.commit().await?;
        for issue in resolved {
            let sync = repository::mirror_status(self.pool.clone(), issue);
            repository::spawn("Gitea webhook sync", sync);
        }
        Ok(())
    }
}

fn commit(c: &Value, repo: &str) -> Option<RepoCommit> {
    let files: Vec<_> = c["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|file| file["filename"].as_str())
        .collect();
    let date = c["commit"]["committer"]["date"].as_str()?;
    Some(RepoCommit {
        repo_full_name: repo.into(),
        sha: c["sha"].as_str()?.into(),
        message: text(&c["commit"]["message"]).trim_end().into(),
        author_name: text(&c["commit"]["author"]["name"]).into(),
        author_login: c["author"]["login"].as_str().map(String::from),
        url: text(&c["html_url"]).into(),
        files: json!(files).to_string(),
        committed_at: DateTime::parse_from_rfc3339(date).ok()?.with_timezone(&Utc),
    })
}
