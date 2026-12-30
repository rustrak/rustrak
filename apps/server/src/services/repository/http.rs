//! REST calls to a Git host whose address an administrator typed. Only
//! locally constructed paths carry the account token.
use crate::error::{AppError, AppResult};
use crate::services::egress;
use reqwest::{
    Method,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde_json::Value;
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use url::Url;

fn unavailable() -> AppError {
    AppError::Internal("Git host request failed".into())
}

/// Closed set of safe diagnostics for background writes. Never retain a
/// request URL, raw transport error, response body or server-provided reason.
#[derive(Debug, thiserror::Error)]
pub(in crate::services) enum RequestError {
    #[error("HTTP {0}")]
    Http(u16),
    #[error("request timed out")]
    Timeout,
    #[error("connection failed")]
    Connect,
    #[error("request failed")]
    Transport,
    #[error("invalid API response")]
    InvalidResponse,
    #[error("response too large")]
    TooLarge,
}

impl From<reqwest::Error> for RequestError {
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else if error.is_connect() {
            Self::Connect
        } else {
            Self::Transport
        }
    }
}

impl From<RequestError> for AppError {
    fn from(error: RequestError) -> Self {
        match error {
            RequestError::Http(404) => AppError::NotFound("Git host resource not found".into()),
            RequestError::Http(400..=499) => AppError::Validation(
                "The Git host rejected the request. Check permissions and input.".into(),
            ),
            _ => unavailable(),
        }
    }
}

/// What the providers' APIs do not share.
pub(in crate::services) struct Provider {
    pub name: &'static str,
    /// Between the base URL and an endpoint's path.
    pub prefix: &'static str,
    pub auth_header: &'static str,
    /// The one installation the operator opted into private networking.
    pub private_url: &'static OnceLock<String>,
    /// Whether that installation may be plain HTTP.
    pub private_http: bool,
}

pub(in crate::services) struct Api {
    pub base: String,
    prefix: &'static str,
    http: reqwest::Client,
}

impl Api {
    pub fn new(provider: &Provider, base: &str, credential: &str) -> AppResult<Self> {
        let name = provider.name;
        let error = || {
            AppError::Validation(format!(
                "Use an HTTPS {name} base URL without credentials, query or fragment"
            ))
        };
        let url = Url::parse(base.trim()).map_err(|_| error())?;
        let base = url.as_str().trim_end_matches('/').to_string();
        // Only the test build can address the fixture server over HTTP.
        let fixture = cfg!(feature = "test-seams")
            && url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.port().is_some();
        let private = fixture || provider.private_url.get() == Some(&base);
        let http = url.scheme() == "http" && (fixture || private && provider.private_http);
        if (!http && url.scheme() != "https")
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
        egress::check_url(&url, private)
            .map_err(|_| AppError::Validation(format!("{name} destination not allowed")))?;
        let mut key = HeaderValue::from_str(credential)
            .map_err(|_| AppError::Validation("Invalid access token".into()))?;
        key.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(HeaderName::from_static(provider.auth_header), key);
        headers.insert(egress::OUTBOUND_HEADER, HeaderValue::from_static("1"));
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
        Ok(Self {
            base,
            prefix: provider.prefix,
            http,
        })
    }

    pub async fn request(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Vec<u8>, RequestError> {
        let mut url = Url::parse(&format!("{}/{}/{path}", self.base, self.prefix))
            .map_err(|_| RequestError::Transport)?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let mut req = self.http.request(method, url);
        if let Some(body) = body {
            req = req.json(body)
        }
        let mut response = req.send().await?;
        if !response.status().is_success() {
            return Err(RequestError::Http(response.status().as_u16()));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
                return Err(RequestError::TooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    pub async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, RequestError> {
        let bytes = self.request(Method::GET, path, query, None).await?;
        serde_json::from_slice(&bytes).map_err(|_| RequestError::InvalidResponse)
    }

    pub async fn write(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> Result<Value, RequestError> {
        let bytes = self.request(method, path, &[], Some(&body)).await?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|_| RequestError::InvalidResponse)
    }

    /// The first file of `paths` that exists, as text.
    pub async fn first_file(
        &self,
        paths: impl IntoIterator<Item = String>,
        branch: &str,
    ) -> AppResult<Option<String>> {
        for path in paths {
            match self
                .request(Method::GET, &path, &[("ref", branch)], None)
                .await
            {
                Err(RequestError::Http(404)) => continue,
                file => {
                    return String::from_utf8(file?)
                        .map(Some)
                        .map_err(|_| AppError::Validation("Invalid CODEOWNERS text".into()));
                }
            }
        }
        Ok(None)
    }
}
