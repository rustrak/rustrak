//! GitLab REST v4. Only locally constructed paths carry the account token.
use super::{GitLabRepository, invalid};
use crate::error::{AppError, AppResult};
pub(super) use crate::services::repository::http::RequestError;
use crate::services::repository::http::{Api, Provider};
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::OnceLock;

static PRIVATE_URL: OnceLock<String> = OnceLock::new();

const GITLAB: Provider = Provider {
    name: "GitLab",
    prefix: "api/v4",
    auth_header: "private-token",
    private_url: &PRIVATE_URL,
    private_http: false,
};

/// Operators can opt one exact HTTPS installation into private networking.
pub fn allow_private_url(url: &str) {
    let _ = PRIVATE_URL.set(url.trim_end_matches('/').to_owned());
}

pub(super) fn valid_path(path: &str) -> bool {
    path.contains('/')
        && path.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-._".contains(c))
        })
}

pub(super) struct Client {
    api: Api,
}

impl Client {
    pub fn new(base: &str, token: &str) -> AppResult<Self> {
        Ok(Self {
            api: Api::new(&GITLAB, base, token)?,
        })
    }

    pub fn base(&self) -> &str {
        &self.api.base
    }

    pub async fn get(&self, path: &str, query: &[(&str, &str)]) -> AppResult<Value> {
        Ok(self.api.get(path, query).await?)
    }

    pub async fn pages(&self, path: &str, query: &[(&str, &str)]) -> AppResult<Vec<Value>> {
        let mut results = Vec::new();
        for page in 1..=100 {
            let number = page.to_string();
            let mut params = query.to_vec();
            params.extend([("per_page", "100"), ("page", number.as_str())]);
            let Value::Array(mut items) = self.get(path, &params).await? else {
                return Err(RequestError::InvalidResponse.into());
            };
            let done = items.len() < 100;
            results.append(&mut items);
            if done {
                return Ok(results);
            }
        }
        Err(invalid("Too many GitLab results"))
    }

    pub async fn write(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> Result<Value, RequestError> {
        self.api.write(method, path, body).await
    }

    pub async fn member(&self, id: i64, user: i64, level: i64) -> AppResult<Option<String>> {
        let m = match self
            .get(&format!("projects/{id}/members/all/{user}"), &[])
            .await
        {
            Err(AppError::NotFound(_)) => return Ok(None),
            r => r?,
        };
        Ok((m["id"] == user
            && m["state"] == "active"
            && m["access_level"].as_i64().unwrap_or_default() >= level)
            .then(|| m["username"].as_str().map(String::from))
            .flatten())
    }

    pub async fn project(&self, id: i64, bot: i64) -> AppResult<GitLabRepository> {
        let r = self.get(&format!("projects/{id}"), &[]).await?;
        let path = r["path_with_namespace"].as_str().unwrap_or("");
        let branch = r["default_branch"].as_str().unwrap_or("");
        if r["id"] != id
            || !valid_path(path)
            || branch.is_empty()
            || r["archived"] == true
            || r["issues_enabled"] == false
            || r["issues_access_level"] == "disabled"
            || self.member(id, bot, 30).await?.is_none()
        {
            return Err(invalid(
                "GitLab requires an active project with issues and Developer access",
            ));
        }
        Ok(GitLabRepository {
            gitlab_project_id: id,
            full_name: path.into(),
            html_url: format!("{}/{path}", self.base()),
            default_branch: branch.into(),
            private: r["visibility"] != "public",
        })
    }

    pub async fn members(&self, id: i64) -> AppResult<Vec<(String, i64)>> {
        let users = self
            .pages(&format!("projects/{id}/members/all"), &[])
            .await?;
        Ok(users
            .into_iter()
            .filter(|m| m["state"] == "active")
            .filter_map(|m| Some((m["username"].as_str()?.to_string(), m["id"].as_i64()?)))
            .collect())
    }

    pub async fn codeowners(&self, id: i64, branch: &str) -> AppResult<Option<String>> {
        self.api
            .first_file(
                ["CODEOWNERS", "docs%2FCODEOWNERS", ".gitlab%2FCODEOWNERS"]
                    .map(|path| format!("projects/{id}/repository/files/{path}/raw")),
                branch,
            )
            .await
    }

    pub async fn note(&self, id: i64, iid: i64, body: &str) -> Result<(), RequestError> {
        self.write(
            Method::POST,
            &format!("projects/{id}/issues/{iid}/notes"),
            json!({"body":safe_text(body)}),
        )
        .await?;
        Ok(())
    }
}

/// GitLab processes line-leading slash commands in descriptions and notes
/// with the account's privileges, even if a stack trace supplied the text.
/// Only at the very start of a line, so a space before it is enough, and
/// unlike an HTML entity it reads the same inside a code block.
pub(super) fn safe_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(|line| {
            if line.starts_with('/') {
                format!(" {line}")
            } else {
                line.into()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn origins_and_commands() {
        for origin in [
            "http://gitlab.example.com",
            "https://127.0.0.1",
            "https://[::1]",
            "https://169.254.169.254",
            "https://x@example.com",
            "https://example.com?token=x",
            "https://example.com/#fragment",
        ] {
            assert!(Client::new(origin, "fixture").is_err());
        }
        assert_eq!(
            safe_text("one\r\n/close\r/assign @dev\n    // why\nx/y"),
            "one\n /close\n /assign @dev\n    // why\nx/y"
        );
    }
}
