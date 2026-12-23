//! The rules: what in a value is personal, and what to put in its place.
//! Each has Relay's id (`@creditcard:filter`), since the order rules apply
//! in is the order of their ids.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

/// What to do with what a rule finds. Advanced Data Scrubbing adds
/// removing, masking and hashing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Redaction {
    /// Take out what was found: all of the value for a rule that matches
    /// anything or a key, only the match otherwise.
    Remove,
    /// Put this text in place of what was found.
    Replace(String),
    /// A `*` for each character found.
    Mask,
    /// The HMAC-SHA1 of what was found, with an empty key, in upper-case hex.
    Hash,
}

/// Where a pattern looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    /// The key: a match redacts the whole value.
    Key,
    /// The value: a match redacts what [`Replace`] says.
    Value,
    /// Both.
    KeyValue,
}

/// What part of a value's match is redacted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Replace {
    /// The whole value.
    Value,
    /// This capture group of each match.
    Group(usize),
    /// These capture groups of each match, in ascending order.
    Groups(Vec<usize>),
}

/// Checks a match further, given the searched bytes and the match.
pub(super) type Valid = fn(&[u8], Range<usize>) -> bool;

pub(super) struct Pattern {
    pub target: Target,
    pub regex: Regex,
    pub valid: Option<Valid>,
    pub replace: Replace,
}

pub(super) struct Rule {
    pub id: String,
    pub patterns: Vec<Pattern>,
    pub redaction: Redaction,
    /// Matches any value: one that is not a string it takes out.
    pub anything: bool,
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid regex")
}

macro_rules! regex {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| regex($pattern));
    };
}

regex!(
    PASSWORD_KEY,
    r"(?i)(password|secret|passwd|api[-_]key|apikey|auth|credentials|mysql_pwd|privatekey|private[-_]key|token[^\s]*[:=]|^otp$|^two[-_]factor$)"
);
regex!(TOKEN_KEY, r"(?i)(token)");
regex!(BEARER, r"(?i)\b(Bearer\s+)([^\s]+)");
regex!(JWT, r"(?-u)\beyJ[\w-]+\.(?:eyJ[\w-]*|e30)\.[\w-]*");
regex!(US_SSN, r"\b([0-9]{3}-[0-9]{2}-[0-9]{4})\b");
// Card-shaped: a vendor's prefix (Amex, Visa, Mastercard, Discover), then
// twelve more digits, each maybe after a dash or a space.
regex!(
    CREDIT_CARD,
    r"\b((?:3[47]\d|4\d{3}|5[1-5]\d\d|65\d\d|6011)([-\s]?\d){12})\b"
);
regex!(
    IBAN,
    concat!(
        r"\b(AT|AD|AE|AL|AZ|BA|BE|BG|BH|BR|BY|CH|CR|CY|CZ|DE|DK|DO|EE|EG|ES|FI|FO|FR|GB|GE|GI|GL|GR|GT|HR|HU|IE|IL|IQ|IS|IT|JO|KW|KZ|LB|LC|LI|LT|LU|LV|LY|MC|MD|ME|MK|MR|MT|MU|NL|NO|PK|PL|PS|PT|QA|RO|RU|RS|SA|SC|SE|SI|SK|SM|ST|SV|TL|TN|TR|UA|VA|VG|XK|DZ|AO|BJ|BF|BI|CV|CM|CF|TD|KM|CG|CI|DJ|GQ|GA|GW|HN|IR|MG|ML|MA|MZ|NI|NE|SN|TG)",
        r"\d{2}[a-zA-Z0-9]{11,29}\b"
    )
);
// The key between the armour lines.
regex!(
    PEM_KEY,
    r"(?s)(?:-----BEGIN[A-Z ]+(?:PRIVATE|PUBLIC) KEY-----[\t ]*\r?\n?)(.+?)(?:\r?\n?-----END[A-Z ]+(?:PRIVATE|PUBLIC) KEY-----)"
);
// `scheme://user:password@`, the password in group 2.
regex!(
    URL_PASSWORD,
    r"\b((?:[a-z0-9]+:)?//[a-zA-Z0-9%_.-]+:)([a-zA-Z0-9%_.-]+)@"
);
regex!(ANYTHING, ".*");
regex!(IMEI, r"\b(\d{2}-?\d{6}-?\d{6}-?\d{1,2})\b");
regex!(MAC, r"\b([[:xdigit:]]{2}[:-]){5}[[:xdigit:]]{2}\b");
regex!(
    UUID,
    r"(?i)\b[a-z0-9]{8}-?[a-z0-9]{4}-?[a-z0-9]{4}-?[a-z0-9]{4}-?[a-z0-9]{12}\b"
);
// The user's name in a home directory, in group 1.
regex!(
    USER_PATH,
    r"(?i)(?:(?:\b(?:[a-zA-Z]:[\\/])?(?:users|home|documents and settings|[^/\\]+[/\\]profiles)[\\/])|(?:/(?:home|users)/))([^/\\\r\n\x00]+)"
);
// `scheme://user:password@`, the user and the password in group 1.
regex!(
    URL_AUTH,
    r"\b(?:(?:[a-z0-9+-]+:)?//([a-zA-Z0-9%_.-]+(?::[a-zA-Z0-9%_.-]+)?))@"
);
regex!(
    EMAIL,
    r"\b[a-zA-Z0-9.!#$%&'*+/=?^_`{|}~-]+@[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*\.[a-zA-Z]{2,}\b"
);

/// One octet of an IPv4 address.
const OCTET: &str = "(25[0-5]|2[0-4][0-9]|[01]?[0-9][0-9]?)";

static IPV4: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"\b{OCTET}\.{OCTET}\.{OCTET}\.{OCTET}\b")));

/// An IPv6 address in any of its forms, in group 1, after a space, a
/// punctuation mark or the start, and before the end of a word. A dotted
/// IPv4 tail is tried first so it is replaced with the rest.
static IPV6: LazyLock<Regex> = LazyLock::new(|| {
    let h = "[0-9a-fA-F]{1,4}";
    let hc = format!("(?:{h}:)");
    let v4 = format!(r"{OCTET}\.{OCTET}\.{OCTET}\.{OCTET}");
    let with_v4 = format!(
        "(?:{hc}{{6}}|::{hc}{{0,5}}|{hc}{{1,5}}:|{hc}{{1,4}}:{hc}|{hc}{{1,3}}:{hc}{{2}}|{hc}{{1,2}}:{hc}{{3}}|{hc}:{hc}{{4}}){v4}"
    );
    let forms = [
        with_v4,
        format!("({h}:){{7}}{h}"),
        format!("({h}:){{1,7}}:"),
        // The longest tails first: a colon is also punctuation, so a
        // shorter form could leave part of the address.
        format!("{h}:((:{h}){{1,6}})"),
        format!("({h}:){{1,2}}(:{h}){{1,5}}"),
        format!("({h}:){{1,3}}(:{h}){{1,4}}"),
        format!("({h}:){{1,4}}(:{h}){{1,3}}"),
        format!("({h}:){{1,5}}(:{h}){{1,2}}"),
        format!("({h}:){{1,6}}:{h}"),
        format!(":((:{h}){{1,7}}|:)"),
    ];
    regex(&format!(
        r"(?i)(?:[\s]|[[:punct:]]|^)({})(?:\b{{end-half}}|_)",
        forms.join("|")
    ))
});

/// Session and CSRF cookies of the common web frameworks.
pub(super) const SENSITIVE_COOKIES: [&str; 27] = [
    "sentrysid",
    "sudo",
    "su",
    "session",
    "__session",
    "sessionid",
    "user_session",
    "symfony",
    "phpsessid",
    "fasthttpsessionid",
    "mysession",
    "irissessionid",
    "_vercel_jwt",
    "connect.sid",
    "JSESSIONID",
    "ASP.NET_SessionId",
    "laravel_session",
    "csrf",
    "xsrf",
    "_xsrf",
    "_csrf",
    "csrf-token",
    "csrf_token",
    "xsrf-token",
    "xsrf_token",
    "fastcsrf",
    "_iris_csrf",
];

// The value of a sensitive cookie in a `Cookie` header, numbered or not
// (`session__0=`).
static COOKIE: LazyLock<Regex> = LazyLock::new(|| {
    let names = SENSITIVE_COOKIES.join("|").replace('.', "\\.");
    regex(&format!(r"(?i)\b(?:(?:{names})(?:__\d+)?)=([^;]+)"))
});

/// `[Filtered]`, what the legacy rules put in.
fn filtered() -> Redaction {
    Redaction::Replace("[Filtered]".to_string())
}

pub(super) fn value(regex: &Regex, replace: Replace) -> Pattern {
    Pattern {
        target: Target::Value,
        regex: regex.clone(),
        valid: None,
        replace,
    }
}

pub(super) fn rule(id: &str, patterns: Vec<Pattern>, redaction: Redaction) -> Rule {
    Rule {
        id: id.to_string(),
        patterns,
        redaction,
        anything: false,
    }
}

/// Whether the digits of `digits` pass the Luhn check.
fn luhn(digits: &[u8]) -> bool {
    let sum: u32 = digits
        .iter()
        .copied()
        .rev()
        .filter(u8::is_ascii_digit)
        .enumerate()
        .map(|(i, b)| {
            let d = u32::from(b - b'0');
            match (i % 2, d) {
                (0, _) => d,
                (_, d) if d > 4 => d * 2 - 9,
                _ => d * 2,
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

/// A card number is not part of a decimal number, and passes Luhn.
fn is_card(bytes: &[u8], range: Range<usize>) -> bool {
    let before = &bytes[..range.start];
    let after = &bytes[range.end..];
    if matches!(before, [.., d, b'.'] if d.is_ascii_digit())
        || matches!(after, [b'.', d, ..] if d.is_ascii_digit())
    {
        return false;
    }
    luhn(&bytes[range])
}

fn credit_card(id: &str, redaction: Redaction) -> Rule {
    let mut pattern = value(&CREDIT_CARD, Replace::Group(0));
    pattern.valid = Some(is_card);
    rule(id, vec![pattern], redaction)
}

/// What a rule looks for, by Relay's rule types.
pub(super) enum Kind {
    Anything,
    /// A regex, and the groups of it to redact.
    Pattern(Regex, Vec<usize>),
    /// Values whose key this regex finds.
    RedactPair(Regex),
    Imei,
    Mac,
    Uuid,
    Email,
    Ip,
    Creditcard,
    Iban,
    Userpath,
    Pemkey,
    UrlAuth,
    UsSsn,
    Bearer,
    Jwt,
    /// Values of keys that name a password, a secret or a token, and values
    /// that mention one.
    Password,
    /// The values of the sensitive cookies in a header.
    Cookies,
}

/// The rule `id`, of `kind`.
pub(super) fn of_kind(kind: &Kind, id: &str, redaction: Redaction) -> Rule {
    let found = |regex: &Regex| vec![value(regex, Replace::Group(0))];
    let group = |regex: &Regex, group| vec![value(regex, Replace::Group(group))];
    let patterns = match kind {
        Kind::Anything => return anything_rule(id, redaction),
        Kind::Creditcard => return credit_card(id, redaction),
        Kind::Pattern(regex, groups) => vec![value(regex, Replace::Groups(groups.clone()))],
        Kind::RedactPair(regex) => vec![Pattern {
            target: Target::KeyValue,
            ..value(regex, Replace::Value)
        }],
        Kind::Imei => found(&IMEI),
        Kind::Mac => found(&MAC),
        Kind::Uuid => found(&UUID),
        Kind::Email => found(&EMAIL),
        Kind::Iban => found(&IBAN),
        Kind::UsSsn => found(&US_SSN),
        Kind::Bearer => found(&BEARER),
        Kind::Jwt => found(&JWT),
        // IPv6 first, so a dotted IPv4 tail goes with the rest.
        Kind::Ip => vec![
            value(&IPV6, Replace::Group(1)),
            value(&IPV4, Replace::Group(0)),
        ],
        Kind::Userpath => group(&USER_PATH, 1),
        Kind::Pemkey => group(&PEM_KEY, 1),
        Kind::UrlAuth => group(&URL_AUTH, 1),
        Kind::Password => vec![
            // Bearer tokens have a rule of their own now, but this one has
            // always caught them too.
            value(&BEARER, Replace::Group(0)),
            Pattern {
                target: Target::Key,
                ..value(&TOKEN_KEY, Replace::Value)
            },
            Pattern {
                target: Target::KeyValue,
                ..value(&PASSWORD_KEY, Replace::Value)
            },
        ],
        Kind::Cookies => vec![Pattern {
            target: Target::KeyValue,
            ..value(&COOKIE, Replace::Group(1))
        }],
    };
    rule(id, patterns, redaction)
}

/// `@urlauth:legacy`: the password in a URL, as `[Filtered]`.
pub(super) fn url_password(id: &str, redaction: Redaction) -> Rule {
    rule(id, vec![value(&URL_PASSWORD, Replace::Group(2))], redaction)
}

/// `@common:filter`, the rules of `dataScrubberDefaults`. Relay lists
/// `@userpath:filter` among them too, but never defined it.
pub(super) fn defaults() -> Vec<Rule> {
    vec![
        rule(
            "@bearer:filter",
            vec![value(&BEARER, Replace::Group(0))],
            filtered(),
        ),
        credit_card("@creditcard:filter", filtered()),
        rule(
            "@iban:filter",
            vec![value(&IBAN, Replace::Group(0))],
            filtered(),
        ),
        rule(
            "@jwt:filter",
            vec![value(&JWT, Replace::Group(0))],
            filtered(),
        ),
        of_kind(&Kind::Password, "@password:filter", filtered()),
        rule(
            "@pemkey:filter",
            vec![value(&PEM_KEY, Replace::Group(1))],
            filtered(),
        ),
        rule(
            "@urlauth:legacy",
            vec![value(&URL_PASSWORD, Replace::Group(2))],
            filtered(),
        ),
        rule(
            "@usssn:filter",
            vec![value(&US_SSN, Replace::Group(0))],
            filtered(),
        ),
    ]
}

/// `@ip:replace`: IP addresses, as `[ip]`.
pub(super) fn ip_replace() -> Rule {
    rule(
        "@ip:replace",
        vec![
            value(&IPV6, Replace::Group(1)),
            value(&IPV4, Replace::Group(0)),
        ],
        Redaction::Replace("[ip]".into()),
    )
}

/// The rules for the fields the defaults must not destroy (the message, a
/// log's body, AI prompts): they replace what they recognise, nothing more.
pub(super) fn replace_only() -> Vec<Rule> {
    let replace = |text: &str| Redaction::Replace(text.into());
    vec![
        rule(
            "@bearer:replace",
            vec![value(&BEARER, Replace::Group(0))],
            replace("Bearer [token]"),
        ),
        credit_card("@creditcard:replace", replace("[creditcard]")),
        rule(
            "@email:replace",
            vec![value(&EMAIL, Replace::Group(0))],
            replace("[email]"),
        ),
        rule(
            "@iban:replace",
            vec![value(&IBAN, Replace::Group(0))],
            replace("[iban]"),
        ),
        rule(
            "@jwt:replace",
            vec![value(&JWT, Replace::Group(0))],
            replace("[jwt]"),
        ),
        rule(
            "@usssn:replace",
            vec![value(&US_SSN, Replace::Group(0))],
            replace("[us-ssn]"),
        ),
    ]
}

/// `@anything:filter`: all of a value.
pub(super) fn anything_filter() -> Rule {
    anything_rule("@anything:filter", filtered())
}

/// A rule of type `anything`: all of a value, whatever it is.
pub(super) fn anything_rule(id: &str, redaction: Redaction) -> Rule {
    Rule {
        anything: true,
        ..rule(id, vec![value(&ANYTHING, Replace::Group(0))], redaction)
    }
}

/// `@cookies:filter`: the values of the sensitive cookies in a header.
pub(super) fn cookies_filter() -> Rule {
    of_kind(&Kind::Cookies, "@cookies:filter", filtered())
}

/// `strip-fields`: the values of the keys listed in `sensitiveFields`,
/// matched case-insensitively anywhere in a key (or a value). `None`
/// without any.
pub(super) fn sensitive_fields(fields: &[String]) -> Option<Rule> {
    let fields: Vec<String> = fields
        .iter()
        .map(|field| field.trim())
        .filter(|field| !field.is_empty())
        .map(regex::escape)
        .collect();
    if fields.is_empty() {
        return None;
    }
    let regex = Regex::new(&format!("(?i){}", fields.join("|"))).ok()?;
    Some(rule(
        "strip-fields",
        vec![Pattern {
            target: Target::KeyValue,
            regex,
            valid: None,
            replace: Replace::Value,
        }],
        filtered(),
    ))
}

/// What a key match redacts a string value with: all of it.
pub(super) fn anything() -> &'static Regex {
    &ANYTHING
}
