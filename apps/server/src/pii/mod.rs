//! Data scrubbing: what Sentry calls the "Data Scrubber", taken out of a
//! payload before anything stores it.

mod binary;
mod config;
mod conventions;
mod conventions_table;
mod graphql;
mod minidump;
mod pairs;
mod redact;
mod rules;
mod schema;
mod selector;
mod suggest;
mod walk;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use serde_json::Value;

use schema::{Pii, Shape, Types};
use selector::{Item as Step, Selector, parse_path};
use walk::Application;

pub use suggest::{SelectorSuggestion, suggestions as selector_suggestions};

/// A project's data scrubbing settings (Sentry's `datascrubbingSettings`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DataScrubbing {
    /// `dataScrubber`: the rules below run at all.
    pub scrub_data: bool,
    /// `dataScrubberDefaults`: the built-in rules run too.
    pub scrub_defaults: bool,
    /// `scrubIPAddresses`.
    pub scrub_ip_addresses: bool,
    /// `sensitiveFields`: keys whose values are always filtered.
    pub sensitive_fields: Vec<String>,
    /// `safeFields`: keys never filtered.
    pub safe_fields: Vec<String>,
    /// The instance's Advanced Data Scrubbing rules, as JSON (an
    /// organization's `relayPiiConfig` in Sentry).
    pub instance_pii_config: Option<String>,
    /// `relayPiiConfig`: the project's Advanced Data Scrubbing rules, as JSON.
    pub pii_config: Option<String>,
}

/// A new project's settings, as in Sentry: scrubbing with the defaults.
impl Default for DataScrubbing {
    fn default() -> Self {
        Self {
            scrub_data: true,
            scrub_defaults: true,
            scrub_ip_addresses: false,
            sensitive_fields: Vec::new(),
            safe_fields: Vec::new(),
            instance_pii_config: None,
            pii_config: None,
        }
    }
}

/// Why `config`, a `relayPiiConfig`, is not one Relay would run.
pub fn validate_pii_config(config: &str) -> Result<(), String> {
    config::validate(config)
}

/// Why `selector` is not a selector, as a safe field must be.
pub fn validate_selector(selector: &str) -> Result<(), String> {
    selector::parse_selector(selector).map(|_| ())
}

/// The kind of payload, which says where its personal data can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    /// An event, a transaction or a feedback.
    Event,
    /// A span sent alone (`span`).
    Span,
    /// A `log` container: `{"items": [...]}`.
    Logs,
    /// A `span` container of the v2 protocol.
    Spans,
    /// A `trace_metric` container.
    TraceMetrics,
    /// A `replay_event`.
    Replay,
}

/// What the legacy rules never touch, whatever the settings.
const NEVER_SCRUBBED: [&str; 4] = [
    "debug_meta.**",
    "$logentry.formatted",
    "$error.value",
    "$request.headers.user-agent",
];

/// Any value but those [`NEVER_SCRUBBED`] and the safe fields. A safe field
/// that is not a selector is taken as a key, as Relay does.
fn generic_selector(safe_fields: &[String]) -> Selector {
    let any_value = Selector::Path(vec![Step::Type(
        Types::STRING
            .with(Types::NUMBER)
            .with(Types::ARRAY)
            .with(Types::OBJECT),
    )]);
    let never = NEVER_SCRUBBED
        .iter()
        .map(|selector| path(selector))
        .collect();
    let mut all = vec![any_value, Selector::Not(Box::new(Selector::Or(never)))];
    for field in safe_fields
        .iter()
        .map(|f| f.trim())
        .filter(|f| !f.is_empty())
    {
        let safe =
            parse_path(field).unwrap_or_else(|| Selector::Path(vec![Step::Key(field.to_string())]));
        all.push(Selector::Not(Box::new(safe)));
    }
    Selector::And(all)
}

/// The fields too important to the product for the defaults to destroy:
/// they only get [`rules::replace_only`].
const REPLACE_ONLY: [&str; 40] = [
    "$logentry.formatted",
    "$log.body",
    "$span.data.'gen_ai.input.messages'",
    "attributes.'gen_ai.input.messages'",
    "$span.data.'gen_ai.prompt'",
    "attributes.'gen_ai.prompt'",
    "$span.data.'gen_ai.system_instructions'",
    "attributes.'gen_ai.system_instructions'",
    "$span.data.'ai.preamble'",
    "attributes.'ai.preamble'",
    "$span.data.'gen_ai.system.message'",
    "attributes.'gen_ai.system.message'",
    "$span.data.'gen_ai.request.messages'",
    "attributes.'gen_ai.request.messages'",
    "$span.data.'gen_ai.tool.call.arguments'",
    "attributes.'gen_ai.tool.call.arguments'",
    "$span.data.'gen_ai.tool.input'",
    "attributes.'gen_ai.tool.input'",
    "$span.data.'gen_ai.tool.call.result'",
    "attributes.'gen_ai.tool.call.result'",
    "$span.data.'gen_ai.tool.output'",
    "attributes.'gen_ai.tool.output'",
    "$span.data.'gen_ai.output.messages'",
    "attributes.'gen_ai.output.messages'",
    "$span.data.'gen_ai.response.tool_calls'",
    "attributes.'gen_ai.response.tool_calls'",
    "$span.data.'gen_ai.response.text'",
    "attributes.'gen_ai.response.text'",
    "$span.data.'gen_ai.response.object'",
    "attributes.'gen_ai.response.object'",
    "$span.data.'gen_ai.tool.definitions'",
    "attributes.'gen_ai.tool.definitions'",
    "$span.data.'gen_ai.request.available_tools'",
    "attributes.'gen_ai.request.available_tools'",
    "$span.data.'gen_ai.tool.name'",
    "attributes.'gen_ai.tool.name'",
    "$span.data.'mcp.prompt.result'",
    "attributes.'mcp.prompt.result'",
    "$span.data.'mcp.tool.result.content'",
    "attributes.'mcp.tool.result.content'",
];

/// Where the client's address is, as Relay's `KNOWN_IP_FIELDS` say.
const KNOWN_IP_FIELDS: [&str; 5] = [
    "$request.env.REMOTE_ADDR",
    "$user.ip_address",
    "$sdk.client_ip",
    "attributes.'client.address'",
    "attributes.'user.ip_address'",
];

fn path(selector: &str) -> Selector {
    parse_path(selector).expect("a valid selector")
}

/// Session cookies, wherever they are, and the headers that carry cookies
/// as span data or attributes.
fn cookie_applications() -> [Application; 2] {
    let mut sensitive = Vec::new();
    for name in rules::SENSITIVE_COOKIES {
        let quoted = |key: String| format!("'{}'", key.replace('\'', "''"));
        sensitive.push(Selector::Path(vec![
            Step::Wildcard,
            Step::Key("cookies".into()),
            Step::Key(name.into()),
        ]));
        for header in [
            "http.request.header.cookie",
            "http.response.header.set-cookie",
        ] {
            sensitive.push(path(&format!("*.{}", quoted(format!("{header}.{name}")))));
        }
    }
    let bulk = [
        "*.'http.request.header.cookie'.*",
        "*.'http.request.header.cookie'",
        "*.'http.response.header.set-cookie'.*",
        "*.'http.response.header.set-cookie'",
    ];
    [
        Application::new(Selector::any(sensitive), vec![rules::anything_filter()]),
        Application::new(
            Selector::Or(bulk.iter().map(|s| path(s)).collect()),
            vec![rules::cookies_filter()],
        ),
    ]
}

/// [`DataScrubbing`], ready to apply.
pub struct Scrubber {
    apps: Vec<Application>,
    /// How many of `apps`, the first, are Advanced Data Scrubbing's: all
    /// that scrubs an attachment.
    custom: usize,
    /// A rule names a file (`$attachments.'<filename>'`), which Relay asks
    /// of any before it reads plain attachments.
    names_a_file: bool,
    /// The custom rules' regexes for bytes, once an attachment needs them.
    binary: std::sync::OnceLock<binary::Compiled>,
    /// `dataScrubber`, which also filters GraphQL variables.
    graphql: bool,
}

/// Scrubbers already built, by their settings: building one parses a
/// hundred selectors, too slow to do for every envelope.
static BUILT: LazyLock<Mutex<HashMap<DataScrubbing, Option<Arc<Scrubber>>>>> =
    LazyLock::new(Default::default);

/// More distinct settings than any instance has projects: past it the
/// cache starts over rather than grow.
const MAX_BUILT: usize = 1024;

impl Scrubber {
    /// [`Scrubber::new`], built once for the same settings.
    pub fn cached(settings: &DataScrubbing) -> Option<Arc<Scrubber>> {
        let mut built = BUILT.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(scrubber) = built.get(settings) {
            return scrubber.clone();
        }
        if built.len() >= MAX_BUILT {
            built.clear();
        }
        let scrubber = Scrubber::new(settings).map(Arc::new);
        built.insert(settings.clone(), scrubber.clone());
        scrubber
    }

    /// `None` when the settings scrub nothing.
    pub fn new(settings: &DataScrubbing) -> Option<Self> {
        let mut generic = Vec::new();
        if settings.scrub_data && settings.scrub_defaults {
            generic.extend(rules::defaults());
        }
        if settings.scrub_ip_addresses {
            generic.push(rules::ip_replace());
        }
        if settings.scrub_data {
            generic.extend(rules::sensitive_fields(&settings.sensitive_fields));
        }
        let custom = config::applications(
            settings.instance_pii_config.as_deref(),
            settings.pii_config.as_deref(),
        );
        if custom.is_empty() && generic.is_empty() && !settings.scrub_data {
            return None;
        }
        generic.sort_by(|a, b| a.id.cmp(&b.id));
        let names_a_file = custom.iter().any(|app| {
            matches!(&app.selector, Selector::Path(items)
                if matches!(&items[..], [Step::Type(t), Step::Key(_), ..] if *t == Types::ATTACHMENTS))
        });
        // Relay runs `relayPiiConfig` first, then the data scrubber's.
        let custom_count = custom.len();
        let mut apps = custom;
        if !generic.is_empty() {
            apps.push(Application::new(
                generic_selector(&settings.safe_fields),
                generic,
            ));
        }
        if settings.scrub_ip_addresses {
            // Relay's `KNOWN_IP_FIELDS`, taken out whatever they hold, after
            // `@ip:replace` has run on them.
            apps.push(Application::new(
                Selector::any(KNOWN_IP_FIELDS.iter().map(|s| path(s)).collect()),
                vec![rules::anything_rule(
                    "@anything:remove",
                    rules::Redaction::Remove,
                )],
            ));
        }
        if settings.scrub_data && settings.scrub_defaults {
            apps.push(Application::new(
                Selector::any(REPLACE_ONLY.iter().map(|s| path(s)).collect()),
                rules::replace_only(),
            ));
            apps.extend(cookie_applications());
        }
        Some(Self {
            apps,
            custom: custom_count,
            names_a_file,
            binary: std::sync::OnceLock::new(),
            graphql: settings.scrub_data,
        })
    }

    /// Scrubs `payload` in place; says whether anything changed.
    pub fn scrub(&self, item: Item, payload: &mut Value) -> bool {
        match item {
            Item::Event => {
                let graphql = self.graphql && graphql::scrub(payload);
                let Some(meta) =
                    walk::children(&self.apps, payload, Shape::Event, Pii::False, None)
                else {
                    return graphql;
                };
                annotate(payload, meta);
                true
            }
            Item::Replay => {
                walk::children(&self.apps, payload, Shape::Replay, Pii::False, None).is_some()
            }
            Item::Span => walk::item(&self.apps, payload, Shape::Span).is_some(),
            Item::Logs => self.items(payload, Shape::Log),
            Item::Spans => self.items(payload, Shape::SpanV2),
            Item::TraceMetrics => self.items(payload, Shape::TraceMetric),
        }
    }

    /// `rrweb`, a replay's recording (a JSON array of events), scrubbed as
    /// Relay scrubs one: only the SDK's own events (`type` 5), and in them
    /// only `data.payload.description` and `data.payload.data`, where the
    /// URLs and the bodies of requests are. The page itself is the SDK's to
    /// mask. `None` when nothing changed; an error when it is not a
    /// recording: an event that is not an object with a `type`.
    pub fn recording(&self, rrweb: &[u8]) -> Result<Option<Vec<u8>>, String> {
        let text = std::str::from_utf8(rrweb).map_err(|e| e.to_string())?;
        let mut de = serde_json::Deserializer::from_str(text);
        // One event at a time, keeping only the ones that changed: where
        // they are in `text`, and their new text.
        let changed = serde::Deserializer::deserialize_seq(
            &mut de,
            Events {
                apps: &self.apps,
                start: text.as_ptr() as usize,
            },
        )
        .and_then(|changed| de.end().map(|()| changed))
        .map_err(|e| e.to_string())?;
        if changed.is_empty() {
            return Ok(None);
        }
        let mut out = Vec::with_capacity(rrweb.len());
        let mut at = 0;
        for (range, event) in changed {
            out.extend_from_slice(&rrweb[at..range.start]);
            out.extend_from_slice(event.as_bytes());
            at = range.end;
        }
        out.extend_from_slice(&rrweb[at..]);
        Ok(Some(out))
    }

    /// Scrubs `data`, the attachment `filename` of `attachment_type`, as
    /// Relay does: only with Advanced Data Scrubbing rules. A view
    /// hierarchy is JSON, scrubbed as such, and kept as it was when it is
    /// not; a minidump is scrubbed by its parts; any other file is bytes,
    /// read only when a rule names a file.
    /// Says whether anything changed.
    pub fn attachment(
        &self,
        filename: &str,
        attachment_type: Option<&str>,
        data: &mut Vec<u8>,
    ) -> bool {
        let apps = &self.apps[..self.custom];
        if apps.is_empty() {
            return false;
        }
        match attachment_type {
            Some("event.view_hierarchy") => {
                let Ok(mut json) = serde_json::from_slice::<Value>(data) else {
                    return false;
                };
                if !walk::strings(apps, &mut json, None, &|_| Pii::True) {
                    return false;
                }
                *data = json.to_string().into_bytes();
                true
            }
            Some("event.minidump") => {
                let compiled = self.binary.get_or_init(|| binary::Compiled::new(apps));
                let root = selector::Path::new(None, Some(""), None, Types::ATTACHMENTS);
                let dump = selector::Path::new(Some(&root), Some(filename), None, Types::MINIDUMP);
                // One that cannot be read is scrubbed as any other file.
                minidump::scrub(apps, compiled, &dump, data)
                    .unwrap_or_else(|halted| self.file(filename, data) | halted.changed)
            }
            _ if self.names_a_file => self.file(filename, data),
            _ => false,
        }
    }

    /// Whether any rule can change an attachment of `attachment_type`:
    /// Advanced Data Scrubbing has some, and a plain file is only read once
    /// a rule names one.
    pub fn scrubs_attachment(&self, attachment_type: Option<&str>) -> bool {
        self.custom > 0
            && (self.names_a_file
                || matches!(
                    attachment_type,
                    Some("event.minidump" | "event.view_hierarchy")
                ))
    }

    /// Scrubs `data`, the attachment `filename`, as bytes.
    fn file(&self, filename: &str, data: &mut [u8]) -> bool {
        let apps = &self.apps[..self.custom];
        let compiled = self.binary.get_or_init(|| binary::Compiled::new(apps));
        let root = selector::Path::new(None, Some(""), None, Types::ATTACHMENTS);
        let file = selector::Path::new(Some(&root), Some(filename), None, Types::BINARY);
        binary::scrub(
            apps,
            compiled,
            &file,
            Pii::True,
            data,
            binary::Encodings::All,
        )
    }

    /// The items of a `{"items": [...]}` container.
    fn items(&self, payload: &mut Value, shape: Shape) -> bool {
        let Some(items) = payload.get_mut("items").and_then(Value::as_array_mut) else {
            return false;
        };
        let mut changed = false;
        for item in items {
            changed |= walk::item(&self.apps, item, shape).is_some();
        }
        changed
    }
}

/// Reads a recording's events, scrubbing the SDK's own (`type` 5).
struct Events<'a> {
    apps: &'a [Application],
    /// Where the recording's text starts in memory.
    start: usize,
}

impl<'de> serde::de::Visitor<'de> for Events<'_> {
    type Value = Vec<(std::ops::Range<usize>, String)>;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a list of rrweb events")
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        #[derive(serde::Deserialize)]
        struct Kind {
            r#type: u8,
        }
        use serde::de::Error;
        let mut changed = Vec::new();
        while let Some(event) = seq.next_element::<&'de serde_json::value::RawValue>()? {
            let raw = event.get();
            let kind: Kind = serde_json::from_str(raw).map_err(A::Error::custom)?;
            if kind.r#type != 5 {
                continue;
            }
            let mut json: Value = serde_json::from_str(raw).map_err(A::Error::custom)?;
            if walk::strings(self.apps, &mut json, None, &recorded_pii) {
                let at = raw.as_ptr() as usize - self.start;
                changed.push((at..at + raw.len(), json.to_string()));
            }
        }
        Ok(changed)
    }
}

/// The paths of a recording's event the rules may touch, as Relay marks
/// them: what is under `data.payload.description` or `data.payload.data`.
fn recorded_pii(path: &selector::Path) -> Pii {
    let mut keys: Vec<&str> = path.steps().filter_map(|step| step.key).collect();
    keys.reverse();
    match keys[..] {
        ["data", "payload", "description" | "data", ..] => Pii::True,
        _ => Pii::False,
    }
}

/// Adds `meta`, what scrubbing `event` recorded, to its `_meta`.
fn annotate(event: &mut Value, meta: serde_json::Map<String, Value>) {
    /// `node`: `into` is a value's own annotation (the `""` key), where
    /// `rem` and `len` are Relay's; anywhere else they are fields.
    fn merge(
        into: &mut serde_json::Map<String, Value>,
        from: serde_json::Map<String, Value>,
        node: bool,
    ) {
        for (key, value) in from {
            match (into.get_mut(&key), value) {
                // As Relay adds to a value's `Meta`: the SDK's remarks
                // first, then ours, and the first length recorded.
                (Some(Value::Array(into)), Value::Array(from)) if node && key == "rem" => {
                    into.extend(from)
                }
                (Some(_), _) if node && key == "len" => {}
                (Some(Value::Object(into)), Value::Object(from)) => {
                    let node = key.is_empty();
                    merge(into, from, node)
                }
                (_, value) => {
                    into.insert(key, value);
                }
            }
        }
    }
    let Value::Object(event) = event else {
        return;
    };
    match event.get_mut("_meta") {
        Some(Value::Object(existing)) => merge(existing, meta, false),
        _ => {
            event.insert("_meta".into(), Value::Object(meta));
        }
    }
}
