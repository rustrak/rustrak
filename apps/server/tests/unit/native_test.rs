//! Native (Apple) symbolication against a real dSYM.
//!
//! `fixtures/crash_arm64.dwarf` is the DWARF file of `crash.dSYM`, built from
//! `fixtures/crash.c` with `clang -g -O1 -arch arm64` and `dsymutil`;
//! `crash_arm64.src.zip` is what `sentry-cli debug-files bundle-sources`
//! made of it. Expected frames are what Apple's `atos -i` answers for the same
//! addresses, with the binary loaded at 0x104000000:
//!
//! - 0x10400041c (`sdiv`): divide (crash.c:5), inlined in compute (crash.c:10)
//! - 0x10400042c (`bl abort`): divide (crash.c:4), inlined in compute (crash.c:10)
//! - 0x104000430, the return address of that call: main (crash.c:14)
//!
//! Event handling follows Sentry's `sentry/lang/native/processing.py`
//! (2458718b2c) and Symbolicator's `symbolicator-native` (799f5d9696).

use rustrak::services::native::{
    ELF_FILE_TYPE, MACHO_FILE_TYPE, NativeFiles, build_symcaches, is_native_event,
    native_file_type, native_image_ids, parse_debug_id_uuid, symbolicate_event,
};
use serde_json::{Value, json};

const DWARF: &[u8] = include_bytes!("../fixtures/crash_arm64.dwarf");
const SOURCE_BUNDLE: &[u8] = include_bytes!("../fixtures/crash_arm64.src.zip");
const DEBUG_ID: &str = "821b5334-aca1-3d75-bea8-579e8f53103a";
const APP: &str = "/private/var/containers/Bundle/Application/7A8E/Crash.app/Crash";

fn symcache() -> Vec<u8> {
    let caches = build_symcaches(DWARF).expect("valid dSYM");
    assert_eq!(caches.len(), 1);
    assert_eq!(caches[0].0.to_string(), DEBUG_ID);
    caches.into_iter().next().unwrap().2
}

/// A sentry-cocoa event: frames caller first, the crashing frame last.
fn event(frames: Value) -> Value {
    json!({
        "platform": "cocoa",
        "contexts": {"os": {"type": "os", "name": "iOS"}},
        "exception": {"values": [{
            "type": "SIGABRT",
            "mechanism": {"type": "mach", "meta": {"signal": {"number": 6}}},
            "stacktrace": {"frames": frames}
        }]},
        "debug_meta": {"images": [
            {"type": "macho", "debug_id": DEBUG_ID, "code_file": APP,
             "image_addr": "0x104000000", "image_size": 16384, "arch": "arm64"},
            {"type": "macho", "debug_id": "11111111-2222-3333-4444-555555555555",
             "code_file": "/usr/lib/system/libsystem_kernel.dylib",
             "image_addr": "0x180000000", "image_size": 65536, "arch": "arm64"}
        ]}
    })
}

fn frame(addr: &str) -> Value {
    json!({"instruction_addr": addr, "in_app": true})
}

fn files<'a>(cache: Option<&'a [u8]>, bundle: Option<&'a [u8]>) -> NativeFiles<'a> {
    NativeFiles {
        symcaches: vec![(DEBUG_ID.to_string(), cache)],
        source_bundles: bundle
            .map(|b| (DEBUG_ID.to_string(), b))
            .into_iter()
            .collect(),
    }
}

fn frames(event: &Value) -> &Vec<Value> {
    event["exception"]["values"][0]["stacktrace"]["frames"]
        .as_array()
        .unwrap()
}

fn summary(frames: &[Value]) -> Vec<String> {
    frames
        .iter()
        .map(|f| format!("{} {}:{}", f["function"], f["filename"], f["lineno"]))
        .collect()
}

#[test]
fn crashing_frame_expands_inlined_functions() {
    let cache = symcache();
    let mut event = event(json!([frame("0x10400041c")]));

    symbolicate_event(&mut event, &files(Some(&cache), None));

    let out = frames(&event);
    // Caller first, like the event: compute called the inlined divide.
    assert_eq!(
        summary(out),
        ["\"compute\" \"crash.c\":10", "\"divide\" \"crash.c\":5"]
    );
    for f in out {
        assert_eq!(f["package"], APP);
        assert_eq!(f["abs_path"], "/tmp/rustrak-fixture/crash.c");
        assert_eq!(f["instruction_addr"], "0x10400041c");
        assert_eq!(f["data"]["symbolicator_status"], "symbolicated");
        assert_eq!(f["in_app"], true);
    }
    assert_eq!(
        event["exception"]["values"][0]["raw_stacktrace"]["frames"],
        json!([frame("0x10400041c")])
    );
}

/// `rel:<index>` and `rel:<debug id>` name the image by its position in
/// `debug_meta.images`, which lookup sorts by address: listed after the
/// system image here, the app keeps index 1.
#[test]
fn relative_addresses_find_the_image_by_index_or_debug_id() {
    let cache = symcache();
    for mode in ["rel:1", &format!("rel:{DEBUG_ID}")] {
        let mut event = event(json!([
            {"instruction_addr": "0x41c", "addr_mode": mode, "in_app": true}
        ]));
        event["debug_meta"]["images"]
            .as_array_mut()
            .unwrap()
            .reverse();

        symbolicate_event(&mut event, &files(Some(&cache), None));

        assert_eq!(
            summary(frames(&event)),
            ["\"compute\" \"crash.c\":10", "\"divide\" \"crash.c\":5"],
            "{mode}"
        );
    }
}

/// An image without `image_size` spans up to the next image.
#[test]
fn an_image_without_a_size_spans_to_the_next_one() {
    let cache = symcache();
    let mut event = event(json!([frame("0x10400041c")]));
    event["debug_meta"]["images"][0]
        .as_object_mut()
        .unwrap()
        .remove("image_size");

    symbolicate_event(&mut event, &files(Some(&cache), None));

    assert_eq!(
        summary(frames(&event)),
        ["\"compute\" \"crash.c\":10", "\"divide\" \"crash.c\":5"]
    );
}

#[test]
fn caller_frames_resolve_the_call_not_the_return_address() {
    // The return address 0x430 is main's first instruction; the call that
    // left it is at 0x42c, in compute.
    let cache = symcache();
    let mut event = event(json!([frame("0x104000430"), frame("0x10400041c")]));

    symbolicate_event(&mut event, &files(Some(&cache), None));

    let out = frames(&event);
    assert_eq!(
        summary(out),
        [
            "\"compute\" \"crash.c\":10",
            "\"divide\" \"crash.c\":4",
            "\"compute\" \"crash.c\":10",
            "\"divide\" \"crash.c\":5",
        ]
    );
    assert_eq!(out[0]["instruction_addr"], "0x10400042c");
}

#[test]
fn adjustment_none_keeps_every_address() {
    let cache = symcache();
    let mut event = event(json!([frame("0x104000430"), frame("0x10400041c")]));
    event["exception"]["values"][0]["stacktrace"]["instruction_addr_adjustment"] = json!("none");

    symbolicate_event(&mut event, &files(Some(&cache), None));

    assert_eq!(frames(&event)[0]["function"], "main");
    assert_eq!(frames(&event)[0]["lineno"], 14);
}

#[test]
fn applies_source_context_from_the_source_bundle() {
    let cache = symcache();
    let mut event = event(json!([frame("0x10400041c")]));

    symbolicate_event(&mut event, &files(Some(&cache), Some(SOURCE_BUNDLE)));

    let divide = &frames(&event)[1];
    assert_eq!(divide["context_line"], "    return a / b;");
    assert_eq!(
        divide["pre_context"],
        json!([
            "#include <stdlib.h>",
            "",
            "static inline __attribute__((always_inline)) int divide(int a, int b) {",
            "    if (b == 0) abort();"
        ])
    );
    assert_eq!(divide["post_context"][0], "}");
}

#[test]
fn a_missing_dsym_for_the_app_is_an_error_but_not_for_the_system() {
    let mut event = event(json!([frame("0x180000100"), frame("0x10400041c")]));
    let files = NativeFiles {
        symcaches: vec![
            (DEBUG_ID.to_string(), None),
            ("11111111-2222-3333-4444-555555555555".to_string(), None),
        ],
        source_bundles: vec![],
    };

    symbolicate_event(&mut event, &files);

    assert_eq!(
        event["errors"],
        json!([{
            "type": "native_missing_dsym",
            "message": null,
            "image_path": APP,
            "image_uuid": DEBUG_ID,
            "image_arch": "arm64"
        }])
    );
    let out = frames(&event);
    assert_eq!(out[1]["data"]["symbolicator_status"], "missing");
    assert_eq!(out[1]["package"], APP);
    assert_eq!(out[1].get("function"), None);
    let images = &event["debug_meta"]["images"];
    assert_eq!(images[0]["debug_status"], "missing");
    assert_eq!(images[1]["debug_status"], "missing");
}

#[test]
fn image_statuses_say_what_was_used() {
    let cache = symcache();
    let mut event = event(json!([frame("0x10400041c")]));

    symbolicate_event(&mut event, &files(Some(&cache), None));

    let images = &event["debug_meta"]["images"];
    assert_eq!(images[0]["debug_status"], "found");
    assert_eq!(images[1]["debug_status"], "unused");
    assert_eq!(event.get("errors"), None);
}

#[test]
fn frames_outside_every_image_stay_and_say_so() {
    let cache = symcache();
    let mut event = event(json!([frame("0x200000000"), frame("0x10400041c")]));

    symbolicate_event(&mut event, &files(Some(&cache), None));

    let out = frames(&event);
    assert_eq!(out[0]["instruction_addr"], "0x200000000");
    assert_eq!(out[0]["data"]["symbolicator_status"], "unknown_image");
}

#[test]
fn a_trailing_null_frame_is_dropped() {
    // Symbolicator drops the outermost frame when it is null-ish and unmapped.
    let cache = symcache();
    let mut event = event(json!([frame("0x0"), frame("0x10400041c")]));

    symbolicate_event(&mut event, &files(Some(&cache), None));

    assert_eq!(frames(&event).len(), 2);
    assert_eq!(frames(&event)[0]["function"], "compute");
}

#[test]
fn leaves_other_frames_alone() {
    let cache = symcache();
    let js = json!({"function": "x", "platform": "javascript", "instruction_addr": "0x10400041c"});
    let done =
        json!({"instruction_addr": "0x10400041c", "data": {"symbolicator_status": "symbolicated"}});
    let mut event = event(json!([js.clone(), done.clone()]));

    symbolicate_event(&mut event, &files(Some(&cache), None));

    assert_eq!(*frames(&event), vec![js, done]);
}

#[test]
fn detects_native_events_and_their_images() {
    assert!(is_native_event(&json!({"platform": "cocoa"})));
    assert!(is_native_event(&json!({
        "platform": "javascript",
        "exception": {"values": [{"stacktrace": {"frames": [{"platform": "native"}]}}]}
    })));
    assert!(!is_native_event(&json!({"platform": "java"})));
    assert_eq!(
        native_image_ids(&event(json!([]))),
        [DEBUG_ID, "11111111-2222-3333-4444-555555555555"]
    );
}

#[test]
fn rejects_what_is_not_a_debug_file() {
    assert!(build_symcaches(b"\xcf\xfa\xed\xfe not really mach-o").is_err());
}

/// `rel:<debug id>` frames find their image without scanning every image:
/// eight times the images and frames must not cost sixty-four times as much.
#[test]
fn relative_lookups_are_linear_in_frames_and_images() {
    let id = |i: usize| format!("00000000-0000-0000-0000-{i:012x}");
    let best = |n: usize| {
        (0..3)
            .map(|_| {
                let images: Vec<Value> = (0..n)
                    .map(|i| json!({"type": "macho", "debug_id": id(i)}))
                    .collect();
                let frames: Vec<Value> = (0..n)
                    .map(|_| json!({"instruction_addr": 1, "addr_mode": format!("rel:{}", id(n - 1))}))
                    .collect();
                let mut event = json!({"platform": "native", "debug_meta": {"images": images},
                    "exception": {"values": [{"type": "E", "stacktrace": {"frames": frames}}]}});
                let files = NativeFiles {
                    symcaches: (0..n).map(|i| (id(i), None)).collect(),
                    source_bundles: vec![],
                };
                let t = std::time::Instant::now();
                symbolicate_event(&mut event, &files);
                t.elapsed().as_secs_f64()
            })
            .fold(f64::MAX, f64::min)
    };
    let (small, large) = (best(500), best(4_000));
    assert!(
        large < small * 24.0,
        "8x the frames and images took {:.1}x the time",
        large / small
    );
}

/// Owner decision: a Swift name the client sent is not demangled when no
/// debug file symbolicates its frame; it stays as sent.
#[test]
fn an_unsymbolicated_swift_name_stays_as_sent() {
    let swift = "$s8mangling12GenericUnionO3FooyACyxGSicAEmlF";
    let mut event = event(json!([{"instruction_addr": "0x10400041c", "function": swift}]));

    symbolicate_event(&mut event, &files(None, None));

    assert_eq!(frames(&event)[0]["data"]["symbolicator_status"], "missing");
    assert_eq!(frames(&event)[0]["function"], swift);
}

/// C++ names keep Symbolicator's demangling, whose output is bounded.
#[test]
fn an_unsymbolicated_cpp_name_is_still_demangled() {
    let mut event =
        event(json!([{"instruction_addr": "0x10400041c", "function": "_ZN3foo3barEv"}]));

    symbolicate_event(&mut event, &files(None, None));

    assert_eq!(frames(&event)[0]["function"], "foo::bar");
}

// ---------------------------------------------------------------------------
// Linux ELF symbolication against real x86_64 ELF fixtures built from crash.c:
//   clang -gdwarf-4 -O1 -fno-optimize-sibling-calls -fPIE -pie \
//     -Wl,--build-id=sha1 /tmp/rustrak-fixture/crash.c -o crash_full
//   objcopy --only-keep-debug crash_full crash_x86_64.debug
//   objcopy --strip-debug crash_full crash_x86_64.elf
//
// Verified with `addr2line -f -i -e crash_x86_64.debug`:
// - 0x114c (`idiv`): divide (crash.c:5), inlined in compute (crash.c:10)
// - 0x115c (return address of `call abort@plt` at 0x1157; -1 -> 0x115b):
//   divide (crash.c:4), inlined in compute (crash.c:10)
// - 0x116c (return address of `call compute` at 0x1167; -1 -> 0x116b):
//   main (crash.c:14)
// ---------------------------------------------------------------------------

const ELF_DEBUG: &[u8] = include_bytes!("../fixtures/crash_x86_64.debug");
const ELF_SYMTAB: &[u8] = include_bytes!("../fixtures/crash_x86_64.elf");
const ELF_SOURCE_BUNDLE: &[u8] = include_bytes!("../fixtures/crash_x86_64.src.zip");
const ELF_DEBUG_ID: &str = "4b8b2022-ba00-3db3-67ff-d46395eae43c";
const ELF_APP: &str = "/usr/local/bin/crash";

fn elf_symcache() -> Vec<u8> {
    assert_eq!(native_file_type(DWARF), Some(MACHO_FILE_TYPE));
    assert_eq!(native_file_type(ELF_DEBUG), Some(ELF_FILE_TYPE));
    assert_eq!(native_file_type(ELF_SYMTAB), Some(ELF_FILE_TYPE));
    let caches = build_symcaches(ELF_DEBUG).expect("valid ELF debug file");
    assert_eq!(caches.len(), 1);
    assert_eq!(caches[0].0.to_string(), ELF_DEBUG_ID);
    assert!(caches[0].1, "split .debug ELF must report DWARF debug info");
    caches.into_iter().next().unwrap().2
}

fn linux_event(frames: Value) -> Value {
    json!({
        "platform": "native",
        "contexts": {"os": {"type": "os", "name": "Linux"}},
        "exception": {"values": [{
            "type": "SIGABRT",
            "mechanism": {"type": "signalhandler", "meta": {"signal": {"number": 6}}},
            "stacktrace": {"frames": frames}
        }]},
        "debug_meta": {"images": [
            {"type": "elf", "debug_id": format!("{ELF_DEBUG_ID}-0"), "code_file": ELF_APP,
             "image_addr": "0x555555554000", "image_size": 16384, "arch": "x86_64"},
            {"type": "elf", "debug_id": "22222222-3333-4444-5555-666666666666",
             "code_file": "/lib/x86_64-linux-gnu/libc.so.6",
             "image_addr": "0x7ffff7c00000", "image_size": 65536, "arch": "x86_64"}
        ]}
    })
}

fn elf_files<'a>(cache: Option<&'a [u8]>, bundle: Option<&'a [u8]>) -> NativeFiles<'a> {
    NativeFiles {
        symcaches: vec![(ELF_DEBUG_ID.to_string(), cache)],
        source_bundles: bundle
            .map(|b| (ELF_DEBUG_ID.to_string(), b))
            .into_iter()
            .collect(),
    }
}

#[test]
fn elf_symbolicates_inlined_and_caller_frames_with_source_context() {
    let cache = elf_symcache();
    // Caller first: main (return addr 0x116c) -> compute/divide (return addr 0x115c) -> idiv (0x114c)
    let mut event = linux_event(json!([
        frame("0x55555555516c"),
        frame("0x55555555515c"),
        frame("0x55555555514c"),
    ]));

    symbolicate_event(
        &mut event,
        &elf_files(Some(&cache), Some(ELF_SOURCE_BUNDLE)),
    );

    let out = frames(&event);
    assert_eq!(
        summary(out),
        [
            "\"main\" \"crash.c\":14",
            "\"compute\" \"crash.c\":10",
            "\"divide\" \"crash.c\":4",
            "\"compute\" \"crash.c\":10",
            "\"divide\" \"crash.c\":5",
        ]
    );
    // x86_64 caller adjustment subtracts 1 from return addresses.
    assert_eq!(out[0]["instruction_addr"], "0x55555555516b");
    assert_eq!(out[1]["instruction_addr"], "0x55555555515b");
    assert_eq!(out[4]["instruction_addr"], "0x55555555514c");
    assert_eq!(out[4]["context_line"], "    return a / b;");
    assert_eq!(out[4]["package"], ELF_APP);
    assert_eq!(event["debug_meta"]["images"][0]["debug_status"], "found");
    assert_eq!(event["debug_meta"]["images"][1]["debug_status"], "unused");
    assert_eq!(event.get("errors"), None);
}

#[test]
fn elf_symtab_only_resolves_functions_without_debug_info() {
    let caches = build_symcaches(ELF_SYMTAB).expect("valid ELF executable with symtab");
    assert_eq!(caches.len(), 1);
    assert_eq!(caches[0].0.to_string(), ELF_DEBUG_ID);
    assert!(!caches[0].1, "stripped-debug ELF must report no DWARF");
    let cache = caches.into_iter().next().unwrap().2;

    let mut event = linux_event(json!([frame("0x55555555516c"), frame("0x55555555514c")]));
    symbolicate_event(&mut event, &elf_files(Some(&cache), None));

    let out = frames(&event);
    assert_eq!(out[0]["function"], "main");
    assert_eq!(out[1]["function"], "compute");
    assert_eq!(out[1]["data"]["symbolicator_status"], "symbolicated");
}

#[test]
fn elf_missing_debug_file_errors_for_app_but_not_linux_system_libs() {
    let mut event = linux_event(json!([frame("0x7ffff7c00100"), frame("0x55555555514c"),]));
    let files = NativeFiles {
        symcaches: vec![
            (ELF_DEBUG_ID.to_string(), None),
            ("22222222-3333-4444-5555-666666666666".to_string(), None),
        ],
        source_bundles: vec![],
    };

    symbolicate_event(&mut event, &files);

    assert_eq!(
        event["errors"],
        json!([{
            "type": "native_missing_dsym",
            "message": null,
            "image_path": ELF_APP,
            "image_uuid": format!("{ELF_DEBUG_ID}-0"),
            "image_arch": "x86_64"
        }])
    );
    assert_eq!(event["debug_meta"]["images"][0]["debug_status"], "missing");
    assert_eq!(event["debug_meta"]["images"][1]["debug_status"], "missing");
}

#[test]
fn parses_plain_and_appendix_debug_ids() {
    assert_eq!(
        parse_debug_id_uuid(ELF_DEBUG_ID).map(|u| u.to_string()),
        Some(ELF_DEBUG_ID.to_string())
    );
    assert_eq!(
        parse_debug_id_uuid(&format!("{ELF_DEBUG_ID}-0")).map(|u| u.to_string()),
        Some(ELF_DEBUG_ID.to_string())
    );
    assert_eq!(
        parse_debug_id_uuid("00000000-0000-0000-0000-000000000000"),
        None
    );
    assert_eq!(
        parse_debug_id_uuid("00000000-0000-0000-0000-000000000000-0"),
        None
    );
    assert_eq!(
        parse_debug_id_uuid("00000000-0000-0000-0000-000000000000-1"),
        None
    );
    assert_eq!(parse_debug_id_uuid("not-a-debug-id"), None);
}

#[test]
fn rejects_malformed_elf() {
    assert_eq!(
        native_file_type(b"\x7fELF not really an elf"),
        Some(ELF_FILE_TYPE)
    );
    assert!(build_symcaches(b"\x7fELF not really an elf").is_err());
}

// ---------------------------------------------------------------------------
// Android NDK ARM64 ELF fixtures: built from `fixtures/crash.c` with
// `clang --target=aarch64-linux-android21 -fPIC -gdwarf-4 -O1
// -fno-optimize-sibling-calls` + `ld.lld -shared --build-id=sha1` and split
// with `llvm-objcopy --only-keep-debug`.
//
// Verified with `llvm-objdump -d` and `llvm-symbolizer -f -i`:
// - 0x103c8 (`bl abort@plt`): divide (crash.c:4), inlined in compute (crash.c:10)
//   (0x103cc is the start of `main`, so ARM64 -4 caller adjustment is required
//   to resolve 0x103cc back to `divide`/`compute` instead of `main`)
// - 0x103d8 (`bl compute@plt`), return address 0x103dc (-4 -> 0x103d8):
//   main (crash.c:14)
// ---------------------------------------------------------------------------

const ANDROID_ELF_DEBUG: &[u8] = include_bytes!("../fixtures/crash_aarch64.debug");
const ANDROID_ELF_SOURCE_BUNDLE: &[u8] = include_bytes!("../fixtures/crash_aarch64.src.zip");
const ANDROID_ELF_DEBUG_ID: &str = "cb2fe877-32a8-3384-e1f6-82b810403048";
const ANDROID_LIB: &str = "/data/app/com.example.app/lib/arm64/libcrash.so";

#[test]
fn android_ndk_arm64_symbolicates_native_frames_alongside_java_frames() {
    assert_eq!(native_file_type(ANDROID_ELF_DEBUG), Some(ELF_FILE_TYPE));
    let caches = build_symcaches(ANDROID_ELF_DEBUG).expect("valid ARM64 ELF debug file");
    assert_eq!(caches.len(), 1);
    assert_eq!(caches[0].0.to_string(), ANDROID_ELF_DEBUG_ID);
    assert!(caches[0].1, "split ARM64 .debug must report DWARF info");
    let cache = caches.into_iter().next().unwrap().2;

    // Android events commonly carry event platform "java" with per-frame
    // platform "native" for NDK frames (caller first, crashing frame last).
    let mut event = json!({
        "platform": "java",
        "contexts": {"os": {"type": "os", "name": "Android"}},
        "exception": {"values": [{
            "type": "SIGABRT",
            "mechanism": {"type": "signalhandler", "meta": {"signal": {"number": 6}}},
            "stacktrace": {"frames": [
                {
                    "filename": "MainActivity.java",
                    "function": "onCreate",
                    "module": "com.example.app.MainActivity",
                    "lineno": 42
                },
                {"platform": "native", "instruction_addr": "0x70000103dc"},
                {"platform": "native", "instruction_addr": "0x70000103cc"},
                {"platform": "native", "instruction_addr": "0x7000100100"}
            ]}
        }]},
        "debug_meta": {"images": [
            {
                "type": "elf",
                "debug_id": format!("{ANDROID_ELF_DEBUG_ID}-0"),
                "code_file": ANDROID_LIB,
                "image_addr": "0x7000000000",
                "image_size": 131072,
                "arch": "arm64"
            },
            {
                "type": "elf",
                "debug_id": "33333333-4444-5555-6666-777777777777",
                "code_file": "/system/lib64/libc.so",
                "image_addr": "0x7000100000",
                "image_size": 65536,
                "arch": "arm64"
            }
        ]}
    });

    assert!(
        is_native_event(&event),
        "Java event with native NDK frames must enter native symbolication"
    );

    let files = NativeFiles {
        symcaches: vec![
            (ANDROID_ELF_DEBUG_ID.to_string(), Some(cache.as_slice())),
            ("33333333-4444-5555-6666-777777777777".to_string(), None),
        ],
        source_bundles: vec![(ANDROID_ELF_DEBUG_ID.to_string(), ANDROID_ELF_SOURCE_BUNDLE)],
    };

    symbolicate_event(&mut event, &files);

    let out = frames(&event);
    assert_eq!(out.len(), 5);

    // Outer Java frame is preserved untouched.
    assert_eq!(out[0]["function"], "onCreate");
    assert_eq!(out[0]["filename"], "MainActivity.java");
    assert_eq!(out[0]["lineno"], 42);
    assert!(out[0]["data"]["symbolicator_status"].is_null());

    // Native ARM64 frames: 4-byte caller-address adjustment + inline expansion + source context.
    assert_eq!(
        summary(&out[1..4]),
        [
            "\"main\" \"crash.c\":14",
            "\"compute\" \"crash.c\":10",
            "\"divide\" \"crash.c\":4",
        ]
    );
    assert_eq!(out[1]["instruction_addr"], "0x70000103d8");
    assert_eq!(out[1]["context_line"], "    return compute(argc + 6);");
    assert_eq!(out[1]["package"], ANDROID_LIB);
    assert_eq!(out[2]["instruction_addr"], "0x70000103c8");
    assert_eq!(out[3]["instruction_addr"], "0x70000103c8");
    assert_eq!(out[3]["context_line"], "    if (b == 0) abort();");

    // Innermost Android system libc frame stays missing without an app error.
    assert_eq!(out[4]["data"]["symbolicator_status"], "missing");
    assert_eq!(event["debug_meta"]["images"][0]["debug_status"], "found");
    assert_eq!(event["debug_meta"]["images"][1]["debug_status"], "missing");
    assert_eq!(event.get("errors"), None);
}
