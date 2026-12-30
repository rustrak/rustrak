//! Common repository rules and sync entry points. Each adapter owns its
//! credentials, remote identifiers, retry state and storage.

pub(super) mod http;
pub mod outbox;

use super::{AlertService, EventService, IssueSocialService, gitea, github, gitlab};
use crate::db::DbPool;
use crate::error::{AppError, AppResult};
use crate::models::{
    AlertType, Issue, Project,
    alert::RuleConditions,
    github::{CodeMapping, IssueLink, IssueTemplate, RepoCommit},
    rbac::Access,
};
use serde_json::json;
use std::future::Future;
use uuid::Uuid;

pub(super) type Conn = <crate::db::Db as sqlx::Database>::Connection;

/// Runs a sync in the background and logs, rather than surfaces, a failure.
/// Tokio does not inherit task locals. Keep the caller's capability with
/// the write even after the core API call has returned.
pub fn spawn<F>(what: &'static str, future: F)
where
    F: Future<Output = AppResult<()>> + Send + 'static,
{
    use super::issue_social::ACTING_PLUGIN;
    let caller = ACTING_PLUGIN.try_with(Clone::clone).ok();
    tokio::spawn(async move {
        let result = match caller {
            Some(plugin) => ACTING_PLUGIN.scope(plugin, future).await,
            None => future.await,
        };
        if let Err(error) = result {
            log::warn!("Repository {what} failed: {error}");
        }
    });
}

/// Provider-neutral intent. The adapter translates it into the remote
/// provider's state names and resolves the provider-specific user identity.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Change {
    State(&'static str),
    Assign(Option<i32>),
}

#[derive(Clone, Copy)]
pub(crate) enum Field {
    Status,
    Assignee,
}

impl Field {
    pub(super) fn kind(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Assignee => "assignee",
        }
    }

    pub(super) fn read(self, issue: &Issue) -> Option<Change> {
        match self {
            Self::Status => match issue.status.as_str() {
                crate::models::STATUS_RESOLVED => Some(Change::State("closed")),
                crate::models::STATUS_UNRESOLVED => Some(Change::State("open")),
                _ => None,
            },
            Self::Assignee => match (issue.assigned_to, issue.assignee_type.as_deref()) {
                (None, _) => Some(Change::Assign(None)),
                (Some(id), None | Some("user")) => Some(Change::Assign(Some(id))),
                _ => None,
            },
        }
    }
}

/// A durable relay is for one link only. A lookup at the provider can
/// overlap an unlink, rebind, or a newer delivery replacing this job.
#[derive(Clone, Copy)]
pub(super) struct PendingTarget {
    pub link: i32,
    pub job: i64,
}

impl PendingTarget {
    pub async fn active(self, pool: &DbPool) -> AppResult<bool> {
        outbox::active(pool, self.job).await
    }
}

/// Keep the excluded remote in the provider's own namespace. A GitHub
/// repository and number can never exclude a GitLab IID or vice versa.
pub(super) trait Adapter {
    type Remote;
    async fn apply(
        pool: &DbPool,
        issue: &Issue,
        change: Change,
        except: Option<&Self::Remote>,
        only: Option<PendingTarget>,
    ) -> AppResult<()>;
}

/// A slow request may finish after a newer edit. Re-read after each pass
/// until the remote writes reflect the latest local state.
pub(super) async fn reconcile<A: Adapter>(
    pool: DbPool,
    id: Uuid,
    field: Field,
    mut except: Option<A::Remote>,
) -> AppResult<()> {
    let mut issue = super::IssueService::get_by_id(&pool, id).await?;
    while let Some(change) = field.read(&issue) {
        A::apply(&pool, &issue, change, except.as_ref(), None).await?;
        issue = super::IssueService::get_by_id(&pool, id).await?;
        if field.read(&issue) == Some(change) {
            break;
        }
        except = None;
    }
    Ok(())
}

pub(super) fn comment_body(login: Option<String>, plugin: Option<&str>, text: &str) -> String {
    let author = match (login, plugin) {
        (login, None) => login.unwrap_or_else(|| "A Rustrak user".to_string()),
        (Some(login), Some(plugin)) => format!("{login} via the {plugin} plugin"),
        (None, Some(plugin)) => format!("Rustrak, via the {plugin} plugin"),
    };
    format!("**{author}** commented in Rustrak:\n\n{text}")
}

/// Only the originating issue is excluded. A push has no originating issue.
#[derive(Clone)]
pub(super) enum Origin {
    GitHub { repo: String, number: i64 },
}

/// Queues a local change for GitLab and Gitea, in the transaction that makes
/// it. The mirror that follows the commit sends it.
pub(crate) async fn queue(conn: &mut Conn, id: Uuid, field: Field) -> AppResult<()> {
    outbox::local(conn, id, field, None).await
}

/// Fan out the committed local field, never the webhook payload or its credentials.
pub(super) async fn mirror(
    pool: DbPool,
    id: Uuid,
    field: Field,
    origin: Option<Origin>,
) -> AppResult<()> {
    let github = origin.map(|Origin::GitHub { repo, number }| (repo, number));
    let (hub, queued) = tokio::join!(
        reconcile::<github::GitHubService>(pool.clone(), id, field, github),
        outbox::flush(&pool, id)
    );
    hub.and(queued)
}

pub async fn mirror_status(pool: DbPool, id: Uuid) -> AppResult<()> {
    mirror(pool, id, Field::Status, None).await
}

pub async fn mirror_assignee(pool: DbPool, id: Uuid) -> AppResult<()> {
    mirror(pool, id, Field::Assignee, None).await
}

/// A username alone cannot authorize mirroring an assignment between providers.
pub(super) async fn assignee_access(pool: &DbPool, id: i32) -> AppResult<Option<Access>> {
    use super::{RoleService, UsersService};
    let Some(user) = UsersService::get_by_id(pool, id)
        .await?
        .filter(|u| u.is_active)
    else {
        return Ok(None);
    };
    Ok(Some(RoleService::access_for(pool, &user).await?))
}

/// Only a real assignment change may trigger an outbound write. This also
/// handles a redelivery racing the original request. `except` is the Gitea
/// link the change came from.
pub(super) async fn assign_on(
    conn: &mut Conn,
    id: Uuid,
    user: Option<i32>,
    except: Option<i32>,
) -> AppResult<bool> {
    let changed = sqlx::query(
        "UPDATE issues SET assigned_to=$1, assignee_type=$2
         WHERE id=$3 AND (assigned_to IS DISTINCT FROM $1
                       OR (assigned_to IS NOT NULL AND COALESCE(assignee_type,'user')<>'user'))",
    )
    .bind(user)
    .bind(user.map(|_| "user"))
    .bind(id)
    .execute(&mut *conn)
    .await?
    .rows_affected()
        != 0;
    if changed {
        outbox::local(conn, id, Field::Assignee, except).await?;
    }
    Ok(changed)
}

#[derive(PartialEq)]
pub(super) enum LinkAction {
    Link,
    Create,
    AutoCreate,
}

/// A local change made during the GET or POST had no link to mirror to.
/// Preserve manual draft overrides and the existing remote issue otherwise.
pub(super) async fn catch_up(pool: &DbPool, before: &Issue, action: LinkAction) -> AppResult<()> {
    // Locked first, as an edit locks it: one still uncommitted saw no link to
    // queue for, and two transactions may not queue the same field at once.
    let mut tx = crate::db::begin_write(pool).await?;
    #[cfg(feature = "sqlite")]
    let lock = "SELECT * FROM issues WHERE id=$1";
    #[cfg(feature = "postgres")]
    let lock = "SELECT * FROM issues WHERE id=$1 FOR NO KEY UPDATE";
    let Some(current) = sqlx::query_as::<_, Issue>(lock)
        .bind(before.id)
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Ok(());
    };
    if action != LinkAction::Link
        && (current.assigned_to != before.assigned_to
            || current.assignee_type != before.assignee_type)
    {
        queue(&mut tx, before.id, Field::Assignee).await?;
    }
    if action == LinkAction::AutoCreate || current.status != before.status {
        queue(&mut tx, before.id, Field::Status).await?;
    }
    tx.commit().await?;
    if action == LinkAction::AutoCreate {
        return outbox::flush(pool, before.id).await;
    }
    let (pool, id) = (pool.clone(), before.id);
    spawn("link sync", async move { outbox::flush(&pool, id).await });
    Ok(())
}

/// Copy a newly posted local comment to linked issues.
pub async fn mirror_comment(
    pool: DbPool,
    id: Uuid,
    user: Option<i32>,
    plugin: Option<String>,
    text: String,
) -> AppResult<()> {
    let (hub, queued) = tokio::join!(
        github::sync::mirror_comment(pool.clone(), id, user, plugin, text),
        outbox::flush(&pool, id)
    );
    hub.and(queued)
}

/// Let each repository independently evaluate an event against its rules.
pub async fn auto_create(
    pool: DbPool,
    project: Project,
    issue: Issue,
    level: Option<String>,
    environment: Option<String>,
    dashboard_url: String,
) -> AppResult<()> {
    let (hub, lab, tea) = tokio::join!(
        github::sync::auto_create(
            pool.clone(),
            project.clone(),
            issue.clone(),
            level.clone(),
            environment.clone(),
            dashboard_url.clone()
        ),
        gitlab::sync::auto_create(
            &pool,
            &project,
            &issue,
            level.as_deref(),
            environment.as_deref(),
            &dashboard_url
        ),
        gitea::sync::auto_create(
            &pool,
            &project,
            &issue,
            level.as_deref(),
            environment.as_deref(),
            &dashboard_url
        )
    );
    hub.and(lab).and(tea)
}

pub(crate) fn matches(
    stored: &str,
    issue: &Issue,
    level: Option<&str>,
    environment: Option<&str>,
) -> bool {
    RuleConditions::from_stored(&serde_json::from_str(stored).unwrap_or_default()).matches(
        AlertType::NewIssue,
        &issue.issue_type,
        level,
        environment,
        issue.digested_event_count,
    )
}

pub(crate) async fn draft_body(
    pool: &DbPool,
    project: &Project,
    issue: &Issue,
    dashboard_url: &str,
    template: &IssueTemplate,
) -> AppResult<String> {
    let url = AlertService::build_issue_url(dashboard_url, project.id, issue.id);
    let header = format!("Rustrak Issue: [{}]({url})", issue.short_id(&project.slug));
    let mut text = EventService::latest_for_issue(pool, issue.id)
        .await?
        .map(|event| event_text(&event.data))
        .unwrap_or_default();
    if text.is_empty() && !issue.calculated_value.is_empty() {
        text = format!("{}: {}", issue.calculated_type, issue.calculated_value);
    }
    let body = issue_body(&header, &text, &template.body_footer);

    Ok(body)
}
pub(crate) async fn record_link(
    kind: &str,
    pool: &DbPool,
    issue_id: Uuid,
    user_id: Option<i32>,
    link: &IssueLink,
    action: &str,
) {
    let data = json!({
        "action": action,
        "repo": link.repo_full_name,
        "number": link.number,
        "title": link.title,
        "url": link.url,
    })
    .to_string();
    if let Err(e) = IssueSocialService::add_activity(pool, issue_id, user_id, kind, &data).await {
        log::warn!("Could not record repository link activity: {e}");
    }
}

/// Resolves the issues `commit` says it fixes; `projects` holds each
/// connected project's id and upper-cased slug.
pub(crate) async fn resolve_fixed(
    source: &str,
    tx: &mut Conn,
    projects: &[(i32, String)],
    commit: &RepoCommit,
) -> AppResult<Vec<uuid::Uuid>> {
    let mut resolved = Vec::new();
    for (slug, number) in fixes_references(&commit.message) {
        for (project_id, _) in projects.iter().filter(|(_, s)| *s == slug) {
            let issue: Option<(uuid::Uuid,)> = sqlx::query_as(
                "UPDATE issues SET status = $3, substatus = NULL, status_details = '{}'
                 WHERE project_id = $1 AND digest_order = $2 AND status <> $3
                 RETURNING id",
            )
            .bind(project_id)
            .bind(number)
            .bind(crate::models::STATUS_RESOLVED)
            .fetch_optional(&mut *tx)
            .await?;
            let Some((issue_id,)) = issue else {
                continue;
            };
            let data = json!({
                "status": crate::models::STATUS_RESOLVED,
                "source": source,
                "commit": {
                    "sha": commit.sha,
                    "url": commit.url,
                    "message": commit.message.lines().next().unwrap_or_default(),
                    "author": commit.author_login.as_deref().unwrap_or(&commit.author_name),
                },
            })
            .to_string();
            IssueSocialService::add_activity_on(tx, issue_id, None, "set_status", &data).await?;
            queue(tx, issue_id, Field::Status).await?;
            resolved.push(issue_id);
        }
    }
    Ok(resolved)
}
/// Trims what a person typed, and drops empty and repeated labels.
pub(crate) fn clean_template(template: IssueTemplate) -> IssueTemplate {
    let mut labels: Vec<String> = Vec::new();
    for label in template.labels {
        let label = label.trim().to_string();
        if !label.is_empty() && !labels.contains(&label) {
            labels.push(label);
        }
    }
    IssueTemplate {
        labels,
        title_prefix: template.title_prefix,
        body_footer: template.body_footer.trim_end().to_string(),
    }
}

/// The longest body footer a template keeps, well inside GitHub's 65536
/// characters so the event still fits beside it.
const MAX_FOOTER_CHARS: usize = 10_000;

/// A template to save: cleaned, and refused with a footer too long for GitHub.
pub(crate) fn savable_template(template: IssueTemplate) -> AppResult<IssueTemplate> {
    let template = clean_template(template);
    if template.body_footer.chars().count() > MAX_FOOTER_CHARS {
        return Err(AppError::Validation(format!(
            "The body footer is longer than {MAX_FOOTER_CHARS} characters"
        )));
    }
    Ok(template)
}

/// GitHub refuses an issue body over 65536 characters; the rest is room for
/// the marker an automatic issue carries.
pub const MAX_BODY_CHARS: usize = 65_000;

/// The issue body: `header`, then `event` in a code block cut to fit, then
/// `footer`. The fence is longer than any run of backticks in the event, so
/// the event cannot close it.
pub fn issue_body(header: &str, event: &str, footer: &str) -> String {
    let footer = if footer.is_empty() {
        String::new()
    } else {
        format!("\n\n{footer}")
    };
    let mut body = header.to_string();
    if !event.is_empty() {
        let longest = event
            .split(|c| c != '`')
            .map(str::len)
            .max()
            .unwrap_or_default();
        let fence = "`".repeat((longest + 1).max(3));
        // "\n\n" fence "\n" event "\n" fence
        let overhead = 4 + 2 * fence.len();
        let room = MAX_BODY_CHARS
            .saturating_sub(header.chars().count() + footer.chars().count() + overhead);
        if room > 0 {
            let event: String = event.chars().take(room).collect();
            body.push_str(&format!("\n\n{fence}\n{event}\n{fence}"));
        }
    }
    body.push_str(&footer);
    body
}

/// The event as Sentry writes it into an issue it opens on GitHub: each
/// exception as `Type: value` with its last five in-app frames, or else the
/// message.
pub fn event_text(data: &serde_json::Value) -> String {
    let exceptions = data["exception"]["values"]
        .as_array()
        .or_else(|| data["exception"].as_array());
    let Some(exceptions) = exceptions.filter(|e| !e.is_empty()) else {
        let message = data["logentry"]["formatted"]
            .as_str()
            .or_else(|| data["logentry"]["message"].as_str())
            .or_else(|| data["message"].as_str())
            .or_else(|| data["message"]["formatted"].as_str());
        return message.unwrap_or_default().to_string();
    };
    exceptions
        .iter()
        .map(|exc| {
            let mut out = format!(
                "{}: {}",
                exc["type"].as_str().unwrap_or_default(),
                exc["value"].as_str().unwrap_or_default()
            );
            let all: &[serde_json::Value] = exc["stacktrace"]["frames"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let in_app: Vec<_> = all.iter().filter(|f| f["in_app"] != false).collect();
            let frames = if in_app.is_empty() {
                all.iter().collect()
            } else {
                in_app
            };
            let shown = &frames[frames.len().saturating_sub(5)..];
            if shown.len() < all.len() {
                out.push_str(&format!(
                    "\n({} additional frame(s) were not displayed)\n...",
                    all.len() - shown.len()
                ));
            }
            for frame in shown {
                out.push('\n');
                out.push_str(&frame_text(frame));
            }
            out
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Sentry's `frames/default.txt`.
fn frame_text(frame: &serde_json::Value) -> String {
    let mut out = match (frame["filename"].as_str(), frame["module"].as_str()) {
        (Some(file), _) => format!("  File \"{file}\""),
        (None, Some(module)) => format!("  Module \"{module}\""),
        _ => "  ?".to_string(),
    };
    if let Some(line) = frame["lineno"].as_i64() {
        out.push_str(&format!(", line {line}"));
    }
    if let Some(function) = frame["function"].as_str() {
        out.push_str(&format!(", in {function}"));
    }
    if let Some(code) = frame["context_line"].as_str() {
        out.push_str(&format!("\n    {}", code.trim()));
    }
    out
}

/// The repository path of a stack frame's file. The first code mapping whose
/// stack root prefixes the path wins; without one, the URL schemes bundlers
/// put in front (`webpack:///`, `app:///`) and leading `./` or `/` go.
pub fn repo_path(frame_path: &str, mappings: &[CodeMapping]) -> Option<String> {
    if frame_path.is_empty() {
        return None;
    }
    for mapping in mappings {
        if let Some(rest) = frame_path.strip_prefix(mapping.stack_root.as_str()) {
            let root = mapping.source_root.trim_matches('/');
            let rest = rest.trim_start_matches('/');
            return Some(if root.is_empty() {
                rest.to_string()
            } else {
                format!("{root}/{rest}")
            });
        }
    }
    let mut path = frame_path;
    if let Some(index) = path.find(":///") {
        path = &path[index + 4..];
    } else if let Some(index) = path.find("://") {
        // `app://host/path`: drop the scheme and the host.
        path = path[index + 3..].split_once('/').map_or("", |(_, p)| p);
    }
    let path = path.trim_start_matches("./").trim_start_matches('/');
    (!path.is_empty()).then(|| path.to_string())
}

/// Whether a file a commit touched is the file a frame names. Equal, or one is
/// a whole-segment suffix of the other, so a frame from `/app/src/db.ts`
/// still finds a commit to `src/db.ts` when no mapping says how they relate.
pub fn same_file(commit_file: &str, frame_path: &str) -> bool {
    commit_file == frame_path
        || frame_path.ends_with(&format!("/{commit_file}"))
        || commit_file.ends_with(&format!("/{frame_path}"))
}

/// The first three of `commits` that touched `file`, a frame's repository path.
pub(super) async fn suspects(
    mut commits: impl futures_util::Stream<Item = Result<RepoCommit, sqlx::Error>> + Unpin,
    issue: &Issue,
    mappings: &[CodeMapping],
    file: &str,
) -> AppResult<Vec<RepoCommit>> {
    use futures_util::TryStreamExt;
    let mapped = mappings
        .iter()
        .any(|m| issue.last_frame_filename.starts_with(&m.stack_root));
    let mut found = vec![];
    while found.len() < 3
        && let Some(commit) = commits.try_next().await?
    {
        let files: Vec<String> = serde_json::from_str(&commit.files).unwrap_or_default();
        if files.iter().any(|path| {
            if mapped {
                path == file
            } else {
                same_file(path, file)
            }
        }) {
            found.push(commit);
        }
    }
    Ok(found)
}

/// `Fixes ACME-12`, `closes acme-12, ACME-14`: the short ids a commit message
/// resolves, as `(PROJECT-SLUG-UPPERCASE, number)`. The verbs are Sentry's.
pub fn fixes_references(message: &str) -> Vec<(String, i32)> {
    const VERBS: [&str; 9] = [
        "fix", "fixes", "fixed", "close", "closes", "closed", "resolve", "resolves", "resolved",
    ];
    let words: Vec<&str> = message
        .split(|c: char| c.is_whitespace() || c == ',' || c == ':')
        .filter(|w| !w.is_empty())
        .collect();
    let mut found = Vec::new();
    let mut after_verb = false;
    for word in words {
        let lower = word.to_ascii_lowercase();
        if VERBS.contains(&lower.as_str()) {
            after_verb = true;
            continue;
        }
        if after_verb {
            let word = word.trim_end_matches(['.', ')', ';']);
            match word.rsplit_once('-') {
                Some((slug, number))
                    if !slug.is_empty()
                        && slug
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') =>
                {
                    if let Ok(number) = number.parse::<i32>() {
                        found.push((slug.to_ascii_uppercase(), number));
                        continue;
                    }
                }
                _ => {}
            }
            if lower != "and" {
                after_verb = false;
            }
        }
    }
    found
}

/// CODEOWNERS as `(pattern, owners)` rules in file order.
pub fn parse_codeowners(content: &str) -> Vec<(String, Vec<String>)> {
    // gitignore rules: `#` starts a comment at the start of a line or after
    // whitespace; `\#` is a literal `#` in a pattern.
    content
        .lines()
        .filter_map(|line| {
            let mut parts = line
                .split_whitespace()
                .take_while(|word| !word.starts_with('#'));
            let pattern = parts.next()?.replace("\\#", "#");
            let owners: Vec<String> = parts.map(str::to_string).collect();
            Some((pattern, owners))
        })
        .collect()
}

/// The owners of `path`: the last rule that matches wins, as on GitHub.
pub fn codeowners_for(content: &str, path: &str) -> Vec<String> {
    parse_codeowners(content)
        .into_iter()
        .rev()
        .find(|(pattern, _)| codeowners_matches(pattern, path))
        .map(|(_, owners)| owners)
        .unwrap_or_default()
}

/// gitignore-style matching, the subset CODEOWNERS files use: `*`, `**`,
/// a leading `/` anchoring to the root, a trailing `/` meaning a directory,
/// and a pattern without a `/` matching at any depth. A pattern that matches
/// a directory owns everything below it, except `dir/*`, which GitHub reads
/// as the directory's direct children only (`dir/*/` is still every folder
/// in `dir`, and all of each one).
pub fn codeowners_matches(pattern: &str, path: &str) -> bool {
    let path_parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let directory = pattern.ends_with('/');
    let trimmed = pattern.trim_matches('/');
    if trimmed.is_empty() || pattern == "*" {
        return true;
    }
    let anchored = pattern.starts_with('/') || trimmed.contains('/');
    let parts: Vec<&str> = trimmed.split('/').collect();
    let owns_below = directory || parts.last() != Some(&"*");
    let starts = if anchored { 0..1 } else { 0..path_parts.len() };
    starts.into_iter().any(|start| {
        let rest = &path_parts[start..];
        (1..=rest.len()).any(|end| {
            let whole = end == rest.len();
            if (whole && directory) || (!whole && !owns_below) {
                return false;
            }
            glob_segments(&parts, &rest[..end])
        })
    })
}

/// Path segments against pattern segments, `**` standing for any number of
/// them. A table rather than backtracking: the rules come from the
/// repository, and backtracking over many `**` takes exponential time.
fn glob_segments(pattern: &[&str], path: &[&str]) -> bool {
    // `rest[j]`: the pattern from the segment after this one matches `path[j..]`.
    let mut rest = vec![false; path.len() + 1];
    rest[path.len()] = true;
    for part in pattern.iter().rev() {
        let mut here = vec![false; path.len() + 1];
        for j in (0..=path.len()).rev() {
            here[j] = if *part == "**" {
                rest[j] || (j < path.len() && here[j + 1])
            } else {
                j < path.len() && glob_segment(part, path[j]) && rest[j + 1]
            };
        }
        rest = here;
    }
    rest[0]
}

/// `*` and `?` within one path segment.
fn glob_segment(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}
