//! Read and edit the local config file.

use crate::cli::{ConfigCommand, ConfigRemoveArgs, ConfigSetArgs, ConfigShowArgs, ConfigUseArgs};
use crate::commands::Context;
use crate::config::{self, ConfigFile, Profile};
use crate::error::{Error, Result};

pub fn run(command: ConfigCommand, ctx: &Context) -> Result<()> {
    match command {
        ConfigCommand::List => list(ctx),
        ConfigCommand::Show(args) => show(args, ctx),
        ConfigCommand::Use(args) => r#use(args, ctx),
        ConfigCommand::Path => path(ctx),
        ConfigCommand::Set(args) => set(args, ctx),
        ConfigCommand::Remove(args) => remove(args, ctx),
    }
}

fn list(ctx: &Context) -> Result<()> {
    let file = ConfigFile::load()?;

    if ctx.output.is_json() {
        let profiles: Vec<_> = file
            .profiles
            .iter()
            .map(|(name, profile)| {
                serde_json::json!({
                    "name": name,
                    "url": profile.url,
                    "email": profile.email,
                    "current": file.current.as_deref() == Some(name.as_str()),
                    "has_token": profile.token.is_some(),
                })
            })
            .collect();
        return ctx.output.json(&profiles);
    }

    if file.profiles.is_empty() {
        println!("No profiles. Run `rustrak auth login --url <instance>`.");
        return Ok(());
    }

    let mut table = ctx.output.table(&["", "NAME", "URL", "TOKEN", "EMAIL"]);
    for (name, profile) in &file.profiles {
        let marker = if file.current.as_deref() == Some(name.as_str()) {
            "*"
        } else {
            ""
        };
        let token = if profile.token.is_some() { "yes" } else { "no" };
        table.add_row([
            marker,
            name,
            &profile.url,
            token,
            profile.email.as_deref().unwrap_or(""),
        ]);
    }
    println!("{table}");
    Ok(())
}

fn show(args: ConfigShowArgs, ctx: &Context) -> Result<()> {
    let file = ConfigFile::load()?;
    let name = args
        .name
        .or_else(|| file.current.clone())
        .ok_or_else(|| Error::Config("no profile is selected".to_string()))?;
    let profile = file
        .profiles
        .get(&name)
        .ok_or_else(|| Error::Config(format!("no profile named {name:?}")))?;

    if ctx.output.is_json() {
        return ctx.output.json(&serde_json::json!({
            "name": name,
            "url": profile.url,
            "email": profile.email,
            "token": profile.token.as_deref().map(mask),
            "current": file.current.as_deref() == Some(name.as_str()),
        }));
    }

    println!("Name:  {name}");
    println!("URL:   {}", profile.url);
    if let Some(email) = &profile.email {
        println!("Email: {email}");
    }
    match &profile.token {
        Some(token) => println!("Token: {}", mask(token)),
        None => println!("Token: <none>"),
    }
    Ok(())
}

fn r#use(args: ConfigUseArgs, ctx: &Context) -> Result<()> {
    let mut file = ConfigFile::load()?;
    if !file.profiles.contains_key(&args.name) {
        return Err(Error::Config(format!(
            "no profile named {:?}; run `rustrak config list`",
            args.name
        )));
    }
    file.current = Some(args.name.clone());
    file.save()?;

    if ctx.output.is_json() {
        return ctx
            .output
            .json(&serde_json::json!({ "current": args.name }));
    }
    println!("Now using profile {:?}.", args.name);
    Ok(())
}

fn path(ctx: &Context) -> Result<()> {
    let path = ConfigFile::path()?;
    if ctx.output.is_json() {
        return ctx.output.json(&serde_json::json!({ "path": path }));
    }
    println!("{}", path.display());
    Ok(())
}

fn set(args: ConfigSetArgs, ctx: &Context) -> Result<()> {
    if args.set_url.is_none() && args.set_token.is_none() {
        return Err(Error::Invalid(
            "nothing to set; pass --url or --token".to_string(),
        ));
    }

    let mut file = ConfigFile::load()?;
    let name = args
        .profile_name
        .or_else(|| file.current.clone())
        .unwrap_or_else(|| "default".to_string());

    let mut profile = file.profiles.get(&name).cloned().unwrap_or_default();
    apply_edit(&name, &mut profile, args.set_url, args.set_token)?;

    file.upsert(&name, profile);
    file.save()?;

    if ctx.output.is_json() {
        return ctx.output.json(&serde_json::json!({ "profile": name }));
    }
    println!("Updated profile {name:?}.");
    Ok(())
}

fn remove(args: ConfigRemoveArgs, ctx: &Context) -> Result<()> {
    let mut file = ConfigFile::load()?;
    if file.profiles.remove(&args.name).is_none() {
        return Err(Error::Config(format!("no profile named {:?}", args.name)));
    }
    if file.current.as_deref() == Some(args.name.as_str()) {
        file.current = None;
    }
    file.save()?;

    if ctx.output.is_json() {
        return ctx
            .output
            .json(&serde_json::json!({ "removed": args.name }));
    }
    println!("Removed profile {:?}.", args.name);
    Ok(())
}

/// `abcd…wxyz`: enough to recognise a token in a list, not enough to use one.
fn mask(token: &str) -> String {
    if token.len() <= 12 {
        return "*".repeat(token.len());
    }
    format!("{}…{}", &token[..4], &token[token.len() - 4..])
}

/// Applies a `config set` to one profile, and refuses to leave it with no
/// instance URL.
///
/// A profile without a URL is not a target: every later command would read it
/// as configured and fail inside the client, with a message that does not say
/// what to fix. Refusing the write keeps one bad edit from producing a profile
/// that looks usable and is not.
fn apply_edit(
    name: &str,
    profile: &mut Profile,
    url: Option<String>,
    token: Option<String>,
) -> Result<()> {
    if let Some(url) = url {
        let url = url.trim();
        if url.is_empty() {
            return Err(Error::Invalid(
                "--url needs a host, not a blank value".to_string(),
            ));
        }
        let normalised = config::normalise_url(url);

        // A token is only valid against the instance that issued it, so it must
        // not follow the profile to a new host. Without this, a URL-only edit
        // carried the old bearer token to whatever address was typed, and the
        // next command sent it there. Changing the instance therefore signs
        // out; an explicit `--token` in the same edit still sets the new one.
        if !profile.url.is_empty() && normalised != config::normalise_url(&profile.url) {
            profile.token = None;
        }
        profile.url = normalised;
    }
    if let Some(token) = token {
        profile.token = Some(token);
    }

    if profile.url.is_empty() {
        return Err(Error::Invalid(format!(
            "profile {name:?} needs an instance URL; pass --url <instance> as well"
        )));
    }
    Ok(())
}

/// A profile for a URL that has none yet, so `auth login` can create one.
pub fn profile_for(url: &str) -> Profile {
    Profile {
        url: config::normalise_url(url),
        token: None,
        email: None,
    }
}

#[cfg(test)]
mod tests {
    use super::{apply_edit, mask, Profile};

    #[test]
    fn a_token_is_masked_at_both_ends() {
        let masked = mask("0123456789abcdef0123456789abcdef01234567");
        assert!(masked.starts_with("0123"));
        assert!(masked.ends_with("4567"));
        assert!(masked.contains('…'));
        assert!(!masked.contains("89abcdef"));
    }

    #[test]
    fn a_short_value_is_fully_masked() {
        assert_eq!(mask("short"), "*****");
    }

    /// A profile with no URL is not a target: `config set --token` alone used
    /// to save `url = ""`, and every later command then read that profile as
    /// configured and failed inside the client instead of saying what to fix.
    #[test]
    fn a_fresh_profile_without_a_url_is_refused() {
        let mut profile = Profile::default();
        let error = apply_edit("default", &mut profile, None, Some("abc".into())).unwrap_err();
        assert!(error.to_string().contains("needs an instance URL"));
    }

    #[test]
    fn a_url_edit_creates_a_usable_profile() {
        let mut profile = Profile::default();
        apply_edit(
            "default",
            &mut profile,
            Some("rustrak.example".into()),
            None,
        )
        .unwrap();
        assert_eq!(profile.url, "https://rustrak.example");
    }

    #[test]
    fn blank_url_edits_are_refused() {
        for url in ["", "   ", "\t\n"] {
            let mut profile = Profile {
                url: "https://keep.example".into(),
                ..Profile::default()
            };
            let error = apply_edit("default", &mut profile, Some(url.into()), None).unwrap_err();
            assert!(matches!(error, super::Error::Invalid(_)));
            assert!(error.to_string().contains("--url needs a host"));
            assert_eq!(profile.url, "https://keep.example");
        }
    }

    #[test]
    fn a_url_edit_trims_whitespace_and_a_trailing_slash() {
        let mut profile = Profile::default();
        apply_edit(
            "default",
            &mut profile,
            Some("  http://rustrak.example/  ".into()),
            None,
        )
        .unwrap();
        assert_eq!(profile.url, "http://rustrak.example");
    }

    #[test]
    fn a_token_edit_keeps_an_existing_url() {
        let mut profile = Profile {
            url: "https://keep.example".into(),
            ..Profile::default()
        };
        apply_edit("default", &mut profile, None, Some("new".into())).unwrap();
        assert_eq!(profile.url, "https://keep.example");
        assert_eq!(profile.token.as_deref(), Some("new"));
    }

    /// A token is issued by one instance and is not portable. Repointing a
    /// profile must not carry it along: I proved the leak with a capture
    /// server, where a URL-only edit left the token and the next command sent
    /// it to the new host.
    #[test]
    fn changing_the_instance_clears_the_stored_token() {
        let mut profile = Profile {
            url: "https://a.example".into(),
            token: Some("issued-by-a".into()),
            ..Profile::default()
        };
        apply_edit(
            "default",
            &mut profile,
            Some("https://b.example".into()),
            None,
        )
        .unwrap();
        assert_eq!(profile.url, "https://b.example");
        assert_eq!(
            profile.token, None,
            "the old instance's token must not follow"
        );
    }

    #[test]
    fn restating_the_same_instance_keeps_its_token() {
        let mut profile = Profile {
            url: "https://a.example".into(),
            token: Some("issued-by-a".into()),
            ..Profile::default()
        };
        // A trailing slash and a bare host are the same instance.
        apply_edit(
            "default",
            &mut profile,
            Some("https://a.example/".into()),
            None,
        )
        .unwrap();
        assert_eq!(profile.token.as_deref(), Some("issued-by-a"));

        apply_edit("default", &mut profile, Some("a.example".into()), None).unwrap();
        assert_eq!(profile.token.as_deref(), Some("issued-by-a"));
    }

    #[test]
    fn a_url_edit_that_also_sets_a_token_keeps_the_new_one() {
        let mut profile = Profile {
            url: "https://a.example".into(),
            token: Some("issued-by-a".into()),
            ..Profile::default()
        };
        apply_edit(
            "default",
            &mut profile,
            Some("https://b.example".into()),
            Some("issued-by-b".into()),
        )
        .unwrap();
        assert_eq!(profile.url, "https://b.example");
        assert_eq!(profile.token.as_deref(), Some("issued-by-b"));
    }
}
