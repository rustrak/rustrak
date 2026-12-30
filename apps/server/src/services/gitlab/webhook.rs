//! Standard Webhooks authentication and transactional delivery deduplication.
use super::{Client, connection, invalid};
use crate::{
    db::{Db, DbPool},
    error::{AppError, AppResult},
    models::{
        github::{IssueLink, RepoCommit},
        rbac::{Access, Action, Resource},
    },
    services::{
        IssueService, IssueSocialService,
        repository::{self, Field, outbox},
    },
};
use actix_web::HttpRequest;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use uuid::Uuid;

type Conn = <Db as sqlx::Database>::Connection;

pub(super) fn decode_key(key: &str) -> Option<Vec<u8>> {
    STANDARD
        .decode(key.strip_prefix("whsec_")?)
        .ok()
        .filter(|v| v.len() >= 32)
}

fn unauthorized() -> AppError {
    AppError::Unauthorized("Invalid GitLab webhook".into())
}

fn verify(key: &str, message: &str, time: &str, signatures: &str, body: &[u8]) -> AppResult<i64> {
    let sent = time.parse::<i64>().map_err(|_| unauthorized())?;
    if Utc::now().timestamp().abs_diff(sent) > 300
        || message.is_empty()
        || message.len() > 200
        || message.contains('.')
    {
        return Err(unauthorized());
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(&decode_key(key).ok_or_else(unauthorized)?)
        .map_err(|_| unauthorized())?;
    mac.update(format!("{message}.{time}.").as_bytes());
    mac.update(body);
    if !signatures
        .split_ascii_whitespace()
        .filter_map(|s| STANDARD.decode(s.strip_prefix("v1,")?).ok())
        .any(|s| mac.clone().verify_slice(&s).is_ok())
    {
        return Err(unauthorized());
    }
    Ok(sent)
}

fn id(v: &Value) -> AppResult<i64> {
    v.as_i64().filter(|i| *i > 0).ok_or_else(unauthorized)
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

// A change to an unmapped user still supersedes older assignments.
// Only an explicitly empty list can clear the local assignee.
enum Assignment {
    Unchanged,
    Unmapped,
    Clear,
    User(i32, Box<Access>),
}

struct Delivery<'a> {
    project: i64,
    payload: &'a Value,
    author: String,
    assigned: Assignment,
    sent: i64,
}

impl Delivery<'_> {
    async fn apply(&self, tx: &mut Conn) -> AppResult<Vec<(Uuid, Field)>> {
        let v = self.payload;
        let attrs = &v["object_attributes"];
        let note = v["object_kind"] == "note";
        let issue = if note { &v["issue"] } else { attrs };
        if issue["confidential"] != false
            || attrs["confidential"] == true
            || attrs["internal"] == true
            || issue["project_id"] != self.project
        {
            return Ok(vec![]);
        }
        if note
            && (attrs["noteable_type"] != "Issue"
                || attrs["internal"] != false
                || attrs["system"] != false
                || attrs["action"] != "create"
                || attrs["noteable_id"] != issue["id"]
                || attrs["project_id"] != self.project
                || attrs["author_id"] != v["user"]["id"])
        {
            return Ok(vec![]);
        }
        let iid = id(&issue["iid"])?;
        let links = sqlx::query_as::<_, IssueLink>(
            "SELECT l.*
             FROM gitlab_links l
             JOIN gitlab_active_targets t ON l.binding=t.binding
             JOIN gitlab_repositories r ON r.binding=t.source_binding
             JOIN issues i ON i.id=l.issue_id
             AND i.project_id=r.project_id
             WHERE t.gitlab_project_id=$1
             AND t.bound_at<=$3 AND l.number=$2
             AND r.bound_at<=$3",
        )
        .bind(self.project)
        .bind(iid)
        .bind(self.sent)
        .fetch_all(&mut *tx)
        .await?;
        let mut changes = Vec::new();
        for link in links {
            let local = link.issue_id;
            if note {
                let n = id(&attrs["id"])?;
                if sqlx::query(
                    "INSERT INTO gitlab_notes(link_id, note_id) VALUES($1, $2)
                     ON CONFLICT DO NOTHING",
                )
                .bind(link.id)
                .bind(n)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                    == 1
                {
                    let data = json!({"source":"gitlab","text":text(&attrs["note"]),"author":self.author,"url":format!("{}#note_{n}",link.url)});
                    IssueSocialService::add_activity_on(tx, local, None, "note", &data.to_string())
                        .await?;
                }
                continue;
            }
            let Some(revision) = super::revision(&v["changes"]["updated_at"]["current"])
                .or_else(|| super::revision(&attrs["updated_at"]))
            else {
                continue;
            };
            // Membership checks can finish out of order. A hook contains a
            // full snapshot but only its changed fields advance on this link.
            if let Some(title) = v["changes"]["title"]["current"].as_str() {
                sqlx::query(
                    "UPDATE gitlab_links SET title=$1, title_updated_us=$2
                     WHERE id=$3 AND (title_updated_us IS NULL OR title_updated_us < $2)",
                )
                .bind(title)
                .bind(revision)
                .bind(link.id)
                .execute(&mut *tx)
                .await?;
            }
            let transition = match (text(&attrs["action"]), text(&attrs["state"])) {
                ("close", "closed") => Some(("closed", "resolved")),
                ("reopen", "opened") => Some(("open", "unresolved")),
                _ => None,
            };
            // Claim the state revision even for a no-op reopen. The cached
            // state and the local transition must use the same ordering.
            let mut status_change = None;
            if let Some((state, next)) = transition
                && sqlx::query(
                    "UPDATE gitlab_links SET state=$1, state_updated_us=$2
                     WHERE id=$3 AND (state_updated_us IS NULL OR state_updated_us < $2)",
                )
                .bind(state)
                .bind(revision)
                .bind(link.id)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                    == 1
            {
                status_change = Some(next);
            }
            let assigned = !matches!(self.assigned, Assignment::Unchanged)
                && sqlx::query(
                    "UPDATE gitlab_links SET assignee_updated_us=$1
                     WHERE id=$2 AND (assignee_updated_us IS NULL OR assignee_updated_us < $1)",
                )
                .bind(revision)
                .bind(link.id)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                    == 1;
            if status_change.is_none() && !assigned {
                continue;
            }
            let (project, status): (i32, String) =
                sqlx::query_as("SELECT project_id, status FROM issues WHERE id=$1")
                    .bind(local)
                    .fetch_one(&mut *tx)
                    .await?;
            if let Some(next) = status_change
                && next != status
            {
                IssueService::set_status_on(tx, local, Some(project), next, None).await?;
                let data =
                    json!({"source":"gitlab","author":self.author,"url":link.url,"status":next});
                IssueSocialService::add_activity_on(
                    tx,
                    local,
                    None,
                    "set_status",
                    &data.to_string(),
                )
                .await?;
                changes.push((local, Field::Status));
            }
            let target = match &self.assigned {
                Assignment::User(uid, access)
                    if access.can(Resource::Issues, Action::Read, Some(project)) =>
                {
                    Some(Some(*uid))
                }
                Assignment::Clear => Some(None),
                _ => None,
            };
            if assigned
                && let Some(user) = target
                && repository::assign_on(tx, local, user, None).await?
            {
                let data = json!({"source":"gitlab","author":self.author,"url":link.url,"assigned_to":user});
                IssueSocialService::add_activity_on(
                    tx,
                    local,
                    None,
                    "gitlab_assign",
                    &data.to_string(),
                )
                .await?;
                changes.push((local, Field::Assignee));
            }
        }
        Ok(changes)
    }
}

async fn assignment(pool: &DbPool, v: &Value) -> AppResult<Assignment> {
    let changes = &v["changes"];
    let assignee = if let Some(users) = changes["assignees"]["current"].as_array() {
        let Some(first) = users.first() else {
            return Ok(Assignment::Clear);
        };
        first
    } else if let Some(ids) = changes["assignee_ids"]["current"].as_array() {
        let Some(first) = ids.first() else {
            return Ok(Assignment::Clear);
        };
        let Some(user) = v["assignees"]
            .as_array()
            .and_then(|users| users.iter().find(|u| u["id"] == *first))
        else {
            return Ok(Assignment::Unmapped);
        };
        user
    } else {
        return Ok(Assignment::Unchanged);
    };
    let Some(login) = assignee["username"].as_str() else {
        return Ok(Assignment::Unmapped);
    };
    let Some(uid) =
        sqlx::query_scalar::<_, i32>("SELECT id FROM users WHERE LOWER(gitlab_login)=LOWER($1)")
            .bind(login)
            .fetch_optional(pool)
            .await?
    else {
        return Ok(Assignment::Unmapped);
    };
    let Some(access) = repository::assignee_access(pool, uid).await? else {
        return Ok(Assignment::Unmapped);
    };
    Ok(Assignment::User(uid, Box::new(access)))
}

/// Verify the unmodified request body before contacting GitLab. No network
/// calls run inside the transaction that claims the delivery.
pub(crate) async fn handle(pool: &DbPool, req: &HttpRequest, body: &[u8]) -> AppResult<()> {
    let header = |name: &str| {
        req.headers()
            .get(name)
            .and_then(|h| h.to_str().ok())
            .unwrap_or_default()
    };
    let mut v: Value = serde_json::from_slice(body).map_err(|_| unauthorized())?;
    let project = id(&v["project"]["id"])?;
    let c = connection(pool).await?;
    let key = sqlx::query_scalar::<_, String>(
        "SELECT signing_token
         FROM gitlab_projects
         WHERE gitlab_project_id=$1
         AND generation=$2",
    )
    .bind(project)
    .bind(&c.generation)
    .fetch_optional(pool)
    .await?
    .ok_or_else(unauthorized)?;
    let message = header("webhook-id");
    let sent = verify(
        &key,
        message,
        header("webhook-timestamp"),
        header("webhook-signature"),
        body,
    )?;
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1
         FROM gitlab_deliveries
         WHERE gitlab_project_id=$1
         AND delivery=$2)",
    )
    .bind(project)
    .bind(message)
    .fetch_one(pool)
    .await?
    {
        outbox::resume(pool, project, message);
        return Ok(());
    }
    let kind = text(&v["object_kind"]).to_owned();
    // GitLab disables a webhook after four failed deliveries in a row, so an
    // event Rustrak has no use for is accepted and ignored, never refused.
    let actor = match kind.as_str() {
        "push" if v["project_id"] == project => &v["user_id"],
        "issue" | "note" => &v["user"]["id"],
        _ => return Ok(()),
    };
    if *actor == c.bot_id || v["user"]["bot"] == true {
        return Ok(());
    }
    // The signature proves GitLab sent this, and GitLab already decided the
    // person could do it. As with GitHub, their role is not checked again.
    let author = text(&v["user"]["username"]).to_owned();
    let client = c.client()?;
    // GitLab can omit confidentiality from the embedded issue in a
    // Note Hook. Never infer visibility from the note alone.
    if kind == "note"
        && v["object_attributes"]["noteable_type"] == "Issue"
        && v["object_attributes"]["internal"] == false
        && v["issue"]["project_id"] == project
        && v["issue"]["confidential"].is_null()
    {
        let iid = id(&v["issue"]["iid"])?;
        let issue = client
            .get(&format!("projects/{project}/issues/{iid}"), &[])
            .await?;
        if issue["project_id"] == project && issue["iid"] == iid && issue["id"] == v["issue"]["id"]
        {
            v["issue"]["confidential"] = issue["confidential"].clone();
        }
    }
    let assigned = if kind == "issue" {
        assignment(pool, &v).await?
    } else {
        Assignment::Unchanged
    };
    let delivery = Delivery {
        project,
        payload: &v,
        author,
        assigned,
        sent,
    };
    let commits = if kind == "push" {
        commits(&client, project, &v, c.bot_id).await?
    } else {
        vec![]
    };
    let mut tx = crate::db::begin_write(pool).await?;
    if sqlx::query("UPDATE gitlab_connection SET last_webhook_at=$1 WHERE generation=$2")
        .bind(Utc::now())
        .bind(c.generation)
        .execute(&mut *tx)
        .await?
        .rows_affected()
        == 0
    {
        return Err(unauthorized());
    }
    // The connection row is locked. A removal or key rotation may have
    // committed while GitLab was checking the author's membership.
    if !sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM gitlab_projects
                       WHERE gitlab_project_id=$1 AND signing_token=$2)",
    )
    .bind(project)
    .bind(&key)
    .fetch_one(&mut *tx)
    .await?
    {
        return Err(unauthorized());
    }
    sqlx::query("DELETE FROM gitlab_deliveries WHERE sent_at<$1")
        .bind(Utc::now().timestamp() - 300)
        .execute(&mut *tx)
        .await?;
    if sqlx::query(
        "INSERT INTO gitlab_deliveries(gitlab_project_id, delivery, sent_at) VALUES($1, $2,
         $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(project)
    .bind(message)
    .bind(sent)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 0
    {
        tx.rollback().await?;
        outbox::resume(pool, project, message);
        return Ok(());
    }
    let changes = if kind == "push" {
        save_push(&mut tx, project, sent, &commits).await?
    } else {
        delivery.apply(&mut tx).await?
    };
    let origin = (kind == "issue")
        .then(|| v["object_attributes"]["iid"].as_i64())
        .flatten();
    for &(issue, field) in &changes {
        outbox::enqueue(&mut tx, issue, field, project, message, origin).await?;
    }
    tx.commit().await?;
    if !changes.is_empty() {
        crate::failpoint!("gitlab.after_commit_before_relay");
        outbox::resume(pool, project, message);
    }
    Ok(())
}

fn sha(v: &Value) -> AppResult<&str> {
    let s = text(v);
    if !matches!(s.len(), 40 | 64) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("Invalid GitLab commit ID"));
    }
    Ok(s)
}

async fn commits(client: &Client, id: i64, v: &Value, bot: i64) -> AppResult<Vec<RepoCommit>> {
    let repo = client.project(id, bot).await?;
    if v["ref"] != format!("refs/heads/{}", repo.default_branch) {
        return Ok(vec![]);
    }
    let mut pushed = v["commits"].as_array().cloned().unwrap_or_default();
    let total = v["total_commits_count"].as_u64().unwrap_or_default() as usize;
    if total > pushed.len() {
        // GitLab sends only the newest twenty. Compare the exact pushed range
        // and ask for per-commit diffs: the compare diff combines all changes.
        let before = sha(&v["before"])?;
        let after = sha(&v["after"])?;
        let base = format!("projects/{id}/repository");
        let missing = if before.bytes().all(|b| b == b'0') {
            client
                .pages(&format!("{base}/commits"), &[("ref_name", after)])
                .await?
                .into_iter()
                .take(total)
                .collect::<Vec<_>>()
        } else {
            let compared = client
                .get(
                    &format!("{base}/compare"),
                    &[("from", before), ("to", after), ("straight", "true")],
                )
                .await?;
            compared["commits"].as_array().cloned().unwrap_or_default()
        };
        let mut seen: std::collections::HashSet<_> =
            pushed.iter().map(|c| text(&c["id"]).to_string()).collect();
        for mut c in missing {
            let hash = sha(&c["id"])?;
            if !seen.insert(hash.to_string()) {
                continue;
            }
            let diffs = client
                .pages(&format!("{base}/commits/{hash}/diff"), &[])
                .await?;
            c["modified"] = json!(
                diffs
                    .iter()
                    .flat_map(|d| [&d["old_path"], &d["new_path"]])
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
            );
            pushed.push(c);
        }
        if pushed.len() < total {
            return Err(invalid("GitLab returned an incomplete push"));
        }
    }
    pushed
        .iter()
        .map(|c| {
            let hash = sha(&c["id"])?;
            let files: Vec<_> = ["added", "modified", "removed"]
                .into_iter()
                .flat_map(|k| c[k].as_array().into_iter().flatten())
                .filter_map(Value::as_str)
                .collect();
            let date = c["timestamp"]
                .as_str()
                .unwrap_or_else(|| text(&c["committed_date"]));
            Ok(RepoCommit {
                repo_full_name: repo.full_name.clone(),
                sha: hash.into(),
                message: text(&c["message"]).into(),
                author_name: c["author"]["name"]
                    .as_str()
                    .unwrap_or_else(|| text(&c["author_name"]))
                    .into(),
                author_login: None,
                url: format!("{}/-/commit/{hash}", repo.html_url),
                files: json!(files).to_string(),
                committed_at: DateTime::parse_from_rfc3339(date)
                    .map_err(|_| invalid("Invalid GitLab commit date"))?
                    .with_timezone(&Utc),
            })
        })
        .collect()
}

async fn save_push(
    tx: &mut Conn,
    project: i64,
    sent: i64,
    commits: &[RepoCommit],
) -> AppResult<Vec<(Uuid, Field)>> {
    let projects: Vec<(i32, String, String)> = sqlx::query_as(
        "SELECT r.project_id, p.slug, r.binding
         FROM gitlab_repositories r
         JOIN projects p ON p.id=r.project_id
         WHERE r.gitlab_project_id=$1
         AND r.bound_at<=$2
         ORDER BY r.project_id",
    )
    .bind(project)
    .bind(sent)
    .fetch_all(&mut *tx)
    .await?;
    let mut changes = Vec::new();
    for (id, slug, binding) in projects {
        let targets = [(id, slug.to_ascii_uppercase())];
        for c in commits {
            let inserted = sqlx::query(
                "INSERT INTO gitlab_commits(binding, repo_full_name, sha, message, author_name,
                 author_login, url, files, committed_at) VALUES($1, $2, $3, $4, $5, $6, $7, $8, $9)
                 ON CONFLICT DO NOTHING",
            )
            .bind(&binding)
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
            if inserted.rows_affected() > 0 {
                changes.extend(
                    repository::resolve_fixed("gitlab", tx, &targets, c)
                        .await?
                        .into_iter()
                        .map(|id| (id, Field::Status)),
                );
            }
        }
    }
    Ok(changes)
}
