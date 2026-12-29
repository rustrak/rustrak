//! What a stack trace contributes to an issue's grouping key.
//!
//! Sentry groups an exception by where it was raised whenever its frames say
//! so, and only falls back to its message when they do not. Written from the
//! behaviour of Sentry's `frame`/`stacktrace` grouping strategies.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

/// Sentry's two views of a stack trace: `App` keeps only the in-app frames,
/// `System` keeps them all. An event groups by the app view when any of its
/// stack traces has in-app frames that contribute, and by the system view
/// otherwise.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Variant {
    App,
    /// Up to 0.41 even an excluded frame could make the next call look recursive.
    AppBefore,
    System,
}

/// Only this transition can change the recursion check without a frame rewrite.
pub(crate) fn has_suppressed_call(stacktrace: &Value) -> bool {
    stacktrace["frames"].as_array().is_some_and(|frames| {
        frames.windows(2).any(|pair| {
            !is_in_app(&pair[0]) && is_in_app(&pair[1]) && is_same_call(&pair[0], &pair[1])
        })
    })
}

/// The values each contributing frame adds, or `None` when the stack trace
/// contributes nothing and the exception's message has to group it instead.
pub(crate) fn stacktrace_values(
    stacktrace: Option<&Value>,
    variant: Variant,
    platform: Option<&str>,
) -> Option<Vec<String>> {
    let frames = stacktrace?.get("frames")?.as_array()?;
    if let [only] = frames.as_slice() {
        // One unnamed frame of a local script is too little to group by.
        let platform = str_field(only, "platform").or(platform);
        if is_javascript(platform)
            && str_field(only, "function").is_none()
            && !is_url(abs_path(only), true)
        {
            return None;
        }
    }
    let mut values = Vec::new();
    let mut previous = None;
    for frame in frames {
        if variant != Variant::System && !is_in_app(frame) {
            // An excluded call still separates two otherwise identical app calls.
            previous = (variant == Variant::AppBefore).then_some(frame);
            continue;
        }
        // A call repeating the one before it is recursion: how deep it went
        // says nothing about the bug.
        let recursive = previous.is_some_and(|p| is_same_call(p, frame));
        previous = Some(frame);
        if recursive {
            continue;
        }
        let platform = str_field(frame, "platform").or(platform);
        values.extend(frame_values(frame, platform));
    }
    (!values.is_empty()).then_some(values)
}

fn is_in_app(frame: &Value) -> bool {
    frame.get("in_app").and_then(Value::as_bool) == Some(true)
}

fn is_same_call(a: &Value, b: &Value) -> bool {
    const FIELDS: [&str; 7] = [
        "abs_path", "package", "module", "filename", "function", "lineno", "colno",
    ];
    // A null field is as absent as a missing one, as it is to Sentry.
    let field = |frame: &'_ Value, name: &str| frame.get(name).filter(|v| !v.is_null()).cloned();
    FIELDS.iter().all(|name| field(a, name) == field(b, name))
}

fn frame_values(frame: &Value, platform: Option<&str>) -> Vec<String> {
    let js = is_javascript(platform);
    let java = platform == Some("java");
    let abs_path = abs_path(frame);
    if js && is_low_quality_javascript_frame(frame, abs_path) {
        return Vec::new();
    }

    let mut values = Vec::new();
    // The module names the code better than the file it was loaded from.
    if let Some(module) = module(frame, abs_path, js, java) {
        values.push(module);
    } else if let Some(filename) = filename(frame, abs_path, java) {
        values.push(filename);
    }
    let line = context_line(frame, platform, abs_path);
    if let Some(function) = function(frame, platform) {
        // A source map's function names are guesses; the line is not.
        let mapped = frame
            .get("data")
            .and_then(|d| d.get("sourcemap"))
            .is_some_and(|m| !m.is_null());
        if !(js && mapped && line.is_some()) {
            values.push(function);
        }
    }
    values.extend(line);
    values
}

pub(crate) fn is_javascript(platform: Option<&str>) -> bool {
    matches!(platform, Some("javascript" | "node"))
}

/// `eval` and the browser's own code say nothing about where the bug is.
fn is_low_quality_javascript_frame(frame: &Value, abs_path: Option<&str>) -> bool {
    let function = str_field(frame, "raw_function").or_else(|| str_field(frame, "function"));
    function.map(last_segment) == Some("eval")
        || matches!(
            abs_path,
            Some("[native code]" | "native code" | "eval code" | "<anonymous>")
        )
}

fn module(frame: &Value, abs_path: Option<&str>, js: bool, java: bool) -> Option<String> {
    let module = str_field(frame, "module")?;
    // A JavaScript "module" that is just the end of its path is a filename.
    if js && module.contains('/') && abs_path.is_some_and(|p| p.ends_with(module)) {
        return None;
    }
    if !java {
        return Some(module.to_string());
    }
    // A lambda's class is numbered by the JVM at run time.
    if module.contains("$$Lambda$") {
        return None;
    }
    for accessor in [
        "sun.reflect.GeneratedMethodAccessor",
        "jdk.internal.reflect.GeneratedMethodAccessor",
    ] {
        if module.starts_with(accessor) {
            return Some(accessor.to_string());
        }
    }
    Some(mark_generated(&JAVA_GENERATED, module))
}

/// The run-time suffixes code generators (Spring, Guice, Hibernate,
/// Javassist, Clojure, reflection) append to a class name, each a different
/// number per build or per process. Each alternative's one group stays.
static JAVA_GENERATED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(sun\.reflect\.Generated(?:Serialization)?ConstructorAccessor)\d+",
        r"|(\$\$\w+?CGLIB\$\$)[0-9a-fA-F]+(?:_\d+)?",
        r"|(\$\$?(?:EnhancerBy|FastClassBy)\w+?\$?\$)[0-9a-fA-F]+(?:_\d+)?",
        r"|(\$\$?HibernateProxy\$?\$)\w+(?:_\d+)?",
        r"|(\$\$_javassist)(?:_seam)?(?:_\d+)?",
        r"|(\$fn__)\d+",
    ))
    .expect("generated class patterns must compile")
});

fn filename(frame: &Value, abs_path: Option<&str>, java: bool) -> Option<String> {
    let filename = basename(str_field(frame, "filename")?).to_lowercase();
    // A URL's file is a build artifact whose name changes with every deploy.
    if is_url(abs_path, false) || filename == "<anonymous>" || filename == "[native code]" {
        return None;
    }
    if java {
        return Some(mark_generated(&JAVASSIST, &filename));
    }
    Some(filename)
}

/// Replaces what each match adds past its kept group with `<auto>`.
fn mark_generated(pattern: &Regex, name: &str) -> String {
    pattern
        .replace_all(name, |captures: &regex::Captures<'_>| {
            let kept = captures.iter().skip(1).flatten().next();
            format!("{}<auto>", kept.map_or("", |m| m.as_str()))
        })
        .into_owned()
}

static JAVASSIST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(\$\$_javassist)(?:_seam)?(?:_\d+)?").expect("javassist pattern must compile")
});

fn function(frame: &Value, platform: Option<&str>) -> Option<String> {
    let function = str_field(frame, "function");
    let raw_function = str_field(frame, "raw_function");
    // C# frames once carried the untrimmed name in `function`; the raw one
    // keeps their issues where they were.
    let name = if platform == Some("csharp") {
        raw_function.or(function)?
    } else {
        function.or(raw_function)?
    };
    match platform {
        Some("javascript" | "node") => {
            // `Object.foo` and `Foo.foo` are one method seen by two browsers.
            let shown = last_segment(raw_function.unwrap_or(name));
            let anonymous = matches!(
                shown,
                "" | "?" | "<anonymous function>" | "<anonymous>" | "Anonymous function"
            ) || shown.ends_with("/<");
            (!anonymous).then(|| last_segment(name).to_string())
        }
        Some("php") if name.starts_with("[Anonymous") || name.starts_with("class@anonymous\0") => {
            None
        }
        // An anonymous class is named after where it was declared.
        Some("php") if name.starts_with("class@anonymous") => {
            Some(name.rsplit("::").next().unwrap_or(name).to_string())
        }
        Some("ruby") if name.starts_with("block ") => Some("block".to_string()),
        Some("ruby") => Some(strip_erb_suffix(name).into_owned()),
        Some("java") if name.starts_with("lambda$") => None,
        Some("objc" | "cocoa" | "swift" | "native" | "c")
            if matches!(name, "<redacted>" | "<unknown>") =>
        {
            None
        }
        _ => Some(name.to_string()),
    }
}

/// Compiled ERB templates end in two generated numbers.
fn strip_erb_suffix(function: &str) -> Cow<'_, str> {
    static ERB: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"__\d{4,}_\d{4,}$").expect("erb pattern must compile"));
    ERB.replace(function, "")
}

fn last_segment(function: &str) -> &str {
    function.rsplit('.').next().unwrap_or(function)
}

/// Whether a path is a URL. `file:` counts only where asked: some checks
/// treat local files as served ones.
fn is_url(path: Option<&str>, files_count: bool) -> bool {
    let Some(path) = path else { return false };
    ["http:", "https:", "applewebdata:", "blob:"]
        .iter()
        .any(|scheme| path.starts_with(scheme))
        || (files_count && path.starts_with("file:"))
}

/// The line that raised, on the platforms whose source Sentry trusts to be
/// the code that ran. Whitespace is folded so reindenting keeps the issue.
fn context_line(frame: &Value, platform: Option<&str>, abs_path: Option<&str>) -> Option<String> {
    const TRUSTED: [&str; 5] = ["javascript", "node", "python", "php", "ruby"];
    if !platform.is_some_and(|p| TRUSTED.contains(&p)) {
        return None;
    }
    let raw = str_field(frame, "context_line")?;
    // Long lines are minified or generated code, not a statement.
    if raw.chars().count() > 120 {
        return None;
    }
    // A served script with no function name is not trusted for its line.
    if is_javascript(platform) && str_field(frame, "function").is_none() && is_url(abs_path, true) {
        return None;
    }
    let line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then_some(line)
}

/// Where the frame's code came from. Relay moves `filename` into a missing
/// `abs_path` before grouping, so a URL sent only as the filename counts too.
fn abs_path(frame: &Value) -> Option<&str> {
    str_field(frame, "abs_path").or_else(|| str_field(frame, "filename"))
}

fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().filter(|s| !s.is_empty())
}

/// The last segment of a path, whichever separator the platform used.
fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}
