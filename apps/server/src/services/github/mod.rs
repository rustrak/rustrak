//! GitHub integration: storage, the pure rules (code mappings, CODEOWNERS,
//! "Fixes" references), and the two-way sync between linked issues.

pub mod client;
pub mod sync;
pub mod webhook;

use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use uuid::Uuid;

use crate::db::DbPool;
use crate::error::{AppError, AppResult};
use crate::models::github::{
    CodeMapping, GitHubApp, GitHubInstallation, IssueLink, IssueTemplate, ProjectRepository,
    ProjectRepositoryRow, RepoCommit,
};

pub use client::GitHubClient;
// Keep the existing public paths for the shared repository rules.
pub use crate::services::repository::{
    MAX_BODY_CHARS, codeowners_for, codeowners_matches, event_text, fixes_references, issue_body,
    parse_codeowners, repo_path, same_file,
};

/// Where CODEOWNERS may live, in the order GitHub itself looks.
pub const CODEOWNERS_PATHS: [&str; 3] = [".github/CODEOWNERS", "CODEOWNERS", "docs/CODEOWNERS"];

pub struct GitHubService;

impl GitHubService {
    // ---------------------------------------------------------------- the app

    pub async fn app(pool: &DbPool) -> AppResult<Option<GitHubApp>> {
        Ok(sqlx::query_as::<_, GitHubApp>(
            r#"SELECT app_id, slug, client_id, client_secret, webhook_secret, private_key,
                      html_url, owner_login, web_url, api_url, last_webhook_at, created_at
               FROM github_app WHERE id = 1"#,
        )
        .fetch_optional(pool)
        .await?)
    }

    /// The app, or the error every GitHub action answers without one.
    pub async fn require_app(pool: &DbPool) -> AppResult<GitHubApp> {
        Self::app(pool).await?.ok_or_else(|| {
            AppError::Validation("GitHub is not connected to this Rustrak instance".into())
        })
    }

    /// Stores the app GitHub created from the manifest, replacing any other.
    pub async fn save_app(pool: &DbPool, app: &GitHubApp) -> AppResult<()> {
        let mut tx = pool.begin().await?;
        sqlx::query("DELETE FROM github_installations")
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM github_app")
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            r#"INSERT INTO github_app (id, app_id, slug, client_id, client_secret, webhook_secret,
                                       private_key, html_url, owner_login, web_url, api_url, created_at)
               VALUES (1, $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)"#,
        )
        .bind(app.app_id)
        .bind(&app.slug)
        .bind(&app.client_id)
        .bind(&app.client_secret)
        .bind(&app.webhook_secret)
        .bind(&app.private_key)
        .bind(&app.html_url)
        .bind(&app.owner_login)
        .bind(&app.web_url)
        .bind(&app.api_url)
        .bind(Utc::now())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        client::clear_token_cache();
        Ok(())
    }

    /// Forgets the app. Installations and the project repositories that hang
    /// off them go with it; links on issues stay, they are history.
    pub async fn delete_app(pool: &DbPool) -> AppResult<()> {
        let mut tx = pool.begin().await?;
        sqlx::query("DELETE FROM project_repositories")
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM github_installations")
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM github_app")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        client::clear_token_cache();
        Ok(())
    }

    /// The instance's issue template; the empty one without an app.
    pub async fn issue_template(pool: &DbPool) -> AppResult<IssueTemplate> {
        let stored: Option<String> =
            sqlx::query_scalar("SELECT issue_template FROM github_app WHERE id = 1")
                .fetch_optional(pool)
                .await?;
        Ok(stored
            .as_deref()
            .map(IssueTemplate::parse)
            .unwrap_or_default())
    }

    pub async fn set_issue_template(pool: &DbPool, template: &IssueTemplate) -> AppResult<()> {
        sqlx::query("UPDATE github_app SET issue_template = $1 WHERE id = 1")
            .bind(serde_json::to_string(template).map_err(|e| AppError::Internal(e.to_string()))?)
            .execute(pool)
            .await?;
        Ok(())
    }

    /// The project's template on top of the instance's.
    pub async fn effective_issue_template(
        pool: &DbPool,
        project_id: i32,
    ) -> AppResult<IssueTemplate> {
        let project = Self::project_repository_row(pool, project_id)
            .await?
            .map(|row| IssueTemplate::parse(&row.issue_template))
            .unwrap_or_default();
        Ok(Self::issue_template(pool).await?.with(&project))
    }

    pub async fn touch_webhook(pool: &DbPool) -> AppResult<()> {
        sqlx::query("UPDATE github_app SET last_webhook_at = $1 WHERE id = 1")
            .bind(Utc::now())
            .execute(pool)
            .await?;
        Ok(())
    }

    // -------------------------------------------------------- installations

    /// Every repository the app's installations reach. One installation
    /// GitHub no longer has (its `deleted` webhook lost) must not hide every
    /// other installation's repositories.
    pub async fn repositories(
        pool: &DbPool,
    ) -> AppResult<Vec<crate::models::github::GitHubRepository>> {
        let app = Self::require_app(pool).await?;
        let client = GitHubClient::new(&app);
        let mut repositories = Vec::new();
        for installation in Self::installations(pool).await? {
            if installation.suspended {
                continue;
            }
            match client.repositories(installation.id).await {
                Ok(found) => repositories.extend(found),
                Err(e) => log::warn!("Skipping GitHub installation {}: {e}", installation.id),
            }
        }
        Ok(repositories)
    }

    /// The installation a project already points `repo` at, if any.
    pub async fn installation_of_project_repo(pool: &DbPool, repo: &str) -> AppResult<Option<i64>> {
        Ok(sqlx::query_scalar(
            "SELECT installation_id FROM project_repositories WHERE LOWER(repo_full_name) = LOWER($1) LIMIT 1",
        )
        .bind(repo)
        .fetch_optional(pool)
        .await?)
    }

    pub async fn installations(pool: &DbPool) -> AppResult<Vec<GitHubInstallation>> {
        Ok(sqlx::query_as::<_, GitHubInstallation>(
            "SELECT id, account_login, account_type, suspended, created_at
             FROM github_installations ORDER BY account_login",
        )
        .fetch_all(pool)
        .await?)
    }

    pub async fn upsert_installation(
        pool: &DbPool,
        id: i64,
        account_login: &str,
        account_type: &str,
    ) -> AppResult<()> {
        sqlx::query(
            r#"INSERT INTO github_installations (id, account_login, account_type, created_at)
               VALUES ($1, $2, $3, $4)
               ON CONFLICT (id) DO UPDATE SET account_login = EXCLUDED.account_login,
                                              account_type = EXCLUDED.account_type,
                                              suspended = FALSE"#,
        )
        .bind(id)
        .bind(account_login)
        .bind(account_type)
        .bind(Utc::now())
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn set_installation_suspended(
        pool: &DbPool,
        id: i64,
        suspended: bool,
    ) -> AppResult<()> {
        sqlx::query("UPDATE github_installations SET suspended = $2 WHERE id = $1")
            .bind(id)
            .bind(suspended)
            .execute(pool)
            .await?;
        Ok(())
    }

    pub async fn delete_installation(pool: &DbPool, id: i64) -> AppResult<()> {
        sqlx::query("DELETE FROM project_repositories WHERE installation_id = $1")
            .bind(id)
            .execute(pool)
            .await?;
        sqlx::query("DELETE FROM github_installations WHERE id = $1")
            .bind(id)
            .execute(pool)
            .await?;
        Ok(())
    }

    // ------------------------------------------------- project repositories

    pub async fn project_repository_row(
        pool: &DbPool,
        project_id: i32,
    ) -> AppResult<Option<ProjectRepositoryRow>> {
        Ok(sqlx::query_as::<_, ProjectRepositoryRow>(
            r#"SELECT project_id, installation_id, repo_full_name, default_branch, code_mappings,
                      auto_create_issues, auto_create_conditions, codeowners, codeowners_synced_at,
                      issue_template
               FROM project_repositories WHERE project_id = $1"#,
        )
        .bind(project_id)
        .fetch_optional(pool)
        .await?)
    }

    pub async fn project_repository(
        pool: &DbPool,
        project_id: i32,
    ) -> AppResult<Option<ProjectRepository>> {
        let Some(row) = Self::project_repository_row(pool, project_id).await? else {
            return Ok(None);
        };
        let web_url = Self::app(pool)
            .await?
            .map(|app| app.web_url)
            .unwrap_or_else(|| "https://github.com".into());
        Ok(Some(ProjectRepository {
            project_id: row.project_id,
            installation_id: row.installation_id,
            html_url: format!("{web_url}/{}", row.repo_full_name),
            code_mappings: serde_json::from_str(&row.code_mappings).unwrap_or_default(),
            codeowners_rules: row.codeowners.as_deref().map(|c| parse_codeowners(c).len()),
            repo_full_name: row.repo_full_name,
            default_branch: row.default_branch,
            auto_create_issues: row.auto_create_issues,
            auto_create_conditions: serde_json::from_str(&row.auto_create_conditions)
                .unwrap_or_else(|_| serde_json::json!({})),
            codeowners_synced_at: row.codeowners_synced_at,
            issue_template: IssueTemplate::parse(&row.issue_template),
        }))
    }

    /// Points a project at a repository. Changing the repository clears the
    /// CODEOWNERS copy, which belonged to the old one.
    #[allow(clippy::too_many_arguments)]
    pub async fn save_project_repository(
        pool: &DbPool,
        project_id: i32,
        installation_id: i64,
        repo_full_name: &str,
        default_branch: &str,
        code_mappings: &[CodeMapping],
        auto_create_issues: bool,
        auto_create_conditions: &serde_json::Value,
    ) -> AppResult<()> {
        let mappings =
            serde_json::to_string(code_mappings).map_err(|e| AppError::Internal(e.to_string()))?;
        sqlx::query(
            r#"INSERT INTO project_repositories
                   (project_id, installation_id, repo_full_name, default_branch, code_mappings,
                    auto_create_issues, auto_create_conditions, created_at)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
               ON CONFLICT (project_id) DO UPDATE SET
                   installation_id = EXCLUDED.installation_id,
                   default_branch = EXCLUDED.default_branch,
                   code_mappings = EXCLUDED.code_mappings,
                   auto_create_issues = EXCLUDED.auto_create_issues,
                   auto_create_conditions = EXCLUDED.auto_create_conditions,
                   codeowners = CASE WHEN LOWER(project_repositories.repo_full_name) = LOWER(EXCLUDED.repo_full_name)
                                     THEN project_repositories.codeowners END,
                   codeowners_synced_at = CASE WHEN LOWER(project_repositories.repo_full_name) = LOWER(EXCLUDED.repo_full_name)
                                     THEN project_repositories.codeowners_synced_at END,
                   repo_full_name = EXCLUDED.repo_full_name"#,
        )
        .bind(project_id)
        .bind(installation_id)
        .bind(repo_full_name)
        .bind(default_branch)
        .bind(mappings)
        .bind(auto_create_issues)
        .bind(auto_create_conditions.to_string())
        .bind(Utc::now())
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn set_project_issue_template(
        pool: &DbPool,
        project_id: i32,
        template: &IssueTemplate,
    ) -> AppResult<()> {
        sqlx::query("UPDATE project_repositories SET issue_template = $1 WHERE project_id = $2")
            .bind(serde_json::to_string(template).map_err(|e| AppError::Internal(e.to_string()))?)
            .bind(project_id)
            .execute(pool)
            .await?;
        Ok(())
    }

    pub async fn delete_project_repository(pool: &DbPool, project_id: i32) -> AppResult<()> {
        sqlx::query("DELETE FROM project_repositories WHERE project_id = $1")
            .bind(project_id)
            .execute(pool)
            .await?;
        Ok(())
    }

    /// Stores `repo_full_name`'s CODEOWNERS, unless the project moved to
    /// another repository while GitHub was being asked.
    pub async fn save_codeowners(
        pool: &DbPool,
        project_id: i32,
        repo_full_name: &str,
        content: Option<&str>,
    ) -> AppResult<()> {
        sqlx::query(
            "UPDATE project_repositories SET codeowners = $2, codeowners_synced_at = $3
             WHERE project_id = $1 AND LOWER(repo_full_name) = LOWER($4)",
        )
        .bind(project_id)
        .bind(content)
        .bind(Utc::now())
        .bind(repo_full_name)
        .execute(pool)
        .await?;
        Ok(())
    }

    /// Every project that points at a repository, as its id and slug.
    pub async fn projects_for_repo(
        pool: &DbPool,
        repo_full_name: &str,
    ) -> AppResult<Vec<(i32, String)>> {
        Ok(sqlx::query_as(
            r#"SELECT p.id, p.slug FROM project_repositories r
               JOIN projects p ON p.id = r.project_id
               WHERE LOWER(r.repo_full_name) = LOWER($1)"#,
        )
        .bind(repo_full_name)
        .fetch_all(pool)
        .await?)
    }

    // ---------------------------------------------------------------- links

    pub async fn links(pool: &DbPool, issue_id: Uuid) -> AppResult<Vec<IssueLink>> {
        Ok(sqlx::query_as::<_, IssueLink>(
            "SELECT id, issue_id, repo_full_name, number, title, url, state, created_at
             FROM issue_external_links WHERE issue_id = $1 ORDER BY created_at",
        )
        .bind(issue_id)
        .fetch_all(pool)
        .await?)
    }

    pub async fn add_link(
        pool: &DbPool,
        issue_id: Uuid,
        repo_full_name: &str,
        remote: &client::RemoteIssue,
    ) -> AppResult<IssueLink> {
        let existing: Option<IssueLink> = sqlx::query_as(
            "SELECT id, issue_id, repo_full_name, number, title, url, state, created_at
             FROM issue_external_links
             WHERE issue_id = $1 AND LOWER(repo_full_name) = LOWER($2) AND number = $3",
        )
        .bind(issue_id)
        .bind(repo_full_name)
        .bind(remote.number)
        .fetch_optional(pool)
        .await?;
        if existing.is_some() {
            return Err(AppError::Conflict(format!(
                "{repo_full_name}#{} is already linked to this issue",
                remote.number
            )));
        }
        Ok(sqlx::query_as::<_, IssueLink>(
            r#"INSERT INTO issue_external_links (issue_id, repo_full_name, number, title, url, state, created_at)
               VALUES ($1, $2, $3, $4, $5, $6, $7)
               RETURNING id, issue_id, repo_full_name, number, title, url, state, created_at"#,
        )
        .bind(issue_id)
        .bind(repo_full_name)
        .bind(remote.number)
        .bind(&remote.title)
        .bind(&remote.url)
        .bind(&remote.state)
        .bind(Utc::now())
        .fetch_one(pool)
        .await?)
    }

    pub async fn delete_link(pool: &DbPool, issue_id: Uuid, link_id: i32) -> AppResult<()> {
        let result =
            sqlx::query("DELETE FROM issue_external_links WHERE id = $1 AND issue_id = $2")
                .bind(link_id)
                .bind(issue_id)
                .execute(pool)
                .await?;
        if result.rows_affected() == 0 {
            return Err(AppError::NotFound(format!("Link {link_id} not found")));
        }
        Ok(())
    }

    /// The Rustrak issues linked to one GitHub issue, in projects still
    /// connected to GitHub. A project disconnected since keeps its links as a
    /// record, but GitHub no longer changes it, as Rustrak no longer changes
    /// GitHub for it.
    pub async fn links_to_remote(
        pool: &DbPool,
        repo_full_name: &str,
        number: i64,
    ) -> AppResult<Vec<IssueLink>> {
        Ok(sqlx::query_as::<_, IssueLink>(
            "SELECT l.id, l.issue_id, l.repo_full_name, l.number, l.title, l.url, l.state, l.created_at
             FROM issue_external_links l
             JOIN issues i ON i.id = l.issue_id
             JOIN project_repositories r ON r.project_id = i.project_id
             WHERE LOWER(l.repo_full_name) = LOWER($1) AND l.number = $2",
        )
        .bind(repo_full_name)
        .bind(number)
        .fetch_all(pool)
        .await?)
    }

    pub async fn update_remote(
        pool: &DbPool,
        repo_full_name: &str,
        number: i64,
        title: &str,
        state: &str,
    ) -> AppResult<()> {
        sqlx::query(
            "UPDATE issue_external_links SET title = $3, state = $4
             WHERE LOWER(repo_full_name) = LOWER($1) AND number = $2",
        )
        .bind(repo_full_name)
        .bind(number)
        .bind(title)
        .bind(state)
        .execute(pool)
        .await?;
        Ok(())
    }

    /// Records a state Rustrak set on GitHub. The title is left alone: a
    /// rename the webhook stored meanwhile is newer than any Rustrak holds.
    pub async fn set_remote_state(
        pool: &DbPool,
        repo_full_name: &str,
        number: i64,
        state: &str,
    ) -> AppResult<()> {
        sqlx::query(
            "UPDATE issue_external_links SET state = $3
             WHERE LOWER(repo_full_name) = LOWER($1) AND number = $2",
        )
        .bind(repo_full_name)
        .bind(number)
        .bind(state)
        .execute(pool)
        .await?;
        Ok(())
    }

    // -------------------------------------------------------------- commits

    /// Keeps a commit; `false` when it was already here (a redelivered push).
    pub async fn save_commit<'e, E>(executor: E, commit: &RepoCommit) -> AppResult<bool>
    where
        E: sqlx::Executor<'e, Database = crate::db::Db>,
    {
        let result = sqlx::query(
            r#"INSERT INTO repo_commits (repo_full_name, sha, message, author_name, author_login, url, files, committed_at)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
               ON CONFLICT (repo_full_name, sha) DO NOTHING"#,
        )
        .bind(&commit.repo_full_name)
        .bind(&commit.sha)
        .bind(&commit.message)
        .bind(&commit.author_name)
        .bind(&commit.author_login)
        .bind(&commit.url)
        .bind(&commit.files)
        .bind(commit.committed_at)
        .execute(executor)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Up to three commits that touched `path` in the 30 days before
    /// `before`, newest first. `exact` when a code mapping placed `path`;
    /// otherwise a path that ends the same way counts (see [`same_file`]).
    pub async fn suspect_commits(
        pool: &DbPool,
        repo_full_name: &str,
        path: &str,
        exact: bool,
        before: DateTime<Utc>,
    ) -> AppResult<Vec<RepoCommit>> {
        // ponytail: a LIKE on the file name narrows the window in SQL, Rust
        // matches the path; a commit_files table if one name is everywhere.
        // `files` is JSON, so the name is looked for as JSON writes it, and
        // `!` escapes what LIKE would read as a pattern.
        let name = path.rsplit('/').next().unwrap_or(path);
        let encoded = serde_json::to_string(name).unwrap_or_default();
        let pattern = encoded[1..encoded.len() - 1]
            .replace('!', "!!")
            .replace('%', "!%")
            .replace('_', "!_");
        let commits = sqlx::query_as::<_, RepoCommit>(
            r#"SELECT repo_full_name, sha, message, author_name, author_login, url, files, committed_at
               FROM repo_commits
               WHERE LOWER(repo_full_name) = LOWER($1) AND committed_at <= $2 AND committed_at >= $3
                 AND files LIKE $4 ESCAPE '!'
               ORDER BY committed_at DESC
               LIMIT 1000"#,
        )
        .bind(repo_full_name)
        .bind(before)
        .bind(before - Duration::days(30))
        .bind(format!("%{pattern}%"))
        .fetch_all(pool)
        .await?;
        Ok(commits
            .into_iter()
            .filter(|commit| {
                serde_json::from_str::<Vec<String>>(&commit.files)
                    .unwrap_or_default()
                    .iter()
                    .any(|file| {
                        if exact {
                            file == path
                        } else {
                            same_file(file, path)
                        }
                    })
            })
            .take(3)
            .collect())
    }
}

// ------------------------------------------------------------- pure rules

/// Verifies `X-Hub-Signature-256` (`sha256=<hex>`) in constant time.
pub fn verify_signature(secret: &str, body: &[u8], header: &str) -> bool {
    let Some(hex_signature) = header.strip_prefix("sha256=") else {
        return false;
    };
    let Ok(expected) = hex::decode(hex_signature) else {
        return false;
    };
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC takes a key of any size");
    mac.update(body);
    mac.verify_slice(&expected).is_ok()
}

/// Whether `name` is a GitHub `owner/repo`. It goes into API paths, so
/// anything else would point the installation token at another endpoint.
pub fn is_repo_full_name(name: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && p != "."
            && p != ".."
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    name.split_once('/')
        .is_some_and(|(owner, repo)| part(owner) && part(repo))
}

/// A GitHub issue reference: a full issue or pull request URL, `owner/repo#12`,
/// or `#12` in `default_repo`.
pub fn parse_issue_reference(reference: &str, default_repo: Option<&str>) -> Option<(String, i64)> {
    let number = |n: &str| n.parse::<i64>().ok().filter(|n| *n > 0);
    let reference = reference.trim();
    if let Some(n) = reference.strip_prefix('#') {
        return Some((default_repo?.to_string(), number(n)?));
    }
    if let Some((repo, n)) = reference.split_once('#')
        && is_repo_full_name(repo)
    {
        return Some((repo.to_string(), number(n)?));
    }
    let url = url::Url::parse(reference).ok()?;
    if !matches!(url.scheme(), "https" | "http")
        || !matches!(url.host_str(), Some("github.com" | "www.github.com"))
    {
        return None;
    }
    let segments: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    match segments.as_slice() {
        [owner, repo, "issues" | "pull", n, ..] => {
            let repo = format!("{owner}/{repo}");
            is_repo_full_name(&repo).then_some(())?;
            Some((repo, number(n)?))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping(stack_root: &str, source_root: &str) -> CodeMapping {
        CodeMapping {
            stack_root: stack_root.into(),
            source_root: source_root.into(),
        }
    }

    #[test]
    fn repo_path_applies_the_first_matching_mapping() {
        let mappings = [mapping("/app/", "src/"), mapping("/", "")];
        assert_eq!(
            repo_path("/app/lib/db.ts", &mappings).as_deref(),
            Some("src/lib/db.ts")
        );
        assert_eq!(
            repo_path("/other/x.py", &mappings).as_deref(),
            Some("other/x.py")
        );
    }

    #[test]
    fn repo_path_without_mappings_strips_bundler_schemes() {
        assert_eq!(
            repo_path("webpack:///./src/a.ts", &[]).as_deref(),
            Some("src/a.ts")
        );
        assert_eq!(repo_path("app:///main.js", &[]).as_deref(), Some("main.js"));
        assert_eq!(
            repo_path("app://localhost/js/x.js", &[]).as_deref(),
            Some("js/x.js")
        );
        assert_eq!(repo_path("/srv/app.py", &[]).as_deref(), Some("srv/app.py"));
        assert_eq!(repo_path("", &[]), None);
    }

    #[test]
    fn same_file_matches_whole_segment_suffixes_only() {
        assert!(same_file("src/db.ts", "app/src/db.ts"));
        assert!(same_file("app/src/db.ts", "src/db.ts"));
        assert!(!same_file("b.ts", "src/db.ts"));
    }

    #[test]
    fn fixes_references_reads_sentry_verbs() {
        assert_eq!(
            fixes_references("Refactor pool. Fixes ACME-12, closes my-app-3 and API-9."),
            vec![("ACME".into(), 12), ("MY-APP".into(), 3), ("API".into(), 9)]
        );
        assert!(fixes_references("ACME-12 mentioned but not fixed").is_empty());
        assert!(fixes_references("fix typo").is_empty());
    }

    #[test]
    fn issue_references_take_urls_and_shorthand() {
        assert_eq!(
            parse_issue_reference("https://github.com/o/r/issues/12", None),
            Some(("o/r".into(), 12))
        );
        assert_eq!(
            parse_issue_reference("https://github.com/o/r/pull/7/files", None),
            Some(("o/r".into(), 7))
        );
        assert_eq!(
            parse_issue_reference("o/r#3", None),
            Some(("o/r".into(), 3))
        );
        assert_eq!(
            parse_issue_reference("#4", Some("a/b")),
            Some(("a/b".into(), 4))
        );
        assert_eq!(parse_issue_reference("#4", None), None);
        assert_eq!(parse_issue_reference("nonsense", Some("a/b")), None);
    }

    #[test]
    fn codeowners_hash_is_a_comment_only_where_gitignore_says() {
        let file = "/docs/\\#notes.md @team # who\n#comment @nobody\n";
        assert_eq!(
            parse_codeowners(file),
            vec![("/docs/#notes.md".to_string(), vec!["@team".to_string()])]
        );
        assert_eq!(codeowners_for(file, "docs/#notes.md"), vec!["@team"]);
    }

    #[test]
    fn codeowners_last_matching_rule_wins() {
        let file =
            "# owners\n* @everyone\n/src/api/ @backend\n*.ts @frontend # TS\ndocs/** @docs\n";
        assert_eq!(codeowners_for(file, "README.md"), vec!["@everyone"]);
        assert_eq!(codeowners_for(file, "src/api/users.rs"), vec!["@backend"]);
        assert_eq!(codeowners_for(file, "src/api/users.ts"), vec!["@frontend"]);
        assert_eq!(codeowners_for(file, "docs/a/b.md"), vec!["@docs"]);
        assert!(codeowners_for("", "x").is_empty());
    }

    #[test]
    fn codeowners_patterns() {
        assert!(codeowners_matches("apps/", "web/apps/x.js"));
        assert!(codeowners_matches("/apps/", "apps/x/y.js"));
        assert!(!codeowners_matches("/apps/", "web/apps/x.js"));
        assert!(codeowners_matches("docs/*", "docs/a.md"));
        assert!(!codeowners_matches("docs/*", "docs/a/b.md"));
        // `dir/*/` is every folder in `dir`, and all of each one.
        assert!(codeowners_matches("/apps/*/", "apps/web/src/main.ts"));
        assert!(!codeowners_matches("/apps/*/", "apps/README.md"));
        // `/*` is the root's own files; `*` is every file.
        assert!(codeowners_matches("/*", "README.md"));
        assert!(!codeowners_matches("/*", "src/api/users.ts"));
        assert!(codeowners_matches("*", "src/api/users.ts"));
        assert!(codeowners_matches("/a/**/b/**/c.ts", "a/x/b/y/z/c.ts"));
        assert!(!codeowners_matches("/a/**/b/**/c.ts", "a/x/y/c.ts"));
    }

    #[test]
    fn codeowners_matching_stays_fast_on_many_double_stars() {
        // A rule from the repository, so its shape is not ours to choose.
        let pattern = format!("{}never.ts", "**/".repeat(20));
        let path = format!("{}file.ts", "d/".repeat(20));
        let started = std::time::Instant::now();
        assert!(!codeowners_matches(&pattern, &path));
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert!(codeowners_matches("**/logs", "a/b/logs"));
        assert!(codeowners_matches("Makefile", "build/Makefile"));
    }

    #[test]
    fn issue_references_refuse_what_github_would_not_name() {
        for bad in [
            "https://gitlab.com/o/r/issues/12",
            "ftp://github.com/o/r/issues/12",
            "../..#1",
            "/x#1",
            "a/#1",
            "o/r#-5",
            "o/r#0",
            "#0",
            "https://github.com/o/r/issues/-3",
        ] {
            assert_eq!(parse_issue_reference(bad, Some("a/b")), None, "{bad}");
        }
        assert_eq!(
            parse_issue_reference("https://www.github.com/o/r/issues/12", None),
            Some(("o/r".into(), 12))
        );
    }

    #[test]
    fn webhook_signature_is_checked() {
        let secret = crate::models::token::generate_token();
        let other = crate::models::token::generate_token();
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(b"{}");
        let header = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
        assert!(verify_signature(&secret, b"{}", &header));
        assert!(!verify_signature(&other, b"{}", &header));
        assert!(!verify_signature(&secret, b"{}", "sha1=abc"));
    }
}
