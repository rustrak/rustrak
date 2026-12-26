//! `rustrak-plugin.toml`: what a plugin declares about itself.
//!
//! Parsing refuses anything the host could not honour (a misspelled field, a
//! route without a leading slash, a requirement on a permission the plugin
//! never declares) before a byte of the plugin runs.

use std::collections::HashSet;

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

pub use crate::models::rbac::{Action, Scope, is_slug};

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct ManifestError(String);

fn fail<T>(msg: impl Into<String>) -> Result<T, ManifestError> {
    Err(ManifestError(msg.into()))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub plugin: PluginInfo,
    #[serde(default)]
    pub capabilities: Capabilities,
    /// Not in the TOML: read from the code ([`Manifest::read_code`]).
    #[serde(skip)]
    pub routes: Vec<Route>,
    /// Not in the TOML: read from the code, like its routes.
    #[serde(skip)]
    pub tasks: Vec<Task>,
    /// Not in the TOML: read from the code, like its routes.
    #[serde(skip)]
    pub jobs: Vec<JobSpec>,
    /// Not in the TOML: the events its `#[on_event]` handlers take.
    #[serde(skip)]
    pub events: Vec<EventSpec>,
    /// Not in the TOML: read from the code, like its routes.
    #[serde(skip)]
    pub mcp_tools: Vec<McpTool>,
    #[serde(default)]
    pub permissions: Vec<PermissionSpec>,
    /// What the admin can change; Rustrak draws the form.
    #[serde(default)]
    pub settings: Vec<super::settings::SettingSpec>,
    #[serde(default)]
    pub ui: Option<Ui>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: Version,
    pub description: Option<String>,
    /// The Rustrak versions this plugin runs on.
    pub rustrak: VersionReq,
    /// The `rustrak:plugin` world it implements.
    pub world: Version,
    pub repository: Option<String>,
    pub author: Option<String>,
    /// A `@rustrak/ui` icon name, for its card in Settings › Plugins.
    pub icon: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    /// Not in the TOML: whether the code imports its database.
    #[serde(skip)]
    pub sql: bool,
    #[serde(default = "default_storage_mb")]
    pub storage_mb: u32,
    /// The hosts `ctx.fetch` may call: `api.github.com`, `*.example.com`
    /// (its subdomains) or `*` (any). None: no network at all.
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    /// Instance text settings where the admin adds hosts to those, read at
    /// every request.
    #[serde(default)]
    pub host_settings: Vec<String>,
    /// What it may do on Rustrak's own data, `resource:action` from the
    /// permission catalog: one of [`CORE_PERMISSIONS`].
    #[serde(default)]
    pub core: Vec<String>,
    /// The kinds of integration it sends through directly (`direct` in the
    /// WIT): the integrations of them the owner shares, wherever it says.
    #[serde(default)]
    pub direct_integrations: Vec<crate::models::ProviderType>,
    /// Whether it acts on GitHub through the GitHub App.
    #[serde(default)]
    pub github: bool,
    /// Independent of the GitHub App capability.
    #[serde(default)]
    pub gitlab: bool,
}

/// The core permissions a plugin may declare: what `ctx.issues()` checks.
/// Reading the projects it is active in needs none.
pub const CORE_PERMISSIONS: &[&str] = &["issues:read", "issues:update"];

/// The integration interfaces a plugin's code may import: an integration
/// setting's kinds, sending directly, and the GitHub App.
pub const INTEGRATIONS: &[&str] = &[
    "slack",
    "email",
    "webhook",
    "custom_webhook",
    "direct",
    "github",
    "gitlab",
];

impl Capabilities {
    /// Its core permissions, as the catalog names them.
    pub fn core_grants(&self) -> Vec<(crate::models::rbac::Resource, Action)> {
        self.core
            .iter()
            .filter_map(|p| {
                let (resource, action) = p.split_once(':')?;
                Some((
                    crate::models::rbac::Resource::parse(resource)?,
                    Action::parse(action)?,
                ))
            })
            .collect()
    }

    /// Whether it may call any host at all, now or once the admin sets one.
    pub fn network(&self) -> bool {
        !self.allowed_hosts.is_empty() || !self.host_settings.is_empty()
    }
}

impl Default for Capabilities {
    fn default() -> Self {
        Self {
            sql: false,
            storage_mb: default_storage_mb(),
            allowed_hosts: Vec::new(),
            host_settings: Vec::new(),
            core: Vec::new(),
            direct_integrations: Vec::new(),
            github: false,
            gitlab: false,
        }
    }
}

/// A host pattern a plugin may declare: `*`, or a host name or IPv4
/// address, optionally `*.` first for its subdomains. No scheme, port or
/// path: every port and both http and https are allowed.
fn is_host_pattern(pattern: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    let host = pattern.trim_prefix("*.");
    !host.is_empty()
        && host.split('.').all(|label| {
            !label.is_empty() && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// The hosts in a setting: separated by commas, spaces or lines.
pub fn parse_hosts(value: &str) -> Result<Vec<String>, String> {
    value
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|h| !h.is_empty())
        .map(|h| {
            if is_host_pattern(h) {
                Ok(h.to_string())
            } else {
                Err(format!(
                    "{h} is not a host, *.domain or *: no scheme, port or path"
                ))
            }
        })
        .collect()
}

/// Whether `host` is one `patterns` allow, case-insensitively.
pub fn host_allowed(patterns: &[String], host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    patterns.iter().any(|p| {
        let p = p.to_ascii_lowercase();
        match p.strip_prefix("*.") {
            _ if p == "*" => true,
            Some(domain) => host
                .strip_suffix(domain)
                .is_some_and(|sub| sub.len() > 1 && sub.ends_with('.')),
            None => host == p,
        }
    })
}

fn default_storage_mb() -> u32 {
    512
}

/// The largest quota a plugin may declare: 1 TiB, well inside SQLite's page
/// ceiling, so the declared number is the limit.
const MAX_STORAGE_MB: u32 = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    /// Anyone; a project is found by its public key.
    Public,
    /// A signed-in user or an API token.
    User,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub method: Method,
    pub path: String,
    pub auth: Auth,
    pub scope: Scope,
    /// One of the plugin's own permissions, `resource:action`.
    pub requires: Option<String>,
    /// Offered to MCP clients as a tool: `#[post(.., mcp = "..")]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<RouteMcp>,
}

/// What `mcp = ".."` adds to a route's line: the function's name, the
/// description and the JSON Schema of its `Json<T>` body.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteMcp {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Map<String, serde_json::Value>,
}

/// One authenticated JSON POST route, offered on Rustrak's MCP server.
#[derive(Debug, Clone)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    pub route: String,
    pub input_schema: serde_json::Map<String, serde_json::Value>,
    /// Its route requires a `read` permission.
    pub read_only: bool,
}

impl McpTool {
    pub fn schema(
        &self,
        scope: Scope,
    ) -> Result<serde_json::Map<String, serde_json::Value>, &'static str> {
        let schema = self.input_schema.clone();
        if schema.get("type").and_then(serde_json::Value::as_str) != Some("object")
            || !schema.get("properties").is_none_or(|value| {
                value.as_object().is_some_and(|props| {
                    props
                        .values()
                        .all(|schema| schema.is_object() || schema.is_boolean())
                })
            })
            || !schema
                .get("additionalProperties")
                .is_none_or(|value| value.is_boolean() || value.is_object())
            || !schema.get("required").is_none_or(|value| {
                value.as_array().is_some_and(|names| {
                    let mut seen = HashSet::new();
                    names
                        .iter()
                        .all(|name| name.as_str().is_some_and(|name| seen.insert(name)))
                })
            })
        {
            return Err("input schema must describe an object with properties and required keys");
        }
        // A reference could point back at the root, which gains `project_id`.
        // `#[derive(ToolInput)]` writes none.
        if scope == Scope::Project && schema.values().any(refers) {
            return Err("project tool schemas cannot use $ref");
        }
        if scope == Scope::Project
            && (schema
                .get("properties")
                .and_then(serde_json::Value::as_object)
                .is_some_and(|props| props.contains_key("project_id"))
                || schema
                    .get("required")
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|keys| keys.iter().any(|key| key == "project_id")))
        {
            return Err("project_id is supplied by the host for project tools");
        }
        Ok(schema)
    }
}

/// Whether a schema holds a `$ref` or `$dynamicRef` at any depth.
fn refers(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(map) => map
            .iter()
            .any(|(key, value)| key == "$ref" || key == "$dynamicRef" || refers(value)),
        serde_json::Value::Array(items) => items.iter().any(refers),
        _ => false,
    }
}

/// A scheduled task: the function the SDK's `#[task]` names, and when it
/// runs, a five-field crontab read in UTC: written in the code, or the value
/// of one of the plugin's instance text settings, which the admin changes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setting: Option<String>,
}

/// A crontab as a schedule; empty is none, a task turned off.
pub fn crontab(cron: &str) -> Option<crate::models::schedule::Schedule> {
    (!cron.trim().is_empty()).then(|| crate::models::schedule::Schedule::Crontab {
        value: cron.to_string(),
    })
}

/// Why `cron` cannot be a task's schedule, if it cannot. Empty can: off.
pub fn check_crontab(cron: &str) -> Result<(), String> {
    crontab(cron).map_or(Ok(()), |s| s.validate())
}

/// A background job: the function the SDK's `#[job]` names.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobSpec {
    pub name: String,
}

/// A core event the plugin handles, in the version of its data it reads.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventSpec {
    pub kind: String,
    pub version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PermissionSpec {
    pub resource: String,
    pub scope: Scope,
    pub actions: Vec<Action>,
}

/// Places in the dashboard's own pages a plugin's widgets draw into.
pub const ZONES: &[&str] = &[
    "issue.details.after",
    "project.overview.after",
    // In the plugin's own settings, under each project it runs in.
    "plugin.setup",
];

/// What the plugin adds to the dashboard; generated from its `ui/` folder.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ui {
    #[serde(default)]
    pub pages: Vec<UiPage>,
    #[serde(default)]
    pub widgets: Vec<UiWidget>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UiPage {
    /// Under the plugin's own URL: "" is its first page, "funnels/:funnelId" a deeper one.
    pub path: String,
    pub scope: Scope,
    /// Shown in the sidebar of its scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar: Option<Sidebar>,
    /// One of the plugin's permissions, `resource:action`: the page, and its
    /// place in the sidebar, are only for whoever holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Sidebar {
    /// A key of the plugin's messages.
    pub label: String,
    /// A `@rustrak/ui` icon name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UiWidget {
    pub zone: String,
}

impl Ui {
    pub fn is_empty(&self) -> bool {
        self.pages.is_empty() && self.widgets.is_empty()
    }
}

/// A page's path segment: lowercase words, or `:name` for a parameter.
fn is_segment(seg: &str) -> bool {
    match seg.strip_prefix(':') {
        Some(name) => {
            name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && name.chars().all(|c| c.is_ascii_alphanumeric())
        }
        None => {
            !seg.is_empty()
                && seg
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        }
    }
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        let manifest: Manifest = toml::from_str(text).map_err(|e| ManifestError(e.to_string()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Whether this host's version is in the plugin's `rustrak` range.
    pub fn supports_host(&self, host: &Version) -> Result<(), ManifestError> {
        if self.plugin.rustrak.matches(host) {
            return Ok(());
        }
        fail(format!(
            "{} {} needs Rustrak {}, this is {host}",
            self.plugin.id, self.plugin.version, self.plugin.rustrak
        ))
    }

    /// Takes what the code declares, checking its routes against the rest.
    pub fn read_code(&mut self, code: super::inspect::Code) -> Result<(), ManifestError> {
        let mut routes = HashSet::new();
        for route in &code.routes {
            let key = format!("{} {}", route.method.as_str(), route.path);
            if !route.path.starts_with('/') || route.path.contains(['{', '}', '?', '#']) {
                return fail(format!(
                    "route {key}: a path starts with / and has no placeholders"
                ));
            }
            if !routes.insert(key.clone()) {
                return fail(format!("route {key} is declared twice"));
            }
            if let Some(req) = &route.requires {
                if route.auth == Auth::Public {
                    return fail(format!(
                        "route {key}: a public route has nobody signed in, so it cannot require {req}"
                    ));
                }
                self.check_requirement(req)
                    .map_err(|e| ManifestError(format!("route {key}: {e}")))?;
            }
        }
        let mut mcp_tools = vec![];
        for route in &code.routes {
            let Some(mcp) = &route.mcp else { continue };
            let key = format!("{} {}", route.method.as_str(), route.path);
            if route.method != Method::Post || route.auth != Auth::User || route.requires.is_none()
            {
                return fail(format!(
                    "route {key}: an MCP tool is a POST route that requires a permission"
                ));
            }
            if self.plugin.id.len() + mcp.name.len() + "plugin_".len() + "__".len() > 64
                || mcp.name.is_empty()
                || !mcp
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                || mcp_tools.iter().any(|t: &McpTool| t.name == mcp.name)
            {
                return fail(format!("invalid or duplicate MCP tool name {}", mcp.name));
            }
            if mcp.description.trim().is_empty()
                || mcp.description.len() > 8192
                || serde_json::Value::Object(mcp.input_schema.clone())
                    .to_string()
                    .len()
                    > 16384
            {
                return fail(format!(
                    "MCP tool {} needs a description and a bounded input schema",
                    mcp.name
                ));
            }
            let tool = McpTool {
                name: mcp.name.clone(),
                description: mcp.description.clone(),
                route: route.path.clone(),
                input_schema: mcp.input_schema.clone(),
                read_only: route
                    .requires
                    .as_deref()
                    .is_some_and(|r| r.ends_with(":read")),
            };
            tool.schema(route.scope)
                .map_err(|error| ManifestError(format!("MCP tool {}: {error}", tool.name)))?;
            mcp_tools.push(tool);
        }
        if mcp_tools.len() > 32 {
            return fail("a plugin may register at most 32 MCP tools");
        }
        let mut tasks = HashSet::new();
        for task in &code.tasks {
            if !tasks.insert(task.name.as_str()) {
                return fail(format!("task {} is declared twice", task.name));
            }
            self.check_task(task)
                .map_err(|e| ManifestError(format!("task {}: {e}", task.name)))?;
        }
        let mut jobs = HashSet::new();
        for job in &code.jobs {
            if !jobs.insert(job.name.as_str()) {
                return fail(format!("job {} is declared twice", job.name));
            }
        }
        let mut events = HashSet::new();
        for event in &code.events {
            if !events.insert(event.kind.as_str()) {
                return fail(format!("event {} has two handlers", event.kind));
            }
            if !super::events::supports(&event.kind, event.version) {
                return fail(format!(
                    "event {} version {} is not one this Rustrak sends",
                    event.kind, event.version
                ));
            }
        }
        if code.issues && self.capabilities.core.is_empty() {
            return fail(
                "the code calls ctx.issues() but capabilities.core declares no permission for it",
            );
        }
        for kind in &code.integrations {
            let declared = match *kind {
                "github" => self.capabilities.github,
                "gitlab" => self.capabilities.gitlab,
                "direct" => !self.capabilities.direct_integrations.is_empty(),
                _ => self
                    .integration_settings()
                    .any(|(_, k)| k.to_string() == *kind),
            };
            if !declared {
                return fail(format!(
                    "the code sends through {kind} integrations but the manifest declares no {}",
                    match *kind {
                        "github" => "capabilities.github",
                        "gitlab" => "capabilities.gitlab",
                        "direct" => "capabilities.direct_integrations",
                        _ => "integration setting of that kind",
                    }
                ));
            }
        }
        self.mcp_tools = mcp_tools;
        self.routes = code.routes;
        self.tasks = code.tasks;
        self.jobs = code.jobs;
        self.events = code.events;
        self.capabilities.sql = code.sql;
        Ok(())
    }

    fn validate(&self) -> Result<(), ManifestError> {
        let p = &self.plugin;
        if !is_slug(&p.id) {
            return fail(format!(
                "plugin.id {:?} must be 2 to 32 lowercase letters, digits or dashes, starting with a letter",
                p.id
            ));
        }
        // 0 is no limit at all to SQLite (`max_page_count = 0` only reads it).
        if !(1..=MAX_STORAGE_MB).contains(&self.capabilities.storage_mb) {
            return fail(format!(
                "capabilities.storage_mb {} must be 1 to {MAX_STORAGE_MB}",
                self.capabilities.storage_mb
            ));
        }
        if let Some(bad) = self
            .capabilities
            .allowed_hosts
            .iter()
            .find(|h| !is_host_pattern(h))
        {
            return fail(format!(
                "capabilities.allowed_hosts {bad:?} must be a host, *.domain or *: no scheme, port or path"
            ));
        }
        for key in &self.capabilities.host_settings {
            let spec = self.settings.iter().find(|s| &s.key == key);
            let holds = spec.is_some_and(|s| {
                s.scope == super::settings::Scope::Instance
                    && s.kind == super::settings::SettingType::Text
            });
            if !holds {
                return fail(format!(
                    "capabilities.host_settings {key} must be an instance text setting"
                ));
            }
            if let Some(Err(why)) = spec
                .and_then(|s| s.default.as_ref()?.as_str())
                .map(parse_hosts)
            {
                return fail(format!("capabilities.host_settings {key}: {why}"));
            }
        }
        let mut core = HashSet::new();
        for perm in &self.capabilities.core {
            if !CORE_PERMISSIONS.contains(&perm.as_str()) || !core.insert(perm.as_str()) {
                return fail(format!(
                    "capabilities.core {perm:?} must be one of {}, once",
                    CORE_PERMISSIONS.join(", ")
                ));
            }
        }
        if !super::WORLDS.contains(&p.world.to_string().as_str()) {
            return fail(format!(
                "plugin.world {} is not implemented here (supported: {})",
                p.world,
                super::WORLDS.join(", ")
            ));
        }

        super::settings::validate(&self.settings).or_else(|e| fail(format!("settings: {e}")))?;

        let mut resources = HashSet::new();
        for perm in &self.permissions {
            if !is_slug(&perm.resource) {
                return fail(format!(
                    "permissions.resource {:?} is not a slug",
                    perm.resource
                ));
            }
            if perm.actions.is_empty() {
                return fail(format!("permissions {:?} lists no actions", perm.resource));
            }
            if !resources.insert(perm.resource.as_str()) {
                return fail(format!("permissions {:?} is declared twice", perm.resource));
            }
        }

        if let Some(ui) = &self.ui {
            if let Some(w) = ui
                .widgets
                .iter()
                .find(|w| !ZONES.contains(&w.zone.as_str()))
            {
                return fail(format!(
                    "ui.widgets zone {:?} is not one of {}",
                    w.zone,
                    ZONES.join(", ")
                ));
            }
            let mut pages = HashSet::new();
            for page in &ui.pages {
                let ok = page.path.is_empty() || page.path.split('/').all(is_segment);
                if !ok || !pages.insert((page.path.as_str(), page.scope)) {
                    return fail(format!("ui.pages {:?}: a unique lowercase path", page.path));
                }
                if let Some(req) = &page.requires {
                    self.check_requirement(req)?;
                }
            }
        }

        Ok(())
    }

    /// A crontab that parses, or an instance text setting to hold one.
    fn check_task(&self, task: &Task) -> Result<(), String> {
        use super::settings::{Scope as Level, SettingType};
        match (&task.cron, &task.setting) {
            (Some(cron), None) if cron.trim().is_empty() => Err("its crontab is empty".into()),
            (Some(cron), None) => check_crontab(cron),
            (None, Some(key)) => {
                let spec = self
                    .settings
                    .iter()
                    .find(|s| &s.key == key)
                    .ok_or_else(|| format!("setting {key} is not among the plugin's settings"))?;
                if spec.scope != Level::Instance || spec.kind != SettingType::Text {
                    return Err(format!(
                        "setting {key} must be an instance text setting to hold its crontab"
                    ));
                }
                match spec.default.as_ref().and_then(|d| d.as_str()) {
                    Some(cron) => check_crontab(cron).map_err(|e| format!("setting {key}: {e}")),
                    None => Ok(()),
                }
            }
            _ => Err("needs a crontab or a setting, not both".into()),
        }
    }

    /// What the admin approves by installing it: what it may do on Rustrak's
    /// data, the hosts it may call, the events it receives. An update that
    /// asks for more is approved again.
    pub fn asks(&self) -> std::collections::BTreeSet<(&'static str, String)> {
        let c = &self.capabilities;
        let each = |field: &'static str, values: &[String]| {
            values
                .iter()
                .map(move |v| (field, v.clone()))
                .collect::<Vec<_>>()
        };
        // Approved by kind: which integration a setting names is the admin's
        // choice, not the plugin's ask.
        let kinds: Vec<String> = self
            .integration_settings()
            .map(|(_, k)| k.to_string())
            .chain(c.github.then(|| "github".to_string()))
            .chain(c.gitlab.then(|| "gitlab".to_string()))
            .collect();
        let direct: Vec<String> = c
            .direct_integrations
            .iter()
            .map(|k| k.to_string())
            .collect();
        each("capabilities.core", &c.core)
            .into_iter()
            .chain(each("capabilities.integrations", &kinds))
            .chain(each("capabilities.direct_integrations", &direct))
            .chain(each("capabilities.allowed_hosts", &c.allowed_hosts))
            .chain(each("capabilities.host_settings", &c.host_settings))
            // A host setting left unset allows its default's hosts.
            .chain(
                self.settings
                    .iter()
                    .filter(|s| c.host_settings.contains(&s.key))
                    .filter_map(|s| s.default.as_ref()?.as_str())
                    .flat_map(|d| parse_hosts(d).unwrap_or_default())
                    .map(|h| ("capabilities.allowed_hosts", h)),
            )
            .chain(self.events.iter().map(|e| ("events", e.kind.clone())))
            .chain(self.mcp_tools.iter().filter_map(|tool| {
                let route = self
                    .routes
                    .iter()
                    .find(|r| r.method == Method::Post && r.path == tool.route)?;
                let requires = route.requires.as_deref().unwrap_or_default();
                // The permission's own scope too: an upgrade can keep its
                // name and move it from each project to the whole instance.
                let reach = self
                    .permissions
                    .iter()
                    .find(|p| {
                        requires
                            .split_once(':')
                            .is_some_and(|(r, _)| r == p.resource)
                    })
                    .map(|p| format!(" ({:?})", p.scope))
                    .unwrap_or_default();
                Some((
                    "mcp_tools",
                    format!(
                        "{} ({}; {:?}; {}{}; {})",
                        tool.name,
                        route.path,
                        route.scope,
                        requires,
                        reach,
                        if tool.read_only {
                            "read-only"
                        } else {
                            "write-capable"
                        }
                    ),
                ))
            }))
            .collect()
    }

    /// Its integration settings: each key and the kind it takes.
    pub fn integration_settings(
        &self,
    ) -> impl Iterator<Item = (&str, crate::models::ProviderType)> {
        self.settings
            .iter()
            .filter_map(|s| Some((s.key.as_str(), s.integration?)))
    }

    /// The settings that hold a task's crontab.
    pub fn crontab_settings(&self) -> impl Iterator<Item = &str> {
        self.tasks.iter().filter_map(|t| t.setting.as_deref())
    }

    /// `resource:action` must name one of this plugin's permissions.
    fn check_requirement(&self, req: &str) -> Result<(), ManifestError> {
        let declared = req.split_once(':').is_some_and(|(resource, action)| {
            self.permissions.iter().any(|p| {
                p.resource == resource
                    && Action::parse(action).is_some_and(|a| p.actions.contains(&a))
            })
        });
        if declared {
            Ok(())
        } else {
            fail(format!(
                "requires {req} is not among the plugin's [[permissions]]"
            ))
        }
    }
}

#[cfg(test)]
mod mcp_tests {
    use super::*;
    use serde_json::json;

    fn manifest() -> Manifest {
        Manifest::parse(
            r#"
[plugin]
id = "reports"
name = "Reports"
version = "1.0.0"
rustrak = ">=0.39.1"
world = "0.1.4"

[[permissions]]
resource = "report"
scope = "project"
actions = ["read", "update"]
"#,
        )
        .unwrap()
    }

    /// A route's line as `#[post("/query", .., mcp = "..")]` writes it.
    fn code(line: serde_json::Value) -> super::super::inspect::Code {
        let mut route = json!({
            "method": "POST", "path": "/query", "auth": "user", "scope": "project",
            "requires": "report:read",
            "mcp": {"name": "query", "description": "Read the report", "input_schema": {
                "type": "object", "properties": {"filter": {"type": "string"}}, "required": ["filter"]
            }}
        });
        json_patch(&mut route, line);
        super::super::inspect::Code {
            routes: vec![serde_json::from_value(route).unwrap()],
            ..Default::default()
        }
    }

    fn json_patch(target: &mut serde_json::Value, patch: serde_json::Value) {
        match (target, patch) {
            (serde_json::Value::Object(t), serde_json::Value::Object(p)) => {
                for (k, v) in p {
                    json_patch(t.entry(k).or_insert(serde_json::Value::Null), v);
                }
            }
            (t, p) => *t = p,
        }
    }

    fn tool(line: serde_json::Value) -> Result<McpTool, ManifestError> {
        let mut m = manifest();
        m.read_code(code(line))?;
        Ok(m.mcp_tools.remove(0))
    }

    #[test]
    fn a_route_with_mcp_is_a_tool_read_only_when_it_requires_reading() {
        let read = tool(json!({})).unwrap();
        assert_eq!(
            (read.name.as_str(), read.route.as_str(), read.read_only),
            ("query", "/query", true)
        );
        assert!(
            !tool(json!({"requires": "report:update"}))
                .unwrap()
                .read_only
        );
        assert!(manifest().read_code(code(json!({"mcp": null}))).is_ok());
    }

    #[test]
    fn a_tool_is_an_authenticated_post_route_with_a_permission() {
        assert!(tool(json!({"requires": null})).is_err());
        assert!(tool(json!({"auth": "public", "requires": null})).is_err());
        assert!(tool(json!({"method": "GET"})).is_err());
    }

    #[test]
    fn tools_cannot_claim_the_host_project_argument() {
        let claims = json!({"mcp": {"input_schema": {"properties": {"project_id": {}}}}});
        assert!(tool(claims).is_err());
    }

    #[test]
    fn a_project_tool_cannot_refer_back_to_the_schema_the_host_changes() {
        let nested =
            json!({"mcp": {"input_schema": {"properties": {"child": {"items": {"$ref": "#"}}}}}});
        assert!(tool(nested).is_err());
    }

    #[test]
    fn invalid_tool_names_and_schemas_are_refused() {
        for line in [
            json!({"mcp": {"name": "Query"}}),
            json!({"mcp": {"name": "x".repeat(64)}}),
            json!({"mcp": {"description": " "}}),
            json!({"mcp": {"input_schema": {"type": "string"}}}),
            json!({"mcp": {"input_schema": {"required": ["filter", "filter"]}}}),
        ] {
            assert!(tool(line.clone()).is_err(), "{line}");
        }
    }

    #[test]
    fn exposing_a_tool_or_changing_its_access_requires_upgrade_approval() {
        let original = manifest().asks();
        let mut installed = manifest();
        installed.read_code(code(json!({}))).unwrap();
        let read = installed.asks();
        assert!(
            read.difference(&original)
                .any(|(field, _)| *field == "mcp_tools")
        );
        installed
            .read_code(code(json!({"requires": "report:update"})))
            .unwrap();
        assert!(
            installed
                .asks()
                .difference(&read)
                .any(|(field, _)| *field == "mcp_tools")
        );
    }

    #[test]
    fn a_tool_whose_permission_changes_scope_asks_again() {
        let mut project = manifest();
        project.read_code(code(json!({}))).unwrap();
        let mut instance = Manifest::parse(
            r#"
[plugin]
id = "reports"
name = "Reports"
version = "1.0.0"
rustrak = ">=0.39.1"
world = "0.1.4"

[[permissions]]
resource = "report"
scope = "instance"
actions = ["read", "update"]
"#,
        )
        .unwrap();
        instance.read_code(code(json!({}))).unwrap();
        assert!(
            instance
                .asks()
                .difference(&project.asks())
                .any(|(field, _)| *field == "mcp_tools")
        );
    }
}
