//! Scrubbing a minidump by its parts, as Relay does: the memory it holds,
//! the Linux environment and command line, and the paths of its modules,
//! each under a name of its own so a selector can tell them apart.

use std::collections::HashSet;
use std::ops::Range;

use minidump::{Minidump, MinidumpMemoryList, MinidumpThreadList};

use super::binary::{self, Compiled, Encodings};
use super::schema::{Pii, Types};
use super::selector::Path;
use super::walk::Application;

const LINUX_CMD_LINE: u32 = 0x4767_0006;
const LINUX_ENVIRON: u32 = 0x4767_0007;
/// `RSDS` and `NB10`: the CodeView records of PDB 7.0 and 2.0 files.
const PDB70: u32 = 0x5344_5352;
const PDB20: u32 = 0x3031_424e;

/// A part of a minidump: what it is, and where its bytes are.
struct Part(Kind, Range<usize>);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// The memory of a thread's stack.
    Stack,
    /// Any other memory.
    Heap,
    /// `/proc/<pid>/environ` or `cmdline`.
    Linux,
    /// A module's path, in UTF-16LE.
    CodeFile,
    /// A module's debug file, in UTF-8.
    DebugFile,
}

/// Why a minidump could not be scrubbed by its parts.
#[derive(Debug)]
pub(super) struct Unreadable;

impl<E: std::error::Error> From<E> for Unreadable {
    fn from(_: E) -> Self {
        Unreadable
    }
}

/// The module list stream, and the size of each of its entries.
const MODULE_LIST: u32 = 4;
const MODULE: usize = 108;

/// The parts of `data` to scrub, read before any is changed.
fn parts(data: &[u8]) -> Result<Vec<Part>, Unreadable> {
    let dump = Minidump::read(data)?;
    let at = |slice: &[u8]| {
        let start = (slice.as_ptr() as usize).checked_sub(data.as_ptr() as usize)?;
        Some(start..start + slice.len())
    };
    let location = |rva: u32, size: u32| -> Result<Range<usize>, Unreadable> {
        let start = usize::try_from(rva)?;
        Ok(start..start + usize::try_from(size)?)
    };
    let u32_in = |data: &[u8], offset: usize| -> Result<u32, Unreadable> {
        let bytes: [u8; 4] = data.get(offset..offset + 4).ok_or(Unreadable)?.try_into()?;
        Ok(match dump.endian {
            minidump::Endian::Little => u32::from_le_bytes(bytes),
            minidump::Endian::Big => u32::from_be_bytes(bytes),
        })
    };
    let u32_at = |offset: usize| u32_in(data, offset);

    let mut parts = Vec::new();
    let threads: MinidumpThreadList = dump.get_stream()?;
    let stacks: HashSet<u32> = threads
        .threads
        .iter()
        .map(|t| t.raw.stack.memory.rva)
        .collect();
    let memory: MinidumpMemoryList = dump.get_stream()?;
    for region in memory.iter() {
        let range = location(region.desc.memory.rva, region.desc.memory.data_size)?;
        let kind = if stacks.contains(&region.desc.memory.rva) {
            Kind::Stack
        } else {
            Kind::Heap
        };
        parts.push(Part(kind, range));
    }
    for stream in [LINUX_ENVIRON, LINUX_CMD_LINE] {
        match dump.get_raw_stream(stream) {
            Ok(bytes) => parts.push(Part(Kind::Linux, at(bytes).ok_or(Unreadable)?)),
            Err(minidump::Error::StreamNotFound) => {}
            Err(e) => return Err(e.into()),
        }
    }
    // Read from the stream itself: the reader would copy each module's
    // name and code view record, which many modules can share.
    let list = dump.get_raw_stream(MODULE_LIST)?;
    let count = usize::try_from(u32_in(list, 0)?)?;
    let first = if list.len() == 8 + count * MODULE {
        8
    } else {
        4
    };
    if list.len() != first + count * MODULE {
        return Err(Unreadable);
    }
    let mut seen = HashSet::new();
    for module in (0..count).map(|i| first + i * MODULE) {
        let field = |offset| u32_in(list, module + offset);
        let (low, high) = match dump.endian {
            minidump::Endian::Little => (field(0)?, field(4)?),
            minidump::Endian::Big => (field(4)?, field(0)?),
        };
        let base = u64::from(low) | u64::from(high) << 32;
        let size = field(8)?;
        // The reader leaves out a module with no image, as Relay sees it.
        if size == 0 || base.checked_add(u64::from(size)).is_none() {
            continue;
        }
        let name = usize::try_from(field(20)?)?;
        if !seen.insert(name) {
            continue;
        }
        let len = usize::try_from(u32_at(name)?)?;
        let code_file = name + 4..name + 4 + len;
        data.get(code_file.clone()).ok_or(Unreadable)?;
        parts.push(Part(Kind::CodeFile, code_file));
        let record = location(field(80)?, field(76)?)?;
        if !record.is_empty() {
            data.get(record.clone()).ok_or(Unreadable)?;
        }
        // Past the signature, the GUID and the age; or the offset, the
        // signature and the age.
        let skip = match u32_at(record.start)? {
            PDB70 => 4 + 16 + 4,
            PDB20 => 4 + 4 + 4 + 4,
            _ => continue,
        };
        // The reader rejects a record too short for its kind.
        if record.len() < skip {
            return Err(Unreadable);
        }
        parts.push(Part(Kind::DebugFile, record.start + skip..record.end));
    }
    Ok(merged(parts))
}

/// `parts` with those of a kind that overlap made one, so no byte is read
/// twice for the same kind: no minidump needs them to overlap.
fn merged(mut parts: Vec<Part>) -> Vec<Part> {
    parts.sort_by_key(|Part(kind, range)| (*kind, range.start));
    let mut out: Vec<Part> = Vec::with_capacity(parts.len());
    for Part(kind, range) in parts {
        match out.last_mut() {
            Some(Part(last, at)) if *last == kind && range.start < at.end => {
                at.end = at.end.max(range.end);
            }
            _ => out.push(Part(kind, range)),
        }
    }
    out
}

/// A minidump that cannot be read, and whether its parts read before that
/// were scrubbed: what was scrubbed stays, as Relay keeps it.
#[derive(Debug)]
pub(super) struct Halted {
    pub changed: bool,
}

/// Scrubs `data`, the minidump `file` (the path of the file itself),
/// part by part. Says whether anything changed.
pub(super) fn scrub(
    apps: &[Application],
    compiled: &Compiled,
    file: &Path,
    data: &mut [u8],
) -> Result<bool, Halted> {
    let mut changed = false;
    scrub_parts(apps, compiled, file, data, &mut changed)
        .map_err(|Unreadable| Halted { changed })?;
    Ok(changed)
}

fn scrub_parts(
    apps: &[Application],
    compiled: &Compiled,
    file: &Path,
    data: &mut [u8],
    changed: &mut bool,
) -> Result<(), Unreadable> {
    for Part(kind, r) in parts(data)? {
        let (key, types, pii, range, encodings) = match kind {
            Kind::Stack => (
                "stack_memory",
                Types::BINARY.with(Types::STACK_MEMORY),
                Pii::Maybe,
                r,
                Encodings::All,
            ),
            Kind::Heap => (
                "heap_memory",
                Types::BINARY.with(Types::HEAP_MEMORY),
                Pii::True,
                r,
                Encodings::All,
            ),
            Kind::Linux => ("", Types::BINARY, Pii::True, r, Encodings::All),
            Kind::CodeFile => ("code_file", Types::STRING, Pii::True, r, Encodings::Utf16),
            Kind::DebugFile => ("debug_file", Types::STRING, Pii::True, r, Encodings::Utf8),
        };
        let path = Path::new(Some(file), Some(key), None, types);
        let bytes = data.get_mut(range).ok_or(Unreadable)?;
        *changed |= match (key, encodings) {
            ("code_file", _) => {
                // Relay reads it as UTF-16 and gives up on what is not.
                let units: Vec<u16> = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|u| u16::from_le_bytes(*u))
                    .collect();
                if bytes.len() % 2 != 0 || char::decode_utf16(units).any(|c| c.is_err()) {
                    return Err(Unreadable);
                }
                binary::file_path(apps, compiled, &path, bytes, encodings)
            }
            ("debug_file", _) => {
                std::str::from_utf8(bytes)?;
                binary::file_path(apps, compiled, &path, bytes, encodings)
            }
            _ => binary::scrub(apps, compiled, &path, pii, bytes, encodings),
        };
    }
    Ok(())
}
