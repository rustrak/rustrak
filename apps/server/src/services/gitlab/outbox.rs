//! Work accepted with a link or delivery, one row per destination. The
//! immediate path and the recovery worker share the same per-issue lock.
//! No database transaction spans a provider request.
use super::{Conn, binding, sync};
use crate::{
    db::DbPool,
    error::{AppError, AppResult},
    models::{STATUS_RESOLVED, STATUS_UNRESOLVED, github::IssueLink},
    services::{
        IssueService,
        github::GitHubService,
        issue_social::{ACTING_PLUGIN, acting_plugin},
        repository::{self, Adapter, Change, Field},
    },
};
use chrono::Utc;
use uuid::Uuid;

pub(super) async fn backlink(tx: &mut Conn, link: &IssueLink, note: &str) -> AppResult<i64> {
    Ok(sqlx::query_scalar(
        "INSERT INTO gitlab_outbox(issue_id,source_binding,gitlab_link,kind,value)
         SELECT l.issue_id,t.source_binding,l.id,'backlink',$2 FROM gitlab_links l
         JOIN gitlab_active_targets t ON t.binding=l.binding WHERE l.id=$1 RETURNING id",
    )
    .bind(link.id)
    .bind(note)
    .fetch_one(tx)
    .await?)
}

/// A core permission grants a plugin the local edit. Publishing it takes the
/// GitLab capability, and reaches only the calling project's own repository.
/// `None` when it may not publish, else whether that limit applies.
fn primary_only() -> Option<bool> {
    ACTING_PLUGIN
        .try_with(|plugin| plugin.gitlab.then_some(true))
        .unwrap_or(Some(false))
}

/// Queues the field as the caller's transaction leaves it, replacing what
/// waits for the same links. What a plugin may not publish is never queued,
/// so it neither reaches GitLab nor drops the value someone else queued.
pub(in crate::services) async fn local(tx: &mut Conn, issue: Uuid, field: Field) -> AppResult<()> {
    let Some(primary_only) = primary_only() else {
        return Ok(());
    };
    let kind = match field {
        Field::Status => "status",
        Field::Assignee => "assignee",
    };
    sqlx::query(
        "DELETE FROM gitlab_outbox WHERE issue_id=$1 AND kind=$2 AND gitlab_link IN (
             SELECT l.id FROM gitlab_links l JOIN gitlab_active_targets t ON t.binding=l.binding
             WHERE l.issue_id=$1 AND (NOT $3 OR t.binding=t.source_binding))",
    )
    .bind(issue)
    .bind(kind)
    .bind(primary_only)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO gitlab_outbox(issue_id,source_binding,gitlab_link,kind,value)
         SELECT i.id,r.binding,l.id,$2,
                CASE WHEN $2='status' THEN i.status
                     WHEN i.assigned_to IS NULL THEN NULL
                     WHEN COALESCE(i.assignee_type,'user')='user' THEN CAST(i.assigned_to AS TEXT)
                     ELSE i.assignee_type END
         FROM issues i JOIN gitlab_repositories r ON r.project_id=i.project_id
         JOIN gitlab_active_targets t ON t.source_binding=r.binding
         JOIN gitlab_links l ON l.binding=t.binding AND l.issue_id=i.id
         WHERE i.id=$1 AND (NOT $3 OR t.binding=r.binding) ORDER BY l.id",
    )
    .bind(issue)
    .bind(kind)
    .bind(primary_only)
    .execute(tx)
    .await?;
    Ok(())
}

/// Queues a new local comment for the issue's links. The marker, which GitLab
/// does not show, tells a retry whether this one was already accepted.
pub(in crate::services) async fn comment(
    tx: &mut Conn,
    issue: Uuid,
    user: Option<i32>,
    text: &str,
) -> AppResult<()> {
    let Some(primary_only) = primary_only() else {
        return Ok(());
    };
    let login: Option<String> = sqlx::query_scalar("SELECT gitlab_login FROM users WHERE id=$1")
        .bind(user)
        .fetch_optional(&mut *tx)
        .await?
        .flatten();
    let body = repository::comment_body(
        login.map(|login| format!("@{login}")),
        acting_plugin().as_deref(),
        text,
    );
    sqlx::query(
        "INSERT INTO gitlab_outbox(issue_id,source_binding,gitlab_link,kind,value)
         SELECT i.id,r.binding,l.id,'comment',$2
         FROM issues i JOIN gitlab_repositories r ON r.project_id=i.project_id
         JOIN gitlab_active_targets t ON t.source_binding=r.binding
         JOIN gitlab_links l ON l.binding=t.binding AND l.issue_id=i.id
         WHERE i.id=$1 AND (NOT $3 OR t.binding=r.binding) ORDER BY l.id",
    )
    .bind(issue)
    .bind(format!(
        "{body}\n\n<!-- rustrak-{} -->",
        Uuid::new_v4().simple()
    ))
    .bind(primary_only)
    .execute(tx)
    .await?;
    Ok(())
}

/// Capture the exact links, not a list to rediscover after a reconnect.
/// An issue hook excludes its source. A push has no originating issue.
pub(super) async fn enqueue(
    tx: &mut Conn,
    issue: Uuid,
    field: Field,
    project: i64,
    delivery: &str,
    iid: Option<i64>,
) -> AppResult<()> {
    let (binding, status, user): (String, String, Option<i32>) = sqlx::query_as(
        "SELECT r.binding,i.status,i.assigned_to FROM issues i
         JOIN gitlab_repositories r ON r.project_id=i.project_id WHERE i.id=$1",
    )
    .bind(issue)
    .fetch_one(&mut *tx)
    .await?;
    let origin: Option<i32> = if let Some(number) = iid {
        Some(sqlx::query_scalar(
            "SELECT l.id FROM gitlab_links l JOIN gitlab_active_targets t ON t.binding=l.binding
             WHERE l.issue_id=$1 AND t.gitlab_project_id=$2 AND l.number=$3 AND t.source_binding=$4",
        ).bind(issue).bind(project).bind(number).bind(&binding).fetch_one(&mut *tx).await?)
    } else {
        None
    };
    let (kind, value) = match field {
        Field::Status => ("status", Some(status)),
        Field::Assignee => ("assignee", user.map(|id| id.to_string())),
    };
    // Supersede even work targeting the new origin. Its own write must
    // never come back to it through an earlier delivery.
    sqlx::query("DELETE FROM gitlab_outbox WHERE issue_id=$1 AND kind=$2")
        .bind(issue)
        .bind(kind)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO gitlab_outbox(issue_id,source_binding,origin_link,kind,value,project,delivery,gitlab_link,github_link,github_app,github_project)
         SELECT $1,$2,$3,$4,$5,$6,$7,d.lab,d.hub,d.app,d.project FROM (
             SELECT l.id AS lab,NULL AS hub,NULL AS app,NULL AS project FROM gitlab_links l
             JOIN gitlab_active_targets t ON t.binding=l.binding
             WHERE l.issue_id=$1 AND t.source_binding=$2 AND l.id IS DISTINCT FROM $3
             UNION ALL
             SELECT NULL,h.id,a.id,r.project_id FROM issue_external_links h
             JOIN issues i ON i.id=h.issue_id
             JOIN github_app a ON a.id=1
             LEFT JOIN project_repositories r ON r.project_id=i.project_id AND lower(r.repo_full_name)=lower(h.repo_full_name)
             WHERE h.issue_id=$1
         ) d",
    ).bind(issue).bind(binding).bind(origin).bind(kind).bind(value).bind(project).bind(delivery)
        .execute(tx).await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct Pending {
    id: i64,
    issue_id: Uuid,
    kind: String,
    value: Option<String>,
    gitlab_link: Option<i32>,
    github_link: Option<i32>,
    attempts: i32,
}

impl Pending {
    /// A linked issue can be deleted, or its access lost, for good. With the
    /// backoff, twenty attempts outlast an outage of about fourteen hours.
    fn max_attempts(&self) -> i32 {
        if self.kind == "backlink" { 5 } else { 20 }
    }

    async fn send(&self, pool: &DbPool) -> AppResult<()> {
        let issue = IssueService::get_by_id(pool, self.issue_id).await?;
        if matches!(self.kind.as_str(), "backlink" | "comment") {
            let Some(r) = binding(pool, issue.project_id).await? else {
                return Ok(());
            };
            let Some((project, number)) = sqlx::query_as::<_, (i64, i64)>(
                "SELECT t.gitlab_project_id,l.number FROM gitlab_links l
                 JOIN gitlab_active_targets t ON t.binding=l.binding
                 WHERE l.id=$1 AND t.source_binding=$2",
            )
            .bind(self.gitlab_link)
            .bind(&r.binding)
            .fetch_optional(pool)
            .await?
            else {
                return Ok(());
            };
            let c = r.connection(pool).await?;
            let client = c.client()?;
            let Some(note) = self.value.as_deref() else {
                return Ok(());
            };
            if self.attempts > 1 {
                // A timeout or crash can lose the response to an accepted POST.
                // If the lookup fails, never guess that the note is absent.
                let notes = client
                    .pages(&format!("projects/{project}/issues/{number}/notes"), &[])
                    .await?;
                // Its only line, or a comment's marker.
                let mark = note.lines().last().unwrap_or_default();
                if notes.iter().any(|n| {
                    n["author"]["id"] == c.bot_id
                        && n["body"].as_str().is_some_and(|body| body.contains(mark))
                }) {
                    return Ok(());
                }
            }
            if active(pool, self.id).await? {
                client
                    .note(project, number, note)
                    .await
                    .map_err(|e| AppError::Internal(e.to_string()))?;
            }
            return Ok(());
        }
        if let Some(link) = self.gitlab_link {
            // The value queued, not the issue's own: an allowed edit replaces
            // this job, so any other value is one a plugin may not publish.
            let change = match (self.kind.as_str(), self.value.as_deref()) {
                ("status", Some(STATUS_RESOLVED)) => Change::State("closed"),
                ("status", Some(STATUS_UNRESOLVED)) => Change::State("open"),
                ("assignee", None) => Change::Assign(None),
                ("assignee", Some(user)) => match user.parse() {
                    Ok(user) => Change::Assign(Some(user)),
                    // A team, which GitLab has no equivalent of.
                    Err(_) => return Ok(()),
                },
                _ => return Ok(()),
            };
            let target = repository::PendingTarget { link, job: self.id };
            return sync::apply(pool, &issue, change, target).await;
        }
        // A later local edit has its own sync and permissions. A retry
        // cannot authorize a different value on behalf of an old hook.
        let (field, value) = if self.kind == "status" {
            (Field::Status, Some(issue.status.clone()))
        } else {
            (Field::Assignee, issue.assigned_to.map(|id| id.to_string()))
        };
        if !active(pool, self.id).await? {
            return Ok(());
        }
        if value != self.value {
            // An earlier attempt may have written the old value to GitHub
            // after the newer edit had looked at it.
            if self.github_link.is_some() && self.attempts > 1 {
                repository::reconcile::<GitHubService>(pool.clone(), issue.id, field, None).await?;
            }
            return Ok(());
        }
        let Some(change) = field.read(&issue) else {
            return Ok(());
        };
        if let Some(id) = self.github_link {
            GitHubService::apply(
                pool,
                &issue,
                change,
                None,
                Some(repository::PendingTarget {
                    link: id,
                    job: self.id,
                }),
            )
            .await?;
            // GitHub's own sync does not wait for this one: an edit made
            // meanwhile saw the link as it was before this write.
            let now = IssueService::get_by_id(pool, issue.id).await?;
            if field.read(&now) != Some(change) {
                repository::reconcile::<GitHubService>(pool.clone(), issue.id, field, None).await?;
            }
            Ok(())
        } else {
            Ok(())
        }
    }
}

// Historical links outlive their authorizations, including cross-project
// routes. Verify both ends, even when the destination is GitHub.
pub(in crate::services) async fn active(pool: &DbPool, id: i64) -> AppResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM gitlab_outbox q WHERE q.id=$1
         AND (q.github_project IS NULL OR EXISTS(SELECT 1 FROM project_repositories r
              JOIN issue_external_links h ON h.id=q.github_link
              WHERE r.project_id=q.github_project AND lower(r.repo_full_name)=lower(h.repo_full_name)))
         AND (q.origin_link IS NULL OR EXISTS(SELECT 1 FROM gitlab_links l
              JOIN gitlab_active_targets t ON t.binding=l.binding
              WHERE l.id=q.origin_link AND t.source_binding=q.source_binding))
         AND (q.gitlab_link IS NULL OR EXISTS(SELECT 1 FROM gitlab_links l
              JOIN gitlab_active_targets t ON t.binding=l.binding
              WHERE l.id=q.gitlab_link AND t.source_binding=q.source_binding)))",
    )
    .bind(id)
    .fetch_one(pool)
    .await?)
}

/// `seen` is the next attempt the caller read. Another sync that failed since
/// has moved it, and this one then leaves the row for its next turn.
pub(super) async fn deliver(pool: &DbPool, issue: Uuid, id: i64, seen: i64) -> AppResult<()> {
    sync::serialized(issue, async {
        // Claim after waiting. A successful competing attempt, superseding
        // edit or unlink will already have removed this exact row.
        let Some(job) = sqlx::query_as::<_, Pending>(
            "UPDATE gitlab_outbox SET attempts=attempts+1 WHERE id=$1 AND next_attempt=$2 RETURNING *",
        )
        .bind(id)
        .bind(seen)
        .fetch_optional(pool)
        .await?
        else {
            return Ok(());
        };
        let result = job.send(pool).await;
        if result.is_err() && job.attempts >= job.max_attempts() {
            log::warn!("GitLab delivery {id} for issue {issue} given up");
        }
        if result.is_ok() || job.attempts >= job.max_attempts() {
            sqlx::query("DELETE FROM gitlab_outbox WHERE id=$1")
                .bind(id)
                .execute(pool)
                .await?;
        } else {
            let delay = (30_i64 << job.attempts.min(7)).min(3600);
            sqlx::query("UPDATE gitlab_outbox SET next_attempt=$1 WHERE id=$2")
                .bind(Utc::now().timestamp() + delay)
                .bind(id)
                .execute(pool)
                .await?;
        }
        result
    })
    .await
}

async fn drain(pool: &DbPool, jobs: Vec<(Uuid, i64, i64)>) {
    for (issue, id, seen) in jobs {
        if let Err(error) = deliver(pool, issue, id, seen).await {
            log::warn!("GitLab delivery {id} for issue {issue} failed: {error}");
        }
    }
}

pub(super) fn resume(pool: &DbPool, project: i64, delivery: &str) {
    let pool = pool.clone();
    let delivery = delivery.to_owned();
    repository::spawn("GitLab webhook sync", async move {
        let jobs = sqlx::query_as(
            "SELECT issue_id,id,next_attempt FROM gitlab_outbox WHERE project=$1 AND delivery=$2 ORDER BY id",
        )
        .bind(project)
        .bind(delivery)
        .fetch_all(&pool)
        .await?;
        drain(&pool, jobs).await;
        Ok(())
    });
}

/// Sends what an edit just queued for this issue.
pub(in crate::services) async fn flush(pool: &DbPool, issue: Uuid) -> AppResult<()> {
    let jobs = sqlx::query_as(
        "SELECT issue_id,id,next_attempt FROM gitlab_outbox WHERE issue_id=$1 AND next_attempt <= $2 ORDER BY id",
    )
    .bind(issue)
    .bind(Utc::now().timestamp())
    .fetch_all(pool)
    .await?;
    drain(pool, jobs).await;
    Ok(())
}

/// Resume interrupted writes at startup and retry failed targets with backoff.
pub async fn retry_pending(pool: &DbPool) -> AppResult<()> {
    let jobs = sqlx::query_as(
        "SELECT issue_id,id,next_attempt FROM gitlab_outbox WHERE next_attempt <= $1 ORDER BY next_attempt,id LIMIT 100",
    ).bind(Utc::now().timestamp()).fetch_all(pool).await?;
    drain(pool, jobs).await;
    Ok(())
}
