//! Where personal data can be: the part of Relay's event schema that says,
//! for each field, whether the default rules may touch it (`pii`) and what
//! type a selector can name it by (`$user`, `$frame`, ...).
//!
//! Payloads are kept as JSON, so the schema is walked alongside them: a
//! [`Shape`] says what a value is, [`Shape::field`] what each key of it is.

use serde_json::Value;

/// Whether rules may touch a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pii {
    /// Any rule: the default rules and selectors as broad as `$string`.
    True,
    /// Only a selector that names it.
    Maybe,
    /// None.
    False,
}

/// The types a value has, for `$type` in a selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Types(u32);

impl Types {
    pub const STRING: Self = Self(1);
    pub const NUMBER: Self = Self(1 << 1);
    pub const BOOLEAN: Self = Self(1 << 2);
    pub const ARRAY: Self = Self(1 << 3);
    pub const OBJECT: Self = Self(1 << 4);
    pub const BINARY: Self = Self(1 << 5);
    pub const DATETIME: Self = Self(1 << 6);
    // Schema types from here on.
    pub const EVENT: Self = Self(1 << 7);
    pub const ATTACHMENTS: Self = Self(1 << 8);
    pub const REPLAY: Self = Self(1 << 9);
    pub const EXCEPTION: Self = Self(1 << 10);
    pub const STACKTRACE: Self = Self(1 << 11);
    pub const FRAME: Self = Self(1 << 12);
    pub const REQUEST: Self = Self(1 << 13);
    pub const USER: Self = Self(1 << 14);
    pub const LOGENTRY: Self = Self(1 << 15);
    pub const MESSAGE: Self = Self(1 << 16);
    pub const THREAD: Self = Self(1 << 17);
    pub const BREADCRUMB: Self = Self(1 << 18);
    pub const LOG: Self = Self(1 << 19);
    pub const TRACE_METRIC: Self = Self(1 << 20);
    pub const SPAN: Self = Self(1 << 21);
    pub const SDK: Self = Self(1 << 22);
    pub const MINIDUMP: Self = Self(1 << 23);
    pub const HEAP_MEMORY: Self = Self(1 << 24);
    pub const STACK_MEMORY: Self = Self(1 << 25);

    const BASIC: u32 = (1 << 7) - 1;

    /// The type a selector names `$name`.
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "string" => Self::STRING,
            "binary" => Self::BINARY,
            "number" => Self::NUMBER,
            "boolean" | "bool" => Self::BOOLEAN,
            "datetime" => Self::DATETIME,
            "array" | "list" => Self::ARRAY,
            "object" => Self::OBJECT,
            "event" => Self::EVENT,
            "attachments" => Self::ATTACHMENTS,
            "replay" => Self::REPLAY,
            "error" | "exception" => Self::EXCEPTION,
            "stack" | "stacktrace" => Self::STACKTRACE,
            "frame" => Self::FRAME,
            "http" | "request" => Self::REQUEST,
            "user" => Self::USER,
            "logentry" => Self::LOGENTRY,
            "message" => Self::MESSAGE,
            "thread" => Self::THREAD,
            "breadcrumb" => Self::BREADCRUMB,
            "log" => Self::LOG,
            "trace_metric" => Self::TRACE_METRIC,
            "span" => Self::SPAN,
            "sdk" => Self::SDK,
            "minidump" => Self::MINIDUMP,
            "heap_memory" => Self::HEAP_MEMORY,
            "stack_memory" => Self::STACK_MEMORY,
            _ => return None,
        })
    }

    /// The name a selector gives this type, one type alone, as Relay
    /// writes it.
    pub fn name(self) -> &'static str {
        const NAMES: [&str; 26] = [
            "string",
            "number",
            "boolean",
            "array",
            "object",
            "binary",
            "datetime",
            "event",
            "attachments",
            "replay",
            "error",
            "stack",
            "frame",
            "http",
            "user",
            "logentry",
            "message",
            "thread",
            "breadcrumb",
            "log",
            "trace_metric",
            "span",
            "sdk",
            "minidump",
            "heap_memory",
            "stack_memory",
        ];
        NAMES[self.0.trailing_zeros() as usize]
    }

    /// Each type, alone, in the order Relay declares them.
    pub fn each(self) -> impl Iterator<Item = Self> {
        (0..26)
            .map(|bit| Self(1 << bit))
            .filter(move |ty| self.intersects(*ty))
    }

    pub fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// A type of the schema rather than of JSON, which a selector may name
    /// first to reach a field that is only maybe personal.
    pub fn is_schema_type(self) -> bool {
        self.0 & !Self::BASIC != 0
    }

    /// The JSON type of `value`.
    pub fn of(value: &Value) -> Self {
        match value {
            Value::String(_) => Self::STRING,
            Value::Number(_) => Self::NUMBER,
            Value::Bool(_) => Self::BOOLEAN,
            Value::Array(_) => Self::ARRAY,
            Value::Object(_) => Self::OBJECT,
            Value::Null => Self::default(),
        }
    }
}

/// What a value is in the schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    /// A value of no fixed shape: its children are as personal as it is.
    Free,
    /// A path whose last part names a file, which is never scrubbed
    /// (Relay's `NativeImagePath`).
    ImagePath,
    Event,
    User,
    Geo,
    Request,
    /// `request.data`: text that may be JSON or a form.
    Body,
    /// `request.query_string`: text, pairs or an object.
    Query,
    /// `request.cookies`: text, pairs or an object.
    Cookies,
    Headers,
    /// A `Cookie` header, which Relay scrubs as `request.cookies`.
    CookieHeader,
    LogEntry,
    /// `exception`, `breadcrumbs`, `threads`: a list, or `{"values": [...]}`.
    Values(Of),
    /// A list of one shape.
    List(Of),
    Exception,
    Mechanism,
    Stacktrace,
    Frame,
    Thread,
    Breadcrumb,
    Template,
    Sdk,
    Contexts,
    /// A context Relay knows, by its type.
    Context(&'static str),
    /// `debug_meta`.
    DebugMeta,
    /// A native debug image (Mach-O, ELF, PE, Wasm…).
    NativeImage,
    /// A source map's debug image.
    SourceMapImage,
    Span,
    SentryTags,
    /// A span's `data`: each key as `sentry-conventions` says.
    SpanData,
    Replay,
    Log,
    /// A span of the v2 protocol.
    SpanV2,
    TraceMetric,
    /// Attributes, `{"key": {"type": ..., "value": ...}}`: each value is
    /// scrubbed as if it were the key's, as personal as the conventions say.
    Attributes,
}

/// The shape of a list's elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Of {
    Exception,
    Frame,
    Thread,
    Breadcrumb,
    Span,
    DebugImage,
}

impl Of {
    fn shape(self) -> Shape {
        match self {
            Of::Exception => Shape::Exception,
            Of::Frame => Shape::Frame,
            Of::Thread => Shape::Thread,
            Of::Breadcrumb => Shape::Breadcrumb,
            Of::Span => Shape::Span,
            Of::DebugImage => Shape::Free,
        }
    }
}

/// A field of a [`Shape`]: what it is, and how personal. `None` inherits
/// the parent's.
pub(super) struct Field {
    pub shape: Shape,
    pub pii: Option<Pii>,
}

const fn field(shape: Shape, pii: Pii) -> Field {
    Field {
        shape,
        pii: Some(pii),
    }
}

const FREE: Field = Field {
    shape: Shape::Free,
    pii: None,
};

/// A field of no fixed shape, this personal.
const fn free(pii: Pii) -> Field {
    field(Shape::Free, pii)
}

/// A field that is a struct of its own: the field is not personal, its
/// fields say for themselves.
const fn part(shape: Shape) -> Field {
    field(shape, Pii::False)
}

/// The contexts Relay has a type for.
const KNOWN_CONTEXTS: [&str; 25] = [
    "app",
    "attachments",
    "browser",
    "chromium_stability_report",
    "cloud_resource",
    "culture",
    "device",
    "feedback",
    "flags",
    "gpu",
    "memory_info",
    "monitor",
    "os",
    "ota_updates",
    "otel",
    "performance_score",
    "profile",
    "replay",
    "reprocessing",
    "response",
    "runtime",
    "spring",
    "threadpool_info",
    "trace",
    "unity",
];

impl Shape {
    /// The schema types of a value of this shape; JSON's own for the
    /// shapes that are not a struct.
    pub fn types(self, value: &Value) -> Types {
        match self {
            Shape::Event => Types::EVENT,
            Shape::User => Types::USER,
            Shape::Request => Types::REQUEST,
            Shape::LogEntry => Types::LOGENTRY,
            Shape::Exception => Types::EXCEPTION,
            Shape::Stacktrace => Types::STACKTRACE,
            Shape::Frame => Types::FRAME,
            Shape::Thread => Types::THREAD,
            Shape::Breadcrumb => Types::BREADCRUMB,
            Shape::Sdk => Types::SDK,
            Shape::Span | Shape::SpanV2 => Types::SPAN,
            Shape::Replay => Types::REPLAY,
            Shape::Log => Types::LOG,
            Shape::TraceMetric => Types::TRACE_METRIC,
            Shape::Geo
            | Shape::Mechanism
            | Shape::Template
            | Shape::Contexts
            | Shape::Context(_)
            | Shape::SentryTags
            | Shape::Values(_)
            | Shape::DebugMeta
            | Shape::NativeImage
            | Shape::SourceMapImage => Types::default(),
            // Relay's pair lists are objects to a rule.
            Shape::Query | Shape::Cookies | Shape::Headers if matches!(value, Value::Array(items) if super::walk::is_pairs(items)) => {
                Types::OBJECT
            }
            Shape::Free
            | Shape::ImagePath
            | Shape::Body
            | Shape::Query
            | Shape::Cookies
            | Shape::Headers
            | Shape::CookieHeader
            | Shape::List(_)
            | Shape::SpanData
            | Shape::Attributes => Types::of(value),
        }
    }

    /// The field `key`, holding `value`, of a value of this shape.
    pub fn field(self, key: &str, value: &Value) -> Field {
        match self {
            Shape::Free
            | Shape::ImagePath
            | Shape::Body
            | Shape::Query
            | Shape::Cookies
            | Shape::CookieHeader => FREE,
            Shape::Event => event(key),
            Shape::User => match key {
                "geo" => part(Shape::Geo),
                "segment" => free(Pii::False),
                _ => free(Pii::True),
            },
            Shape::Geo => match key {
                "country_code" | "city" | "subdivision" | "region" => free(Pii::True),
                _ => free(Pii::False),
            },
            Shape::Request => request(key),
            // A response's `Set-Cookie` too: Relay moves it into the
            // response's `cookies`.
            Shape::Headers
                if key.eq_ignore_ascii_case("cookie") || key.eq_ignore_ascii_case("set-cookie") =>
            {
                Field {
                    shape: Shape::CookieHeader,
                    pii: None,
                }
            }
            Shape::Headers => FREE,
            Shape::LogEntry => match key {
                "message" => free(Pii::False),
                _ => free(Pii::True),
            },
            Shape::Values(of) => match key {
                "values" => part(Shape::List(of)),
                _ => free(Pii::False),
            },
            Shape::List(of) => part(of.shape()),
            Shape::DebugMeta => match key {
                "images" => part(Shape::List(Of::DebugImage)),
                _ => free(Pii::False),
            },
            Shape::NativeImage => match key {
                "code_file" | "debug_file" => field(Shape::ImagePath, Pii::Maybe),
                _ => free(Pii::False),
            },
            Shape::SourceMapImage => match key {
                "debug_file" => free(Pii::Maybe),
                _ => free(Pii::False),
            },
            Shape::Exception => match key {
                "value" => free(Pii::True),
                "stacktrace" | "raw_stacktrace" => part(Shape::Stacktrace),
                "mechanism" => part(Shape::Mechanism),
                _ => free(Pii::False),
            },
            Shape::Mechanism => match key {
                "description" | "data" => free(Pii::True),
                _ => free(Pii::False),
            },
            Shape::Stacktrace => match key {
                "frames" => part(Shape::List(Of::Frame)),
                _ => free(Pii::False),
            },
            Shape::Frame => match key {
                "vars" => free(Pii::True),
                "filename" | "abs_path" => field(Shape::ImagePath, Pii::Maybe),
                "module" | "file_revision" => free(Pii::Maybe),
                _ => free(Pii::False),
            },
            Shape::Thread => match key {
                "stacktrace" | "raw_stacktrace" => part(Shape::Stacktrace),
                _ => free(Pii::False),
            },
            Shape::Breadcrumb => match key {
                "message" | "data" => free(Pii::True),
                _ => free(Pii::False),
            },
            Shape::Template => match key {
                "filename" | "abs_path" => free(Pii::True),
                _ => free(Pii::False),
            },
            Shape::Sdk => match key {
                "client_ip" => free(Pii::True),
                _ => free(Pii::False),
            },
            Shape::Contexts => {
                let kind = value
                    .get("type")
                    .and_then(Value::as_str)
                    .filter(|ty| !ty.is_empty())
                    .unwrap_or(key);
                match KNOWN_CONTEXTS.iter().find(|known| **known == kind) {
                    Some(known) => part(Shape::Context(known)),
                    None => free(Pii::True),
                }
            }
            Shape::Context(kind) => context(kind, key),
            Shape::Span => match key {
                "data" => field(Shape::SpanData, Pii::True),
                "sentry_tags" => part(Shape::SentryTags),
                "description" | "tags" | "links" => free(Pii::Maybe),
                _ if SPAN_FIELDS.contains(&key) => free(Pii::False),
                _ => free(Pii::Maybe),
            },
            Shape::SentryTags => match key {
                "user" | "user.id" | "user.ip" | "user.username" | "user.email" => free(Pii::True),
                _ => free(Pii::Maybe),
            },
            Shape::SpanData => free(super::conventions::span_data(key)),
            // Never asked: `walk` enters an attribute's value directly.
            Shape::Attributes => free(super::conventions::span_data(key)),
            Shape::Replay => match key {
                "urls" | "segment_names" | "tags" => free(Pii::True),
                "user" => part(Shape::User),
                "request" => part(Shape::Request),
                "contexts" => part(Shape::Contexts),
                "sdk" => part(Shape::Sdk),
                _ => free(Pii::False),
            },
            Shape::Log => match key {
                "attributes" => field(Shape::Attributes, Pii::Maybe),
                "timestamp" | "trace_id" | "span_id" | "level" | "severity_number" => {
                    free(Pii::False)
                }
                _ => free(Pii::Maybe),
            },
            Shape::SpanV2 => match key {
                "attributes" => field(Shape::Attributes, Pii::True),
                "trace_id" | "parent_span_id" | "span_id" | "name" | "status" | "is_segment"
                | "start_timestamp" | "end_timestamp" => free(Pii::False),
                _ => free(Pii::Maybe),
            },
            Shape::TraceMetric => match key {
                "attributes" => field(Shape::Attributes, Pii::Maybe),
                "value" => free(Pii::Maybe),
                _ => free(Pii::False),
            },
        }
    }

    /// `value`, an element of an array of this shape.
    pub fn element(self, value: &Value) -> Field {
        match self {
            // A debug image: what it holds depends on its `type`.
            Shape::List(Of::DebugImage) => match value.get("type").and_then(Value::as_str) {
                Some("symbolic" | "macho" | "elf" | "pe" | "pe_dotnet" | "wasm") => {
                    part(Shape::NativeImage)
                }
                Some("sourcemap") => part(Shape::SourceMapImage),
                _ => part(Shape::Free),
            },
            Shape::Values(of) | Shape::List(of) => part(of.shape()),
            _ => FREE,
        }
    }
}

/// The fields of an event Relay knows; any other is as personal as `extra`.
const EVENT_FIELDS: [&str; 31] = [
    "event_id",
    "level",
    "version",
    "type",
    "fingerprint",
    "transaction",
    "transaction_info",
    "time_spent",
    "logger",
    "modules",
    "platform",
    "timestamp",
    "start_timestamp",
    "received",
    "release",
    "dist",
    "environment",
    "site",
    "ingest_path",
    "errors",
    "key_id",
    "project",
    "grouping_config",
    "checksum",
    "measurements",
    "breakdowns",
    "scraping_attempts",
    "_metrics",
    "_dsc",
    "_performance_issues_spans",
    "_meta",
];

fn event(key: &str) -> Field {
    match key {
        "user" | "sentry.interfaces.User" => part(Shape::User),
        "request" | "sentry.interfaces.Http" => part(Shape::Request),
        "logentry" | "message" | "sentry.interfaces.Message" => part(Shape::LogEntry),
        "contexts" | "sentry.interfaces.Contexts" => part(Shape::Contexts),
        "breadcrumbs" | "sentry.interfaces.Breadcrumbs" => part(Shape::Values(Of::Breadcrumb)),
        "exception" | "sentry.interfaces.Exception" => part(Shape::Values(Of::Exception)),
        "threads" => part(Shape::Values(Of::Thread)),
        "stacktrace" | "sentry.interfaces.Stacktrace" => part(Shape::Stacktrace),
        "template" | "sentry.interfaces.Template" => part(Shape::Template),
        "sdk" => part(Shape::Sdk),
        "spans" => part(Shape::List(Of::Span)),
        "extra" | "server_name" => free(Pii::True),
        "tags" | "culprit" => free(Pii::Maybe),
        "debug_meta" => field(Shape::DebugMeta, Pii::False),
        _ if EVENT_FIELDS.contains(&key) => free(Pii::False),
        _ => free(Pii::True),
    }
}

fn request(key: &str) -> Field {
    match key {
        "url" => free(Pii::Maybe),
        "method" | "protocol" | "body_size" | "inferred_content_type" | "api_target" => {
            free(Pii::False)
        }
        "data" => field(Shape::Body, Pii::True),
        "query_string" => field(Shape::Query, Pii::True),
        "cookies" => field(Shape::Cookies, Pii::True),
        "headers" => field(Shape::Headers, Pii::True),
        _ => free(Pii::True),
    }
}

/// The fields of a context Relay knows: none is personal but these.
fn context(kind: &str, key: &str) -> Field {
    match (kind, key) {
        ("device", "device_unique_identifier") => free(Pii::True),
        ("response", "cookies") => field(Shape::Cookies, Pii::True),
        ("response", "headers") => field(Shape::Headers, Pii::True),
        ("response", "data") => free(Pii::True),
        ("trace", "data") => field(Shape::SpanData, Pii::Maybe),
        ("reprocessing", _) => free(Pii::False),
        (_, "type") => free(Pii::False),
        _ => free(Pii::Maybe),
    }
}

/// A span's fields that are never personal.
const SPAN_FIELDS: [&str; 18] = [
    "timestamp",
    "start_timestamp",
    "exclusive_time",
    "op",
    "span_id",
    "parent_span_id",
    "trace_id",
    "segment_id",
    "is_segment",
    "is_remote",
    "status",
    "origin",
    "profile_id",
    "received",
    "measurements",
    "platform",
    "was_transaction",
    "kind",
];
