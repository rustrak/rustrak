//! What Rustrak does on GitHub: open and link issues, and mirror status,
//! comments and assignees onto the GitHub issues linked to a Rustrak issue.
//!
//! The mirroring runs off the request path: a slow or unreachable GitHub must
//! never fail or delay the change a person made in Rustrak.

use std::collections::HashSet;
use std::future::Future;
use std::mem::DropGuard;
use std::sync::{LazyLock, Mutex};

use chrono::Utc;

use serde_json::json;
use uuid::Uuid;

use super::client::GitHubClient;
use super::{GitHubService, event_text, issue_body, parse_issue_reference};
use crate::db::DbPool;
use crate::error::{AppError, AppResult};
use crate::models::alert::RuleConditions;
use crate::models::github::{CreateGitHubIssue, GitHubApp, GitHubIssueDraft, IssueLink};
use crate::models::{AlertType, Issue, Project};
use crate::services::{AlertService, EventService, IssueSocialService};

/// Runs a sync in the background and logs, rather than surfaces, a failure.
// ponytail: fire-and-forget, no retry; a durable queue if lost syncs matter.
pub fn spawn<F>(what: &'static str, future: F)
where
    F: Future<Output = AppResult<()>> + Send + 'static,
{
    tokio::spawn(async move {
        if let Err(error) = future.await {
            log::warn!("GitHub {what} failed: {error}");
        }
    });
}

/// The app and the installation that act for a project's repository.
async fn project_installation(
    pool: &DbPool,
    project_id: i32,
) -> AppResult<Option<(GitHubApp, i64, String)>> {
    let Some(app) = GitHubService::app(pool).await? else {
        return Ok(None);
    };
    Ok(GitHubService::project_repository_row(pool, project_id)
        .await?
        .map(|repo| (app, repo.installation_id, repo.repo_full_name)))
}

/// The installation that acts for `repo`: the one a project points it at,
/// else whichever installation GitHub says reaches it, as long as Rustrak
/// knows that installation and it is not suspended. Says why when none does.
async fn installation_for(pool: &DbPool, app: &GitHubApp, repo: &str) -> AppResult<i64> {
    if !super::is_repo_full_name(repo) {
        return Err(AppError::Validation(format!(
            "`{repo}` is not a repository: write it as owner/repo"
        )));
    }
    if let Some(id) = GitHubService::installation_of_project_repo(pool, repo).await? {
        return Ok(id);
    }
    let Some(id) = GitHubClient::new(app).repository_installation(repo).await? else {
        return Err(AppError::Validation(format!(
            "The GitHub App cannot reach {repo}: it does not exist, or the app is not installed on it"
        )));
    };
    let known = GitHubService::installations(pool)
        .await?
        .into_iter()
        .any(|i| i.id == id && !i.suspended);
    if !known {
        return Err(AppError::Validation(format!(
            "{repo} belongs to a GitHub App installation not connected to Rustrak"
        )));
    }
    Ok(id)
}

/// What creating a GitHub issue sends unless told otherwise, as Sentry
/// writes it: a link back, then the latest event's exceptions in a code
/// block, with the project's and the instance's templates applied.
pub async fn draft(
    pool: &DbPool,
    project: &Project,
    issue: &Issue,
    dashboard_url: &str,
) -> AppResult<GitHubIssueDraft> {
    let template = GitHubService::effective_issue_template(pool, project.id).await?;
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
    let assignee = match (issue.assigned_to, issue.assignee_type.as_deref()) {
        (Some(user_id), None | Some("user")) => github_login(pool, user_id).await?,
        _ => None,
    };
    Ok(GitHubIssueDraft {
        title: format!("{}{}", template.title_prefix, issue.title()),
        body,
        labels: template.labels,
        assignee,
        assignees: Vec::new(),
    })
}

async fn record_link(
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
    if let Err(e) =
        IssueSocialService::add_activity(pool, issue_id, user_id, "github_link", &data).await
    {
        log::warn!("Could not record GitHub link activity: {e}");
    }
}

/// Opens a GitHub issue in `repository`, else the project's, and links it.
/// Opened by a plugin, its body ends saying so.
pub async fn create_issue(
    pool: &DbPool,
    project: &Project,
    issue: &Issue,
    input: CreateGitHubIssue,
    repository: Option<&str>,
    user_id: Option<i32>,
    dashboard_url: &str,
) -> AppResult<IssueLink> {
    let (app, installation_id, repo) = match repository.map(str::trim).filter(|r| !r.is_empty()) {
        Some(repo) => {
            let app = GitHubService::require_app(pool).await?;
            let installation_id = installation_for(pool, &app, repo).await?;
            (app, installation_id, repo.to_string())
        }
        None => project_installation(pool, project.id)
            .await?
            .ok_or_else(|| AppError::Validation("This project has no GitHub repository".into()))?,
    };
    let draft = draft(pool, project, issue, dashboard_url).await?;
    let title = input
        .title
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(draft.title);
    // An empty body is one the person cleared, not one left out.
    let mut body = input.body.unwrap_or(draft.body);
    if let Some(plugin) = crate::services::issue_social::acting_plugin() {
        body.push_str(&format!("\n\n_Opened by the {plugin} plugin in Rustrak._"));
    }
    let labels = input.labels.unwrap_or(draft.labels);
    let assignee = input.assignee.or(draft.assignee);
    let assignee = assignee.as_deref().map(str::trim).filter(|a| !a.is_empty());
    let remote = GitHubClient::new(&app)
        .create_issue(installation_id, &repo, &title, &body, &labels, assignee)
        .await?;
    let link = GitHubService::add_link(pool, issue.id, &repo, &remote).await?;
    record_link(pool, issue.id, user_id, &link, "created").await;
    // A status change made while GitHub was answering found no link to
    // mirror onto. Only that one: an issue opened for an already resolved
    // Rustrak issue stays open, as it was asked for.
    let now = crate::services::IssueService::get_by_id(pool, issue.id).await?;
    if now.status != issue.status {
        spawn("status sync", mirror_status(pool.clone(), issue.id));
    }
    Ok(link)
}

/// Links an existing GitHub issue, and leaves a comment on it pointing back,
/// as Sentry does. Not a pull request: the issues API answers for one too, but
/// its status would not sync back, and closing it from here would close it
/// unmerged.
pub async fn link_issue(
    pool: &DbPool,
    project: &Project,
    issue: &Issue,
    reference: &str,
    user_id: Option<i32>,
    dashboard_url: &str,
) -> AppResult<IssueLink> {
    let (app, installation_id, project_repo) = project_installation(pool, project.id)
        .await?
        .ok_or_else(|| AppError::Validation("This project has no GitHub repository".into()))?;
    let (repo, number) =
        parse_issue_reference(reference, Some(&project_repo)).ok_or_else(|| {
            AppError::Validation(
                "Use a GitHub issue URL, owner/repo#123, or #123 for this project's repository"
                    .into(),
            )
        })?;
    let client = GitHubClient::new(&app);
    let remote = client.issue(installation_id, &repo, number).await?;
    if remote.url.contains("/pull/") {
        return Err(AppError::Validation(format!(
            "{repo}#{number} is a pull request; link a GitHub issue instead"
        )));
    }
    let link = GitHubService::add_link(pool, issue.id, &repo, &remote).await?;
    record_link(pool, issue.id, user_id, &link, "linked").await;
    let url = AlertService::build_issue_url(dashboard_url, project.id, issue.id);
    let note = format!(
        "Linked to Rustrak issue [{}]({url}).",
        issue.short_id(&project.slug)
    );
    if let Err(e) = client
        .add_comment(installation_id, &repo, number, &note)
        .await
    {
        log::warn!("Could not comment on {repo}#{number}: {e}");
    }
    Ok(link)
}

pub async fn unlink_issue(
    pool: &DbPool,
    issue_id: Uuid,
    link_id: i32,
    user_id: Option<i32>,
) -> AppResult<()> {
    let link = GitHubService::links(pool, issue_id)
        .await?
        .into_iter()
        .find(|l| l.id == link_id)
        .ok_or_else(|| AppError::NotFound(format!("Link {link_id} not found")))?;
    GitHubService::delete_link(pool, issue_id, link_id).await?;
    record_link(pool, issue_id, user_id, &link, "unlinked").await;
    Ok(())
}

/// The app, and each GitHub issue linked to `issue_id` with the
/// installation that reaches it: the project's for its repository, its own
/// for another (one a plugin opened the issue in, say). A link no known
/// installation reaches is left out.
async fn mirror_targets(
    pool: &DbPool,
    issue_id: Uuid,
) -> AppResult<Option<(GitHubApp, Vec<(i64, IssueLink)>)>> {
    let links = GitHubService::links(pool, issue_id).await?;
    if links.is_empty() {
        return Ok(None);
    }
    let Some(app) = GitHubService::app(pool).await? else {
        return Ok(None);
    };
    let issue = crate::services::IssueService::get_by_id(pool, issue_id).await?;
    let project = GitHubService::project_repository_row(pool, issue.project_id).await?;
    let mut targets = Vec::with_capacity(links.len());
    for link in links {
        let installation = match &project {
            Some(repo)
                if repo
                    .repo_full_name
                    .eq_ignore_ascii_case(&link.repo_full_name) =>
            {
                Ok(repo.installation_id)
            }
            _ => installation_for(pool, &app, &link.repo_full_name).await,
        };
        match installation {
            Ok(id) => targets.push((id, link)),
            Err(e) => skip_failed(&link, Err(e)),
        }
    }
    Ok(Some((app, targets)))
}

/// Closes (or reopens) the linked GitHub issues to match the Rustrak issue's
/// status as it is now. Ignored issues leave GitHub alone.
///
/// A change made while GitHub was answering may have been skipped by its own
/// sync, which saw this one's link state from before; so after each pass the
/// status is read again, and another pass runs until it stops moving.
pub async fn mirror_status(pool: DbPool, issue_id: Uuid) -> AppResult<()> {
    loop {
        let issue = crate::services::IssueService::get_by_id(&pool, issue_id).await?;
        let state = match issue.status.as_str() {
            crate::models::STATUS_RESOLVED => "closed",
            crate::models::STATUS_UNRESOLVED => "open",
            _ => return Ok(()),
        };
        let Some((app, links)) = mirror_targets(&pool, issue_id).await? else {
            return Ok(());
        };
        let client = GitHubClient::new(&app);
        for (installation_id, link) in links.iter().filter(|(_, l)| l.state != state) {
            let result = async {
                client
                    .set_issue_state(*installation_id, &link.repo_full_name, link.number, state)
                    .await?;
                GitHubService::set_remote_state(&pool, &link.repo_full_name, link.number, state)
                    .await
            }
            .await;
            skip_failed(link, result);
        }
        let now = crate::services::IssueService::get_by_id(&pool, issue_id).await?;
        if now.status == issue.status {
            return Ok(());
        }
    }
}

/// One link GitHub refuses (a repository the installation lost, say) must not
/// keep the others from syncing.
fn skip_failed(link: &IssueLink, result: AppResult<()>) {
    if let Err(e) = result {
        log::warn!(
            "GitHub sync skipped {}#{}: {e}",
            link.repo_full_name,
            link.number
        );
    }
}

/// The user's GitHub login, if they set one.
async fn github_login(pool: &DbPool, user_id: i32) -> AppResult<Option<String>> {
    let login: Option<(Option<String>,)> =
        sqlx::query_as("SELECT github_login FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    Ok(login.and_then(|(l,)| l).filter(|l| !l.is_empty()))
}

/// Posts a plugin's `text` on every GitHub issue linked to the Rustrak
/// issue, saying it comes from the plugin. Unlike the mirror, a failure is
/// the caller's: the links commented on, or why none could be.
pub async fn comment(
    pool: &DbPool,
    issue_id: Uuid,
    user_id: Option<i32>,
    plugin: &str,
    text: &str,
) -> AppResult<Vec<IssueLink>> {
    let (app, links) = mirror_targets(pool, issue_id)
        .await?
        .filter(|(_, links)| !links.is_empty())
        .ok_or_else(|| {
            AppError::Validation(
                "The issue has no linked GitHub issue the GitHub App can reach".into(),
            )
        })?;
    let author = match user_id {
        Some(id) => github_login(pool, id)
            .await?
            .map(|l| format!("@{l} via the {plugin} plugin")),
        None => None,
    }
    .unwrap_or_else(|| format!("Rustrak, via the {plugin} plugin"));
    let body = format!("**{author}**:\n\n{text}");
    let client = GitHubClient::new(&app);
    for (installation_id, link) in &links {
        client
            .add_comment(*installation_id, &link.repo_full_name, link.number, &body)
            .await?;
    }
    Ok(links.into_iter().map(|(_, link)| link).collect())
}

/// Copies a Rustrak comment onto the linked GitHub issues. The author shows
/// as their GitHub login, never their email: linked repositories can be public.
/// A plugin's comment, for someone or on its own, names the plugin.
pub async fn mirror_comment(
    pool: DbPool,
    issue_id: Uuid,
    user_id: Option<i32>,
    plugin: Option<String>,
    text: String,
) -> AppResult<()> {
    let Some((app, links)) = mirror_targets(&pool, issue_id).await? else {
        return Ok(());
    };
    let login = match user_id {
        Some(id) => github_login(&pool, id).await?.map(|l| format!("@{l}")),
        None => None,
    };
    let author = match (login, plugin) {
        (login, None) => login.unwrap_or_else(|| "A Rustrak user".to_string()),
        (Some(login), Some(plugin)) => format!("{login} via the {plugin} plugin"),
        (None, Some(plugin)) => format!("Rustrak, via the {plugin} plugin"),
    };
    let client = GitHubClient::new(&app);
    let body = format!("**{author}** commented in Rustrak:\n\n{text}");
    for (installation_id, link) in &links {
        skip_failed(
            link,
            client
                .add_comment(*installation_id, &link.repo_full_name, link.number, &body)
                .await,
        );
    }
    Ok(())
}

/// Assigns the linked GitHub issues to the Rustrak assignee's GitHub login,
/// or clears them when the issue is unassigned. An assignee without a GitHub
/// login set leaves GitHub alone, and so does one that is not a user, and so
/// does `except`, the GitHub issue the change came from.
///
/// Reads the assignee as it is now, not as it was when the change was made,
/// and again after each pass, as `mirror_status` does: a slow request for an
/// earlier assignee must not land last.
pub async fn mirror_assignee(
    pool: DbPool,
    issue_id: Uuid,
    except: Option<(String, i64)>,
) -> AppResult<()> {
    let assignee = |issue: &Issue| (issue.assigned_to, issue.assignee_type.clone());
    loop {
        let issue = crate::services::IssueService::get_by_id(&pool, issue_id).await?;
        let user_id = match (issue.assigned_to, issue.assignee_type.as_deref()) {
            // Cleared, whatever type came with it.
            (None, _) => None,
            // No type is how the dashboard assigns a person.
            (Some(user_id), None | Some("user")) => Some(user_id),
            (Some(_), Some(_)) => return Ok(()),
        };
        let logins = match user_id {
            Some(user_id) => match github_login(&pool, user_id).await? {
                Some(login) => vec![login],
                None => return Ok(()),
            },
            None => Vec::new(),
        };
        let Some((app, links)) = mirror_targets(&pool, issue_id).await? else {
            return Ok(());
        };
        let client = GitHubClient::new(&app);
        let skipped = |link: &IssueLink| {
            except.as_ref().is_some_and(|(repo, number)| {
                link.repo_full_name.eq_ignore_ascii_case(repo) && link.number == *number
            })
        };
        for (installation_id, link) in links.iter().filter(|(_, l)| !skipped(l)) {
            skip_failed(
                link,
                client
                    .set_assignees(*installation_id, &link.repo_full_name, link.number, &logins)
                    .await,
            );
        }
        let now = crate::services::IssueService::get_by_id(&pool, issue_id).await?;
        if assignee(&now) == assignee(&issue) {
            return Ok(());
        }
    }
}

/// The Rustrak issues an `auto_create` is opening a GitHub issue for right now.
// ponytail: in memory, fine for one process per database (the only deployment).
static OPENING: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(Default::default);

/// Holds an issue in `OPENING` until the run that claimed it drops the guard.
fn claim_opening(issue_id: Uuid) -> Option<DropGuard<Uuid, impl FnOnce(Uuid)>> {
    let opening = || OPENING.lock().unwrap_or_else(|e| e.into_inner());
    let claimed = opening().insert(issue_id);
    // Built only once the lock is released: dropping the guard takes it.
    claimed.then(|| {
        DropGuard::new(issue_id, move |id| {
            opening().remove(&id);
        })
    })
}

/// Opens a GitHub issue for a new Rustrak issue when the project asked for it
/// and the event passes the project's filters. An issue that already has one
/// keeps it: a replayed event must not open a second, nor one that arrives
/// while the first run is still waiting for GitHub.
pub async fn auto_create(
    pool: DbPool,
    project: Project,
    issue: Issue,
    level: Option<String>,
    environment: Option<String>,
    dashboard_url: String,
) -> AppResult<()> {
    let Some(repo) = GitHubService::project_repository_row(&pool, project.id).await? else {
        return Ok(());
    };
    let conditions = RuleConditions::from_stored(
        &serde_json::from_str(&repo.auto_create_conditions).unwrap_or_default(),
    );
    if !repo.auto_create_issues
        || !conditions.matches(
            AlertType::NewIssue,
            &issue.issue_type,
            level.as_deref(),
            environment.as_deref(),
            issue.digested_event_count,
        )
    {
        return Ok(());
    }
    let Some(_opening) = claim_opening(issue.id) else {
        return Ok(());
    };
    // The row whose settings passed above, not a second read that could name
    // a repository chosen since.
    let Some(app) = GitHubService::app(&pool).await? else {
        return Ok(());
    };
    let (installation_id, repo) = (repo.installation_id, repo.repo_full_name);
    let client = GitHubClient::new(&app);
    let started = Utc::now() - chrono::Duration::minutes(1);
    // Hidden in the body and new to this run, so only the issue this run
    // opened carries it; a pasted link to the Rustrak issue does not.
    let marker = format!("<!-- rustrak:{} -->", Uuid::new_v4());
    // Only this event reaches the count, so a failure is retried here rather
    // than left for a later event. GitHub has no idempotency key and a failed
    // attempt may have opened the issue anyway (an answer lost), so a retry
    // looks for the marker before opening another; one GitHub did return is
    // kept, and only its link is saved again.
    // ponytail: retried in memory; a restart mid-retry still loses it.
    let mut remote: Option<super::client::RemoteIssue> = None;
    for (attempt, wait) in [1, 2, 0].into_iter().enumerate() {
        if !GitHubService::links(&pool, issue.id).await?.is_empty() {
            return Ok(());
        }
        let opened = async {
            let found = match remote.take() {
                Some(known) => Some(known),
                None if attempt > 0 => client
                    .issues_since(installation_id, &repo, started)
                    .await?
                    .into_iter()
                    .find(|(text, _)| text.contains(&marker))
                    .map(|(_, found)| found),
                None => None,
            };
            let opened = match found {
                Some(opened) => opened,
                None => {
                    // Read only to open one, and again in each attempt, so a
                    // failed read is retried and never blocks linking one
                    // GitHub already opened.
                    let draft = draft(&pool, &project, &issue, &dashboard_url).await?;
                    let body = format!("{}\n\n{marker}", draft.body);
                    client
                        .create_issue(
                            installation_id,
                            &repo,
                            &draft.title,
                            &body,
                            &draft.labels,
                            draft.assignee.as_deref(),
                        )
                        .await?
                }
            };
            remote = Some(opened.clone());
            let link = GitHubService::add_link(&pool, issue.id, &repo, &opened).await?;
            record_link(&pool, issue.id, None, &link, "created").await;
            AppResult::Ok(())
        }
        .await;
        match opened {
            // A status change made while GitHub was answering found no link to
            // mirror onto; the new link catches up with it here.
            Ok(()) => return mirror_status(pool, issue.id).await,
            Err(error) if wait > 0 => {
                log::warn!("GitHub issue auto-create failed, retrying in {wait}s: {error}");
                tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
