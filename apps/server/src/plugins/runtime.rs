//! Runs plugin components: compiles them once and caches the machine code,
//! gives each call a fresh instance with a memory cap and a CPU deadline, and
//! implements the host side of `wit/plugin.wit`.
//!
//! Calls are synchronous and CPU-bound: callers run them on the blocking pool.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use wasmtime::component::{Component, HasData, HasSelf, Linker, Resource, ResourceTable};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder, Trap};
use wasmtime_wasi::clocks::{WasiClocksCtxView, WasiClocksView};
use wasmtime_wasi::p2::bindings::clocks::monotonic_clock;
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

use super::core_api::{CoreAnswer, CoreCall, CoreFailure, CoreSource, Via};
use super::store::{self, PluginDb};

wasmtime::component::bindgen!({ path: "wit", world: "plugin" });

/// The imports of the 0.1.3 world, `issues` and `projects`, and of 0.1.4,
/// the integrations. Their exports are read as `plugin`'s are, looked up by
/// name, so older plugins still load.
mod core_world {
    wasmtime::component::bindgen!({ path: "wit", world: "plugin-with-integrations" });
}

pub(super) use self::core_world::rustrak::plugin::{
    core_types, custom_webhook, direct, email, github, gitlab, integration_types, issues, projects,
    slack, webhook, webhook_types,
};

pub use self::rustrak::plugin::fetch;
use self::rustrak::plugin::{jobs, log as plugin_log, settings, sql};

/// Linear memory one instance may grow to.
pub(super) const MEMORY_LIMIT: usize = 32 << 20;
/// Elements one table may grow to: far above what a compiled plugin's
/// function table holds, far below the gigabytes `table.grow` could take.
const TABLE_LIMIT: usize = 100_000;

/// What one call's instance may grow to: one memory, its tables bounded.
fn limits() -> StoreLimits {
    StoreLimitsBuilder::new()
        .memory_size(MEMORY_LIMIT)
        .memories(1)
        .table_elements(TABLE_LIMIT)
        .build()
}
/// One epoch tick. Deadlines are whole ticks.
const TICK: Duration = Duration::from_millis(10);

#[derive(Debug, thiserror::Error)]
pub enum CallError {
    #[error("the plugin ran past its time budget")]
    Timeout,
    #[error("the plugin crashed: {0}")]
    Trap(String),
}

/// One per process: the engine, the linker, and the ticker that drives
/// every deadline.
pub struct Runtime {
    engine: Engine,
    /// What `engine` was built with: a throwaway engine compiles with it.
    config: Config,
    linker: Linker<Host>,
}

/// A plugin ready to be called: its compiled code and its own database.
pub struct Loaded {
    pre: PluginPre<Host>,
    id: Arc<str>,
    db: Option<Arc<PluginDb>>,
    jobs: Option<JobSink>,
    fetch: Option<FetchSource>,
    /// Where its `issues` and `projects` calls go when nobody is calling
    /// it: the plugin acting alone. Without one, every call is refused.
    core: Option<CoreSource>,
    /// Whether it exports `on-events`, the 0.1.2 world's.
    pub takes_events: bool,
}

impl Loaded {
    /// Where its `fetch.send` goes. Without one, every request is refused.
    pub fn set_fetch(&mut self, source: FetchSource) {
        self.fetch = Some(source);
    }

    /// Where its `issues` and `projects` calls go, acting alone.
    pub fn set_core(&mut self, source: CoreSource) {
        self.core = Some(source);
    }

    /// Where its `jobs.enqueue` goes. Without one, queueing fails.
    pub fn set_jobs(&mut self, sink: JobSink) {
        self.jobs = Some(sink);
    }

    /// Its own database, if it asked for one.
    pub fn db(&self) -> Option<&Arc<PluginDb>> {
        self.db.as_ref()
    }
}

/// The state one call's instance sees.
pub struct Host {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: StoreLimits,
    plugin: Arc<str>,
    db: Option<Arc<PluginDb>>,
    deadline: Instant,
    settings: Option<SettingsSource>,
    /// The project of the call: the one a job it queues runs in.
    project: Option<u64>,
    jobs: Option<JobSink>,
    fetch: Option<FetchSource>,
    core: Option<CoreSource>,
}

/// Sends a plugin's request within the timeout given (the plugin's own,
/// capped by what is left of its call), given its instance settings (JSON):
/// they may add hosts.
pub type FetchSource = Arc<
    dyn Fn(
            fetch::OutgoingRequest,
            Duration,
            &str,
        ) -> Result<fetch::IncomingResponse, fetch::FetchError>
        + Send
        + Sync,
>;

/// A job a plugin queued.
#[derive(Debug, Clone, PartialEq)]
pub struct NewJob {
    pub name: String,
    pub payload: String,
    pub delay_seconds: u32,
    pub project: Option<u64>,
}

/// Takes a job a plugin queues, within the time its call has left, or says
/// why not.
pub type JobSink = Arc<dyn Fn(NewJob, Duration) -> Result<(), String> + Send + Sync>;

/// The plugin's settings as JSON, for the project given or the instance;
/// its integration settings only when the second argument says so: they
/// are the host's to read, never the plugin's.
pub type SettingsSource = Arc<dyn Fn(Option<u64>, bool) -> String + Send + Sync>;

impl WasiView for Host {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl Runtime {
    pub fn new() -> wasmtime::Result<Arc<Self>> {
        let mut config = Config::new();
        config.epoch_interruption(true);
        let engine = Engine::new(&config)?;

        let mut linker = Linker::<Host>::new(&engine);
        // Rust's std imports these; the context behind them is empty.
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
        Plugin::add_to_linker::<Host, HasSelf<Host>>(&mut linker, |h| h)?;
        issues::add_to_linker::<Host, HasSelf<Host>>(&mut linker, |h| h)?;
        projects::add_to_linker::<Host, HasSelf<Host>>(&mut linker, |h| h)?;
        slack::add_to_linker::<Host, HasSelf<Host>>(&mut linker, |h| h)?;
        email::add_to_linker::<Host, HasSelf<Host>>(&mut linker, |h| h)?;
        webhook::add_to_linker::<Host, HasSelf<Host>>(&mut linker, |h| h)?;
        custom_webhook::add_to_linker::<Host, HasSelf<Host>>(&mut linker, |h| h)?;
        direct::add_to_linker::<Host, HasSelf<Host>>(&mut linker, |h| h)?;
        github::add_to_linker::<Host, HasSelf<Host>>(&mut linker, |h| h)?;
        gitlab::add_to_linker::<Host, HasSelf<Host>>(&mut linker, |h| h)?;
        linker.allow_shadowing(true);
        monotonic_clock::add_to_linker::<Host, BoundedClock>(&mut linker, |h| {
            let left = u64::try_from(h.remaining().as_nanos()).unwrap_or(u64::MAX);
            Bounded {
                clocks: h.clocks(),
                left,
            }
        })?;
        linker.allow_shadowing(false);

        let ticker = engine.weak();
        std::thread::Builder::new()
            .name("plugin-epoch".into())
            .spawn(move || {
                while let Some(engine) = ticker.upgrade() {
                    engine.increment_epoch();
                    drop(engine);
                    std::thread::sleep(TICK);
                }
            })?;

        Ok(Arc::new(Self {
            engine,
            config,
            linker,
        }))
    }

    /// Compiles `wasm` to machine code, or reuses what an earlier call left
    /// in `cache_dir`. The cache is named after the component's hash and
    /// rebuilt when this engine cannot load it.
    pub fn load(
        &self,
        id: &str,
        wasm: &[u8],
        cache_dir: &Path,
        db: Option<Arc<PluginDb>>,
    ) -> wasmtime::Result<Loaded> {
        let hash = hex::encode(Sha256::digest(wasm));
        let cache = cache_dir.join(format!("server-{}.cwasm", &hash[..16]));
        // A noexec plugin dir cannot map it: read into memory then.
        // SAFETY: the file is one this host wrote into its own plugin
        // directory; wasmtime checks it was built by a compatible engine and
        // refuses it otherwise, which recompiles below.
        let cached = cache
            .exists()
            .then(|| {
                unsafe { Component::deserialize_file(&self.engine, &cache) }
                    .or_else(|_| unsafe {
                        Component::deserialize(&self.engine, std::fs::read(&cache)?)
                    })
                    .ok()
            })
            .flatten();
        let component = match cached {
            Some(c) => c,
            None => {
                // Compiled by a throwaway engine: wasmtime 48 keeps Cranelift's
                // per-function scratch for as long as its engine lives (~17 MB
                // for Web Traffic; fixed in 49, #14314), so the long-lived one
                // only deserializes. On its own thread, so the garbage it
                // leaves does not pin the pages the plugin's state lands on.
                let code = std::thread::scope(|s| {
                    s.spawn(|| Engine::new(&self.config)?.precompile_component(wasm))
                        .join()
                        .expect("the compile thread")
                })?;
                std::fs::create_dir_all(cache_dir)?;
                let tmp = cache.with_extension("tmp");
                std::fs::write(&tmp, &code)?;
                std::fs::rename(&tmp, &cache)?;
                // From memory: a noexec plugin dir cannot map the file.
                // SAFETY: code compiled just above by an engine with this config.
                unsafe { Component::deserialize(&self.engine, &code) }?
            }
        };
        let takes_events = component.get_export_index(None, "on-events").is_some();
        let pre = PluginPre::new(self.linker.instantiate_pre(&component)?)?;
        Ok(Loaded {
            takes_events,
            pre,
            id: id.into(),
            db,
            jobs: None,
            fetch: None,
            core: None,
        })
    }

    fn store(
        &self,
        plugin: &Loaded,
        budget: Duration,
        settings: Option<SettingsSource>,
        project: Option<u64>,
        core: Option<CoreSource>,
    ) -> Store<Host> {
        let mut store = Store::new(
            &self.engine,
            Host {
                wasi: WasiCtx::builder().build(),
                table: ResourceTable::new(),
                limits: limits(),
                plugin: plugin.id.clone(),
                db: plugin.db.clone(),
                deadline: Instant::now() + budget,
                settings,
                project,
                jobs: plugin.jobs.clone(),
                fetch: plugin.fetch.clone(),
                core,
            },
        );
        store.limiter(|h| &mut h.limits);
        store.set_epoch_deadline((budget.as_millis() / TICK.as_millis()).max(1) as u64);
        store
    }

    /// One HTTP request, on a fresh instance.
    pub fn handle_http(
        &self,
        plugin: &Loaded,
        req: Request,
        budget: Duration,
        settings: SettingsSource,
    ) -> Result<Response, CallError> {
        self.handle_http_as(plugin, req, budget, settings, plugin.core.clone())
    }

    /// [`Runtime::handle_http`], its `issues` and `projects` calls going to
    /// `core`: as the person calling the route.
    pub fn handle_http_as(
        &self,
        plugin: &Loaded,
        req: Request,
        budget: Duration,
        settings: SettingsSource,
        core: Option<CoreSource>,
    ) -> Result<Response, CallError> {
        let mut store = self.store(plugin, budget, Some(settings), req.project_id, core);
        let instance = plugin.pre.instantiate(&mut store).map_err(trap)?;
        instance.call_handle_http(&mut store, &req).map_err(trap)
    }

    /// One run of the scheduled task `name`, for the slot `scheduled_at`
    /// (unix seconds), on a fresh instance. `run-task` is looked up rather
    /// than bound: a 0.1.0 plugin, which has no tasks, does not export it.
    pub fn run_task(
        &self,
        plugin: &Loaded,
        name: &str,
        scheduled_at: i64,
        budget: Duration,
        settings: SettingsSource,
    ) -> Result<Result<(), String>, CallError> {
        let mut store = self.store(plugin, budget, Some(settings), None, plugin.core.clone());
        call_export(plugin, &mut store, "run-task", (name, scheduled_at))
    }

    /// One run of the queued job `name`, on a fresh instance, in the project
    /// it was queued from. Looked up like `run-task`.
    pub fn run_job(
        &self,
        plugin: &Loaded,
        job: &NewJob,
        budget: Duration,
        settings: SettingsSource,
    ) -> Result<Result<(), String>, CallError> {
        let mut store = self.store(
            plugin,
            budget,
            Some(settings),
            job.project,
            plugin.core.clone(),
        );
        call_export(
            plugin,
            &mut store,
            "run-job",
            (job.name.as_str(), job.payload.as_str(), job.project),
        )
    }
}

/// One event, as `on-events` takes it (`events.event` in the WIT).
#[derive(Debug, Clone, wasmtime::component::ComponentType, wasmtime::component::Lower)]
#[component(record)]
pub struct WitEvent {
    pub id: String,
    pub kind: String,
    pub version: u32,
    #[component(name = "project-id")]
    pub project_id: Option<u64>,
    #[component(name = "occurred-at")]
    pub occurred_at: u64,
    pub data: String,
}

impl Runtime {
    /// Hands `events`, all of one project, to the plugin on a fresh
    /// instance: one result per event. Looked up like `run-task`: only a
    /// 0.1.2 plugin exports it.
    pub fn on_events(
        &self,
        plugin: &Loaded,
        events: Vec<WitEvent>,
        budget: Duration,
        settings: SettingsSource,
    ) -> Result<Vec<Result<(), String>>, CallError> {
        let project = events.first().and_then(|e| e.project_id);
        let mut store = self.store(plugin, budget, Some(settings), project, plugin.core.clone());
        let instance = plugin
            .pre
            .instance_pre()
            .instantiate(&mut store)
            .map_err(trap)?;
        let run = instance
            .get_typed_func::<(Vec<WitEvent>,), (Vec<Result<(), String>>,)>(&mut store, "on-events")
            .map_err(|e| CallError::Trap(format!("{e:#}")))?;
        let (outcome,) = run.call(&mut store, (events,)).map_err(trap)?;
        Ok(outcome)
    }
}

/// Calls `name`, an export of the 0.1.1 world that answers
/// `result<_, string>`, on a fresh instance in `store`.
fn call_export<P>(
    plugin: &Loaded,
    store: &mut Store<Host>,
    name: &str,
    params: P,
) -> Result<Result<(), String>, CallError>
where
    P: wasmtime::component::ComponentNamedList + wasmtime::component::Lower + Send + Sync,
{
    let instance = plugin
        .pre
        .instance_pre()
        .instantiate(&mut *store)
        .map_err(trap)?;
    let run = instance
        .get_typed_func::<P, (Result<(), String>,)>(&mut *store, name)
        .map_err(|e| CallError::Trap(format!("{e:#}")))?;
    let (outcome,) = run.call(&mut *store, params).map_err(trap)?;
    Ok(outcome)
}

fn trap(e: wasmtime::Error) -> CallError {
    match e.downcast_ref::<Trap>() {
        Some(Trap::Interrupt) => CallError::Timeout,
        _ => CallError::Trap(format!("{e:#}")),
    }
}

impl Host {
    fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    fn db(&self) -> Result<&PluginDb, sql::SqlError> {
        self.db
            .as_deref()
            .ok_or_else(|| sql::SqlError::Other("the sql capability was not granted".into()))
    }
}

impl self::rustrak::plugin::types::Host for Host {}

/// WASI's monotonic clock, refusing a wait past the call's deadline: epoch
/// interruption only stops wasm code, never a wait in the host, so an hour's
/// sleep would hold a call's turn for the hour. Such a wait times the call
/// out at once; one within the budget runs as asked.
struct Bounded<'a> {
    clocks: WasiClocksCtxView<'a>,
    /// Nanoseconds left of the call's budget.
    left: u64,
}

struct BoundedClock;

impl HasData for BoundedClock {
    type Data<'a> = Bounded<'a>;
}

impl monotonic_clock::Host for Bounded<'_> {
    fn now(&mut self) -> wasmtime::Result<monotonic_clock::Instant> {
        monotonic_clock::Host::now(&mut self.clocks)
    }

    fn resolution(&mut self) -> wasmtime::Result<monotonic_clock::Duration> {
        monotonic_clock::Host::resolution(&mut self.clocks)
    }

    fn subscribe_instant(
        &mut self,
        when: monotonic_clock::Instant,
    ) -> wasmtime::Result<Resource<monotonic_clock::Pollable>> {
        let now = monotonic_clock::Host::now(&mut self.clocks)?;
        self.subscribe_duration(when.saturating_sub(now))
    }

    fn subscribe_duration(
        &mut self,
        duration: monotonic_clock::Duration,
    ) -> wasmtime::Result<Resource<monotonic_clock::Pollable>> {
        if duration > self.left {
            return Err(Trap::Interrupt.into());
        }
        monotonic_clock::Host::subscribe_duration(&mut self.clocks, duration)
    }
}

fn to_store(v: sql::Value) -> store::Value {
    match v {
        sql::Value::Null => store::Value::Null,
        sql::Value::Integer(i) => store::Value::Integer(i),
        sql::Value::Real(f) => store::Value::Real(f),
        sql::Value::Text(s) => store::Value::Text(s),
        sql::Value::Blob(b) => store::Value::Blob(b),
    }
}

fn from_store(v: store::Value) -> sql::Value {
    match v {
        store::Value::Null => sql::Value::Null,
        store::Value::Integer(i) => sql::Value::Integer(i),
        store::Value::Real(f) => sql::Value::Real(f),
        store::Value::Text(s) => sql::Value::Text(s),
        store::Value::Blob(b) => sql::Value::Blob(b),
    }
}

impl From<store::SqlError> for sql::SqlError {
    fn from(e: store::SqlError) -> Self {
        match e {
            store::SqlError::Constraint(m) => sql::SqlError::Constraint(m),
            store::SqlError::DatabaseFull => sql::SqlError::DatabaseFull,
            store::SqlError::Busy => sql::SqlError::Busy,
            store::SqlError::Other(m) => sql::SqlError::Other(m),
        }
    }
}

impl sql::Host for Host {
    fn execute(&mut self, sql: String, params: Vec<sql::Value>) -> Result<u64, sql::SqlError> {
        let params: Vec<_> = params.into_iter().map(to_store).collect();
        Ok(self.db()?.execute(&sql, &params, self.remaining())?)
    }

    fn query(&mut self, sql: String, params: Vec<sql::Value>) -> Result<sql::Rows, sql::SqlError> {
        let params: Vec<_> = params.into_iter().map(to_store).collect();
        let rows = self.db()?.query(&sql, &params, self.remaining())?;
        Ok(sql::Rows {
            columns: rows.columns,
            rows: rows
                .rows
                .into_iter()
                .map(|r| r.into_iter().map(from_store).collect())
                .collect(),
        })
    }

    fn batch(&mut self, statements: Vec<(String, Vec<sql::Value>)>) -> Result<(), sql::SqlError> {
        let statements: Vec<_> = statements
            .into_iter()
            .map(|(s, p)| (s, p.into_iter().map(to_store).collect()))
            .collect();
        Ok(self.db()?.batch(&statements, self.remaining())?)
    }
}

impl settings::Host for Host {
    fn instance(&mut self) -> String {
        self.settings
            .as_ref()
            .map_or_else(|| "{}".into(), |s| s(None, false))
    }

    fn project(&mut self, project_id: u64) -> String {
        self.settings
            .as_ref()
            .map_or_else(|| "{}".into(), |s| s(Some(project_id), false))
    }
}

impl jobs::Host for Host {
    fn enqueue(&mut self, name: String, payload: String, delay_seconds: u32) -> Result<(), String> {
        let sink = self.jobs.as_ref().ok_or("jobs are not available here")?;
        let left = self.remaining();
        sink(
            NewJob {
                name,
                payload,
                delay_seconds,
                project: self.project,
            },
            left,
        )
    }
}

impl fetch::Host for Host {
    fn send(
        &mut self,
        request: fetch::OutgoingRequest,
    ) -> Result<fetch::IncomingResponse, fetch::FetchError> {
        let source = self.fetch.as_ref().ok_or_else(|| {
            fetch::FetchError::NotAllowed("this plugin declares no hosts it may call".into())
        })?;
        let left = self.remaining();
        let timeout = request
            .timeout_ms
            .map_or(left, |ms| left.min(Duration::from_millis(ms.into())));
        if timeout.is_zero() {
            return Err(fetch::FetchError::Timeout);
        }
        let settings = self
            .settings
            .as_ref()
            .map_or_else(|| "{}".into(), |s| s(None, false));
        source(request, timeout, &settings)
    }
}

impl Host {
    /// Runs `call` with what is left of the plugin's call.
    fn run(&self, call: CoreCall) -> Result<CoreAnswer, CoreFailure> {
        let source = self
            .core
            .as_ref()
            .ok_or_else(|| CoreFailure::Other("Rustrak's data is not available here".into()))?;
        let left = self.remaining();
        if left.is_zero() {
            return Err(CoreFailure::Timeout);
        }
        source(call, left)
    }

    /// [`Host::run`], failing as `core-types` says.
    fn core(&self, call: CoreCall) -> Result<CoreAnswer, core_types::CoreError> {
        self.run(call).map_err(|e| match e {
            CoreFailure::NotFound => core_types::CoreError::NotFound,
            CoreFailure::Forbidden => core_types::CoreError::Forbidden,
            CoreFailure::Invalid(m) => core_types::CoreError::Invalid(m),
            CoreFailure::Timeout => core_types::CoreError::Other("the call ran out of time".into()),
            e => core_types::CoreError::Other(e.to_string()),
        })
    }

    /// [`Host::run`], failing as `integration-types` says.
    fn send(&self, call: CoreCall) -> Result<CoreAnswer, integration_types::IntegrationError> {
        use integration_types::{IntegrationError as E, ProviderError};
        self.run(call).map_err(|e| match e {
            CoreFailure::NotFound => E::NotFound,
            CoreFailure::Forbidden => E::Forbidden,
            CoreFailure::NotSet => E::NotSet,
            CoreFailure::Disabled => E::Disabled,
            CoreFailure::Invalid(m) => E::Invalid(m),
            CoreFailure::Provider(status, message) => {
                E::Provider(ProviderError { status, message })
            }
            CoreFailure::Timeout => E::Timeout,
            CoreFailure::Connection(m) => E::Connection(m),
            CoreFailure::Other(m) => E::Other(m),
        })
    }

    fn webhook_sent(
        &self,
        call: CoreCall,
    ) -> Result<webhook_types::WebhookResponse, integration_types::IntegrationError> {
        match self.send(call)? {
            CoreAnswer::Webhook(response) => Ok(response),
            _ => Err(integration_types::IntegrationError::Other(
                "an answer of another kind".into(),
            )),
        }
    }

    /// [`Host::core`], for a call that answers an issue.
    fn core_issue(&self, call: CoreCall) -> Result<core_types::Issue, core_types::CoreError> {
        match self.core(call)? {
            CoreAnswer::Issue(issue) => Ok(issue),
            _ => Err(unexpected()),
        }
    }
}

fn unexpected() -> core_types::CoreError {
    core_types::CoreError::Other("an answer of another kind".into())
}

impl core_types::Host for Host {}

impl issues::Host for Host {
    fn get(&mut self, id: String) -> Result<core_types::Issue, core_types::CoreError> {
        self.core_issue(CoreCall::GetIssue(id))
    }

    fn latest_event(&mut self, id: String) -> Result<Option<issues::Event>, core_types::CoreError> {
        match self.core(CoreCall::LatestEvent(id))? {
            CoreAnswer::Event(event) => Ok(event),
            _ => Err(unexpected()),
        }
    }

    fn list(
        &mut self,
        project_id: i64,
        query: issues::IssueQuery,
    ) -> Result<issues::IssuePage, core_types::CoreError> {
        match self.core(CoreCall::ListIssues(project_id, query))? {
            CoreAnswer::Page(page) => Ok(page),
            _ => Err(unexpected()),
        }
    }

    fn update(
        &mut self,
        id: String,
        changes: issues::Changes,
    ) -> Result<core_types::Issue, core_types::CoreError> {
        self.core_issue(CoreCall::UpdateIssue(id, changes))
    }

    fn assign(
        &mut self,
        id: String,
        email: Option<String>,
    ) -> Result<core_types::Issue, core_types::CoreError> {
        self.core_issue(CoreCall::AssignIssue(id, email))
    }

    fn comment(&mut self, id: String, text: String) -> Result<(), core_types::CoreError> {
        self.core(CoreCall::CommentIssue(id, text)).map(|_| ())
    }
}

impl projects::Host for Host {
    fn list(&mut self) -> Result<Vec<core_types::Project>, core_types::CoreError> {
        match self.core(CoreCall::ListProjects)? {
            CoreAnswer::Projects(projects) => Ok(projects),
            _ => Err(unexpected()),
        }
    }

    fn get(&mut self, id: i64) -> Result<core_types::Project, core_types::CoreError> {
        match self.core(CoreCall::GetProject(id))? {
            CoreAnswer::Project(project) => Ok(project),
            _ => Err(unexpected()),
        }
    }
}

type Sent<T> = Result<T, integration_types::IntegrationError>;

impl integration_types::Host for Host {}
impl webhook_types::Host for Host {}

impl Host {
    /// The integration setting `key`, as it is where the call runs.
    fn setting(&self, key: String) -> Via {
        let value = self.settings.as_ref().and_then(|settings| {
            let mut all: serde_json::Map<String, serde_json::Value> =
                serde_json::from_str(&settings(self.project, true)).ok()?;
            all.remove(&key).filter(|v| !v.is_null())
        });
        Via::Setting(key, value)
    }
}

impl slack::Host for Host {
    fn send(&mut self, setting: String, message: slack::Message) -> Sent<()> {
        let via = self.setting(setting);
        Host::send(self, CoreCall::Slack(via, message)).map(|_| ())
    }
}

impl email::Host for Host {
    fn send(&mut self, setting: String, message: email::Message) -> Sent<()> {
        let via = self.setting(setting);
        Host::send(self, CoreCall::Email(via, message)).map(|_| ())
    }
}

impl webhook::Host for Host {
    fn send(&mut self, setting: String, body: String) -> Sent<webhook_types::WebhookResponse> {
        let via = self.setting(setting);
        self.webhook_sent(CoreCall::Webhook(via, body))
    }
}

impl custom_webhook::Host for Host {
    fn send(&mut self, setting: String, context: String) -> Sent<webhook_types::WebhookResponse> {
        let via = self.setting(setting);
        self.webhook_sent(CoreCall::CustomWebhook(via, context))
    }
}

impl direct::Host for Host {
    fn list(&mut self) -> Sent<Vec<integration_types::Integration>> {
        match self.send(CoreCall::Shared)? {
            CoreAnswer::Integrations(shared) => Ok(shared),
            _ => Err(integration_types::IntegrationError::Other(
                "an answer of another kind".into(),
            )),
        }
    }

    fn slack(
        &mut self,
        integration: u32,
        channel: Option<String>,
        message: slack::Message,
    ) -> Sent<()> {
        let routing = serde_json::json!({ "channel": channel });
        Host::send(
            self,
            CoreCall::Slack(Via::Direct(integration, routing), message),
        )
        .map(|_| ())
    }

    fn email(&mut self, integration: u32, to: Vec<String>, message: email::Message) -> Sent<()> {
        let routing = serde_json::json!({ "recipients": to });
        Host::send(
            self,
            CoreCall::Email(Via::Direct(integration, routing), message),
        )
        .map(|_| ())
    }

    fn webhook(&mut self, integration: u32, body: String) -> Sent<webhook_types::WebhookResponse> {
        let via = Via::Direct(integration, serde_json::json!({}));
        self.webhook_sent(CoreCall::Webhook(via, body))
    }

    fn custom_webhook(
        &mut self,
        integration: u32,
        context: String,
    ) -> Sent<webhook_types::WebhookResponse> {
        let via = Via::Direct(integration, serde_json::json!({}));
        self.webhook_sent(CoreCall::CustomWebhook(via, context))
    }
}

impl github::Host for Host {
    fn repositories(&mut self) -> Sent<Vec<String>> {
        match self.send(CoreCall::GitHubRepositories)? {
            CoreAnswer::Repositories(repos) => Ok(repos),
            _ => Err(integration_types::IntegrationError::Other(
                "an answer of another kind".into(),
            )),
        }
    }

    fn create_issue(
        &mut self,
        issue_id: String,
        issue: github::NewIssue,
    ) -> Sent<github::IssueLink> {
        match self.send(CoreCall::GitHubCreateIssue(issue_id, issue))? {
            CoreAnswer::Links(mut links) if links.len() == 1 => Ok(links.remove(0)),
            _ => Err(integration_types::IntegrationError::Other(
                "an answer of another kind".into(),
            )),
        }
    }

    fn comment(&mut self, issue_id: String, text: String) -> Sent<Vec<github::IssueLink>> {
        match self.send(CoreCall::GitHubComment(issue_id, text))? {
            CoreAnswer::Links(links) => Ok(links),
            _ => Err(integration_types::IntegrationError::Other(
                "an answer of another kind".into(),
            )),
        }
    }
}

impl gitlab::Host for Host {
    fn repositories(&mut self) -> Sent<Vec<String>> {
        match self.send(CoreCall::GitLabRepositories)? {
            CoreAnswer::Repositories(repos) => Ok(repos),
            _ => Err(integration_types::IntegrationError::Other(
                "an answer of another kind".into(),
            )),
        }
    }

    fn create_issue(
        &mut self,
        issue_id: String,
        issue: gitlab::NewIssue,
    ) -> Sent<gitlab::IssueLink> {
        match self.send(CoreCall::GitLabCreateIssue(issue_id, issue))? {
            CoreAnswer::GitLabLinks(mut links) if links.len() == 1 => Ok(links.remove(0)),
            _ => Err(integration_types::IntegrationError::Other(
                "an answer of another kind".into(),
            )),
        }
    }

    fn comment(&mut self, issue_id: String, text: String) -> Sent<Vec<gitlab::IssueLink>> {
        match self.send(CoreCall::GitLabComment(issue_id, text))? {
            CoreAnswer::GitLabLinks(links) => Ok(links),
            _ => Err(integration_types::IntegrationError::Other(
                "an answer of another kind".into(),
            )),
        }
    }
}

impl plugin_log::Host for Host {
    fn write(&mut self, level: plugin_log::Level, message: String) {
        let level = match level {
            plugin_log::Level::Debug => log::Level::Debug,
            plugin_log::Level::Info => log::Level::Info,
            plugin_log::Level::Warn => log::Level::Warn,
            plugin_log::Level::Error => log::Level::Error,
        };
        log::log!(target: "rustrak::plugin", level, "[{}] {message}", self.plugin);
    }
}

#[cfg(test)]
mod tests {
    use wasmtime::ResourceLimiter;

    use super::*;

    #[test]
    fn a_table_cannot_grow_past_its_cap() {
        let mut limits = limits();
        assert!(limits.table_growing(0, TABLE_LIMIT, None).unwrap());
        assert!(!limits.table_growing(0, TABLE_LIMIT + 1, None).unwrap());
    }

    #[test]
    fn memory_cannot_grow_past_its_cap() {
        let mut limits = limits();
        assert!(!limits.memory_growing(0, MEMORY_LIMIT + 1, None).unwrap());
    }
}
