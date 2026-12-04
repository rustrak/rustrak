//! Outbound HTTP: `ctx.fetch(method, url)`, to the hosts `rustrak.config.ts`
//! allows in `network.allowedHosts`.

use std::time::Duration;

use crate::__private::bindings::rustrak::plugin::fetch as host;

/// A request being built: `ctx.fetch("GET", url).header(..).send()`.
#[must_use = "a request does nothing until it is sent"]
pub struct Fetch {
    request: host::OutgoingRequest,
    /// A body that could not be built: `send` returns it, sending nothing.
    failed: Option<String>,
}

impl Fetch {
    pub(crate) fn new(method: &str, url: &str) -> Self {
        Self {
            request: host::OutgoingRequest {
                method: method.to_string(),
                url: url.to_string(),
                headers: Vec::new(),
                body: Vec::new(),
                timeout_ms: None,
            },
            failed: None,
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.request.headers.push((name.into(), value.into()));
        self
    }

    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.request.body = body.into();
        self
    }

    /// `value` as the JSON body, with its content type. If `value` does not
    /// serialize, `send` returns why and sends nothing.
    pub fn json<T: serde::Serialize>(mut self, value: &T) -> Self {
        match serde_json::to_vec(value) {
            Ok(body) => self.header("content-type", "application/json").body(body),
            Err(e) => {
                self.failed = Some(format!("the JSON body: {e}"));
                self
            }
        }
    }

    /// Gives up after `timeout`. Without one, or past it, the request ends
    /// with the call it is made in.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.request.timeout_ms = Some(timeout.as_millis().min(u32::MAX as u128) as u32);
        self
    }

    /// Sends it and reads the whole response. Any status is a response:
    /// a 500 is `Ok`, with `status` 500.
    pub fn send(self) -> Result<Response, FetchError> {
        if let Some(why) = self.failed {
            return Err(FetchError(host::FetchError::Invalid(why)));
        }
        host::send(&self.request)
            .map(|r| Response {
                status: r.status,
                headers: r.headers,
                body: r.body,
            })
            .map_err(FetchError)
    }
}

/// What came back.
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    /// The first header named `name`, in any case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// The body as text, invalid UTF-8 replaced.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T, crate::Error> {
        serde_json::from_slice(&self.body).map_err(|e| {
            crate::Error::Internal(format!("the response is not the JSON expected: {e}"))
        })
    }
}

/// Why a request got no response.
#[derive(Debug)]
pub struct FetchError(host::FetchError);

impl FetchError {
    /// It ran out of time.
    pub fn is_timeout(&self) -> bool {
        matches!(self.0, host::FetchError::Timeout)
    }

    /// No connection, or it broke: DNS, TLS, a reset.
    pub fn is_connection(&self) -> bool {
        matches!(self.0, host::FetchError::Connection(_))
    }
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            host::FetchError::NotAllowed(why)
            | host::FetchError::Invalid(why)
            | host::FetchError::Connection(why) => f.write_str(why),
            host::FetchError::Timeout => f.write_str("the request timed out"),
            host::FetchError::TooLarge => f.write_str("the response is over 5 MB"),
        }
    }
}

impl std::error::Error for FetchError {}

/// `?` in a route or a job: a 500, its reason logged.
impl From<FetchError> for crate::Error {
    fn from(e: FetchError) -> Self {
        crate::Error::Internal(e.to_string())
    }
}
