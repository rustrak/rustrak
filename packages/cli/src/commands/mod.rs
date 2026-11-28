//! Everything a command needs that is not its own flags: the resolved client,
//! the project it acts on, and the output format.
//!
//! A command returns [`Result<()>`]; the dispatcher builds this once, so no
//! handler reads the environment or parses a project reference twice.

pub mod alert;
pub mod auth;
pub mod config;
pub mod dispatch;
pub mod event;
pub mod issue;
pub mod log;
pub mod monitor;
pub mod perf;
pub mod project;
pub mod release;
pub mod send;
pub mod team;
pub mod token;
pub mod trace;

use crate::api::{self, Project};
use crate::cli::GlobalArgs;
use crate::client::Client;
// `config` names two modules here: this module's own `config` command and the
// crate's `config` file reader. The file reader is what a context needs.
use crate::config as app_config;
use crate::error::{Error, Result};
use crate::output::Output;

pub struct Context {
    pub client: Client,
    pub output: Output,
    pub url: String,
    /// The profile that supplied the URL and token, if one did.
    pub profile: Option<String>,
    /// The project id or slug named by `--project`, if any.
    pub project_hint: Option<String>,
    pub json: bool,
}

impl Context {
    /// Local commands need output settings, but no configured API target.
    /// The targetless client is never used by these handlers.
    pub fn build_local(global: &GlobalArgs) -> Result<Self> {
        Ok(Self {
            client: Client::new(String::new(), None)?,
            output: Output::resolve(global.json, global.table),
            url: String::new(),
            profile: global.profile.clone(),
            project_hint: global.project.clone(),
            json: global.json,
        })
    }

    pub fn require_client(&self) -> Result<&Client> {
        if self.url.is_empty() {
            return Err(Error::Config(
                "no instance configured; run `rustrak auth login --url <instance>` or set RUSTRAK_URL"
                    .to_string(),
            ));
        }
        Ok(&self.client)
    }

    pub fn build(global: &GlobalArgs) -> Result<Self> {
        let resolved = app_config::resolve(
            global.profile.as_deref(),
            global.url.as_deref(),
            global.token.as_deref(),
        )?;

        let client = Client::new(resolved.url.clone(), resolved.token.clone())?;

        Ok(Self {
            client,
            output: Output::resolve(global.json, global.table),
            url: resolved.url,
            profile: resolved.profile,
            project_hint: global.project.clone(),
            json: global.json,
        })
    }

    /// A client with no credential, for login and health.
    pub fn anonymous(&self) -> Result<Client> {
        self.require_client()?;
        Ok(Client::new(self.url.clone(), None)?.anonymous())
    }

    /// Fails with a pointer to `auth login` when no token is stored, so a
    /// first-time user is told what to run rather than shown a 401.
    pub fn require_auth(&self) -> Result<()> {
        if self.require_client()?.has_token() {
            Ok(())
        } else {
            Err(Error::Unauthenticated(format!(
                "not signed in to {}; run `rustrak auth login --url {}`",
                self.url, self.url
            )))
        }
    }

    /// The project id a command acts on: `--project`, the argument, or the
    /// project `project use` stored.
    pub async fn project_id(&self, explicit: Option<&str>) -> Result<i32> {
        let reference = explicit
            .map(str::to_string)
            .or_else(|| self.project_hint.clone())
            .or_else(stored_project)
            .ok_or_else(|| {
                Error::Invalid(
                    "no project given; pass one or set a default with `rustrak project use <id|slug>`"
                        .to_string(),
                )
            })?;

        if let Ok(id) = reference.parse::<i32>() {
            return Ok(id);
        }

        // Collect every search page before selecting: a later slug must beat
        // an earlier name, and duplicate names must never select arbitrarily.
        let mut items = Vec::new();
        const MAX_PAGES: i64 = 50;
        for number in 1..=MAX_PAGES {
            let page: api::Page<Project> = self
                .require_client()?
                .get(
                    api::paths::projects(),
                    &[
                        ("query", reference.clone()),
                        ("page", number.to_string()),
                        ("per_page", "100".to_string()),
                    ],
                )
                .await?;
            let exhausted = page.items.is_empty()
                || (page.total_pages > 0 && number >= page.total_pages)
                || (page.total_pages == 0 && page.items.len() < 100);
            items.extend(page.items);
            if exhausted {
                return pick_project(&items, &reference);
            }
        }
        Err(Error::Invalid(format!(
            "project search for {reference:?} exceeded {MAX_PAGES} pages; use a numeric project id"
        )))
    }

    /// The project resolved to its full record, for a command that prints it.
    pub async fn project(&self, explicit: Option<&str>) -> Result<Project> {
        let id = self.project_id(explicit).await?;
        self.client.get(&api::paths::project(id), &[]).await
    }
}

/// The project id `project use` wrote. Kept out of the config file's profile
/// so switching projects does not rewrite the token file.
fn stored_project() -> Option<String> {
    std::env::var("RUSTRAK_PROJECT")
        .ok()
        .filter(|p| !p.is_empty())
}

/// Prefer slugs across the entire result set before considering display names.
fn pick_project(items: &[Project], reference: &str) -> Result<i32> {
    for (field, matches) in [
        (
            "slug",
            items
                .iter()
                .filter(|p| p.slug.eq_ignore_ascii_case(reference))
                .collect::<Vec<_>>(),
        ),
        (
            "name",
            items
                .iter()
                .filter(|p| p.name.eq_ignore_ascii_case(reference))
                .collect::<Vec<_>>(),
        ),
    ] {
        match matches.as_slice() {
            [] => continue,
            [project] => return Ok(project.id),
            _ => {
                let candidates = matches
                    .iter()
                    .map(|p| format!("{} ({}, id {})", p.name, p.slug, p.id))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(Error::Invalid(format!(
                    "ambiguous project {field} {reference:?}: {candidates}; use a numeric project id"
                )));
            }
        }
    }
    Err(Error::Invalid(format!("no project matches {reference:?}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: i32, slug: &str, name: &str) -> Project {
        serde_json::from_value(serde_json::json!({"id": id, "slug": slug, "name": name})).unwrap()
    }

    #[test]
    fn local_context_needs_no_instance() {
        use clap::Parser;
        let cli = crate::cli::Cli::parse_from(["rustrak", "--json", "config", "path"]);
        let ctx = Context::build_local(&cli.global).unwrap();
        assert!(ctx.output.is_json());
        assert!(ctx.url.is_empty());
        assert!(ctx
            .require_client()
            .err()
            .unwrap()
            .to_string()
            .contains("no instance configured"));
    }

    #[tokio::test]
    async fn project_lookup_checks_later_pages_before_selecting_a_name() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        for (page, id, slug, name) in [(1, 1, "other", "target"), (2, 2, "target", "Other")] {
            Mock::given(method("GET"))
                .and(path("/api/projects"))
                .and(query_param("query", "target"))
                .and(query_param("per_page", "100"))
                .and(query_param("page", page.to_string()))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "items": [{"id": id, "slug": slug, "name": name}],
                    "page": page, "total_pages": 2, "total_count": 2
                })))
                .expect(1)
                .mount(&server)
                .await;
        }
        use clap::Parser;
        let cli = crate::cli::Cli::parse_from(["rustrak", "config", "path"]);
        let mut ctx = Context::build_local(&cli.global).unwrap();
        ctx.url = server.uri();
        ctx.client = Client::new(ctx.url.clone(), None).unwrap();
        assert_eq!(ctx.project_id(Some("target")).await.unwrap(), 2);
        // Numeric references need no API request.
        assert_eq!(ctx.project_id(Some("77")).await.unwrap(), 77);
    }

    #[test]
    fn slug_wins_over_a_name_collision() {
        let items = [project(1, "other", "target"), project(2, "target", "Other")];
        assert_eq!(pick_project(&items, "target").unwrap(), 2);
    }

    #[test]
    fn ambiguous_names_list_candidates() {
        let items = [project(1, "one", "Same"), project(2, "two", "Same")];
        let error = pick_project(&items, "Same").unwrap_err().to_string();
        assert!(error.contains("ambiguous project name"));
        assert!(error.contains("one, id 1"));
        assert!(error.contains("two, id 2"));
    }

    #[test]
    fn matching_is_case_insensitive() {
        let items = [project(1, "my-slug", "My Name")];
        assert_eq!(pick_project(&items, "MY-SLUG").unwrap(), 1);
        assert_eq!(pick_project(&items, "my name").unwrap(), 1);
    }

    #[test]
    fn missing_project_is_an_error() {
        assert!(pick_project(&[], "missing")
            .unwrap_err()
            .to_string()
            .contains("no project matches"));
    }

    #[test]
    fn ambiguous_slugs_are_rejected_before_names() {
        let items = [project(1, "same", "One"), project(2, "SAME", "Two")];
        assert!(pick_project(&items, "same")
            .unwrap_err()
            .to_string()
            .contains("ambiguous project slug"));
    }
}
