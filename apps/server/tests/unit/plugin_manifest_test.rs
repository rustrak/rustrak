//! `rustrak-plugin.toml`: what a plugin's manifest accepts and refuses.

use rustrak::plugins::inspect::Code;
use rustrak::plugins::manifest::{Auth, Manifest, Scope};
use semver::Version;

const VALID: &str = r#"
[plugin]
id = "analytics"
name = "Analytics"
version = "0.1.0"
rustrak = ">=0.33.0, <0.40.0"
world = "0.1.0"

[[permissions]]
resource = "dashboards"
scope = "project"
actions = ["read", "update"]
"#;

fn parse(toml: &str) -> Manifest {
    Manifest::parse(toml).unwrap_or_else(|e| panic!("should parse: {e}"))
}

/// The code's routes, as the SDK's macros write them.
const ROUTES: &str = r#"[
    {"method":"POST","path":"/collect","auth":"public","scope":"project","requires":null},
    {"method":"GET","path":"/stats","auth":"user","scope":"project","requires":"dashboards:read"}
]"#;

/// `VALID` reading the code whose routes are `routes` (JSON).
fn with_code(routes: &str) -> Result<Manifest, String> {
    let mut m = parse(VALID);
    let code = Code {
        routes: serde_json::from_str(routes).unwrap(),
        sql: true,
        ..Code::default()
    };
    m.read_code(code).map(|()| m).map_err(|e| e.to_string())
}

/// `VALID` with `extra` TOML, reading code whose scheduled tasks are
/// `tasks` and whose jobs are `jobs` (JSON), as the SDK's macros write them.
fn with_background(extra: &str, tasks: &str, jobs: &str) -> Result<Manifest, String> {
    let mut m = parse(&format!("{VALID}{extra}"));
    let code = Code {
        tasks: serde_json::from_str(tasks).unwrap(),
        jobs: serde_json::from_str(jobs).unwrap(),
        ..Code::default()
    };
    m.read_code(code).map(|()| m).map_err(|e| e.to_string())
}

fn with_tasks(tasks: &str) -> Result<Manifest, String> {
    with_background("", tasks, "[]")
}

/// A crontab an admin can change, and one that cannot be.
const SCHEDULE: &str = r#"
[[settings]]
key = "schedule"
type = "text"
scope = "instance"
default = "0 9 * * *"

[[settings]]
key = "perProject"
type = "text"
scope = "project"
"#;

fn parse_err(toml: &str) -> String {
    match Manifest::parse(toml) {
        Ok(m) => panic!("should be refused, parsed as {m:?}"),
        Err(e) => e.to_string(),
    }
}

#[test]
fn reads_a_complete_manifest() {
    let m = with_code(ROUTES).unwrap();
    assert_eq!(m.plugin.id, "analytics");
    assert_eq!(m.plugin.version, Version::new(0, 1, 0));
    assert!(m.capabilities.sql, "the code's");
    assert_eq!(m.capabilities.storage_mb, 512, "default quota");
    assert_eq!(m.routes.len(), 2);
    assert_eq!(m.routes[0].auth, Auth::Public);
    assert_eq!(m.routes[1].scope, Scope::Project);
    assert_eq!(m.routes[1].requires.as_deref(), Some("dashboards:read"));
}

#[test]
fn refuses_a_storage_quota_that_does_not_limit_anything() {
    let with = |mb: u64| format!("{VALID}\n[capabilities]\nstorage_mb = {mb}\n");
    // 0 reads as "no limit" to SQLite; above the cap, the limit is the disk.
    for mb in [0, 4_000_000_000] {
        assert!(
            parse_err(&with(mb)).contains("capabilities.storage_mb"),
            "{mb} should be refused"
        );
    }
    assert_eq!(parse(&with(1)).capabilities.storage_mb, 1);
}

#[test]
fn refuses_an_id_that_is_not_a_slug() {
    for id in [
        "Analytics",
        "1abc",
        "a",
        "has_underscore",
        "x".repeat(33).as_str(),
    ] {
        let toml = VALID.replace(r#"id = "analytics""#, &format!(r#"id = "{id}""#));
        assert!(parse_err(&toml).contains("id"), "{id} should be refused");
    }
}

#[test]
fn refuses_unknown_fields() {
    let toml = format!("{VALID}\n[capabilities]\nnetwork = true\n");
    assert!(parse_err(&toml).contains("network"));
}

/// What the code declares is the code's: a manifest naming it is refused.
#[test]
fn refuses_routes_or_a_database_written_in_the_manifest() {
    let routes = format!(
        "{VALID}\n[[routes]]\nmethod = \"GET\"\npath = \"/x\"\nauth = \"public\"\nscope = \"project\"\n"
    );
    assert!(parse_err(&routes).contains("routes"));
    let sql = format!("{VALID}\n[capabilities]\nsql = true\n");
    assert!(parse_err(&sql).contains("sql"));
}

#[test]
fn refuses_a_route_path_without_a_leading_slash() {
    let err = with_code(&ROUTES.replace(r#""/collect""#, r#""collect""#)).unwrap_err();
    assert!(err.contains("collect"), "{err}");
}

#[test]
fn refuses_two_routes_with_the_same_method_and_path() {
    let routes = ROUTES
        .replace(r#""/stats""#, r#""/collect""#)
        .replace(r#""GET""#, r#""POST""#);
    assert!(with_code(&routes).unwrap_err().contains("POST /collect"));
}

#[test]
fn refuses_a_requirement_the_plugin_does_not_declare() {
    let err = with_code(&ROUTES.replace("dashboards:read", "dashboards:delete")).unwrap_err();
    assert!(err.contains("dashboards:delete"), "{err}");
}

#[test]
fn refuses_a_requirement_on_a_public_route() {
    // Nobody is signed in on a public route, so a requirement there would
    // never be checked: refused rather than silently ignored.
    let routes = ROUTES.replace(
        r#""auth":"public","scope":"project","requires":null"#,
        r#""auth":"public","scope":"project","requires":"dashboards:read""#,
    );
    let err = with_code(&routes).unwrap_err();
    assert!(err.contains("POST /collect"), "{err}");
    assert!(err.contains("public"), "{err}");
}

#[test]
fn checks_the_host_version_against_the_declared_range() {
    let m = parse(VALID);
    assert!(m.supports_host(&Version::new(0, 33, 0)).is_ok());
    let err = m.supports_host(&Version::new(0, 40, 0)).unwrap_err();
    assert!(err.to_string().contains("0.40.0"));
}

#[test]
fn refuses_a_world_the_host_does_not_implement() {
    let toml = VALID.replace(r#"world = "0.1.0""#, r#"world = "9.0.0""#);
    assert!(parse_err(&toml).contains("9.0.0"));
}

const SETTINGS: &str = r#"
[[settings]]
key = "greeting"
type = "text"
scope = "instance"
required = false
default = "Hello"

[[settings]]
key = "retentionDays"
type = "number"
scope = "project"
required = false
default = 30
min = 1
integer = true
"#;

#[test]
fn reads_the_settings_schema() {
    let m = parse(&format!("{VALID}{SETTINGS}"));
    let keys: Vec<_> = m.settings.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(keys, ["greeting", "retentionDays"]);
    assert_eq!(m.settings[1].default, Some(serde_json::json!(30)));
}

#[test]
fn refuses_a_settings_schema_with_a_mistake() {
    let toml = format!("{VALID}{}", SETTINGS.replace("default = 30", "default = 0"));
    assert!(parse_err(&toml).contains("settings: retentionDays: the default is not valid"));
}

#[test]
fn refuses_a_page_outside_a_project_or_the_instance() {
    let toml = format!("{VALID}\n[ui]\npages = [{{ path = \"\", scope = \"settings\" }}]\n");
    assert!(parse_err(&toml).contains("unknown variant"));
}

/// A page that needs one of the plugin's permissions: shown, and listed in
/// the sidebar, only to whoever holds it.
#[test]
fn a_page_requires_one_of_the_plugins_permissions() {
    let ok = format!(
        "{VALID}\n[ui]\npages = [{{ path = \"boards\", scope = \"project\", requires = \"dashboards:read\" }}]\n"
    );
    let manifest = parse(&ok);
    assert_eq!(
        manifest.ui.unwrap().pages[0].requires.as_deref(),
        Some("dashboards:read")
    );
    let unknown = format!(
        "{VALID}\n[ui]\npages = [{{ path = \"boards\", scope = \"project\", requires = \"visitors:read\" }}]\n"
    );
    assert!(parse_err(&unknown).contains("visitors:read"));
}

#[test]
fn reads_the_scheduled_tasks_from_the_code() {
    let m =
        with_tasks(r#"[{"name":"sweep","cron":"*/5 * * * *"},{"name":"daily","cron":"@daily"}]"#)
            .unwrap();
    let tasks: Vec<_> = m
        .tasks
        .iter()
        .map(|t| (t.name.as_str(), t.cron.as_deref().unwrap()))
        .collect();
    assert_eq!(tasks, [("sweep", "*/5 * * * *"), ("daily", "@daily")]);
}

#[test]
fn refuses_a_task_whose_crontab_does_not_parse() {
    let err = with_tasks(r#"[{"name":"sweep","cron":"61 * * * *"}]"#).unwrap_err();
    assert!(err.contains("task sweep"), "{err}");
    // Seconds are not a crontab field: the scheduler ticks once a minute.
    assert!(with_tasks(r#"[{"name":"sweep","cron":"* * * * * *"}]"#).is_err());
}

#[test]
fn refuses_two_tasks_with_the_same_name() {
    let err = with_tasks(r#"[{"name":"sweep","cron":"@hourly"},{"name":"sweep","cron":"@daily"}]"#)
        .unwrap_err();
    assert!(err.contains("task sweep is declared twice"), "{err}");
}

#[test]
fn accepts_the_world_with_scheduled_tasks() {
    parse(&VALID.replace(r#"world = "0.1.0""#, r#"world = "0.1.1""#));
}

#[test]
fn refuses_tasks_written_in_the_manifest() {
    let toml = format!("{VALID}\n[[tasks]]\nname = \"x\"\ncron = \"@daily\"\n");
    assert!(parse_err(&toml).contains("tasks"));
}

#[test]
fn a_task_can_read_its_crontab_from_an_instance_text_setting() {
    let m = with_background(
        SCHEDULE,
        r#"[{"name":"digest","setting":"schedule"}]"#,
        "[]",
    )
    .unwrap();
    assert_eq!(m.tasks[0].setting.as_deref(), Some("schedule"));
}

#[test]
fn refuses_a_task_setting_that_cannot_hold_its_crontab() {
    let undeclared = with_background(SCHEDULE, r#"[{"name":"digest","setting":"nope"}]"#, "[]");
    assert!(
        undeclared
            .unwrap_err()
            .contains("task digest: setting nope")
    );
    // A task runs for the instance, not in a project.
    let per_project = with_background(
        SCHEDULE,
        r#"[{"name":"digest","setting":"perProject"}]"#,
        "[]",
    );
    assert!(per_project.unwrap_err().contains("instance"));
    let bad_default = SCHEDULE.replace("0 9 * * *", "every day");
    let err = with_background(
        &bad_default,
        r#"[{"name":"digest","setting":"schedule"}]"#,
        "[]",
    )
    .unwrap_err();
    assert!(err.contains("task digest"), "{err}");
}

#[test]
fn a_task_has_a_crontab_or_a_setting_not_both() {
    let both = r#"[{"name":"digest","cron":"@daily","setting":"schedule"}]"#;
    assert!(with_background(SCHEDULE, both, "[]").is_err());
    assert!(with_background(SCHEDULE, r#"[{"name":"digest"}]"#, "[]").is_err());
}

#[test]
fn reads_the_jobs_from_the_code_and_refuses_one_declared_twice() {
    let m = with_background("", "[]", r#"[{"name":"send"},{"name":"rollup"}]"#).unwrap();
    let jobs: Vec<_> = m.jobs.iter().map(|j| j.name.as_str()).collect();
    assert_eq!(jobs, ["send", "rollup"]);
    let err = with_background("", "[]", r#"[{"name":"send"},{"name":"send"}]"#).unwrap_err();
    assert!(err.contains("job send is declared twice"), "{err}");
}

#[test]
fn reads_the_hosts_a_plugin_may_call() {
    let m = parse(&format!(
        "{VALID}\n[capabilities]\nallowed_hosts = [\"api.github.com\", \"*.example.com\", \"*\"]\n"
    ));
    assert_eq!(
        m.capabilities.allowed_hosts,
        ["api.github.com", "*.example.com", "*"]
    );
    assert!(
        parse(VALID).capabilities.allowed_hosts.is_empty(),
        "no network by default"
    );
}

#[test]
fn refuses_a_host_that_is_not_a_host() {
    for bad in [
        "https://api.github.com",
        "api.github.com/v3",
        "api.github.com:443",
        "*.",
        "a.*.com",
        "",
    ] {
        let toml = format!("{VALID}\n[capabilities]\nallowed_hosts = [{bad:?}]\n");
        let err = parse_err(&toml);
        assert!(err.contains("allowed_hosts"), "{bad}: {err}");
    }
}

#[test]
fn a_host_pattern_matches_the_host_its_subdomains_or_anything() {
    use rustrak::plugins::manifest::host_allowed;
    let hosts = ["api.github.com".to_string(), "*.example.com".to_string()];
    assert!(host_allowed(&hosts, "api.github.com"));
    assert!(
        host_allowed(&hosts, "API.GitHub.com"),
        "hosts are case-insensitive"
    );
    assert!(!host_allowed(&hosts, "github.com"));
    assert!(host_allowed(&hosts, "a.example.com"));
    assert!(host_allowed(&hosts, "a.b.example.com"));
    assert!(!host_allowed(&hosts, "example.com"), "subdomains only");
    assert!(!host_allowed(&hosts, "evilexample.com"));
    assert!(host_allowed(&["*".to_string()], "anything.at.all"));
    assert!(!host_allowed(&[], "api.github.com"));
}

/// Hosts the admin sets: `monitored` (instance text) may hold them;
/// `perProject` (a project's) and `limit` (a number) may not.
const HOST_SETTINGS: &str = r#"
[[settings]]
key = "monitored"
type = "text"
scope = "instance"
default = "status.example.com, *.example.org"

[[settings]]
key = "perProject"
type = "text"
scope = "project"

[[settings]]
key = "limit"
type = "number"
scope = "instance"
"#;

fn with_host_setting(key: &str, default: Option<&str>) -> Result<Manifest, String> {
    let settings = match default {
        Some(d) => HOST_SETTINGS.replace("status.example.com, *.example.org", d),
        None => HOST_SETTINGS.to_string(),
    };
    Manifest::parse(&format!(
        "{VALID}{settings}\n[capabilities]\nhost_settings = [{key:?}]\n"
    ))
    .map_err(|e| e.to_string())
}

#[test]
fn reads_the_settings_that_hold_hosts() {
    let m = with_host_setting("monitored", None).unwrap();
    assert_eq!(m.capabilities.host_settings, ["monitored"]);
}

#[test]
fn only_an_instance_text_setting_holds_hosts() {
    for key in ["perProject", "limit", "missing"] {
        let err = with_host_setting(key, None).unwrap_err();
        assert!(err.contains("host_settings"), "{key}: {err}");
    }
    let err = with_host_setting("monitored", Some("https://example.com")).unwrap_err();
    assert!(err.contains("https://example.com"), "a bad default: {err}");
}

#[test]
fn hosts_are_read_from_commas_spaces_and_lines() {
    use rustrak::plugins::manifest::parse_hosts;
    assert_eq!(
        parse_hosts("a.com, *.b.com\n c.com  d.com").unwrap(),
        ["a.com", "*.b.com", "c.com", "d.com"]
    );
    assert!(parse_hosts("  ").unwrap().is_empty());
    assert!(
        parse_hosts("a.com, https://b.com")
            .unwrap_err()
            .contains("https://b.com")
    );
}

/// `VALID` reading code whose event handlers are `events` (JSON), as the
/// SDK's `#[on_event]` writes them.
fn with_events(events: &str) -> Result<Manifest, String> {
    let mut m = parse(VALID);
    let code = Code {
        events: serde_json::from_str(events).unwrap(),
        ..Code::default()
    };
    m.read_code(code).map(|()| m).map_err(|e| e.to_string())
}

#[test]
fn keeps_the_events_a_plugin_takes() {
    let m = with_events(
        r#"[{"kind":"issue.created","version":1},{"kind":"monitor.failed","version":1}]"#,
    )
    .unwrap();
    let kinds: Vec<_> = m.events.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, ["issue.created", "monitor.failed"]);
}

#[test]
fn refuses_two_handlers_for_one_event() {
    let err = with_events(
        r#"[{"kind":"issue.created","version":1},{"kind":"issue.created","version":1}]"#,
    )
    .unwrap_err();
    assert!(err.contains("issue.created has two handlers"), "{err}");
}

#[test]
fn refuses_an_event_or_a_version_this_rustrak_does_not_send() {
    let err = with_events(r#"[{"kind":"issue.deleted","version":1}]"#).unwrap_err();
    assert!(err.contains("issue.deleted version 1"), "{err}");
    let err = with_events(r#"[{"kind":"issue.created","version":2}]"#).unwrap_err();
    assert!(err.contains("issue.created version 2"), "{err}");
}

/// `VALID` with the `[capabilities]` TOML `capabilities`, reading code that
/// imports the integrations `imported`.
fn with_integrations(capabilities: &str, imported: Vec<&'static str>) -> Result<Manifest, String> {
    let mut m = Manifest::parse(&format!(
        "{}\n{capabilities}\n",
        VALID.replace("world = \"0.1.0\"", "world = \"0.1.4\"")
    ))
    .map_err(|e| e.to_string())?;
    let code = Code {
        integrations: imported,
        ..Code::default()
    };
    m.read_code(code).map(|()| m).map_err(|e| e.to_string())
}

const INTEGRATIONS: &str = r#"
[capabilities]
github = true
direct_integrations = ["email"]

[[settings]]
key = "alerts"
type = "integration"
kind = "slack"

[[settings]]
key = "oncall"
type = "integration"
kind = "slack"
scope = "project"
"#;

fn asked(m: &Manifest, field: &str) -> Vec<String> {
    m.asks()
        .into_iter()
        .filter(|(f, _)| *f == field)
        .map(|(_, kind)| kind)
        .collect()
}

#[test]
fn integrations_are_asked_for_by_kind_and_sending_directly_apart() {
    let m = with_integrations(INTEGRATIONS, vec!["slack", "direct", "github"]).unwrap();
    assert_eq!(asked(&m, "capabilities.integrations"), ["github", "slack"]);
    assert_eq!(asked(&m, "capabilities.direct_integrations"), ["email"]);
}

#[test]
fn a_kind_the_code_sends_through_needs_a_setting_of_it_and_direct_its_kinds() {
    let err = with_integrations(INTEGRATIONS, vec!["slack", "custom_webhook"]).unwrap_err();
    assert!(err.contains("custom_webhook"), "{err}");
    // Sending email directly is not an email setting.
    let err = with_integrations(INTEGRATIONS, vec!["email"]).unwrap_err();
    assert!(err.contains("email"), "{err}");
    let err =
        with_integrations(&INTEGRATIONS.replace("github = true", ""), vec!["github"]).unwrap_err();
    assert!(err.contains("github"), "{err}");
    let err = with_integrations(INTEGRATIONS, vec!["gitlab"]).unwrap_err();
    assert!(err.contains("capabilities.gitlab"), "{err}");
    let err = with_integrations(
        &INTEGRATIONS.replace(r#"direct_integrations = ["email"]"#, ""),
        vec!["direct"],
    )
    .unwrap_err();
    assert!(err.contains("direct"), "{err}");
}

#[test]
fn refuses_an_integration_setting_of_a_kind_rustrak_does_not_have_or_with_a_default() {
    for manifest in [
        INTEGRATIONS.replace(r#"kind = "slack""#, r#"kind = "discord""#),
        INTEGRATIONS.replace(
            "key = \"alerts\"\ntype = \"integration\"\nkind = \"slack\"",
            "key = \"alerts\"\ntype = \"integration\"",
        ),
        INTEGRATIONS.replace(
            "key = \"alerts\"\ntype = \"integration\"",
            "key = \"alerts\"\ntype = \"text\"",
        ),
        INTEGRATIONS.replace("kind = \"slack\"\n\n", "kind = \"slack\"\ndefault = 1\n\n"),
        INTEGRATIONS.replace(r#"["email"]"#, r#"["discord"]"#),
    ] {
        assert!(with_integrations(&manifest, vec![]).is_err(), "{manifest}");
    }
}
