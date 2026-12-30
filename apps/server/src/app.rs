//! How the server is put together: the shared state, the HTTP app and the
//! background workers. `main` and the tests both build the server from here.

use std::sync::Arc;
use std::time::Duration;

use actix_session::SessionMiddleware;
use actix_web::body::MessageBody;
use actix_web::dev::{ServiceFactory, ServiceRequest, ServiceResponse};
use actix_web::{App, middleware, web};

use crate::auth::{OidcService, OidcState};
use crate::config::Config;
use crate::db::DbPool;
use crate::digest::processors::Processors;
use crate::digest::session_aggregator::SessionAggregator;
use crate::middleware::base_path::{BasePath, base_path};
use crate::plugins::host::PluginHost;
use crate::routes::dashboard::Dashboard;
use crate::routes::metrics::MetricsEndpoint;
use crate::scheduler::engine::Scheduler;
use crate::scheduler::jobs::{
    AutoResolveJob, EscalatingForecastJob, ExpiredSnoozesJob, MetricMonitorJob, MonitorSweepJob,
    PayloadDictionaryJob, PluginTasksJob, ReplayCompactionJob, ReplayFileSweepJob, SessionPurgeJob,
    StorageCleanupJob, UptimeCheckJob,
};
use crate::services::oauth::{ClientMetadataSource, HttpClientMetadata};
use crate::services::sourcemap::{DbSourceMapProvider, SourceMapProvider};
use crate::services::sourcemap_store::{LocalSourceMapStore, SourceMapStore};
use crate::services::{AlertService, CleanupJob, LoginLimiter, ProjectDeletions, TwoFactorLimiter};
use crate::telemetry::{self, Counters, Reporter, TelemetryStatus};
use crate::workers::sourcemap_assembly::{AssemblyQueue, AssemblyWorker};
use crate::workers::supervise;

/// The session cookie's name. The OpenAPI spec documents it too.
pub const SESSION_COOKIE: &str = "rustrak_session";

/// Everything the handlers and workers share, built once per process.
/// Every field is public so a test can swap one before building the app.
#[derive(Clone)]
pub struct AppState {
    pub config: web::Data<Config>,
    pub pool: web::Data<DbPool>,
    pub oidc: web::Data<OidcState>,
    pub sourcemap_store: web::Data<Arc<dyn SourceMapStore>>,
    pub sourcemap_provider: web::Data<Arc<dyn SourceMapProvider>>,
    pub assembly_queue: web::Data<AssemblyQueue>,
    pub session_aggregator: Arc<SessionAggregator>,
    pub processors: web::Data<Processors>,
    /// One for the process, so a second cleanup is refused whichever worker
    /// takes the request.
    pub cleanup_job: web::Data<CleanupJob>,
    pub project_deletions: web::Data<ProjectDeletions>,
    pub login_limiter: web::Data<LoginLimiter>,
    pub two_factor_limiter: web::Data<TwoFactorLimiter>,
    pub telemetry_reporter: web::Data<Arc<Reporter>>,
    pub telemetry_status: web::Data<TelemetryStatus>,
    pub metrics: web::Data<MetricsEndpoint>,
    pub client_metadata: web::Data<Arc<dyn ClientMetadataSource>>,
    /// Installed plugins. Empty until [`PluginHost::boot`] or an install.
    pub plugins: web::Data<PluginHost>,
    /// The signed index of published plugins.
    pub registry: web::Data<crate::plugins::registry::Registry>,
    /// Sends envelopes on to the Sentry a project names (#714).
    pub forwarder: web::Data<crate::ingest::forward::Forwarder>,
    /// The compiled dashboard, if one was shipped alongside the binary.
    /// Detected once: `HttpServer::new` builds the app once per worker, and a
    /// directory appearing halfway through would split the server.
    pub dashboard: Option<Dashboard>,
    base_path: BasePath,
    #[cfg(feature = "openapi")]
    openapi: utoipa::openapi::OpenApi,
    #[cfg(feature = "openapi")]
    openapi_json: web::Data<String>,
}

impl AppState {
    /// Prepares the ingest directory and takes SSO's settings; the provider
    /// is discovered afterwards, in [`AppState::spawn_oidc_discovery`], so a
    /// provider that is unreachable at boot cannot stop error ingest.
    pub async fn build(config: Config, pool: DbPool) -> std::io::Result<Self> {
        crate::ingest::prepare_ingest_dir(&config.ingest_dir)
            .await
            .map_err(|e| std::io::Error::other(format!("Ingest directory error: {e}")))?;

        let oidc = match config.oidc.clone() {
            Some(settings) => {
                // A malformed or cleartext issuer would never succeed on a
                // retry, so it stays a startup error; only the network is
                // allowed to fail and be retried.
                OidcService::validate_config(&settings).map_err(|e| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("OIDC configuration error: {e}"),
                    )
                })?;
                if settings.admits_any_provider_account() {
                    log::warn!(
                        "OIDC_AUTO_PROVISION is on with no OIDC_ALLOWED_DOMAINS: anyone with an account at {} can sign in",
                        settings.issuer_url
                    );
                }
                OidcState::configured(settings)
            }
            None => OidcState::disabled(),
        };

        let sourcemap_store: Arc<dyn SourceMapStore> =
            Arc::new(LocalSourceMapStore::new(&config.sourcemap_storage_path));
        let sourcemap_provider: Arc<dyn SourceMapProvider> = Arc::new(
            DbSourceMapProvider::new(pool.clone(), Arc::clone(&sourcemap_store))
                .with_cache_budget(config.sourcemap_cache_bytes),
        );
        let session_aggregator = SessionAggregator::new(
            pool.clone(),
            config.session_flush_interval_secs,
            config.session_cardinality_cap,
        );
        let plugin_events = crate::plugins::events::PluginEvents::new(
            config.public_dashboard_url().map(str::to_string),
        );
        let processors = Processors::new(
            &config,
            Arc::clone(&sourcemap_provider),
            session_aggregator.clone(),
        )
        .with_plugin_events(plugin_events.clone());
        // A backlog a previous process left in the spool is pending from the
        // first request on; the recovery worker digests it later. Only file
        // names are read: the filter sees each event's identity before its
        // file is opened, and declining every one lists nothing.
        crate::ingest::storage::list_pending_event_metadata_except(
            &config.ingest_dir,
            |project_id, event_id| {
                processors.errors.pending().insert(project_id, event_id);
                true
            },
        )
        .await
        .map_err(|e| std::io::Error::other(format!("Ingest directory error: {e}")))?;

        let dashboard = Dashboard::from_config(&config.dashboard).map(|dashboard| {
            match config.public_dashboard_url().and_then(base_path) {
                Some(base) => dashboard.under(&base),
                None => dashboard,
            }
        });
        let telemetry_status =
            match telemetry::decide(&config.telemetry, telemetry::posthog::compiled_key()) {
                Ok(()) => TelemetryStatus::Enabled {
                    sink: telemetry::posthog::SINK_NAME,
                },
                Err(why) => TelemetryStatus::Disabled(why),
            };
        let telemetry_reporter = Arc::new(Reporter::new(
            pool.clone(),
            Arc::new(telemetry::posthog::PostHogSink::new(
                telemetry::posthog::ENDPOINT,
                telemetry::posthog::compiled_key().unwrap_or_default(),
            )),
            Counters::global(),
            telemetry::Context {
                dashboard_served: dashboard.is_some(),
                config: telemetry::ConfigFacts {
                    ssl_proxy: config.security.ssl_proxy,
                    public_url_set: config.public_url.is_some(),
                    smtp_configured: config.smtp.host.is_some(),
                    session_secret_set: config.security.session_secret_set,
                    alert_providers: Vec::new(),
                    github_connected: false,
                    quota_customized: config.rate_limit.is_customized(),
                    plugin_registry: config.plugin_registry.is_some(),
                    plugin_registry_custom_keys: config.plugin_registry_keys.len()
                        > crate::plugins::registry::OFFICIAL_KEYS.len(),
                },
                sqlite_path: telemetry::sqlite_path_from_url(&config.database.url),
                ingest_dir: config.ingest_dir.clone(),
            },
        ));
        let metrics = MetricsEndpoint::new(
            config.metrics_enabled,
            config.ingest_dir.clone(),
            Counters::global(),
        );

        let plugins = web::Data::new(
            PluginHost::new(config.plugins_dir.clone(), config.base_url())
                .with_events(plugin_events)
                .with_integrations(config.smtp.clone(), config.dashboard_url()),
        );
        let cleanup_job = web::Data::new(CleanupJob::new(plugins.clone().into_inner()));
        let registry = crate::plugins::registry::Registry::new(
            config.plugin_registry.clone(),
            config.plugin_registry_keys.clone(),
        );

        let base_path = BasePath::from_config(&config);

        #[cfg(feature = "openapi")]
        let openapi = <crate::openapi::ApiDoc as utoipa::OpenApi>::openapi();

        Ok(Self {
            #[cfg(feature = "openapi")]
            openapi_json: web::Data::new(openapi.to_pretty_json().expect("valid openapi spec")),
            #[cfg(feature = "openapi")]
            openapi,
            config: web::Data::new(config),
            pool: web::Data::new(pool),
            oidc: web::Data::new(oidc),
            sourcemap_store: web::Data::new(sourcemap_store),
            sourcemap_provider: web::Data::new(sourcemap_provider),
            assembly_queue: web::Data::new(AssemblyQueue::default()),
            session_aggregator,
            processors: web::Data::new(processors),
            cleanup_job,
            project_deletions: web::Data::new(ProjectDeletions::default()),
            login_limiter: web::Data::new(LoginLimiter::default()),
            two_factor_limiter: web::Data::new(TwoFactorLimiter::default()),
            telemetry_reporter: web::Data::new(telemetry_reporter),
            telemetry_status: web::Data::new(telemetry_status),
            metrics: web::Data::new(metrics),
            client_metadata: web::Data::new(Arc::new(HttpClientMetadata)),
            plugins,
            registry: web::Data::new(registry),
            forwarder: web::Data::new(Default::default()),
            dashboard,
            base_path,
        })
    }

    /// Starts the source map assembly worker, which first assembles what a
    /// previous run left queued.
    pub fn spawn_assembly_worker(&self) {
        let pool = self.pool.get_ref().clone();
        let store = Arc::clone(&self.sourcemap_store);
        let max_bundle = self.config.max_bundle_size_bytes();
        let queue = self.assembly_queue.clone().into_inner();
        supervise("source map assembly", move || {
            AssemblyWorker::new(pool.clone(), Arc::clone(&store), max_bundle).run(queue.clone())
        });
    }

    /// Starts SSO's discovery, which retries until the provider answers.
    ///
    /// It runs off the startup path on purpose: the server is up before the
    /// provider is reached, so a provider that is down, slow or not started
    /// yet delays neither ingest nor password login. `/auth/sso/config`
    /// answers "not enabled" until discovery succeeds, and the login page can
    /// hide the provider button for that time without a restart afterwards.
    pub fn spawn_oidc_discovery(&self) {
        if self.oidc.config().is_none() {
            return;
        }
        let oidc = self.oidc.get_ref().clone();
        crate::auth::spawn_discovery(oidc);
    }

    /// Starts every background task: source map assembly, session flushes,
    /// digest recovery, the scheduler, alert retries and, when it is on, the
    /// telemetry reporter. Each long-lived one is [`supervise`]d.
    pub fn spawn_workers(&self) {
        let pool = self.pool.get_ref().clone();

        self.spawn_assembly_worker();
        self.spawn_oidc_discovery();
        supervise("session flusher", {
            let sessions = Arc::clone(&self.session_aggregator);
            move || Arc::clone(&sessions).run()
        });

        tokio::spawn({
            let job = self.cleanup_job.clone();
            let pool = pool.clone();
            async move { job.warm_snapshot(&pool).await }
        });

        // What a restart interrupted: projects deleted, their rows not yet.
        self.project_deletions.start(pool.clone());

        // A large backlog or a database that is down for a while must not
        // keep the HTTP listener from binding.
        supervise("digest recovery", {
            let pool = pool.clone();
            let processors = self.processors.clone().into_inner();
            let ingest_dir = self.config.ingest_dir.clone();
            move || {
                crate::ingest::pipeline::recover_pending_events(
                    pool.clone(),
                    Arc::clone(&processors),
                    ingest_dir.clone(),
                )
            }
        });

        // One tick a minute, the granularity of every schedule.
        let scheduler = Arc::new(Scheduler::new(vec![
            Arc::new(MonitorSweepJob::new(self.processors.clone().into_inner())),
            Arc::new(MetricMonitorJob::new(self.processors.clone().into_inner())),
            Arc::new(UptimeCheckJob::new(self.processors.clone().into_inner())),
            Arc::new(PluginTasksJob::new(self.plugins.clone().into_inner())),
            Arc::new(SessionPurgeJob),
            Arc::new(ReplayCompactionJob::new(self.processors.replays.clone())),
            Arc::new(ReplayFileSweepJob::new(self.processors.replays.clone())),
            Arc::new(PayloadDictionaryJob),
            Arc::new(AutoResolveJob),
            Arc::new(EscalatingForecastJob),
            Arc::new(ExpiredSnoozesJob),
            Arc::new(StorageCleanupJob::new(
                self.cleanup_job.clone().into_inner(),
                Arc::clone(&self.sourcemap_store),
            )),
        ]));
        supervise("scheduler", {
            let pool = pool.clone();
            move || {
                let pool = pool.clone();
                let scheduler = Arc::clone(&scheduler);
                async move {
                    let mut tick = tokio::time::interval(Duration::from_secs(60));
                    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    loop {
                        tick.tick().await;
                        if let Err(e) = scheduler.tick(&pool, chrono::Utc::now()).await {
                            log::error!("Scheduler tick failed: {:?}", e);
                        }
                    }
                }
            }
        });

        // Plugins' queued jobs: run as soon as one is queued, and polled for
        // the ones delayed or waiting to be tried again.
        supervise("plugin jobs", {
            let pool = pool.clone();
            let plugins = self.plugins.clone().into_inner();
            move || {
                let pool = pool.clone();
                let plugins = Arc::clone(&plugins);
                async move {
                    loop {
                        match plugins.run_jobs(&pool, chrono::Utc::now()).await {
                            // Some ran: more may have come due meanwhile.
                            Ok(n) if n > 0 => continue,
                            Ok(_) => {}
                            Err(e) => log::error!("Plugin jobs failed: {e:?}"),
                        }
                        plugins.wait_for_jobs(Duration::from_secs(5)).await;
                    }
                }
            }
        });

        // Rustrak's events, on their way to the plugins that take them.
        supervise("plugin events", {
            let pool = pool.clone();
            let plugins = self.plugins.clone().into_inner();
            move || {
                let pool = pool.clone();
                let plugins = Arc::clone(&plugins);
                async move {
                    loop {
                        match plugins.deliver_events(&pool, chrono::Utc::now()).await {
                            Ok(n) if n > 0 => continue,
                            Ok(_) => {}
                            Err(e) => log::error!("Plugin events failed: {e:?}"),
                        }
                        plugins.wait_for_events(Duration::from_secs(5)).await;
                    }
                }
            }
        });

        supervise("repository deliveries", {
            let pool = pool.clone();
            move || {
                let pool = pool.clone();
                async move {
                    loop {
                        if let Err(e) =
                            crate::services::repository::outbox::retry_pending(&pool).await
                        {
                            log::error!("Repository retry worker error: {e}");
                        }
                        tokio::time::sleep(Duration::from_secs(30)).await;
                    }
                }
            }
        });

        supervise("alerts", {
            let pool = pool.clone();
            let smtp = self.config.smtp.clone();
            let dashboard_url = self.config.dashboard_url();
            move || {
                let pool = pool.clone();
                let smtp = smtp.clone();
                let dashboard_url = dashboard_url.clone();
                async move {
                    loop {
                        if let Err(e) =
                            AlertService::fire_resolved(&pool, &dashboard_url, &smtp).await
                        {
                            log::error!("Resolved alerts worker error: {:?}", e);
                        }
                        if let Err(e) = AlertService::process_retry_queue(
                            &pool,
                            &smtp,
                            crate::services::alert::MAX_ALERT_RETRIES,
                        )
                        .await
                        {
                            log::error!("Alert retry worker error: {:?}", e);
                        }
                        tokio::time::sleep(Duration::from_secs(30)).await;
                    }
                }
            }
        });

        // Ingest reads the spool volume's free space from here, never per
        // request.
        supervise("spool disk sampler", {
            let processors = self.processors.clone().into_inner();
            move || {
                let processors = Arc::clone(&processors);
                async move {
                    loop {
                        processors.errors.sample_free_disk().await;
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                }
            }
        });

        // SQLite's checkpoints outside the digest's own batches: pool
        // connections never run one, so this keeps the log bounded when
        // only transactions, logs or spans arrive. Every second keeps each
        // checkpoint small enough not to stall ingest's fsyncs.
        #[cfg(feature = "sqlite")]
        supervise("wal checkpointer", {
            let pool = pool.clone();
            let processors = self.processors.clone().into_inner();
            move || {
                let pool = pool.clone();
                let processors = Arc::clone(&processors);
                async move {
                    loop {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        if let Err(e) = processors.errors.checkpoint_when_caught_up(&pool).await
                            && !processors.errors.is_draining()
                        {
                            log::warn!("WAL checkpoint failed: {e:?}");
                        }
                    }
                }
            }
        });

        // The spool size gauges, read on a timer so a scrape never walks the
        // spool.
        if self.metrics.enabled() {
            let metrics = self.metrics.clone().into_inner();
            supervise("spool metrics sampler", move || {
                let metrics = Arc::clone(&metrics);
                async move {
                    loop {
                        metrics.sample_spool().await;
                        tokio::time::sleep(crate::routes::metrics::SPOOL_SAMPLE_INTERVAL).await;
                    }
                }
            });
        }

        if let TelemetryStatus::Enabled { .. } = **self.telemetry_status {
            let reporter = Arc::clone(self.telemetry_reporter.get_ref());
            supervise("telemetry reporter", move || Arc::clone(&reporter).run());
        }
    }

    /// The first step of a shutdown, while the HTTP workers still run: the
    /// session counts are written first (only memory holds them, and an
    /// orchestrator's SIGKILL can land before [`Self::shutdown`]), ingest
    /// answers 503 from here on, and the digests already running get up to
    /// `grace` to finish. Those still waiting for a slot do not start: their
    /// events stay in the spool. It has to come before the server stops,
    /// because a digest runs on the HTTP worker that accepted its event, and
    /// a stopped worker drops its tasks. A digest still running at the
    /// deadline keeps its spool file, which the next start recovers: the
    /// spool, not this wait, is what keeps an acknowledged event safe.
    pub async fn drain(&self, grace: Duration) {
        self.flush_sessions().await;
        self.processors.errors.start_draining();
        let in_flight = self.processors.errors.in_flight();
        let deadline = tokio::time::Instant::now() + grace;
        while !in_flight.is_empty() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if !in_flight.is_empty() {
            log::warn!(
                "{} digests did not finish before shutdown; their events stay in the spool for the next start",
                in_flight.len()
            );
        }
    }

    /// Writes the session counts held in memory. Ingest acknowledges
    /// sessions before they reach the database (#390). Idempotent.
    pub async fn flush_sessions(&self) {
        if let Err(e) = self.session_aggregator.flush().await {
            log::error!("Failed to flush session counts during shutdown: {e:?}");
        }
    }

    /// The last step, once the HTTP server has stopped: flush the session
    /// counts, checkpoint SQLite and close the pool.
    pub async fn shutdown(&self) {
        // Again: sessions acknowledged during the drain.
        self.flush_sessions().await;
        let pool = self.pool.get_ref();
        // After the batch it may be committing; bounded like `close` below.
        if tokio::time::timeout(
            Duration::from_secs(5),
            self.processors.errors.close_committer(),
        )
        .await
        .is_err()
        {
            log::warn!("The digest's connection was still busy at shutdown");
        }
        #[cfg(feature = "sqlite")]
        if let Err(e) = crate::db::checkpoint_full(pool).await {
            log::warn!("Final SQLite checkpoint failed: {e}");
        }
        // Bounded: `close` waits for every connection to come back, and a
        // stuck query must not keep the process from exiting.
        if tokio::time::timeout(Duration::from_secs(5), pool.close())
            .await
            .is_err()
        {
            log::warn!("Database connections were still busy at shutdown");
        }
    }
}

/// The HTTP app: shared state, middleware and every route, the dashboard last.
pub fn app(
    state: &AppState,
) -> App<
    impl ServiceFactory<
        ServiceRequest,
        Config = (),
        Response = ServiceResponse<impl MessageBody + use<>>,
        Error = actix_web::Error,
        InitError = (),
    > + use<>,
> {
    let app = App::new()
        .app_data(state.pool.clone())
        .app_data(state.config.clone())
        .app_data(state.oidc.clone())
        .app_data(state.sourcemap_provider.clone())
        .app_data(state.sourcemap_store.clone())
        .app_data(state.assembly_queue.clone())
        .app_data(state.processors.clone())
        .app_data(state.telemetry_reporter.clone())
        .app_data(state.telemetry_status.clone())
        .app_data(state.metrics.clone())
        .app_data(state.cleanup_job.clone())
        .app_data(state.project_deletions.clone())
        .app_data(state.login_limiter.clone())
        .app_data(state.two_factor_limiter.clone())
        .app_data(state.client_metadata.clone())
        .app_data(state.plugins.clone())
        .app_data(state.registry.clone())
        .app_data(state.forwarder.clone())
        .wrap(middleware::Logger::new(&crate::logging::access_log_format(
            state.config.scrub_ip_addresses,
        )))
        .wrap(middleware::Compress::default())
        .wrap(crate::middleware::telemetry::TelemetryMiddleware::new(
            Counters::global(),
        ))
        // Before the session middleware, so a preflight never touches it.
        .wrap(crate::middleware::cors::cors())
        .wrap(
            SessionMiddleware::builder(
                crate::services::DbSessionStore::new(state.pool.get_ref().clone()),
                state.config.security.session_key.clone(),
            )
            .cookie_name(SESSION_COOKIE.to_string())
            .cookie_path(state.base_path.cookie_path())
            .cookie_secure(state.config.security.ssl_proxy)
            .cookie_http_only(true)
            .cookie_same_site(actix_web::cookie::SameSite::Lax)
            // Max-Age = absolute_lifetime(); idle and absolute expiry are
            // enforced by `DbSessionStore::load`, not by the cookie.
            .session_lifecycle(
                actix_session::config::PersistentSession::default().session_ttl(
                    actix_web::cookie::time::Duration::days(
                        crate::services::auth_session::absolute_lifetime().num_days(),
                    ),
                ),
            )
            .build(),
        )
        // Outermost: everything below sees the path without its base.
        .wrap(state.base_path.clone())
        .configure(crate::routes::configure);

    #[cfg(feature = "openapi")]
    let app = {
        use utoipa_scalar::{Scalar, Servable};
        app.app_data(state.openapi_json.clone())
            .service(Scalar::with_url("/docs", state.openapi.clone()))
            .route(
                "/api-docs/openapi.json",
                web::get().to(|s: web::Data<String>| async move {
                    actix_web::HttpResponse::Ok()
                        .content_type("application/json")
                        .body(s.get_ref().clone())
                }),
            )
    };

    // Last, and it has to be: it ends in a catch-all that answers every
    // unclaimed path with the application shell.
    match &state.dashboard {
        Some(dashboard) => app.configure(dashboard.configure()),
        None => app,
    }
}
