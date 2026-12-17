//! Session replays: the `replays` row of each and its recording on disk.
//!
//! An SDK sends a replay as segments, one per envelope: a `replay_event`
//! (JSON) and a `replay_recording` (`{"segment_id":N}\n` then rrweb JSON,
//! zlib-compressed or not), as Relay accepts them
//! (relay-server/src/processing/replays). Each segment is read
//! ([`segment`]), appended to its replay's file as its own zstd frame
//! ([`store`]), and summed up in the row. A mobile SDK sends both in a
//! `replay_video`, with a video of the screen.

mod filter;
mod segment;
mod store;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::db::Db;
use crate::db::DbPool;
use crate::error::{AppError, AppResult};
use crate::models::trace_metric::Arrival;
use crate::models::{Replay, ReplayError, ReplayFacets, ReplaySelector};
use crate::pagination::{ReplaySort, SortOrder};

pub use filter::ReplayFilter;
use filter::{SECONDS, order_by};
pub use segment::ReplaySegment;
use segment::Segment;
pub(crate) use segment::own_tags;
pub use store::{ReplayStore, SEGMENTS_IN_MEMORY};

/// How long a session lasts without activity in the browser SDK
/// (`SESSION_IDLE_EXPIRE_DURATION`): a replay this long without a segment is
/// over.
const IDLE: chrono::Duration = chrono::Duration::minutes(15);

/// Segments of one replay arrive one after another, but a retry can race
/// the next: the row is locked while it is merged. SQLite's write lock,
/// taken by the INSERT, already serializes it.
#[cfg(feature = "postgres")]
const FOR_UPDATE: &str = " FOR UPDATE";
#[cfg(not(feature = "postgres"))]
const FOR_UPDATE: &str = "";

const COLUMNS: &str = "project_id, id, started_at, finished_at, segment_count, \
     url, user_label, browser, os, release, environment, count_urls, \
     (SELECT COUNT(*) FROM replay_errors e \
      WHERE e.project_id = replays.project_id AND e.replay_id = replays.id AND e.is_error) AS count_errors, \
     (SELECT COUNT(*) FROM replay_clicks c \
      WHERE c.project_id = replays.project_id AND c.replay_id = replays.id) AS count_dead_clicks, \
     (SELECT COUNT(*) FROM replay_clicks c \
      WHERE c.project_id = replays.project_id AND c.replay_id = replays.id AND c.is_rage) \
      AS count_rage_clicks";

/// Whether a replay can be shown, as Sentry decides it: with no first
/// segment, which may be on its way, there is no page to play the others on.
const HAS_FIRST_SEGMENT: &str = "EXISTS (SELECT 1 FROM replay_segments s \
     WHERE s.project_id = replays.project_id AND s.replay_id = replays.id AND s.segment_id = 0)";

pub struct ReplayService;

impl ReplayService {
    pub async fn get(pool: &DbPool, project_id: i32, id: Uuid) -> AppResult<Replay> {
        sqlx::query_as::<_, Replay>(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM replays \
             WHERE project_id = $1 AND id = $2 AND {HAS_FIRST_SEGMENT}"
        )))
        .bind(project_id)
        .bind(id)
        .fetch_optional(pool)
        .await?
        .map(Replay::with_duration)
        .ok_or_else(|| AppError::NotFound(format!("replay {id}")))
    }

    async fn exists(pool: &DbPool, project_id: i32, id: Uuid) -> AppResult<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM replays WHERE project_id = $1 AND id = $2)",
        )
        .bind(project_id)
        .bind(id)
        .fetch_one(pool)
        .await?)
    }

    /// The errors sent while a replay was recording, oldest first.
    pub async fn errors(pool: &DbPool, project_id: i32, id: Uuid) -> AppResult<Vec<ReplayError>> {
        Ok(sqlx::query_as::<_, ReplayError>(
            "SELECT e.id, e.issue_id, e.timestamp, e.level, e.calculated_type, e.calculated_value \
             FROM replay_errors r JOIN events e ON e.id = r.event_id \
             WHERE r.project_id = $1 AND r.replay_id = $2 AND r.is_error ORDER BY e.timestamp",
        )
        .bind(project_id)
        .bind(id)
        .fetch_all(pool)
        .await?)
    }

    /// Deletes a replay for good: its row, then its file. A segment on its
    /// way in goes before both, or after and is not stored.
    pub async fn delete(
        pool: &DbPool,
        store: &ReplayStore,
        project_id: i32,
        id: Uuid,
    ) -> AppResult<()> {
        let _replay = store.turn(id).await;
        let mut tx = pool.begin().await?;
        let deleted = sqlx::query("DELETE FROM replays WHERE project_id = $1 AND id = $2")
            .bind(project_id)
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if deleted == 0 {
            return Err(AppError::NotFound(format!("replay {id}")));
        }
        sqlx::query(
            "INSERT INTO deleted_replays (project_id, replay_id) VALUES ($1, $2) \
             ON CONFLICT (project_id, replay_id) DO NOTHING",
        )
        .bind(project_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        // Left to the sweep if this fails: the row is what the API shows.
        if let Err(e) = store.remove(project_id, id).await {
            log::warn!("Failed to remove the file of replay {id}: {e}");
        }
        Ok(())
    }

    /// A page of a project's replays, the latest started first, and how
    /// many there are.
    /// With `issue_id`, only the replays that recorded one of its errors.
    pub async fn list(
        pool: &DbPool,
        project_id: i32,
        filter: &ReplayFilter,
        (sort, order): (ReplaySort, SortOrder),
        page: i64,
        per_page: i64,
    ) -> AppResult<(Vec<Replay>, i64)> {
        // A query of its own, so the conditions and the order can name what
        // it counts.
        let replays = format!(
            "(SELECT {COLUMNS}, last_segment_at, {SECONDS} AS seconds FROM replays) AS replays"
        );
        let mut count = sqlx::QueryBuilder::<Db>::new(format!("SELECT COUNT(*) FROM {replays}"));
        filter.push_where(&mut count, project_id);
        let total: i64 = count.build_query_scalar().fetch_one(pool).await?;

        let mut select = sqlx::QueryBuilder::<Db>::new(format!("SELECT * FROM {replays}"));
        filter.push_where(&mut select, project_id);
        select
            .push(order_by(sort, order))
            .push(", started_at DESC, last_segment_at DESC LIMIT ")
            .push_bind(per_page)
            .push(" OFFSET ")
            .push_bind(crate::pagination::offset(page, per_page));
        let replays: Vec<Replay> = select.build_query_as().fetch_all(pool).await?;
        Ok((
            replays.into_iter().map(Replay::with_duration).collect(),
            total,
        ))
    }

    /// The elements clicks went unanswered on, the most dead clicks first.
    pub async fn selectors(
        pool: &DbPool,
        project_id: i32,
        page: i64,
        per_page: i64,
    ) -> AppResult<(Vec<ReplaySelector>, i64)> {
        let total: i64 = sqlx::query_scalar(
            "SELECT COUNT(DISTINCT selector) FROM replay_clicks WHERE project_id = $1",
        )
        .bind(project_id)
        .fetch_one(pool)
        .await?;
        let selectors = sqlx::query_as(
            "SELECT selector AS dom_element, COUNT(*) AS count_dead_clicks, \
             SUM(CASE WHEN is_rage THEN 1 ELSE 0 END) AS count_rage_clicks \
             FROM replay_clicks WHERE project_id = $1 GROUP BY selector \
             ORDER BY count_dead_clicks DESC, count_rage_clicks DESC, selector \
             LIMIT $2 OFFSET $3",
        )
        .bind(project_id)
        .bind(per_page)
        .bind(crate::pagination::offset(page, per_page))
        .fetch_all(pool)
        .await?;
        Ok((selectors, total))
    }

    /// Every browser, system and environment a project's replays hold.
    pub async fn facets(pool: &DbPool, project_id: i32) -> AppResult<ReplayFacets> {
        let mut facets = ReplayFacets::default();
        for (column, values) in [
            ("browser", &mut facets.browser),
            ("os", &mut facets.os),
            ("environment", &mut facets.environment),
            ("release", &mut facets.release),
        ] {
            *values = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT DISTINCT {column} FROM replays \
                 WHERE project_id = $1 AND {column} IS NOT NULL ORDER BY {column}"
            )))
            .bind(project_id)
            .fetch_all(pool)
            .await?;
        }
        Ok(facets)
    }

    /// Compacts the replays with no segment since 15 minutes before `now`;
    /// answers how many.
    pub async fn compact_idle(
        pool: &DbPool,
        store: &ReplayStore,
        now: DateTime<Utc>,
    ) -> AppResult<usize> {
        let over: Vec<(i32, Uuid, DateTime<Utc>)> = sqlx::query_as(
            "SELECT project_id, id, last_segment_at FROM replays \
             WHERE NOT compacted AND last_segment_at < $1",
        )
        .bind(now - IDLE)
        .fetch_all(pool)
        .await?;
        let mut compacted = 0;
        for (project_id, id, last_segment_at) in &over {
            let size = match store.compact(*project_id, *id).await {
                Ok(()) => store.size(*project_id, *id).await,
                Err(e) => Err(e),
            };
            let size = match size {
                Ok(size) => size,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
                Err(e) => {
                    log::error!("Failed to compact replay {id}: {e}");
                    continue;
                }
            };
            // A segment received meanwhile leaves it to the next run.
            compacted += sqlx::query(
                "UPDATE replays SET compacted = TRUE, size_bytes = $4 \
                 WHERE project_id = $1 AND id = $2 AND last_segment_at = $3",
            )
            .bind(project_id)
            .bind(id)
            .bind(last_segment_at)
            .bind(i64::try_from(size).unwrap_or(i64::MAX))
            .execute(pool)
            .await?
            .rows_affected() as usize;
        }
        Ok(compacted)
    }

    /// Removes the files whose replay has no row; answers how many.
    ///
    /// A project with no row loses all of them. Otherwise only files older
    /// than an hour are looked at: a younger one may be a first segment
    /// whose row is being written.
    pub async fn sweep_files(
        pool: &DbPool,
        store: &ReplayStore,
        now: DateTime<Utc>,
    ) -> AppResult<usize> {
        let io = |e: std::io::Error| AppError::Internal(format!("sweeping replay files: {e}"));
        let settled = std::time::SystemTime::from(now - chrono::Duration::hours(1));
        let mut removed = 0;
        for project_id in store.projects().await.map_err(io)? {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM projects WHERE id = $1)")
                    .bind(project_id)
                    .fetch_one(pool)
                    .await?;
            let files = store.replays(project_id).await.map_err(io)?;
            let candidates: Vec<Uuid> = files
                .into_iter()
                .filter(|(_, modified)| !exists || *modified < settled)
                .map(|(id, _)| id)
                .collect();
            for chunk in candidates.chunks(500) {
                let mut qb = sqlx::QueryBuilder::<crate::db::Db>::new(
                    "SELECT id FROM replays WHERE project_id = ",
                );
                qb.push_bind(project_id).push(" AND id IN (");
                let mut ids = qb.separated(", ");
                for id in chunk {
                    ids.push_bind(*id);
                }
                qb.push(")");
                let kept: std::collections::HashSet<Uuid> = qb
                    .build_query_scalar()
                    .fetch_all(pool)
                    .await?
                    .into_iter()
                    .collect();
                for id in chunk.iter().filter(|id| !kept.contains(id)) {
                    // Looked at again in its turn: a retry may have written
                    // the row since.
                    let _replay = store.turn(*id).await;
                    if Self::exists(pool, project_id, *id).await? {
                        continue;
                    }
                    match store.remove(project_id, *id).await {
                        Ok(()) => removed += 1,
                        Err(e) => log::error!("Failed to remove the file of replay {id}: {e}"),
                    }
                }
            }
        }
        Ok(removed)
    }

    /// Stores one segment: its recording, then the row. `replay_id` is the
    /// envelope's `event_id`, as Relay takes it; the event is absent for a
    /// standalone recording. A malformed segment is a `Validation` error,
    /// which the pipeline drops as Relay does.
    ///
    /// `raise` is given the events of the issues the segment raises, none for
    /// an SDK retry of one already stored. Before the row says it is: cut
    /// short in between, the retry raises them again, under the same ids.
    ///
    /// `turn` is awaited once the recording is on disk and its output held
    /// while the row is written: SQLite's write turn, which must not wait on
    /// a segment being inflated, compressed or synced.
    #[allow(clippy::too_many_arguments)]
    pub async fn ingest<R: Future<Output = AppResult<()>>>(
        pool: &DbPool,
        store: &ReplayStore,
        project_id: i32,
        replay_id: Option<&str>,
        segment: ReplaySegment,
        arrival: &Arrival,
        raise: impl FnOnce(Vec<(Uuid, serde_json::Value)>) -> R,
        turn: impl Future,
    ) -> AppResult<()> {
        let id = replay_id
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| AppError::Validation("replay without a valid event_id".into()))?;
        let ingested_at = arrival.received_at;
        let arrival = arrival.clone();
        let in_memory = store.segment_slot().await;
        let segment = tokio::task::spawn_blocking(move || Segment::read(id, segment, &arrival))
            .await
            .map_err(|e| AppError::Internal(format!("reading a segment of replay {id}: {e}")))??;

        let io = |e: std::io::Error| AppError::Internal(format!("storing replay {id}: {e}"));
        let _replay = store.turn(id).await;
        // A browser goes on recording, and sending, after its replay was
        // deleted.
        let deleted: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM deleted_replays \
             WHERE project_id = $1 AND replay_id = $2)",
        )
        .bind(project_id)
        .bind(id)
        .fetch_one(pool)
        .await?;
        if deleted {
            return Ok(());
        }
        store
            .append(project_id, id, segment.number, segment.rrweb, segment.video)
            .await
            .map_err(io)?;
        drop(in_memory);
        let size = store.size(project_id, id).await.map_err(io)?;

        // An SDK retry, unless the first try was cut short before its row.
        let stored: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM replay_segments \
             WHERE project_id = $1 AND replay_id = $2 AND segment_id = $3)",
        )
        .bind(project_id)
        .bind(id)
        .bind(i32::from(segment.number))
        .fetch_one(pool)
        .await?;
        if stored {
            return Ok(());
        }
        raise(segment.raised).await?;

        let _turn = turn.await;

        let mut tx = pool.begin().await?;
        sqlx::query(
            "INSERT INTO replays \
             (project_id, id, started_at, finished_at, segment_count, last_segment_at) \
             VALUES ($1, $2, $3, $4, 0, $5) ON CONFLICT (project_id, id) DO NOTHING",
        )
        .bind(project_id)
        .bind(id)
        .bind(segment.started)
        .bind(segment.finished)
        .bind(ingested_at)
        .execute(&mut *tx)
        .await?;
        let mut replay: Replay = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM replays WHERE project_id = $1 AND id = $2{FOR_UPDATE}"
        )))
        .bind(project_id)
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO replay_segments (project_id, replay_id, segment_id) VALUES ($1, $2, $3)",
        )
        .bind(project_id)
        .bind(id)
        .bind(i32::from(segment.number))
        .execute(&mut *tx)
        .await?;
        replay.started_at = replay.started_at.min(segment.started);
        replay.finished_at = replay.finished_at.max(segment.finished);
        replay.segment_count += 1;
        // What a segment says is kept; one that says less takes none of it.
        sqlx::query(
            "UPDATE replays SET started_at = $3, finished_at = $4, segment_count = $5, \
             last_segment_at = $6, compacted = FALSE, size_bytes = $13, \
             url = COALESCE(url, $7), user_label = COALESCE(user_label, $8), \
             browser = COALESCE(browser, $9), os = COALESCE(os, $10), \
             release = COALESCE(release, $11), environment = COALESCE(environment, $12), \
             count_urls = count_urls + $14 \
             WHERE project_id = $1 AND id = $2",
        )
        .bind(project_id)
        .bind(id)
        .bind(replay.started_at)
        .bind(replay.finished_at)
        .bind(replay.segment_count)
        .bind(ingested_at)
        .bind(segment.about.url)
        .bind(segment.about.user)
        .bind(segment.about.browser)
        .bind(segment.about.os)
        .bind(segment.about.release)
        .bind(segment.about.environment)
        .bind(i64::try_from(size).unwrap_or(i64::MAX))
        .bind(i32::try_from(segment.urls.len()).unwrap_or(i32::MAX))
        .execute(&mut *tx)
        .await?;
        for url in segment
            .urls
            .iter()
            .collect::<std::collections::HashSet<_>>()
        {
            sqlx::query(
                "INSERT INTO replay_urls (project_id, replay_id, url) \
                 SELECT $1, $2, $3 WHERE NOT EXISTS (SELECT 1 FROM replay_urls \
                 WHERE project_id = $1 AND replay_id = $2 AND url = $3)",
            )
            .bind(project_id)
            .bind(id)
            .bind(url)
            .execute(&mut *tx)
            .await?;
        }
        for (selector, is_rage) in segment.clicks {
            sqlx::query(
                "INSERT INTO replay_clicks (project_id, replay_id, selector, is_rage) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(project_id)
            .bind(id)
            .bind(selector)
            .bind(is_rage)
            .execute(&mut *tx)
            .await?;
        }
        for trace_id in segment.traces {
            sqlx::query(
                "INSERT INTO replay_traces (project_id, replay_id, trace_id) \
                 VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
            )
            .bind(project_id)
            .bind(id)
            .bind(trace_id)
            .execute(&mut *tx)
            .await?;
        }
        // Together: one at a time they were a third of what a segment costs.
        // In chunks, as a statement takes 32,766 values in SQLite.
        for tags in segment.tags.chunks(1000) {
            sqlx::QueryBuilder::<Db>::new(
                "INSERT INTO replay_tags (project_id, replay_id, key, value) ",
            )
            .push_values(tags, |mut row, (key, value)| {
                row.push_bind(project_id)
                    .push_bind(id)
                    .push_bind(key)
                    .push_bind(value);
            })
            .push(" ON CONFLICT DO NOTHING")
            .build()
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The transactions of the traces a replay names, oldest first. Looked
    /// for among those received from its start to its last segment, give or
    /// take (a phone can send both hours later): the project's ingest index
    /// narrows them without one on trace ids.
    pub async fn transactions(
        pool: &DbPool,
        project_id: i32,
        id: Uuid,
    ) -> AppResult<Vec<crate::models::ReplayTransaction>> {
        let (started, finished, last): (DateTime<Utc>, DateTime<Utc>, DateTime<Utc>) =
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT started_at, finished_at, last_segment_at FROM replays \
                 WHERE project_id = $1 AND id = $2 AND {HAS_FIRST_SEGMENT}"
            )))
            .bind(project_id)
            .bind(id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("replay {id}")))?;
        Ok(sqlx::query_as(
            "SELECT id, event_id, trace_id, transaction_name, op, status, \
                    start_timestamp, timestamp, duration_ms \
             FROM transactions \
             WHERE project_id = $1 \
               AND ingested_at BETWEEN $3 AND $4 \
               AND trace_id IN (SELECT trace_id FROM replay_traces \
                                WHERE project_id = $1 AND replay_id = $2) \
             ORDER BY start_timestamp, timestamp",
        )
        .bind(project_id)
        .bind(id)
        .bind(started - chrono::Duration::minutes(5))
        .bind(finished.max(last) + chrono::Duration::hours(1))
        .fetch_all(pool)
        .await?)
    }

    /// A replay's tags, each key with every value it took, sorted by key.
    pub async fn tags(
        pool: &DbPool,
        project_id: i32,
        id: Uuid,
    ) -> AppResult<Vec<crate::models::ReplayTag>> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT key, value FROM replay_tags \
             WHERE project_id = $1 AND replay_id = $2 ORDER BY key, value",
        )
        .bind(project_id)
        .bind(id)
        .fetch_all(pool)
        .await?;
        let mut tags: Vec<crate::models::ReplayTag> = Vec::new();
        for (key, value) in rows {
            match tags.last_mut() {
                Some(tag) if tag.key == key => tag.values.push(value),
                _ => tags.push(crate::models::ReplayTag {
                    key,
                    values: vec![value],
                }),
            }
        }
        Ok(tags)
    }
}
