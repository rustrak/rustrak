//! A plugin's outbound HTTP: `fetch.send` in `wit/plugin.wit`, to the hosts
//! its config allows (`capabilities.allowed_hosts`) and no other. A host is
//! checked before the first connection and again at every redirect, so an
//! allowed server cannot send the plugin anywhere else.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::manifest::{host_allowed, parse_hosts};
use super::runtime::{FetchSource, fetch};

/// What a plugin may read back: well inside its 32 MB of memory.
pub const MAX_RESPONSE: usize = 5 << 20;
/// Redirects followed, reqwest's default.
const MAX_REDIRECTS: usize = 10;

/// A redirect to a host the plugin does not allow, told apart from the
/// other errors reqwest reports.
#[derive(Debug)]
struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is not among the hosts this plugin allows", self.0)
    }
}

impl std::error::Error for Refused {}

/// The plugin's `fetch.send`: to `hosts`, and to those the admin writes in
/// its `host_settings`. Each request blocks its call's thread on the
/// caller's runtime, like the call's other host functions.
pub fn source(hosts: Vec<String>, host_settings: Vec<String>) -> FetchSource {
    // One client while the hosts stay the same: its connections are reused.
    let cached: Mutex<Option<(Vec<String>, reqwest::Client)>> = Mutex::new(None);
    Arc::new(move |request, timeout, settings| {
        let hosts = allowed(&hosts, &host_settings, settings);
        if hosts.is_empty() {
            return Err(fetch::FetchError::NotAllowed(
                "no hosts are set yet in this plugin's settings".into(),
            ));
        }
        let client = {
            let mut cached = cached.lock().expect("fetch client lock");
            match cached.as_ref() {
                Some((same, client)) if *same == hosts => client.clone(),
                _ => {
                    let client = client(hosts.clone())
                        .map_err(|e| fetch::FetchError::Connection(e.to_string()))?;
                    *cached = Some((hosts.clone(), client.clone()));
                    client
                }
            }
        };
        let request = build(&client, &hosts, request, timeout)?;
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| fetch::FetchError::Connection("no runtime to send it on".into()))?;
        runtime.block_on(send(&client, request))
    })
}

/// `hosts`, and those in the settings named, as they are now.
fn allowed(hosts: &[String], host_settings: &[String], settings: &str) -> Vec<String> {
    let values: serde_json::Value = serde_json::from_str(settings).unwrap_or_default();
    let mut all = hosts.to_vec();
    for key in host_settings {
        if let Some(value) = values.get(key).and_then(|v| v.as_str()) {
            all.extend(parse_hosts(value).unwrap_or_default());
        }
    }
    all
}

/// A client that follows a redirect only to one of `hosts`.
fn client(hosts: Vec<String>) -> reqwest::Result<reqwest::Client> {
    crate::services::egress::client_builder()
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            let host = attempt.url().host_str().unwrap_or_default().to_string();
            if !host_allowed(&hosts, &host) {
                attempt.error(Refused(host))
            } else if attempt.previous().len() > MAX_REDIRECTS {
                attempt.error("Too many redirects")
            } else {
                attempt.follow()
            }
        }))
        .build()
}

/// The plugin's request, checked: http(s), an allowed host, a real method
/// and real headers.
fn build(
    client: &reqwest::Client,
    hosts: &[String],
    request: fetch::OutgoingRequest,
    timeout: Duration,
) -> Result<reqwest::Request, fetch::FetchError> {
    let invalid = |why: String| fetch::FetchError::Invalid(why);
    let url =
        url::Url::parse(&request.url).map_err(|e| invalid(format!("{}: {e}", request.url)))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(invalid(format!("{}: only http and https", request.url)));
    }
    let host = url.host_str().unwrap_or_default();
    if !host_allowed(hosts, host) {
        return Err(fetch::FetchError::NotAllowed(
            Refused(host.into()).to_string(),
        ));
    }
    let method = reqwest::Method::from_bytes(request.method.as_bytes())
        .map_err(|_| invalid(format!("{} is not an HTTP method", request.method)))?;
    let mut headers = reqwest::header::HeaderMap::new();
    for (name, value) in request.headers {
        let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| invalid(format!("{name} is not a header name")))?;
        let value = reqwest::header::HeaderValue::from_str(&value)
            .map_err(|_| invalid(format!("the value of {name} is not a header value")))?;
        headers.append(name, value);
    }
    client
        .request(method, url)
        .headers(headers)
        .body(request.body)
        .timeout(timeout)
        .build()
        .map_err(|e| invalid(e.to_string()))
}

/// Sends `request` and reads its body, up to [`MAX_RESPONSE`].
async fn send(
    client: &reqwest::Client,
    request: reqwest::Request,
) -> Result<fetch::IncomingResponse, fetch::FetchError> {
    let mut response = client.execute(request).await.map_err(failure)?;
    if response
        .content_length()
        .is_some_and(|n| n > MAX_RESPONSE as u64)
    {
        return Err(fetch::FetchError::TooLarge);
    }
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter_map(|(k, v)| Some((k.to_string(), v.to_str().ok()?.to_string())))
        .collect();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failure)? {
        if body.len() + chunk.len() > MAX_RESPONSE {
            return Err(fetch::FetchError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(fetch::IncomingResponse {
        status,
        headers,
        body,
    })
}

/// What a reqwest error means to the plugin. The URL is left out: the
/// plugin knows what it asked for.
fn failure(e: reqwest::Error) -> fetch::FetchError {
    if e.is_timeout() {
        return fetch::FetchError::Timeout;
    }
    let mut source = std::error::Error::source(&e);
    while let Some(cause) = source {
        if let Some(refused) = cause.downcast_ref::<Refused>() {
            return fetch::FetchError::NotAllowed(refused.to_string());
        }
        source = cause.source();
    }
    fetch::FetchError::Connection(e.without_url().to_string())
}
