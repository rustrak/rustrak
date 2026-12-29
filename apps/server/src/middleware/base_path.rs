//! Serving Rustrak under a sub-path, like `https://example.com/rustrak`.
//!
//! The path comes from `PUBLIC_URL` and `DASHBOARD_URL`, which already name
//! the addresses people and SDKs use, so there is nothing else to configure.
//! Requests reach the server in one of two forms, depending on the proxy: with
//! the prefix (`/rustrak/api/projects`) or without it (`/api/projects`). Both
//! are answered. The prefix is removed here, before anything else sees the
//! request, so no route knows about it.
//!
//! Responses need it back in one place: a `Location` that names a page of the
//! dashboard. Links in the dashboard itself are the shell's job (see
//! `routes::dashboard`).

use actix_web::Error;
use actix_web::body::MessageBody;
use actix_web::dev::{Service, ServiceRequest, ServiceResponse, Transform, forward_ready};
use actix_web::http::Uri;
use actix_web::http::header::{HeaderValue, LOCATION};
use actix_web::http::uri::PathAndQuery;
use std::future::{Future, Ready, ready};
use std::pin::Pin;
use std::sync::Arc;

use crate::config::Config;
use crate::routes::dashboard::API_PREFIXES;

/// The first segment of every address the dashboard has: its pages and the
/// directories of its build. `base-path.test.ts` in the dashboard's
/// architecture suite compares it with both.
const DASHBOARD_PATHS: [&str; 11] = [
    "/assets",
    "/icons",
    "/invite",
    "/issues",
    "/link-account",
    "/login",
    "/oauth",
    "/plugins",
    "/projects",
    "/screenshots",
    "/settings",
];

/// The path of `url`, without a trailing slash: `/rustrak` for
/// `https://example.com/rustrak`, `None` for a URL at the root.
///
/// `None` as well, with a warning, for a path the server cannot take off a
/// request: one of its own (`https://example.com/api` would make
/// `/api/projects` two things at once, and `/projects` the dashboard's
/// `/projects/1`), or one with characters that would need escaping in a URL
/// or in the shell's HTML.
pub fn base_path(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = rest[rest.find('/')?..].trim_end_matches('/');
    if path.is_empty() {
        return None;
    }
    let plain = path[1..].split('/').all(|segment| {
        !matches!(segment, "" | "." | "..")
            && segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
    });
    if !plain || is_route(path) {
        log::warn!(
            "{url}: {path} cannot be a base path, so requests that carry it are not answered. \
             Use another path, or have the proxy remove it"
        );
        return None;
    }
    Some(path.to_string())
}

/// Whether `path` is one Rustrak answers itself, or under one.
fn is_route(path: &str) -> bool {
    API_PREFIXES
        .iter()
        .chain(&DASHBOARD_PATHS)
        .any(|route| strip(path, route).is_some())
}

/// Whether one base path is the other plus a route. With `/team` and
/// `/team/api`, `/team/api/projects` is the API under the first and the page
/// `/projects` under the second, and no order of removing them is right.
pub fn conflict(a: &str, b: &str) -> bool {
    strip(a, b).or_else(|| strip(b, a)).is_some_and(is_route)
}

/// What follows `base` in `path`, if `path` is under it: `/a` for
/// `/rustrak/a`, `""` for `/rustrak`, `None` for `/rustrakx`.
fn strip<'a>(path: &'a str, base: &str) -> Option<&'a str> {
    path.strip_prefix(base)
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The base paths a server answers under, from its configuration.
#[derive(Debug, Clone, Default)]
pub struct BasePath {
    /// Every prefix to remove, longest first.
    prefixes: Arc<[String]>,
    /// The dashboard's own, which redirects to its pages and the session
    /// cookie carry.
    dashboard: Arc<str>,
}

impl BasePath {
    pub fn from_config(config: &Config) -> Self {
        let public = config.public_url.as_deref().and_then(base_path);
        let dashboard = config.public_dashboard_url().and_then(base_path);
        let mut prefixes: Vec<String> = public.into_iter().chain(dashboard.clone()).collect();
        prefixes.sort_by_key(|p| std::cmp::Reverse(p.len()));
        prefixes.dedup();
        Self {
            prefixes: prefixes.into(),
            dashboard: dashboard.unwrap_or_default().into(),
        }
    }

    /// `path` as the routes know it, or `None` when it carries no prefix.
    ///
    /// `/.well-known` documents are also looked up with the path *after* the
    /// document's name (RFC 8414 and RFC 9728): a client of
    /// `https://example.com/rustrak` asks for
    /// `/.well-known/oauth-authorization-server/rustrak`.
    fn route(&self, path: &str) -> Option<String> {
        self.prefixes.iter().find_map(|base| {
            if let Some(rest) = strip(path, base) {
                return Some(if rest.is_empty() { "/" } else { rest }.to_string());
            }
            let name = path.strip_prefix("/.well-known/")?;
            let (name, inserted) = name.split_at(name.find('/')?);
            strip(inserted, base).map(|rest| format!("/.well-known/{name}{rest}"))
        })
    }

    /// The `Path` of the session cookie: the dashboard's own, so that the
    /// browser does not send the session to the host's other applications,
    /// nor one Rustrak's to another.
    pub fn cookie_path(&self) -> String {
        if self.dashboard.is_empty() {
            "/".to_string()
        } else {
            self.dashboard.to_string()
        }
    }

    /// `location` under the dashboard's base path, if it is a path of ours.
    /// Handlers name routes, which never carry the base.
    fn redirect(&self, location: &str) -> Option<String> {
        let ours = location.starts_with('/') && !location.starts_with("//");
        (ours && !self.dashboard.is_empty()).then(|| format!("{}{location}", self.dashboard))
    }
}

impl<S, B> Transform<S, ServiceRequest> for BasePath
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: MessageBody + 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type InitError = ();
    type Transform = BasePathService<S>;
    type Future = Ready<Result<Self::Transform, Self::InitError>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ready(Ok(BasePathService {
            service,
            base: self.clone(),
        }))
    }
}

pub struct BasePathService<S> {
    service: S,
    base: BasePath,
}

impl<S, B> Service<ServiceRequest> for BasePathService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: MessageBody + 'static,
{
    type Response = ServiceResponse<B>;
    type Error = Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>>>>;

    forward_ready!(service);

    fn call(&self, mut req: ServiceRequest) -> Self::Future {
        if let Some(path) = self.base.route(req.path())
            && let Some(uri) = with_path(req.uri(), &path)
        {
            req.match_info_mut().get_mut().update(&uri);
            req.head_mut().uri = uri;
        }
        let base = self.base.clone();
        let response = self.service.call(req);
        Box::pin(async move {
            let mut response = response.await?;
            let headers = response.headers_mut();
            if let Some(location) = headers
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|location| base.redirect(location))
                .and_then(|location| HeaderValue::from_str(&location).ok())
            {
                headers.insert(LOCATION, location);
            }
            Ok(response)
        })
    }
}

/// `uri` with another path and the same query.
fn with_path(uri: &Uri, path: &str) -> Option<Uri> {
    let path_and_query = match uri.query() {
        Some(query) => format!("{path}?{query}"),
        None => path.to_string(),
    };
    let mut parts = uri.clone().into_parts();
    parts.path_and_query = Some(PathAndQuery::try_from(path_and_query).ok()?);
    Uri::from_parts(parts).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(public: &str, dashboard: Option<&str>) -> BasePath {
        let mut config = Config {
            public_url: Some(public.to_string()),
            ..Config::default()
        };
        config.dashboard.url = dashboard.map(str::to_string);
        BasePath::from_config(&config)
    }

    #[test]
    fn a_base_path_is_the_path_of_the_url() {
        assert_eq!(
            base_path("https://example.com/rustrak").as_deref(),
            Some("/rustrak")
        );
        assert_eq!(
            base_path("https://example.com/tools/rustrak/").as_deref(),
            Some("/tools/rustrak")
        );
        assert_eq!(base_path("https://example.com"), None);
        assert_eq!(base_path("https://example.com/"), None);
    }

    #[test]
    fn a_path_the_server_cannot_take_off_is_not_one() {
        for url in [
            "https://example.com/api",
            "https://example.com/auth/rustrak",
            "https://example.com/assets",
            "https://example.com/a//b",
            "https://example.com/../b",
            "https://example.com/a?b=c",
            "https://example.com/a\"><script>",
            // The dashboard's own: the router would read `/projects/1` as the
            // page `/1`, and a redirect to `/settings/...` as already prefixed.
            "https://example.com/projects",
            "https://example.com/settings/",
            "https://example.com/link-account",
        ] {
            assert_eq!(base_path(url), None, "{url}");
        }
        // Only a whole segment is one of the server's.
        assert_eq!(
            base_path("https://example.com/apis").as_deref(),
            Some("/apis")
        );
    }

    #[test]
    fn requests_lose_the_prefix_once() {
        let base = base("https://example.com/rustrak", None);
        for (path, routed) in [
            ("/rustrak", Some("/")),
            ("/rustrak/", Some("/")),
            ("/rustrak/api/1/envelope/", Some("/api/1/envelope/")),
            ("/rustrak/rustrak/x", Some("/rustrak/x")),
            ("/rustrakx/api", None),
            ("/api/projects", None),
            ("/", None),
        ] {
            assert_eq!(base.route(path).as_deref(), routed, "{path}");
        }
    }

    #[test]
    fn well_known_documents_are_found_with_the_path_after_their_name() {
        let base = base("https://example.com/rustrak", None);
        assert_eq!(
            base.route("/.well-known/oauth-authorization-server/rustrak")
                .as_deref(),
            Some("/.well-known/oauth-authorization-server")
        );
        assert_eq!(
            base.route("/.well-known/oauth-protected-resource/rustrak/mcp")
                .as_deref(),
            Some("/.well-known/oauth-protected-resource/mcp")
        );
        assert_eq!(
            base.route("/.well-known/oauth-protected-resource/mcp"),
            None
        );
    }

    #[test]
    fn both_addresses_are_answered_and_redirects_go_to_the_dashboard() {
        let base = base(
            "https://ingest.example.com/errors",
            Some("https://example.com/errors/ui"),
        );
        assert_eq!(base.route("/errors/ui/login").as_deref(), Some("/login"));
        assert_eq!(base.route("/errors/api/1").as_deref(), Some("/api/1"));
        assert_eq!(
            base.redirect("/login?error=sso").as_deref(),
            Some("/errors/ui/login?error=sso")
        );
        assert_eq!(base.redirect("https://id.example.com/authorize"), None);
        assert_eq!(base.redirect("//other.example.com"), None);
        assert_eq!(base.cookie_path(), "/errors/ui");
    }

    #[test]
    fn a_server_at_the_root_changes_nothing() {
        let base = base("https://example.com", None);
        assert_eq!(base.route("/projects"), None);
        assert_eq!(base.redirect("/login"), None);
        assert_eq!(base.cookie_path(), "/");
    }
}
