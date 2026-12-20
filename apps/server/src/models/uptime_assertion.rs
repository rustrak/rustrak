//! An uptime monitor's assertion on the response: Sentry's, as its
//! `uptime-checker` reads it (`src/assertions/mod.rs`). A tree of `and`, `or`
//! and `not` over checks of the status code, a header and the JSON body.

use serde::{Deserialize, Serialize};

/// The uptime-checker's `max_assertion_ops`: nodes in one tree.
pub const MAX_OPERATIONS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Assertion {
    pub root: AssertionOp,
}

impl Assertion {
    /// The uptime-checker's compilation: every JSONPath and glob parses and
    /// the tree has at most `MAX_OPERATIONS` nodes. The error names the
    /// node, as `root.children[1]`.
    pub fn validate(&self) -> Result<(), String> {
        let mut count = 0;
        self.root.validate("root", &mut count)
    }

    /// Whether a response passes. `Ok(Err(tree))` is a failure, `tree` the
    /// branch that decided it (the checker's `extract_failure_data`); `Err`
    /// is a response it cannot be evaluated on, such as a body that is not
    /// JSON.
    pub fn eval(
        &self,
        status: u16,
        headers: &reqwest::header::HeaderMap,
        body: &[u8],
    ) -> Result<Result<(), Assertion>, String> {
        let response = Response {
            status,
            headers,
            body,
        };
        let (passed, decided_by) = self.root.eval(&response)?;
        Ok(if passed {
            Ok(())
        } else {
            Err(Assertion { root: decided_by })
        })
    }

    /// Whether evaluating it reads the body.
    pub fn requires_body(&self) -> bool {
        self.root.requires_body()
    }
}

struct Response<'a> {
    status: u16,
    headers: &'a reqwest::header::HeaderMap,
    body: &'a [u8],
}

impl AssertionOp {
    fn requires_body(&self) -> bool {
        match self {
            Self::And { children } | Self::Or { children } => {
                children.iter().any(Self::requires_body)
            }
            Self::Not { operand } => operand.requires_body(),
            Self::JsonPath { .. } => true,
            Self::StatusCodeCheck { .. } | Self::HeaderCheck { .. } => false,
        }
    }

    /// The result and the part of the tree that decided it: a failing `and`
    /// keeps only its failing child, a passing `or` its passing one.
    fn eval(&self, r: &Response) -> Result<(bool, AssertionOp), String> {
        let leaf = |passed: bool| Ok((passed, self.clone()));
        match self {
            Self::And { children } => {
                for child in children {
                    let (passed, decided_by) = child.eval(r)?;
                    if !passed {
                        let children = vec![decided_by];
                        return Ok((false, Self::And { children }));
                    }
                }
                leaf(true)
            }
            Self::Or { children } => {
                for child in children {
                    let (passed, decided_by) = child.eval(r)?;
                    if passed {
                        let children = vec![decided_by];
                        return Ok((true, Self::Or { children }));
                    }
                }
                leaf(false)
            }
            Self::Not { operand } => {
                let (passed, decided_by) = operand.eval(r)?;
                let operand = Box::new(decided_by);
                Ok((!passed, Self::Not { operand }))
            }
            Self::StatusCodeCheck { value, operator } => leaf(match operator {
                Comparison::Always => true,
                Comparison::Never => false,
                Comparison::LessThan => r.status < *value,
                Comparison::GreaterThan => r.status > *value,
                Comparison::Equals => r.status == *value,
                Comparison::NotEqual => r.status != *value,
            }),
            Self::JsonPath {
                value,
                operator,
                operand,
            } => {
                let json: serde_json::Value = serde_json::from_slice(r.body)
                    .map_err(|e| format!("the body is not JSON: {e}"))?;
                let path = serde_json_path::JsonPath::parse(value)
                    .map_err(|e| format!("invalid JSONPath: {e}"))?;
                let selected = path.query(&json).all();
                // Nothing selected fails, whatever the comparison.
                if selected.is_empty() {
                    return leaf(false);
                }
                let glob = compile(operand.pattern())?;
                for v in selected {
                    if !operand.eval(*operator, v, glob.as_ref())? {
                        return leaf(false);
                    }
                }
                leaf(true)
            }
            Self::HeaderCheck {
                key_op,
                key_operand,
                value_op,
                value_operand,
            } => {
                let key_glob = compile(key_operand.pattern())?;
                let value_glob = compile(value_operand.pattern())?;
                for (name, value) in r.headers {
                    if key_operand.eval(*key_op, name.as_str(), key_glob.as_ref())?
                        && let Ok(value) = value.to_str()
                        && value_operand.eval(*value_op, value, value_glob.as_ref())?
                    {
                        return leaf(true);
                    }
                }
                leaf(false)
            }
        }
    }
}

/// What a value is, for an error. Never the value: the error is stored and
/// shown to whoever reads the checks, who may not read the server checked.
fn kind(v: &serde_json::Value) -> &'static str {
    use serde_json::Value::*;
    match v {
        Null => "null",
        Bool(_) => "a boolean",
        Number(_) => "a number",
        String(_) => "a string",
        Array(_) => "an array",
        Object(_) => "an object",
    }
}

/// The checker's `cmp_coerce_json`: the literal is read as the JSON value's
/// type (a number, then a boolean), else both compare as strings. Anything
/// else (an object, an array, null) cannot be compared.
fn compare_json(v: &serde_json::Value, literal: &str, op: Comparison) -> Result<bool, String> {
    if let (Some(v), Ok(l)) = (v.as_f64(), literal.parse::<f64>()) {
        return Ok(ordered(v.partial_cmp(&l), op));
    }
    if let (Some(v), Ok(l)) = (v.as_bool(), literal.parse::<bool>()) {
        return Ok(ordered(Some(v.cmp(&l)), op));
    }
    if let Some(v) = v.as_str() {
        return Ok(ordered(Some(v.cmp(literal)), op));
    }
    Err(format!("cannot compare {} with {literal:?}", kind(v)))
}

/// The checker's header `Value`: a literal that reads as a number or a
/// boolean compares the header's value as one, which must then parse.
fn compare_header(header: &str, literal: &str, op: Comparison) -> Result<bool, String> {
    let not = |kind: &str| format!("the header's value is not a {kind}");
    if let Ok(l) = literal.parse::<f64>() {
        let h: f64 = header.parse().map_err(|_| not("number"))?;
        return Ok(ordered(h.partial_cmp(&l), op));
    }
    if let Ok(l) = literal.parse::<bool>() {
        let h: bool = header.parse().map_err(|_| not("boolean"))?;
        return Ok(ordered(Some(h.cmp(&l)), op));
    }
    Ok(ordered(Some(header.cmp(literal)), op))
}

/// `less_than`, `greater_than`, `equals` and `not_equal` on an ordering.
fn ordered(ordering: Option<std::cmp::Ordering>, op: Comparison) -> bool {
    use std::cmp::Ordering::*;
    match op {
        Comparison::Always => true,
        Comparison::Never => false,
        Comparison::LessThan => ordering == Some(Less),
        Comparison::GreaterThan => ordering == Some(Greater),
        Comparison::Equals => ordering == Some(Equal),
        Comparison::NotEqual => ordering != Some(Equal),
    }
}

/// An operand's glob, compiled once for every value it is tested on.
fn compile(pattern: Option<&GlobPattern>) -> Result<Option<regex::Regex>, String> {
    pattern.map(GlobPattern::regex).transpose()
}

/// Most `..` segments a JSONPath may have: a descendant segment after
/// another visits each node once per ancestor.
const MAX_DESCENDANT_SEGMENTS: usize = 1;
/// Most copies of one value a path's unions may select (`[0,0]` selects it
/// twice). Sentry bounds the same work with a budget per evaluation.
const MAX_UNION_FANOUT: usize = 64;

/// Refuses a path whose matches can multiply: chained `..` segments, or
/// unions whose selector counts multiply past [`MAX_UNION_FANOUT`]. Read from
/// the text, quoted names aside; a comma inside a function's parentheses is
/// an argument, not a selector.
fn bounded_json_path(path: &str) -> Result<(), String> {
    let mut descendants = 0;
    let mut fanout: usize = 1;
    // Open brackets and parentheses, each bracket with its selector count.
    let mut open: Vec<(char, usize)> = Vec::new();
    let mut quote: Option<char> = None;
    let mut chars = path.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            match c {
                '\\' => {
                    chars.next();
                }
                c if c == q => quote = None,
                _ => {}
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '.' if chars.peek() == Some(&'.') => {
                chars.next();
                descendants += 1;
            }
            '[' | '(' => open.push((c, 1)),
            ',' => {
                if let Some(('[', selectors)) = open.last_mut() {
                    *selectors += 1;
                }
            }
            ']' | ')' => {
                if let Some(('[', selectors)) = open.pop() {
                    fanout = fanout.saturating_mul(selectors);
                }
            }
            _ => {}
        }
    }
    if descendants > MAX_DESCENDANT_SEGMENTS {
        return Err(format!("more than {MAX_DESCENDANT_SEGMENTS} `..` segment"));
    }
    if fanout > MAX_UNION_FANOUT {
        return Err(format!(
            "its unions select up to {fanout} copies of a value, more than {MAX_UNION_FANOUT}"
        ));
    }
    Ok(())
}

impl AssertionOp {
    fn validate(&self, at: &str, count: &mut usize) -> Result<(), String> {
        *count += 1;
        if *count > MAX_OPERATIONS {
            return Err(format!(
                "{at}: more than {MAX_OPERATIONS} assertion operations"
            ));
        }
        let glob = |operand: Option<&GlobPattern>| match operand {
            Some(p) => p
                .regex()
                .map(drop)
                .map_err(|e| format!("{at}: invalid glob {:?}: {e}", p.value)),
            None => Ok(()),
        };
        match self {
            Self::And { children } | Self::Or { children } => {
                for (i, child) in children.iter().enumerate() {
                    child.validate(&format!("{at}.children[{i}]"), count)?;
                }
                Ok(())
            }
            Self::Not { operand } => operand.validate(&format!("{at}.operand"), count),
            Self::StatusCodeCheck { .. } => Ok(()),
            Self::JsonPath { value, operand, .. } => {
                serde_json_path::JsonPath::parse(value)
                    .map_err(|e| format!("{at}: invalid JSONPath {value:?}: {e}"))?;
                bounded_json_path(value)
                    .map_err(|e| format!("{at}: JSONPath {value:?} is too broad: {e}"))?;
                glob(operand.pattern())
            }
            Self::HeaderCheck {
                key_operand,
                value_operand,
                ..
            } => {
                glob(key_operand.pattern())?;
                glob(value_operand.pattern())
            }
        }
    }
}

/// One node of the tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AssertionOp {
    And {
        #[cfg_attr(feature = "openapi", schema(no_recursion))]
        children: Vec<AssertionOp>,
    },
    Or {
        #[cfg_attr(feature = "openapi", schema(no_recursion))]
        children: Vec<AssertionOp>,
    },
    Not {
        #[cfg_attr(feature = "openapi", schema(no_recursion))]
        operand: Box<AssertionOp>,
    },
    /// The response's status code compared with `value`.
    StatusCodeCheck { value: u16, operator: Comparison },
    /// `value` is an RFC 9535 JSONPath query on the body. Every value it
    /// selects must pass `operator` against `operand`; none selected fails.
    JsonPath {
        value: String,
        #[serde(default)]
        operator: Comparison,
        #[serde(default)]
        operand: JsonPathOperand,
    },
    /// Passes when one header's name and value both pass.
    HeaderCheck {
        key_op: Comparison,
        key_operand: HeaderOperand,
        value_op: Comparison,
        value_operand: HeaderOperand,
    },
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "cmp", rename_all = "snake_case")]
pub enum Comparison {
    #[default]
    Always,
    Never,
    LessThan,
    GreaterThan,
    Equals,
    NotEqual,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GlobPattern {
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "jsonpath_op", rename_all = "snake_case")]
pub enum JsonPathOperand {
    #[default]
    None,
    Literal {
        value: String,
    },
    Glob {
        pattern: GlobPattern,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "header_op", rename_all = "snake_case")]
pub enum HeaderOperand {
    None,
    Literal { value: String },
    Glob { pattern: GlobPattern },
}

impl GlobPattern {
    /// Relay's pattern syntax (the uptime-checker's `relay_pattern`): `*`
    /// any run of characters, `?` one, `[a-z]` and `[!a-z]` a class,
    /// `{a,b}` either, `\` escapes. Anchored and case-sensitive.
    pub fn regex(&self) -> Result<regex::Regex, String> {
        let mut re = String::from("^");
        let mut chars = self.value.chars();
        let mut in_alternation = false;
        while let Some(c) = chars.next() {
            match c {
                '*' => re.push_str(".*"),
                '?' => re.push('.'),
                '\\' => match chars.next() {
                    Some(c) => re.push_str(&regex::escape(&c.to_string())),
                    None => return Err("trailing escape".into()),
                },
                // relay-pattern's class: a leading `!` negates, `]` always
                // closes, `\` escapes the next character, `[` is refused,
                // everything else (`^` too) is itself. An empty class matches
                // nothing and is dropped, as relay-pattern drops it.
                '[' => {
                    let mut class = String::new();
                    if chars.clone().next() == Some('!') {
                        chars.next();
                        class.push('^');
                    }
                    let mut empty = true;
                    loop {
                        let (c, escaped) = match chars.next() {
                            Some(']') => break,
                            Some('[') => return Err("`[` inside a character class".into()),
                            Some('\\') => (chars.next().ok_or("trailing escape")?, true),
                            Some(c) => (c, false),
                            None => return Err("unclosed character class".into()),
                        };
                        // An unescaped dash between two characters makes a range.
                        if c == '-' && !escaped && !empty && chars.clone().next() != Some(']') {
                            class.push('-');
                        } else {
                            class.push_str(&regex::escape(&c.to_string()));
                        }
                        empty = false;
                    }
                    if !empty {
                        re.push('[');
                        re.push_str(&class);
                        re.push(']');
                    }
                }
                '{' if !in_alternation => {
                    in_alternation = true;
                    re.push_str("(?:");
                }
                ',' if in_alternation => re.push('|'),
                '}' if in_alternation => {
                    in_alternation = false;
                    re.push(')');
                }
                c => re.push_str(&regex::escape(&c.to_string())),
            }
        }
        if in_alternation {
            return Err("unclosed alternation".into());
        }
        re.push('$');
        // `.` must cross newlines too: `*` is any run of characters.
        regex::RegexBuilder::new(&re)
            .dot_matches_new_line(true)
            .build()
            .map_err(|e| e.to_string())
    }
}

impl JsonPathOperand {
    /// The checker's `JSONPathOperand::eval` on one selected value: a glob
    /// only matches a string, and orders nothing.
    fn eval(
        &self,
        op: Comparison,
        v: &serde_json::Value,
        glob: Option<&regex::Regex>,
    ) -> Result<bool, String> {
        let equal = || match self {
            Self::None => Ok(false),
            Self::Literal { value } => compare_json(v, value, Comparison::Equals),
            Self::Glob { .. } => match v.as_str() {
                Some(s) => Ok(glob.is_some_and(|re| re.is_match(s))),
                None => Err(format!("a glob cannot match {}", kind(v))),
            },
        };
        match (op, self) {
            (Comparison::Always, _) => Ok(true),
            (Comparison::Never, _) => Ok(false),
            (Comparison::Equals, _) => equal(),
            (Comparison::NotEqual, _) => equal().map(|e| !e),
            (_, Self::Literal { value }) => compare_json(v, value, op),
            _ => Ok(false),
        }
    }

    fn pattern(&self) -> Option<&GlobPattern> {
        match self {
            Self::Glob { pattern } => Some(pattern),
            _ => None,
        }
    }
}

impl HeaderOperand {
    /// The checker's `HeaderOperand::eval` on a header's name or value.
    fn eval(&self, op: Comparison, s: &str, glob: Option<&regex::Regex>) -> Result<bool, String> {
        let equal = || match self {
            Self::None => Ok(false),
            Self::Literal { value } => compare_header(s, value, Comparison::Equals),
            Self::Glob { .. } => Ok(glob.is_some_and(|re| re.is_match(s))),
        };
        match (op, self) {
            (Comparison::Always, _) => Ok(true),
            (Comparison::Never, _) => Ok(false),
            (Comparison::Equals, _) => equal(),
            (Comparison::NotEqual, _) => equal().map(|e| !e),
            (_, Self::Literal { value }) => compare_header(s, value, op),
            _ => Ok(false),
        }
    }

    fn pattern(&self) -> Option<&GlobPattern> {
        match self {
            Self::Glob { pattern } => Some(pattern),
            _ => None,
        }
    }
}
