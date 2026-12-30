//! Gitea and Forgejo. A repository's id survives renames and transfers.

use super::github::{CodeMapping, IssueLink, IssueTemplate, RepoCommit};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConnectGitea {
    /// Base URL of a Gitea or Forgejo instance, including any sub-path. HTTPS,
    /// except for the instance `RUSTRAK_GITEA_PRIVATE_URL` names.
    pub web_url: String,
    /// An access token of a dedicated account. Write only.
    pub access_token: String,
}

#[derive(Serialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GiteaStatus {
    #[cfg_attr(feature = "openapi", schema(required))]
    pub web_url: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub username: Option<String>,
    pub webhook_url: String,
    /// The secret to give Gitea's webhook. Only in the answer that made it.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub webhook_secret: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub last_webhook_at: Option<DateTime<Utc>>,
    pub issue_template: IssueTemplate,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GiteaLogin {
    #[cfg_attr(feature = "openapi", schema(required))]
    pub login: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GiteaRepository {
    pub repo_id: i64,
    pub full_name: String,
    pub default_branch: String,
    pub private: bool,
    pub html_url: String,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateGiteaRepository {
    pub repo_id: i64,
    #[serde(default)]
    pub code_mappings: Vec<CodeMapping>,
    #[serde(default)]
    pub auto_create_issues: bool,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub auto_create_conditions: Option<serde_json::Value>,
    pub issue_template: Option<IssueTemplate>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GiteaProjectRepository {
    pub project_id: i32,
    pub repo_id: i64,
    pub repo_full_name: String,
    pub html_url: String,
    pub default_branch: String,
    pub code_mappings: Vec<CodeMapping>,
    pub auto_create_issues: bool,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub auto_create_conditions: serde_json::Value,
    pub issue_template: IssueTemplate,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub codeowners_rules: Option<usize>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub codeowners_synced_at: Option<DateTime<Utc>>,
}

#[derive(Default, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct IssueGitea {
    /// Whether the project has a Gitea repository now, whatever links it kept.
    pub repository_bound: bool,
    pub links: Vec<IssueLink>,
    pub owners: Vec<String>,
    pub suspect_commits: Vec<RepoCommit>,
}

#[derive(Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateGiteaIssue {
    pub title: Option<String>,
    /// Issue body. Omit to use the draft.
    pub body: Option<String>,
    pub labels: Option<Vec<String>>,
    /// Username. An empty string leaves the issue unassigned.
    pub assignee: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GiteaIssueDraft {
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub assignee: Option<String>,
    pub assignees: Vec<String>,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LinkGiteaIssue {
    /// An issue of the project's repository: its number, `owner/repo#number` or URL.
    pub reference: String,
}
