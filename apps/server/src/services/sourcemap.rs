use std::collections::HashMap;
use std::io::{Cursor, Read as _};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use bytes::Bytes;
use sha1::Digest as _;
use uuid::Uuid;

use crate::db::DbPool;
use crate::error::{AppError, AppResult};
use crate::models::source_file::{AssembleResponse, AssemblyJob, DIF_JOB_KIND, SourceMapFile};
use crate::services::function_names::{FunctionNames, MAX_FILE_SIZE};
use crate::services::sourcemap_store::SourceMapStore;
use crate::services::stacktrace_grouping::is_javascript;
use crate::workers::sourcemap_assembly::AssemblyQueue;

pub struct SourceMapEntry {
    pub data: Bytes,
}

/// A parsed source map and, when the minified file was uploaded with it, the
/// functions of that file.
pub struct ParsedMap {
    map: sourcemap::DecodedMap,
    functions: Option<FunctionNames>,
}

impl ParsedMap {
    fn new(debug_id: &str, data: &[u8], minified: Option<&[u8]>) -> Option<Self> {
        let map = parse_sourcemap(debug_id, data)?;
        let functions = match &map {
            // A Hermes map has the functions itself, by bytecode offset.
            sourcemap::DecodedMap::Hermes(_) => None,
            map => minified.and_then(|minified| {
                let functions = FunctionNames::new(minified, map);
                if functions.is_none() {
                    log::warn!("could not read the functions of the minified file of {debug_id}");
                }
                functions
            }),
        };
        Some(Self { map, functions })
    }
}

#[async_trait::async_trait]
pub trait SourceMapProvider: Send + Sync {
    async fn fetch_sourcemap(
        &self,
        project_id: i32,
        debug_id: &str,
        file_type: &str,
    ) -> AppResult<Option<SourceMapEntry>>;

    /// The parsed source map for `debug_id`, or `None` when there is none or
    /// it does not parse. Implementations may serve this from a cache.
    async fn fetch_decoded(&self, project_id: i32, debug_id: &str) -> Option<Arc<ParsedMap>> {
        let map = self.fetch_sourcemap(project_id, debug_id, "source_map");
        let map = found(debug_id, map.await)?.data;
        let minified = self.fetch_sourcemap(project_id, debug_id, "minified_source");
        let minified = found(debug_id, minified.await).map(|entry| entry.data);
        ParsedMap::new(debug_id, &map, minified.as_deref()).map(Arc::new)
    }
}

/// What a lookup found, with a failed one counted as a miss.
fn found<T>(debug_id: &str, lookup: AppResult<Option<T>>) -> Option<T> {
    lookup.unwrap_or_else(|e| {
        log::warn!("fetch_sourcemap error for {}: {:?}", debug_id, e);
        None
    })
}

/// DecodedMap auto-detects Hermes (`x_facebook_sources`) vs regular maps;
/// SourceMap::from_reader alone returns IncompatibleSourceMap for Hermes.
fn parse_sourcemap(debug_id: &str, data: &[u8]) -> Option<sourcemap::DecodedMap> {
    match sourcemap::DecodedMap::from_reader(Cursor::new(data)) {
        Ok(m) => Some(m),
        Err(e) => {
            log::warn!("failed to parse source map for {}: {}", debug_id, e);
            None
        }
    }
}

/// Keyed by the store keys, which are the SHA-1 of the files' contents, so a
/// re-upload under the same debug_id can never hit a stale parse. Bounded by
/// the summed size of the maps and of the functions read from the minified
/// files, evicting the least recently used.
struct ParsedMapCache {
    budget: usize,
    inner: std::sync::Mutex<ParsedMapCacheInner>,
    /// One lock per key being loaded, so concurrent misses on the same file
    /// wait for the first read and parse instead of repeating it.
    loading: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

#[derive(Default)]
struct ParsedMapCacheInner {
    entries: HashMap<String, CachedMap>,
    used: usize,
    clock: u64,
}

struct CachedMap {
    map: Arc<ParsedMap>,
    size: usize,
    last_used: u64,
}

impl ParsedMapCache {
    fn new(budget: usize) -> Self {
        Self {
            budget,
            inner: std::sync::Mutex::new(ParsedMapCacheInner::default()),
            loading: std::sync::Mutex::new(HashMap::new()),
        }
    }

    /// The map for `key`, loading it through `load` on a miss. Only one
    /// loader runs per key at a time; the others find the result in the cache.
    async fn get_or_load<F, Fut>(&self, key: &str, load: F) -> Option<Arc<ParsedMap>>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Option<(Arc<ParsedMap>, usize)>>,
    {
        if let Some(hit) = self.get(key) {
            return Some(hit);
        }
        let lock = Arc::clone(
            self.loading
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .entry(key.to_string())
                .or_default(),
        );
        let _loading = lock.lock().await;
        if let Some(hit) = self.get(key) {
            return Some(hit);
        }
        let loaded = load().await;
        if let Some((map, size)) = &loaded {
            self.insert(key, Arc::clone(map), *size);
        }
        self.loading
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
        loaded.map(|(map, _)| map)
    }

    fn get(&self, key: &str) -> Option<Arc<ParsedMap>> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.clock += 1;
        let clock = inner.clock;
        let entry = inner.entries.get_mut(key)?;
        entry.last_used = clock;
        Some(Arc::clone(&entry.map))
    }

    fn insert(&self, key: &str, map: Arc<ParsedMap>, size: usize) {
        if size > self.budget {
            log::warn!(
                "source map {} is {} MB, above the {} MB cache budget; it will be parsed again for every event (raise SOURCEMAP_CACHE_MB)",
                key,
                size / (1024 * 1024),
                self.budget / (1024 * 1024)
            );
            return;
        }
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = inner.entries.remove(key) {
            inner.used -= old.size;
        }
        while inner.used + size > self.budget {
            let Some(victim) = inner
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(evicted) = inner.entries.remove(&victim) {
                inner.used -= evicted.size;
            }
        }
        inner.clock += 1;
        let last_used = inner.clock;
        inner.used += size;
        inner.entries.insert(
            key.to_string(),
            CachedMap {
                map,
                size,
                last_used,
            },
        );
    }
}

/// Where the store has a file, and how many bytes it takes there.
struct StoredFile {
    path: String,
    size: i32,
}

pub struct DbSourceMapProvider {
    pool: DbPool,
    store: Arc<dyn SourceMapStore>,
    cache: ParsedMapCache,
}

impl DbSourceMapProvider {
    pub fn new(pool: DbPool, store: Arc<dyn SourceMapStore>) -> Self {
        Self {
            pool,
            store,
            cache: ParsedMapCache::new(crate::config::DEFAULT_SOURCEMAP_CACHE_BYTES),
        }
    }

    /// Bytes of parsed source maps (measured as the size of the files they
    /// came from and of the functions of the minified ones) kept across events.
    pub fn with_cache_budget(mut self, bytes: usize) -> Self {
        self.cache = ParsedMapCache::new(bytes);
        self
    }

    /// Which stored file serves `debug_id` right now. Also counts the use.
    async fn locate(
        &self,
        project_id: i32,
        debug_id: &str,
        file_type: &str,
    ) -> AppResult<Option<StoredFile>> {
        let Ok(debug_uuid) = Uuid::parse_str(debug_id) else {
            return Ok(None);
        };
        let row: Option<(Uuid, String, i32)> = sqlx::query_as(
            r#"
            SELECT sfm.id, sf.storage_path, sf.size
            FROM source_file_metadata sfm
            JOIN source_file sf ON sf.id = sfm.file_id
            WHERE sfm.project_id = $1 AND sfm.debug_id = $2 AND sfm.file_type = $3
            "#,
        )
        .bind(project_id)
        .bind(debug_uuid)
        .bind(file_type)
        .fetch_optional(&self.pool)
        .await?;
        let Some((sfm_id, path, size)) = row else {
            return Ok(None);
        };

        // times_used is a best-effort counter: a failed bump never fails the
        // lookup.
        if let Err(e) = sqlx::query(
            "UPDATE source_file_metadata SET times_used = times_used + 1, last_used_at = $1 \
                 WHERE id = $2",
        )
        .bind(chrono::Utc::now())
        .bind(sfm_id)
        .execute(&self.pool)
        .await
        {
            log::debug!("Could not count a use of source map {sfm_id}: {e}");
        }

        Ok(Some(StoredFile { path, size }))
    }

    /// The parsed file at `map`, with the functions of the one at `minified`.
    /// `None` when one of them cannot be read or the map does not parse.
    async fn parsed(
        &self,
        debug_id: &str,
        map: &StoredFile,
        minified: Option<&StoredFile>,
    ) -> Option<Arc<ParsedMap>> {
        let key = format!(
            "{}+{}",
            map.path,
            minified.map_or("none", |file| &file.path)
        );
        self.cache
            .get_or_load(&key, || async {
                // First, since one the store lost is looked for again on every
                // event, which must not cost the map.
                let minified = match minified {
                    Some(file) => self.read(file, MAX_FILE_SIZE).await?,
                    None => None,
                };
                let map = self.read(map, MAX_DECODED_SIZE).await.flatten()?;
                let size = map.len();
                // What the cache has no room for is parsed again for every
                // event, without spending more on it.
                let room = self.cache.budget.saturating_sub(size);
                let minified = minified.filter(|_| room > 0);
                let id = debug_id.to_string();
                let parse = move || ParsedMap::new(&id, &map, minified.as_deref());
                let mut parsed = tokio::task::spawn_blocking(parse).await.ok()??;
                let too_large = |functions: &mut FunctionNames| functions.size() > room;
                if parsed.functions.take_if(too_large).is_some() {
                    log::warn!("no room in the cache for the functions of {debug_id} (raise SOURCEMAP_CACHE_MB)");
                }
                let functions = parsed.functions.as_ref().map_or(0, FunctionNames::size);
                Some((Arc::new(parsed), size + functions))
            })
            .await
    }

    /// A stored file, decompressed. `None` when the store cannot give it now,
    /// and `Some(None)` when it never will be of use: it is broken, or larger
    /// than `max` bytes.
    async fn read(&self, file: &StoredFile, max: usize) -> Option<Option<Bytes>> {
        let storage_path = &file.path;
        if usize::try_from(file.size).is_ok_and(|size| size > max) {
            log::warn!("{storage_path} is larger than {max} bytes");
            return Some(None);
        }
        match self.store.get(storage_path).await {
            Ok(d) if d.starts_with(&ZSTD_MAGIC) => match decompress(&d, max) {
                Ok(d) => Some(Some(Bytes::from(d))),
                Err(e) => {
                    log::warn!("failed to decompress {storage_path}: {e}");
                    Some(None)
                }
            },
            Ok(d) => Some(Some(d)),
            Err(crate::services::sourcemap_store::StoreError::NotFound(_)) => {
                log::warn!(
                    "source_file_metadata row exists but file missing on disk: {}",
                    storage_path
                );
                None
            }
            Err(e) => {
                log::warn!("failed to read source map from store: {}", e);
                None
            }
        }
    }
}

#[async_trait::async_trait]
impl SourceMapProvider for DbSourceMapProvider {
    async fn fetch_sourcemap(
        &self,
        project_id: i32,
        debug_id: &str,
        file_type: &str,
    ) -> AppResult<Option<SourceMapEntry>> {
        let Some(file) = self.locate(project_id, debug_id, file_type).await? else {
            return Ok(None);
        };
        let data = self.read(&file, MAX_DECODED_SIZE).await.flatten();
        Ok(data.map(|data| SourceMapEntry { data }))
    }

    /// The database lookup runs on every event, so a deleted or replaced file
    /// stops resolving at once; only the read and the parse are cached.
    async fn fetch_decoded(&self, project_id: i32, debug_id: &str) -> Option<Arc<ParsedMap>> {
        let map = self.locate(project_id, debug_id, "source_map").await;
        let map = found(debug_id, map)?;
        let minified = self.locate(project_id, debug_id, "minified_source").await;
        if let Some(minified) = found(debug_id, minified) {
            let parsed = self.parsed(debug_id, &map, Some(&minified)).await;
            // A minified file the store cannot give costs the names only, and
            // is tried again on the next event.
            if parsed.is_some() {
                return parsed;
            }
        }
        self.parsed(debug_id, &map, None).await
    }
}

struct SourceLines {
    ranges: Vec<Range<usize>>,
    /// Up to 0.41 the first source with this path supplied the grouping line.
    earlier_source: Option<u32>,
}

/// The byte range of each line of `text`, as `str::lines` splits it.
fn line_ranges(text: &str) -> Vec<Range<usize>> {
    text.lines()
        .map(|line| {
            let start = line.as_ptr() as usize - text.as_ptr() as usize;
            start..start + line.len()
        })
        .collect()
}

/// Convert 1-indexed Sentry (lineno, colno) to 0-indexed sourcemap (line, col),
/// as Symbolicator does (symbolicator-js/src/symbolication.rs, 9f8819c).
///
/// Returns `None` when lineno is `None` or `Some(0)` — both mean "unmapped" in
/// the Sentry protocol. Never uses plain `-1` arithmetic (avoids u32 wraparound).
pub fn normalize_sentry_position(lineno: Option<u32>, colno: Option<u32>) -> Option<(u32, u32)> {
    match lineno {
        None | Some(0) => None,
        Some(l) => Some((l.saturating_sub(1), colno.unwrap_or(0).saturating_sub(1))),
    }
}

/// Returns checksums from `checksums` that are NOT present in the `chunk` table.
pub async fn get_missing_chunks(pool: &DbPool, checksums: &[String]) -> AppResult<Vec<String>> {
    if checksums.is_empty() {
        return Ok(vec![]);
    }
    let mut qb = sqlx::QueryBuilder::new("SELECT checksum FROM chunk WHERE checksum IN (");
    let mut sep = qb.separated(", ");
    for c in checksums {
        sep.push_bind(c);
    }
    qb.push(")");
    let present: Vec<String> = qb.build_query_scalar().fetch_all(pool).await?;
    let present: std::collections::HashSet<&str> = present.iter().map(String::as_str).collect();
    Ok(checksums
        .iter()
        .filter(|c| !present.contains(c.as_str()))
        .cloned()
        .collect())
}

/// Upsert chunk rows into the `chunk` table, enforcing the max-chunk-size limit.
pub async fn store_chunks(
    pool: &DbPool,
    parts: Vec<(String, Vec<u8>)>,
    max_chunk_size: usize,
) -> AppResult<()> {
    for (sha1, bytes) in parts {
        if bytes.len() > max_chunk_size {
            return Err(AppError::Validation(format!(
                "chunk too large: {} bytes exceeds limit {}",
                bytes.len(),
                max_chunk_size
            )));
        }
        let size = bytes.len() as i32;
        sqlx::query(
            "INSERT INTO chunk(checksum, size, data) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        )
        .bind(&sha1)
        .bind(size)
        .bind(&bytes)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// Assembles all chunks into a ZIP bundle, extracts source map files, and stores
/// metadata in the database.
///
/// Steps:
/// 1. Fetch chunk rows in order; join bytes (enforcing `max_bundle_size_bytes`).
/// 2. Verify SHA1 matches `bundle_checksum`.
/// 3. Write to temp file; open as ZipArchive.
/// 4. Validate each entry for symlinks and path traversal.
/// 5. Extract to temp dir.
/// 6. Parse manifest.json.
/// 7. For each source-map entry: store file + upsert DB rows.
/// 8. Delete chunk rows.
pub async fn assemble_bundle(
    pool: &DbPool,
    store: &dyn SourceMapStore,
    project_id: i32,
    bundle_checksum: &str,
    chunk_checksums: &[String],
    max_bundle_size_bytes: usize,
) -> AppResult<()> {
    assemble_bundle_inner(
        pool,
        store,
        project_id,
        bundle_checksum,
        chunk_checksums,
        max_bundle_size_bytes,
        None,
    )
    .await
}

/// Assembles a worker-owned job and commits its terminal state with the source
/// metadata and chunk deletion.
pub async fn assemble_bundle_for_job(
    pool: &DbPool,
    store: &dyn SourceMapStore,
    project_id: i32,
    bundle_checksum: &str,
    chunk_checksums: &[String],
    max_bundle_size_bytes: usize,
    job_id: i64,
) -> AppResult<()> {
    assemble_bundle_inner(
        pool,
        store,
        project_id,
        bundle_checksum,
        chunk_checksums,
        max_bundle_size_bytes,
        Some(job_id),
    )
    .await
}

async fn assemble_bundle_inner(
    pool: &DbPool,
    store: &dyn SourceMapStore,
    project_id: i32,
    bundle_checksum: &str,
    chunk_checksums: &[String],
    max_bundle_size_bytes: usize,
    job_id: Option<i64>,
) -> AppResult<()> {
    let temp_dir = tempfile::tempdir().map_err(|e| AppError::Internal(e.to_string()))?;
    let zip_path = temp_dir.path().join("bundle.zip");
    // Straight to disk: a bundle is up to 64 chunks, and joining it in RAM
    // first costs its whole size (more while the buffer grows) at once.
    let mut zip_out = tokio::fs::File::create(&zip_path)
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?;
    write_chunks(
        pool,
        chunk_checksums,
        max_bundle_size_bytes,
        bundle_checksum,
        &mut zip_out,
    )
    .await?;
    drop(zip_out);

    let extract_dir = temp_dir.path().join("extracted");
    let zip_path_owned = zip_path.clone();
    let extract_dir_owned = extract_dir.clone();
    tokio::task::spawn_blocking(move || -> Result<(), AppError> {
        let zip_file =
            std::fs::File::open(&zip_path_owned).map_err(|e| AppError::Internal(e.to_string()))?;
        let mut archive = zip::ZipArchive::new(zip_file)
            .map_err(|e| AppError::Validation(format!("invalid ZIP archive: {}", e)))?;

        std::fs::create_dir_all(&extract_dir_owned)
            .map_err(|e| AppError::Internal(e.to_string()))?;

        // Zip-bomb bounds. Sentry rejects an entry over MAX_SOURCE_FILE_SIZE
        // = 1 GiB (src/sentry/models/artifactbundle.py:32, tasks/assemble.py:494);
        // we also cap the whole extraction at 4× the compressed bundle limit
        // and the entry count. Every file the manifest loop reads below was
        // written here, so this also bounds those reads.
        // ponytail: fixed 4× ratio and 100k entries, a config knob if real bundles hit them.
        const MAX_SOURCE_FILE_SIZE: u64 = 1 << 30;
        const MAX_ENTRIES: usize = 100_000;
        let total_limit = (max_bundle_size_bytes as u64).saturating_mul(4);
        if archive.len() > MAX_ENTRIES {
            return Err(AppError::Validation(format!(
                "artifact bundle has too many files ({} > {MAX_ENTRIES})",
                archive.len()
            )));
        }
        let mut extracted: u64 = 0;

        for i in 0..archive.len() {
            let mut file = archive
                .by_index(i)
                .map_err(|e| AppError::Internal(e.to_string()))?;

            // CVE-2025-29787: reject symlinks
            if file.is_symlink() {
                continue;
            }

            let name = file
                .name()
                .map_err(|e| AppError::Internal(e.to_string()))?
                .to_string();
            // Strip the "~/" prefix used by Sentry artifact bundles so that extraction
            // and manifest lookup both resolve to the same relative path.
            let name = name.trim_start_matches("~/").to_string();
            // Path traversal guard — do NOT use canonicalize() (file doesn't exist yet).
            // Iterate the archive entry name only (not raw_dest) so extract_dir is
            // not duplicated in the resolved path.
            let mut resolved = PathBuf::from(&extract_dir_owned);
            for component in Path::new(&name).components() {
                match component {
                    Component::ParentDir => {
                        resolved.pop();
                    }
                    Component::Normal(c) => resolved.push(c),
                    _ => {}
                }
            }
            if !resolved.starts_with(&extract_dir_owned) {
                return Err(AppError::Validation(
                    "path traversal in archive".to_string(),
                ));
            }

            if let Some(parent) = resolved.parent() {
                std::fs::create_dir_all(parent).map_err(|e| AppError::Internal(e.to_string()))?;
            }

            if !name.ends_with('/') {
                let limit = MAX_SOURCE_FILE_SIZE.min(total_limit - extracted);
                let too_large = || {
                    AppError::Validation(format!(
                        "file {name} in artifact bundle exceeds the size limit"
                    ))
                };
                if file.size() > limit {
                    return Err(too_large());
                }
                let mut out = std::fs::File::create(&resolved)
                    .map_err(|e| AppError::Internal(e.to_string()))?;
                // The declared size is the uploader's word; the copy enforces it.
                let copied = std::io::copy(&mut (&mut file).take(limit + 1), &mut out)
                    .map_err(|e| AppError::Internal(e.to_string()))?;
                if copied > limit {
                    return Err(too_large());
                }
                extracted += copied;
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| AppError::Internal(format!("zip extraction panicked: {}", e)))??;

    let manifest_path = extract_dir.join("manifest.json");
    let manifest_bytes = tokio::fs::read(&manifest_path).await.map_err(|_| {
        AppError::Validation("manifest.json not found in artifact bundle".to_string())
    })?;
    let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| AppError::Validation(format!("invalid manifest.json: {}", e)))?;

    let files = manifest_files(&manifest);

    // We run in a transaction for the DB writes; store writes are outside (idempotent CAS).
    // Write-first (INSERT opens the tx): deferred BEGIN deliberate — the first
    // entry's disk read + CAS store run before the first INSERT, without the
    // write lock (see db::begin_write). Later entries' reads/stores ride the
    // open tx: accepted, since the CAS stores are idempotent and reads are
    // local — staged I/O would be the fix if the lock hold ever matters.
    let mut tx = pool.begin().await?;

    for (file_path, file_info) in &files {
        let headers = match file_info.get("headers").and_then(|h| h.as_object()) {
            Some(h) => h,
            None => continue,
        };

        let debug_id_str = match headers
            .get("debug-id")
            .or_else(|| headers.get("debug_id"))
            .and_then(|v| v.as_str())
        {
            Some(s) => s.to_string(),
            None => continue,
        };

        let debug_uuid = match Uuid::parse_str(&debug_id_str) {
            Ok(u) => u,
            Err(_) => {
                log::warn!("invalid debug_id in manifest: {}", debug_id_str);
                continue;
            }
        };

        let file_type = match file_info.get("type").and_then(|t| t.as_str()) {
            Some(t) => t.to_string(),
            None => continue,
        };

        // file_path in manifest may start with "~/" — strip that prefix
        let relative = file_path.trim_start_matches("~/").trim_start_matches('/');
        // Guard: reject any manifest path with traversal components
        if Path::new(relative)
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::RootDir))
        {
            return Err(AppError::Validation(format!(
                "invalid manifest file path: {}",
                file_path
            )));
        }
        let file_on_disk = extract_dir.join(relative);
        let file_bytes = match tokio::fs::read(&file_on_disk).await {
            Ok(b) => b,
            Err(e) => {
                log::warn!("cannot read extracted file {}: {}", file_path, e);
                continue;
            }
        };

        store_file(
            &mut tx,
            store,
            project_id,
            debug_uuid,
            &file_type,
            file_bytes.into(),
        )
        .await?;
    }

    finish_job(&mut tx, job_id, chunk_checksums).await?;
    tx.commit().await?;

    Ok(())
}

/// The bytes of `chunk_checksums` in order, checked against `checksum`.
pub(crate) async fn join_chunks(
    pool: &DbPool,
    chunk_checksums: &[String],
    max_size_bytes: usize,
    checksum: &str,
) -> AppResult<Vec<u8>> {
    let mut joined: Vec<u8> = Vec::new();
    write_chunks(pool, chunk_checksums, max_size_bytes, checksum, &mut joined).await?;
    Ok(joined)
}

/// Writes the bytes of `chunk_checksums` in order to `out`, checked against
/// `checksum`, and returns how many were written. One chunk is in memory at a
/// time, so writing to a file assembles a bundle of any size in one chunk of RAM.
pub async fn write_chunks<W: tokio::io::AsyncWrite + Unpin>(
    pool: &DbPool,
    chunk_checksums: &[String],
    max_size_bytes: usize,
    checksum: &str,
    out: &mut W,
) -> AppResult<usize> {
    use tokio::io::AsyncWriteExt as _;

    let mut hasher = sha1::Sha1::new();
    let mut written = 0usize;
    for chunk in chunk_checksums {
        let data: Vec<u8> = sqlx::query_scalar("SELECT data FROM chunk WHERE checksum = $1")
            .bind(chunk)
            .fetch_one(pool)
            .await
            .map_err(|_| AppError::Validation(format!("chunk not found: {}", chunk)))?;
        if written + data.len() > max_size_bytes {
            return Err(AppError::Validation(format!(
                "bundle too large: exceeds {} bytes limit",
                max_size_bytes
            )));
        }
        hasher.update(&data);
        out.write_all(&data)
            .await
            .map_err(|e| AppError::Internal(e.to_string()))?;
        written += data.len();
    }
    out.flush()
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?;

    let computed = hex::encode(hasher.finalize());
    if computed != checksum {
        return Err(AppError::Validation(format!(
            "checksum mismatch: expected {}, got {}",
            checksum, computed
        )));
    }
    Ok(written)
}

/// Files read whole for every event that needs them. They stay as they
/// came: decompressing a 17 MB native symcache took an event from 0.6 ms to
/// 8 ms in measurement. The rest is read once (to build a cache at upload)
/// or parsed once into the map cache, so they are stored compressed.
const READ_ON_EVERY_EVENT: [&str; 3] = [
    crate::services::native::SYMCACHE_FILE_TYPE,
    crate::services::jvm::PROGUARD_CACHE_FILE_TYPE,
    crate::services::jvm::SOURCE_BUNDLE_FILE_TYPE,
];

/// The frame every zstd file starts with; nothing else stored does (JSON,
/// ProGuard text, ELF and Mach-O have their own).
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];

/// `data` with zstd at its default level, or as it is when that is not
/// smaller. Level 3 kept source maps at 23% of their size, against 20% at
/// level 9 for four times the CPU.
async fn compress(data: Bytes) -> AppResult<Bytes> {
    tokio::task::spawn_blocking(move || match zstd::bulk::compress(&data, 3) {
        Ok(z) if z.len() < data.len() => Ok(Bytes::from(z)),
        Ok(_) => Ok(data),
        Err(e) => Err(AppError::Internal(format!(
            "failed to compress source file: {e}"
        ))),
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?
}

/// The most a stored file decodes to: the 1 GiB Sentry allows a file in a
/// bundle, larger than any debug file the assembly accepts. Nothing stored
/// compressed is larger, but an uploader can store a zstd frame of their own
/// as a cache, which is kept as it came and decoded when read.
const MAX_DECODED_SIZE: usize = 1 << 30;

/// `data` decompressed, refused past `max` bytes: into one buffer of the size
/// its frame records, which [`compress`] always writes, checked before it is
/// allocated; or, for a frame that records none, streamed and cut off there.
fn decompress(data: &[u8], max: usize) -> std::io::Result<Vec<u8>> {
    let too_large = || std::io::Error::other(format!("decodes past {max} bytes"));
    match zstd::bulk::Decompressor::upper_bound(data) {
        Some(size) if size > max => Err(too_large()),
        Some(size) => zstd::bulk::decompress(data, size),
        None => {
            use std::io::Read;
            let mut out = Vec::new();
            zstd::stream::read::Decoder::new(data)?
                .take(max as u64 + 1)
                .read_to_end(&mut out)?;
            if out.len() > max {
                return Err(too_large());
            }
            Ok(out)
        }
    }
}

/// Stores `file_bytes` in the CAS and records it as `project_id`'s
/// `file_type` for `debug_uuid`. A re-upload for the same debug ID wins, as
/// in Sentry, which resolves to the newest file.
pub(crate) async fn store_file(
    tx: &mut sqlx::Transaction<'_, crate::db::Db>,
    store: &dyn SourceMapStore,
    project_id: i32,
    debug_uuid: Uuid,
    file_type: &str,
    file_bytes: Bytes,
) -> AppResult<()> {
    let mut fhasher = sha1::Sha1::new();
    fhasher.update(&file_bytes);
    let storage_key = hex::encode(fhasher.finalize());
    let file_bytes = if READ_ON_EVERY_EVENT.contains(&file_type) {
        file_bytes
    } else {
        compress(file_bytes).await?
    };

    // Store file in CAS (outside transaction — idempotent).
    // Propagate errors: a store failure must abort the job so chunks are NOT
    // deleted and the assembly can be retried. Its answer is what the disk
    // holds, which is what the storage figures add up: a file an earlier
    // version stored uncompressed is kept as it is.
    let file_size = store
        .put(&storage_key, file_bytes)
        .await
        .map_err(|e| AppError::Internal(format!("failed to store source file: {}", e)))?
        as i32;

    // Insert, then select: an upsert's RETURNING is empty on conflict.
    sqlx::query(
        r#"
        INSERT INTO source_file(id, checksum, size, storage_path)
        VALUES ($1, $2, $3, $4)
        ON CONFLICT(checksum) DO NOTHING
        "#,
    )
    .bind(Uuid::new_v4())
    .bind(&storage_key)
    .bind(file_size)
    .bind(&storage_key)
    .execute(&mut **tx)
    .await?;
    let file_id: Uuid = sqlx::query_scalar("SELECT id FROM source_file WHERE checksum = $1")
        .bind(&storage_key)
        .fetch_one(&mut **tx)
        .await?;

    sqlx::query(
        r#"
        INSERT INTO source_file_metadata(id, project_id, debug_id, file_type, file_id, last_used_at)
        VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT(project_id, debug_id, file_type)
        DO UPDATE SET file_id = EXCLUDED.file_id, last_used_at = EXCLUDED.last_used_at
        "#,
    )
    .bind(Uuid::new_v4())
    .bind(project_id)
    .bind(debug_uuid)
    .bind(file_type)
    .bind(file_id)
    .bind(chrono::Utc::now())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The chunks a queued job assembles, in order.
pub(crate) async fn job_chunks(pool: &DbPool, job_id: i64) -> AppResult<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT checksum FROM assembly_job_chunks WHERE job_id = $1 ORDER BY position",
    )
    .bind(job_id)
    .fetch_all(pool)
    .await?)
}

/// Marks a worker-owned job `ok` and lets its chunks go; without a job,
/// deletes `chunk_checksums` that no job holds.
pub(crate) async fn finish_job(
    tx: &mut sqlx::Transaction<'_, crate::db::Db>,
    job_id: Option<i64>,
    chunk_checksums: &[String],
) -> AppResult<()> {
    let Some(job_id) = job_id else {
        return delete_unheld_chunks(tx, chunk_checksums).await;
    };
    release_job_chunks(tx, job_id).await?;
    let updated = sqlx::query(
        "UPDATE assembly_jobs SET state = 'ok', detail = NULL, updated_at = CURRENT_TIMESTAMP \
         WHERE id = $1 AND state = 'assembling'",
    )
    .bind(job_id)
    .execute(&mut **tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(AppError::Internal(format!(
            "assembly job {job_id} was not assembling"
        )));
    }
    Ok(())
}

/// Drops a job's hold on its chunks and deletes those no other job holds.
pub(crate) async fn release_job_chunks(
    tx: &mut sqlx::Transaction<'_, crate::db::Db>,
    job_id: i64,
) -> AppResult<()> {
    let checksums: Vec<String> =
        sqlx::query_scalar("DELETE FROM assembly_job_chunks WHERE job_id = $1 RETURNING checksum")
            .bind(job_id)
            .fetch_all(&mut **tx)
            .await?;
    delete_unheld_chunks(tx, &checksums).await
}

async fn delete_unheld_chunks(
    tx: &mut sqlx::Transaction<'_, crate::db::Db>,
    checksums: &[String],
) -> AppResult<()> {
    for checksum in checksums {
        sqlx::query(
            "DELETE FROM chunk WHERE checksum = $1 \
             AND NOT EXISTS (SELECT 1 FROM assembly_job_chunks WHERE checksum = $1)",
        )
        .bind(checksum)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

fn manifest_files(manifest: &serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
    manifest
        .get("files")
        .and_then(|files| files.as_object())
        .cloned()
        .unwrap_or_default()
}

/// Rewrites stack frames in `event_data` using stored source maps.
///
/// Walks both places Sentry's protocol allows a stack trace to live:
/// `exception.values[*].stacktrace.frames` and `threads.values[*].stacktrace.frames`
/// (the latter carries crashes reported via threads instead of an exception —
/// e.g. JS worker-thread crashes). Both have the identical `values[i].stacktrace.frames`
/// shape, so the same walk works under either root key.
///
/// Frame-rewriting errors are non-fatal: we `warn!` and continue.
///
/// Every JavaScript frame's `in_app` is then decided again, with a source map
/// or without one.
///
/// Returns what earlier releases would have stored where that groups
/// differently, for
/// [`calculate_grouping_key_v3`](crate::services::calculate_grouping_key_v3).
pub async fn rewrite_frames(
    provider: &dyn SourceMapProvider,
    project_id: i32,
    event_data: &mut serde_json::Value,
) -> AppResult<EarlierFields> {
    // Build code_file → debug_id_str map from debug_meta.images
    let images_map: HashMap<String, String> = event_data
        .get("debug_meta")
        .and_then(|dm| dm.get("images"))
        .and_then(|imgs| imgs.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|img| {
                    Some((
                        img.get("code_file")?.as_str()?.to_string(),
                        img.get("debug_id")?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();

    // Parsed maps live for the whole event: one fetch and one parse per
    // debug_id, shared by every frame under either root key. Symbolicator does
    // the same in `SourceMapLookup::get_module`.
    let mut parsed: ParsedMaps = HashMap::new();
    let mut sources = SourceUrls::new();
    let mut before = EarlierFields::default();
    if !images_map.is_empty() {
        for root_key in STACKTRACE_ROOTS {
            let frames_before = rewrite_frames_under(
                provider,
                project_id,
                event_data,
                root_key,
                &images_map,
                &mut parsed,
                &mut sources,
            );
            let frames_before = frames_before.await?;
            before.in_0_41.extend(frames_before.in_0_41);
            before.in_0_40.extend(frames_before.in_0_40);
        }
    }
    let in_app_before = correct_in_app(event_data, &sources);
    before.in_0_41.extend(in_app_before.in_0_41);
    before.in_0_40.extend(in_app_before.in_0_40);

    Ok(before)
}

/// The event's keys whose `values` carry stack traces.
const STACKTRACE_ROOTS: [&str; 2] = ["exception", "threads"];

/// Where a frame's source map put it: the original source's URL, and whether
/// the map's `ignoreList` names that source.
struct MappedSource {
    url: String,
    ignored: bool,
}

/// What a source map resolved each frame to, by root key, value index and
/// frame index.
type SourceUrls = HashMap<(&'static str, usize, usize), MappedSource>;

/// Sets `in_app` on the JavaScript frames whose location decides it, as
/// Sentry's `process_js_stacktraces` does. The SDK sees only the URL it runs
/// from, which a bundle's packages share.
///
/// A source its map lists in `ignoreList` is not the app either, whatever its
/// URL says: the map's author marked it as generated code, like a bundler
/// runtime, that a reader should skip over. No earlier release read the list,
/// so each of those two answers is put back where it differs from the new one.
fn correct_in_app(event_data: &mut serde_json::Value, sources: &SourceUrls) -> EarlierFields {
    let mut before = EarlierFields::default();
    let event_platform = event_data["platform"].as_str().map(str::to_string);
    for root_key in STACKTRACE_ROOTS {
        let Some(values) = event_data
            .get_mut(root_key)
            .and_then(|root| root.get_mut("values"))
            .and_then(|values| values.as_array_mut())
        else {
            continue;
        };
        for (value_idx, value) in values.iter_mut().enumerate() {
            let Some(frames) = value
                .pointer_mut("/stacktrace/frames")
                .and_then(|frames| frames.as_array_mut())
            else {
                continue;
            };
            for (frame_idx, frame) in frames.iter_mut().enumerate() {
                let mapped = sources.get(&(root_key, value_idx, frame_idx));
                // What 0.41 decided, before the list was read: the map's URL
                // alone, or the SDK's value where that URL or an absent map
                // says nothing.
                let up_to_0_41 = match mapped {
                    Some(mapped) => is_in_app(&mapped.url),
                    None => unmapped_in_app(frame, event_platform.as_deref()),
                };
                let in_app = match mapped {
                    Some(mapped) if mapped.ignored => Some(false),
                    _ => up_to_0_41,
                };
                let Some(in_app) = in_app else { continue };
                let old = std::mem::replace(&mut frame["in_app"], in_app.into());
                let pointer =
                    format!("/{root_key}/values/{value_idx}/stacktrace/frames/{frame_idx}/in_app");
                // 0.40 never corrected in_app, so it needs the SDK's value
                // wherever the frame now differs from it.
                if (old == true) != in_app {
                    before.in_0_40.push((pointer.clone(), old.clone()));
                }
                // 0.41 corrected from the URL and left the SDK's value where
                // that said nothing, so what it held is that answer or, absent
                // one, whether the SDK called the frame in-app. Only `true`
                // counts there, as everywhere the key reads `in_app`.
                let held_up_to_0_41 = up_to_0_41.unwrap_or(old == true);
                if held_up_to_0_41 != in_app {
                    before
                        .in_0_41
                        .push((pointer, serde_json::Value::from(held_up_to_0_41)));
                }
            }
        }
    }
    before
}

/// What the place a frame ran from says about `in_app`, when no source map
/// resolved it. `None` keeps the SDK's value.
fn unmapped_in_app(frame: &serde_json::Value, event_platform: Option<&str>) -> Option<bool> {
    let field = |name: &str| frame.get(name)?.as_str().filter(|s| !s.is_empty());
    let platform = field("platform").or(event_platform);
    if !is_javascript(platform) {
        return None;
    }
    // Relay fills an absent `abs_path` with the filename.
    let path = field("abs_path").or_else(|| field("filename"))?;
    if matches!(path, "native" | "[native code]")
        || (platform == Some("node") && is_node_builtin(path))
    {
        return Some(false);
    }
    frame.get("lineno")?.as_u64().filter(|line| *line > 0)?;
    is_in_app(path)
}

/// Sentry's `_is_built_in`: `node:fs` and the like, neither a path nor a URL.
fn is_node_builtin(path: &str) -> bool {
    let is_path = path.starts_with('/')
        || path.split_once(':').is_some_and(|(scheme, _)| {
            matches!(scheme, "app" | "webpack" | "http" | "https")
                || (scheme.len() == 1 && scheme.as_bytes()[0].is_ascii_alphabetic())
        });
    !is_path
}

/// Sentry's `is_in_app` (sentry/lang/javascript/processing.py, ce55242) and the
/// `path:**/node_modules/** -app` rule it applies next, which ignores case and
/// reads `\\` as `/`. `None` when the location does not tell.
fn is_in_app(url: &str) -> Option<bool> {
    let url = url.replace('\\', "/").to_lowercase();
    let webpack = url.starts_with("webpack:");
    if url.starts_with("node_modules/")
        || url.contains("/node_modules/")
        // How webpack 1 writes node_modules.
        || (webpack && url.contains("/~/"))
    {
        return Some(false);
    }
    (webpack || url.starts_with("app:")).then_some(true)
}

/// A source map's source as a URL, relative to the script it was built into.
/// As symbolicator's `join_paths`: `~/` is the host's root, and only `://`
/// makes a source absolute, so a `C:/` one is relative too.
fn source_url(script: Option<&str>, source: &str) -> String {
    let source = source.strip_prefix('~').unwrap_or(source);
    let relative = !source.starts_with('/') && !source.contains("://");
    let path = format!("{}{source}", if relative { "./" } else { "" });
    script
        .and_then(|script| url::Url::parse(script).ok()?.join(&path).ok())
        .map_or_else(|| source.to_string(), String::from)
}

/// The map and 0-indexed position a frame lookup should use. An index map
/// (`sections`, which Turbopack writes for nearly every chunk) resolves inside
/// the section that contains the position, as `SourceMapIndex::lookup_token`
/// does: a position before that section's first mapping stays unresolved
/// instead of borrowing the preceding section's last token. Sections are
/// ordered by offset; one that is referenced by URL rather than embedded is a
/// miss.
fn section_for(
    map: &sourcemap::DecodedMap,
    line: u32,
    col: u32,
) -> Option<(&sourcemap::DecodedMap, u32, u32)> {
    let sourcemap::DecodedMap::Index(index) = map else {
        return Some((map, line, col));
    };
    // By halves: naming a file's functions looks up each of them.
    let (mut first, mut after) = (0, index.get_section_count());
    while first < after {
        let middle = first + (after - first) / 2;
        if index.get_section(middle)?.get_offset() <= (line, col) {
            first = middle + 1;
        } else {
            after = middle;
        }
    }
    let section = index.get_section(first.checked_sub(1)?)?;
    let (off_line, off_col) = section.get_offset();
    let col = if line == off_line { col - off_col } else { col };
    section_for(section.get_sourcemap()?, line - off_line, col)
}

/// Source maps already resolved for the event in flight, by debug_id. `None`
/// records a miss so the next frame does not ask the provider again.
type ParsedMaps = HashMap<String, Option<Arc<ParsedMap>>>;

/// JSON pointers into an event, each with the value an earlier release had
/// there.
pub type FieldsBefore = Vec<(String, serde_json::Value)>;

/// What each release that resolved frames differently had in an event.
#[derive(Default)]
pub struct EarlierFields {
    pub in_0_41: FieldsBefore,
    pub in_0_40: FieldsBefore,
}

async fn load_decoded_map(
    provider: &dyn SourceMapProvider,
    project_id: i32,
    debug_id: &str,
    parsed: &mut ParsedMaps,
) -> Option<Arc<ParsedMap>> {
    if let Some(hit) = parsed.get(debug_id) {
        return hit.clone();
    }
    let decoded = provider.fetch_decoded(project_id, debug_id).await;
    parsed.insert(debug_id.to_string(), decoded.clone());
    decoded
}

/// Rewrites every frame under `event_data[root_key]["values"][*]["stacktrace"]["frames"]`.
/// `root_key` is `"exception"` or `"threads"` — see [`rewrite_frames`].
async fn rewrite_frames_under(
    provider: &dyn SourceMapProvider,
    project_id: i32,
    event_data: &mut serde_json::Value,
    root_key: &'static str,
    images_map: &HashMap<String, String>,
    parsed: &mut ParsedMaps,
    sources: &mut SourceUrls,
) -> AppResult<EarlierFields> {
    let mut before = EarlierFields::default();
    // Iterate by index to avoid holding a &mut borrow across .await points.
    let value_count = event_data[root_key]["values"]
        .as_array()
        .map(|a| a.len())
        .unwrap_or(0);
    if value_count == 0 {
        return Ok(before);
    }
    // Two sources can have the same path but different text. Cache the line
    // ranges by section and source index. Section addresses stay valid because
    // every map lives in `parsed` until this event is done.
    let mut source_lines = HashMap::new();

    for value_idx in 0..value_count {
        let frame_count = event_data[root_key]["values"][value_idx]["stacktrace"]["frames"]
            .as_array()
            .map(|a| a.len())
            .unwrap_or(0);
        let mut next_called_as: Option<String> = None;

        for frame_idx in 0..frame_count {
            let called_as = next_called_as.take();
            let filename: Option<String> = event_data[root_key]["values"][value_idx]["stacktrace"]
                ["frames"][frame_idx]
                .get("filename")
                .and_then(|f| f.as_str())
                .map(|s| s.to_string());
            let abs_path: Option<String> = event_data[root_key]["values"][value_idx]["stacktrace"]
                ["frames"][frame_idx]
                .get("abs_path")
                .and_then(|f| f.as_str())
                .map(|s| s.to_string());
            // Skip only when both are absent — abs_path-only frames are valid
            if abs_path.is_none() && filename.is_none() {
                continue;
            }
            let frame_lineno: Option<u32> = event_data[root_key]["values"][value_idx]["stacktrace"]
                ["frames"][frame_idx]
                .get("lineno")
                .and_then(|l| l.as_u64())
                .map(|l| l as u32);
            let frame_colno: Option<u32> = event_data[root_key]["values"][value_idx]["stacktrace"]
                ["frames"][frame_idx]
                .get("colno")
                .and_then(|c| c.as_u64())
                .map(|c| c as u32);

            // Resolve debug_id from code_file map.
            // Try abs_path first (full URL matching code_file), then filename.
            let debug_id = match abs_path
                .as_deref()
                .and_then(|k| images_map.get(k))
                .or_else(|| filename.as_deref().and_then(|k| images_map.get(k)))
            {
                Some(id) => id.clone(),
                None => continue,
            };

            // Fetched and parsed once per debug_id per event.
            let Some(decoded) = load_decoded_map(provider, project_id, &debug_id, parsed).await
            else {
                continue;
            };

            let Some((norm_lineno, norm_colno)) =
                normalize_sentry_position(frame_lineno, frame_colno)
            else {
                continue;
            };

            let frame =
                &mut event_data[root_key]["values"][value_idx]["stacktrace"]["frames"][frame_idx];
            let mut resolve =
                |frame: &mut serde_json::Value, found: Option<Found>, function, called_as| {
                    let lines = &mut source_lines;
                    resolve_frame(frame, found?, function, called_as, &debug_id, lines)
                };
            // A position before its line's first token belongs to none, as in
            // Symbolicator: `lookup_token` answers with an earlier line's last.
            let found = find_token(&decoded.map, norm_lineno, norm_colno)
                .filter(|found| found.token.get_dst_line() == found.line);
            // Up to 0.40 that token was used, and frames were looked up one
            // column to the right.
            let found_before = find_token(&decoded.map, norm_lineno, frame_colno.unwrap_or(0));
            let moved = found_before != found;
            let pointer = format!("/{root_key}/values/{value_idx}/stacktrace/frames/{frame_idx}");
            if moved {
                let mut frame_before = frame.clone();
                if let Some(resolved) = resolve(&mut frame_before, found_before, None, None) {
                    frame_before["function"] = resolved.function_up_to_0_41.into();
                    if let Some(line) = resolved.context_line_up_to_0_41 {
                        frame_before["context_line"] = line.into();
                    }
                }
                before.in_0_40.push((pointer.clone(), frame_before));
            }
            let functions = decoded.functions.as_ref();
            let function = functions.map(|functions| functions.at(norm_lineno, norm_colno));
            let Some(resolved) = resolve(frame, found, function, called_as) else {
                continue;
            };
            let mut remember = |field: &str, value: String| {
                let change = (format!("{pointer}/{field}"), value.into());
                if !moved {
                    before.in_0_40.push(change.clone());
                }
                before.in_0_41.push(change);
            };
            if frame["function"] != resolved.function_up_to_0_41.as_str() {
                remember("function", resolved.function_up_to_0_41);
            }
            if let Some(line) = resolved.context_line_up_to_0_41 {
                remember("context_line", line);
            }
            next_called_as = resolved.token;
            if let Some(source) = resolved.source {
                let script = abs_path.as_deref().or(filename.as_deref());
                let url = source_url(script, &source);
                sources.insert(
                    (root_key, value_idx, frame_idx),
                    MappedSource {
                        url,
                        ignored: resolved.ignored,
                    },
                );
            }
        }
    }

    Ok(before)
}

/// A token, and the map and 0-indexed position it was looked up at.
pub(crate) struct Found<'a> {
    pub(crate) map: &'a sourcemap::DecodedMap,
    pub(crate) line: u32,
    pub(crate) col: u32,
    pub(crate) token: sourcemap::Token<'a>,
}

impl PartialEq for Found<'_> {
    /// Whether both are the same token, wherever each was looked up.
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.map, other.map) && self.token == other.token
    }
}

/// The last token at or before a 0-indexed position, on its line or an earlier
/// one. An index map resolves inside the section holding the position.
pub(crate) fn find_token(
    decoded: &sourcemap::DecodedMap,
    line: u32,
    col: u32,
) -> Option<Found<'_>> {
    let (map, line, col) = section_for(decoded, line, col)?;
    let token = map.lookup_token(line, col)?;
    Some(Found {
        map,
        line,
        col,
        token,
    })
}

/// What a source map says about a frame, besides what is written in it.
struct ResolvedFrame {
    /// The original source, if the map names it.
    source: Option<String>,
    /// Whether the map's `ignoreList` names that source.
    ignored: bool,
    /// The identifier it stopped at: at a call, the name of what it calls.
    token: Option<String>,
    function_up_to_0_41: String,
    context_line_up_to_0_41: Option<String>,
}

/// Rewrites a frame from the token found for it, or leaves it as it is when
/// that token maps to no source. `function` is the function around it in the
/// minified file (`Some(None)` outside all of them, `None` without the file),
/// and `called_as` the name its caller has for it.
fn resolve_frame(
    frame: &mut serde_json::Value,
    found: Found,
    function: Option<Option<&str>>,
    called_as: Option<String>,
    debug_id: &str,
    source_lines: &mut HashMap<(usize, u32), SourceLines>,
) -> Option<ResolvedFrame> {
    let Found {
        map,
        line,
        col,
        token,
    } = found;
    let sm: &sourcemap::SourceMap = match map {
        sourcemap::DecodedMap::Regular(sm) => sm,
        sourcemap::DecodedMap::Hermes(smh) => smh,
        // section_for never returns an index map.
        sourcemap::DecodedMap::Index(_) => return None,
    };

    if token.get_src_line() == u32::MAX {
        return None;
    }

    let original_file = token.get_source().unwrap_or("").to_string();
    let src_line = token.get_src_line();
    let src_col = token.get_src_col();
    let token_name = token.get_name().map(|n| n.to_string());

    let section = std::ptr::from_ref(sm) as usize;
    let src_id = token.get_src_id();
    // The map's author marked this source as generated code to skip over, as a
    // bundler runtime is.
    let ignored = sm.ignore_list().any(|&idx| idx == src_id);
    let contents = |idx| sm.get_source_contents(idx).unwrap_or_default();
    let load = |idx| SourceLines {
        ranges: line_ranges(contents(idx)),
        earlier_source: sm
            .get_source(idx)
            .and_then(|path| (0..idx).find(|&i| sm.get_source(i) == Some(path))),
    };
    let source = source_lines
        .entry((section, src_id))
        .or_insert_with(|| load(src_id));
    let ranges = &source.ranges;
    let text = contents(src_id);
    let context = |range: &Range<usize>| serde_json::Value::from(&text[range.clone()]);

    let l = src_line as usize;
    let pre_start = l.saturating_sub(3);
    let post_end = ranges.len().min(l + 4);

    let existing_function = frame
        .get("function")
        .and_then(|f| f.as_str())
        .unwrap_or("")
        .to_string();

    let new_lineno = src_line + 1; // back to 1-indexed
    let new_colno = src_col.saturating_add(1);
    // Hermes resolves names from x_facebook_sources (line==0, col=bytecode offset).
    // Regular maps return None without a minified SourceView.
    let by_map = map.get_original_function_name(line, col, Some(&existing_function), None);
    let function_up_to_0_41 = by_map
        .or(token_name.as_deref())
        .unwrap_or(&existing_function)
        .to_string();
    // Symbolicator's `symbolicate_js_frame` and `get_function_for_token`
    // (symbolicator-js, 799f5d9): a function without a name of its own has the
    // one its caller calls it by, and without the minified file a frame keeps
    // the SDK's.
    let has_functions = function.is_some() || matches!(map, sourcemap::DecodedMap::Hermes(_));
    let new_function = if has_functions {
        let name = match by_map.or(function.flatten()) {
            // The body of a Dart async function, whose token has its name.
            Some(name) if name.starts_with("$async$") => token_name.as_deref().unwrap_or(name),
            Some(name) => name,
            None => &existing_function,
        };
        fold_function_name(match name {
            "" | "<anonymous>" | "__webpack_require__" | "__webpack_modules__" => {
                called_as.as_deref().unwrap_or(&existing_function)
            }
            name => name,
        })
    } else {
        existing_function
    };
    let line_at = |idx, source: &SourceLines| {
        source
            .ranges
            .get(l)
            .map(|range| &contents(idx)[range.clone()])
            .unwrap_or_default()
    };
    let context_line = line_at(src_id, source);
    let pre_context: Vec<serde_json::Value> = ranges
        .get(pre_start..l)
        .unwrap_or_default()
        .iter()
        .map(context)
        .collect();
    let post_context: Vec<serde_json::Value> = ranges
        .get(l + 1..post_end)
        .unwrap_or_default()
        .iter()
        .map(context)
        .collect();

    let context_line_up_to_0_41 = source.earlier_source.and_then(|idx| {
        let earlier = source_lines
            .entry((section, idx))
            .or_insert_with(|| load(idx));
        let line = line_at(idx, earlier);
        (line != context_line).then(|| line.to_owned())
    });

    // Only overwrite filename/abs_path when the token has a non-empty source name.
    // A None/empty source (malformed map) must not corrupt the original filename.
    // Reference: getsentry/symbolicator symbolication.rs L246-273 (e282ec0)
    let original_file = Some(original_file).filter(|file| !file.is_empty());
    if let Some(file) = &original_file {
        frame["filename"] = file.as_str().into();
        frame["abs_path"] = serde_json::Value::Null;
    }
    // Record which source map was applied (Sentry UI observability)
    if !frame["data"].is_object() {
        frame["data"] = serde_json::json!({});
    }
    frame["data"]["sourcemap"] = debug_id.into();
    frame["lineno"] = new_lineno.into();
    frame["colno"] = new_colno.into();
    frame["function"] = new_function.into();
    frame["context_line"] = context_line.into();
    frame["pre_context"] = pre_context.into();
    frame["post_context"] = post_context.into();
    Some(ResolvedFrame {
        source: original_file,
        ignored,
        token: token_name.filter(|name| !name.is_empty()),
        function_up_to_0_41,
        context_line_up_to_0_41,
    })
}

/// Joins the names a function repeats, all but the last: `a.a.b` is `{a#2}.b`
/// (Symbolicator's `fold_function_name`).
fn fold_function_name(name: &str) -> String {
    let Some((path, last)) = name.rsplit_once('.') else {
        return name.to_string();
    };
    let mut folded = String::new();
    for group in path.split('.').collect::<Vec<_>>().chunk_by(|a, b| a == b) {
        match group {
            [name] => folded.push_str(name),
            names => folded.push_str(&format!("{{{}#{}}}", names[0], names.len())),
        }
        folded.push('.');
    }
    folded + last
}

/// One file to assemble, as an assemble request describes it.
pub struct NewJob<'a> {
    pub checksum: &'a str,
    pub chunks: &'a [String],
    pub kind: &'a str,
    pub name: Option<&'a str>,
    pub debug_id: Option<&'a str>,
}

/// Answers an assemble request for one file: the state of its job, or the
/// chunks still missing, queueing the job once they are all there.
pub async fn enqueue_assembly(
    pool: &DbPool,
    queue: &AssemblyQueue,
    project_id: i32,
    new: NewJob<'_>,
) -> AppResult<AssembleResponse> {
    // A finished (or in-flight) job answers the poll before the chunk check:
    // the assembly worker deletes the consumed chunk rows on success, so a
    // sentry-cli `--wait` poll after completion would otherwise see its own
    // chunks as missing forever. Error jobs fall through so a re-submit with
    // corrected chunks can re-queue via the ON CONFLICT below.
    let existing_job: Option<AssemblyJob> = sqlx::query_as(
        "SELECT * FROM assembly_jobs WHERE bundle_checksum = $1 AND project_id = $2",
    )
    .bind(new.checksum)
    .bind(project_id)
    .fetch_optional(pool)
    .await?;
    let failed = match existing_job {
        Some(job) if job.state == "ok" && job.kind == DIF_JOB_KIND => {
            match dif_reupload(pool, project_id, &job, &new).await? {
                Some(response) => return Ok(response),
                None => None,
            }
        }
        // Sentry forgets an assembly's state after 10 minutes
        // (`set_assemble_status`, `ex=600`), so the same bundle uploaded later
        // is assembled again and re-dated. Its chunks are gone here, so a
        // later upload is asked for them: it renews the files, or restores
        // them once retention has deleted them.
        Some(job)
            if job.state == "ok"
                && chrono::Utc::now() - job.updated_at >= chrono::Duration::minutes(10) =>
        {
            sqlx::query("DELETE FROM assembly_jobs WHERE id = $1")
                .bind(job.id)
                .execute(pool)
                .await?;
            None
        }
        Some(job) if job.state != "error" => {
            return Ok(job_response(job.state.as_str(), job.detail));
        }
        Some(job) => Some(job),
        None => None,
    };

    let missing = get_missing_chunks(pool, new.chunks).await?;
    if !missing.is_empty() {
        // A failed job's chunks are gone, so a poll after the failure must
        // hear the failure, as Sentry answers, not be asked to upload again.
        // Sentry forgets that state after 10 minutes (`set_assemble_status`,
        // `ex=600`); then the file is unknown and its chunks are asked for.
        if let Some(job) = failed
            && chrono::Utc::now() - job.updated_at < chrono::Duration::minutes(10)
        {
            return Ok(job_response("error", job.detail));
        }
        return Ok(not_found(missing));
    }

    // INSERT ... ON CONFLICT: re-queue if the existing job errored, otherwise leave it.
    // Keep ownership rows in the same transaction so a worker cannot complete
    // between the job update and the reference insert.
    let mut tx = pool.begin().await?;
    let mut missing = Vec::new();
    for checksum in new.chunks {
        let present: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM chunk WHERE checksum = $1)")
                .bind(checksum)
                .fetch_one(&mut *tx)
                .await?;
        if !present {
            missing.push(checksum.clone());
        }
    }
    if !missing.is_empty() {
        return Ok(not_found(missing));
    }

    let job: Option<AssemblyJob> = sqlx::query_as(
        r#"
        INSERT INTO assembly_jobs(bundle_checksum, project_id, state, kind, name, debug_id)
        VALUES ($1, $2, 'created', $3, $4, $5)
        ON CONFLICT(bundle_checksum, project_id) DO UPDATE
          SET state = 'created', detail = NULL, retry_count = 0,
              kind = EXCLUDED.kind, name = EXCLUDED.name, debug_id = EXCLUDED.debug_id
          WHERE assembly_jobs.state = 'error'
        RETURNING *
        "#,
    )
    .bind(new.checksum)
    .bind(project_id)
    .bind(new.kind)
    .bind(new.name)
    .bind(new.debug_id)
    .fetch_optional(&mut *tx)
    .await?;

    let queued = job.is_some();
    let job = match job {
        Some(job) => {
            sqlx::query("DELETE FROM assembly_job_chunks WHERE job_id = $1")
                .bind(job.id)
                .execute(&mut *tx)
                .await?;
            for (position, checksum) in new.chunks.iter().enumerate() {
                sqlx::query(
                    "INSERT INTO assembly_job_chunks(job_id, position, checksum) VALUES ($1, $2, $3)",
                )
                .bind(job.id)
                .bind(position as i32)
                .bind(checksum)
                .execute(&mut *tx)
                .await?;
            }
            job
        }
        None => {
            sqlx::query_as(
                "SELECT * FROM assembly_jobs WHERE bundle_checksum = $1 AND project_id = $2",
            )
            .bind(new.checksum)
            .bind(project_id)
            .fetch_one(&mut *tx)
            .await?
        }
    };
    tx.commit().await?;
    if queued {
        queue.wake();
    }
    Ok(job_response(job.state.as_str(), job.detail))
}

/// Answers for a DIF already assembled, from the debug files that still hold
/// it, as Sentry's `batch_assemble` does. The same ProGuard mapping requested
/// under another UUID is stored for that UUID too
/// (`_is_proguard_reupload_clone_request`).
///
/// `None` when no debug ID holds the file any more: the job is forgotten and
/// the file is assembled again like a new one.
async fn dif_reupload(
    pool: &DbPool,
    project_id: i32,
    job: &AssemblyJob,
    new: &NewJob<'_>,
) -> AppResult<Option<AssembleResponse>> {
    use crate::services::debug_file::{
        COVERED_BY_DSYM, alias_proguard_mapping, debug_file_holder, proguard_uuid_from_name,
    };
    let requested = new.name.and_then(proguard_uuid_from_name);
    if requested.is_some()
        && job
            .name
            .as_deref()
            .and_then(proguard_uuid_from_name)
            .is_none()
    {
        return Ok(Some(job_response(
            "error",
            Some("This file is not a ProGuard mapping.".into()),
        )));
    }
    let file_type = requested.map(|_| crate::services::jvm::PROGUARD_FILE_TYPE);
    match (
        debug_file_holder(pool, project_id, &job.bundle_checksum, file_type).await?,
        requested,
    ) {
        (Some(from), Some(to)) if from != to => {
            alias_proguard_mapping(pool, project_id, from, to).await?
        }
        (Some(_), _) => {}
        // An executable whose dSYMs were already stored is held by them.
        (None, _) if job.detail.as_deref() == Some(COVERED_BY_DSYM) => {}
        // Every debug ID it was stored under now holds another file.
        (None, _) => {
            sqlx::query("DELETE FROM assembly_jobs WHERE id = $1")
                .bind(job.id)
                .execute(pool)
                .await?;
            return Ok(None);
        }
    }
    Ok(Some(job_response(job.state.as_str(), job.detail.clone())))
}

pub fn not_found(missing_chunks: Vec<String>) -> AssembleResponse {
    AssembleResponse {
        state: "not_found".to_string(),
        missing_chunks,
        detail: None,
    }
}

/// Maps an assembly job state to the appropriate HTTP response.
/// All terminal states return HTTP 200; the state field in the body signals outcome.
pub(crate) fn job_response(state: &str, detail: Option<String>) -> AssembleResponse {
    AssembleResponse {
        state: state.to_string(),
        missing_chunks: vec![],
        // Only a failed job says why.
        detail: detail.filter(|_| state == "error"),
    }
}

/// The source maps a project holds, newest first, as sentry-cli lists them.
pub async fn list_files(pool: &DbPool, project_id: i32) -> AppResult<Vec<SourceMapFile>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        debug_id: Uuid,
        file_type: String,
        size: i32,
        times_used: i32,
        date_uploaded: String,
    }
    let rows: Vec<Row> = sqlx::query_as(
        r#"
        SELECT
            sfm.debug_id,
            sfm.file_type,
            sf.size,
            sfm.times_used,
            CAST(sfm.created_at AS TEXT) AS date_uploaded
        FROM source_file_metadata sfm
        JOIN source_file sf ON sf.id = sfm.file_id
        WHERE sfm.project_id = $1
        ORDER BY sfm.created_at DESC
        "#,
    )
    .bind(project_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| SourceMapFile {
            debug_id: r.debug_id.to_string(),
            file_type: r.file_type,
            size: r.size,
            times_used: r.times_used,
            date_uploaded: r.date_uploaded,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame that would decode past the cap is refused, whether it says
    /// its size (checked before anything is allocated) or not (cut off
    /// while streaming): an uploader chooses both.
    #[test]
    fn decompressing_stops_at_the_cap() {
        let data = vec![0u8; 64 * 1024];
        let sized = zstd::bulk::compress(&data, 3).unwrap();
        let mut unsized_ = zstd::stream::Encoder::new(Vec::new(), 3).unwrap();
        std::io::Write::write_all(&mut unsized_, &data).unwrap();
        let unsized_ = unsized_.finish().unwrap();
        assert!(zstd::bulk::Decompressor::upper_bound(&unsized_).is_none());

        for frame in [&sized, &unsized_] {
            assert_eq!(decompress(frame, data.len()).unwrap(), data);
            assert!(decompress(frame, data.len() - 1).is_err());
        }
    }

    struct MockProvider {
        data: Bytes,
    }

    #[async_trait::async_trait]
    impl SourceMapProvider for MockProvider {
        async fn fetch_sourcemap(
            &self,
            _project_id: i32,
            _debug_id: &str,
            file_type: &str,
        ) -> AppResult<Option<SourceMapEntry>> {
            Ok((file_type == "source_map").then(|| SourceMapEntry {
                data: self.data.clone(),
            }))
        }
    }

    fn mock_provider(sourcemap_json: &str) -> MockProvider {
        MockProvider {
            data: Bytes::from(sourcemap_json.to_string()),
        }
    }

    // Source map where sources[0] is "" (empty) — token has a valid position and
    // name but no source file name. VLQ "AAIEA" = gen_col=0, src_idx=0,
    // src_line=4, src_col=2, name_idx=0 on generated line 0.
    const SOURCEMAP_EMPTY_SOURCE: &str = r#"{
        "version": 3,
        "sources": [""],
        "sourcesContent": [null],
        "names": ["originalFunction"],
        "mappings": "AAIEA"
    }"#;

    #[tokio::test]
    async fn rewrite_preserves_filename_when_token_source_is_empty() {
        let provider = mock_provider(SOURCEMAP_EMPTY_SOURCE);
        let mut event = serde_json::json!({
            "debug_meta": {
                "images": [{"type": "sourcemap", "code_file": "app.min.js", "debug_id": "test-debug-id"}]
            },
            "exception": { "values": [{ "type": "Error", "value": "boom", "stacktrace": { "frames": [{
                "filename": "app.min.js",
                "abs_path": "https://example.com/app.min.js",
                "lineno": 1,
                "colno": 0,
                "function": "minifiedFn"
            }]}}]}
        });

        rewrite_frames(&provider, 1, &mut event).await.unwrap();

        let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
        // filename and abs_path must be preserved — empty source name must not corrupt them
        assert_eq!(
            frame["filename"], "app.min.js",
            "filename should not be overwritten with empty string"
        );
        assert_eq!(
            frame["abs_path"], "https://example.com/app.min.js",
            "abs_path should not be cleared when source name is empty"
        );
    }

    #[tokio::test]
    async fn rewrite_frames_also_rewrites_thread_stacktrace_frames() {
        let provider = mock_provider(SOURCEMAP_EMPTY_SOURCE);
        let mut event = serde_json::json!({
            "debug_meta": {
                "images": [{"type": "sourcemap", "code_file": "app.min.js", "debug_id": "test-debug-id"}]
            },
            "threads": { "values": [{
                "id": "0",
                "crashed": true,
                "stacktrace": { "frames": [{
                    "filename": "app.min.js",
                    "lineno": 1,
                    "colno": 0,
                    "function": "minifiedFn"
                }]}
            }]}
        });

        rewrite_frames(&provider, 1, &mut event).await.unwrap();

        let frame = &event["threads"]["values"][0]["stacktrace"]["frames"][0];
        assert_eq!(
            frame["lineno"], 5,
            "thread frame lineno should be remapped just like exception frames"
        );
    }

    #[tokio::test]
    async fn rewrite_still_updates_lineno_colno_when_token_source_is_empty() {
        let provider = mock_provider(SOURCEMAP_EMPTY_SOURCE);
        let mut event = serde_json::json!({
            "debug_meta": {
                "images": [{"type": "sourcemap", "code_file": "app.min.js", "debug_id": "test-debug-id"}]
            },
            "exception": { "values": [{ "type": "Error", "value": "boom", "stacktrace": { "frames": [{
                "filename": "app.min.js",
                "lineno": 1,
                "colno": 0,
                "function": "minifiedFn"
            }]}}]}
        });

        rewrite_frames(&provider, 1, &mut event).await.unwrap();

        let frame = &event["exception"]["values"][0]["stacktrace"]["frames"][0];
        // lineno/colno must still be remapped even without a source file name
        assert_eq!(
            frame["lineno"], 5,
            "lineno should be remapped to original (src_line 4 + 1)"
        );
        assert_eq!(
            frame["colno"], 3,
            "colno should be remapped to original (src_col 2 + 1)"
        );
    }

    /// Metro/Hermes maps include `x_facebook_sources`. SourceMap::from_reader
    /// rejects them; DecodedMap::from_reader does not.
    const HERMES_SOURCEMAP: &str = r#"{
        "version": 3,
        "sources": ["src/App.tsx"],
        "sourcesContent": ["line 1\nline 2\nline 3\nline 4\nfunction foo() {\n  throw new Error('boom');\n}"],
        "names": [],
        "mappings": "AAIA",
        "x_facebook_sources": [[{"names": ["foo"], "mappings": "AAA"}]]
    }"#;

    #[test]
    fn hermes_map_parses_as_decoded_map_not_regular() {
        let data = HERMES_SOURCEMAP.as_bytes();
        let regular = sourcemap::SourceMap::from_reader(Cursor::new(data));
        assert!(
            matches!(regular, Err(sourcemap::Error::IncompatibleSourceMap)),
            "regular SourceMap::from_reader must reject Hermes maps; got {:?}",
            regular.err()
        );
        let decoded = sourcemap::DecodedMap::from_reader(Cursor::new(data)).unwrap();
        assert!(
            matches!(decoded, sourcemap::DecodedMap::Hermes(_)),
            "DecodedMap must detect Hermes from x_facebook_sources"
        );
    }

    #[test]
    fn invalid_manifest_files_are_treated_as_empty() {
        assert!(manifest_files(&serde_json::json!({})).is_empty());
        assert!(manifest_files(&serde_json::json!({"files": []})).is_empty());
    }

    /// A source's lines are split once per event, not once per frame: 1000
    /// frames into a 1 MiB `sourcesContent` cost about what one frame does.
    #[tokio::test]
    async fn source_lines_are_split_once_per_event() {
        let src = format!("{}\n", "x".repeat(63)).repeat(16 * 1024);
        let map = serde_json::json!({
            "version": 3, "sources": ["src/app.ts"], "sourcesContent": [src],
            "names": [], "mappings": "AAAA"
        });
        let provider = mock_provider(&map.to_string());
        let event = |n: usize| {
            let frames: Vec<_> = (0..n)
                .map(|_| serde_json::json!({"abs_path": "a", "lineno": 1, "colno": 1}))
                .collect();
            serde_json::json!({
                "debug_meta": {"images": [{"type": "sourcemap", "code_file": "a", "debug_id": "d"}]},
                "exception": {"values": [{"type": "E", "stacktrace": {"frames": frames}}]}
            })
        };
        let mut best = [f64::MAX; 2];
        for _ in 0..3 {
            for (slot, n) in [(0, 1), (1, 1_000)] {
                let mut ev = event(n);
                let t = std::time::Instant::now();
                rewrite_frames(&provider, 1, &mut ev).await.unwrap();
                best[slot] = best[slot].min(t.elapsed().as_secs_f64());
                let last = &ev["exception"]["values"][0]["stacktrace"]["frames"][n - 1];
                assert!(last["context_line"].as_str().unwrap().starts_with("xxx"));
            }
        }
        assert!(
            best[1] < best[0] * 4.0,
            "1000 frames took {:.1}x one frame",
            best[1] / best[0]
        );
    }
}
