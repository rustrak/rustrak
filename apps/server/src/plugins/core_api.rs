//! A plugin's calls on Rustrak's own data: `issues` and `projects` in
//! `wit/plugin.wit` (0.1.3), `ctx.issues()` and `ctx.projects()` in the SDK.
//!
//! Each call runs the API's own handler in-process, as MCP's tools do, so
//! validation, the issue's activity and the GitHub sync are the API's. The
//! actor is the plugin: its manifest's `capabilities.core` on the projects
//! it is active in, checked here before the handler checks them again. On
//! one of its routes, the person calling it must hold the permission too,
//! and the change is theirs, made through the plugin. Every activity entry
//! the call records names the plugin ([`ACTING_PLUGIN`]).

use std::sync::Arc;
use std::time::Duration;

use actix_web::body::MessageBody;
use actix_web::{HttpResponse, web};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use super::events::{PluginEvents, issue_data};
use super::host::PluginHost;
use super::runtime::{
    core_types as wt, email, github, gitlab, integration_types, issues as wit, slack, webhook_types,
};
use crate::auth::ApiActor;
use crate::db::DbPool;
use crate::error::{AppError, AppResult};
use crate::models::rbac::{Access, Action, Assignment, Grants, Resource};
use crate::models::{UpdateIssueState, User};
use crate::routes::issues;
use crate::services::issue_social::{ACTING_PLUGIN, ActingPlugin};
use crate::services::users::UsersService;
use crate::services::{EventService, IssueService, ProjectService};

/// One call, as the plugin made it.
pub enum CoreCall {
    GetIssue(String),
    LatestEvent(String),
    ListIssues(i64, wit::IssueQuery),
    UpdateIssue(String, wit::Changes),
    AssignIssue(String, Option<String>),
    CommentIssue(String, String),
    ListProjects,
    GetProject(i64),
    /// Where it sends, and what.
    Slack(Via, slack::Message),
    Email(Via, email::Message),
    /// The JSON body a webhook sends.
    Webhook(Via, String),
    /// The JSON a custom webhook's template reads.
    CustomWebhook(Via, String),
    /// The integrations shared with it, to send through directly.
    Shared,
    GitHubRepositories,
    GitLabRepositories,
    GitHubCreateIssue(String, github::NewIssue),
    GitLabCreateIssue(String, gitlab::NewIssue),
    GitHubComment(String, String),
    GitLabComment(String, String),
}

/// The integration a send goes through.
pub enum Via {
    /// An integration setting: its key, and its value where the call runs.
    Setting(String, Option<Value>),
    /// An integration shared with the plugin, and where the plugin sends:
    /// routing as an alert rule's channel has it.
    Direct(u32, Value),
}

/// What a call answers, as the WIT types it.
pub enum CoreAnswer {
    Issue(wt::Issue),
    Event(Option<wit::Event>),
    Page(wit::IssuePage),
    Project(wt::Project),
    Projects(Vec<wt::Project>),
    Webhook(webhook_types::WebhookResponse),
    Integrations(Vec<integration_types::Integration>),
    Repositories(Vec<String>),
    Links(Vec<github::IssueLink>),
    GitLabLinks(Vec<gitlab::IssueLink>),
    Done,
}

/// `core-types.core-error`, and what `integration-types.integration-error`
/// adds to it.
#[derive(Debug, PartialEq, thiserror::Error)]
pub enum CoreFailure {
    #[error("not found")]
    NotFound,
    #[error("forbidden")]
    Forbidden,
    #[error("the integration setting is not set")]
    NotSet,
    #[error("the integration is turned off")]
    Disabled,
    #[error("{0}")]
    Invalid(String),
    /// The provider's HTTP status, when it answered, and what it said.
    #[error("{1}")]
    Provider(Option<u16>, String),
    #[error("the call ran out of time")]
    Timeout,
    #[error("{0}")]
    Connection(String),
    #[error("{0}")]
    Other(String),
}

/// Runs a call within the time its plugin call has left.
pub type CoreSource =
    Arc<dyn Fn(CoreCall, Duration) -> Result<CoreAnswer, CoreFailure> + Send + Sync>;

/// Who the calls act for.
#[derive(Clone)]
pub struct Caller {
    pub pool: DbPool,
    pub plugin: Arc<str>,
    /// Its manifest's `capabilities.core`.
    pub grants: Vec<(Resource, Action)>,
    /// Separate from the GitHub import and the core issue permissions.
    pub gitlab: bool,
    /// The person calling its route, and what they may do.
    pub person: Option<(Option<User>, Access)>,
    pub events: PluginEvents,
    /// Its integration settings: each key's kind.
    pub settings: std::collections::BTreeMap<String, crate::models::ProviderType>,
    /// Its manifest's `capabilities.direct_integrations`.
    pub direct: Vec<crate::models::ProviderType>,
    /// The instance's SMTP, which an email integration's own override.
    pub smtp: crate::config::SmtpSettings,
    /// Where links back to Rustrak point.
    pub dashboard_url: String,
}

/// The calls of one plugin call, made as `caller`, on the call's thread in
/// the caller's runtime, like its other host functions.
pub fn source(caller: Caller) -> CoreSource {
    Arc::new(move |call, left| {
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| CoreFailure::Other("no runtime to run it on".into()))?;
        let plugin = ActingPlugin {
            name: caller.plugin.clone(),
            gitlab: caller.gitlab,
        };
        let run = ACTING_PLUGIN.scope(plugin, caller.run(call));
        runtime
            .block_on(tokio::time::timeout(left, run))
            .unwrap_or(Err(CoreFailure::Timeout))
    })
}

pub(super) fn failure(e: AppError) -> CoreFailure {
    match e {
        AppError::NotFound(_) => CoreFailure::NotFound,
        AppError::Forbidden(_) | AppError::Unauthorized(_) => CoreFailure::Forbidden,
        AppError::Validation(m) | AppError::Conflict(m) => CoreFailure::Invalid(m),
        e => {
            log::error!(target: "rustrak::plugin", "core call failed: {e}");
            CoreFailure::Other(e.to_string())
        }
    }
}

impl Caller {
    async fn run(&self, call: CoreCall) -> Result<CoreAnswer, CoreFailure> {
        match call {
            CoreCall::GetIssue(id) => {
                let (project, id) = self.issue(&id).await?;
                let response = self
                    .handler(issues::get_issue(
                        self.data(),
                        web::Path::from((project, id)),
                        self.actor(project),
                    ))
                    .await?;
                Ok(CoreAnswer::Issue(self.issue_record(project, id, response)?))
            }
            CoreCall::UpdateIssue(id, changes) => {
                let (status, substatus) = match changes.status {
                    None => (None, None),
                    Some(wit::StatusChange::Unresolved) => (Some("unresolved"), None),
                    Some(wit::StatusChange::Resolved) => (Some("resolved"), None),
                    Some(wit::StatusChange::ResolvedInNextRelease) => {
                        (Some("resolvedInNextRelease"), None)
                    }
                    Some(wit::StatusChange::Ignored(until)) => (
                        Some("ignored"),
                        Some(match until {
                            wit::IgnoreUntil::Forever => "archived_forever",
                            wit::IgnoreUntil::Escalating => "archived_until_escalating",
                        }),
                    ),
                };
                let body = UpdateIssueState {
                    status: status.map(str::to_string),
                    substatus: substatus.map(str::to_string),
                    priority: changes.priority.map(|p| priority(p).to_string()),
                    ..UpdateIssueState::default()
                };
                self.update(&id, body).await
            }
            CoreCall::AssignIssue(id, email) => {
                let (project, _) = self.issue(&id).await?;
                let assignee = match email {
                    Some(email) => Some(self.assignee(&email, project).await?),
                    None => None,
                };
                let body = UpdateIssueState {
                    assigned_to: Some(assignee),
                    assignee_type: Some(assignee.map(|_| "user".to_string())),
                    ..UpdateIssueState::default()
                };
                self.update(&id, body).await
            }
            CoreCall::CommentIssue(id, text) => {
                let (project, id) = self.issue(&id).await?;
                self.allowed(project, Resource::Issues, Action::Update)
                    .await?;
                self.handler(issues::create_issue_comment(
                    self.data(),
                    web::Path::from((project, id)),
                    Ok(web::Json(issues::CommentRequest { text })),
                    self.actor(project),
                ))
                .await?;
                Ok(CoreAnswer::Done)
            }
            CoreCall::LatestEvent(id) => {
                let (project, id) = self.issue(&id).await?;
                self.allowed(project, Resource::Issues, Action::Read)
                    .await?;
                let event = EventService::latest_for_issue(&self.pool, id)
                    .await
                    .map_err(failure)?;
                Ok(CoreAnswer::Event(event.as_ref().map(event_record)))
            }
            CoreCall::ListIssues(project, query) => {
                let project = i32::try_from(project).map_err(|_| CoreFailure::NotFound)?;
                self.allowed(project, Resource::Issues, Action::Read)
                    .await?;
                let page = self
                    .handler(issues::list_issues(
                        self.data(),
                        web::Path::from(project),
                        web::Query(list_query(query)),
                        self.actor(project),
                    ))
                    .await?;
                let page: PageJson =
                    serde_json::from_value(page).map_err(|e| CoreFailure::Other(e.to_string()))?;
                let mut items = Vec::with_capacity(page.items.len());
                for item in page.items {
                    let id = item
                        .get("id")
                        .and_then(Value::as_str)
                        .and_then(|id| id.parse().ok())
                        .unwrap_or_default();
                    items.push(self.issue_record(project, id, item)?);
                }
                Ok(CoreAnswer::Page(wit::IssuePage {
                    items,
                    total_count: page.total_count,
                    page: page.page,
                    per_page: page.per_page,
                    total_pages: page.total_pages,
                }))
            }
            CoreCall::ListProjects => {
                let mut projects = Vec::new();
                for p in ProjectService::list(&self.pool).await.map_err(failure)? {
                    if self.sees(p.id) && self.active(p.id).await? {
                        projects.push(project_record(p));
                    }
                }
                Ok(CoreAnswer::Projects(projects))
            }
            CoreCall::GetProject(id) => {
                let id = i32::try_from(id).map_err(|_| CoreFailure::NotFound)?;
                if !self.sees(id) || !self.active(id).await? {
                    return Err(CoreFailure::NotFound);
                }
                let p = ProjectService::get_by_id(&self.pool, id)
                    .await
                    .map_err(failure)?;
                Ok(CoreAnswer::Project(project_record(p)))
            }
            call => self.integration(call).await,
        }
    }

    /// `PATCH`es the issue `id` with `body`: the issue as it is after.
    async fn update(&self, id: &str, body: UpdateIssueState) -> Result<CoreAnswer, CoreFailure> {
        let (project, id) = self.issue(id).await?;
        self.allowed(project, Resource::Issues, Action::Update)
            .await?;
        let response = self
            .handler(issues::update_issue(
                self.data(),
                web::Path::from((project, id)),
                web::Json(body),
                self.actor(project),
            ))
            .await?;
        Ok(CoreAnswer::Issue(self.issue_record(project, id, response)?))
    }

    /// The issue `id` and its project, once the plugin may read it there.
    async fn issue(&self, id: &str) -> Result<(i32, Uuid), CoreFailure> {
        let id: Uuid = id
            .parse()
            .map_err(|_| CoreFailure::Invalid(format!("{id} is not an issue id")))?;
        let issue = IssueService::get_by_id(&self.pool, id)
            .await
            .map_err(failure)?;
        self.allowed(issue.project_id, Resource::Issues, Action::Read)
            .await?;
        Ok((issue.project_id, id))
    }

    pub(super) async fn active(&self, project: i32) -> Result<bool, CoreFailure> {
        PluginHost::active_in(&self.pool, &self.plugin, project)
            .await
            .map_err(failure)
    }

    /// Whether the person calling its route, if anyone is, sees `project`.
    fn sees(&self, project: i32) -> bool {
        self.person
            .as_ref()
            .is_none_or(|(_, access)| access.can(Resource::Project, Action::Read, Some(project)))
    }

    /// Fails unless the plugin is active in `project` and may do `action`
    /// on `resource` there, and so may the person calling it, if anyone is.
    /// Not active, or a project the person cannot see: not found.
    async fn allowed(
        &self,
        project: i32,
        resource: Resource,
        action: Action,
    ) -> Result<(), CoreFailure> {
        if !self.active(project).await? {
            return Err(CoreFailure::NotFound);
        }
        if !self.access(project).can(resource, action, Some(project)) {
            return Err(CoreFailure::Forbidden);
        }
        if let Some((_, access)) = &self.person {
            if !access.can(Resource::Project, Action::Read, Some(project)) {
                return Err(CoreFailure::NotFound);
            }
            if !access.can(resource, action, Some(project)) {
                return Err(CoreFailure::Forbidden);
            }
        }
        Ok(())
    }

    /// The plugin's permissions, on `project`.
    fn access(&self, project: i32) -> Access {
        Access::new(vec![Assignment {
            project_id: Some(project),
            grants: Grants::of(self.grants.iter().copied()),
        }])
    }

    /// The actor a handler sees: the plugin's permissions, for the person
    /// calling it if anyone is, so the activity is theirs.
    fn actor(&self, project: i32) -> ApiActor {
        ApiActor {
            user: self.person.as_ref().and_then(|(user, _)| user.clone()),
            access: self.access(project),
            token: None,
        }
    }

    fn data(&self) -> web::Data<DbPool> {
        web::Data::new(self.pool.clone())
    }

    /// Runs a handler: its body, JSON.
    async fn handler(
        &self,
        handler: impl Future<Output = AppResult<HttpResponse>>,
    ) -> Result<Value, CoreFailure> {
        let response = handler.await.map_err(failure)?;
        let bytes = response
            .into_body()
            .try_into_bytes()
            .map_err(|_| CoreFailure::Other("the answer could not be read".into()))?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|e| CoreFailure::Other(e.to_string()))
    }

    /// The issue the API answered, as the issue events carry it.
    fn issue_record(
        &self,
        project: i32,
        id: Uuid,
        response: Value,
    ) -> Result<wt::Issue, CoreFailure> {
        let data = issue_data(response, self.events.issue_url(project, id));
        let i: IssueJson =
            serde_json::from_value(data).map_err(|e| CoreFailure::Other(e.to_string()))?;
        let known = |what: &str, value: &str| CoreFailure::Other(format!("{what} {value}"));
        Ok(wt::Issue {
            status: match i.status.as_str() {
                "unresolved" => wt::IssueStatus::Unresolved,
                "resolved" => wt::IssueStatus::Resolved,
                "ignored" => wt::IssueStatus::Ignored,
                other => return Err(known("status", other)),
            },
            substatus: match i.substatus.as_deref() {
                None => None,
                Some("ongoing") => Some(wt::IssueSubstatus::Ongoing),
                Some("escalating") => Some(wt::IssueSubstatus::Escalating),
                Some("regressed") => Some(wt::IssueSubstatus::Regressed),
                Some("new") => Some(wt::IssueSubstatus::New),
                Some("archived_until_escalating") => {
                    Some(wt::IssueSubstatus::ArchivedUntilEscalating)
                }
                Some("archived_until_condition_met") => {
                    Some(wt::IssueSubstatus::ArchivedUntilConditionMet)
                }
                Some("archived_forever") => Some(wt::IssueSubstatus::ArchivedForever),
                Some(other) => return Err(known("substatus", other)),
            },
            priority: match i.priority.as_deref() {
                None => None,
                Some("low") => Some(wt::Priority::Low),
                Some("medium") => Some(wt::Priority::Medium),
                Some("high") => Some(wt::Priority::High),
                Some(other) => return Err(known("priority", other)),
            },
            id: i.id,
            short_id: i.short_id,
            title: i.title,
            value: i.value,
            culprit: i.culprit,
            level: i.level,
            platform: i.platform,
            issue_type: i.issue_type,
            issue_category: i.issue_category,
            first_seen: i.first_seen,
            last_seen: i.last_seen,
            event_count: i.event_count,
            first_release: i.first_release,
            last_release: i.last_release,
            assigned_to: i.assigned_to,
            assignee_type: i.assignee_type,
            url: i.url,
        })
    }

    /// The id of the user with `email`, if they can see `project`: whom an
    /// issue there can be assigned to.
    async fn assignee(&self, email: &str, project: i32) -> Result<i32, CoreFailure> {
        let nobody =
            || CoreFailure::Invalid(format!("no one with the email {email} sees this project"));
        let user = UsersService::get_by_email(&self.pool, email.trim())
            .await
            .map_err(failure)?
            .ok_or_else(nobody)?;
        let id = user.id;
        let actor = ApiActor::for_user(&self.pool, user)
            .await
            .map_err(failure)?;
        if actor
            .access
            .can(Resource::Project, Action::Read, Some(project))
        {
            Ok(id)
        } else {
            Err(nobody())
        }
    }
}

/// An issue as [`issue_data`] shapes it, before its sets become WIT enums.
#[derive(Deserialize)]
struct IssueJson {
    id: String,
    short_id: String,
    title: String,
    value: String,
    culprit: String,
    level: Option<String>,
    platform: Option<String>,
    status: String,
    substatus: Option<String>,
    priority: Option<String>,
    issue_type: String,
    issue_category: String,
    first_seen: String,
    last_seen: String,
    event_count: i64,
    first_release: String,
    last_release: String,
    assigned_to: Option<i64>,
    assignee_type: Option<String>,
    url: Option<String>,
}

#[derive(Deserialize)]
struct PageJson {
    items: Vec<Value>,
    total_count: i64,
    page: i64,
    per_page: i64,
    total_pages: i64,
}

fn priority(p: wt::Priority) -> &'static str {
    match p {
        wt::Priority::Low => "low",
        wt::Priority::Medium => "medium",
        wt::Priority::High => "high",
    }
}

fn project_record(p: crate::models::Project) -> wt::Project {
    wt::Project {
        id: p.id.into(),
        slug: p.slug,
        name: p.name,
    }
}

/// The issues API's query for `query`: what it leaves out, the API's
/// default.
fn list_query(q: wit::IssueQuery) -> issues::ListIssuesQuery {
    use crate::pagination::{IssueCategory, IssueFilter, IssueSort, SortOrder};
    let joined = |values: Vec<String>| (!values.is_empty()).then(|| values.join(","));
    issues::ListIssuesQuery {
        page: q
            .page
            .map_or_else(crate::pagination::default_page, i64::from),
        per_page: q
            .per_page
            .map_or_else(crate::pagination::default_per_page, i64::from),
        sort: match q.sort {
            None | Some(wit::IssueSort::LastSeen) => IssueSort::LastSeen,
            Some(wit::IssueSort::FirstSeen) => IssueSort::FirstSeen,
            Some(wit::IssueSort::EventCount) => IssueSort::EventCount,
            Some(wit::IssueSort::Priority) => IssueSort::Priority,
        },
        order: if q.ascending {
            SortOrder::Asc
        } else {
            SortOrder::Desc
        },
        filter: match q.filter {
            None => IssueFilter::default(),
            Some(wit::IssueFilter::Open) => IssueFilter::Open,
            Some(wit::IssueFilter::Resolved) => IssueFilter::Resolved,
            Some(wit::IssueFilter::Muted) => IssueFilter::Muted,
            Some(wit::IssueFilter::All) => IssueFilter::All,
        },
        category: match q.category {
            None => IssueCategory::default(),
            Some(wit::IssueCategory::Error) => IssueCategory::Error,
            Some(wit::IssueCategory::Feedback) => IssueCategory::Feedback,
            Some(wit::IssueCategory::Performance) => IssueCategory::Performance,
        },
        q: q.text,
        short_id_lookup: false,
        environment: joined(q.environments),
        release: joined(q.releases),
        level: joined(q.levels),
        priority: joined(
            q.priorities
                .into_iter()
                .map(|p| priority(p).to_string())
                .collect(),
        ),
        assigned: None,
        first_seen: None,
        last_seen: None,
        events_min: None,
        events_max: None,
    }
}

/// Text, whatever JSON value an SDK sent.
fn text_of(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_string)
}

fn event_record(event: &crate::models::Event) -> wit::Event {
    let data = &event.data;
    let text = |s: &str| (!s.is_empty()).then(|| s.to_string());
    let field = |v: &Value, key: &str| v.get(key).filter(|v| !v.is_null()).map(text_of);
    // Sentry's `exception.values` lists the outermost exception last.
    let exception = data
        .pointer("/exception/values")
        .and_then(Value::as_array)
        .and_then(|v| v.last())
        .map(|e| wit::Exception {
            kind: field(e, "type"),
            value: field(e, "value"),
        });
    // The formatted text first, in any of the shapes SDKs send it.
    let message = [
        "/logentry/formatted",
        "/logentry/message",
        "/logentry",
        "/message",
        "/message/formatted",
        "/message/message",
    ]
    .iter()
    .find_map(|at| data.pointer(at).and_then(Value::as_str))
    .map(str::to_string);
    // SDKs send tags as an object or as `[key, value]` pairs, their values
    // not always text: a plugin reads them as text.
    let tags = match data.get("tags") {
        Some(Value::Object(tags)) => tags.iter().map(|(k, v)| (k.clone(), text_of(v))).collect(),
        Some(Value::Array(pairs)) => pairs
            .iter()
            .filter_map(|p| Some((p.get(0)?.as_str()?.to_string(), text_of(p.get(1)?))))
            .collect(),
        _ => Vec::new(),
    };
    wit::Event {
        id: event.event_id.simple().to_string(),
        timestamp: event
            .timestamp
            .to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true),
        level: event.level.clone(),
        platform: event.platform.clone(),
        environment: text(&event.environment),
        release: text(&event.release),
        message,
        exception,
        tags,
        user: data
            .get("user")
            .filter(|u| u.is_object())
            .map(|u| wit::EventUser {
                id: field(u, "id"),
                email: field(u, "email"),
                username: field(u, "username"),
                ip_address: field(u, "ip_address"),
            }),
    }
}
