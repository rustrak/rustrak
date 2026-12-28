//! Data scrubbing in a minidump (`Scrubber::attachment` of an
//! `event.minidump`), as Relay scrubs one: its memory, the Linux
//! environment and command line, and the directories of its modules'
//! paths, each by a selector of its own; one that cannot be read is
//! scrubbed as plain bytes.

use minidump_synth::{DumpString, Memory, Module, SynthMinidump, Thread, x86_context};
use rustrak::pii::{DataScrubbing, Scrubber};
use serde_json::json;
use test_assembler::{Endian, Section};

const STACK: &[u8] = b"stack 127.0.0.1 stack";
const HEAP: &[u8] = b"heap 127.0.0.1 heap";
const ENVIRON: &[u8] = b"HOME=/home/alice\0IP=127.0.0.1\0";
const CODE_FILE: &str = "C:\\Users\\alice\\app.exe";
const DEBUG_FILE: &[u8] = b"C:\\Users\\alice\\app.pdb\0";

/// A minidump with a thread and its stack, more memory, a module and the
/// Linux environment.
fn minidump() -> Vec<u8> {
    minidump_with(DEBUG_FILE)
}

/// [`minidump`], its module's debug file `debug_file`.
fn minidump_with(debug_file: &[u8]) -> Vec<u8> {
    let endian = Endian::Little;
    let context = x86_context(endian, 0xabcd1234, 0x1010);
    let stack = Memory::with_section(Section::with_endian(endian).append_bytes(STACK), 0x1000);
    let heap = Memory::with_section(Section::with_endian(endian).append_bytes(HEAP), 0x9000);
    let thread = Thread::new(endian, 1, &stack, &context);
    let name = DumpString::new(CODE_FILE, endian);
    let cv_record = Section::with_endian(endian)
        .D32(0x5344_5352) // RSDS, a PDB 7.0 record
        .D32(0xabcd1234)
        .D16(0xf00d)
        .D16(0xbeef)
        .append_bytes(b"\x01\x02\x03\x04\x05\x06\x07\x08")
        .D32(1)
        .append_bytes(debug_file);
    let module = Module::new(endian, 0x4000, 0x1000, &name, 0, 0, None).cv_record(&cv_record);
    SynthMinidump::with_endian(endian)
        .add_thread(thread)
        .add(context)
        .add_memory(stack)
        .add_memory(heap)
        .add_module(module)
        .add(name)
        .add(cv_record)
        .set_linux_environ(ENVIRON)
        .finish()
        .expect("a minidump")
}

/// The minidump scrubbed with `selector` applying `rule`.
fn scrubbed(selector: &str, rule: &str) -> Vec<u8> {
    scrubbed_bytes(minidump(), selector, rule)
}

fn scrubbed_bytes(mut data: Vec<u8>, selector: &str, rule: &str) -> Vec<u8> {
    let settings = DataScrubbing {
        pii_config: Some(json!({ "applications": { selector: [rule] } }).to_string()),
        ..DataScrubbing::default()
    };
    let scrubber = Scrubber::new(&settings).unwrap();
    scrubber.attachment("crash.dmp", Some("event.minidump"), &mut data);
    data
}

fn has(data: &[u8], part: &[u8]) -> bool {
    data.windows(part.len()).any(|w| w == part)
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

#[test]
fn the_stack_is_scrubbed_only_by_a_selector_that_names_it() {
    for selector in ["$stack_memory", "$minidump.stack_memory"] {
        let out = scrubbed(selector, "@ip:mask");
        assert!(has(&out, b"stack ********* stack"), "{selector}");
        assert!(has(&out, HEAP), "{selector}");
    }
    // The stack is only maybe personal: none of these reaches it.
    for selector in ["$binary", "**", "$attachments.**", "$minidump.$binary"] {
        let out = scrubbed(selector, "@ip:mask");
        assert!(has(&out, STACK), "{selector}");
    }
}

#[test]
fn the_rest_of_its_memory_is_a_binary() {
    let out = scrubbed("$binary", "@ip:mask");
    assert!(has(&out, b"heap ********* heap"));
    let out = scrubbed("$heap_memory", "@ip:mask");
    assert!(has(&out, b"heap ********* heap"));
    assert!(has(&out, STACK));
}

#[test]
fn the_linux_environment_is_a_binary() {
    let out = scrubbed("$binary", "@ip:mask");
    assert!(has(&out, b"HOME=/home/alice\0IP=*********\0"));
}

#[test]
fn a_module_s_paths_lose_their_directories_and_keep_the_file() {
    let out = scrubbed("$string", "@anything:mask");
    let mut code = utf16(&"*".repeat(14));
    code.extend(utf16("\\app.exe"));
    assert!(has(&out, &code), "the code file");
    let debug = [b"*".repeat(14), b"\\app.pdb\0".to_vec()].concat();
    assert!(has(&out, &debug), "the debug file");
    // Its memory is not a string.
    assert!(has(&out, STACK) && has(&out, HEAP));
}

#[test]
fn a_module_s_paths_are_named_by_their_field() {
    let out = scrubbed("code_file", "@anything:mask");
    assert!(!has(&out, &utf16(CODE_FILE)));
    assert!(has(&out, DEBUG_FILE));
    let out = scrubbed("debug_file", "@anything:mask");
    assert!(has(&out, &utf16(CODE_FILE)));
    assert!(!has(&out, DEBUG_FILE));
}

#[test]
fn a_minidump_keeps_its_length() {
    let before = minidump();
    let out = scrubbed("$binary", "@ip");
    assert_eq!(out.len(), before.len());
    assert!(has(&out, b"heap [ip]***** heap"));
}

#[test]
fn one_that_cannot_be_read_is_scrubbed_as_bytes() {
    let out = scrubbed_bytes(b"MDMP not quite 127.0.0.1".to_vec(), "$binary", "@ip:mask");
    assert_eq!(out, b"MDMP not quite *********");
}

#[test]
fn it_is_scrubbed_with_no_rule_naming_a_file() {
    // Unlike a plain attachment, which Relay reads only once one does.
    let out = scrubbed("$heap_memory", "@ip:mask");
    assert!(!has(&out, HEAP));
}

#[test]
fn what_was_scrubbed_before_a_part_failed_is_kept() {
    // The debug file is not UTF-8: it fails once the memory is scrubbed.
    let settings = DataScrubbing {
        pii_config: Some(json!({ "applications": { "$heap_memory": ["@ip:mask"] } }).to_string()),
        ..DataScrubbing::default()
    };
    let scrubber = Scrubber::new(&settings).unwrap();
    let mut data = minidump_with(b"C:\\app\xff.pdb\0");
    assert!(scrubber.attachment("crash.dmp", Some("event.minidump"), &mut data));
    assert!(has(&data, b"heap ********* heap"));
}

/// `data` with its memory list replaced by `count` entries, all the same
/// `size` bytes from the file's second.
fn overlapping(mut data: Vec<u8>, count: u32, size: u32) -> Vec<u8> {
    let u32_at = |data: &[u8], at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
    let streams = u32_at(&data, 8) as usize;
    let directory = u32_at(&data, 12) as usize;
    let entry = (0..streams)
        .map(|i| directory + i * 12)
        .find(|&at| u32_at(&data, at) == 5) // MemoryListStream
        .expect("a memory list");
    let list = data.len() as u32;
    data.extend(count.to_le_bytes());
    for _ in 0..count {
        data.extend(0x9000u64.to_le_bytes());
        data.extend(size.to_le_bytes());
        data.extend(1u32.to_le_bytes());
    }
    data[entry + 4..entry + 8].copy_from_slice(&(4 + count * 16).to_le_bytes());
    data[entry + 8..entry + 12].copy_from_slice(&list.to_le_bytes());
    data
}

#[test]
fn memory_read_many_times_over_is_still_scrubbed_by_its_part() {
    // Each entry would have the same megabyte read again.
    let data = overlapping(minidump(), 200_000, 1024 * 1024);
    let out = scrubbed_bytes(data, "$heap_memory", "@ip:mask");
    assert!(has(&out, b"heap ********* heap"));
}

/// A readable minidump whose modules are named by `names` and have the
/// code view record `cv`, each one by an index into either.
fn with_modules(
    names: Vec<DumpString>,
    cvs: Vec<Section>,
    modules: &[(usize, Option<usize>)],
) -> Vec<u8> {
    let endian = Endian::Little;
    let context = x86_context(endian, 0xabcd1234, 0x1010);
    let stack = Memory::with_section(Section::with_endian(endian).append_bytes(STACK), 0x1000);
    let thread = Thread::new(endian, 1, &stack, &context);
    let mut dump = SynthMinidump::with_endian(endian)
        .add_thread(thread)
        .add(context)
        .add_memory(stack);
    for (i, &(name, cv)) in modules.iter().enumerate() {
        let base = 0x10000 * (i as u64 + 1);
        let module = Module::new(endian, base, 0x1000, &names[name], 0, 0, None);
        dump = dump.add_module(match cv {
            Some(cv) => module.cv_record(&cvs[cv]),
            None => module,
        });
    }
    for name in names {
        dump = dump.add(name);
    }
    for cv in cvs {
        dump = dump.add(cv);
    }
    dump.finish().expect("a minidump")
}

#[test]
fn a_name_many_modules_share_is_still_scrubbed_by_its_field() {
    let long = format!("C:\\127.0.0.1\\{}\\app.exe", "a".repeat(4096));
    let names = vec![DumpString::new(&long, Endian::Little)];
    let data = with_modules(names, vec![], &[(0, None), (0, None), (0, None)]);
    let out = scrubbed_bytes(data, "code_file", "@ip:mask");
    assert!(!has(&out, &utf16("127.0.0.1")));
    assert!(has(&out, &utf16("app.exe")));
}

#[test]
fn a_code_view_record_many_modules_share_is_read_once() {
    // Each module would have the megabyte record copied, and scanned.
    let path = format!("C:\\127.0.0.1\\{}\\app.pdb\0", "a".repeat(1024 * 1024));
    let cv = Section::with_endian(Endian::Little)
        .D32(0x5344_5352) // RSDS
        .append_bytes(&[0; 16])
        .D32(1)
        .append_bytes(path.as_bytes());
    let count = 1000;
    let names = (0..count)
        .map(|i| DumpString::new(&format!("m{i}.dll"), Endian::Little))
        .collect();
    let modules: Vec<_> = (0..count).map(|i| (i, Some(0))).collect();
    let data = with_modules(names, vec![cv], &modules);
    let out = scrubbed_bytes(data, "debug_file", "@ip:mask");
    assert!(!has(&out, b"\\127.0.0.1\\"));
    assert!(has(&out, b"app.pdb"));
}

#[test]
fn a_module_with_no_image_is_left_out_as_relay_reads_none() {
    let endian = Endian::Little;
    let name = DumpString::new("C:\\127.0.0.1\\app.exe", endian);
    let context = x86_context(endian, 0xabcd1234, 0x1010);
    let stack = Memory::with_section(Section::with_endian(endian).append_bytes(STACK), 0x1000);
    let thread = Thread::new(endian, 1, &stack, &context);
    let data = SynthMinidump::with_endian(endian)
        .add_thread(thread)
        .add(context)
        .add_memory(stack)
        .add_module(Module::new(endian, 0x4000, 0, &name, 0, 0, None))
        .add(name)
        .finish()
        .expect("a minidump");
    let out = scrubbed_bytes(data, "code_file", "@ip:mask");
    assert!(has(&out, &utf16("127.0.0.1")));
}

/// A readable minidump in `endian` with one module at `base` whose code view
/// record is `cv`.
fn with_module_at(endian: Endian, base: u64, cv: Section) -> Vec<u8> {
    let context = x86_context(endian, 0xabcd1234, 0x1010);
    let stack = Memory::with_section(Section::with_endian(endian).append_bytes(STACK), 0x1000);
    let heap = Memory::with_section(Section::with_endian(endian).append_bytes(HEAP), 0x9000);
    let thread = Thread::new(endian, 1, &stack, &context);
    let name = DumpString::new("app.exe", endian);
    let module = Module::new(endian, base, 0x10000, &name, 0, 0, None).cv_record(&cv);
    SynthMinidump::with_endian(endian)
        .add_thread(thread)
        .add(context)
        .add_memory(stack)
        .add_memory(heap)
        .add_module(module)
        .add(name)
        .add(cv)
        .finish()
        .expect("a minidump")
}

#[test]
fn a_big_endian_module_s_base_is_read_in_its_order() {
    let endian = Endian::Big;
    let cv = Section::with_endian(endian)
        .D32(0x5344_5352) // RSDS
        .append_bytes(&[0; 16])
        .D32(1)
        .append_bytes(b"C:\\127.0.0.1\\app.pdb\0");
    // High word 0xffff0000, low 0xffffffff: read swapped, it overflows.
    let data = with_module_at(endian, 0xffff_0000_ffff_ffff, cv);
    let out = scrubbed_bytes(data, "debug_file", "@ip:mask");
    assert!(!has(&out, b"\\127.0.0.1\\"));
    assert!(has(&out, b"app.pdb"));
}

#[test]
fn a_code_view_record_too_short_for_its_kind_cannot_be_read() {
    let endian = Endian::Little;
    let cv = Section::with_endian(endian).D32(0x5344_5352); // RSDS, and nothing more
    let mut data = with_module_at(endian, 0x4000, cv);
    // As the reader rejects it, no part is scrubbed: the file is plain bytes.
    let settings = DataScrubbing {
        pii_config: Some(json!({ "applications": { "$heap_memory": ["@ip:mask"] } }).to_string()),
        ..DataScrubbing::default()
    };
    let scrubber = Scrubber::new(&settings).unwrap();
    assert!(!scrubber.attachment("crash.dmp", Some("event.minidump"), &mut data));
    assert!(has(&data, HEAP));
}
