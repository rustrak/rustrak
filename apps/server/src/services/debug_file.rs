//! Debug information files: what a `difs/assemble` job turns into.
//!
//! Detection follows Sentry's `detect_dif_from_path`
//! (`src/sentry/models/debugfile.py`, 2458718b2c): a ProGuard mapping is
//! known by its name, which carries its UUID; anything else must parse as a
//! known format: source bundles, Apple Mach-O, and Linux/Android ELF debug
//! files.

use std::sync::LazyLock;

use bytes::Bytes;
use uuid::Uuid;

use crate::db::DbPool;
use crate::error::{AppError, AppResult};
use crate::services::jvm::{
    PROGUARD_CACHE_FILE_TYPE, PROGUARD_FILE_TYPE, SOURCE_BUNDLE_FILE_TYPE, build_proguard_cache,
};
use crate::services::native::{SYMCACHE_FILE_TYPE, native_file_type, parse_debug_id_uuid};
use crate::services::source_bundle::bundle_manifest;
use crate::services::sourcemap::{finish_job, join_chunks, store_file};
use crate::services::sourcemap_store::SourceMapStore;

/// Sentry's `_proguard_file_re`.
static PROGUARD_NAME: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
    fancy_regex::Regex::new(r"/proguard/(?:mapping-)?(.*?)\.txt$").expect("valid regex")
});

/// The UUID a ProGuard mapping's name carries (`.../proguard/<uuid>.txt` or
/// `.../proguard/mapping-<uuid>.txt`).
pub fn proguard_uuid_from_name(name: &str) -> Option<Uuid> {
    let caps = PROGUARD_NAME.captures(name).ok().flatten()?;
    Uuid::parse_str(caps.get(1)?.as_str()).ok()
}

/// Assembles a worker-owned DIF job, storing what it turns out to be and
/// committing the job's terminal state with it.
pub async fn assemble_dif_for_job(
    pool: &DbPool,
    store: &dyn SourceMapStore,
    job: &crate::models::source_file::AssemblyJob,
    chunks: &[String],
    max_size_bytes: usize,
) -> AppResult<()> {
    let data = join_chunks(pool, chunks, max_size_bytes, &job.bundle_checksum).await?;
    let name = job.name.as_deref().unwrap_or_default();

    // The debug IDs of an executable stored without debug information.
    let mut symbol_table_only = None;
    let files: Vec<(Uuid, &str, Bytes)> = if let Some(uuid) = proguard_uuid_from_name(name) {
        // ponytail: the cache build peaks at ~40x the mapping's size in RAM;
        // the single assembly worker builds one at a time.
        let (data, cache) = tokio::task::spawn_blocking(move || {
            let cache = build_proguard_cache(&data);
            (data, cache)
        })
        .await
        .map_err(|e| AppError::Internal(format!("proguard cache build panicked: {e}")))?;
        let cache = cache.map_err(AppError::Validation)?;
        vec![
            (uuid, PROGUARD_FILE_TYPE, data.into()),
            (uuid, PROGUARD_CACHE_FILE_TYPE, cache.into()),
        ]
    } else if data.starts_with(b"SYSB") {
        let uuid = source_bundle_debug_id(&data)?
            .or_else(|| job.debug_id.as_deref().and_then(parse_debug_id_uuid))
            .ok_or_else(|| AppError::Validation("source bundle has no debug ID".into()))?;
        vec![(uuid, SOURCE_BUNDLE_FILE_TYPE, data.into())]
    } else if let Some(file_type) = native_file_type(&data) {
        // The raw file is kept too, as with ProGuard, so a cache can be rebuilt.
        let (data, caches) = tokio::task::spawn_blocking(move || {
            let caches = crate::services::native::build_symcaches(&data);
            (data, caches)
        })
        .await
        .map_err(|e| AppError::Internal(format!("symcache build panicked: {e}")))?;
        let caches = caches.map_err(AppError::Validation)?;
        // One copy of the upload, shared by every object of a fat file.
        let data = Bytes::from(data);
        let mut files = Vec::new();
        let mut debug_info = false;
        let mut ids = Vec::new();
        for (uuid, has_debug_info, cache) in caches {
            ids.push(uuid.to_string());
            // Sentry keeps every DIF of a debug ID and Symbolicator prefers the
            // one with debug info (`object_quality`). One SymCache per UUID is
            // kept here, so a symtab-only executable must not replace its
            // debug file's (dSYM or split `.debug`).
            if !has_debug_info && has_symcache(pool, job.project_id, uuid).await? {
                continue;
            }
            debug_info |= has_debug_info;
            files.push((uuid, file_type, data.clone()));
            files.push((uuid, SYMCACHE_FILE_TYPE, cache.into()));
        }
        if !files.is_empty() && !debug_info {
            symbol_table_only = Some(ids.join(","));
        }
        files
    } else {
        return Err(AppError::Validation(format!(
            "unsupported debug information file: {name}"
        )));
    };

    let covered = files.is_empty();
    let mut tx = pool.begin().await?;
    for (uuid, file_type, bytes) in files {
        store_file(&mut tx, store, job.project_id, uuid, file_type, bytes).await?;
    }
    finish_job(&mut tx, Some(job.id), chunks).await?;
    if covered {
        // Nothing holds this file's bytes, on purpose: a re-upload must not
        // take it for a replaced one.
        sqlx::query("UPDATE assembly_jobs SET detail = $1 WHERE id = $2")
            .bind(COVERED_BY_DSYM)
            .bind(job.id)
            .execute(&mut *tx)
            .await?;
    } else if let Some(ids) = symbol_table_only {
        // The file's own debug IDs: the request's is optional, and not checked.
        sqlx::query("UPDATE assembly_jobs SET detail = $1, debug_id = $2 WHERE id = $3")
            .bind(SYMBOL_TABLE_ONLY)
            .bind(ids)
            .bind(job.id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// The `detail` of a finished job that stored nothing because the dSYMs it
/// describes are already stored. An `ok` job's detail is never sent.
pub const COVERED_BY_DSYM: &str = "covered by its dSYM";

/// The `detail` of a finished job that stored an executable without debug
/// information. A dSYM of the same debug ID replaces its files. The job's
/// `debug_id` then lists the executable's debug IDs, separated by commas.
pub const SYMBOL_TABLE_ONLY: &str = "symbol table only";

/// Whether a SymCache is stored for `uuid` in the project.
pub(crate) async fn has_symcache(pool: &DbPool, project_id: i32, uuid: Uuid) -> AppResult<bool> {
    let row: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM source_file_metadata
         WHERE project_id = $1 AND debug_id = $2 AND file_type = $3",
    )
    .bind(project_id)
    .bind(uuid)
    .bind(SYMCACHE_FILE_TYPE)
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

/// The `debug_id` a source bundle's `manifest.json` declares, if any. A
/// bundle whose manifest cannot be read is not a source bundle.
fn source_bundle_debug_id(data: &[u8]) -> AppResult<Option<Uuid>> {
    // The zip's offsets count the 8-byte header, so it opens over all of it.
    let manifest = zip::ZipArchive::new(std::io::Cursor::new(data))
        .ok()
        .and_then(|mut archive| bundle_manifest(&mut archive))
        .ok_or_else(|| AppError::Validation("invalid source bundle manifest".into()))?;
    Ok(manifest["debug_id"].as_str().and_then(parse_debug_id_uuid))
}

/// A debug ID that still holds the file whose SHA-1 is `checksum`, as a
/// `file_type` when given. Another upload under the same debug ID replaces
/// it, so the debug ID a job stored is not enough.
pub async fn debug_file_holder(
    pool: &DbPool,
    project_id: i32,
    checksum: &str,
    file_type: Option<&str>,
) -> AppResult<Option<Uuid>> {
    Ok(sqlx::query_scalar(
        r#"
        SELECT m.debug_id FROM source_file_metadata m
        JOIN source_file f ON f.id = m.file_id
        WHERE m.project_id = $1 AND ($2 IS NULL OR m.file_type = $2) AND f.checksum = $3
        LIMIT 1
        "#,
    )
    .bind(project_id)
    .bind(file_type)
    .bind(checksum)
    .fetch_optional(pool)
    .await?)
}

/// Records the mapping (and its cache) stored for `from` under `to` as well,
/// for the same mapping uploaded again under another UUID. Sentry's
/// `_clone_proguard_debug_file_for_reupload`: the stored files are shared.
pub async fn alias_proguard_mapping(
    pool: &DbPool,
    project_id: i32,
    from: Uuid,
    to: Uuid,
) -> AppResult<()> {
    let mut tx = pool.begin().await?;
    for file_type in [PROGUARD_FILE_TYPE, PROGUARD_CACHE_FILE_TYPE] {
        sqlx::query(
            r#"
            INSERT INTO source_file_metadata(id, project_id, debug_id, file_type, file_id, last_used_at)
            SELECT $1, project_id, $2, file_type, file_id, $6 FROM source_file_metadata
            WHERE project_id = $3 AND debug_id = $4 AND file_type = $5
            ON CONFLICT(project_id, debug_id, file_type)
            DO UPDATE SET file_id = EXCLUDED.file_id, last_used_at = EXCLUDED.last_used_at
            "#,
        )
        .bind(Uuid::new_v4())
        .bind(to)
        .bind(project_id)
        .bind(from)
        .bind(file_type)
        .bind(chrono::Utc::now())
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proguard_names_carry_the_uuid() {
        let uuid = "11111111-2222-3333-4444-555555555555";
        for name in [
            format!("/proguard/{uuid}.txt"),
            format!("/proguard/mapping-{uuid}.txt"),
            format!("x/proguard/{uuid}.txt"),
        ] {
            assert_eq!(
                proguard_uuid_from_name(&name).map(|u| u.to_string()),
                Some(uuid.to_string()),
                "{name}"
            );
        }
        assert_eq!(proguard_uuid_from_name("proguard/not-a-uuid.txt"), None);
        assert_eq!(proguard_uuid_from_name("mapping.txt"), None);
    }
}
