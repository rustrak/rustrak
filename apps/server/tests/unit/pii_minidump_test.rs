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
