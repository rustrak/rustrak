//! GitLab REST v4. Only locally constructed paths carry the account token.
use super::{GitLabRepository, invalid};
use crate::error::{AppError, AppResult};
use crate::services::egress;
use reqwest::Method;
use serde_json::{Value, json};
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use url::Url;

static PRIVATE_URL: OnceLock<String> = OnceLock::new();

/// Operators can opt one exact HTTPS installation into private networking.
pub fn allow_private_url(url: &str) {
    let _ = PRIVATE_URL.set(url.trim_end_matches('/').to_owned());
}

fn unavailable() -> AppError {
    AppError::Internal("GitLab request failed".into())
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
    pub base: String,
    http: reqwest::Client,
}

impl Client {
    pub fn new(base: &str, token: &str) -> AppResult<Self> {
        let error =
            || invalid("Use an HTTPS GitLab base URL without credentials, query or fragment");
        let url = Url::parse(base.trim()).map_err(|_| error())?;
        let base = url.as_str().trim_end_matches('/').to_string();
        // Only the test build can address the fixture server over HTTP.
        let fixture = cfg!(feature = "test-seams")
            && url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.port().is_some();
        if (!fixture && url.scheme() != "https")
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path().contains('%')
            || url.path().contains("//")
        {
            return Err(error());
        }
        let private = fixture || PRIVATE_URL.get() == Some(&base);
        egress::check_url(&url, private).map_err(|_| invalid("GitLab destination not allowed"))?;
        let mut key = reqwest::header::HeaderValue::from_str(token)
            .map_err(|_| invalid("Invalid access token"))?;
        key.set_sensitive(true);
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("private-token", key);
        headers.insert(
            egress::OUTBOUND_HEADER,
            reqwest::header::HeaderValue::from_static("1"),
        );
        let http = egress::client_builder()
            .default_headers(headers)
            .timeout(Duration::from_secs(10))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(egress::Resolver(if private {
                || true
            } else {
                || false
            })))
            .build()
            .map_err(|_| unavailable())?;
        Ok(Self { base, http })
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> AppResult<Vec<u8>> {
        let mut url =
            Url::parse(&format!("{}/api/v4/{path}", self.base)).map_err(|_| unavailable())?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let mut req = self.http.request(method, url);
        if let Some(body) = body {
            req = req.json(body)
        }
        let mut response = req.send().await.map_err(|_| unavailable())?;
        match response.status().as_u16() {
            200..=299 => {}
            404 => return Err(AppError::NotFound("GitLab resource not found".into())),
            400..=499 => {
                return Err(invalid(
                    "GitLab rejected the request. Check permissions and input.",
                ));
            }
            _ => return Err(unavailable()),
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
            if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
                return Err(unavailable());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    pub async fn get(&self, path: &str, query: &[(&str, &str)]) -> AppResult<Value> {
        let bytes = self.request(Method::GET, path, query, None).await?;
        serde_json::from_slice(&bytes).map_err(|_| unavailable())
    }

    pub async fn pages(&self, path: &str, query: &[(&str, &str)]) -> AppResult<Vec<Value>> {
        let mut results = Vec::new();
        for page in 1..=100 {
            let number = page.to_string();
            let mut params = query.to_vec();
            params.extend([("per_page", "100"), ("page", number.as_str())]);
            let Value::Array(mut items) = self.get(path, &params).await? else {
                return Err(unavailable());
            };
            let done = items.len() < 100;
            results.append(&mut items);
            if done {
                return Ok(results);
            }
        }
        Err(invalid("Too many GitLab results"))
    }

    pub async fn write(&self, method: Method, path: &str, body: Value) -> AppResult<Value> {
        let bytes = self.request(method, path, &[], Some(&body)).await?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|_| unavailable())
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
            html_url: format!("{}/{path}", self.base),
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
        for path in ["CODEOWNERS", "docs%2FCODEOWNERS", ".gitlab%2FCODEOWNERS"] {
            match self
                .request(
                    Method::GET,
                    &format!("projects/{id}/repository/files/{path}/raw"),
                    &[("ref", branch)],
                    None,
                )
                .await
            {
                Err(AppError::NotFound(_)) => continue,
                r => {
                    return Ok(Some(
                        String::from_utf8(r?).map_err(|_| invalid("Invalid CODEOWNERS text"))?,
                    ));
                }
            }
        }
        Ok(None)
    }

    pub async fn note(&self, id: i64, iid: i64, body: &str) -> AppResult<()> {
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
pub(super) fn safe_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(|line| {
            if line.trim_start().starts_with('/') {
                line.replacen('/', "&#47;", 1)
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
            safe_text("one\r\n /close\r/assign @dev\nx/y"),
            "one\n &#47;close\n&#47;assign @dev\nx/y"
        );
    }
}
