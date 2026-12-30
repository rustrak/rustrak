//! The installed plugins: installing a package, loading them at boot, where
//! each one is active, and running one call on the blocking pool.
//!
//! On disk, under `RUSTRAK_PLUGINS_DIR`:
//!
//! ```text
//! <id>/<version>/plugin.rtp     the verified package, as installed
//! <id>/<version>/server-*.cwasm its compiled code, rebuilt when missing
//! <id>/data.sqlite              the plugin's own database, across versions
//! ```

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::mem::DropGuard;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

use semver::Version;
use sqlx::types::Json;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

use super::events::PluginEvents;
use super::manifest::{Manifest, PermissionSpec, UiPage, UiWidget};
use super::package::Package;
use super::runtime::{
    CallError, JobSink, Loaded, NewJob, Request, Response, Runtime, SettingsSource, WitEvent,
};
use super::settings;
use super::store::PluginDb;
use crate::db::DbPool;
use crate::error::{AppError, AppResult, FieldError, FieldErrorCode};
use crate::models::rbac::{Action, Scope, plugin_key};
use crate::telemetry::{Counters, PluginOutcome};

/// A plugin's own logo, in its package and among its assets.
const LOGO: &str = "logo.svg";
const MAX_LOGO: usize = 256 * 1024;

/// Threads every plugin's calls share. Each holds an allocator heap and
/// wasmtime's per-thread state, so a few beat one pool per Actix worker.
const CALL_THREADS: usize = 4;

/// Where plugin calls run, apart from the workers' own blocking pools.
fn call_pool() -> &'static tokio::runtime::Handle {
    static POOL: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
        tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(CALL_THREADS)
            .thread_name("plugin-call")
            .build()
            .expect("the plugin call pool")
    });
    POOL.handle()
}

/// How long a call waits for a turn before the request gets a 503.
const QUEUE_WAIT: Duration = Duration::from_secs(5);

/// Turns on the pool, across every plugin: one per thread, so no call waits
/// in the pool's own queue, past `QUEUE_WAIT`.
static CALLS: Semaphore = Semaphore::const_new(CALL_THREADS);

/// How long one run of a scheduled task or a job may take, its queries
/// included.
const BACKGROUND_BUDGET: Duration = Duration::from_secs(30);

/// How long a run that holds `BACKGROUND` waits for a turn on the pool.
const BACKGROUND_QUEUE_WAIT: Duration = Duration::from_secs(60);

/// Scheduled tasks and jobs run one at a time, across every plugin, so they
/// never hold more than one of the pool's threads: routes keep the rest.
static BACKGROUND: Semaphore = Semaphore::const_new(1);

/// The largest payload a job is queued with.
const MAX_JOB_PAYLOAD: usize = 64 * 1024;
/// Jobs one plugin may have queued at once: a plugin that queues faster
/// than its jobs run is refused, not left to fill Rustrak's database.
const MAX_QUEUED_JOBS: i64 = 10_000;
/// The longest a job may be delayed.
const MAX_JOB_DELAY: u32 = 30 * 86_400;
/// Runs of one job before it is dropped.
const MAX_JOB_ATTEMPTS: i32 = 3;
/// Due jobs read at once.
const JOB_BATCH: i64 = 100;
/// Events handed to one plugin in one call, at most.
const DELIVERY_BATCH: i64 = 50;
/// How long a delivered event's row stays, in seconds: what keeps a replay
/// from queueing it again.
const DELIVERY_KEPT: i64 = 7 * 86_400;

/// Runs `call` on the pool once one of `turns` frees up within `wait`, and
/// holds it until `call` returns. The call runs inside the caller's runtime,
/// whose timers WASI's clocks sleep on: the pool's own has none.
async fn run_call<R: Send + 'static>(
    turns: &'static Semaphore,
    wait: Duration,
    call: impl FnOnce() -> R + Send + 'static,
) -> AppResult<R> {
    let turn = tokio::time::timeout(wait, turns.acquire())
        .await
        .map_err(|_| AppError::Unavailable("plugins are busy".into()))?
        .map_err(|e| AppError::Internal(e.to_string()))?;
    let caller = tokio::runtime::Handle::current();
    call_pool()
        .spawn_blocking(move || {
            let _turn = turn;
            let _runtime = caller.enter();
            call()
        })
        .await
        .map_err(|e| AppError::Internal(format!("plugin call: {e}")))
}

pub struct Installed {
    pub manifest: Manifest,
    loaded: Loaded,
    /// The dashboard bundle, `ui/` stripped from each path.
    ui_files: HashMap<String, Vec<u8>>,
    /// The package's hash, in the bundle's address: cached for good, the
    /// address has to change whenever the content does, same version or not.
    ui_tag: String,
    readme: BTreeMap<String, String>,
    messages: Map<String, Value>,
    /// Installed from the signed registry, rather than uploaded by hand.
    verified: bool,
    /// What it hands out to anyone (`public/` in its package): a script a
    /// website loads, say.
    public_files: HashMap<String, Vec<u8>>,
    /// The values set for its settings, read from the database at install
    /// and boot and written through: one process per database, so this is
    /// the truth and a call never waits on a query for its settings.
    stored: RwLock<StoredSettings>,
    /// Uninstalled, or replaced by another version: work it had waiting
    /// for its turn does not start.
    retired: std::sync::atomic::AtomicBool,
}

impl Installed {
    fn retire(&self) {
        self.retired
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

#[derive(Debug, Default)]
struct StoredSettings {
    instance: Map<String, Value>,
    projects: HashMap<i32, Map<String, Value>>,
}

/// One plugin's settings at one level, for the form Rustrak draws.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PluginSettingsView {
    /// Set at this level (the instance, or this project). No secrets.
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub values: Map<String, Value>,
    /// What the plugin reads here: this level, then the instance, then the
    /// defaults. No secrets.
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub resolved: Map<String, Value>,
    /// What applies once this level sets nothing: in a project the
    /// instance's value, then the default; for the instance the default.
    /// No secrets.
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub inherited: Map<String, Value>,
    /// Whether each secret is set; their values never leave the server.
    pub secrets: BTreeMap<String, bool>,
    /// Required settings nothing sets yet: the plugin answers 503 until then.
    pub missing: Vec<String>,
}

impl Installed {
    /// A file it hands out to anyone, by its path under `public/`.
    pub fn public_file(&self, path: &str) -> Option<&[u8]> {
        self.public_files.get(path).map(Vec::as_slice)
    }

    /// Its settings as its code reads them: secrets included.
    pub fn settings(&self, project: Option<i32>) -> Map<String, Value> {
        let stored = self.stored.read().expect("settings lock");
        settings::resolve(
            &self.manifest.settings,
            &stored.instance,
            project.and_then(|p| stored.projects.get(&p)),
        )
    }

    fn view(&self, project: Option<i32>) -> PluginSettingsView {
        let specs = &self.manifest.settings;
        let stored = self.stored.read().expect("settings lock");
        let own = match project {
            None => stored.instance.clone(),
            Some(p) => stored.projects.get(&p).cloned().unwrap_or_default(),
        };
        let resolved = settings::resolve(
            specs,
            &stored.instance,
            project.and_then(|p| stored.projects.get(&p)),
        );
        PluginSettingsView {
            values: settings::public(specs, own),
            missing: settings::missing(specs, &resolved),
            resolved: settings::public(specs, resolved),
            inherited: settings::public(
                specs,
                match project {
                    None => settings::resolve(specs, &Map::new(), None),
                    Some(_) => settings::resolve(specs, &stored.instance, None),
                },
            ),
            secrets: specs
                .iter()
                .filter(|s| s.kind == settings::SettingType::Secret)
                .map(|s| (s.key.clone(), stored.instance.contains_key(&s.key)))
                .collect(),
        }
    }

    /// The scope of one of its permissions, if it declares it with `action`.
    pub fn permission_scope(&self, resource: &str, action: Action) -> Option<Scope> {
        self.manifest
            .permissions
            .iter()
            .find(|p| p.resource == resource && p.actions.contains(&action))
            .map(|p| p.scope)
    }

    /// A file of the plugin's dashboard bundle.
    pub fn ui_file(&self, tag: &str, path: &str) -> Option<&[u8]> {
        (tag == self.ui_tag)
            .then(|| self.ui_files.get(path).map(Vec::as_slice))
            .flatten()
    }
}

/// What the dashboard needs to know about one installed plugin.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PluginSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub description: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub author: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub repository: Option<String>,
    /// A `@rustrak/ui` icon name.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub icon: Option<String>,
    /// Its own logo (`logo.svg` in its package), shown instead of `icon`.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub logo: Option<String>,
    /// The address websites and SDKs reach this server at: `PUBLIC_URL`, the
    /// one in every DSN. Its public files are served there, not on the
    /// dashboard's own origin.
    pub public_url: String,
    /// Its page in the catalog, Markdown, by language: English always.
    pub readme: BTreeMap<String, String>,
    /// Whether it keeps its own database.
    pub database: bool,
    /// The permissions it adds to roles.
    pub permissions: Vec<PermissionSpec>,
    /// The hosts it may call (`*.domain` and `*` included); none, no network.
    pub network: Vec<String>,
    /// Its settings where the admin adds hosts it may call.
    pub network_settings: Vec<String>,
    /// The core events it receives (`issue.created`, ...), with their data.
    pub events: Vec<String>,
    /// What it may do on Rustrak's data (`issues:update`, ...), in the
    /// projects it is active in.
    pub core: Vec<String>,
    /// The kinds of integration it sends through directly, wherever it
    /// says: through the ones the owner shares with it.
    pub direct_integrations: Vec<crate::models::ProviderType>,
    /// The integrations the owner shares with it, by id.
    pub shared_integrations: Vec<i32>,
    /// Whether it acts on GitHub through the GitHub App.
    pub github: bool,
    /// Whether the plugin may act on GitLab.
    pub gitlab: bool,
    /// Active in every project, those created later included.
    pub all_projects: bool,
    /// Projects it was turned on in one by one.
    pub projects: Vec<i32>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub ui: Option<PluginUi>,
    /// Installed from the signed registry; `false` for one uploaded by hand.
    pub verified: bool,
    /// What its settings form is drawn from.
    pub settings: Vec<settings::SettingSpec>,
    /// Its texts, by language (`messages/<locale>.json`): they label its
    /// settings and permissions, and its pages.
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub messages: Map<String, Value>,
}

#[derive(Debug, serde::Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PluginUi {
    /// The bundle to load, a script that registers the plugin.
    pub entry: String,
    /// Its stylesheet, when it has one.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub styles: Option<String>,
    pub pages: Vec<UiPage>,
    pub widgets: Vec<UiWidget>,
}

pub struct PluginHost {
    /// Started with the first plugin: an instance without one never pays
    /// for the engine or its epoch ticker.
    runtime: OnceLock<Arc<Runtime>>,
    dir: PathBuf,
    /// [`crate::config::Config::base_url`], handed to every plugin's pages.
    public_url: String,
    host_version: Version,
    installed: RwLock<HashMap<String, Arc<Installed>>>,
    /// Held by every change (install, uninstall, projects, settings) from
    /// its read to its cache update, so two never interleave.
    // One global lock, per-plugin locks if it ever matters.
    writes: tokio::sync::Mutex<()>,
    /// Scheduled tasks started and not finished, as `<plugin>/<task>`: one
    /// process, so this keeps a task from overlapping itself.
    running_tasks: Arc<Mutex<HashSet<String>>>,
    /// Woken when a job is queued, so the worker runs it without waiting
    /// for its next poll.
    jobs_queued: Arc<tokio::sync::Notify>,
    /// Where Rustrak's events are published, and who takes them.
    events: PluginEvents,
    /// The instance's SMTP, which plugins' email integrations fall back on.
    smtp: crate::config::SmtpSettings,
    /// Where what plugins open on GitHub links back to.
    dashboard_url: String,
}

impl PluginHost {
    pub fn new(dir: PathBuf, public_url: String) -> Self {
        Self {
            runtime: OnceLock::new(),
            dir,
            public_url,
            host_version: super::host_version(),
            installed: RwLock::default(),
            writes: tokio::sync::Mutex::default(),
            running_tasks: Arc::default(),
            jobs_queued: Arc::default(),
            events: PluginEvents::default(),
            smtp: crate::config::SmtpSettings::default(),
            dashboard_url: String::new(),
        }
    }

    /// Publishes to `events`, the one the digest and the services share.
    /// What plugins' integrations need of the instance: its SMTP, and the
    /// dashboard's address for links back to it.
    pub fn with_integrations(
        mut self,
        smtp: crate::config::SmtpSettings,
        dashboard_url: String,
    ) -> Self {
        self.smtp = smtp;
        self.dashboard_url = dashboard_url;
        self
    }

    pub fn with_events(mut self, events: PluginEvents) -> Self {
        self.events = events;
        self
    }

    /// Where Rustrak's events are published.
    pub fn events(&self) -> &PluginEvents {
        &self.events
    }

    /// Rebuilds who takes which event where, from the plugins loaded and
    /// the projects each one is active in.
    async fn index_events(&self, pool: &DbPool) -> AppResult<()> {
        let active: Vec<(String, bool)> =
            sqlx::query_as("SELECT id, all_projects FROM plugins WHERE state = 'enabled'")
                .fetch_all(pool)
                .await?;
        let picked: Vec<(String, i32)> =
            sqlx::query_as("SELECT plugin_id, project_id FROM plugin_projects")
                .fetch_all(pool)
                .await?;
        let mut index = super::events::Index::new();
        for (id, all_projects) in active {
            let Some(plugin) = self.get(&id) else {
                continue;
            };
            let plugin_id: Arc<str> = id.as_str().into();
            for event in &plugin.manifest.events {
                index
                    .entry(event.kind.clone())
                    .or_default()
                    .push(super::events::Subscriber {
                        plugin: plugin_id.clone(),
                        all_projects,
                        projects: picked
                            .iter()
                            .filter(|(p, _)| *p == id)
                            .map(|(_, project)| *project)
                            .collect(),
                    });
            }
        }
        self.events.replace(index);
        Ok(())
    }

    fn runtime(&self) -> AppResult<Arc<Runtime>> {
        if let Some(runtime) = self.runtime.get() {
            return Ok(runtime.clone());
        }
        let runtime =
            Runtime::new().map_err(|e| AppError::Internal(format!("plugin runtime: {e:#}")))?;
        Ok(self.runtime.get_or_init(|| runtime).clone())
    }

    pub fn get(&self, id: &str) -> Option<Arc<Installed>> {
        self.installed
            .read()
            .expect("plugins lock")
            .get(id)
            .cloned()
    }

    /// Verifies, migrates, compiles and records a package. Nothing changes
    /// unless every step succeeds; installing an id again replaces it.
    /// Whatever it asks for is approved: for a caller that holds the admin's
    /// approval already.
    pub async fn install(
        &self,
        pool: &DbPool,
        rtp: Vec<u8>,
        source: Source,
    ) -> AppResult<Arc<Installed>> {
        self.install_approving(pool, rtp, source, true).await
    }

    /// [`PluginHost::install`], refusing with a conflict, unless `approved`,
    /// an update that asks for more than the version installed ([`Manifest::asks`]).
    pub async fn install_approving(
        &self,
        pool: &DbPool,
        rtp: Vec<u8>,
        source: Source,
        approved: bool,
    ) -> AppResult<Arc<Installed>> {
        let _write = self.writes.lock().await;
        let asked: HashMap<String, BTreeSet<(&'static str, String)>> = if approved {
            HashMap::new()
        } else {
            // One installed but not running (it failed to start) has nothing
            // approved to compare with: all it asks for is asked again.
            let rows: Vec<(String,)> = sqlx::query_as("SELECT id FROM plugins")
                .fetch_all(pool)
                .await?;
            let installed = self.installed.read().expect("plugins lock");
            rows.into_iter()
                .map(|(id,)| {
                    let asks = installed
                        .get(&id)
                        .map(|p| p.manifest.asks())
                        .unwrap_or_default();
                    (id, asks)
                })
                .collect()
        };
        let installed = {
            let runtime = self.runtime()?;
            let dir = self.dir.clone();
            let host_version = self.host_version.clone();
            tokio::task::spawn_blocking(move || {
                prepare(&runtime, &dir, &host_version, &rtp, source, Some(asked))
            })
            .await
            .map_err(|e| AppError::Internal(format!("plugin install: {e}")))??
        };
        let id = installed.manifest.plugin.id.clone();
        let version = installed.manifest.plugin.version.to_string();
        let path = package_path(&self.dir, &id, &version);
        let tmp = path.with_extension("tmp");
        // The package takes its place only once the row names it. Its
        // migrations, already applied, stay applied if the row fails.
        let recorded = sqlx::query(
            "INSERT INTO plugins (id, version, source) VALUES ($1, $2, $3) \
             ON CONFLICT (id) DO UPDATE SET version = EXCLUDED.version, \
             source = EXCLUDED.source, state = 'enabled', updated_at = CURRENT_TIMESTAMP",
        )
        .bind(&id)
        .bind(&version)
        .bind(source.as_str())
        .execute(pool)
        .await;
        let placed = recorded.is_ok();
        blocking(move || {
            if !placed {
                let _ = std::fs::remove_file(&tmp);
                return Ok(());
            }
            std::fs::rename(&tmp, &path)
                .map_err(|e| AppError::Internal(format!("{}: {e}", path.display())))
        })
        .await?;
        recorded?;
        let installed = self.activate(pool, installed).await?;
        self.index_events(pool).await?;
        // Only once the new version answers: the one it replaced, if any,
        // goes. Its data stays.
        let root = self.dir.join(&id);
        blocking(move || {
            remove_entries(&root, |name| name == version || name.starts_with(DB_FILE))
        })
        .await?;
        Ok(installed)
    }

    /// Reads a prepared plugin's settings and makes it answer.
    async fn activate(&self, pool: &DbPool, mut installed: Installed) -> AppResult<Arc<Installed>> {
        let id = installed.manifest.plugin.id.clone();
        let jobs = installed
            .manifest
            .jobs
            .iter()
            .map(|j| j.name.clone())
            .collect();
        installed.loaded.set_jobs(job_sink(
            pool.clone(),
            id.clone(),
            jobs,
            self.jobs_queued.clone(),
        ));
        let network = &installed.manifest.capabilities;
        if network.network() {
            let source =
                super::fetch::source(network.allowed_hosts.clone(), network.host_settings.clone());
            installed.loaded.set_fetch(source);
        }
        let core = self.core_caller(pool, &installed, None);
        installed.loaded.set_core(super::core_api::source(core));
        *installed.stored.write().expect("settings lock") = load_settings(pool, &id).await?;
        let installed = Arc::new(installed);
        let replaced = self
            .installed
            .write()
            .expect("plugins lock")
            .insert(id, installed.clone());
        if let Some(old) = replaced {
            old.retire();
        }
        Ok(installed)
    }

    /// Loads every enabled plugin. One that fails to load is logged and left
    /// out: a broken plugin never stops the server from starting.
    pub async fn boot(&self, pool: &DbPool) -> AppResult<()> {
        let rows: Vec<(String, String, String)> =
            sqlx::query_as("SELECT id, version, source FROM plugins WHERE state = 'enabled'")
                .fetch_all(pool)
                .await?;
        for (id, version, source) in rows {
            let runtime = self.runtime()?;
            let dir = self.dir.clone();
            let host_version = self.host_version.clone();
            let path = package_path(&dir, &id, &version);
            let source = Source::parse(&source);
            let loaded = tokio::task::spawn_blocking(move || {
                let rtp = std::fs::read(&path)
                    .map_err(|e| AppError::Internal(format!("{}: {e}", path.display())))?;
                prepare(&runtime, &dir, &host_version, &rtp, source, None)
            })
            .await
            .map_err(|e| AppError::Internal(e.to_string()))?;
            match loaded {
                Ok(installed) => {
                    log::info!("plugin {id} {version} loaded");
                    if let Err(e) = self.activate(pool, installed).await {
                        Counters::global().plugin_boot_failed();
                        log::error!("plugin {id} {version} was not activated: {e}");
                    }
                }
                Err(e) => {
                    Counters::global().plugin_boot_failed();
                    log::error!("plugin {id} {version} was not loaded: {e}");
                }
            }
        }
        self.index_events(pool).await
    }

    /// Every installed plugin, as the dashboard sees it.
    pub async fn list(&self, pool: &DbPool) -> AppResult<Vec<PluginSummary>> {
        let rows: Vec<(String, bool)> =
            sqlx::query_as("SELECT id, all_projects FROM plugins ORDER BY id")
                .fetch_all(pool)
                .await?;
        let picked: Vec<(String, i32)> =
            sqlx::query_as("SELECT plugin_id, project_id FROM plugin_projects")
                .fetch_all(pool)
                .await?;
        let shared: Vec<(String, i32)> = sqlx::query_as(
            "SELECT plugin_id, integration_id FROM plugin_integrations ORDER BY integration_id",
        )
        .fetch_all(pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(id, all_projects)| {
                let installed = self.get(&id)?;
                let info = &installed.manifest.plugin;
                let tag = &installed.ui_tag;
                let ui = installed
                    .manifest
                    .ui
                    .as_ref()
                    .filter(|ui| !ui.is_empty())
                    .map(|ui| PluginUi {
                        entry: asset_url(&id, tag, "index.js"),
                        styles: installed
                            .ui_files
                            .contains_key("index.css")
                            .then(|| asset_url(&id, tag, "index.css")),
                        pages: ui.pages.clone(),
                        widgets: ui.widgets.clone(),
                    });
                let manifest = &installed.manifest;
                Some(PluginSummary {
                    name: info.name.clone(),
                    version: info.version.to_string(),
                    description: info.description.clone(),
                    author: info.author.clone(),
                    repository: info.repository.clone(),
                    icon: info.icon.clone(),
                    logo: installed
                        .ui_files
                        .contains_key(LOGO)
                        .then(|| asset_url(&id, tag, LOGO)),
                    public_url: self.public_url.clone(),
                    readme: installed.readme.clone(),
                    verified: installed.verified,
                    settings: installed.manifest.settings.clone(),
                    messages: installed.messages.clone(),
                    database: manifest.capabilities.sql,
                    permissions: manifest.permissions.clone(),
                    network: manifest.capabilities.allowed_hosts.clone(),
                    network_settings: manifest.capabilities.host_settings.clone(),
                    core: manifest.capabilities.core.clone(),
                    direct_integrations: manifest.capabilities.direct_integrations.clone(),
                    shared_integrations: shared
                        .iter()
                        .filter(|(p, _)| *p == id)
                        .map(|(_, integration)| *integration)
                        .collect(),
                    github: manifest.capabilities.github,
                    gitlab: manifest.capabilities.gitlab,
                    events: {
                        let mut kinds: Vec<_> =
                            manifest.events.iter().map(|e| e.kind.clone()).collect();
                        kinds.sort();
                        kinds
                    },
                    all_projects,
                    projects: picked
                        .iter()
                        .filter(|(p, _)| *p == id)
                        .map(|(_, project)| *project)
                        .collect(),
                    ui,
                    id,
                })
            })
            .collect())
    }

    /// One installed plugin, as the dashboard sees it.
    pub async fn summary(&self, pool: &DbPool, id: &str) -> AppResult<PluginSummary> {
        self.list(pool)
            .await?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| not_found(id))
    }

    /// Makes a plugin active in every project, or in the ones it was turned
    /// on in; `projects` replaces that list, `None` keeps it.
    pub async fn set_projects(
        &self,
        pool: &DbPool,
        id: &str,
        all: bool,
        projects: Option<&[i32]>,
    ) -> AppResult<()> {
        let _write = self.writes.lock().await;
        let mut tx = crate::db::begin_write(pool).await?;
        let done =
            sqlx::query("UPDATE plugins SET all_projects = $1 WHERE id = $2 AND state = 'enabled'")
                .bind(all)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        if done.rows_affected() == 0 {
            return Err(not_found(id));
        }
        if let Some(projects) = projects {
            sqlx::query("DELETE FROM plugin_projects WHERE plugin_id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            for project in projects {
                sqlx::query(
                    "INSERT INTO plugin_projects (plugin_id, project_id) \
                     SELECT $1, id FROM projects WHERE id = $2",
                )
                .bind(id)
                .bind(project)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        self.index_events(pool).await
    }

    /// Shares the integration `integration` with the plugin `id`, to send
    /// through directly, or stops sharing it.
    pub async fn share(
        &self,
        pool: &DbPool,
        id: &str,
        integration: i32,
        shared: bool,
    ) -> AppResult<()> {
        let _write = self.writes.lock().await;
        let plugin = self.require(id)?;
        if !shared {
            sqlx::query(
                "DELETE FROM plugin_integrations WHERE plugin_id = $1 AND integration_id = $2",
            )
            .bind(id)
            .bind(integration)
            .execute(pool)
            .await?;
            return Ok(());
        }
        let kind = crate::services::AlertService::get_channel(pool, integration)
            .await?
            .provider_type;
        if !plugin
            .manifest
            .capabilities
            .direct_integrations
            .contains(&kind)
        {
            return Err(AppError::Validation(format!(
                "{id} does not send through {kind} integrations directly"
            )));
        }
        sqlx::query(
            "INSERT INTO plugin_integrations (plugin_id, integration_id) VALUES ($1, $2) \
             ON CONFLICT (plugin_id, integration_id) DO NOTHING",
        )
        .bind(id)
        .bind(integration)
        .execute(pool)
        .await?;
        Ok(())
    }

    /// Removes a plugin: it stops answering at once. Its database stays for a
    /// reinstall unless `purge`.
    pub async fn uninstall(&self, pool: &DbPool, id: &str, purge: bool) -> AppResult<()> {
        let _write = self.writes.lock().await;
        let live = self.get(id).is_some();
        let root = self.dir.join(id);
        let mut tx = crate::db::begin_write(pool).await?;
        // Without purge the row stays, marked: its settings are its data,
        // like its database, and a reinstall finds them.
        let gone = if purge {
            sqlx::query("DELETE FROM plugins WHERE id = $1")
        } else {
            sqlx::query("UPDATE plugins SET state = 'uninstalled', all_projects = FALSE WHERE id = $1 AND state <> 'uninstalled'")
        }
        .bind(id)
        .execute(&mut *tx)
        .await?;
        // A purge whose files outlived its row (a delete that failed) is
        // retried rather than lost.
        if !live && gone.rows_affected() == 0 && !(purge && root.exists()) {
            return Err(not_found(id));
        }
        sqlx::query("DELETE FROM plugin_projects WHERE plugin_id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        // Its queued work goes with it: a reinstall starts from its data.
        sqlx::query("DELETE FROM plugin_jobs WHERE plugin_id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM plugin_deliveries WHERE plugin_id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        if purge {
            // The roles granting its permissions forget them too.
            sqlx::query("DELETE FROM role_permissions WHERE resource LIKE $1")
                .bind(format!("{id}:%"))
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        let removed = self.installed.write().expect("plugins lock").remove(id);
        if let Some(old) = removed {
            old.retire();
        }
        self.index_events(pool).await?;
        blocking(move || {
            remove_entries(&root, |name| !purge && name.starts_with(DB_FILE))?;
            if purge && root.exists() {
                std::fs::remove_dir(&root)
                    .map_err(|e| AppError::Internal(format!("{}: {e}", root.display())))?;
            }
            Ok(())
        })
        .await
    }

    /// Whether a plugin runs in a project.
    pub async fn active_in(pool: &DbPool, id: &str, project_id: i32) -> AppResult<bool> {
        let active: Option<bool> = sqlx::query_scalar(
            "SELECT p.all_projects OR pp.project_id IS NOT NULL FROM plugins p \
             JOIN projects project ON project.id = $2 AND project.deleted_at IS NULL \
             LEFT JOIN plugin_projects pp ON pp.plugin_id = p.id AND pp.project_id = $2 \
             WHERE p.id = $1 AND p.state = 'enabled'",
        )
        .bind(id)
        .bind(project_id)
        .fetch_optional(pool)
        .await?;
        Ok(active.unwrap_or(false))
    }

    /// The version installed of each plugin, by id.
    pub fn installed_versions(&self) -> HashMap<String, String> {
        self.installed
            .read()
            .expect("plugins lock")
            .iter()
            .map(|(id, p)| (id.clone(), p.manifest.plugin.version.to_string()))
            .collect()
    }

    /// The Rustrak version plugins are checked against.
    pub fn host_version(&self) -> &Version {
        &self.host_version
    }

    /// Every installed plugin's permissions, as `<plugin>:<resource>`.
    pub fn permission_catalog(&self) -> Vec<CatalogPluginPermission> {
        let installed = self.installed.read().expect("plugins lock");
        let mut all: Vec<_> = installed
            .values()
            .flat_map(|p| {
                let id = p.manifest.plugin.id.clone();
                let name = p.manifest.plugin.name.clone();
                // `permissions.<resource>.label` (and `.description`) in each
                // of its languages: Roles shows them without loading its UI.
                let text = |resource: &str, part: &str| -> BTreeMap<String, String> {
                    p.messages
                        .iter()
                        .filter_map(|(locale, m)| {
                            let s = m.pointer(&format!("/permissions/{resource}/{part}"))?;
                            Some((locale.clone(), s.as_str()?.to_string()))
                        })
                        .collect()
                };
                p.manifest
                    .permissions
                    .iter()
                    .map(|perm| CatalogPluginPermission {
                        key: plugin_key(&id, &perm.resource),
                        plugin: id.clone(),
                        plugin_name: name.clone(),
                        scope: perm.scope,
                        actions: perm.actions.clone(),
                        label: text(&perm.resource, "label"),
                        description: text(&perm.resource, "description"),
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        all.sort_by(|a, b| a.key.cmp(&b.key));
        all
    }

    /// The scope of a plugin's permission, if an installed plugin declares
    /// it with that action.
    pub fn permission_scope(&self, key: &str, action: Action) -> Option<Scope> {
        let (id, resource) = key.split_once(':')?;
        self.get(id)?.permission_scope(resource, action)
    }

    /// Each installed plugin's data, for the Storage page: its file, its
    /// quota, and its history against the window in `retention` (days by
    /// plugin id).
    pub async fn storage(
        &self,
        retention: &BTreeMap<String, u32>,
    ) -> AppResult<Vec<PluginStorage>> {
        self.report(retention, |_| true).await
    }

    /// `storage` for the plugins `keep` names only: no other database is read.
    async fn report(
        &self,
        retention: &BTreeMap<String, u32>,
        keep: impl Fn(&str) -> bool,
    ) -> AppResult<Vec<PluginStorage>> {
        let plugins: Vec<_> = {
            let installed = self.installed.read().expect("plugins lock");
            let mut all: Vec<_> = installed
                .values()
                .filter(|p| keep(&p.manifest.plugin.id))
                .cloned()
                .collect();
            all.sort_by(|a, b| a.manifest.plugin.id.cmp(&b.manifest.plugin.id));
            all
        };
        if plugins.is_empty() {
            return Ok(Vec::new());
        }
        let dir = self.dir.clone();
        let retention = retention.clone();
        tokio::task::spawn_blocking(move || {
            plugins
                .iter()
                .map(|p| {
                    let id = p.manifest.plugin.id.clone();
                    let days = retention.get(&id).copied();
                    // One plugin's unreadable database leaves the others'
                    // rows on the page: its own history shows empty.
                    let history = match p.loaded.db().map(|db| db.history(days.map(cutoff))) {
                        Some(Ok(history)) => history,
                        Some(Err(e)) => {
                            log::error!("plugin {id}: reading its history: {e}");
                            Vec::new()
                        }
                        None => Vec::new(),
                    };
                    let file = db_path(&dir, &id);
                    let bytes = ["", "-wal"]
                        .iter()
                        .filter_map(|suffix| {
                            std::fs::metadata(format!("{}{suffix}", file.display())).ok()
                        })
                        .map(|m| m.len())
                        .sum();
                    PluginStorage {
                        name: p.manifest.plugin.name.clone(),
                        bytes,
                        quota_bytes: u64::from(p.manifest.capabilities.storage_mb) * 1024 * 1024,
                        retention_days: days,
                        history,
                        id,
                    }
                })
                .collect()
        })
        .await
        .map_err(|e| AppError::Internal(e.to_string()))
    }

    /// The history rows of each plugin older than its window: what clearing
    /// would delete. Only the plugins in `windows` are read.
    pub async fn expired_rows(&self, windows: &BTreeMap<String, u32>) -> AppResult<i64> {
        Ok(self
            .report(windows, |id| windows.contains_key(id))
            .await?
            .iter()
            .flat_map(|p| p.history.iter().map(|h| h.expired))
            .sum())
    }

    /// Clears each plugin's history older than its window; the rows deleted.
    pub async fn forget_expired(&self, retention: &BTreeMap<String, u32>) -> AppResult<i64> {
        let targets: Vec<_> = retention
            .iter()
            .filter_map(|(id, days)| Some((self.get(id)?, *days)))
            .collect();
        tokio::task::spawn_blocking(move || {
            // One plugin's failing database does not keep the others' history
            // from being cleared: each is tried, the failures reported at the end.
            let mut removed = 0;
            let mut failed = Vec::new();
            for (plugin, days) in targets {
                let Some(db) = plugin.loaded.db() else {
                    continue;
                };
                let id = &plugin.manifest.plugin.id;
                match db.forget_before(cutoff(days)) {
                    Ok(n) => removed += n as i64,
                    Err(e) => {
                        log::error!("plugin {id}: clearing its history: {e}");
                        failed.push(id.clone());
                    }
                }
            }
            if failed.is_empty() {
                Ok(removed)
            } else {
                Err(AppError::Internal(format!(
                    "clearing the history of plugin(s) {} failed ({removed} rows cleared elsewhere)",
                    failed.join(", ")
                )))
            }
        })
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?
    }

    /// One plugin's settings at the instance (`None`) or one project.
    pub fn settings_view(&self, id: &str, project: Option<i32>) -> AppResult<PluginSettingsView> {
        Ok(self.require(id)?.view(project))
    }

    fn require(&self, id: &str) -> AppResult<Arc<Installed>> {
        self.get(id).ok_or_else(|| not_found(id))
    }

    /// Writes `patch` into the instance's (`None`) or one project's values,
    /// checked against the plugin's schema: a value sets, `null` clears.
    /// `may_redirect` is whether whoever writes them may send an
    /// integration somewhere other than its own URL, as an alert rule's
    /// channel takes `integrations:update`: its headers go with it.
    pub async fn set_settings(
        &self,
        pool: &DbPool,
        id: &str,
        project: Option<i32>,
        patch: Map<String, Value>,
        may_redirect: bool,
    ) -> AppResult<PluginSettingsView> {
        let _write = self.writes.lock().await;
        let plugin = self.require(id)?;
        let level = if project.is_some() {
            Scope::Project
        } else {
            Scope::Instance
        };
        let mut values = {
            let stored = plugin.stored.read().expect("settings lock");
            match project {
                None => stored.instance.clone(),
                Some(p) => stored.projects.get(&p).cloned().unwrap_or_default(),
            }
        };
        let mut invalid: Vec<(String, String)> = plugin
            .manifest
            .crontab_settings()
            .filter_map(|key| {
                let cron = patch.get(key)?.as_str()?;
                let why = super::manifest::check_crontab(cron).err()?;
                Some((key.to_string(), format!("is not a crontab: {why}")))
            })
            .collect();
        invalid.extend(
            plugin
                .manifest
                .capabilities
                .host_settings
                .iter()
                .filter_map(|key| {
                    let hosts = patch.get(key)?.as_str()?;
                    let why = super::manifest::parse_hosts(hosts).err()?;
                    Some((key.clone(), why))
                }),
        );
        for (key, kind) in plugin.manifest.integration_settings() {
            let Some(value) = patch.get(key).filter(|v| !v.is_null()) else {
                continue;
            };
            // Its shape is the schema's to check, below.
            let Ok(set) =
                serde_json::from_value::<crate::models::AlertRuleChannelInput>(value.clone())
            else {
                continue;
            };
            if let Err(why) = integration_setting(pool, kind, &set, may_redirect).await? {
                invalid.push((key.to_string(), why));
            }
        }
        let applied = if invalid.is_empty() {
            settings::apply(&plugin.manifest.settings, level, &mut values, patch)
        } else {
            Err(invalid)
        };
        applied.map_err(|errors| {
            let (field, why) = &errors[0];
            AppError::Validation(format!("{field} {why}")).with_fields(
                errors
                    .iter()
                    .map(|(f, _)| FieldError::new(f.clone(), FieldErrorCode::Invalid))
                    .collect(),
            )
        })?;
        match project {
            None => {
                let done = sqlx::query("UPDATE plugins SET settings = $1 WHERE id = $2")
                    .bind(Json(&values))
                    .bind(id)
                    .execute(pool)
                    .await?;
                if done.rows_affected() == 0 {
                    return Err(not_found(id));
                }
            }
            Some(p) => {
                sqlx::query(
                    "INSERT INTO plugin_project_settings (plugin_id, project_id, settings) \
                     VALUES ($1, $2, $3) ON CONFLICT (plugin_id, project_id) \
                     DO UPDATE SET settings = EXCLUDED.settings",
                )
                .bind(id)
                .bind(p)
                .bind(Json(&values))
                .execute(pool)
                .await?;
            }
        }
        {
            let mut stored = plugin.stored.write().expect("settings lock");
            match project {
                None => stored.instance = values,
                Some(p) => {
                    stored.projects.insert(p, values);
                }
            }
        }
        Ok(plugin.view(project))
    }

    /// Who `plugin`'s calls on Rustrak's data act for: the plugin alone, or
    /// `person` (who they are and what they may do) through it.
    fn core_caller(
        &self,
        pool: &DbPool,
        plugin: &Installed,
        person: Option<(Option<crate::models::User>, crate::models::rbac::Access)>,
    ) -> super::core_api::Caller {
        super::core_api::Caller {
            pool: pool.clone(),
            plugin: plugin.manifest.plugin.id.as_str().into(),
            grants: plugin.manifest.capabilities.core_grants(),
            gitlab: plugin.manifest.capabilities.gitlab,
            person,
            events: self.events.clone(),
            settings: plugin
                .manifest
                .integration_settings()
                .map(|(key, kind)| (key.to_string(), kind))
                .collect(),
            direct: plugin.manifest.capabilities.direct_integrations.clone(),
            smtp: self.smtp.clone(),
            dashboard_url: self.dashboard_url.clone(),
        }
    }

    /// One HTTP request to a plugin, off the async workers. `person` is who
    /// calls it, on a route that takes a user: its calls on Rustrak's data
    /// are theirs, made through the plugin.
    pub async fn call_http(
        &self,
        pool: &DbPool,
        plugin: Arc<Installed>,
        req: Request,
        budget: Duration,
        person: Option<(Option<crate::models::User>, crate::models::rbac::Access)>,
    ) -> AppResult<Result<Response, CallError>> {
        let project = req.project_id.and_then(|p| i32::try_from(p).ok());
        let missing = settings::missing(&plugin.manifest.settings, &plugin.settings(project));
        if !missing.is_empty() {
            Counters::global().plugin_missing_settings();
            return Err(AppError::Unavailable(format!(
                "plugin {} needs its settings first: {}",
                plugin.manifest.plugin.id,
                missing.join(", ")
            )));
        }
        let runtime = self.runtime()?;
        let call = plugin.clone();
        let settings = settings_source(plugin.clone());
        let core =
            person.map(|p| super::core_api::source(self.core_caller(pool, &plugin, Some(p))));
        let started = Instant::now();
        let result = run_call(&CALLS, QUEUE_WAIT, move || {
            if call.retired.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(not_found(&call.manifest.plugin.id));
            }
            Ok(match core {
                Some(core) => {
                    runtime.handle_http_as(&call.loaded, req, budget, settings, Some(core))
                }
                None => runtime.handle_http(&call.loaded, req, budget, settings),
            })
        })
        .await
        .and_then(|result| result);
        let counters = Counters::global();
        let key = if plugin.verified {
            plugin.manifest.plugin.id.as_str()
        } else {
            "upload"
        };
        match &result {
            Ok(Ok(_)) => counters.plugin_call(key, started.elapsed(), PluginOutcome::Ok),
            Ok(Err(CallError::Timeout)) => {
                counters.plugin_call(key, started.elapsed(), PluginOutcome::Timeout)
            }
            Ok(Err(CallError::Trap(_))) => {
                counters.plugin_call(key, started.elapsed(), PluginOutcome::Trap)
            }
            Err(AppError::Unavailable(_)) => counters.plugin_busy(),
            Err(_) => {}
        }
        result
    }
}

impl PluginHost {
    /// Starts every installed plugin's task whose crontab (UTC) names
    /// `slot`, a whole minute, unless its last run is still going. Each runs
    /// in its own Tokio task; a failure is logged. Returns them by
    /// `<plugin>/<task>`: the scheduler drops the handles, tests await them.
    pub fn run_due_tasks(
        &self,
        slot: chrono::DateTime<chrono::Utc>,
    ) -> Vec<(String, JoinHandle<()>)> {
        // No runtime yet: no plugin was ever loaded.
        let Some(runtime) = self.runtime.get() else {
            return Vec::new();
        };
        let plugins: Vec<_> = self
            .installed
            .read()
            .expect("plugins lock")
            .values()
            .cloned()
            .collect();
        let previous_minute = slot - chrono::Duration::minutes(1);
        let mut started = Vec::new();
        for plugin in plugins {
            let resolved = plugin.settings(None);
            for task in &plugin.manifest.tasks {
                // Written in the code, or read from its setting now, so a
                // change applies from the next minute.
                let cron = task.cron.as_deref().or_else(|| {
                    resolved
                        .get(task.setting.as_deref()?)
                        .and_then(Value::as_str)
                });
                let Some(schedule) = cron.and_then(super::manifest::crontab) else {
                    continue;
                };
                if schedule.next_after(previous_minute, chrono_tz::UTC) != slot {
                    continue;
                }
                let key = format!("{}/{}", plugin.manifest.plugin.id, task.name);
                if !lock(&self.running_tasks).insert(key.clone()) {
                    continue;
                }
                // Takes the task out of the running set however its run ends.
                let set = self.running_tasks.clone();
                let running = DropGuard::new(key.clone(), move |key| {
                    lock(&set).remove(&key);
                });
                let (runtime, plugin, name) = (runtime.clone(), plugin.clone(), task.name.clone());
                let run = tokio::spawn(async move {
                    let _running = running;
                    let id = plugin.manifest.plugin.id.clone();
                    let outcome = run_task(runtime, plugin, name.clone(), slot.timestamp()).await;
                    let failure = match outcome {
                        Ok(Ok(Ok(()))) => return,
                        Ok(Ok(Err(reason))) => reason,
                        Ok(Err(e)) => e.to_string(),
                        Err(e) => e.to_string(),
                    };
                    log::warn!(target: "rustrak::plugin", "[{id}] task {name} failed: {failure}");
                });
                started.push((key, run));
            }
        }
        started
    }
}

impl PluginHost {
    /// Runs the queued jobs due at `now`, one after another, oldest first,
    /// up to a batch: the number run. A job that succeeds is deleted; one
    /// that fails is tried again later, and dropped after its last attempt.
    /// A job whose run is cut short by a restart runs again: at least once.
    pub async fn run_jobs(
        &self,
        pool: &DbPool,
        now: chrono::DateTime<chrono::Utc>,
    ) -> AppResult<usize> {
        let due: Vec<(i64, String, String, String, Option<i32>, i32)> = sqlx::query_as(
            "SELECT id, plugin_id, name, payload, project_id, attempts FROM plugin_jobs \
             WHERE run_at <= $1 ORDER BY run_at, id LIMIT $2",
        )
        .bind(now.timestamp())
        .bind(JOB_BATCH)
        .fetch_all(pool)
        .await?;
        // `now` is the batch's start: a retry waits from when its attempt
        // ends, however long the jobs before it took.
        let started = std::time::Instant::now();
        let at = || now + chrono::Duration::from_std(started.elapsed()).unwrap_or_default();
        let mut ran = 0;
        for (id, plugin_id, name, payload, project, attempts) in due {
            let Some(plugin) = self.get(&plugin_id) else {
                // Its plugin is not loaded (it failed to at boot): later.
                sqlx::query("UPDATE plugin_jobs SET run_at = $2 WHERE id = $1")
                    .bind(id)
                    .bind(at().timestamp() + 60)
                    .execute(pool)
                    .await?;
                continue;
            };
            ran += 1;
            let job = NewJob {
                name,
                payload,
                delay_seconds: 0,
                project: project.and_then(|p| u64::try_from(p).ok()),
            };
            let runtime = self.runtime()?;
            let call = plugin.clone();
            let settings = settings_source(plugin.clone());
            let name = job.name.clone();
            let outcome = background(plugin.clone(), move || {
                runtime.run_job(&call.loaded, &job, BACKGROUND_BUDGET, settings)
            })
            .await;
            let failure = match outcome {
                // Its plugin went while it waited: not an attempt. Gone with
                // an uninstall; after an upgrade, the next batch runs it.
                Ok(None) => continue,
                Ok(Some(Ok(Ok(())))) => None,
                Ok(Some(Ok(Err(reason)))) => Some(reason),
                Ok(Some(Err(e))) => Some(e.to_string()),
                Err(e) => Some(e.to_string()),
            };
            let attempts = attempts + 1;
            match failure {
                Some(why) if attempts < MAX_JOB_ATTEMPTS => {
                    log::warn!(target: "rustrak::plugin", "[{plugin_id}] job {name} failed, attempt {attempts} of {MAX_JOB_ATTEMPTS}: {why}");
                    // One minute, then four: room for whatever it needs to recover.
                    let wait = 60 * 4_i64.pow(attempts as u32 - 1);
                    sqlx::query("UPDATE plugin_jobs SET attempts = $2, run_at = $3 WHERE id = $1")
                        .bind(id)
                        .bind(attempts)
                        .bind(at().timestamp() + wait)
                        .execute(pool)
                        .await?;
                    continue;
                }
                Some(why) => {
                    log::error!(target: "rustrak::plugin", "[{plugin_id}] job {name} dropped after {attempts} attempts: {why}")
                }
                None => {}
            }
            sqlx::query("DELETE FROM plugin_jobs WHERE id = $1")
                .bind(id)
                .execute(pool)
                .await?;
        }
        Ok(ran)
    }

    /// Returns once a job is queued, or after `max`: the worker's wait.
    pub async fn wait_for_jobs(&self, max: Duration) {
        let _ = tokio::time::timeout(max, self.jobs_queued.notified()).await;
    }

    /// Delivers the events due at `now`: up to a batch per plugin, oldest
    /// first, one call per plugin and project, so a slow or broken plugin
    /// only holds back its own. An event the plugin took is done; one it
    /// failed is tried again later, and dropped after its last attempt.
    /// Rows done a week ago go. Returns the events handed over.
    pub async fn deliver_events(
        &self,
        pool: &DbPool,
        now: chrono::DateTime<chrono::Utc>,
    ) -> AppResult<usize> {
        sqlx::query("DELETE FROM plugin_deliveries WHERE done_at < $1")
            .bind(now.timestamp() - DELIVERY_KEPT)
            .execute(pool)
            .await?;
        type Due = (
            i64,
            String,
            String,
            String,
            i32,
            Option<i32>,
            i64,
            String,
            i32,
        );
        let due: Vec<Due> = sqlx::query_as(
            "SELECT id, plugin_id, event_id, kind, version, project_id, occurred_at, data, attempts \
             FROM (SELECT d.*, ROW_NUMBER() OVER \
                   (PARTITION BY plugin_id ORDER BY run_at, id) AS n \
                   FROM plugin_deliveries d WHERE done_at IS NULL AND run_at <= $1) AS due \
             WHERE n <= $2 ORDER BY plugin_id, project_id, run_at, id",
        )
        .bind(now.timestamp())
        .bind(DELIVERY_BATCH)
        .fetch_all(pool)
        .await?;
        let started = std::time::Instant::now();
        let at = || now + chrono::Duration::from_std(started.elapsed()).unwrap_or_default();
        let mut handed = 0;
        // Each plugin's first project, then each one's second...: a plugin
        // with events in many projects waits its turn like the others.
        let mut batches: Vec<(usize, &[Due])> = Vec::new();
        for batch in due.chunk_by(|a, b| a.1 == b.1 && a.5 == b.5) {
            let turn = match batches.last() {
                Some((turn, last)) if last[0].1 == batch[0].1 => turn + 1,
                _ => 0,
            };
            batches.push((turn, batch));
        }
        batches.sort_by_key(|(turn, _)| *turn);
        'batches: for (_, batch) in batches {
            let plugin_id = &batch[0].1;
            let ids: Vec<i64> = batch.iter().map(|d| d.0).collect();
            let Some(plugin) = self.get(plugin_id) else {
                // Not loaded (it failed to at boot): later.
                for id in &ids {
                    sqlx::query("UPDATE plugin_deliveries SET run_at = $2 WHERE id = $1")
                        .bind(id)
                        .bind(at().timestamp() + 60)
                        .execute(pool)
                        .await?;
                }
                continue;
            };
            let events: Vec<WitEvent> = batch
                .iter()
                .map(|d| WitEvent {
                    id: d.2.clone(),
                    kind: d.3.clone(),
                    version: d.4 as u32,
                    project_id: d.5.and_then(|p| u64::try_from(p).ok()),
                    occurred_at: u64::try_from(d.6).unwrap_or(0),
                    data: d.7.clone(),
                })
                .collect();
            handed += events.len();
            let runtime = self.runtime()?;
            let call = |events: Vec<WitEvent>, budget: Duration| {
                let (runtime, call) = (runtime.clone(), plugin.clone());
                let settings = settings_source(plugin.clone());
                background(plugin.clone(), move || {
                    runtime.on_events(&call.loaded, events, budget, settings)
                })
            };
            let outcome = call(events.clone(), BACKGROUND_BUDGET).await;
            let results: Vec<Result<(), String>> = match outcome {
                // A trap ends the whole call, so the events after the one
                // that trapped never ran: give each its own call to find
                // which. Within one call's budget, so a plugin that keeps
                // trapping holds the others back no longer than a call; the
                // events it leaves wait for the next round, not charged.
                Ok(Some(Err(CallError::Trap(_)))) if batch.len() > 1 => {
                    let split = std::time::Instant::now();
                    let mut results = Vec::with_capacity(events.len());
                    for event in events {
                        let left = BACKGROUND_BUDGET.saturating_sub(split.elapsed());
                        if left.is_zero() {
                            break;
                        }
                        results.push(match call(vec![event], left).await {
                            Ok(Some(Ok(mut one))) if one.len() == 1 => one.remove(0),
                            // Out of what was left, not of its own budget.
                            Ok(Some(Err(CallError::Timeout))) => break,
                            Ok(Some(Ok(_))) => Err("no result for the event".into()),
                            Ok(Some(Err(e))) => Err(e.to_string()),
                            // Its plugin went while it waited: not an attempt.
                            Ok(None) => continue 'batches,
                            Err(e) => Err(e.to_string()),
                        });
                    }
                    results
                }
                // Its plugin went while it waited: not an attempt.
                Ok(None) => continue,
                Ok(Some(Ok(results))) if results.len() == batch.len() => results,
                Ok(Some(Ok(results))) => {
                    let why = format!("{} results for {} events", results.len(), batch.len());
                    vec![Err(why); batch.len()]
                }
                Ok(Some(Err(e))) => vec![Err(e.to_string()); batch.len()],
                Err(e) => vec![Err(e.to_string()); batch.len()],
            };
            // Shorter only when the calls one by one ran out of time: the
            // rest are untouched.
            for (d, result) in batch.iter().zip(results) {
                let attempts = d.8 + 1;
                let (run_at, done_at) = match result {
                    Ok(()) => (None, Some(at().timestamp())),
                    Err(why) if attempts < MAX_JOB_ATTEMPTS => {
                        log::warn!(target: "rustrak::plugin", "[{plugin_id}] event {} failed, attempt {attempts} of {MAX_JOB_ATTEMPTS}: {why}", d.2);
                        // One minute, then four, like a job.
                        (
                            Some(at().timestamp() + 60 * 4_i64.pow(attempts as u32 - 1)),
                            None,
                        )
                    }
                    Err(why) => {
                        log::error!(target: "rustrak::plugin", "[{plugin_id}] event {} dropped after {attempts} attempts: {why}", d.2);
                        (None, Some(at().timestamp()))
                    }
                };
                sqlx::query(
                    "UPDATE plugin_deliveries SET attempts = $2, \
                     run_at = COALESCE($3, run_at), done_at = $4 WHERE id = $1",
                )
                .bind(d.0)
                .bind(attempts)
                .bind(run_at)
                .bind(done_at)
                .execute(pool)
                .await?;
            }
        }
        Ok(handed)
    }

    /// Returns once an event is queued, or after `max`: the worker's wait.
    pub async fn wait_for_events(&self, max: Duration) {
        self.events.wait(max).await;
    }
}

/// Where a plugin's `jobs.enqueue` goes: checked here, then stored in
/// `plugin_jobs` before the call goes on, so a queued job survives a
/// restart. Runs on the call's thread, in the caller's runtime.
fn job_sink(
    pool: DbPool,
    plugin: String,
    jobs: HashSet<String>,
    queued: Arc<tokio::sync::Notify>,
) -> JobSink {
    Arc::new(move |job: NewJob, left: Duration| {
        if !jobs.contains(&job.name) {
            return Err(format!("no job {}", job.name));
        }
        if job.payload.len() > MAX_JOB_PAYLOAD {
            return Err(format!(
                "a job's payload is at most {} KB",
                MAX_JOB_PAYLOAD / 1024
            ));
        }
        if job.delay_seconds > MAX_JOB_DELAY {
            return Err("a job is delayed 30 days at most".into());
        }
        let run_at = chrono::Utc::now().timestamp() + i64::from(job.delay_seconds);
        let project = job.project.and_then(|p| i32::try_from(p).ok());
        let stored = tokio::runtime::Handle::current().block_on(tokio::time::timeout(
            left,
            sqlx::query(
                "INSERT INTO plugin_jobs (plugin_id, name, payload, project_id, run_at) \
                 SELECT $1, $2, $3, $4, $5 \
                 WHERE (SELECT count(*) FROM plugin_jobs WHERE plugin_id = $1) < $6 \
                 AND EXISTS (SELECT 1 FROM plugins WHERE id = $1 AND state <> 'uninstalled')",
            )
            .bind(&plugin)
            .bind(&job.name)
            .bind(&job.payload)
            .bind(project)
            .bind(run_at)
            .bind(MAX_QUEUED_JOBS)
            .execute(&pool),
        ));
        let Ok(stored) = stored else {
            return Err(format!(
                "queueing job {}: the call ran out of time",
                job.name
            ));
        };
        match stored {
            // A call still running when its plugin was uninstalled queues
            // nothing: uninstalling dropped its jobs, and must stay so.
            Ok(done) if done.rows_affected() == 0 => Err(format!(
                "the plugin was uninstalled, or its job queue is full: {MAX_QUEUED_JOBS} jobs are waiting"
            )),
            Ok(_) => {
                queued.notify_one();
                Ok(())
            }
            Err(e) => Err(format!("queueing job {}: {e}", job.name)),
        }
    })
}

/// Runs `call` for `plugin` with the background turn, then one on the
/// pool. `None` when the plugin was uninstalled or replaced while it
/// waited for either: the call did not run.
async fn background<R: Send + 'static>(
    plugin: Arc<Installed>,
    call: impl FnOnce() -> R + Send + 'static,
) -> AppResult<Option<R>> {
    let _turn = BACKGROUND
        .acquire()
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?;
    run_call(&CALLS, BACKGROUND_QUEUE_WAIT, move || {
        // Checked once the call holds its thread: nothing retires it after.
        (!plugin.retired.load(std::sync::atomic::Ordering::SeqCst)).then(call)
    })
    .await
}

/// One run of a task, once it has the background turn and one on the pool.
async fn run_task(
    runtime: Arc<Runtime>,
    plugin: Arc<Installed>,
    name: String,
    scheduled_at: i64,
) -> AppResult<Result<Result<(), String>, CallError>> {
    let settings = settings_source(plugin.clone());
    let call = plugin.clone();
    background(call, move || {
        runtime.run_task(
            &plugin.loaded,
            &name,
            scheduled_at,
            BACKGROUND_BUDGET,
            settings,
        )
    })
    .await?
    .ok_or_else(|| AppError::Internal("the plugin was uninstalled or replaced".into()))
}

/// The set is plain data; a panic while it was held leaves nothing torn.
fn lock(set: &Mutex<HashSet<String>>) -> std::sync::MutexGuard<'_, HashSet<String>> {
    set.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs filesystem work on the blocking pool.
async fn blocking(f: impl FnOnce() -> AppResult<()> + Send + 'static) -> AppResult<()> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?
}

/// Now minus `days`, in unix seconds.
fn cutoff(days: u32) -> i64 {
    chrono::Utc::now().timestamp() - i64::from(days) * 86_400
}

/// One plugin's data, in the Storage page.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PluginStorage {
    pub id: String,
    pub name: String,
    /// Its SQLite file, write-ahead log included.
    pub bytes: u64,
    pub quota_bytes: u64,
    /// The admin's window for its history; `null` keeps everything.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub retention_days: Option<u32>,
    /// Its tables with `created_at`, the ones retention clears.
    pub history: Vec<super::store::HistoryTable>,
}

/// One permission a plugin adds, in the catalog Roles is built from.
#[derive(Debug, serde::Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CatalogPluginPermission {
    /// `<plugin>:<resource>`, as roles store it.
    pub key: String,
    pub plugin: String,
    pub plugin_name: String,
    pub scope: Scope,
    pub actions: Vec<Action>,
    /// By language.
    pub label: BTreeMap<String, String>,
    /// By language.
    pub description: BTreeMap<String, String>,
}

/// What the plugin's `settings` interface answers: its values as JSON,
/// without its integration settings unless the host asks.
fn settings_source(plugin: Arc<Installed>) -> SettingsSource {
    Arc::new(move |project: Option<u64>, integrations: bool| {
        let project = project.and_then(|p| i32::try_from(p).ok());
        let mut values = plugin.settings(project);
        if !integrations {
            for (key, _) in plugin.manifest.integration_settings() {
                values.remove(key);
            }
        }
        Value::Object(values).to_string()
    })
}

/// The values set for a plugin's settings, from the database.
async fn load_settings(pool: &DbPool, id: &str) -> AppResult<StoredSettings> {
    let instance: Option<(Json<Map<String, Value>>,)> =
        sqlx::query_as("SELECT settings FROM plugins WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    let projects: Vec<(i32, Json<Map<String, Value>>)> = sqlx::query_as(
        "SELECT project_id, settings FROM plugin_project_settings WHERE plugin_id = $1",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok(StoredSettings {
        instance: instance.map(|(v,)| v.0).unwrap_or_default(),
        projects: projects.into_iter().map(|(p, v)| (p, v.0)).collect(),
    })
}

fn package_path(dir: &Path, id: &str, version: &str) -> PathBuf {
    dir.join(id).join(version).join("plugin.rtp")
}

/// Everything installing and booting share, off the async workers: verify
/// the package, check this host can run it, open and migrate its database,
/// compile it. Installing, the package is also written, as `plugin.tmp`,
/// for `install` to put in place, and refused if it asks for more than
/// `approved` holds for its id: what the installed versions ask for, those
/// not approved again.
fn prepare(
    runtime: &Runtime,
    dir: &Path,
    host_version: &Version,
    rtp: &[u8],
    source: Source,
    approved: Option<HashMap<String, BTreeSet<(&'static str, String)>>>,
) -> AppResult<Installed> {
    let write = approved.is_some();
    let package = Package::read(rtp).map_err(|e| AppError::Validation(e.to_string()))?;
    let mut manifest = package.manifest;
    manifest
        .supports_host(host_version)
        .map_err(|e| AppError::Validation(e.to_string()))?;
    let id = manifest.plugin.id.clone();
    let version = manifest.plugin.version.to_string();

    // Everything that can refuse the package, before anything is written.
    let mut messages = Map::new();
    for (path, bytes) in &package.files {
        let Some(file) = path.strip_prefix("messages/") else {
            continue;
        };
        let Some(locale) = file.strip_suffix(".json") else {
            return Err(AppError::Validation(format!(
                "{path}: messages are JSON files"
            )));
        };
        let texts: Value = serde_json::from_slice(bytes)
            .map_err(|e| AppError::Validation(format!("{path} is not valid JSON: {e}")))?;
        messages.insert(locale.to_string(), texts);
    }
    if package
        .files
        .get(LOGO)
        .is_some_and(|logo| logo.len() > MAX_LOGO)
    {
        return Err(AppError::Validation(format!(
            "plugin {id}: logo.svg is over {} KB",
            MAX_LOGO / 1024
        )));
    }

    // Its routes and database come from the code, read without running it.
    let code = super::inspect::inspect(&package.wasm)
        .map_err(|e| AppError::Validation(format!("plugin {id}: {e}")))?;
    manifest
        .read_code(code)
        .map_err(|e| AppError::Validation(format!("plugin {id}: {e}")))?;
    if let Some(before) = approved.as_ref().and_then(|a| a.get(&id)) {
        let more: Vec<_> = manifest.asks().difference(before).cloned().collect();
        if !more.is_empty() {
            let listed: Vec<&str> = more.iter().map(|(_, v)| v.as_str()).collect();
            return Err(AppError::Conflict(format!(
                "plugin {id} {version} asks for what was not approved: {}. Install it again approving it.",
                listed.join(", ")
            ))
            .with_fields(
                more.into_iter()
                    .map(|(field, value)| crate::error::FieldError::custom(field, value))
                    // The version approving applies to.
                    .chain([crate::error::FieldError::custom(
                        "plugin.version",
                        version.to_string(),
                    )])
                    .collect(),
            ));
        }
    }

    let root = dir.join(&id);
    let version_dir = root.join(&version);
    // What this install creates, so a refusal below takes it back: never
    // an installed plugin's own folder or its data.
    let (new_root, new_version) = (!root.exists(), !version_dir.exists());
    std::fs::create_dir_all(&version_dir)
        .map_err(|e| AppError::Internal(format!("{}: {e}", version_dir.display())))?;

    let opened = (|| {
        let db = if manifest.capabilities.sql {
            let db = PluginDb::open(&db_path(dir, &id), manifest.capabilities.storage_mb)
                .map_err(|e| AppError::Internal(format!("plugin {id} database: {e}")))?;
            Some(Arc::new(db))
        } else {
            None
        };

        // Compile first: a component that does not load must not leave its
        // migrations applied.
        let loaded = runtime
            .load(&id, &package.wasm, &version_dir, db.clone())
            .map_err(|e| AppError::Validation(format!("plugin {id} does not load: {e:#}")))?;
        if !manifest.events.is_empty() && !loaded.takes_events {
            return Err(AppError::Validation(format!(
                "plugin {id} handles events but does not export on-events"
            )));
        }

        if let Some(db) = &db {
            db.migrate(&package.migrations)
                .map_err(|e| AppError::Validation(format!("plugin {id}: {e}")))?;
        }

        if write {
            // Beside its final name: `install` renames it once the row is in.
            let tmp = package_path(dir, &id, &version).with_extension("tmp");
            std::fs::write(&tmp, rtp)
                .map_err(|e| AppError::Internal(format!("{}: {e}", tmp.display())))?;
        }
        Ok(loaded)
    })();
    let loaded = match opened {
        Ok(loaded) => loaded,
        Err(e) => {
            let created = if new_root { &root } else { &version_dir };
            if (new_root || new_version)
                && let Err(rm) = std::fs::remove_dir_all(created)
            {
                log::error!("{}: {rm}", created.display());
            }
            return Err(e);
        }
    };
    let mut ui_files: HashMap<String, Vec<u8>> = package
        .files
        .iter()
        .filter_map(|(path, bytes)| Some((path.strip_prefix("ui/")?.to_string(), bytes.clone())))
        .collect();
    // Served beside its UI, under the same cached address.
    if let Some(logo) = package.files.get(LOGO) {
        ui_files.insert(LOGO.to_string(), logo.clone());
    }
    Ok(Installed {
        manifest,
        loaded,
        ui_files,
        ui_tag: hex::encode(&Sha256::digest(rtp)[..8]),
        readme: package.readme,
        messages,
        verified: source == Source::Registry,
        public_files: package
            .files
            .iter()
            .filter_map(|(path, bytes)| {
                Some((path.strip_prefix("public/")?.to_string(), bytes.clone()))
            })
            .collect(),
        stored: RwLock::default(),
        retired: Default::default(),
    })
}

/// Where a package came from: the signed registry is what "verified" means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Upload,
    Registry,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Source::Upload => "upload",
            Source::Registry => "registry",
        }
    }

    fn parse(s: &str) -> Self {
        if s == "registry" {
            Source::Registry
        } else {
            Source::Upload
        }
    }
}

const DB_FILE: &str = "data.sqlite";

/// Removes what is in `root` but what `keep` names; nothing when it is absent.
fn remove_entries(root: &Path, keep: impl Fn(&str) -> bool) -> AppResult<()> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(AppError::Internal(format!("{}: {e}", root.display()))),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if keep(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let removed = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        removed.map_err(|e| AppError::Internal(format!("{}: {e}", path.display())))?;
    }
    Ok(())
}

/// A plugin's own database, kept across versions.
fn db_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(id).join(DB_FILE)
}

/// Where the dashboard loads one of a plugin's assets, under the package's
/// hash so a new package is a new address. Served by `routes::plugins`.
fn asset_url(id: &str, tag: &str, file: &str) -> String {
    format!("/api/plugin-assets/{id}/{tag}/{file}")
}

fn not_found(id: &str) -> AppError {
    AppError::NotFound(format!("Plugin {id} not found"))
}

/// Why `set` cannot be the value of an integration setting of `kind`, if it
/// cannot: no such integration, one of another kind, or routing it cannot
/// send with, as an alert rule's channel.
async fn integration_setting(
    pool: &DbPool,
    kind: crate::models::ProviderType,
    set: &crate::models::AlertRuleChannelInput,
    may_redirect: bool,
) -> AppResult<Result<(), String>> {
    let integration =
        match crate::services::AlertService::get_channel(pool, set.integration_id).await {
            Ok(i) => i,
            Err(AppError::NotFound(_)) => {
                return Ok(Err(format!("names no integration {}", set.integration_id)));
            }
            Err(e) => return Err(e),
        };
    if integration.provider_type != kind {
        return Ok(Err(format!(
            "takes {kind} integrations, not {}",
            integration.provider_type
        )));
    }
    let url = set.routing_override.get("url").and_then(Value::as_str);
    if !may_redirect && url.is_some() && url != integration.credentials["url"].as_str() {
        return Err(AppError::Forbidden(
            "Sending an integration to another URL takes integrations:update".into(),
        ));
    }
    Ok(crate::routes::alerts::validate_routing_override(
        kind,
        &integration.credentials,
        &set.routing_override,
    )
    .map_err(|e| match e {
        AppError::Validation(why) => why,
        e => e.to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Mutex;

    use super::*;

    #[tokio::test]
    async fn a_call_sleeps_on_the_callers_timers() {
        static TURNS: Semaphore = Semaphore::const_new(1);
        run_call(&TURNS, QUEUE_WAIT, || {
            tokio::runtime::Handle::current().block_on(tokio::time::sleep(Duration::from_millis(5)))
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_call_holds_its_turn_until_it_returns() {
        static TURNS: Semaphore = Semaphore::const_new(1);
        let (started, running) = std::sync::mpsc::channel();
        let (finish, finished) = std::sync::mpsc::channel::<()>();
        let call = tokio::spawn(run_call(&TURNS, QUEUE_WAIT, move || {
            started.send(()).unwrap();
            finished.recv().unwrap();
        }));
        tokio::task::spawn_blocking(move || running.recv().unwrap())
            .await
            .unwrap();
        assert_eq!(TURNS.available_permits(), 0);
        finish.send(()).unwrap();
        call.await.unwrap().unwrap();
        assert_eq!(TURNS.available_permits(), 1);
    }

    #[tokio::test]
    async fn a_call_with_no_turn_in_time_is_turned_away() {
        static TURNS: Semaphore = Semaphore::const_new(1);
        let _taken = TURNS.acquire().await.unwrap();
        let refused = run_call(&TURNS, Duration::from_millis(10), || ()).await;
        assert!(matches!(refused, Err(AppError::Unavailable(_))));
    }

    #[test]
    fn the_runtime_starts_with_the_first_plugin_only() {
        let dir = tempfile::tempdir().unwrap();
        let host = PluginHost::new(dir.path().into(), String::new());
        assert!(host.runtime.get().is_none());
        host.runtime().unwrap();
        assert!(host.runtime.get().is_some());
    }

    #[tokio::test]
    async fn every_plugin_call_shares_a_few_threads() {
        let threads = Arc::new(Mutex::new(HashSet::new()));
        let calls: Vec<_> = (0..4 * CALL_THREADS)
            .map(|_| {
                let threads = threads.clone();
                call_pool().spawn_blocking(move || {
                    threads.lock().unwrap().insert(std::thread::current().id());
                    std::thread::sleep(Duration::from_millis(20));
                })
            })
            .collect();
        for call in calls {
            call.await.unwrap();
        }
        assert_eq!(threads.lock().unwrap().len(), CALL_THREADS);
    }
}
