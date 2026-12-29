//! Grouping by stacktrace: when an exception's frames say where it was
//! raised, they group it and its message does not (GH #740).

use rustrak::services::grouping::calculate_grouping_key;
use serde_json::{Value, json};

fn frame(filename: &str, function: &str, in_app: bool) -> Value {
    json!({ "filename": filename, "function": function, "lineno": 10, "in_app": in_app })
}

fn query_exception(value: &str, frames: Vec<Value>) -> Value {
    json!({
        "platform": "php",
        "exception": { "values": [{
            "type": "Illuminate\\Database\\QueryException",
            "value": value,
            "stacktrace": { "frames": frames }
        }]}
    })
}

fn app_frames() -> Vec<Value> {
    vec![
        frame("vendor/laravel/Connection.php", "runQueryCallback", false),
        frame("app/Listeners/SeoProErrorLogger.php", "handle", true),
    ]
}

#[test]
fn the_same_stacktrace_with_different_messages_is_one_issue() {
    let article = query_exception("values (default, /img/articles/article.jpg)", app_frames());
    let product = query_exception("values (default, /img/products/product.jpg)", app_frames());

    assert_eq!(
        calculate_grouping_key(&article),
        calculate_grouping_key(&product)
    );
}

#[test]
fn the_same_message_raised_from_different_code_is_two_issues() {
    let here = query_exception("boom", app_frames());
    let there = query_exception(
        "boom",
        vec![frame("app/Jobs/ImportProducts.php", "handle", true)],
    );

    assert_ne!(
        calculate_grouping_key(&here),
        calculate_grouping_key(&there)
    );
}

#[test]
fn only_in_app_frames_group_when_there_are_any() {
    let mut upgraded_framework = app_frames();
    upgraded_framework.insert(0, frame("vendor/laravel/Pipeline.php", "carry", false));

    assert_eq!(
        calculate_grouping_key(&query_exception("boom", app_frames())),
        calculate_grouping_key(&query_exception("boom", upgraded_framework))
    );
}

#[test]
fn without_in_app_frames_every_frame_groups() {
    let vendor_only = |value: &str, function: &str| {
        query_exception(
            value,
            vec![frame("vendor/laravel/Connection.php", function, false)],
        )
    };

    assert_eq!(
        calculate_grouping_key(&vendor_only("one", "runQueryCallback")),
        calculate_grouping_key(&vendor_only("two", "runQueryCallback"))
    );
    assert_ne!(
        calculate_grouping_key(&vendor_only("one", "runQueryCallback")),
        calculate_grouping_key(&vendor_only("one", "select"))
    );
}

fn python_exception(frames: Vec<Value>) -> Value {
    json!({
        "platform": "python",
        "exception": { "values": [{
            "type": "KeyError", "value": "'id'",
            "stacktrace": { "frames": frames }
        }]}
    })
}

#[test]
fn the_module_groups_a_frame_instead_of_its_filename() {
    let at = |module: &str, filename: &str| {
        python_exception(vec![json!({
            "module": module, "filename": filename,
            "function": "checkout", "in_app": true
        })])
    };

    assert_eq!(
        calculate_grouping_key(&at("shop.views", "shop/views.py")),
        calculate_grouping_key(&at("shop.views", "shop/views.pyc"))
    );
    assert_ne!(
        calculate_grouping_key(&at("shop.views", "views.py")),
        calculate_grouping_key(&at("admin.views", "views.py"))
    );
}

#[test]
fn recursion_depth_does_not_split_an_issue() {
    let recursive = |depth: usize| {
        let call = json!({
            "module": "tree", "function": "walk", "lineno": 3, "in_app": true
        });
        python_exception(vec![call; depth])
    };

    assert_eq!(
        calculate_grouping_key(&recursive(3)),
        calculate_grouping_key(&recursive(50))
    );
}

#[test]
fn a_package_call_breaks_a_run_of_identical_application_calls() {
    let call = frame("app.php", "run", true);
    let package = frame("vendor.php", "dispatch", false);
    let repeated = query_exception("boom", vec![call.clone(), package, call.clone()]);
    let recursive = query_exception("boom", vec![call.clone(), call]);
    assert_ne!(
        calculate_grouping_key(&repeated),
        calculate_grouping_key(&recursive)
    );
}

#[test]
fn a_null_field_is_the_same_call_as_a_missing_one() {
    // Sentry reads both as `None` when it compares frames for recursion.
    let call = json!({ "module": "tree", "function": "walk", "lineno": 3, "in_app": true });
    let mut with_null = call.clone();
    with_null["colno"] = Value::Null;

    assert_eq!(
        calculate_grouping_key(&python_exception(vec![call.clone(), call.clone()])),
        calculate_grouping_key(&python_exception(vec![call, with_null]))
    );
}

fn raised_at_line(platform: &str, context_line: &str) -> Value {
    json!({
        "platform": platform,
        "exception": { "values": [{
            "type": "Error", "value": "boom",
            "stacktrace": { "frames": [{
                "filename": "app/Billing.php", "function": "charge",
                "context_line": context_line, "in_app": true
            }]}
        }]}
    })
}

#[test]
fn two_throws_in_one_function_are_two_issues_where_source_is_trusted() {
    for platform in ["php", "python", "javascript", "node", "ruby"] {
        assert_ne!(
            calculate_grouping_key(&raised_at_line(platform, "throw new Declined();")),
            calculate_grouping_key(&raised_at_line(platform, "throw new Expired();")),
            "{platform}"
        );
    }
}

#[test]
fn the_source_line_does_not_group_other_platforms() {
    assert_eq!(
        calculate_grouping_key(&raised_at_line("java", "throw new Declined();")),
        calculate_grouping_key(&raised_at_line("java", "throw new Expired();"))
    );
}

#[test]
fn reindenting_the_source_line_keeps_the_issue() {
    assert_eq!(
        calculate_grouping_key(&raised_at_line("php", "throw new Declined();")),
        calculate_grouping_key(&raised_at_line("php", "\t  throw  new Declined();  "))
    );
}

#[test]
fn a_source_line_over_120_characters_is_ignored() {
    let long = |tail: &str| format!("$x = [{}{tail}];", "1, ".repeat(40));
    assert_eq!(
        calculate_grouping_key(&raised_at_line("php", &long("2"))),
        calculate_grouping_key(&raised_at_line("php", &long("3")))
    );
}

fn js_exception(frames: Vec<Value>) -> Value {
    json!({
        "platform": "javascript",
        "exception": { "values": [{
            "type": "TypeError", "value": "x is undefined",
            "stacktrace": { "frames": frames }
        }]}
    })
}

#[test]
fn a_bundle_url_sent_only_as_the_filename_keeps_the_issue() {
    // Relay moves `filename` into a missing `abs_path` before grouping, so a
    // URL there is still a URL.
    let bundle = |name: &str| {
        js_exception(vec![json!({
            "filename": format!("https://example.com/assets/{name}"),
            "function": "handleClick", "in_app": true
        })])
    };

    assert_eq!(
        calculate_grouping_key(&bundle("app.3f2a91.js")),
        calculate_grouping_key(&bundle("app.9c1b07.js"))
    );
}

#[test]
fn a_new_bundle_hash_after_a_deploy_keeps_the_issue() {
    let bundle = |name: &str| {
        js_exception(vec![json!({
            "abs_path": format!("https://example.com/assets/{name}"),
            "filename": name, "function": "handleClick", "in_app": true
        })])
    };

    assert_eq!(
        calculate_grouping_key(&bundle("app.3f2a91.js")),
        calculate_grouping_key(&bundle("app.9c1b07.js"))
    );
}

#[test]
fn a_javascript_method_groups_by_its_name_not_its_receiver() {
    let calling = |function: &str| {
        js_exception(vec![json!({
            "filename": "app.js", "function": function, "in_app": true
        })])
    };

    assert_eq!(
        calculate_grouping_key(&calling("Object.handleClick")),
        calculate_grouping_key(&calling("HTMLButtonElement.handleClick"))
    );
}

#[test]
fn browsers_naming_anonymous_functions_differently_keep_the_issue() {
    let calling = |function: &str| {
        js_exception(vec![json!({
            "filename": "app.js", "function": function, "in_app": true
        })])
    };

    assert_eq!(
        calculate_grouping_key(&calling("<anonymous>")),
        calculate_grouping_key(&calling("?"))
    );
}

#[test]
fn native_code_and_eval_frames_do_not_group() {
    let handler = json!({ "filename": "app.js", "function": "handleClick", "in_app": true });
    let native = json!({ "abs_path": "[native code]", "function": "forEach", "in_app": true });
    let eval = json!({ "filename": "app.js", "function": "eval", "in_app": true });

    assert_eq!(
        calculate_grouping_key(&js_exception(vec![handler.clone()])),
        calculate_grouping_key(&js_exception(vec![native, eval, handler]))
    );
}

#[test]
fn a_source_mapped_frame_groups_by_its_line_not_its_function_name() {
    let mapped = |function: &str| {
        js_exception(vec![json!({
            "filename": "src/cart.ts", "function": function,
            "context_line": "throw new Error('empty cart')",
            "data": { "sourcemap": "https://example.com/assets/app.js.map" },
            "in_app": true
        })])
    };

    assert_eq!(
        calculate_grouping_key(&mapped("checkout")),
        calculate_grouping_key(&mapped("t"))
    );
}

#[test]
fn anonymous_and_native_filenames_do_not_group() {
    let from = |filename: &str| {
        python_exception(vec![json!({
            "filename": filename, "function": "run", "in_app": true
        })])
    };

    assert_eq!(
        calculate_grouping_key(&from("<anonymous>")),
        calculate_grouping_key(&from("[native code]"))
    );
}

#[test]
fn a_lone_unnamed_javascript_frame_leaves_grouping_to_the_message() {
    let lone = |value: &str| {
        json!({
            "platform": "javascript",
            "exception": { "values": [{
                "type": "Error", "value": value,
                "stacktrace": { "frames": [{ "abs_path": "app.js", "filename": "app.js", "in_app": true }] }
            }]}
        })
    };

    assert_ne!(
        calculate_grouping_key(&lone("quota exceeded")),
        calculate_grouping_key(&lone("network down"))
    );
}

fn one_frame(platform: &str, frame: Value) -> Value {
    json!({
        "platform": platform,
        "exception": { "values": [{
            "type": "Error", "value": "boom",
            "stacktrace": { "frames": [
                { "module": "app.Main", "filename": "Main", "function": "main", "in_app": true },
                frame
            ]}
        }]}
    })
}

fn same_issue(platform: &str, a: Value, b: Value) -> bool {
    calculate_grouping_key(&one_frame(platform, a))
        == calculate_grouping_key(&one_frame(platform, b))
}

#[test]
fn a_php_anonymous_class_groups_by_its_method() {
    let method = |class: &str| json!({ "filename": "Job.php", "function": class, "in_app": true });
    assert!(same_issue(
        "php",
        method("class@anonymous/app/Job.php:12$0::handle"),
        method("class@anonymous/app/Job.php:40$1::handle")
    ));
    assert!(same_issue(
        "php",
        method("[Anonymous function]"),
        json!({ "filename": "Job.php", "in_app": true })
    ));
}

#[test]
fn ruby_blocks_and_erb_templates_drop_their_generated_names() {
    let call = |function: &str| json!({ "filename": "show.html.erb", "function": function, "in_app": true });
    assert!(same_issue(
        "ruby",
        call("block in render"),
        call("block (2 levels) in render")
    ));
    assert!(same_issue(
        "ruby",
        call("_app_views_show_html_erb__1234567_8901234"),
        call("_app_views_show_html_erb__7654321_4321098")
    ));
}

#[test]
fn java_lambdas_and_generated_classes_keep_the_issue() {
    let call = |module: &str, function: &str| json!({ "module": module, "filename": "Orders.java", "function": function, "in_app": true });
    assert!(same_issue(
        "java",
        call("app.Orders", "lambda$process$0"),
        call("app.Orders", "lambda$process$7")
    ));
    for (a, b) in [
        (
            "app.Orders$$EnhancerBySpringCGLIB$$ae46b1bf",
            "app.Orders$$EnhancerBySpringCGLIB$$12cd34ef",
        ),
        (
            "app.Orders$$EnhancerByGuice$$ae46b1bf",
            "app.Orders$$EnhancerByGuice$$0f0f0f0f",
        ),
        (
            "app.Orders$$FastClassByGuice$$caceacd2",
            "app.Orders$$FastClassByGuice$$11111111",
        ),
        (
            "app.User$HibernateProxy$oRWxjAWT",
            "app.User$HibernateProxy$Zk3pQ9aB",
        ),
        (
            "app.Orders_$$_javassist_74",
            "app.Orders_$$_javassist_seam_12",
        ),
        (
            "sun.reflect.GeneratedConstructorAccessor12",
            "sun.reflect.GeneratedConstructorAccessor98",
        ),
        (
            "sun.reflect.GeneratedMethodAccessor12",
            "sun.reflect.GeneratedMethodAccessor98",
        ),
        (
            "jdk.internal.reflect.GeneratedMethodAccessor1",
            "jdk.internal.reflect.GeneratedMethodAccessor2",
        ),
        ("app.handlers$fn__12345", "app.handlers$fn__67890"),
    ] {
        assert!(
            same_issue("java", call(a, "invoke"), call(b, "invoke")),
            "{a}"
        );
    }
    assert!(same_issue(
        "java",
        call("app.Orders$$Lambda$12/0x0000000800c", "run"),
        call("app.Orders$$Lambda$99/0x0000000123a", "run")
    ));
}

#[test]
fn a_javassist_filename_keeps_the_issue() {
    let from = |filename: &str| json!({ "filename": filename, "function": "get", "in_app": true });
    assert!(same_issue(
        "java",
        from("EntriesResource_$$_javassist_seam_74.java"),
        from("EntriesResource_$$_javassist_12.java")
    ));
}

#[test]
fn native_frames_without_a_symbol_do_not_group() {
    let call =
        |function: &str| json!({ "filename": "libapp.so", "function": function, "in_app": true });
    assert!(same_issue("native", call("<unknown>"), call("<redacted>")));
    assert!(!same_issue("native", call("<unknown>"), call("render")));
}

#[test]
fn csharp_frames_group_by_their_raw_function() {
    let call = |function: &str, raw: Option<&str>| {
        let mut frame = json!({ "module": "App.Orders", "function": function, "in_app": true });
        if let Some(raw) = raw {
            frame["raw_function"] = json!(raw);
        }
        frame
    };
    assert!(same_issue(
        "csharp",
        call("Process", Some("Process (int)")),
        call("Renamed", Some("Process (int)"))
    ));
    assert!(!same_issue(
        "csharp",
        call("Process", None),
        call("Renamed", None)
    ));
}

fn handler() -> Value {
    json!({ "frames": [
        { "module": "shop.views", "function": "checkout", "in_app": true }
    ]})
}

#[test]
fn a_message_with_a_stacktrace_groups_by_where_it_was_logged() {
    let logged = |message: &str| json!({ "message": message, "stacktrace": handler() });

    assert_eq!(
        calculate_grouping_key(&logged("order 1 failed: card declined")),
        calculate_grouping_key(&logged("order 2 failed: out of stock"))
    );
}

#[test]
fn the_crashed_thread_groups_an_event_without_an_exception() {
    let crashed = |message: &str, idle_function: &str| {
        json!({
            "message": message,
            "threads": { "values": [
                { "id": 1, "crashed": true, "stacktrace": handler() },
                { "id": 2, "stacktrace": { "frames": [
                    { "module": "worker", "function": idle_function, "in_app": true }
                ]}}
            ]}
        })
    };

    assert_eq!(
        calculate_grouping_key(&crashed("deadlock", "poll")),
        calculate_grouping_key(&crashed("watchdog fired", "sleep"))
    );
}

#[test]
fn threads_with_no_single_crashed_or_current_one_leave_it_to_the_message() {
    let ambiguous = |message: &str| {
        json!({
            "message": message,
            "threads": { "values": [
                { "id": 1, "stacktrace": handler() },
                { "id": 2, "stacktrace": handler() }
            ]}
        })
    };

    assert_ne!(
        calculate_grouping_key(&ambiguous("deadlock")),
        calculate_grouping_key(&ambiguous("watchdog fired"))
    );
}

#[test]
fn a_native_crash_groups_by_the_frames_of_its_synthetic_exception() {
    let crash = |function: &str| {
        json!({
            "platform": "native",
            "exception": { "values": [{
                "type": "EXC_BAD_ACCESS", "value": "KERN_INVALID_ADDRESS at 0x10",
                "mechanism": { "type": "mach", "synthetic": true },
                "stacktrace": { "frames": [
                    { "function": function, "package": "/app/MyApp", "in_app": true }
                ]}
            }]}
        })
    };

    assert_ne!(
        calculate_grouping_key(&crash("render")),
        calculate_grouping_key(&crash("decode"))
    );
}
