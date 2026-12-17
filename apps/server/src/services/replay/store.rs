//! The recordings on disk.

use std::collections::HashMap;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use uuid::Uuid;

/// The recordings, one file per replay under `base`:
/// `{base}/{project_id}/{replay_id}`, a sequence of records. A record is the
/// number of segments it holds (u16), their ids (u16 each), the length of its
/// frame (u32) and a zstd frame; integers are little endian. The frame holds,
/// for each segment in turn, the length of its rrweb JSON (u32) and the JSON.
///
/// A segment arrives as a record of its own. Once the replay is over,
/// [`ReplayStore::compact`] rewrites the file as one record: rrweb repeats
/// the page's full snapshot on every load, which a frame per segment cannot
/// share and one frame with a long window does (measured on real replays:
/// 26% of the SDK's zlib bytes, against 78% a frame per segment).
///
/// A mobile replay has a directory beside its file, `{replay_id}.videos`,
/// with the MP4 of each segment, named by its id. They are compressed
/// already: kept as they came, and served straight from the disk.
#[derive(Clone)]
pub struct ReplayStore {
    base: PathBuf,
    /// Appends and compactions of one replay take turns.
    locks: Arc<[Mutex<()>; STRIPES]>,
    /// See [`ReplayStore::turn`].
    turns: Arc<[tokio::sync::Mutex<()>; STRIPES]>,
    /// See [`ReplayStore::segment_slot`].
    slots: Arc<tokio::sync::Semaphore>,
}

const STRIPES: usize = 64;

/// Segments inflated at once. Each can take 100 MB, whatever its size in the
/// envelope, and one at a time already stores over a thousand a second: a
/// second one costs its memory again for speed nobody needs.
pub const SEGMENTS_IN_MEMORY: usize = 1;

fn stripe(replay_id: Uuid) -> usize {
    (replay_id.as_u128() % STRIPES as u128) as usize
}

const VIDEOS: &str = ".videos";

/// The directory of the videos of the replay whose file is `path`.
fn videos_dir(path: &Path) -> PathBuf {
    let mut dir = path.as_os_str().to_owned();
    dir.push(VIDEOS);
    dir.into()
}

const LEVEL: i32 = 3;

/// The compacted frame's window: what compressing and reading it hold in
/// memory. 16 MiB kept 26% of the zlib bytes where 128 MiB kept 20%.
const WINDOW_LOG: u32 = 24;

/// One record's place in a file.
struct Record {
    ids: Vec<u16>,
    frame: std::ops::Range<usize>,
}

impl ReplayStore {
    pub fn new(base: impl AsRef<Path>) -> Self {
        Self {
            base: base.as_ref().to_path_buf(),
            locks: Arc::new(std::array::from_fn(|_| Mutex::new(()))),
            turns: Arc::new(std::array::from_fn(|_| tokio::sync::Mutex::new(()))),
            slots: Arc::new(tokio::sync::Semaphore::new(SEGMENTS_IN_MEMORY)),
        }
    }

    /// Held while a segment is inflated and written, [`SEGMENTS_IN_MEMORY`]
    /// at a time. `None` never happens: the semaphore is never closed.
    pub async fn segment_slot(&self) -> Option<tokio::sync::SemaphorePermit<'_>> {
        self.slots.acquire().await.ok()
    }

    /// Held from a segment's append to its row, so that a segment in the file
    /// but not in the row can only be one whose ingest was cut short.
    pub(super) async fn turn(&self, replay_id: Uuid) -> tokio::sync::MutexGuard<'_, ()> {
        self.turns[stripe(replay_id)].lock().await
    }

    fn path(&self, project_id: i32, replay_id: Uuid) -> PathBuf {
        self.base
            .join(project_id.to_string())
            .join(replay_id.simple().to_string())
    }

    /// Where the video of a segment is.
    pub fn video(&self, project_id: i32, replay_id: Uuid, segment_id: u16) -> PathBuf {
        videos_dir(&self.path(project_id, replay_id)).join(segment_id.to_string())
    }

    /// Runs `f` on the replay's file, its turn taken, off the async runtime.
    async fn with_file<T: Send + 'static>(
        &self,
        project_id: i32,
        replay_id: Uuid,
        f: impl FnOnce(&Path) -> std::io::Result<T> + Send + 'static,
    ) -> std::io::Result<T> {
        let path = self.path(project_id, replay_id);
        let locks = Arc::clone(&self.locks);
        tokio::task::spawn_blocking(move || {
            let _turn = locks[stripe(replay_id)]
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            f(&path)
        })
        .await
        .map_err(std::io::Error::other)?
    }

    /// Adds a segment at the end of its replay's file, in one write, its
    /// video first. False, with nothing written, when the file already holds
    /// that segment.
    pub async fn append(
        &self,
        project_id: i32,
        replay_id: Uuid,
        segment_id: u16,
        json: Vec<u8>,
        video: Option<Bytes>,
    ) -> std::io::Result<bool> {
        self.with_file(project_id, replay_id, move |path| {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .read(true)
                .append(true)
                .open(path)?;
            let (records, valid) = records(&mut file)?;
            if records.iter().any(|r| r.ids.contains(&segment_id)) {
                return Ok(false);
            }
            let len = u32::try_from(json.len()).map_err(std::io::Error::other)?;
            let mut content = Vec::with_capacity(4 + json.len());
            content.extend_from_slice(&len.to_le_bytes());
            content.extend_from_slice(&json);
            let frame = zstd::bulk::compress(&content, LEVEL)?;
            let mut record = Vec::with_capacity(8 + frame.len());
            record.extend_from_slice(&1u16.to_le_bytes());
            record.extend_from_slice(&segment_id.to_le_bytes());
            record.extend_from_slice(&frame_len(frame.len())?.to_le_bytes());
            record.extend_from_slice(&frame);
            if let Some(video) = video {
                // Before the record that says there is one: what a crash
                // leaves between them is written over by the SDK's retry.
                let dir = videos_dir(path);
                std::fs::create_dir_all(&dir)?;
                let mut file = std::fs::File::create(dir.join(segment_id.to_string()))?;
                file.write_all(&video)?;
                file.sync_data()?;
            }
            if valid < file.metadata()?.len() {
                // What a crash left of an append: written over.
                file.set_len(valid)?;
            }
            file.write_all(&record)?;
            file.sync_data()?;
            Ok(true)
        })
        .await
    }

    /// How many segments a replay's file holds.
    pub(super) async fn count(&self, project_id: i32, replay_id: Uuid) -> std::io::Result<usize> {
        self.with_file(project_id, replay_id, |path| {
            let (records, _) = records(&mut std::fs::File::open(path)?)?;
            Ok(records.iter().map(|r| r.ids.len()).sum())
        })
        .await
    }

    /// The projects that have a directory.
    pub async fn projects(&self) -> std::io::Result<Vec<i32>> {
        let base = self.base.clone();
        tokio::task::spawn_blocking(move || match std::fs::read_dir(base) {
            Ok(dirs) => Ok(dirs
                .filter_map(|d| d.ok()?.file_name().to_str()?.parse().ok())
                .collect()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
        })
        .await
        .map_err(std::io::Error::other)?
    }

    /// The replays a project has a file or videos for, with when each last
    /// changed.
    pub async fn replays(
        &self,
        project_id: i32,
    ) -> std::io::Result<Vec<(Uuid, std::time::SystemTime)>> {
        let dir = self.base.join(project_id.to_string());
        tokio::task::spawn_blocking(move || {
            let mut out = HashMap::new();
            for entry in std::fs::read_dir(dir)? {
                let entry = entry?;
                let Some(id) = entry
                    .file_name()
                    .to_str()
                    .and_then(|n| Uuid::try_parse(n.strip_suffix(VIDEOS).unwrap_or(n)).ok())
                else {
                    continue;
                };
                let modified = entry.metadata()?.modified()?;
                let last = out.entry(id).or_insert(modified);
                *last = modified.max(*last);
            }
            Ok(out.into_iter().collect())
        })
        .await
        .map_err(std::io::Error::other)?
    }

    /// Deletes a replay's file and its videos.
    pub async fn remove(&self, project_id: i32, replay_id: Uuid) -> std::io::Result<()> {
        self.with_file(project_id, replay_id, |path| {
            for removed in [
                std::fs::remove_dir_all(videos_dir(path)),
                std::fs::remove_file(path),
            ] {
                match removed {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            }
            Ok(())
        })
        .await
    }

    /// The bytes the replay's file and its videos take.
    pub async fn size(&self, project_id: i32, replay_id: Uuid) -> std::io::Result<u64> {
        let path = self.path(project_id, replay_id);
        tokio::task::spawn_blocking(move || {
            let mut size = std::fs::metadata(&path)?.len();
            match std::fs::read_dir(videos_dir(&path)) {
                Ok(videos) => {
                    for video in videos {
                        size += video?.metadata()?.len();
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            Ok(size)
        })
        .await
        .map_err(std::io::Error::other)?
    }

    /// Rewrites the replay's file as one record, its frames' contents in one
    /// long-window frame. Streams: memory holds the window, never the
    /// replay. A file that is one record already is left as it is.
    pub async fn compact(&self, project_id: i32, replay_id: Uuid) -> std::io::Result<()> {
        self.with_file(project_id, replay_id, |path| {
            let data = std::fs::read(path)?;
            let (records, _) = records(&mut Cursor::new(&data))?;
            if records.len() < 2 {
                return Ok(());
            }
            let ids: Vec<u16> = records.iter().flat_map(|r| r.ids.iter().copied()).collect();
            let dir = path.parent().unwrap_or(Path::new("."));
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            let file = tmp.as_file_mut();
            file.write_all(
                &u16::try_from(ids.len())
                    .map_err(std::io::Error::other)?
                    .to_le_bytes(),
            )?;
            for id in &ids {
                file.write_all(&id.to_le_bytes())?;
            }
            let len_at = file.stream_position()?;
            file.write_all(&0u32.to_le_bytes())?;
            let mut encoder = zstd::stream::Encoder::new(&mut *file, LEVEL)?;
            encoder.long_distance_matching(true)?;
            encoder.window_log(WINDOW_LOG)?;
            for record in &records {
                let mut decoder = zstd::stream::Decoder::new(&data[record.frame.clone()])?;
                std::io::copy(&mut decoder, &mut encoder)?;
            }
            encoder.finish()?;
            let end = file.stream_position()?;
            let len = frame_len((end - len_at - 4) as usize)?;
            file.seek(SeekFrom::Start(len_at))?;
            file.write_all(&len.to_le_bytes())?;
            file.sync_data()?;
            tmp.persist(path).map_err(|e| e.error)?;
            Ok(())
        })
        .await
    }

    /// The rrweb JSON of each segment, in segment order.
    pub async fn segments(
        &self,
        project_id: i32,
        replay_id: Uuid,
    ) -> std::io::Result<Vec<Vec<u8>>> {
        let path = self.path(project_id, replay_id);
        tokio::task::spawn_blocking(move || {
            let data = std::fs::read(path)?;
            Ok(sorted_segments(&data)?
                .into_iter()
                .map(|(_, json)| json)
                .collect())
        })
        .await
        .map_err(std::io::Error::other)?
    }

    /// The recording as the API sends it, `[segment,segment,...]`, a chunk
    /// per segment as it is decompressed: memory holds the compressed file,
    /// the zstd window and a few segments, never the whole recording (a 1 h
    /// replay is tens of MB of JSON). `NotFound` before any chunk when the
    /// replay has no file.
    pub async fn recording(
        &self,
        project_id: i32,
        replay_id: Uuid,
    ) -> std::io::Result<tokio::sync::mpsc::Receiver<std::io::Result<bytes::Bytes>>> {
        let data = self
            .with_file(project_id, replay_id, |path| std::fs::read(path))
            .await?;
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        tokio::task::spawn_blocking(move || {
            if let Err(e) = send_recording(&data, &tx) {
                let _ = tx.blocking_send(Err(e));
            }
        });
        Ok(rx)
    }
}

fn frame_len(len: usize) -> std::io::Result<u32> {
    u32::try_from(len).map_err(std::io::Error::other)
}

/// The whole records of a replay file, and the length they take: anything
/// past it is a torn append. Reads their headers only, not the frames.
fn records(file: &mut (impl Read + Seek)) -> std::io::Result<(Vec<Record>, u64)> {
    let end = file.seek(SeekFrom::End(0))?;
    let mut records = Vec::new();
    let mut at = 0;
    // `end` is checked before each read: what does not fit is torn.
    while at + 2 <= end {
        file.seek(SeekFrom::Start(at))?;
        let mut count = [0; 2];
        file.read_exact(&mut count)?;
        let mut header = vec![0; 2 * usize::from(u16::from_le_bytes(count)) + 4];
        let frame_at = at + 2 + header.len() as u64;
        if frame_at > end {
            break;
        }
        file.read_exact(&mut header)?;
        let (ids, len) = header.split_at(header.len() - 4);
        let frame_end = frame_at + u64::from(u32::from_le_bytes([len[0], len[1], len[2], len[3]]));
        if frame_end > end {
            break;
        }
        records.push(Record {
            ids: ids
                .as_chunks::<2>()
                .0
                .iter()
                .map(|id| u16::from_le_bytes(*id))
                .collect(),
            frame: frame_at as usize..frame_end as usize,
        });
        at = frame_end;
    }
    Ok((records, at))
}

/// Every segment of a replay file, decoded, in segment order.
fn sorted_segments(data: &[u8]) -> std::io::Result<Vec<(u16, Vec<u8>)>> {
    let mut segments = Vec::new();
    for record in records(&mut Cursor::new(data))?.0 {
        let mut decoder = zstd::stream::Decoder::new(&data[record.frame])?;
        for id in record.ids {
            segments.push((id, next_segment(&mut decoder, 0)?));
        }
    }
    segments.sort_by_key(|(id, _)| *id);
    segments.dedup_by_key(|(id, _)| *id);
    Ok(segments)
}

/// The next length-prefixed segment of a decoded record, after `skip` bytes
/// left free at the start of the buffer for the caller.
fn next_segment(content: &mut impl Read, skip: usize) -> std::io::Result<Vec<u8>> {
    let mut len = [0u8; 4];
    content.read_exact(&mut len)?;
    let mut json = vec![0; skip + u32::from_le_bytes(len) as usize];
    content.read_exact(&mut json[skip..])?;
    Ok(json)
}

/// Sends a replay file's segments as one JSON array, in segment order. They
/// are stored in the order they arrived, which is that order unless the SDK
/// retried one: that rare file is sorted in memory instead.
fn send_recording(
    data: &[u8],
    tx: &tokio::sync::mpsc::Sender<std::io::Result<bytes::Bytes>>,
) -> std::io::Result<()> {
    let records = records(&mut Cursor::new(data))?.0;
    let mut first = true;
    // `false` once nobody reads: the client went away.
    let mut send = |mut json: Vec<u8>| {
        json[0] = if std::mem::take(&mut first) {
            b'['
        } else {
            b','
        };
        tx.blocking_send(Ok(json.into())).is_ok()
    };
    let ids: Vec<u16> = records.iter().flat_map(|r| r.ids.iter().copied()).collect();
    if ids.windows(2).all(|w| w[0] < w[1]) {
        for record in records {
            let mut decoder = zstd::stream::Decoder::new(&data[record.frame])?;
            for _ in &record.ids {
                if !send(next_segment(&mut decoder, 1)?) {
                    return Ok(());
                }
            }
        }
    } else {
        for (_, json) in sorted_segments(data)? {
            let mut chunk = Vec::with_capacity(json.len() + 1);
            chunk.push(0);
            chunk.extend(json);
            if !send(chunk) {
                return Ok(());
            }
        }
    }
    let end: &'static [u8] = if first { b"[]" } else { b"]" };
    let _ = tx.blocking_send(Ok(bytes::Bytes::from_static(end)));
    Ok(())
}
