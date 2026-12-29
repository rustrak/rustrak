use std::borrow::Cow;

use crate::protocol::clamp;
use crate::services::normalize_message_for_grouping;
use crate::services::sourcemap::FieldsBefore;
use crate::services::stacktrace_grouping::{Variant, has_suppressed_call, stacktrace_values};
use std::collections::{HashMap, HashSet};

use dynfmt::{Argument, Format, FormatArgs, PythonFormat, SimpleCurlyFormat};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Separator used in grouping keys (diamond character)
const GROUPING_SEPARATOR: &str = " ⋄ ";

/// How deep the exception tree may be walked before the chain is left
/// untouched. Sentry's walk is unbounded, but Python's default recursion limit
/// stops it at the same depth and the caller's blanket `except` turns that into
/// the unfiltered chain, so the fallback matches at the same threshold.
const MAX_EXCEPTION_TREE_DEPTH: usize = 1000;

/// Calculates the grouping key for an event
pub fn calculate_grouping_key(event_data: &Value) -> String {
    grouping_key(event_data, Variant::App)
}

fn grouping_key(event_data: &Value, app: Variant) -> String {
    // The transaction is not part of it: Sentry groups the same error raised
    // under two routes as one issue.
    with_fingerprint(
        event_data,
        grouping_components(event_data, app).join(GROUPING_SEPARATOR),
    )
}

/// The 0.41 key, only when source mapping or recursion could have changed it.
pub fn calculate_grouping_key_v4(
    event_data: &mut Value,
    before: &mut FieldsBefore,
) -> Option<String> {
    if before.v4.is_empty()
        && !exception_values(event_data)
            .into_iter()
            .flatten()
            .filter_map(|e| e.get("stacktrace"))
            .chain(grouping_thread_stacktrace(event_data))
            .chain(event_data.get("stacktrace"))
            .any(has_suppressed_call)
    {
        return None;
    }
    Some(key_with_fields(event_data, &mut before.v4))
}

/// The key as Rustrak computed it up to 0.40, when source maps resolved frames
/// differently and the `in_app` of JavaScript frames stayed as sent: with what
/// `rewrite_frames` returned put back.
pub fn calculate_grouping_key_v3(event_data: &mut Value, before: &mut FieldsBefore) -> String {
    key_with_fields(event_data, &mut before.v3)
}

fn key_with_fields(event_data: &mut Value, before: &mut [(String, Value)]) -> String {
    let swap = |event_data: &mut Value, (pointer, value): &mut (String, Value)| {
        if let Some(field) = event_data.pointer_mut(pointer) {
            std::mem::swap(field, value);
        }
    };
    before.iter_mut().for_each(|field| swap(event_data, field));
    let key = grouping_key(event_data, Variant::AppBefore);
    // In reverse, since a field can be inside a frame that was swapped first.
    before
        .iter_mut()
        .rev()
        .for_each(|field| swap(event_data, field));
    key
}

/// The key as Rustrak computed it before stack traces counted (GH #740):
/// each exception's type and message, then the transaction. Kept so an issue
/// opened under it is found by its next event, which then records the
/// current key; see `grouping_v1` for the same idea one release further back.
pub fn calculate_grouping_key_v2(event_data: &Value) -> String {
    let mut components = message_components(event_data);
    components.push(get_transaction(event_data));
    with_fingerprint(event_data, components.join(GROUPING_SEPARATOR))
}

/// The custom fingerprint, with `{{ default }}` standing for `default_key`.
/// An empty fingerprint (sent as `[]` by sentry-ruby, or left empty after
/// Relay drops null/array/object parts) means "no custom fingerprint" and
/// falls back to default grouping, as in Sentry
/// (`event.data.get("fingerprint") or ["{{ default }}"]`).
fn with_fingerprint(event_data: &Value, default_key: String) -> String {
    if let Some(fingerprint) = event_data.get("fingerprint").and_then(|f| f.as_array()) {
        let parts: Vec<String> = fingerprint
            .iter()
            .filter_map(|part| {
                let coerced = coerce_fingerprint_element(part)?;
                Some(if coerced == "{{ default }}" {
                    default_key.clone()
                } else {
                    coerced
                })
            })
            .collect();
        if !parts.is_empty() {
            return parts.join(GROUPING_SEPARATOR);
        }
    }
    default_key
}

/// The components of `calculate_grouping_key_v2`: `"Type: value"` per
/// non-synthetic exception of the chain, else the message.
fn message_components(event_data: &Value) -> Vec<String> {
    if let Some(values) = exception_values(event_data) {
        let (chain, _) = filter_exception_groups(values, type_and_value_of, type_and_value_of);
        let components: Vec<String> = chain
            .iter()
            .filter(|e| !is_synthetic(e))
            .map(|exception| {
                let (exc_type, exc_value) = type_and_value_of(exception);
                let exc_type = if exc_type.is_empty() {
                    "Error"
                } else {
                    exc_type
                };
                let exc_value = normalize_message_for_grouping(exc_value);
                get_title(&clamp(exc_type, 128), &clamp(&exc_value, 1024))
            })
            .collect();
        if !components.is_empty() {
            return components;
        }
    }
    vec![message_component(event_data)]
}

/// The message an event without a contributing exception or stack trace is
/// grouped by.
fn message_component(event_data: &Value) -> String {
    let (calculated_type, calculated_value) =
        raw_type_and_value(event_data, MessagePreference::Grouping);
    let calculated_value = normalize_message_for_grouping(&calculated_value);
    get_title(
        &clamp(&calculated_type, 128),
        &clamp(&calculated_value, 1024),
    )
}

/// One component per exception the chain contributes, mirroring Sentry's
/// `chained_exception` component, which holds every surviving exception rather
/// than a single chosen one. An exception whose frames contribute is grouped
/// by its type and those frames; one without, by its type and message.
fn grouping_components(event_data: &Value, app: Variant) -> Vec<String> {
    if let Some(values) = exception_values(event_data) {
        let platform = event_data.get("platform").and_then(Value::as_str);
        // Siblings sort by type alone and are told apart by what they group by.
        let (chain, _) = filter_exception_groups(
            values,
            |e| type_and_value_of(e).0,
            |e| [app, Variant::System].map(|v| exception_component(e, v, platform)),
        );
        let has_app_frames = chain
            .iter()
            .any(|e| stacktrace_values(e.get("stacktrace"), app, platform).is_some());
        let variant = if has_app_frames { app } else { Variant::System };
        let components: Vec<String> = chain
            .iter()
            .filter_map(|exception| exception_component(exception, variant, platform))
            .collect();
        if !components.is_empty() {
            return components;
        }
    }

    // With no exception, where the event was captured still beats what it
    // says: the one thread that crashed, else the stack trace the SDK added.
    let platform = event_data.get("platform").and_then(Value::as_str);
    for stacktrace in [
        grouping_thread_stacktrace(event_data),
        event_data.get("stacktrace"),
    ] {
        for variant in [app, Variant::System] {
            if let Some(frames) = stacktrace_values(stacktrace, variant, platform) {
                return vec![frames.join(GROUPING_SEPARATOR)];
            }
        }
    }

    vec![message_component(event_data)]
}

fn exception_component(
    exception: &Value,
    variant: Variant,
    platform: Option<&str>,
) -> Option<String> {
    let frames = stacktrace_values(exception.get("stacktrace"), variant, platform);
    // A synthetic exception's type and message are the SDK's wrapper for a
    // crash (a signal, a Mach exception): only its frames say anything.
    if is_synthetic(exception) {
        return frames.map(|frames| frames.join(GROUPING_SEPARATOR));
    }
    let (exc_type, exc_value) = type_and_value_of(exception);
    let exc_type = clamp(
        if exc_type.is_empty() {
            "Error"
        } else {
            exc_type
        },
        128,
    );
    // The frames say where it was raised: they group it, not its message.
    if let Some(frames) = frames {
        return Some([vec![exc_type], frames].concat().join(GROUPING_SEPARATOR));
    }
    let exc_value = normalize_message_for_grouping(exc_value);
    Some(get_title(&exc_type, &clamp(&exc_value, 1024)))
}

/// The stack trace of the thread that groups an event: the only crashed one,
/// else the only current one, else the only one.
fn grouping_thread_stacktrace(event_data: &Value) -> Option<&Value> {
    let threads = event_data.get("threads")?;
    let threads = threads.get("values").unwrap_or(threads).as_array()?;
    let flagged = |flag: &str| -> Vec<&Value> {
        threads
            .iter()
            .filter(|t| t.get(flag).and_then(Value::as_bool) == Some(true))
            .collect()
    };
    let thread = [
        flagged("crashed"),
        flagged("current"),
        threads.iter().collect(),
    ]
    .into_iter()
    .find_map(|candidates| match candidates.as_slice() {
        [only] => Some(*only),
        _ => None,
    })?;
    thread.get("stacktrace")
}

/// Coerces a single fingerprint array element to a string, mirroring Relay's
/// `LenientString` (relay-event-schema/src/protocol/types.rs:722-747).
///
/// Returns `None` for elements Relay drops (null, arrays, objects) so the
/// caller can skip them rather than emit an empty component.
fn coerce_fingerprint_element(part: &Value) -> Option<String> {
    match part {
        Value::String(s) => Some(s.clone()),
        // True/False (capitalized) for legacy python compatibility.
        Value::Bool(true) => Some("True".to_string()),
        Value::Bool(false) => Some("False".to_string()),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(i.to_string())
            } else if let Some(u) = n.as_u64() {
                Some(u.to_string())
            } else {
                // Float: truncate toward zero, like Relay's `num.trunc()`.
                n.as_f64().map(|f| f.trunc().to_string())
            }
        }
        // null, arrays, and objects are dropped.
        _ => None,
    }
}

/// Calculates the SHA256 hash of the grouping key
pub fn hash_grouping_key(grouping_key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(grouping_key.as_bytes());
    hex::encode(hasher.finalize())
}

/// Extracts the type and value used to title the issue.
pub fn get_type_and_value(event_data: &Value) -> (String, String) {
    type_and_value(event_data, MessagePreference::Title)
}

fn type_and_value(event_data: &Value, preference: MessagePreference) -> (String, String) {
    let (calculated_type, calculated_value) = raw_type_and_value(event_data, preference);
    (clamp(&calculated_type, 128), clamp(&calculated_value, 1024))
}

/// The type and value as the event carries them.
///
/// The 128 and 1024 limits belong to an issue's title (Sentry applies them in
/// `eventtypes/error.py`, never in its grouping strategies), so grouping asks
/// for the text untouched and applies them itself once the event-specific
/// values are out: a value cut mid-pattern no longer matches it, and two
/// messages that differ only there would open two issues.
fn raw_type_and_value(event_data: &Value, preference: MessagePreference) -> (String, String) {
    // Try to extract from exception, unless it is synthetic. Relay ignores the
    // type/value of synthetic exceptions (signal/segfault wrappers) for
    // grouping and falls through to the next component
    // (relay-event-schema/src/protocol/mechanism.rs:113).
    if let Some(exception) = get_main_exception(event_data).filter(|e| !is_synthetic(e)) {
        let exc_type = exception
            .get("type")
            .and_then(|t| t.as_str())
            .unwrap_or("Error")
            .to_string();

        let exc_value = exception
            .get("value")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        return (exc_type, exc_value);
    }

    // Try to extract from logentry/message
    if let Some(message) = get_log_message(event_data, preference) {
        return ("Log Message".to_string(), message);
    }

    // Fallback
    ("Unknown".to_string(), String::new())
}

/// Gets the exception that should drive the type and value: the one Sentry
/// would mark as `main_exception_id`, falling back to the last of the chain.
fn get_main_exception(event_data: &Value) -> Option<&Value> {
    let values = exception_values(event_data)?;
    match main_exception_id(values) {
        Some(id) => values
            .iter()
            .find(|e| mechanism_id(e, "exception_id") == Some(id))
            .or_else(|| values.last()),
        None => values.last(),
    }
}

/// The exception Sentry would title the issue by, or `None` to keep the
/// default. Mirrors the two steps of its grouping strategy: collapse
/// exception-group wrappers, then let the framework-specific overrides move the
/// choice off a wrapper that carries no information.
fn main_exception_id(values: &[Value]) -> Option<u64> {
    let (collapsed, from_groups) =
        filter_exception_groups(values, type_and_value_of, type_and_value_of);
    override_main_exception_id(&collapsed).or(from_groups)
}

/// Wrappers that exist only to carry a real error, in the order Sentry tries
/// them (`MAIN_EXCEPTION_ID_FUNCS`); the first match wins.
fn override_main_exception_id(exceptions: &[&Value]) -> Option<u64> {
    react_error_with_cause(exceptions)
        .or_else(|| java_rxjava_framework_exception(exceptions))
        .or_else(|| kotlin_diagnostic_wrapper(exceptions))
}

/// React 19 wraps a recovered render error around the error that caused it.
fn react_error_with_cause(exceptions: &[&Value]) -> Option<u64> {
    const REACT_ERRORS_WITH_CAUSE: [&str; 2] = [
        "There was an error during concurrent rendering but React was able to recover by instead synchronously rendering the entire root.",
        "There was an error while hydrating but React was able to recover by instead client rendering from the nearest Suspense boundary.",
    ];
    let (first, last) = (exceptions.first()?, exceptions.last()?);
    let (ty, value) = type_and_value_of(first);
    if ty == "Error"
        && REACT_ERRORS_WITH_CAUSE.contains(&value)
        && last.get("mechanism")?.get("source")?.as_str() == Some("cause")
    {
        return mechanism_id(last, "exception_id");
    }
    None
}

/// RxJava wraps the real error in a framework exception; the answer is its
/// direct child.
fn java_rxjava_framework_exception(exceptions: &[&Value]) -> Option<u64> {
    const RXJAVA_TYPES: [&str; 3] = [
        "OnErrorNotImplementedException",
        "CompositeException",
        "UndeliverableException",
    ];
    if exceptions.len() < 2 {
        return None;
    }
    let wrapper_id = exceptions.iter().find_map(|e| {
        let is_rxjava = e.get("module").and_then(|m| m.as_str())
            == Some("io.reactivex.rxjava3.exceptions")
            && RXJAVA_TYPES.contains(&type_and_value_of(e).0);
        is_rxjava.then(|| mechanism_id(e, "exception_id"))?
    })?;
    exceptions.iter().find_map(|e| {
        (mechanism_id(e, "parent_id") == Some(wrapper_id))
            .then(|| mechanism_id(e, "exception_id"))?
    })
}

/// Kotlin Coroutines and Compose add diagnostic wrappers with no stacktrace and
/// a placeholder message. Walk past them to the first real parent.
fn kotlin_diagnostic_wrapper(exceptions: &[&Value]) -> Option<u64> {
    const WRAPPERS: [(&str, &str); 2] = [
        (
            "kotlinx.coroutines.internal",
            "DiagnosticCoroutineContextException",
        ),
        (
            "androidx.compose.runtime.tooling",
            "DiagnosticComposeException",
        ),
    ];
    let is_wrapper = |e: &Value| {
        let module = e.get("module").and_then(|m| m.as_str()).unwrap_or("");
        WRAPPERS.contains(&(module, type_and_value_of(e).0))
    };
    if exceptions.len() < 2 || !exceptions.iter().any(|e| is_wrapper(e)) {
        return None;
    }
    let by_id: HashMap<u64, &&Value> = exceptions
        .iter()
        .filter_map(|e| mechanism_id(e, "exception_id").map(|id| (id, e)))
        .collect();

    // Shared by every walk: a parent an earlier walk passed through led to no
    // real error then either, and a cycle stops on its first repeat. Each
    // exception is visited once, so the walks are linear together.
    let mut seen: std::collections::HashSet<u64> = std::collections::HashSet::new();
    for exception in exceptions.iter().filter(|e| is_wrapper(e)) {
        let mut current = *exception;
        while let Some(parent_id) = mechanism_id(current, "parent_id") {
            if !seen.insert(parent_id) {
                break;
            }
            let Some(parent) = by_id.get(&parent_id) else {
                break;
            };
            if !is_wrapper(parent) {
                return Some(parent_id);
            }
            current = parent;
        }
    }
    None
}

pub(crate) fn exception_values(event_data: &Value) -> Option<&Vec<Value>> {
    let exception = event_data.get("exception")?;
    if exception.is_array() {
        exception.as_array()
    } else {
        exception.get("values")?.as_array()
    }
}

fn mechanism_id(exception: &Value, field: &str) -> Option<u64> {
    exception.get("mechanism")?.get(field)?.as_u64()
}

fn is_exception_group(exception: &Value) -> bool {
    exception
        .get("mechanism")
        .and_then(|m| m.get("is_exception_group"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Collapses exception-group wrappers that only add a level to the chain,
/// returning the surviving chain and the exception the title should use when
/// the wrapper turned out to carry nothing. A port of Sentry's
/// `filter_exceptions_for_exception_groups`; any malformed tree returns the
/// chain untouched.
fn filter_exception_groups<'a, S: Ord, D: PartialEq>(
    values: &'a [Value],
    sort_key: impl Fn(&'a Value) -> S,
    identity: impl Fn(&'a Value) -> D,
) -> (Vec<&'a Value>, Option<u64>) {
    let as_is = || (values.iter().collect::<Vec<_>>(), None);
    if values.len() <= 1 {
        return as_is();
    }

    // Reconstruct the tree. A missing, duplicated or self-parenting id means
    // the chain cannot be trusted, so nothing is filtered.
    let mut children: HashMap<u64, Vec<&Value>> = HashMap::new();
    let mut by_id: HashMap<u64, &Value> = HashMap::new();
    for exception in values.iter().rev() {
        let Some(id) = mechanism_id(exception, "exception_id") else {
            return as_is();
        };
        let parent = mechanism_id(exception, "parent_id");
        if parent == Some(id) || by_id.contains_key(&id) {
            return as_is();
        }
        by_id.insert(id, exception);
        if let Some(parent) = parent {
            children.entry(parent).or_default().push(exception);
        }
    }

    let Some(root) = by_id.get(&0) else {
        return as_is();
    };

    let mut top_level = Vec::new();
    if !collect_top_level(root, &children, &mut top_level, &mut HashSet::new(), 0) {
        return as_is();
    }
    if top_level.is_empty() {
        return as_is();
    }
    // Sorted so sibling de-duplication is deterministic.
    top_level.sort_by_key(|e| std::cmp::Reverse(sort_key(e)));

    let mut distinct: Vec<&Value> = Vec::new();
    for exception in top_level {
        if distinct
            .last()
            .is_none_or(|prev| identity(prev) != identity(exception))
        {
            distinct.push(exception);
        }
    }

    if distinct.len() == 1 {
        // The wrapper adds nothing: keep the inner error and its first path.
        let mut path = Vec::new();
        if !collect_first_path(distinct[0], &children, &mut path, &mut HashSet::new(), 0) {
            return as_is();
        }
        let main = mechanism_id(distinct[0], "exception_id");
        return (path, main);
    }

    distinct.push(root);
    (distinct, None)
}

/// An exception's type and message: what the frozen v2 key and the title sort
/// and de-duplicate exception-group siblings by.
fn type_and_value_of(exception: &Value) -> (&str, &str) {
    (
        exception.get("type").and_then(|t| t.as_str()).unwrap_or(""),
        exception
            .get("value")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    )
}

/// Direct descendants of exception groups that are not groups themselves.
///
/// Returns `false` when the walk meets an exception it has already visited or
/// descends past `MAX_EXCEPTION_TREE_DEPTH`. Sentry recurses here unguarded and
/// lets the caller catch the `RecursionError` a cycle or a deep chain raises; a
/// blown Rust stack has no such second chance, so both end the walk and the
/// whole filter falls back to the untouched chain.
fn collect_top_level<'a>(
    exception: &'a Value,
    children: &HashMap<u64, Vec<&'a Value>>,
    out: &mut Vec<&'a Value>,
    visited: &mut HashSet<u64>,
    depth: usize,
) -> bool {
    if !is_exception_group(exception) {
        out.push(exception);
        return true;
    }
    if depth >= MAX_EXCEPTION_TREE_DEPTH {
        return false;
    }
    let Some(id) = mechanism_id(exception, "exception_id") else {
        return true;
    };
    if !visited.insert(id) {
        return false;
    }
    children
        .get(&id)
        .into_iter()
        .flatten()
        .all(|child| collect_top_level(child, children, out, visited, depth + 1))
}

/// Walks from an exception to a leaf, following the first child each time.
/// Returns `false` on a cycle or past `MAX_EXCEPTION_TREE_DEPTH`, for the same
/// reasons `collect_top_level` does.
fn collect_first_path<'a>(
    exception: &'a Value,
    children: &HashMap<u64, Vec<&'a Value>>,
    out: &mut Vec<&'a Value>,
    visited: &mut HashSet<u64>,
    depth: usize,
) -> bool {
    out.push(exception);
    if depth >= MAX_EXCEPTION_TREE_DEPTH {
        return false;
    }
    let Some(id) = mechanism_id(exception, "exception_id") else {
        return true;
    };
    if !visited.insert(id) {
        return false;
    }
    match children.get(&id).and_then(|c| c.first()) {
        Some(first) => collect_first_path(first, children, out, visited, depth + 1),
        None => true,
    }
}

/// Whether an exception is marked synthetic via `mechanism.synthetic`.
fn is_synthetic(exception: &Value) -> bool {
    exception
        .get("mechanism")
        .and_then(|m| m.get("synthetic"))
        .and_then(|s| s.as_bool())
        .unwrap_or(false)
}

/// Grouping takes the template so every rendering lands in one issue; the title
/// takes the rendered text.
#[derive(Clone, Copy)]
enum MessagePreference {
    Grouping,
    Title,
}

/// Renders `message` with `params`, the way an SDK would have rendered
/// `formatted` itself. Returns `None` when the template takes no parameters or
/// the parameters do not fit it, leaving the template as the best text we have.
fn format_message(template: &str, params: &Value) -> Option<String> {
    let args = ParamArgs(params);
    if template.contains('%') {
        PythonFormat
            .format(template, args)
            .ok()
            .map(Cow::into_owned)
    } else if template.contains('{') {
        SimpleCurlyFormat
            .format(template, args)
            .ok()
            .map(Cow::into_owned)
    } else {
        None
    }
}

struct ParamArgs<'a>(&'a Value);

impl FormatArgs for ParamArgs<'_> {
    fn get_index(&self, index: usize) -> Result<Option<Argument<'_>>, ()> {
        match self.0 {
            Value::Array(array) => Ok(array.get(index).map(|v| v as Argument<'_>)),
            _ => Err(()),
        }
    }

    fn get_key(&self, key: &str) -> Result<Option<Argument<'_>>, ()> {
        match self.0 {
            Value::Object(object) => Ok(object.get(key).map(|v| v as Argument<'_>)),
            _ => Err(()),
        }
    }
}

/// A top-level `message` is the legacy spelling of `logentry` and carries the
/// same object shape, so both are read the same way.
fn get_log_message(event_data: &Value, preference: MessagePreference) -> Option<String> {
    let first_line = |msg: &str| msg.lines().next().unwrap_or("").to_string();

    for key in ["logentry", "message"] {
        let Some(entry) = event_data.get(key) else {
            continue;
        };

        if let Some(msg) = entry.as_str() {
            return Some(first_line(msg));
        }

        // Sentry reads these with `or`, where an empty string is falsy and the
        // next option is tried, so an empty field must not shadow a usable one.
        let field = |name: &str| {
            entry
                .get(name)
                .and_then(|m| m.as_str())
                .filter(|m| !m.is_empty())
        };
        let picked = match preference {
            MessagePreference::Grouping => field("message").or_else(|| field("formatted")),
            MessagePreference::Title => {
                if let Some(formatted) = field("formatted") {
                    Some(formatted)
                } else {
                    let rendered = field("message")
                        .zip(entry.get("params"))
                        .and_then(|(template, params)| format_message(template, params));
                    match rendered {
                        Some(rendered) => return Some(first_line(&rendered)),
                        None => field("message"),
                    }
                }
            }
        };

        if let Some(msg) = picked {
            return Some(first_line(msg));
        }
    }

    None
}

/// Gets the transaction from the event
fn get_transaction(event_data: &Value) -> String {
    event_data
        .get("transaction")
        .and_then(|t| t.as_str())
        .map(|s| clamp(s, 200))
        .unwrap_or_else(|| "<no transaction>".to_string())
}

/// Generates the error title
pub fn get_title(calculated_type: &str, calculated_value: &str) -> String {
    if calculated_value.is_empty() {
        calculated_type.to_string()
    } else {
        match calculated_value
            .lines()
            .map(|l| l.trim())
            .find(|l| !l.is_empty())
        {
            Some(first_line) => format!("{}: {}", calculated_type, first_line),
            None => calculated_type.to_string(),
        }
    }
}

/// Extracts denormalized fields from the event
pub fn get_denormalized_fields(event_data: &Value) -> DenormalizedFields {
    let (calculated_type, calculated_value) = get_type_and_value(event_data);

    // Try to get the last frame from the stacktrace
    let (filename, module, function) = get_last_frame_info(event_data);

    let transaction = get_transaction(event_data);
    let culprit = get_culprit(event_data);
    // Limits match Relay's exactly (relay-event-schema/src/protocol/event.rs
    // @97f9c4b): `logger` max_chars = 64, `release` max_chars = 200.
    let logger = event_data
        .get("logger")
        .and_then(|l| l.as_str())
        .map(|s| clamp(s, 64))
        .unwrap_or_default();
    let release = event_data
        .get("release")
        .and_then(|r| r.as_str())
        .map(|s| clamp(s, 200))
        .unwrap_or_default();

    DenormalizedFields {
        calculated_type,
        calculated_value,
        transaction,
        last_frame_filename: filename,
        last_frame_module: module,
        last_frame_function: function,
        culprit,
        logger,
        release,
    }
}

/// Sentry's `MAX_CULPRIT_LENGTH`, also Relay's `max_chars` for the `culprit`
/// and `transaction` an SDK sends.
const MAX_CULPRIT_LENGTH: usize = 200;

/// Derives the issue culprit, a short string naming where the error came
/// from, as Sentry's `get_culprit` does (event_manager.py @2458718b2c): the
/// one the SDK sent, else the transaction, else one made from the stack trace.
fn get_culprit(event_data: &Value) -> String {
    let sent = |key: &str| non_empty_str(event_data, key);
    match sent("culprit").or_else(|| sent("transaction")) {
        Some(sent) => clamp(sent, MAX_CULPRIT_LENGTH),
        None => generate_culprit(event_data),
    }
}

/// Sentry's `generate_culprit` (culprit.py): the last stack trace of the
/// exception chain, or the event's own when it has no exception, and failing
/// that the request URL. A synthetic exception gets none.
fn generate_culprit(event_data: &Value) -> String {
    let platform = non_empty_str(event_data, "platform");
    let exceptions: Vec<&Value> = exception_values(event_data)
        .map(|values| values.iter().filter(|e| !e.is_null()).collect())
        .unwrap_or_default();
    let stacktrace = match exceptions.last() {
        Some(last) if is_synthetic(last) => return String::new(),
        Some(_) => exceptions
            .iter()
            .rev()
            .find_map(|e| stacktrace_with_frames(e)),
        None => stacktrace_with_frames(event_data),
    };

    let culprit = stacktrace
        .and_then(|stacktrace| stacktrace_culprit(stacktrace, platform))
        .filter(|culprit| !culprit.is_empty())
        .or_else(|| {
            let url = non_empty_str(event_data.get("request")?, "url")?;
            Some(url.to_string())
        })
        .unwrap_or_default();

    // Sentry's `truncatechars`: the cut is marked.
    if culprit.chars().count() > MAX_CULPRIT_LENGTH {
        format!("{}...", clamp(&culprit, MAX_CULPRIT_LENGTH - 3))
    } else {
        culprit
    }
}

/// The `stacktrace` of an exception or an event, if it has any frame.
fn stacktrace_with_frames(holder: &Value) -> Option<&Value> {
    let stacktrace = holder.get("stacktrace")?;
    let frames = stacktrace.get("frames")?.as_array()?;
    (!frames.is_empty()).then_some(stacktrace)
}

/// Sentry's `get_stacktrace_culprit`: from the innermost frame out, the first
/// in-app frame that names something, else the innermost frame that is not
/// in-app.
fn stacktrace_culprit(stacktrace: &Value, platform: Option<&str>) -> Option<String> {
    let mut default = None;
    for frame in stacktrace.get("frames")?.as_array()?.iter().rev() {
        if !frame.as_object().is_some_and(|f| !f.is_empty()) {
            continue;
        }
        if frame.get("in_app").and_then(Value::as_bool) == Some(true) {
            let culprit = frame_culprit(frame, platform);
            if !culprit.is_empty() {
                return Some(culprit);
            }
        } else if default.is_none() {
            default = Some(frame_culprit(frame, platform));
        }
    }
    default
}

/// Sentry's `get_frame_culprit`. The frame's own platform wins over the
/// event's: a stack trace can cross languages.
fn frame_culprit(frame: &Value, platform: Option<&str>) -> String {
    let platform = non_empty_str(frame, "platform").or(platform);
    let function = non_empty_str(frame, "function").unwrap_or("?");
    if matches!(platform, Some("objc" | "cocoa" | "native")) {
        return function.to_string();
    }
    let Some(location) =
        non_empty_str(frame, "module").or_else(|| non_empty_str(frame, "filename"))
    else {
        return String::new();
    };
    if matches!(platform, Some("javascript" | "node")) {
        format!("{function}({location})")
    } else {
        format!("{location} in {function}")
    }
}

/// A string field, read as Python's `value.get(key) or ...` reads it: an
/// empty one counts as missing.
fn non_empty_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().filter(|s| !s.is_empty())
}

/// Denormalized fields extracted from event data
#[derive(Debug, Clone)]
pub struct DenormalizedFields {
    pub calculated_type: String,
    pub calculated_value: String,
    pub transaction: String,
    pub last_frame_filename: String,
    pub last_frame_module: String,
    pub last_frame_function: String,
    pub culprit: String,
    pub logger: String,
    pub release: String,
}

/// Extracts information from the last stacktrace frame
fn get_last_frame_info(event_data: &Value) -> (String, String, String) {
    let exception = match get_main_exception(event_data) {
        Some(e) => e,
        None => return (String::new(), String::new(), String::new()),
    };

    let frames = exception
        .get("stacktrace")
        .and_then(|st| st.get("frames"))
        .and_then(|f| f.as_array());

    let frames = match frames {
        Some(f) if !f.is_empty() => f,
        _ => return (String::new(), String::new(), String::new()),
    };

    // Find the last "in_app" frame or the last frame
    let frame = frames
        .iter()
        .rev()
        .find(|f| f.get("in_app").and_then(|v| v.as_bool()).unwrap_or(false))
        .or_else(|| frames.last());

    match frame {
        Some(f) => {
            let filename = f
                .get("filename")
                .and_then(|v| v.as_str())
                .map(|s| clamp(s, 255))
                .unwrap_or_default();

            let module = f
                .get("module")
                .and_then(|v| v.as_str())
                .map(|s| clamp(s, 255))
                .unwrap_or_default();

            let function = f
                .get("function")
                .and_then(|v| v.as_str())
                .map(|s| clamp(s, 255))
                .unwrap_or_default();

            (filename, module, function)
        }
        None => (String::new(), String::new(), String::new()),
    }
}
