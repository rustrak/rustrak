//! Storage stats & retention service.
//!
//! Surfaces how much data Rustrak is holding — row counts and on-disk weight,
//! globally and per project — so an admin can see what's accumulating and reclaim
//! space. Backs the Settings → Storage page.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chrono::Utc;

use crate::db::DbPool;
use crate::error::{AppError, AppResult};
use crate::models::storage::validate_retention;
use crate::models::{
    AGE_BUCKET_DAYS, CleanupCounts, CleanupFilter, CleanupKind, CleanupState, CleanupStatus,
    KindAge, ProjectAge, ProjectStorage, RetentionSettings, SourceMapGcResult, SourceMapStorage,
    StorageAge, StorageSummary,
};
use crate::services::sourcemap_store::SourceMapStore;

pub struct StorageService;

/// What the storage page shows, read together by [`StorageService::snapshot`].
pub struct StorageSnapshot {
    pub summary: StorageSummary,
    pub projects: Vec<ProjectStorage>,
    pub age: StorageAge,
}

/// How long [`CleanupJob::snapshot`] reuses a snapshot: long enough for the
/// page's three requests to share one read.
///
/// ponytail: a cleanup through the job is the only change it notices. New
/// data, a deleted project or a source-map GC show once this runs out.
const SNAPSHOT_TTL_MINUTES: i64 = 1;

/// How long a request for old figures waits for them to be read again before
/// it answers with the old ones. A small instance reads in well under this; a
/// large one answers at once and the next request gets the new read.
const REFRESH_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// Rows a cleanup deletes per transaction.
///
/// Measured purging 750k of 1M ~5KB events (plus transactions, spans and logs)
/// with ingestion running alongside. Every commit rewrites the pages its rows
/// touch in the random-keyed indexes (`id`, `event_id`), so fewer, larger
/// batches are cheaper per row: on SQLite 2,000 rows took 17 min and 10,000
/// took 6.5, with no batch holding the write lock over ~1.6s (the busy timeout
/// is 5s); on Postgres 2,000 took 3 min and 10,000 took 2. Ingestion saw no
/// errors at either size.
///
/// ponytail: one DELETE over everything was faster still (64s on SQLite, 28s
/// on Postgres) but held the database for the whole purge: ingestion on
/// Postgres answered 500s while it ran. Batches trade that speed for never
/// blocking. Revisit if cleanups of tens of millions of rows become routine.
const CLEANUP_BATCH_SIZE: i64 = 10_000;

/// Rows per project and table the storage page's size estimate reads.
const SIZE_SAMPLE_ROWS: i64 = 200;

/// The size samples: `(payload bytes, rows)` over a project's rows, `$1` the
/// project and `$2` the sample size. A table can hold rows of two sizes
/// (JSON written before compression, compressed after), so a sample is the
/// same rows every time, picked across the table's whole history: events
/// and transactions in `event_id` order from their `(project_id, event_id)`
/// index, spans in `trace_id` order from `(project_id, trace_id)`, both
/// random ids (spans by nothing more: a second key would sort a whole trace
/// before the limit). Never the newest rows, which are all compressed, nor no
/// order, which yields whichever rows a plan reaches first.
/// `length(CAST(.. AS TEXT))` is the character length, the same measure on
/// both backends; a compressed payload counts its bytes (`length` of a blob).
/// Logs and metrics are stored one way and keep their newest rows.
macro_rules! payload_sample {
    ($from:literal) => {
        concat!(
            "SELECT COALESCE(SUM(CASE WHEN payload IS NULL THEN length(CAST(data AS TEXT)) \
             ELSE length(payload) END), 0), COUNT(*) FROM (SELECT data, payload FROM ",
            $from,
            " LIMIT $2) AS sample"
        )
    };
}
const EVENTS_SAMPLE: &str = payload_sample!("events WHERE project_id = $1 ORDER BY event_id");
const TRANSACTIONS_SAMPLE: &str =
    payload_sample!("transactions WHERE project_id = $1 ORDER BY event_id");
const SPANS_SAMPLE: &str = payload_sample!("spans WHERE project_id = $1 ORDER BY trace_id");
const LOGS_SAMPLE: &str = "SELECT COALESCE(SUM(COALESCE(length(CAST(body AS TEXT)), 0) \
     + COALESCE(length(CAST(attributes AS TEXT)), 0)), 0), COUNT(*) \
     FROM (SELECT body, attributes FROM logs WHERE project_id = $1 ORDER BY ingested_at DESC LIMIT $2) AS sample";
const METRICS_SAMPLE: &str = "SELECT COALESCE(SUM(length(name) \
     + COALESCE(length(CAST(attributes AS TEXT)), 0)), 0), COUNT(*) \
     FROM (SELECT name, attributes FROM trace_metrics WHERE project_id = $1 ORDER BY ingested_at DESC LIMIT $2) AS sample";
/// Uptime checks hold no payload: a row is its text columns plus about 80
/// bytes of ids, timestamps and numbers. Newest rows, like logs.
const UPTIME_SAMPLE: &str = "SELECT COALESCE(SUM(80 + length(status) + length(trace_id) \
     + COALESCE(length(status_reason_type), 0) + COALESCE(length(status_reason), 0)), 0), COUNT(*) \
     FROM (SELECT status, trace_id, status_reason_type, status_reason FROM uptime_checks \
     WHERE project_id = $1 ORDER BY created_at DESC LIMIT $2) AS sample";
/// Cron check-ins hold no payload either: their status and trace plus about
/// 120 bytes of ids, timestamps and numbers. Newest rows.
const CRONS_SAMPLE: &str = "SELECT COALESCE(SUM(120 + length(status) \
     + COALESCE(length(trace_id), 0)), 0), COUNT(*) \
     FROM (SELECT status, trace_id FROM monitor_checkins \
     WHERE project_id = $1 ORDER BY date_added DESC LIMIT $2) AS sample";

/// One table's rows per project newer than each of the six age cuts (`$1`
/// to `$6`), its total and its oldest ingest time.
macro_rules! age_sql {
    ($table:literal) => {
        age_sql!($table, "ingested_at")
    };
    ($table:literal, $at:literal) => {
        concat!(
            "SELECT project_id, ",
            "SUM(CASE WHEN ",
            $at,
            " >= $1 THEN 1 ELSE 0 END), ",
            "SUM(CASE WHEN ",
            $at,
            " >= $2 THEN 1 ELSE 0 END), ",
            "SUM(CASE WHEN ",
            $at,
            " >= $3 THEN 1 ELSE 0 END), ",
            "SUM(CASE WHEN ",
            $at,
            " >= $4 THEN 1 ELSE 0 END), ",
            "SUM(CASE WHEN ",
            $at,
            " >= $5 THEN 1 ELSE 0 END), ",
            "SUM(CASE WHEN ",
            $at,
            " >= $6 THEN 1 ELSE 0 END), ",
            "COUNT(*), MIN(",
            $at,
            ") FROM ",
            $table,
            " GROUP BY project_id"
        )
    };
}

/// Transactions per project a span estimate reads. On production 1,000 put
/// a 21M-span cleanup within 1% and took about a second; 200 was 16% off.
const SPAN_SAMPLE_ROWS: i64 = 1_000;

/// `(spans, transactions)` over `$3` of a project's transactions ingested
/// before `$2`, picked in `event_id` order. `event_id` is a random UUID, so
/// that order is a random sample across the project's whole history, read
/// from its `(project_id, event_id)` index. The newest rows are not: traffic
/// comes in bursts, and on production the newest 200 transactions held 384
/// spans one minute and 3,080 a few minutes earlier.
///
/// Spans are never counted outright: on a large instance `spans` is the
/// biggest table by far, and no index answers a count over it without
/// reading the table (37M rows took over 60s). Hence one correlated count per
/// sampled transaction, which only the `transaction_id` index can answer: as
/// `transaction_id IN (sample)`, Postgres with stale statistics read all of
/// `spans` instead (19M rows, 7s).
const TRANSACTION_SPANS_SAMPLE: &str = "WITH sample AS ( \
     SELECT id FROM transactions WHERE project_id = $1 AND ingested_at < $2 \
     ORDER BY event_id LIMIT $3) \
     SELECT CAST(COALESCE(SUM((SELECT COUNT(*) FROM spans s WHERE s.transaction_id = sample.id)), 0) AS BIGINT), \
            COUNT(*) FROM sample";

/// The instance's cleanup job: at most one runs at a time, detached from the
/// request that started it.
///
/// Running it inside the request was the other half of the timeout problem:
/// when the client gave up, Actix dropped the handler and the purge with it.
#[derive(Default)]
pub struct CleanupJob {
    status: Arc<Mutex<CleanupStatus>>,
    snapshot: Arc<Mutex<Option<CachedSnapshot>>>,
    /// Held by the one read of the figures in flight.
    reading: Arc<tokio::sync::Mutex<()>>,
    /// The table a Postgres compaction is rewriting (or queued to lock):
    /// ingest turns away what it would write into it.
    rewriting: Arc<Mutex<Option<String>>>,
    /// Plugins' history goes with Rustrak's, in the same cleanup. `None`
    /// cleans Rustrak's data alone.
    plugins: Option<Arc<crate::plugins::host::PluginHost>>,
}

/// A snapshot and when its read began.
type CachedSnapshot = (chrono::DateTime<Utc>, Arc<StorageSnapshot>);

fn store(
    cache: &Mutex<Option<CachedSnapshot>>,
    read_at: chrono::DateTime<Utc>,
    snapshot: Arc<StorageSnapshot>,
) {
    *cache.lock().unwrap_or_else(PoisonError::into_inner) = Some((read_at, snapshot));
}

/// What a request for the figures gets, given the kept snapshot.
#[derive(Debug, PartialEq)]
enum Serve {
    Kept,
    /// The kept one now, and a read in the background for the next request.
    KeptAndRefresh,
    /// A cleanup changed what is stored: the kept figures would be wrong, so
    /// the request waits for a new read.
    Read,
}

/// Whether a cleanup finished after a read began, so its figures are wrong.
fn cleaned_since(read_at: chrono::DateTime<Utc>, job: &CleanupStatus) -> bool {
    job.finished_at.is_some_and(|f| f >= read_at)
}

fn serve(read_at: chrono::DateTime<Utc>, now: chrono::DateTime<Utc>, job: &CleanupStatus) -> Serve {
    if cleaned_since(read_at, job) {
        Serve::Read
    } else if job.state != CleanupState::Running
        && now - read_at >= chrono::Duration::minutes(SNAPSHOT_TTL_MINUTES)
    {
        Serve::KeptAndRefresh
    } else {
        Serve::Kept
    }
}

/// The status is plain data, so a panic while it was locked leaves nothing
/// half-written worth refusing to read.
fn lock(status: &Mutex<CleanupStatus>) -> MutexGuard<'_, CleanupStatus> {
    status.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a cleanup deletes: one window, or the retention settings, each
/// project for its own windows.
enum CleanupPlan {
    Window {
        older_than_days: i64,
        project_id: Option<i32>,
        filter: CleanupFilter,
        /// Collects the files the debug files it deletes leave unused.
        store: Arc<dyn SourceMapStore>,
        /// Plugins whose history goes too, by id, with the window in days.
        plugins: Option<(Arc<crate::plugins::host::PluginHost>, BTreeMap<String, u32>)>,
    },
    /// Also deletes the source maps no upload uses, and plugins' history.
    Retention {
        settings: RetentionSettings,
        store: Arc<dyn SourceMapStore>,
        plugins: Option<Arc<crate::plugins::host::PluginHost>>,
    },
    /// Rewrites a SQLite file created before incremental mode, or the
    /// Postgres tables retention deletes from. Deletes nothing, but runs as
    /// the job so it never overlaps a cleanup.
    Compact(Arc<Mutex<Option<String>>>),
}

impl CleanupJob {
    /// A cleanup that clears the installed plugins' history too.
    pub fn new(plugins: Arc<crate::plugins::host::PluginHost>) -> Self {
        Self {
            plugins: Some(plugins),
            ..Self::default()
        }
    }

    pub fn status(&self) -> CleanupStatus {
        lock(&self.status).clone()
    }

    /// The table a compaction holds locked right now, if any.
    pub fn rewriting(&self) -> Option<String> {
        self.rewriting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The storage page's figures.
    ///
    /// Past [`SNAPSHOT_TTL_MINUTES`] the kept snapshot is read again, waited
    /// for only up to [`REFRESH_WAIT`]: on a large instance the read takes
    /// longer than a client waits, so a request that waited for it would time
    /// out every time the figures went stale. Such a read goes on in the
    /// background, and the next request gets it. Only with nothing kept, or after a cleanup,
    /// does a request wait for a read (see [`serve`]).
    pub async fn snapshot(&self, pool: &DbPool) -> AppResult<Arc<StorageSnapshot>> {
        self.snapshot_at(pool, Utc::now()).await
    }

    /// [`Self::snapshot`] as asked at `asked_at`.
    pub async fn snapshot_at(
        &self,
        pool: &DbPool,
        asked_at: chrono::DateTime<Utc>,
    ) -> AppResult<Arc<StorageSnapshot>> {
        let kept = self
            .snapshot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some((read_at, snapshot)) = kept {
            match serve(read_at, asked_at, &self.status()) {
                Serve::Kept => return Ok(snapshot),
                Serve::KeptAndRefresh => {
                    // One read at a time: a read already running is the
                    // refresh, waited for as long as its starter waits.
                    let Ok(guard) = Arc::clone(&self.reading).try_lock_owned() else {
                        if tokio::time::timeout(REFRESH_WAIT, self.reading.lock())
                            .await
                            .is_ok()
                            && let Some((_, fresh)) = self
                                .snapshot
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .clone()
                        {
                            return Ok(fresh);
                        }
                        return Ok(snapshot);
                    };
                    let cache = Arc::clone(&self.snapshot);
                    let pool = pool.clone();
                    let refresh = tokio::spawn(async move {
                        let _guard = guard;
                        match StorageService::snapshot(&pool).await {
                            Ok(fresh) => {
                                let fresh = Arc::new(fresh);
                                store(&cache, asked_at, Arc::clone(&fresh));
                                Some(fresh)
                            }
                            Err(e) => {
                                log::warn!("Refreshing the storage figures failed: {e}");
                                None
                            }
                        }
                    });
                    return Ok(match tokio::time::timeout(REFRESH_WAIT, refresh).await {
                        Ok(Ok(Some(fresh))) => fresh,
                        _ => snapshot,
                    });
                }
                Serve::Read => {}
            }
        }
        self.read(pool).await
    }

    /// A read of the figures no cleanup has changed since, run in its own
    /// task so a client that gives up does not cancel it and the next request
    /// finds it done. Requests that arrive meanwhile wait for that one read
    /// and share it instead of starting their own.
    async fn read(&self, pool: &DbPool) -> AppResult<Arc<StorageSnapshot>> {
        let cache = Arc::clone(&self.snapshot);
        let status = Arc::clone(&self.status);
        let reading = Arc::clone(&self.reading);
        let pool = pool.clone();
        tokio::spawn(async move {
            let _guard = reading.lock().await;
            if let Some((read_at, snapshot)) = cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                && !cleaned_since(*read_at, &lock(&status))
            {
                return Ok(Arc::clone(snapshot));
            }
            let read_at = Utc::now();
            let snapshot = Arc::new(StorageService::snapshot(&pool).await?);
            store(&cache, read_at, Arc::clone(&snapshot));
            Ok(snapshot)
        })
        .await
        .map_err(|e| AppError::Internal(format!("The storage read stopped unexpectedly: {e}")))?
    }

    /// Reads the figures once at startup, so the first visit to the storage
    /// page does not wait for them.
    pub async fn warm_snapshot(&self, pool: &DbPool) {
        if let Err(e) = self.read(pool).await {
            log::warn!("Reading the storage figures at startup failed: {e}");
        }
    }

    /// Drops the kept snapshot, after a change that does not go through a
    /// cleanup (a source-map GC).
    ///
    /// Again once the read running now is done, since it began before the
    /// change and would store figures from before it. That wait is queued in
    /// the background so the caller does not sit through a slow read, and a
    /// read asked for after this queues behind it.
    pub fn forget_snapshot(&self) {
        *self.snapshot.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let cache = Arc::clone(&self.snapshot);
        let reading = Arc::clone(&self.reading);
        tokio::spawn(async move {
            let _guard = reading.lock().await;
            *cache.lock().unwrap_or_else(PoisonError::into_inner) = None;
        });
    }

    /// Validates the window and starts the cleanup in the background,
    /// returning the `running` status. Refuses with `Conflict` while another
    /// cleanup is running.
    /// With the history of `plugins` older than the same window, across
    /// every project only.
    pub fn start(
        &self,
        pool: DbPool,
        older_than_days: i64,
        project_id: Option<i32>,
        filter: CleanupFilter,
        plugins: &[String],
        store: Arc<dyn SourceMapStore>,
    ) -> AppResult<CleanupStatus> {
        validate_retention(older_than_days)?;
        let windows = crate::models::storage::plugin_windows(older_than_days, project_id, plugins);
        let plugins = self
            .plugins
            .clone()
            .filter(|_| !windows.is_empty())
            .map(|host| (host, windows));
        let started = self.begin()?;
        tokio::spawn(Self::execute(
            Arc::clone(&self.status),
            pool,
            CleanupPlan::Window {
                older_than_days,
                project_id,
                filter,
                store,
                plugins,
            },
        ));
        Ok(started)
    }

    /// Enforces the retention settings to the end, under the same one at a
    /// time rule as [`Self::start`]: the scheduled cleanup, which must never
    /// overlap a manual one.
    pub async fn run_retention(
        &self,
        pool: DbPool,
        settings: RetentionSettings,
        store: Arc<dyn SourceMapStore>,
    ) -> AppResult<CleanupCounts> {
        settings.validate()?;
        self.begin()?;
        Self::execute(
            Arc::clone(&self.status),
            pool,
            CleanupPlan::Retention {
                settings,
                store,
                plugins: self.plugins.clone(),
            },
        )
        .await
    }

    /// Enforces the retention settings now, in the background, as
    /// [`Self::start`] does a window. The handle resolves to what it removed,
    /// for whoever records the run.
    pub fn start_retention(
        &self,
        pool: DbPool,
        settings: RetentionSettings,
        store: Arc<dyn SourceMapStore>,
    ) -> AppResult<(
        CleanupStatus,
        tokio::task::JoinHandle<AppResult<CleanupCounts>>,
    )> {
        settings.validate()?;
        let started = self.begin()?;
        let handle = tokio::spawn(Self::execute(
            Arc::clone(&self.status),
            pool,
            CleanupPlan::Retention {
                settings,
                store,
                plugins: self.plugins.clone(),
            },
        ));
        Ok((started, handle))
    }

    /// Starts compacting in the background (see
    /// [`crate::db::maintenance::compact`]). Refuses with `Validation` when a
    /// SQLite file needs no compaction or its disk has no room for it, and
    /// with `Conflict` while a cleanup runs. Never scheduled: only a person
    /// starts one.
    pub async fn start_compaction(&self, pool: DbPool) -> AppResult<CleanupStatus> {
        // Before the sizes: on Postgres reading them waits on a running
        // compaction's table lock, and would start a second one after it.
        if lock(&self.status).state == CleanupState::Running {
            return Err(AppError::Conflict(
                "A storage cleanup is already running".to_string(),
            ));
        }
        let compaction = crate::db::maintenance::compaction(&pool).await?;
        if !compaction.needed {
            return Err(AppError::Validation(
                "This database already gives the space it frees back to the disk".to_string(),
            ));
        }
        if !compaction.has_room() {
            return Err(AppError::Validation(format!(
                "Compacting needs {} MiB free on the database's disk",
                compaction.required_disk_bytes / (1024 * 1024)
            )));
        }
        let started = self.begin_kind(CleanupKind::Compaction)?;
        tokio::spawn(Self::execute(
            Arc::clone(&self.status),
            pool,
            CleanupPlan::Compact(Arc::clone(&self.rewriting)),
        ));
        Ok(started)
    }

    /// Marks the job `running`, or refuses with `Conflict` while it already is.
    fn begin(&self) -> AppResult<CleanupStatus> {
        self.begin_kind(CleanupKind::Cleanup)
    }

    fn begin_kind(&self, kind: CleanupKind) -> AppResult<CleanupStatus> {
        let mut status = lock(&self.status);
        if status.state == CleanupState::Running {
            return Err(AppError::Conflict(
                "A storage cleanup is already running".to_string(),
            ));
        }
        *status = CleanupStatus {
            state: CleanupState::Running,
            kind,
            started_at: Some(Utc::now()),
            ..Default::default()
        };
        Ok(status.clone())
    }

    async fn execute(
        shared: Arc<Mutex<CleanupStatus>>,
        pool: DbPool,
        plan: CleanupPlan,
    ) -> AppResult<CleanupCounts> {
        let progress = Arc::clone(&shared);
        // Its own task so a panic inside surfaces here as a JoinError
        // instead of leaving the job `running` forever.
        let outcome = tokio::spawn(async move {
            let on_batch = |counts: &CleanupCounts| lock(&progress).removed = counts.clone();
            let removed = match plan {
                CleanupPlan::Window {
                    older_than_days,
                    project_id,
                    filter,
                    store,
                    plugins,
                } => {
                    let mut counts = StorageService::execute_cleanup_in_batches(
                        &pool,
                        older_than_days,
                        project_id,
                        filter,
                        CLEANUP_BATCH_SIZE,
                        on_batch,
                    )
                    .await?;
                    if filter.include_debug_files {
                        counts.source_maps = StorageService::gc_source_maps(&pool, store.as_ref())
                            .await?
                            .files_removed;
                        lock(&progress).removed = counts.clone();
                    }
                    if let Some((host, windows)) = plugins {
                        counts.plugin_rows = host.forget_expired(&windows).await?;
                        lock(&progress).removed = counts.clone();
                    }
                    Ok(counts)
                }
                CleanupPlan::Retention {
                    settings,
                    store,
                    plugins,
                } => {
                    let mut counts = StorageService::apply_retention_in_batches(
                        &pool,
                        &settings,
                        CLEANUP_BATCH_SIZE,
                        on_batch,
                    )
                    .await?;
                    counts.source_maps = StorageService::gc_source_maps(&pool, store.as_ref())
                        .await?
                        .files_removed;
                    // What the spans it just removed were the last to use.
                    StorageService::gc_span_descriptions(&pool).await?;
                    if let Some(plugins) = plugins {
                        counts.plugin_rows = plugins.forget_expired(&settings.plugins).await?;
                    }
                    lock(&progress).removed = counts.clone();
                    Ok(counts)
                }
                CleanupPlan::Compact(rewriting) => {
                    crate::db::maintenance::compact(&pool, &rewriting, |table| {
                        lock(&progress).compacted.push(table)
                    })
                    .await
                    .map(|()| CleanupCounts::default())
                }
            };
            // The rows are gone either way; giving their space back is best
            // effort, so a failure here is logged rather than failing the run.
            if removed.is_ok() {
                match crate::db::maintenance::reclaim_free_space(&pool).await {
                    Ok(0) => {}
                    Ok(bytes) => log::info!(
                        "Storage cleanup released {} MiB back to the filesystem",
                        bytes / (1024 * 1024)
                    ),
                    Err(error) => {
                        log::warn!("Storage cleanup could not release free space: {error}")
                    }
                }
            }
            removed
        })
        .await;

        let mut status = lock(&shared);
        status.finished_at = Some(Utc::now());
        match outcome {
            Ok(Ok(counts)) => {
                status.state = CleanupState::Completed;
                status.removed = counts.clone();
                Ok(counts)
            }
            Ok(Err(error)) => {
                log::error!("Storage cleanup failed: {error}");
                status.state = CleanupState::Failed;
                status.error = Some(error.to_string());
                Err(error)
            }
            Err(error) => {
                log::error!("Storage cleanup task stopped: {error}");
                let message = "The cleanup stopped unexpectedly".to_string();
                status.state = CleanupState::Failed;
                status.error = Some(message.clone());
                Err(AppError::Internal(message))
            }
        }
    }
}

impl StorageService {
    /// Removes the span descriptions stored apart that no span refers to
    /// any more, and returns how many (see `services::span_description`).
    pub async fn gc_span_descriptions(pool: &DbPool) -> AppResult<u64> {
        crate::services::span_description::remove_unused(pool).await
    }

    /// Dry-run for [`Self::gc_source_maps`]: counts the orphaned `source_file`
    /// rows and the bytes a GC would reclaim. Mutates nothing.
    pub async fn preview_source_map_gc(pool: &DbPool) -> AppResult<SourceMapGcResult> {
        // `size` is INT, so SUM(size) is BIGINT on Postgres (and integer on SQLite)
        // — both decode to i64. Casting size to BIGINT *before* SUM would make
        // Postgres return NUMERIC, which sqlx cannot decode into i64.
        let (files_removed, bytes_freed): (i64, i64) = sqlx::query_as(
            r#"
            SELECT
                COUNT(*),
                COALESCE(SUM(sf.size), 0)
            FROM source_file sf
            WHERE NOT EXISTS (
                SELECT 1 FROM source_file_metadata m WHERE m.file_id = sf.id
            )
            "#,
        )
        .fetch_one(pool)
        .await?;

        Ok(SourceMapGcResult {
            files_removed,
            bytes_freed,
        })
    }

    /// Garbage-collects orphaned source maps: `source_file` rows that no
    /// `source_file_metadata` references. Removes the DB row and unlinks the file
    /// from the CAS. Never touches referenced files.
    pub async fn gc_source_maps(
        pool: &DbPool,
        store: &dyn SourceMapStore,
    ) -> AppResult<SourceMapGcResult> {
        // Orphans: source_file rows with no metadata pointing at them. This is a
        // point-in-time snapshot — uploads dedup on `checksum`, so a concurrent
        // upload can re-reference one of these rows before we reach it below.
        let orphans: Vec<(String,)> = sqlx::query_as(
            r#"
            SELECT sf.checksum
            FROM source_file sf
            WHERE NOT EXISTS (
                SELECT 1 FROM source_file_metadata m WHERE m.file_id = sf.id
            )
            "#,
        )
        .fetch_all(pool)
        .await?;

        let mut files_removed = 0_i64;
        let mut bytes_freed = 0_i64;

        for (checksum,) in orphans {
            // Re-check orphan status atomically at delete time: the row is only
            // removed if it's STILL unreferenced, closing the window where a
            // concurrent upload re-attached metadata to it. `RETURNING` hands back
            // the path/size of the row we actually deleted (None if it's no longer
            // an orphan), so we never unlink a file that's back in use.
            let deleted: Option<(String, i64)> = sqlx::query_as(
                r#"
                DELETE FROM source_file
                WHERE checksum = $1
                  AND NOT EXISTS (
                      SELECT 1 FROM source_file_metadata m WHERE m.file_id = source_file.id
                  )
                RETURNING storage_path, CAST(size AS BIGINT)
                "#,
            )
            .bind(&checksum)
            .fetch_optional(pool)
            .await?;

            if let Some((storage_path, size)) = deleted {
                // The row goes first: only its conditional DELETE knows the file
                // is still unreferenced. A failed unlink leaves a file no row
                // points at, which no later run can find, so it is logged.
                if let Err(e) = store.delete(&storage_path).await {
                    log::warn!("Could not delete orphaned source file {storage_path}: {e}");
                }
                files_removed += 1;
                bytes_freed += size;
            }
        }

        Ok(SourceMapGcResult {
            files_removed,
            bytes_freed,
        })
    }

    /// Dry-run: counts the rows a cleanup of data older than `older_than_days`
    /// would remove (optionally scoped to one project). Mutates nothing.
    pub async fn preview_cleanup(
        pool: &DbPool,
        older_than_days: i64,
        project_id: Option<i32>,
        filter: CleanupFilter,
    ) -> AppResult<CleanupCounts> {
        validate_retention(older_than_days)?;
        let cutoff = Utc::now() - chrono::Duration::days(older_than_days);
        let mut counts = Self::count_cleanup(pool, cutoff, project_id, filter).await?;
        if filter.include_debug_files {
            let projects = match project_id {
                Some(id) => vec![id],
                None => Self::project_ids(pool).await?,
            };
            let cutoffs: Vec<_> = projects.into_iter().map(|id| (id, cutoff)).collect();
            counts.debug_files_bytes = Self::debug_files_bytes(pool, &cutoffs).await?;
        }
        Ok(counts)
    }

    /// What the files only expiring debug files hold weigh: what the
    /// source-map GC frees after they go. A row expires when its project is
    /// in `cutoffs` and it was last used before that project's cutoff. One
    /// pass over the metadata: checking each file's rows apart is quadratic
    /// on SQLite, which has no index on `file_id` (32 s for 32,000 files).
    /// Projects are grouped by cutoff, a few windows at most: joining a list
    /// of every project and its cutoff scans that list for each row on
    /// SQLite (641 ms for 32,000 rows and 1,000 projects, 24 ms grouped).
    async fn debug_files_bytes(
        pool: &DbPool,
        cutoffs: &[(i32, chrono::DateTime<Utc>)],
    ) -> AppResult<i64> {
        if cutoffs.is_empty() {
            return Ok(0);
        }
        let mut by_cutoff = std::collections::BTreeMap::<_, Vec<i32>>::new();
        for (project, cutoff) in cutoffs {
            by_cutoff.entry(*cutoff).or_default().push(*project);
        }
        let mut q = sqlx::QueryBuilder::new(
            "SELECT CAST(COALESCE(SUM(f.size), 0) AS BIGINT) FROM source_file f \
             JOIN (SELECT file_id FROM source_file_metadata GROUP BY file_id \
             HAVING MIN(CASE WHEN ",
        );
        for (i, (cutoff, projects)) in by_cutoff.iter().enumerate() {
            if i > 0 {
                q.push(" OR ");
            }
            q.push("(last_used_at < ")
                .push_bind(*cutoff)
                .push(" AND project_id IN (");
            let mut ids = q.separated(", ");
            for project in projects {
                ids.push_bind(*project);
            }
            q.push("))");
        }
        q.push(" THEN 1 ELSE 0 END) = 1) e ON e.file_id = f.id");
        Ok(q.build_query_scalar().fetch_one(pool).await?)
    }

    /// Executes a cleanup: deletes data older than `older_than_days` (optionally
    /// scoped to one project) and removes the issues it leaves with zero events.
    /// Returns the same shape as the preview. See
    /// [`Self::execute_cleanup_in_batches`] for how the work is split.
    pub async fn execute_cleanup(
        pool: &DbPool,
        older_than_days: i64,
        project_id: Option<i32>,
        filter: CleanupFilter,
    ) -> AppResult<CleanupCounts> {
        Self::execute_cleanup_in_batches(
            pool,
            older_than_days,
            project_id,
            filter,
            CLEANUP_BATCH_SIZE,
            |_| {},
        )
        .await
    }

    /// The cleanup, deleting at most `batch_size` rows per transaction and
    /// calling `on_batch` with the running totals after each one.
    ///
    /// One transaction over the whole purge was what made it unusable on a
    /// large instance: it outlived every HTTP timeout and rolled back, and on
    /// SQLite it held the write lock long enough to stall ingestion. Short
    /// batches commit as they go, so an interrupted run keeps what it deleted
    /// and the next run picks up the rest.
    ///
    /// Batches walk one project at a time so every lookup is a range scan of
    /// a `(project_id, ingested_at)` index.
    pub async fn execute_cleanup_in_batches(
        pool: &DbPool,
        older_than_days: i64,
        project_id: Option<i32>,
        filter: CleanupFilter,
        batch_size: i64,
        mut on_batch: impl FnMut(&CleanupCounts),
    ) -> AppResult<CleanupCounts> {
        validate_retention(older_than_days)?;
        let cutoff = Utc::now() - chrono::Duration::days(older_than_days);
        let projects: Vec<i32> =
            sqlx::query_scalar("SELECT id FROM projects WHERE ($1 IS NULL OR id = $2) ORDER BY id")
                .bind(project_id)
                .bind(project_id)
                .fetch_all(pool)
                .await?;

        let mut counts = CleanupCounts::default();
        Self::purge(
            pool,
            cutoff,
            &projects,
            filter,
            batch_size,
            &mut counts,
            &mut on_batch,
        )
        .await?;
        Ok(counts)
    }

    /// Dry-run of the retention settings: what enforcing them now would
    /// delete, each project counted against its own windows. Mutates nothing.
    pub async fn preview_retention(
        pool: &DbPool,
        settings: &RetentionSettings,
    ) -> AppResult<CleanupCounts> {
        settings.validate()?;
        let now = Utc::now();
        let mut counts = CleanupCounts::default();
        let mut debug_cutoffs = Vec::new();
        for project_id in Self::project_ids(pool).await? {
            for (days, filter) in settings.windows_for(project_id).steps() {
                let cutoff = now - chrono::Duration::days(days);
                counts += Self::count_cleanup(pool, cutoff, Some(project_id), filter).await?;
                if filter.include_debug_files {
                    debug_cutoffs.push((project_id, cutoff));
                }
            }
        }
        // Once over every project: a file two projects share goes when both
        // stop using it.
        counts.debug_files_bytes = Self::debug_files_bytes(pool, &debug_cutoffs).await?;
        // Every retention cleanup deletes the source maps no upload uses;
        // keeping everything forever runs no cleanup at all.
        if settings.deletes_anything() {
            counts.source_maps = Self::preview_source_map_gc(pool).await?.files_removed;
        }
        Ok(counts)
    }

    /// Enforces the retention settings: each project, each kind, deleted
    /// past its own window, in batches as [`Self::execute_cleanup_in_batches`].
    ///
    /// ponytail: one purge per project and kind, so a few thousand projects
    /// is a few thousand short scans. Group projects that share windows if
    /// that ever shows up.
    pub async fn apply_retention_in_batches(
        pool: &DbPool,
        settings: &RetentionSettings,
        batch_size: i64,
        mut on_batch: impl FnMut(&CleanupCounts),
    ) -> AppResult<CleanupCounts> {
        settings.validate()?;
        let now = Utc::now();
        let mut counts = CleanupCounts::default();
        for project_id in Self::project_ids(pool).await? {
            for (days, filter) in settings.windows_for(project_id).steps() {
                let cutoff = now - chrono::Duration::days(days);
                Self::purge(
                    pool,
                    cutoff,
                    &[project_id],
                    filter,
                    batch_size,
                    &mut counts,
                    &mut on_batch,
                )
                .await?;
            }
        }
        Ok(counts)
    }

    /// Removes everything a project stores in the tables that grow with its
    /// traffic, in the cleanup's own batches, so that deleting the project
    /// row afterwards cascades over little. See
    /// [`Self::execute_cleanup_in_batches`] for why batches.
    pub async fn purge_project(pool: &DbPool, project_id: i32) -> AppResult<CleanupCounts> {
        Self::purge_project_in_batches(pool, project_id, CLEANUP_BATCH_SIZE, |_| {}).await
    }

    /// [`Self::purge_project`] deleting at most `batch_size` rows per
    /// statement, calling `on_batch` with how many each statement over the
    /// release health tables removed.
    pub async fn purge_project_in_batches(
        pool: &DbPool,
        project_id: i32,
        batch_size: i64,
        mut on_batch: impl FnMut(u64),
    ) -> AppResult<CleanupCounts> {
        // Past any row: what the cleanup takes for "older than" is all of it.
        let cutoff = Utc::now() + chrono::Duration::days(365 * 100);
        let mut counts = CleanupCounts::default();
        Self::purge(
            pool,
            cutoff,
            &[project_id],
            CleanupFilter::all(),
            batch_size,
            &mut counts,
            &mut |_| {},
        )
        .await?;
        // Release health: a row a minute per release and environment, and
        // one per user and day. The cleanup keeps them, having no window
        // for them; a deleted project's go here rather than in one
        // statement with the project row.
        for table in ["session_counts", "session_users", "session_errors"] {
            Self::delete_rows(pool, table, project_id, batch_size, &mut on_batch).await?;
        }
        Ok(counts)
    }

    /// Deletes every row of `project_id` in `table`, at most `batch_size`
    /// per statement.
    ///
    /// A batch is picked by row, not by value: the users of one day share
    /// its date, so "up to the oldest N dates" took a whole day at once,
    /// however many users it had. The tables have composite keys and no id,
    /// hence each backend's own row address.
    async fn delete_rows(
        pool: &DbPool,
        table: &str,
        project_id: i32,
        batch_size: i64,
        on_batch: &mut impl FnMut(u64),
    ) -> AppResult<()> {
        #[cfg(feature = "postgres")]
        let sql = format!(
            "DELETE FROM {table} WHERE ctid = ANY(ARRAY( \
                 SELECT ctid FROM {table} WHERE project_id = $1 LIMIT $2))"
        );
        #[cfg(not(feature = "postgres"))]
        let sql = format!(
            "DELETE FROM {table} WHERE rowid IN ( \
                 SELECT rowid FROM {table} WHERE project_id = $1 LIMIT $2)"
        );
        loop {
            let deleted = sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .bind(project_id)
                .bind(batch_size)
                .execute(pool)
                .await?
                .rows_affected();
            if deleted == 0 {
                return Ok(());
            }
            on_batch(deleted);
            crate::db::maintenance::yield_to_writers().await;
        }
    }

    /// The projects there are, without the ones being deleted: their rows
    /// are on their way out, and nothing should count or age them.
    async fn project_ids(pool: &DbPool) -> AppResult<Vec<i32>> {
        Ok(
            sqlx::query_scalar("SELECT id FROM projects WHERE deleted_at IS NULL ORDER BY id")
                .fetch_all(pool)
                .await?,
        )
    }

    async fn purge(
        pool: &DbPool,
        cutoff: chrono::DateTime<Utc>,
        projects: &[i32],
        filter: CleanupFilter,
        batch_size: i64,
        counts: &mut CleanupCounts,
        on_batch: &mut impl FnMut(&CleanupCounts),
    ) -> AppResult<()> {
        for &project_id in projects {
            if filter.include_transactions {
                while let Some((transactions, spans)) =
                    Self::delete_transaction_batch(pool, project_id, cutoff, batch_size).await?
                {
                    counts.transactions += transactions;
                    counts.spans += spans;
                    on_batch(counts);
                    crate::db::maintenance::yield_to_writers().await;
                }
                // Standalone and Spans v2 rows have no transaction to go with,
                // so they age out by their end time (they carry no ingest
                // time), or their start in a row with none; `count_cleanup`
                // counts the same rows. `idx_spans_standalone_age` holds that
                // expression, so a batch is a range scan, not a pass over
                // every row the project keeps under the write lock.
                loop {
                    let spans = sqlx::query(
                        "DELETE FROM spans WHERE id IN ( \
                             SELECT id FROM spans WHERE project_id = $1 AND transaction_id IS NULL \
                             AND COALESCE(timestamp, start_timestamp) < $2 LIMIT $3)",
                    )
                    .bind(project_id)
                    .bind(cutoff)
                    .bind(batch_size)
                    .execute(pool)
                    .await?
                    .rows_affected() as i64;
                    if spans == 0 {
                        break;
                    }
                    counts.spans += spans;
                    on_batch(counts);
                    crate::db::maintenance::yield_to_writers().await;
                }
                // Web vitals age out with the transactions they were
                // measured on, by when they were.
                while sqlx::query(
                    "DELETE FROM web_vitals WHERE id IN ( \
                         SELECT id FROM web_vitals \
                         WHERE project_id = $1 AND timestamp < $2 LIMIT $3)",
                )
                .bind(project_id)
                .bind(cutoff)
                .bind(batch_size)
                .execute(pool)
                .await?
                .rows_affected()
                    > 0
                {
                    crate::db::maintenance::yield_to_writers().await;
                }
            }

            if filter.include_logs {
                loop {
                    // Logs carry no issue_id and drive no counter: one statement.
                    let logs = sqlx::query(
                        "DELETE FROM logs WHERE id IN ( \
                             SELECT id FROM logs \
                             WHERE project_id = $1 AND ingested_at < $2 LIMIT $3)",
                    )
                    .bind(project_id)
                    .bind(cutoff)
                    .bind(batch_size)
                    .execute(pool)
                    .await?
                    .rows_affected() as i64;
                    if logs == 0 {
                        break;
                    }
                    counts.logs += logs;
                    on_batch(counts);
                    crate::db::maintenance::yield_to_writers().await;
                }
            }

            if filter.include_metrics {
                loop {
                    let metrics = sqlx::query(
                        "DELETE FROM trace_metrics WHERE id IN ( \
                             SELECT id FROM trace_metrics \
                             WHERE project_id = $1 AND ingested_at < $2 LIMIT $3)",
                    )
                    .bind(project_id)
                    .bind(cutoff)
                    .bind(batch_size)
                    .execute(pool)
                    .await?
                    .rows_affected() as i64;
                    if metrics == 0 {
                        break;
                    }
                    counts.metrics += metrics;
                    on_batch(counts);
                    crate::db::maintenance::yield_to_writers().await;
                }
            }

            if filter.include_uptime {
                loop {
                    let checks = sqlx::query(
                        "DELETE FROM uptime_checks WHERE id IN ( \
                             SELECT id FROM uptime_checks \
                             WHERE project_id = $1 AND created_at < $2 LIMIT $3)",
                    )
                    .bind(project_id)
                    .bind(cutoff)
                    .bind(batch_size)
                    .execute(pool)
                    .await?
                    .rows_affected() as i64;
                    if checks == 0 {
                        break;
                    }
                    counts.uptime_checks += checks;
                    on_batch(counts);
                    crate::db::maintenance::yield_to_writers().await;
                }
            }

            // A run still in progress stays: its result would have nothing
            // to update. The timeout sweep ends it first. So do the newest
            // 720 of each environment (`MAX_THRESHOLD`), the most a failure
            // threshold counts: without them a failing job never opens its
            // issue. The probe stops at the 720th newer row, through the
            // `(monitor_environment_id, date_added)` index, instead of
            // counting them all.
            if filter.include_crons {
                loop {
                    let checkins = sqlx::query(
                        "DELETE FROM monitor_checkins WHERE id IN ( \
                             SELECT id FROM monitor_checkins c \
                             WHERE c.project_id = $1 AND c.date_added < $2 \
                             AND c.status <> 'in_progress' \
                             AND EXISTS (SELECT 1 FROM monitor_checkins n \
                                  WHERE n.monitor_environment_id = c.monitor_environment_id \
                                  AND n.date_added > c.date_added \
                                  ORDER BY n.date_added LIMIT 1 OFFSET 719) LIMIT $3)",
                    )
                    .bind(project_id)
                    .bind(cutoff)
                    .bind(batch_size)
                    .execute(pool)
                    .await?
                    .rows_affected() as i64;
                    if checkins == 0 {
                        break;
                    }
                    counts.cron_checkins += checkins;
                    on_batch(counts);
                    crate::db::maintenance::yield_to_writers().await;
                }
            }

            // Their files go in the replay file sweep. The cutoff again outside:
            // Postgres looks only there at a row it waited for, which a segment
            // may have brought up to date.
            if filter.include_replays {
                loop {
                    let replays = sqlx::query(
                        "DELETE FROM replays WHERE project_id = $1 AND id IN ( \
                             SELECT id FROM replays \
                             WHERE project_id = $1 AND last_segment_at < $2 LIMIT $3) \
                         AND last_segment_at < $2",
                    )
                    .bind(project_id)
                    .bind(cutoff)
                    .bind(batch_size)
                    .execute(pool)
                    .await?
                    .rows_affected() as i64;
                    if replays == 0 {
                        break;
                    }
                    counts.replays += replays;
                    on_batch(counts);
                    crate::db::maintenance::yield_to_writers().await;
                }
            }

            // Their files stay until the source-map GC that follows finds
            // nothing else using them: one stored file can serve several.
            if filter.include_debug_files {
                loop {
                    let removed = sqlx::query(
                        "DELETE FROM source_file_metadata WHERE id IN ( \
                             SELECT id FROM source_file_metadata \
                             WHERE project_id = $1 AND last_used_at < $2 LIMIT $3) \
                         AND last_used_at < $2",
                    )
                    .bind(project_id)
                    .bind(cutoff)
                    .bind(batch_size)
                    .execute(pool)
                    .await?
                    .rows_affected() as i64;
                    if removed == 0 {
                        break;
                    }
                    counts.debug_files += removed;
                    on_batch(counts);
                    crate::db::maintenance::yield_to_writers().await;
                }
            }

            // Events (and the issue bookkeeping they drive) only when in scope:
            // a transaction- or log-only purge leaves error history, its issues
            // and the denormalized counters untouched.
            if filter.include_events {
                while let Some((events, issues_removed)) =
                    Self::delete_event_batch(pool, project_id, cutoff, batch_size).await?
                {
                    counts.events += events;
                    counts.issues_removed += issues_removed;
                    on_batch(counts);
                    crate::db::maintenance::yield_to_writers().await;
                }
            }
        }
        Ok(())
    }

    /// Deletes up to `limit` old transactions of one project with their spans.
    /// Returns `(transactions, spans)` removed, or `None` once none are left.
    ///
    /// The batch is pinned in a temp table so the span delete and the
    /// transaction delete act on exactly the same rows. Spans are deleted
    /// explicitly rather than left to the cascade so they can be counted.
    async fn delete_transaction_batch(
        pool: &DbPool,
        project_id: i32,
        cutoff: chrono::DateTime<Utc>,
        limit: i64,
    ) -> AppResult<Option<(i64, i64)>> {
        // Read-then-write: IMMEDIATE on SQLite (see db::begin_write).
        let mut tx = crate::db::begin_write(pool).await?;
        // `WHERE 1 = 0` copies the column types, which differ per backend.
        sqlx::query("CREATE TEMP TABLE cleanup_batch AS SELECT id FROM transactions WHERE 1 = 0")
            .execute(&mut *tx)
            .await?;
        let picked = sqlx::query(
            "INSERT INTO cleanup_batch \
             SELECT id FROM transactions WHERE project_id = $1 AND ingested_at < $2 LIMIT $3",
        )
        .bind(project_id)
        .bind(cutoff)
        .bind(limit)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if picked == 0 {
            // Rolling back also drops the temp table.
            tx.rollback().await?;
            return Ok(None);
        }

        let spans =
            sqlx::query("DELETE FROM spans WHERE transaction_id IN (SELECT id FROM cleanup_batch)")
                .execute(&mut *tx)
                .await?
                .rows_affected() as i64;
        let transactions =
            sqlx::query("DELETE FROM transactions WHERE id IN (SELECT id FROM cleanup_batch)")
                .execute(&mut *tx)
                .await?
                .rows_affected() as i64;
        sqlx::query("DROP TABLE cleanup_batch")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Some((transactions, spans)))
    }

    /// Deletes up to `limit` old events of one project, keeps their issues'
    /// counters in step, and removes the issues this batch left empty.
    /// Returns `(events, issues_removed)`, or `None` once none are left.
    ///
    /// `None` is decided by what the batch picked, not by what it deleted: on
    /// Postgres a user deleting an issue mid-batch takes the picked events
    /// with it, and a batch that deleted nothing is not the last one.
    ///
    /// Only issues this batch touched can be removed: an issue that was
    /// already empty is not the cleanup's to delete.
    async fn delete_event_batch(
        pool: &DbPool,
        project_id: i32,
        cutoff: chrono::DateTime<Utc>,
        limit: i64,
    ) -> AppResult<Option<(i64, i64)>> {
        // Read-then-write: IMMEDIATE on SQLite (see db::begin_write).
        let mut tx = crate::db::begin_write(pool).await?;
        sqlx::query(
            "CREATE TEMP TABLE cleanup_batch AS SELECT id, issue_id FROM events WHERE 1 = 0",
        )
        .execute(&mut *tx)
        .await?;
        let picked = sqlx::query(
            "INSERT INTO cleanup_batch \
             SELECT id, issue_id FROM events WHERE project_id = $1 AND ingested_at < $2 LIMIT $3",
        )
        .bind(project_id)
        .bind(cutoff)
        .bind(limit)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if picked == 0 {
            tx.rollback().await?;
            return Ok(None);
        }

        // Subtract from each issue the number of its events this batch removes. Rows
        // with no issue (legacy transaction rows, other non-error types) never
        // incremented a counter, so they are left out.
        sqlx::query(
            r#"
            UPDATE issues SET
                stored_event_count = stored_event_count - b.n,
                digested_event_count = digested_event_count - b.n
            FROM (
                SELECT issue_id, COUNT(*) AS n FROM cleanup_batch
                WHERE issue_id IS NOT NULL GROUP BY issue_id
            ) AS b
            WHERE issues.id = b.issue_id
            "#,
        )
        .execute(&mut *tx)
        .await?;
        // A snooze measures new events from the count it was archived at,
        // which drops with the issue's: Sentry's `times_seen` never does.
        sqlx::query(
            r#"
            UPDATE issue_snoozes SET times_seen = times_seen - b.n
            FROM (
                SELECT issue_id, COUNT(*) AS n FROM cleanup_batch
                WHERE issue_id IS NOT NULL GROUP BY issue_id
            ) AS b
            WHERE issue_snoozes.issue_id = b.issue_id
            "#,
        )
        .execute(&mut *tx)
        .await?;

        // The project gives up exactly what its issues just gave up, in the
        // same commit, so a run cut short between batches leaves it right. A
        // delta costs one batch, where summing the issues would scan every
        // issue of the project under SQLite's write lock. It is also safe
        // against ingestion: on Postgres a sum read from the statement's
        // snapshot misses an in-flight `+ 1` and writes over it once the row
        // lock is released, while `count - n` re-reads the committed value.
        sqlx::query(
            r#"
            UPDATE projects SET
                stored_event_count = stored_event_count - b.n,
                digested_event_count = digested_event_count - b.n
            FROM (
                SELECT COUNT(*) AS n FROM cleanup_batch c
                JOIN issues i ON i.id = c.issue_id
            ) AS b
            WHERE projects.id = $1
            "#,
        )
        .bind(project_id)
        .execute(&mut *tx)
        .await?;

        let events = sqlx::query("DELETE FROM events WHERE id IN (SELECT id FROM cleanup_batch)")
            .execute(&mut *tx)
            .await?
            .rows_affected() as i64;

        // No ghost shells: an issue this batch emptied goes with its events.
        let issues_removed = sqlx::query(
            "DELETE FROM issues WHERE id IN (SELECT issue_id FROM cleanup_batch) \
             AND NOT EXISTS (SELECT 1 FROM events e WHERE e.issue_id = issues.id)",
        )
        .execute(&mut *tx)
        .await?
        .rows_affected() as i64;

        sqlx::query("DROP TABLE cleanup_batch")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Some((events, issues_removed)))
    }

    /// Counts what a cleanup at `cutoff` would remove. Retention is keyed on
    /// `ingested_at` (server receipt time, not client-controlled), except for
    /// standalone spans, which have none and are keyed on their own
    /// `timestamp` (their `start_timestamp` without one), set by the SDK. A
    /// transaction's spans are estimated through it since they go with it
    /// (see [`Self::estimate_transaction_spans`]); standalone ones are
    /// counted. An issue is "removed" when it has events but none survive
    /// the cutoff.
    ///
    /// The scope is written as `project_id IN (...)` rather than
    /// `$n IS NULL OR project_id = $m`: the planner cannot use an index for the
    /// latter, while the former is a range scan of each project's
    /// `(project_id, ingested_at)` index instead of a pass over every row.
    async fn count_cleanup(
        pool: &DbPool,
        cutoff: chrono::DateTime<Utc>,
        project_id: Option<i32>,
        filter: CleanupFilter,
    ) -> AppResult<CleanupCounts> {
        let (events, issues_removed, logs, metrics, uptime_checks, cron_checkins): (
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
        ) = sqlx::query_as(
            r#"
            SELECT
                (SELECT COUNT(*) FROM events e
                    WHERE e.ingested_at < $1
                      AND e.project_id IN (SELECT id FROM projects WHERE $2 IS NULL OR id = $3)),
                (SELECT COUNT(*) FROM issues i
                    WHERE ($4 IS NULL OR i.project_id = $5)
                      AND EXISTS (SELECT 1 FROM events e2 WHERE e2.issue_id = i.id)
                      AND NOT EXISTS (
                          SELECT 1 FROM events e3 WHERE e3.issue_id = i.id AND e3.ingested_at >= $6
                      )),
                (SELECT COUNT(*) FROM logs l
                    WHERE l.ingested_at < $7
                      AND l.project_id IN (SELECT id FROM projects WHERE $8 IS NULL OR id = $9)),
                (SELECT COUNT(*) FROM trace_metrics m
                    WHERE m.ingested_at < $10
                      AND m.project_id IN (SELECT id FROM projects WHERE $11 IS NULL OR id = $12)),
                (SELECT COUNT(*) FROM uptime_checks u
                    WHERE u.created_at < $13
                      AND u.project_id IN (SELECT id FROM projects WHERE $14 IS NULL OR id = $15)),
                (SELECT COUNT(*) FROM monitor_checkins c
                    WHERE c.date_added < $16 AND c.status <> 'in_progress'
                      AND EXISTS (SELECT 1 FROM monitor_checkins n
                           WHERE n.monitor_environment_id = c.monitor_environment_id
                           AND n.date_added > c.date_added
                           ORDER BY n.date_added LIMIT 1 OFFSET 719)
                      AND c.project_id IN (SELECT id FROM projects WHERE $17 IS NULL OR id = $18))
            "#,
        )
        .bind(cutoff)
        .bind(project_id)
        .bind(project_id)
        .bind(project_id)
        .bind(project_id)
        .bind(cutoff)
        .bind(cutoff)
        .bind(project_id)
        .bind(project_id)
        .bind(cutoff)
        .bind(project_id)
        .bind(project_id)
        .bind(cutoff)
        .bind(project_id)
        .bind(project_id)
        .bind(cutoff)
        .bind(project_id)
        .bind(project_id)
        .fetch_one(pool)
        .await?;

        // Spans need each project's own transaction count to scale its sample.
        let (mut transactions, mut spans) = (0, 0);
        if filter.include_transactions {
            let projects: Vec<(i32, i64)> = sqlx::query_as(
                "SELECT p.id, (SELECT COUNT(*) FROM transactions t \
                     WHERE t.project_id = p.id AND t.ingested_at < $1) \
                 FROM projects p WHERE $2 IS NULL OR p.id = $3",
            )
            .bind(cutoff)
            .bind(project_id)
            .bind(project_id)
            .fetch_all(pool)
            .await?;
            for (id, count) in projects {
                transactions += count;
                spans += Self::estimate_transaction_spans(pool, id, cutoff, count).await?;
            }
            // The standalone spans `purge` deletes, by the same predicate.
            let standalone: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM spans WHERE transaction_id IS NULL \
                 AND COALESCE(timestamp, start_timestamp) < $1 \
                 AND project_id IN (SELECT id FROM projects WHERE $2 IS NULL OR id = $3)",
            )
            .bind(cutoff)
            .bind(project_id)
            .bind(project_id)
            .fetch_one(pool)
            .await?;
            spans += standalone;
        }

        let mut replays = 0;
        if filter.include_replays {
            replays = sqlx::query_scalar(
                "SELECT COUNT(*) FROM replays WHERE last_segment_at < $1 \
                 AND project_id IN (SELECT id FROM projects WHERE $2 IS NULL OR id = $3)",
            )
            .bind(cutoff)
            .bind(project_id)
            .bind(project_id)
            .fetch_one(pool)
            .await?;
        }

        let mut debug_files = 0;
        if filter.include_debug_files {
            debug_files = sqlx::query_scalar(
                "SELECT COUNT(*) FROM source_file_metadata WHERE last_used_at < $1 \
                 AND project_id IN (SELECT id FROM projects WHERE $2 IS NULL OR id = $3)",
            )
            .bind(cutoff)
            .bind(project_id)
            .bind(project_id)
            .fetch_one(pool)
            .await?;
        }

        // Mask out categories the filter excludes. An issue can only be emptied
        // when its events are in scope, so it tracks that flag.
        Ok(CleanupCounts {
            events: if filter.include_events { events } else { 0 },
            transactions,
            spans,
            logs: if filter.include_logs { logs } else { 0 },
            metrics: if filter.include_metrics { metrics } else { 0 },
            issues_removed: if filter.include_events {
                issues_removed
            } else {
                0
            },
            source_maps: 0,
            plugin_rows: 0,
            uptime_checks: if filter.include_uptime {
                uptime_checks
            } else {
                0
            },
            cron_checkins: if filter.include_crons {
                cron_checkins
            } else {
                0
            },
            replays,
            debug_files,
            debug_files_bytes: 0,
        })
    }

    /// Everything the storage page shows, each table read once: the age
    /// breakdown's grouped pass is also every project's exact row count, and
    /// the summary is the projects' sum. Reading the summary, the projects and
    /// the age apart counted each table three times and estimated spans
    /// twice, which on a large instance took longer than a client waits.
    pub async fn snapshot(pool: &DbPool) -> AppResult<StorageSnapshot> {
        let age = Self::age_breakdown(pool).await?;
        let projects = Self::projects_from(pool, &age).await?;
        let sum = |count: fn(&ProjectStorage) -> i64| projects.iter().map(count).sum();
        let summary = StorageSummary {
            total_db_size_bytes: crate::db::maintenance::size_bytes(pool).await?,
            events_count: sum(|p| p.events_count),
            transactions_count: sum(|p| p.transactions_count),
            spans_count: sum(|p| p.spans_count),
            logs_count: sum(|p| p.logs_count),
            metrics_count: sum(|p| p.metrics_count),
            uptime_checks_count: sum(|p| p.uptime_checks_count),
            cron_checkins_count: sum(|p| p.cron_checkins_count),
            source_maps: Self::source_map_storage(pool).await?,
        };
        Ok(StorageSnapshot {
            summary,
            projects,
            age,
        })
    }

    /// Per-project storage breakdown (one row per project, including empty ones).
    pub async fn by_project(pool: &DbPool) -> AppResult<Vec<ProjectStorage>> {
        Ok(Self::snapshot(pool).await?.projects)
    }

    /// The per-project breakdown over an age breakdown just read.
    ///
    /// Row counts are exact, the totals of `age`. `estimated_bytes` is the
    /// JSON payload length the project holds, estimated from a sample of its
    /// rows per table (see [`Self::estimate_bytes`]); summing every
    /// payload meant reading the whole database on each load of the storage
    /// page.
    async fn projects_from(pool: &DbPool, age: &StorageAge) -> AppResult<Vec<ProjectStorage>> {
        // (id, name, source_maps)
        let rows: Vec<(i32, String, i64)> = sqlx::query_as(
            r#"
            SELECT
                p.id,
                p.name,
                (SELECT COUNT(*) FROM source_file_metadata m WHERE m.project_id = p.id) AS source_maps_count
            FROM projects p
            WHERE p.deleted_at IS NULL
            ORDER BY p.id
            "#,
        )
        .fetch_all(pool)
        .await?;
        // Grouped, one pass: no index answers it, and counted per project
        // Postgres read all of `spans` once for each.
        let standalone: Vec<(i32, i64)> = sqlx::query_as(
            "SELECT project_id, COUNT(*) FROM spans WHERE transaction_id IS NULL GROUP BY project_id",
        )
        .fetch_all(pool)
        .await?;
        // Exact: each attachment row carries its size.
        let attachments: Vec<(i32, i64)> = sqlx::query_as(
            "SELECT project_id, CAST(SUM(size) AS BIGINT) FROM event_attachments GROUP BY project_id",
        )
        .fetch_all(pool)
        .await?;

        // Exact: each replay row carries its file's size.
        let replay_bytes: Vec<(i32, i64)> = sqlx::query_as(
            "SELECT project_id, CAST(SUM(size_bytes) AS BIGINT) FROM replays GROUP BY project_id",
        )
        .fetch_all(pool)
        .await?;

        let mut breakdown = Vec::with_capacity(rows.len());
        for (project_id, project_name, source_maps_count) in rows {
            let standalone_spans = standalone
                .iter()
                .find(|(id, _)| *id == project_id)
                .map_or(0, |(_, n)| *n);
            // A project created after the age was read has no rows in it yet.
            let total = |kind: fn(&ProjectAge) -> &KindAge| {
                age.projects
                    .iter()
                    .find(|a| a.project_id == project_id)
                    .map_or(0, |a| kind(a).counts.iter().sum())
            };
            let events_count = total(|a| &a.events);
            let transactions_count = total(|a| &a.transactions);
            let logs_count = total(|a| &a.logs);
            let metrics_count = total(|a| &a.metrics);
            let uptime_checks_count = total(|a| &a.uptime);
            let cron_checkins_count = total(|a| &a.crons);
            let replays_count = total(|a| &a.replays);
            let replays_bytes = replay_bytes
                .iter()
                .find(|(id, _)| *id == project_id)
                .map_or(0, |(_, n)| *n);
            let spans_count = standalone_spans
                + Self::estimate_transaction_spans(
                    pool,
                    project_id,
                    all_ingested(),
                    transactions_count,
                )
                .await?;
            let attachment_bytes = attachments
                .iter()
                .find(|(id, _)| *id == project_id)
                .map_or(0, |(_, n)| *n);
            let events_bytes = Self::estimate_bytes(pool, EVENTS_SAMPLE, project_id, events_count)
                .await?
                + attachment_bytes;
            let transactions_bytes =
                Self::estimate_bytes(pool, TRANSACTIONS_SAMPLE, project_id, transactions_count)
                    .await?
                    + Self::estimate_bytes(pool, SPANS_SAMPLE, project_id, spans_count).await?;
            let logs_bytes =
                Self::estimate_bytes(pool, LOGS_SAMPLE, project_id, logs_count).await?;
            let metrics_bytes =
                Self::estimate_bytes(pool, METRICS_SAMPLE, project_id, metrics_count).await?;
            let uptime_bytes =
                Self::estimate_bytes(pool, UPTIME_SAMPLE, project_id, uptime_checks_count).await?;
            let crons_bytes =
                Self::estimate_bytes(pool, CRONS_SAMPLE, project_id, cron_checkins_count).await?;
            breakdown.push(ProjectStorage {
                project_id,
                project_name,
                events_count,
                transactions_count,
                spans_count,
                logs_count,
                metrics_count,
                uptime_checks_count,
                cron_checkins_count,
                source_maps_count,
                estimated_bytes: events_bytes
                    + transactions_bytes
                    + logs_bytes
                    + metrics_bytes
                    + uptime_bytes
                    + crons_bytes
                    + replays_bytes,
                events_bytes,
                transactions_bytes,
                logs_bytes,
                metrics_bytes,
                uptime_bytes,
                crons_bytes,
                replays_count,
                replays_bytes,
            });
        }
        Ok(breakdown)
    }

    /// Payload bytes `count` rows hold, estimated as the bytes of a sample of
    /// the project's rows scaled by `count`. Exact whenever the project
    /// has no more rows than the sample.
    ///
    /// ponytail: the newest rows stand in for all of them, so a project whose
    /// payloads changed size over time is off by that drift. Store each row's
    /// size at ingest if an exact figure is ever needed.
    async fn estimate_bytes(
        pool: &DbPool,
        sample_sql: &'static str,
        project_id: i32,
        count: i64,
    ) -> AppResult<i64> {
        if count == 0 {
            return Ok(0);
        }
        let (bytes, sampled): (i64, i64) = sqlx::query_as(sample_sql)
            .bind(project_id)
            .bind(SIZE_SAMPLE_ROWS)
            .fetch_one(pool)
            .await?;
        Ok(scale_sample(bytes, sampled, SIZE_SAMPLE_ROWS, count))
    }

    /// Spans under a project's `transactions` transactions ingested before
    /// `cutoff`, scaled from a random sample of them (see
    /// [`TRANSACTION_SPANS_SAMPLE`]). Exact whenever there are no more of them
    /// than the sample.
    ///
    /// ponytail: a sample, so a project whose span counts vary wildly per
    /// transaction lands a few percent off (8% on a 37M-span production total).
    /// A `span_count` column on `transactions`, written at ingest, would make
    /// it exact.
    async fn estimate_transaction_spans(
        pool: &DbPool,
        project_id: i32,
        cutoff: chrono::DateTime<Utc>,
        transactions: i64,
    ) -> AppResult<i64> {
        if transactions == 0 {
            return Ok(0);
        }
        let (spans, sampled): (i64, i64) = sqlx::query_as(TRANSACTION_SPANS_SAMPLE)
            .bind(project_id)
            .bind(cutoff)
            .bind(SPAN_SAMPLE_ROWS)
            .fetch_one(pool)
            .await?;
        Ok(scale_sample(spans, sampled, SPAN_SAMPLE_ROWS, transactions))
    }

    /// How long ago each project's data arrived, per kind, in the
    /// [`AGE_BUCKET_DAYS`] buckets. One grouped pass per table over its
    /// `(project_id, ingested_at)` index.
    pub async fn age_breakdown(pool: &DbPool) -> AppResult<StorageAge> {
        let now = Utc::now();
        let cuts: Vec<chrono::DateTime<Utc>> = AGE_BUCKET_DAYS
            .iter()
            .map(|d| now - chrono::Duration::days(*d))
            .collect();
        let mut projects: Vec<ProjectAge> = Self::project_ids(pool)
            .await?
            .into_iter()
            .map(|project_id| ProjectAge {
                project_id,
                events: empty_age(),
                transactions: empty_age(),
                logs: empty_age(),
                metrics: empty_age(),
                uptime: empty_age(),
                crons: empty_age(),
                replays: empty_age(),
            })
            .collect();
        for (table, sql) in [
            ("events", age_sql!("events")),
            ("transactions", age_sql!("transactions")),
            ("logs", age_sql!("logs")),
            ("trace_metrics", age_sql!("trace_metrics")),
            ("uptime_checks", age_sql!("uptime_checks", "created_at")),
            (
                "monitor_checkins",
                age_sql!("monitor_checkins", "date_added"),
            ),
            ("replays", age_sql!("replays", "last_segment_at")),
        ] {
            // (project, newer than each cut, total, oldest)
            type AgeRow = (
                i32,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                i64,
                Option<chrono::DateTime<Utc>>,
            );
            let mut query = sqlx::query_as::<_, AgeRow>(sql);
            for cut in &cuts {
                query = query.bind(*cut);
            }
            for (project_id, c0, c1, c2, c3, c4, c5, total, oldest) in query.fetch_all(pool).await?
            {
                let Some(row) = projects.iter_mut().find(|p| p.project_id == project_id) else {
                    continue;
                };
                // Cumulative "newer than" counts, turned into one per bucket.
                let newer = [c0, c1, c2, c3, c4, c5, total];
                let counts = newer
                    .iter()
                    .enumerate()
                    .map(|(i, n)| if i == 0 { *n } else { n - newer[i - 1] })
                    .collect();
                let age = KindAge { counts, oldest };
                match table {
                    "events" => row.events = age,
                    "transactions" => row.transactions = age,
                    "logs" => row.logs = age,
                    "trace_metrics" => row.metrics = age,
                    "uptime_checks" => row.uptime = age,
                    "replays" => row.replays = age,
                    _ => row.crons = age,
                }
            }
        }
        Ok(StorageAge {
            bucket_days: AGE_BUCKET_DAYS.to_vec(),
            projects,
        })
    }

    /// Instance-wide storage summary (row counts + DB size + source-map weight).
    /// The counts are the projects' of [`Self::by_project`].
    pub async fn global_summary(pool: &DbPool) -> AppResult<StorageSummary> {
        Ok(Self::snapshot(pool).await?.summary)
    }

    /// Exact source-map storage weight, summed from `chunk.size` + `source_file.size`.
    ///
    /// Scalar subqueries + `COALESCE(SUM(...), 0)` keep it portable across Postgres
    /// and SQLite and well-defined on an empty database (zeros, never NULL).
    pub async fn source_map_storage(pool: &DbPool) -> AppResult<SourceMapStorage> {
        let (chunk_bytes, source_file_bytes, file_count): (i64, i64, i64) = sqlx::query_as(
            r#"
            SELECT
                (SELECT COALESCE(SUM(size), 0) FROM chunk)       AS chunk_bytes,
                (SELECT COALESCE(SUM(size), 0) FROM source_file) AS source_file_bytes,
                (SELECT COUNT(*) FROM source_file)               AS file_count
            "#,
        )
        .fetch_one(pool)
        .await?;

        Ok(SourceMapStorage {
            chunk_bytes,
            source_file_bytes,
            total_bytes: chunk_bytes + source_file_bytes,
            file_count,
        })
    }
}

fn empty_age() -> KindAge {
    KindAge {
        counts: vec![0; AGE_BUCKET_DAYS.len() + 1],
        oldest: None,
    }
}

/// A cutoff past every row ingested so far, for estimates over all of them.
fn all_ingested() -> chrono::DateTime<Utc> {
    Utc::now() + chrono::Duration::days(1)
}

/// Scales a sample's `bytes` over `sampled` rows, read with `limit`, to
/// `count` rows.
///
/// A sample short of the limit already holds every row the project has, so
/// its bytes are the exact figure. `count` was read in an earlier query, and
/// a cleanup deleting rows in between would otherwise scale what is left by
/// the count from before it.
fn scale_sample(bytes: i64, sampled: i64, limit: i64, count: i64) -> i64 {
    if sampled < limit {
        return bytes;
    }
    (i128::from(bytes) * i128::from(count) / i128::from(sampled)) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_sample_is_exact_whatever_the_stale_count() {
        // 100 counted, 90 deleted before the sample: the 10 left are the answer.
        assert_eq!(scale_sample(1_000, 10, SIZE_SAMPLE_ROWS, 100), 1_000);
        assert_eq!(scale_sample(0, 0, SIZE_SAMPLE_ROWS, 5), 0);
    }

    #[test]
    fn kept_figures_answer_at_once_unless_a_cleanup_changed_them() {
        let read_at = Utc::now();
        let job = |state, finished_at| CleanupStatus {
            state,
            finished_at,
            ..CleanupStatus::default()
        };
        let idle = job(CleanupState::Idle, None);
        let later = read_at + chrono::Duration::minutes(SNAPSHOT_TTL_MINUTES + 1);

        assert_eq!(serve(read_at, read_at, &idle), Serve::Kept);
        assert_eq!(serve(read_at, later, &idle), Serve::KeptAndRefresh);
        // A refresh would compete with the cleanup for the same rows.
        assert_eq!(
            serve(read_at, later, &job(CleanupState::Running, None)),
            Serve::Kept
        );
        assert_eq!(
            serve(
                read_at,
                read_at,
                &job(CleanupState::Completed, Some(read_at))
            ),
            Serve::Read
        );
    }

    #[test]
    fn a_read_begun_after_the_cleanup_is_shared_with_requests_that_waited_for_it() {
        let finished = Utc::now();
        let job = CleanupStatus {
            state: CleanupState::Completed,
            finished_at: Some(finished),
            ..CleanupStatus::default()
        };
        // Began after the cleanup, so a request that arrived while it ran
        // takes it rather than reading again.
        assert!(!cleaned_since(
            finished + chrono::Duration::seconds(1),
            &job
        ));
        assert!(cleaned_since(finished - chrono::Duration::seconds(1), &job));
    }

    #[test]
    fn full_sample_scales_to_the_count() {
        assert_eq!(
            scale_sample(2_000, SIZE_SAMPLE_ROWS, SIZE_SAMPLE_ROWS, 450),
            4_500
        );
    }
}
