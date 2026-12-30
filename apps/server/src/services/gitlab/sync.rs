//! Outbound writes use numeric project IDs and Issue IIDs exclusively.
use super::{
    Binding, Client, binding,
    client::{RequestError, safe_text},
    invalid, outbox, required,
};
use crate::{
    auth::ApiActor,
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
use std::{
    collections::HashMap,
    mem::DropGuard,
    sync::{Arc, LazyLock, Mutex},
};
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

fn reference<'a>(base: &str, input: &'a str) -> AppResult<(Option<&'a str>, i64)> {
    let error =
        || invalid("Use a GitLab issue IID, path#IID or issue URL in an authorized project");
    let input = input.trim();
    let (path, number) =
        if let Some(url) = input.strip_prefix(base).and_then(|s| s.strip_prefix('/')) {
            let (path, number) = url.rsplit_once("/-/issues/").ok_or_else(error)?;
            (Some(path), number)
        } else if let Some((path, number)) = input.split_once('#') {
            ((!path.is_empty()).then_some(path), number)
        } else {
            (None, input)
        };
    if path.is_some_and(|p| !super::client::valid_path(p) || p.contains("/-/"))
        || !number.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(error());
    }
    let iid = number
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(error)?;
    Ok((path, iid))
}

// A path is only a selector for our local allowlist, never a GitLab API path.
// Project administrators may share only with projects they can also edit.
// Only an instance administrator can choose a project without a local owner.
async fn target(
    conn: &mut super::Conn,
    actor: &ApiActor,
    r: &Binding,
    path: &str,
) -> AppResult<i64> {
    use crate::models::rbac::{Action, Resource};
    if path == r.repo_full_name {
        return Ok(r.gitlab_project_id);
    }
    actor.require(Resource::ProjectGitlab, Action::Update, Some(r.project_id))?;
    actor.require(Resource::Issues, Action::Read, Some(r.project_id))?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT gitlab_project_id FROM gitlab_projects WHERE generation=$1 AND full_name=$2",
    )
    .bind(&r.generation)
    .bind(path)
    .fetch_all(&mut *conn)
    .await?;
    let [id] = ids.as_slice() else {
        return Err(invalid("Unknown GitLab project"));
    };
    if *id != r.gitlab_project_id {
        let owners: Vec<i32> = sqlx::query_scalar(
            "SELECT project_id FROM gitlab_repositories WHERE gitlab_project_id=$1",
        )
        .bind(id)
        .fetch_all(&mut *conn)
        .await?;
        if owners.is_empty() {
            actor.require(Resource::Gitlab, Action::Update, None)?;
        }
        for project in owners {
            if ![
                (Resource::Project, Action::Read),
                (Resource::Issues, Action::Read),
                (Resource::Issues, Action::Update),
            ]
            .into_iter()
            .all(|(resource, action)| actor.access.can(resource, action, Some(project)))
            {
                return Err(AppError::Forbidden("GitLab project access required".into()));
            }
        }
    }
    Ok(*id)
}

async fn cross_binding(
    conn: &mut super::Conn,
    source: &str,
    target: i64,
    version: &str,
) -> AppResult<String> {
    // The remote lookup can overlap a removal and re-addition. A stale
    // response may not acquire the replacement authorization.
    sqlx::query_scalar(
        "INSERT INTO gitlab_cross_targets(binding, source_binding, gitlab_project_id, bound_at)
         SELECT $1, r.binding, p.gitlab_project_id, $2
         FROM gitlab_repositories r JOIN gitlab_projects p ON p.gitlab_project_id=$3
         JOIN gitlab_connection c ON c.generation=p.generation
         WHERE r.binding=$4 AND c.version=$5
         ON CONFLICT(source_binding, gitlab_project_id)
         DO UPDATE SET binding=gitlab_cross_targets.binding RETURNING binding",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(Utc::now().timestamp())
    .bind(target)
    .bind(source)
    .bind(version)
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| AppError::Conflict("GitLab repository changed".into()))
}

async fn insert_link(
    conn: &mut super::Conn,
    r: &Binding,
    id: Uuid,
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
         state, created_at, title_updated_us, state_updated_us, assignee_updated_us)
         SELECT binding, $2, $9, $3, $4, $5, $6, $7, $8, $8, $8
         FROM gitlab_active_targets
         WHERE binding=$1 AND gitlab_project_id=$10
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
    .bind(super::revision(&remote["updated_at"]))
    .bind(&r.repo_full_name)
    .bind(r.gitlab_project_id)
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| AppError::Conflict("Issue already linked or repository disconnected".into()))?;
    Ok(link)
}

async fn store(
    pool: &DbPool,
    r: &Binding,
    id: Uuid,
    user: Option<i32>,
    remote: &Value,
) -> AppResult<IssueLink> {
    let link = insert_link(&mut *pool.acquire().await?, r, id, remote, None).await?;
    repository::record_link("gitlab_link", pool, id, user, &link, "created").await;
    Ok(link)
}

fn warn_write(action: &str, issue: Uuid, project: i64, iid: i64, error: RequestError) {
    log::warn!(
        "GitLab {action} failed for Rustrak issue {issue}, GitLab project {project}, IID {iid}: {error}"
    );
}

pub(crate) async fn link(
    pool: &DbPool,
    project: &Project,
    issue: &Issue,
    input: &str,
    actor: &ApiActor,
    url: &str,
) -> AppResult<IssueLink> {
    let mut r = required(pool, project.id).await?;
    let (path, n) = reference(&r.web_url, input)?;
    let c = r.connection(pool).await?;
    let client = c.client()?;
    let id = match path {
        Some(path) => {
            let id = target(&mut *pool.acquire().await?, actor, &r, path).await?;
            let repo = client.project(id, c.bot_id).await?;
            if repo.full_name != path {
                return Err(invalid("GitLab project path changed"));
            }
            id
        }
        None => r.gitlab_project_id,
    };
    let remote = client
        .get(&format!("projects/{id}/issues/{n}"), &[])
        .await?;
    let mut tx = crate::db::begin_write(pool).await?;
    if let Some(path) = path {
        if id != r.gitlab_project_id {
            // SQLite already owns the writer. On PostgreSQL protect even an
            // empty owner set against inserts, rebinds and cascading deletes.
            // Take the connection lock first, as administrative edits do.
            #[cfg(feature = "postgres")]
            {
                sqlx::query("SELECT generation FROM gitlab_connection FOR UPDATE")
                    .fetch_optional(&mut *tx)
                    .await?;
                sqlx::query("LOCK TABLE gitlab_repositories IN SHARE MODE")
                    .execute(&mut *tx)
                    .await?;
            }
            if target(&mut tx, actor, &r, path).await? != id {
                return Err(invalid("GitLab project changed"));
            }
            r.binding = cross_binding(&mut tx, &r.binding, id, &c.version).await?;
            r.gitlab_project_id = id;
        }
        r.repo_full_name = path.into();
    }
    let link = insert_link(&mut tx, &r, issue.id, &remote, Some(n)).await?;
    let back = AlertService::build_issue_url(url, project.id, issue.id);
    let note = format!(
        "Linked to Rustrak issue [{}]({back}).",
        issue.short_id(&project.slug)
    );
    let pending = outbox::backlink(&mut tx, &link, &note).await?;
    tx.commit().await?;
    crate::failpoint!("gitlab.after_link_before_backlink");
    repository::record_link(
        "gitlab_link",
        pool,
        issue.id,
        actor.user_id(),
        &link,
        "linked",
    )
    .await;
    reconcile_link(pool, issue, LinkAction::Link).await?;
    if let Err(error) = outbox::deliver(pool, issue.id, pending).await {
        log::warn!("GitLab backlink queued for link {}: {error}", link.id);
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
    let link = store(pool, &r, issue.id, user, &remote).await?;
    reconcile_link(pool, issue, LinkAction::Create).await?;
    Ok(link)
}

#[derive(PartialEq)]
enum LinkAction {
    Link,
    Create,
    AutoCreate,
}

// A local change made during the GET or POST had no link to mirror to.
// Preserve manual draft overrides and the existing remote issue otherwise.
async fn reconcile_link(pool: &DbPool, before: &Issue, action: LinkAction) -> AppResult<()> {
    use repository::Field;
    let current = IssueService::get_by_id(pool, before.id).await?;
    if action != LinkAction::Link
        && (current.assigned_to != before.assigned_to
            || current.assignee_type != before.assignee_type)
    {
        repository::spawn(
            "assignee sync",
            mirror(pool.clone(), before.id, Field::Assignee),
        );
    }
    if action == LinkAction::AutoCreate {
        return mirror(pool.clone(), before.id, Field::Status).await;
    }
    if current.status != before.status {
        repository::spawn(
            "status sync",
            mirror(pool.clone(), before.id, Field::Status),
        );
    }
    Ok(())
}

#[derive(sqlx::FromRow)]
struct RoutedLink {
    #[sqlx(flatten)]
    link: IssueLink,
    binding: String,
    gitlab_project_id: i64,
}

async fn active_links(pool: &DbPool, r: &Binding, id: Uuid) -> AppResult<Vec<RoutedLink>> {
    Ok(sqlx::query_as(
        "SELECT l.*, t.gitlab_project_id FROM gitlab_links l
         JOIN gitlab_active_targets t ON t.binding=l.binding
         WHERE t.source_binding=$1 AND l.issue_id=$2 ORDER BY l.id",
    )
    .bind(&r.binding)
    .bind(id)
    .fetch_all(pool)
    .await?)
}

#[derive(sqlx::FromRow)]
struct ActiveLink {
    state_updated_us: Option<i64>,
}

// A disconnect or unlink during a slow request cancels the remaining writes.
async fn active(pool: &DbPool, binding: &str, id: i32) -> AppResult<Option<ActiveLink>> {
    Ok(sqlx::query_as(
        "SELECT l.state_updated_us FROM gitlab_links l
         JOIN gitlab_active_targets r ON r.binding=l.binding
         WHERE l.id=$1 AND l.binding=$2",
    )
    .bind(id)
    .bind(binding)
    .fetch_optional(pool)
    .await?)
}

// A core permission grants a local edit. A separate capability permits
// publishing it, and only to the calling project's primary repository.
fn plugin_can_publish() -> bool {
    issue_social::ACTING_PLUGIN
        .try_with(|plugin| plugin.gitlab)
        .unwrap_or(true)
}

pub(crate) async fn mirror_comment(
    pool: &DbPool,
    id: Uuid,
    user: Option<i32>,
    plugin: Option<&str>,
    text: &str,
    direct: bool,
) -> AppResult<Vec<IssueLink>> {
    if !plugin_can_publish() {
        return Ok(vec![]);
    }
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
    for RoutedLink {
        link,
        binding,
        gitlab_project_id: target,
    } in links
    {
        // Plugin grants cover only the calling project's primary repository.
        if (plugin.is_some() || direct) && target != r.gitlab_project_id {
            continue;
        }
        if active(pool, &binding, link.id).await?.is_none() {
            continue;
        }
        match client.note(target, link.number, &body).await {
            Ok(()) => sent.push(link),
            Err(error) => warn_write("comment", id, target, link.number, error),
        }
    }
    if sent.is_empty() && direct {
        return Err(invalid("No GitLab comment delivered"));
    }
    Ok(sent)
}

// One process serves a database. Serialize across Actix and digest workers,
// from the initial read through the last cache write and local recheck.
// Do not hold a SQL transaction or the map lock across an HTTP request.
type StatusLock = Arc<tokio::sync::Mutex<()>>;
static STATUS: LazyLock<Mutex<HashMap<Uuid, StatusLock>>> = LazyLock::new(Default::default);

/// One pass, unlike GitHub's: an edit made during it has its own mirror
/// waiting for the lock, which publishes with what its own writer may do.
pub(in crate::services) async fn mirror(
    pool: DbPool,
    id: Uuid,
    field: repository::Field,
) -> AppResult<()> {
    use repository::Adapter;
    serialized(id, async {
        let issue = IssueService::get_by_id(&pool, id).await?;
        match field.read(&issue) {
            Some(change) => GitLab::apply(&pool, &issue, change, None, None).await,
            None => Ok(()),
        }
    })
    .await
}

pub(super) async fn serialized(
    id: Uuid,
    work: impl Future<Output = AppResult<()>>,
) -> AppResult<()> {
    let locks = || STATUS.lock().unwrap_or_else(|e| e.into_inner());
    let lock = locks().entry(id).or_default().clone();
    let lock = DropGuard::new(lock, |lock| {
        let mut map = locks();
        // Only the map and this guard still hold the lock.
        if Arc::strong_count(&lock) == 2 {
            map.remove(&id);
        }
    });
    let _guard = lock.lock().await;
    work.await
}

pub(super) struct GitLab;

impl repository::Adapter for GitLab {
    type Remote = (i64, i64);

    async fn apply(
        pool: &DbPool,
        issue: &Issue,
        change: repository::Change,
        except: Option<&Self::Remote>,
        only: Option<repository::PendingTarget>,
    ) -> AppResult<()> {
        use repository::Change;
        if !plugin_can_publish() {
            return Ok(());
        }
        let primary_only = issue_social::ACTING_PLUGIN.try_with(|_| ()).is_ok();
        let Some(r) = binding(pool, issue.project_id).await? else {
            return Ok(());
        };
        let mut links = active_links(pool, &r, issue.id).await?;
        links.retain(|link| {
            only.is_none_or(|target| target.link == link.link.id)
                && (!primary_only || link.binding == r.binding)
                && except != Some(&(link.gitlab_project_id, link.link.number))
                && !matches!(change, Change::State(state) if link.link.state == state)
        });
        if links.is_empty() {
            return Ok(());
        }
        let client = r.connection(pool).await?.client()?;
        let assignee = if let Change::Assign(Some(uid)) = change {
            use crate::models::rbac::{Action, Resource};
            let Some(access) = super::assignee_access(pool, uid).await? else {
                return Ok(());
            };
            if !access.can(Resource::Issues, Action::Read, Some(issue.project_id)) {
                return Ok(());
            }
            let Some(name) = login(pool, uid).await? else {
                return Ok(());
            };
            Some(name)
        } else {
            None
        };
        let mut members = HashMap::new();
        for RoutedLink {
            link,
            binding,
            gitlab_project_id: target,
        } in links
        {
            let body = match change {
                Change::Assign(_) => {
                    if let Some(name) = &assignee {
                        if let std::collections::hash_map::Entry::Vacant(slot) =
                            members.entry(target)
                        {
                            if active(pool, &binding, link.id).await?.is_none() {
                                continue;
                            }
                            let user = member_id(&client, target, name).await;
                            slot.insert(if only.is_some() {
                                user?
                            } else {
                                user.unwrap_or_default()
                            });
                        }
                        let Some(user) = members[&target] else {
                            continue;
                        };
                        json!({"assignee_ids":[user]})
                    } else {
                        json!({"assignee_ids":[]})
                    }
                }
                Change::State(state) => {
                    json!({"state_event":if state=="closed"{"close"}else{"reopen"}})
                }
            };
            if let Some(target) = only
                && !target.active(pool).await?
            {
                return Ok(());
            }
            let Some(before) = active(pool, &binding, link.id).await? else {
                continue;
            };
            let remote = match client
                .write(
                    Method::PUT,
                    &format!("projects/{}/issues/{}", target, link.number),
                    body,
                )
                .await
            {
                Ok(remote) => remote,
                Err(error) => {
                    warn_write("update", issue.id, target, link.number, error);
                    if only.is_some() {
                        return Err(AppError::Internal("GitLab update failed".into()));
                    }
                    continue;
                }
            };
            // Bot hooks are ignored. Order this response against human edits
            // using GitLab's clock, and advance only the field we wrote.
            let updated = super::revision(&remote["updated_at"]);
            match change {
                Change::State(state) => {
                    // Without a revision, only refresh an unchanged cache.
                    sqlx::query(
                        "UPDATE gitlab_links SET state=$1, state_updated_us=COALESCE($2,state_updated_us)
                         WHERE binding=$3 AND number=$4
                         AND EXISTS (SELECT 1 FROM gitlab_active_targets WHERE binding=$3)
                         AND (($2 IS NOT NULL AND (state_updated_us IS NULL OR state_updated_us < $2))
                           OR ($2 IS NULL AND state_updated_us IS NOT DISTINCT FROM $5 AND state=$6))",
                    )
                    .bind(state)
                    .bind(updated)
                    .bind(&binding)
                    .bind(link.number)
                    .bind(before.state_updated_us)
                    .bind(&link.state)
                    .execute(pool)
                    .await?;
                }
                Change::Assign(_) => {
                    if let Some(updated) = updated {
                        sqlx::query(
                            "UPDATE gitlab_links SET assignee_updated_us=$1
                             WHERE binding=$2 AND number=$3
                             AND EXISTS (SELECT 1 FROM gitlab_active_targets WHERE binding=$2)
                             AND (assignee_updated_us IS NULL OR assignee_updated_us < $1)",
                        )
                        .bind(updated)
                        .bind(&binding)
                        .bind(link.number)
                        .execute(pool)
                        .await?;
                    }
                }
            }
        }
        Ok(())
    }
}

// A positive budget means no POST has been accepted. NULL is deliberately
// conservative: once dispatch starts, even a restart can only search for the
// marker until GitLab explicitly rejects that attempt.
#[derive(sqlx::FromRow)]
struct Opening {
    marker: String,
    post_attempts_left: Option<i32>,
}

impl Opening {
    async fn reserve(pool: &DbPool, r: &Binding, id: Uuid) -> AppResult<Option<Self>> {
        sqlx::query(
            "INSERT INTO gitlab_openings(binding, issue_id, marker, post_attempts_left)
             SELECT binding, $2, $3, 3 FROM gitlab_repositories
             WHERE binding=$1 AND auto_create_issues
             ON CONFLICT DO NOTHING",
        )
        .bind(&r.binding)
        .bind(id)
        .bind(Uuid::new_v4().simple().to_string())
        .execute(pool)
        .await?;
        Ok(sqlx::query_as(
            "SELECT marker, post_attempts_left FROM gitlab_openings
             WHERE binding=$1 AND issue_id=$2",
        )
        .bind(&r.binding)
        .bind(id)
        .fetch_optional(pool)
        .await?)
    }

    // A replay can finish preparing an unsent opening. Only one caller
    // can consume this attempt, immediately before the request.
    async fn begin_post(&self, pool: &DbPool, r: &Binding, id: Uuid, left: i32) -> AppResult<bool> {
        Ok(sqlx::query(
            "UPDATE gitlab_openings SET post_attempts_left=NULL
             WHERE binding=$1 AND issue_id=$2 AND marker=$3 AND post_attempts_left=$4
             AND EXISTS (SELECT 1 FROM gitlab_repositories
                         WHERE binding=$1 AND auto_create_issues AND auto_create_conditions=$5)
             AND NOT EXISTS (SELECT 1 FROM gitlab_links l JOIN gitlab_active_targets t ON t.binding=l.binding WHERE t.source_binding=$1 AND l.issue_id=$2)",
        )
        .bind(&r.binding)
        .bind(id)
        .bind(&self.marker)
        .bind(left)
        .bind(&r.auto_create_conditions)
        .execute(pool)
        .await?
        .rows_affected()
            == 1)
    }

    async fn rejected(&self, pool: &DbPool, status: u16, left: i32) -> AppResult<i32> {
        if matches!(status, 408 | 429) && left > 1 {
            sqlx::query(
                "UPDATE gitlab_openings SET post_attempts_left=$1
                 WHERE marker=$2 AND post_attempts_left IS NULL",
            )
            .bind(left - 1)
            .bind(&self.marker)
            .execute(pool)
            .await?;
            return Ok(left - 1);
        }
        sqlx::query("DELETE FROM gitlab_openings WHERE marker=$1 AND post_attempts_left IS NULL")
            .bind(&self.marker)
            .execute(pool)
            .await?;
        Err(RequestError::Http(status).into())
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
            "SELECT EXISTS(SELECT 1 FROM gitlab_links l JOIN gitlab_active_targets t ON t.binding=l.binding WHERE l.issue_id=$1 AND t.source_binding=$2)",
        )
        .bind(issue.id)
        .bind(&r.binding)
        .fetch_one(pool)
        .await
    };
    if any_link().await? {
        return Ok(());
    }
    let Some(opening) = Opening::reserve(pool, &r, issue.id).await? else {
        return Ok(());
    };
    let client = r.connection(pool).await?.client()?;
    let path = format!("projects/{}/issues", r.gitlab_project_id);
    let tag = format!("<!-- rustrak-{} -->", opening.marker);
    // Searching for a possibly accepted issue must not depend on being
    // able to build a new draft or resolve its assignee.
    let mut pending = if let Some(left) = opening.post_attempts_left {
        let draft = defaults(pool, &r, project, issue, url).await?;
        let mut body = payload(&client, &r, draft, CreateGitLabIssue::default()).await?;
        body["description"] = json!(format!(
            "{}\n\n{tag}",
            body["description"].as_str().unwrap_or_default()
        ));
        Some((left, body))
    } else {
        None
    };
    let mut known = None;
    for delay in [0, 1, 2] {
        tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
        if any_link().await? {
            return Ok(());
        }
        let c = r.connection(pool).await?;
        if let Some((left, body)) = pending.take() {
            if !opening.begin_post(pool, &r, issue.id, left).await? {
                return Ok(());
            }
            match client.write(Method::POST, &path, body.clone()).await {
                Ok(remote) => known = Some(remote),
                Err(RequestError::Http(status @ 400..=499)) => {
                    pending = Some((opening.rejected(pool, status, left).await?, body));
                    continue;
                }
                Err(error) => log::warn!(
                    "GitLab POST unconfirmed for Rustrak issue {}, GitLab project {}: {error}",
                    issue.id,
                    r.gitlab_project_id
                ),
            }
        } else if known.is_none()
            && let Ok(list) = client
                .pages(
                    &path,
                    &[
                        ("scope", "all"),
                        ("search", &opening.marker),
                        ("in", "description"),
                    ],
                )
                .await
        {
            known = list.into_iter().find(|v| {
                v["author"]["id"] == c.bot_id
                    && v["project_id"] == r.gitlab_project_id
                    && v["description"].as_str().is_some_and(|d| d.contains(&tag))
            });
        }
        if let Some(ref remote) = known
            && store(pool, &r, issue.id, None, remote).await.is_ok()
        {
            return reconcile_link(pool, issue, LinkAction::AutoCreate).await;
        }
    }
    Err(AppError::Internal(format!(
        "GitLab auto-create unconfirmed for Rustrak issue {}, GitLab project {}. Check GitLab and link the issue manually.",
        issue.id, r.gitlab_project_id
    )))
}
