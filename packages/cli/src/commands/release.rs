//! Register releases and inspect their health.

use std::io::{IsTerminal, Write};

use serde_json::{json, Value};

use crate::api::{paths, OrgReleaseResponse, Page, Project, Release};
use crate::cli::ReleaseCommand;
use crate::commands::Context;
use crate::error::{Error, Result};
use crate::output::{relative, when};

pub async fn run(command: ReleaseCommand, ctx: &Context) -> Result<()> {
    let project = ctx.project_id(None).await?;
    match command {
        ReleaseCommand::List(args) => {
            if args.page < 1 || args.limit < 1 {
                return Err(Error::Invalid("page and limit must be positive".into()));
            }
            let path = paths::releases(project);
            let mut query = vec![
                ("page", args.page.to_string()),
                ("per_page", args.limit.to_string()),
            ];
            for (name, value) in [
                ("environment", args.environment),
                ("period", args.period),
                ("query", args.query),
            ] {
                if let Some(value) = value {
                    query.push((name, value));
                }
            }
            let value: Value = ctx.client.get(&path, &query).await?;
            let page: Page<Release> = serde_json::from_value(value.clone())
                .map_err(|source| Error::Decode { path, source })?;
            if ctx.output.is_json() {
                return ctx.output.json(&value);
            }
            let mut table = ctx.output.table(&[
                "VERSION",
                "RELEASED",
                "EVENTS",
                "NEW ISSUES",
                "SESSIONS",
                "CRASH-FREE",
                "ADOPTION",
                "ENVS",
            ]);
            for release in &page.items {
                table.add_row([
                    release.version.clone(),
                    relative(
                        release
                            .date_released
                            .as_deref()
                            .unwrap_or(&release.date_created),
                    ),
                    release.event_count.to_string(),
                    release.new_issues.to_string(),
                    release.sessions.to_string(),
                    percent(release.crash_free_sessions, 1),
                    percent(release.adoption, 0),
                    release.environments.join(", "),
                ]);
            }
            println!("{table}");
            ctx.output.line(format!(
                "{} releases shown, {} total (page {}).",
                page.items.len(),
                page.total_count,
                args.page
            ));
        }
        ReleaseCommand::Get(args) => {
            let value: Value = ctx
                .client
                .get(&paths::release(project, &args.release_version), &[])
                .await?;
            if ctx.output.is_json() {
                return ctx.output.json(&value);
            }
            let Ok(release) = serde_json::from_value::<Release>(value.clone()) else {
                return ctx.output.json(&value);
            };
            println!("Version: {}", release.version);
            println!("Registered: {}", release.registered);
            println!("Created: {}", when(&release.date_created));
            println!(
                "Released: {}",
                release
                    .date_released
                    .as_deref()
                    .map(when)
                    .unwrap_or_else(|| "-".into())
            );
            println!("Ref: {}", release.git_ref.as_deref().unwrap_or("-"));
            println!("URL: {}", release.url.as_deref().unwrap_or("-"));
            println!("Events: {}", release.event_count);
            println!("New issues: {}", release.new_issues);
            println!("Sessions: {}", release.sessions);
            println!("Crashed: {}", release.crashed);
            println!(
                "Crash-free sessions: {}",
                percent(release.crash_free_sessions, 1)
            );
            println!("Crash-free users: {}", percent(release.crash_free_users, 1));
            println!("Adoption: {}", percent(release.adoption, 0));
            println!("Environments: {}", release.environments.join(", "));
        }
        ReleaseCommand::Create(args) => {
            ctx.require_auth()?;
            let mut body = json!({"version": args.release_version});
            if let Some(git_ref) = args.r#ref {
                body["ref"] = json!(git_ref);
            }
            if let Some(url) = args.release_url {
                body["url"] = json!(url);
            }
            let project: Project = ctx.client.get(&paths::project(project), &[]).await?;
            let path = paths::release_create(&project.slug);
            let value: Value = ctx.client.post(&path, &body).await?;
            let release: Release = serde_json::from_value(value.clone())
                .map_err(|source| Error::Decode { path, source })?;
            if ctx.output.is_json() {
                return ctx.output.json(&value);
            }
            ctx.output
                .line(format!("Registered release {:?}.", release.version));
        }
        ReleaseCommand::Delete(args) => {
            ctx.require_auth()?;
            let path = paths::org_release(&args.release_version);
            let release: OrgReleaseResponse = ctx.client.get(&path, &[]).await?;
            let projects: Vec<i32> = release.projects.iter().map(|project| project.id).collect();
            // The only DELETE route removes this version from every project in the organization.
            deletion_allowed(project, &projects)?;
            if !args.yes
                && !confirm(&format!(
                    "Delete release {:?} from project {project}?",
                    args.release_version
                ))?
            {
                return Err(Error::Invalid(
                    "release not deleted; pass --yes to confirm deletion".into(),
                ));
            }
            let _: Value = ctx.client.delete(&path).await?;
            if ctx.output.is_json() {
                return ctx.output.json(&json!({"deleted": args.release_version}));
            }
            ctx.output
                .line(format!("Deleted release {:?}.", args.release_version));
        }
    }
    Ok(())
}

fn deletion_allowed(selected: i32, projects: &[i32]) -> Result<()> {
    if !projects.contains(&selected) {
        return Err(Error::Invalid(format!(
            "release is not in project {selected}"
        )));
    }
    if projects.len() > 1 {
        let ids = projects
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        return Err(Error::Invalid(format!(
            "the only available delete route is organization-wide and would remove the release from projects {ids}; delete it from the dashboard or via sentry-cli instead"
        )));
    }
    Ok(())
}

fn percent(value: Option<f64>, precision: usize) -> String {
    value
        .map(|value| format!("{:.precision$}%", value * 100.0))
        .unwrap_or_else(|| "-".into())
}

fn confirm(q: &str) -> Result<bool> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        return Ok(false);
    }
    eprint!("{q} [y/N] ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    stdin.read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

#[cfg(test)]
mod tests {
    use super::{deletion_allowed, percent};
    use crate::error::Error;

    #[test]
    fn deletion_rejects_a_release_in_another_project() {
        let error = deletion_allowed(1, &[2]).unwrap_err();
        assert!(
            matches!(error, Error::Invalid(ref message) if message == "release is not in project 1")
        );
    }

    #[test]
    fn deletion_allows_only_the_selected_project() {
        assert!(deletion_allowed(1, &[1]).is_ok());
    }

    #[test]
    fn deletion_rejects_a_release_shared_with_other_projects() {
        let error = deletion_allowed(1, &[1, 2]).unwrap_err();
        assert!(matches!(error, Error::Invalid(ref message)
            if message.contains("organization-wide")
                && message.contains("projects 1, 2")
                && message.contains("dashboard or via sentry-cli")));
    }

    #[test]
    fn deletion_rejects_a_missing_selected_project() {
        for projects in [&[][..], &[2, 3][..]] {
            let error = deletion_allowed(1, projects).unwrap_err();
            assert!(
                matches!(error, Error::Invalid(ref message) if message == "release is not in project 1")
            );
        }
    }

    #[test]
    fn rates_are_formatted_as_percentages() {
        assert_eq!(percent(Some(0.99), 1), "99.0%");
        assert_eq!(percent(Some(0.5), 0), "50%");
        assert_eq!(percent(None, 1), "-");
    }
}
