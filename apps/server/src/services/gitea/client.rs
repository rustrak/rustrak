//! Gitea's REST API, which Forgejo keeps. A repository is remembered by its
//! id: an old name answers with a redirect, and redirects are not followed.
use super::invalid;
use crate::error::AppResult;
use crate::services::github::is_repo_full_name;
use crate::services::repository::http::{Api, Provider, RequestError};
use chrono::{DateTime, SecondsFormat, Utc};
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::OnceLock;

static PRIVATE_URL: OnceLock<String> = OnceLock::new();

const GITEA: Provider = Provider {
    name: "Gitea",
    prefix: "api/v1",
    auth_header: "authorization",
    private_url: &PRIVATE_URL,
    private_http: true,
};

/// Operators can opt one exact installation into private networking, and
/// into plain HTTP, which is how one on the same Docker network answers.
pub fn allow_private_url(url: &str) {
    let _ = PRIVATE_URL.set(url.trim_end_matches('/').to_owned());
}

/// A repository as it is right now.
pub(super) struct Repo {
    pub id: i64,
    pub full_name: String,
    pub default_branch: String,
    pub html_url: String,
    pub private: bool,
    /// Without write access Gitea accepts an edit and drops part of it.
    pub writable: bool,
}

impl Repo {
    fn parse(v: &Value) -> Option<Self> {
        let text = |key: &str| v[key].as_str().map(String::from);
        Some(Self {
            id: v["id"].as_i64()?,
            full_name: text("full_name").filter(|name| is_repo_full_name(name))?,
            default_branch: text("default_branch").unwrap_or_default(),
            html_url: text("html_url")?.trim_end_matches('/').to_owned(),
            private: v["private"] == true,
            writable: v["permissions"]["push"] == true
                && v["has_issues"] == true
                && v["archived"] != true,
        })
    }
}

pub(super) struct Client {
    api: Api,
}

impl Client {
    pub fn new(base: &str, token: &str) -> AppResult<Self> {
        Ok(Self {
            api: Api::new(&GITEA, base, &format!("token {token}"))?,
        })
    }

    pub fn base(&self) -> &str {
        &self.api.base
    }

    pub async fn get(&self, path: &str) -> Result<Value, RequestError> {
        self.api.get(path, &[]).await
    }

    /// Every page, up to `max` items. A server can be set to answer fewer
    /// than the 50 asked for, so only an empty page is the last.
    pub async fn pages(
        &self,
        path: &str,
        query: &[(&str, &str)],
        max: usize,
    ) -> Result<Vec<Value>, RequestError> {
        let mut results = Vec::new();
        for page in 1..=200 {
            let number = page.to_string();
            let mut params = query.to_vec();
            params.extend([("limit", "50"), ("page", number.as_str())]);
            let Value::Array(mut items) = self.api.get(path, &params).await? else {
                return Err(RequestError::InvalidResponse);
            };
            let last = items.is_empty();
            results.append(&mut items);
            if last || results.len() >= max {
                results.truncate(max);
                return Ok(results);
            }
        }
        Err(RequestError::TooLarge)
    }

    /// The `total` commits a push took a branch from `before` to `after`
    /// with, newest first, and the files of each.
    pub async fn pushed(
        &self,
        repo: &str,
        before: &str,
        after: &str,
        total: usize,
    ) -> Result<Vec<Value>, RequestError> {
        let path = format!("repos/{repo}/commits");
        let query = [
            ("sha", after),
            ("stat", "false"),
            ("verification", "false"),
            ("files", "true"),
            ("not", before),
        ];
        let new = before.bytes().all(|b| b == b'0');
        if !new {
            match self.pages(&path, &query, total).await {
                // A force push can drop `before`, which Gitea answers with 500.
                Err(RequestError::Http(_)) => {}
                commits => return commits,
            }
        }
        self.pages(&path, &query[..4], total).await
    }

    /// The account's username.
    pub async fn account(&self) -> AppResult<String> {
        let user = self.get("user").await?;
        user["login"]
            .as_str()
            .filter(|login| !login.is_empty())
            .map(String::from)
            .ok_or_else(|| invalid("Invalid Gitea account"))
    }

    pub async fn repositories(&self) -> AppResult<Vec<Repo>> {
        let mut repos: Vec<_> = self
            .pages("user/repos", &[], usize::MAX)
            .await?
            .iter()
            .filter_map(Repo::parse)
            .filter(|repo| repo.writable)
            .collect();
        repos.sort_by_cached_key(|repo| repo.full_name.to_ascii_lowercase());
        Ok(repos)
    }

    pub async fn repository(&self, id: i64) -> Result<Repo, RequestError> {
        let repo = self.get(&format!("repositories/{id}")).await?;
        Repo::parse(&repo).ok_or(RequestError::InvalidResponse)
    }

    pub async fn codeowners(&self, repo: &Repo) -> AppResult<Option<String>> {
        let paths = [
            "CODEOWNERS",
            "docs/CODEOWNERS",
            ".gitea/CODEOWNERS",
            ".forgejo/CODEOWNERS",
        ]
        .map(|path| format!("repos/{}/raw/{path}", repo.full_name));
        self.api.first_file(paths, &repo.default_branch).await
    }

    /// Who an issue of the repository can be assigned to.
    pub async fn assignees(&self, repo: &str) -> Result<Vec<String>, RequestError> {
        let users = self.get(&format!("repos/{repo}/assignees")).await?;
        let users = users.as_array().ok_or(RequestError::InvalidResponse)?;
        Ok(users
            .iter()
            .filter_map(|user| user["login"].as_str().map(String::from))
            .collect())
    }

    /// The ids of the labels named `names`: Gitea takes no names. One neither
    /// the repository nor its organization has is made, as GitHub does.
    pub async fn labels(&self, repo: &str, names: &[String]) -> Result<Vec<i64>, RequestError> {
        if names.is_empty() {
            return Ok(vec![]);
        }
        let mut known = self
            .pages(&format!("repos/{repo}/labels"), &[], usize::MAX)
            .await?;
        let find = |known: &[Value], name: &str| {
            known
                .iter()
                .find(|label| {
                    label["name"]
                        .as_str()
                        .is_some_and(|known| known.eq_ignore_ascii_case(name))
                })
                .and_then(|label| label["id"].as_i64())
        };
        if names.iter().any(|name| find(&known, name).is_none()) {
            let owner = repo.split('/').next().unwrap_or_default();
            match self
                .pages(&format!("orgs/{owner}/labels"), &[], usize::MAX)
                .await
            {
                Ok(labels) => known.extend(labels),
                // The owner is a person, or the token may not read organizations.
                Err(RequestError::Http(400..=499)) => {}
                Err(error) => return Err(error),
            }
        }
        let mut ids = vec![];
        for name in names {
            let id = match find(&known, name) {
                Some(id) => id,
                None => {
                    let label = json!({"name": name, "color": "#ededed"});
                    let path = format!("repos/{repo}/labels");
                    let label = self.write(Method::POST, &path, label).await?;
                    let id = label["id"].as_i64();
                    known.push(label);
                    id.ok_or(RequestError::InvalidResponse)?
                }
            };
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    /// Whether the issue already has the comment ending in `mark`, posted by
    /// an attempt whose answer was lost.
    pub async fn commented(
        &self,
        repo: &str,
        number: i64,
        mark: &str,
    ) -> Result<bool, RequestError> {
        let path = format!("repos/{repo}/issues/{number}/comments");
        // Longer than a comment waits to be sent, whatever the clocks say.
        let since = rfc3339(Utc::now() - chrono::Duration::days(2));
        let comments = self.api.get(&path, &[("since", &since)]).await?;
        let comments = comments.as_array().ok_or(RequestError::InvalidResponse)?;
        Ok(comments
            .iter()
            .any(|c| c["body"].as_str().is_some_and(|body| body.contains(mark))))
    }

    pub async fn write(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> Result<Value, RequestError> {
        self.api.write(method, path, body).await
    }
}

pub(super) fn rfc3339(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, true)
}
