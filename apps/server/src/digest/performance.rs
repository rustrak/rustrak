//! The N+1 queries of stored transactions, turned into performance issues.
//!
//! Rustrak stores a transaction inline, while the SDK waits, and has no
//! digest stage for it; this is that stage. Ingest only hands over the
//! spans of a transaction it stored ([`Detection`]), on a bounded queue it
//! never waits on. A background task runs [`n_plus_one::detect`] on them
//! and writes each N+1 found as an occurrence event to the spool, where the
//! error digest groups it into an issue of category `performance` and fires
//! the alert rules, as it does for an error.
//!
//! Occurrences group as Sentry's do, by [`Problem::fingerprint`]: the same
//! N+1 reached from two endpoints is one issue. An occurrence is one event
//! per fingerprint and transaction, with an id derived from both, so a
//! replayed occurrence is the same event.
//!
//! An occurrence does not count against the event quota: it comes from a
//! transaction already stored, and transactions do not count either. What
//! bounds them is [`NPlusOneConfig::max_events_per_hour`], the occurrences
//! stored per issue and hour, without which a slow endpoint hit every second
//! would fill the events table. The count is kept in memory, per process,
//! and starts over when it restarts.
//!
//! The queue is in memory. A transaction the process stored and did not get
//! to look at before it stopped is not looked at again: a missed occurrence
//! of an N+1 the next request repeats.
//!
//! [`n_plus_one::detect`]: crate::services::n_plus_one::detect

use crate::config::NPlusOneConfig;
use crate::db::DbPool;
use crate::digest::processors::Processors;
use crate::ingest::EventMetadata;
use crate::services::n_plus_one::{self, Problem, Trace};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// The `issue_type` of an N+1 issue. `issues.issue_type` is a VARCHAR(20),
/// too short for Sentry's slug ([`SENTRY_ISSUE_TYPE`]).
pub const ISSUE_TYPE: &str = "n_plus_one_db";
/// The `issue_category` of every performance issue.
pub const CATEGORY: &str = "performance";
/// Sentry's slug for this issue type (`PerformanceNPlusOneGroupType`), what
/// the Sentry-compatible API reports.
pub const SENTRY_ISSUE_TYPE: &str = "performance_n_plus_one_db_queries";
/// Sentry's category for this issue type (`GroupCategory.DB_QUERY`), which
/// replaced `performance` there.
pub const SENTRY_CATEGORY: &str = "db_query";
/// The issue's title, before the query.
pub const TITLE: &str = "N+1 Query";

/// Transactions waiting to be looked at. Past it, a transaction is stored
/// and not looked at.
const QUEUE_CAPACITY: usize = 256;

/// A stored transaction's spans, and what its occurrences repeat of it.
pub struct Detection {
    pub project_id: i32,
    /// The `transactions` row.
    pub transaction_id: Uuid,
    /// The SDK's event id of the transaction.
    pub event_id: Uuid,
    pub transaction: String,
    pub timestamp: DateTime<Utc>,
    pub duration_ms: Option<f64>,
    pub platform: String,
    pub environment: String,
    pub release: String,
    pub trace_id: Option<String>,
    pub ingested_at: DateTime<Utc>,
    pub trace: Trace,
}

/// The queue, its worker and the per-issue cap.
pub struct PerformanceIssues {
    config: NPlusOneConfig,
    queue: tokio::sync::mpsc::Sender<Detection>,
    /// Shared by every run of the supervised worker.
    receiver: Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<Detection>>>,
    started: AtomicBool,
    /// Submitted and not finished, so tests can wait for the queue to drain.
    #[cfg(feature = "test-seams")]
    pending: Arc<std::sync::atomic::AtomicUsize>,
    /// The current hour, and (project, grouping key hash) to the
    /// occurrences stored in it.
    stored: Mutex<(i64, HourCounts)>,
}

/// Occurrences stored this hour, per (project, grouping key hash).
type HourCounts = HashMap<(i32, String), u32>;

impl PerformanceIssues {
    pub fn new(config: &NPlusOneConfig) -> Self {
        let (queue, receiver) = tokio::sync::mpsc::channel(QUEUE_CAPACITY);
        Self {
            config: config.clone(),
            queue,
            receiver: Arc::new(tokio::sync::Mutex::new(receiver)),
            started: AtomicBool::new(false),
            #[cfg(feature = "test-seams")]
            pending: Arc::default(),
            stored: Mutex::default(),
        }
    }

    /// Whether ingest should hand transactions over at all.
    pub fn enabled(&self) -> bool {
        self.config.enabled
    }

    /// Queues a stored transaction to be looked at, starting the worker the
    /// first time. Never waits: a full queue drops it.
    pub fn submit(processors: &Arc<Processors>, pool: &DbPool, detection: Detection) {
        let this = &processors.performance;
        #[cfg(feature = "test-seams")]
        this.pending.fetch_add(1, Ordering::SeqCst);
        if let Err(e) = this.queue.try_send(detection) {
            #[cfg(feature = "test-seams")]
            this.pending.fetch_sub(1, Ordering::SeqCst);
            log::debug!("N+1 detection skipped a transaction: {e}");
            return;
        }
        if !this.started.swap(true, Ordering::SeqCst) {
            let _on = processors.errors.runtime().map(|runtime| runtime.enter());
            let (processors, pool) = (Arc::clone(processors), pool.clone());
            crate::workers::supervise("n+1 detection", move || {
                Self::run(Arc::clone(&processors), pool.clone())
            });
        }
    }

    /// Waits until every transaction submitted so far is looked at and its
    /// occurrences are in the spool.
    #[cfg(feature = "test-seams")]
    #[doc(hidden)]
    pub async fn idle_for_test(&self) {
        while self.pending.load(Ordering::SeqCst) > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }

    async fn run(processors: Arc<Processors>, pool: DbPool) {
        let receiver = Arc::clone(&processors.performance.receiver);
        let mut receiver = receiver.lock().await;
        while let Some(detection) = receiver.recv().await {
            #[cfg(feature = "test-seams")]
            let _done = Done(Arc::clone(&processors.performance.pending));
            if let Err(e) = Self::handle(&processors, &pool, detection).await {
                log::warn!("N+1 detection failed for a transaction: {e:?}");
            }
        }
    }

    /// Looks for N+1 queries in one transaction and spools an occurrence for
    /// each one its issue still has room for.
    async fn handle(
        processors: &Arc<Processors>,
        pool: &DbPool,
        detection: Detection,
    ) -> crate::error::AppResult<()> {
        let config = processors.performance.config.clone();
        // Fingerprinting a thousand queries is CPU work: off the runtime.
        let (detection, problems) = tokio::task::spawn_blocking(move || {
            let started = std::time::Instant::now();
            let problems = n_plus_one::detect(&detection.trace, &config);
            log::debug!(
                "N+1 detection: {} spans of {} in {:?}, {} found",
                detection.trace.spans.len(),
                detection.transaction,
                started.elapsed(),
                problems.len()
            );
            (detection, problems)
        })
        .await
        .map_err(|e| crate::error::AppError::Internal(format!("N+1 detection panicked: {e}")))?;

        for problem in &problems {
            let key = grouping_key(&problem.fingerprint);
            let key_hash = crate::services::hash_grouping_key(&key);
            // Turned away like an event while the server drains or the spool
            // is full, before it takes one of the hour's slots.
            let pending = processors
                .errors
                .pending()
                .counts(detection.project_id)
                .installation;
            if processors.admit(pending).is_err() {
                return Ok(());
            }
            let now = Utc::now();
            if !processors
                .performance
                .take_slot(detection.project_id, &key_hash, now)
            {
                continue;
            }
            let event_id = occurrence_event_id(detection.event_id, &key);
            let event = occurrence_event(&detection, problem, event_id);
            let metadata = EventMetadata {
                event_id: event_id.simple().to_string(),
                project_id: detection.project_id,
                ingested_at: detection.ingested_at,
                remote_addr: None,
            };
            let spooled = crate::ingest::pipeline::enqueue_uncounted(
                processors,
                pool,
                event_id,
                metadata,
                bytes::Bytes::from(event.to_string()),
            )
            .await;
            if let Err(e) = spooled {
                // The file is written atomically, so a failure almost
                // always left none: the slot goes to the issue's next
                // occurrence. Only a failed directory sync leaves one, which
                // recovery stores one over the cap.
                processors
                    .performance
                    .give_back_slot(detection.project_id, &key_hash, now);
                return Err(e);
            }
        }
        Ok(())
    }

    /// Whether the issue with `key_hash` may store one more occurrence this
    /// hour, counting it if so.
    fn take_slot(&self, project_id: i32, key_hash: &str, now: DateTime<Utc>) -> bool {
        let max = self.config.max_events_per_hour;
        if max == 0 {
            return true;
        }
        let hour = now.timestamp() / 3600;
        let mut stored = self.stored.lock().unwrap_or_else(|e| e.into_inner());
        let (current, counts) = &mut *stored;
        // Last hour's counts are of no more use.
        if *current != hour {
            counts.clear();
            *current = hour;
        }
        let count = counts
            .entry((project_id, key_hash.to_string()))
            .or_insert(0);
        if *count >= max {
            return false;
        }
        *count += 1;
        true
    }

    /// Gives back the slot [`Self::take_slot`] counted at `now` for an
    /// occurrence that never reached the spool.
    fn give_back_slot(&self, project_id: i32, key_hash: &str, now: DateTime<Utc>) {
        let hour = now.timestamp() / 3600;
        let mut stored = self.stored.lock().unwrap_or_else(|e| e.into_inner());
        let (current, counts) = &mut *stored;
        if *current == hour {
            if let Some(count) = counts.get_mut(&(project_id, key_hash.to_string())) {
                *count = count.saturating_sub(1);
            }
        }
    }
}

/// Counts a submitted transaction as finished when dropped, even by a panic.
#[cfg(feature = "test-seams")]
struct Done(Arc<std::sync::atomic::AtomicUsize>);

#[cfg(feature = "test-seams")]
impl Drop for Done {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The grouping key of an N+1 issue: one issue per
/// [`Problem::fingerprint`].
pub fn grouping_key(fingerprint: &str) -> String {
    format!("{ISSUE_TYPE}:{fingerprint}")
}

/// The id of the occurrence of `key` in the transaction `event_id`: the same
/// for a replay, so it is stored once.
fn occurrence_event_id(event_id: Uuid, key: &str) -> Uuid {
    let digest = Sha256::new()
        .chain_update(event_id.as_bytes())
        .chain_update(key.as_bytes())
        .finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    Uuid::from_bytes(bytes)
}

/// The occurrence event the digest stores for `problem`. Lean on purpose:
/// the transaction's request, user and tags stay with the transaction, and
/// the queries are their shapes. A shape keeps what is in double quotes or
/// backticks, read as a name: a SQLite string written `"value"` stays in
/// it, and a MySQL one when the span does not name its `db.system`.
///
/// `message` is what a server without performance issues makes of it: an
/// event readable as what it is.
fn occurrence_event(detection: &Detection, problem: &Problem, event_id: Uuid) -> Value {
    let mut evidence = json!(problem);
    evidence["transaction_id"] = json!(detection.transaction_id);
    evidence["transaction_event_id"] = json!(detection.event_id.simple().to_string());
    evidence["transaction_duration_ms"] = json!(detection.duration_ms);
    let mut event = json!({
        "type": "transaction",
        "event_id": event_id.simple().to_string(),
        "timestamp": detection.timestamp.to_rfc3339(),
        "level": "info",
        "transaction": detection.transaction,
        "culprit": detection.transaction,
        "message": format!("{TITLE}: {}", problem.query),
        "contexts": {
            "trace": {
                "trace_id": detection.trace_id,
                "span_id": detection.trace.root_span_id,
                "op": detection.trace.root_op,
            }
        },
        "occurrence": {
            "type": ISSUE_TYPE,
            "fingerprint": [problem.fingerprint],
            "title": TITLE,
            "subtitle": problem.query,
            "evidence": evidence,
        },
    });
    for (key, value) in [
        ("platform", &detection.platform),
        ("environment", &detection.environment),
        ("release", &detection.release),
    ] {
        if !value.is_empty() {
            event[key] = json!(value);
        }
    }
    event
}

/// What the digest reads of an occurrence event.
pub struct Occurrence {
    pub grouping_key: String,
    pub query: String,
}

impl Occurrence {
    /// The occurrence `event` carries, if it is one. Only this stage writes
    /// one: ingest takes it out of an SDK's event.
    pub fn from_event(event: &Value) -> Option<Self> {
        let occurrence = event.get("occurrence")?;
        if occurrence.get("type")?.as_str()? != ISSUE_TYPE {
            return None;
        }
        let fingerprint = occurrence.get("fingerprint")?.get(0)?.as_str()?;
        Some(Self {
            grouping_key: grouping_key(fingerprint),
            query: occurrence.get("subtitle")?.as_str()?.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Half past `hour`, counted from the epoch.
    fn at(hour: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(hour * 3600 + 1800, 0).unwrap()
    }

    #[test]
    fn a_slot_given_back_goes_to_the_issues_next_occurrence() {
        let issues = PerformanceIssues::new(&NPlusOneConfig {
            max_events_per_hour: 1,
            ..NPlusOneConfig::default()
        });
        assert!(issues.take_slot(1, "key", at(10)));
        assert!(!issues.take_slot(1, "key", at(10)));
        assert!(
            issues.take_slot(2, "key", at(10)),
            "another project's issue"
        );

        issues.give_back_slot(1, "key", at(10));
        assert!(issues.take_slot(1, "key", at(10)));
        // A slot of the hour before is not this hour's to give back.
        issues.give_back_slot(1, "key", at(9));
        assert!(!issues.take_slot(1, "key", at(10)));
        assert!(issues.take_slot(1, "key", at(11)));
    }
}
