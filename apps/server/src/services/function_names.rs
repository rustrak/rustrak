//! The functions of a minified JavaScript file, by their original names.
//!
//! A source map says where code came from, not which function it is in. This
//! reads that from the minified file with `js-source-scopes`, as Symbolicator
//! does. Its parser is recursive, and an upload nested deep enough overflows
//! the stack, which aborts the process. So it runs in one of its own, `rustrak
//! function-names`, that can only take the names of that file down with it.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use js_source_scopes::{NameResolver, ScopeIndex, ScopeLookupResult, SourceContext};
use sourcemap::DecodedMap;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::{Semaphore, SemaphorePermit};

/// The argument that makes this binary read a file's functions instead of
/// starting the server.
pub const COMMAND: &str = "function-names";

/// What reading one file can take. A 2.6 MB bundle takes 150 MB and a third of
/// a second.
const MAX_MEMORY_KB: u64 = 256 * 1024;
const MAX_TIME: Duration = Duration::from_secs(10);

/// No real bundle this large fits in that memory: a single string of 80 MB
/// already does not.
pub const MAX_FILE_SIZE: usize = 64 * 1024 * 1024;

/// The turn to read a file, one at a time, so that much memory is all that
/// reading takes. It comes before loading the files, which would wait in memory
/// otherwise.
pub struct Reader {
    _turn: SemaphorePermit<'static>,
}

static READER: Semaphore = Semaphore::const_new(1);

/// 0-indexed line and UTF-16 column, as source maps count them, where the
/// function changes, and the name of the one that starts or goes on there:
/// `None` outside every function, and empty for one that nothing names.
type Change = (u32, u32, Option<Box<str>>);

/// Which function each position of a minified file is in.
pub struct FunctionNames(Box<[Change]>);

impl FunctionNames {
    /// How much memory it takes.
    pub fn size(&self) -> usize {
        let names = self.0.iter().filter_map(|(_, _, name)| name.as_ref());
        size_of_val(&*self.0) + names.map(|name| name.len()).sum::<usize>()
    }

    /// The name of the innermost function at a position.
    pub fn at(&self, line: u32, column: u32) -> Option<&str> {
        let after = self
            .0
            .partition_point(|change| (change.0, change.1) <= (line, column));
        self.0[..after].last()?.2.as_deref()
    }
}

impl Reader {
    pub async fn wait() -> Option<Self> {
        let _turn = READER.acquire().await.ok()?;
        Some(Self { _turn })
    }

    /// The functions of a minified file and its source map, or `None` when they
    /// cannot be read within the limits.
    pub async fn read(self, minified: &[u8], map: &[u8]) -> Option<FunctionNames> {
        let error = match tokio::time::timeout(MAX_TIME, ask(minified, map)).await {
            Ok(Ok(output)) => match serde_json::from_slice(&output.stdout) {
                Ok(changes) => return Some(FunctionNames(changes)),
                Err(_) => output.status.to_string(),
            },
            Ok(Err(e)) => e.to_string(),
            Err(timeout) => timeout.to_string(),
        };
        log::warn!("could not read the functions of a minified file: {error}");
        None
    }
}

/// Dropping this kills the process.
async fn ask(minified: &[u8], map: &[u8]) -> io::Result<Output> {
    let mut child = Command::new(program()?)
        .arg(COMMAND)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    if let Some(mut input) = child.stdin.take() {
        let length = (minified.len() as u64).to_le_bytes();
        for part in [&length, minified, map] {
            // It stops reading when it gives up, which its answer tells.
            if input.write_all(part).await.is_err() {
                break;
            }
        }
    }
    child.wait_with_output().await
}

/// The binary that is running, even after an upgrade replaced its file.
fn program() -> io::Result<PathBuf> {
    #[cfg(feature = "test-seams")]
    if let Some(program) = PROGRAM.get() {
        return Ok(program.into());
    }
    if cfg!(target_os = "linux") {
        return Ok("/proc/self/exe".into());
    }
    std::env::current_exe()
}

/// The server's binary, which a test's own is not.
#[cfg(feature = "test-seams")]
pub static PROGRAM: std::sync::OnceLock<&str> = std::sync::OnceLock::new();

/// `rustrak function-names`: reads what [`Reader`] sends and answers it, or tells
/// that it could not.
pub fn run() -> bool {
    // When memory runs out, Linux stops the process with the highest score,
    // which would be the server if it held more than this one.
    let _ = std::fs::write("/proc/self/oom_score_adj", "1000");
    std::thread::spawn(stop_at_the_limits);
    let mut input = Vec::new();
    let answer = io::stdin()
        .read_to_end(&mut input)
        .ok()
        .and_then(|_| changes(&input))
        .and_then(|changes| serde_json::to_vec(&changes).ok());
    let mut output = io::stdout();
    answer.is_some_and(|answer| {
        output
            .write_all(&answer)
            .and_then(|_| output.flush())
            .is_ok()
    })
}

/// The process watches itself: a limit set with `setrlimit` makes mimalloc fail
/// at random, well below it, and a server that was killed stops nothing. Only
/// Linux tells how much memory it takes.
fn stop_at_the_limits() {
    let start = Instant::now();
    while start.elapsed() < MAX_TIME && memory_kb().is_none_or(|kb| kb < MAX_MEMORY_KB) {
        std::thread::sleep(Duration::from_millis(5));
    }
    // Not `exit`, which takes the allocator down while the parser still uses it.
    std::process::abort();
}

/// Allocates nothing, since the process may be exiting meanwhile.
fn memory_kb() -> Option<u64> {
    let mut status = [0; 4096];
    let mut file = std::fs::File::open("/proc/self/status").ok()?;
    let length = file.read(&mut status).ok()?;
    let status = std::str::from_utf8(&status[..length]).ok()?;
    let resident = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?;
    resident.trim().strip_suffix(" kB")?.parse().ok()
}

fn changes(input: &[u8]) -> Option<Vec<Change>> {
    let (length, files) = input.split_first_chunk()?;
    let length = usize::try_from(u64::from_le_bytes(*length)).ok()?;
    let (minified, map) = files.split_at_checked(length)?;
    let minified = std::str::from_utf8(minified).ok()?;
    // `SourceContext` misses some of the line breaks browsers count, and from
    // the first of those on it has every line wrong.
    let miscounted = minified.char_indices().find(|&(at, char)| match char {
        '\r' => !minified[at..].starts_with("\r\n"),
        char => matches!(char, '\u{2028}' | '\u{2029}'),
    });
    let end = miscounted.map_or(minified.len(), |(at, _)| at) as u32;
    // `NameResolver` looks a name up at the wrong column in an index map.
    let map = match sourcemap::decode_slice(map).ok()? {
        DecodedMap::Index(index) => DecodedMap::Regular(index.flatten().ok()?),
        map => map,
    };

    let context = SourceContext::new(minified).ok()?;
    let names = NameResolver::new(&context, &map);
    let scopes = js_source_scopes::extract_scope_names(minified).ok()?;
    let scopes = scopes.into_iter().map(|(range, name)| {
        let name = name.map(|name| names.resolve_name(&name));
        (range, name.filter(|name| !name.is_empty()))
    });
    let index = ScopeIndex::new(scopes.collect()).ok()?;
    let changes = index.iter().map(|(offset, scope)| {
        let name = match scope {
            ScopeLookupResult::NamedScope(name) => Some(name.into()),
            ScopeLookupResult::AnonymousScope => Some("".into()),
            ScopeLookupResult::Unknown => None,
        };
        (offset, name)
    });
    let changes = changes.take_while(|(offset, _)| *offset < end);
    let changes = changes.chain([(end, None)]).filter_map(|(offset, name)| {
        let position = context.offset_to_position(offset)?;
        Some((position.line, position.column, name))
    });
    Some(changes.collect())
}
