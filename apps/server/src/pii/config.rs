//! `relayPiiConfig`, Advanced Data Scrubbing: rules, and the selectors each
//! applies to, in Relay's format.

use std::collections::{BTreeMap, BTreeSet};

use regex::{Regex, RegexBuilder};
use serde::Deserialize;

use super::rules::{self, Kind, Redaction, Rule};
use super::schema::Types;
use super::selector::{Item, Selector, parse_selector};
use super::walk::Application;

#[derive(Deserialize, Default)]
struct PiiConfig {
    #[serde(default)]
    rules: BTreeMap<String, RuleSpec>,
    #[serde(default)]
    applications: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize, Clone)]
struct RuleSpec {
    #[serde(flatten)]
    ty: RuleType,
    #[serde(default)]
    redaction: RedactionSpec,
}

#[derive(Deserialize, Clone)]
#[serde(tag = "type", rename_all = "snake_case")]
enum RuleType {
    Anything,
    Pattern {
        pattern: String,
        #[serde(default = "whole_match", rename = "replaceGroups")]
        replace_groups: Option<BTreeSet<u8>>,
    },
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
    Password,
    Cookies,
    #[serde(alias = "redactPair")]
    RedactPair {
        #[serde(rename = "keyPattern")]
        key_pattern: String,
    },
    Multiple {
        rules: Vec<String>,
        #[serde(default, rename = "hideInner")]
        hide_inner: bool,
    },
    Alias {
        rule: String,
        #[serde(default, rename = "hideInner")]
        hide_inner: bool,
    },
    /// `@urlauth:legacy`, a built-in pattern the format cannot spell.
    #[serde(skip)]
    UrlPassword,
}

fn whole_match() -> Option<BTreeSet<u8>> {
    Some(BTreeSet::from([0]))
}

#[derive(Deserialize, Default, Clone, PartialEq)]
#[serde(tag = "method", rename_all = "snake_case")]
enum RedactionSpec {
    #[default]
    Default,
    Remove,
    Replace {
        #[serde(default = "filtered")]
        text: String,
    },
    Mask,
    Hash,
    /// A method this version does not know: Relay drops what the rule
    /// finds and puts nothing in its place.
    #[serde(other)]
    Other,
}

fn filtered() -> String {
    "[Filtered]".to_string()
}

/// How big a compiled pattern may get, as in Relay.
const PATTERN_SIZE_LIMIT: usize = 262_144;

/// How deep `multiple` and `alias` rules may nest.
const MAX_DEPTH: usize = 200;

/// Why `config`, a `relayPiiConfig`, is not one Relay would run: it does
/// not parse, a selector is not one or a pattern does not compile.
pub(super) fn validate(config: &str) -> Result<(), String> {
    let config: PiiConfig = serde_json::from_str(config).map_err(|e| e.to_string())?;
    compile_applications(&config, true).map(|_| ())
}

/// The instance's config and the project's, merged as Sentry merges an
/// organization's and a project's, in the order Relay runs them. One that
/// does not parse is left out, as Sentry leaves it.
pub(super) fn applications(instance: Option<&str>, project: Option<&str>) -> Vec<Application> {
    let mut merged = PiiConfig::default();
    for (prefix, config) in [("organization:", instance), ("project:", project)] {
        if let Some(Ok(config)) = config.map(serde_json::from_str::<PiiConfig>) {
            merge(&mut merged, prefix, &config);
        }
    }
    compile_applications(&merged, false).unwrap_or_default()
}

/// Adds `config` to `merged`, its own rules named `<prefix><id>` wherever
/// it names them, so two configs' rules never meet under one id.
fn merge(merged: &mut PiiConfig, prefix: &str, config: &PiiConfig) {
    let own = |id: &String| {
        if config.rules.contains_key(id) {
            format!("{prefix}{id}")
        } else {
            id.clone()
        }
    };
    for (id, spec) in &config.rules {
        let mut spec = spec.clone();
        match &mut spec.ty {
            RuleType::Multiple { rules, .. } => *rules = rules.iter().map(own).collect(),
            RuleType::Alias { rule, .. } => *rule = own(rule),
            _ => {}
        }
        merged.rules.insert(format!("{prefix}{id}"), spec);
    }
    for (selector, ids) in &config.applications {
        let list = merged.applications.entry(selector.clone()).or_default();
        list.extend(ids.iter().map(own));
    }
}

/// The applications of `config`. A pattern that does not compile is
/// refused when `strict`, else skipped, as Relay skips it at run time; a
/// selector that is not one is refused either way, as Relay refuses the
/// whole config.
fn compile_applications(config: &PiiConfig, strict: bool) -> Result<Vec<Application>, String> {
    let mut selectors = Vec::new();
    for (text, ids) in &config.applications {
        let selector = selector_or_old_name(text).map_err(|e| format!("invalid selector: {e}"))?;
        selectors.push((selector, ids));
    }
    selectors.sort_by(|(a, _), (b, _)| super::selector::relay_order(a, b));
    let mut apps = Vec::new();
    for (selector, ids) in selectors {
        let mut found = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for id in ids {
            collect(config, id, None, 0, &mut seen, &mut found);
        }
        let mut rules = Vec::new();
        // Each named after the rule that hides it, if one does, as Relay's
        // remarks name it; still run in the order of its own id.
        for (ty, redaction, origin) in found.into_values() {
            match build(&origin, &ty, redaction) {
                Ok(rule) => rules.extend(rule),
                Err(e) if strict => return Err(e),
                Err(_) => {}
            }
        }
        apps.push(Application::new(selector, rules));
    }
    Ok(apps)
}

/// `selector`, or the type one of Relay's old names stands for.
fn selector_or_old_name(selector: &str) -> Result<Selector, String> {
    let old = |types| Ok(Selector::Path(vec![Item::Type(types)]));
    match selector {
        "freeform" | "email" | "sensitive" | "text" => old(Types::STRING),
        "databag" | "container" => old(Types::OBJECT),
        _ => parse_selector(selector),
    }
}

/// Adds the rule `id`, or those it names, to `found`, by id: a rule of the
/// config, else a built-in one. `parent` is a rule that hides its inner
/// rules: its redaction and id, which they take.
fn collect(
    config: &PiiConfig,
    id: &str,
    parent: Option<(&RedactionSpec, &str)>,
    depth: usize,
    seen: &mut BTreeSet<String>,
    found: &mut BTreeMap<String, (RuleType, RedactionSpec, String)>,
) {
    if depth > MAX_DEPTH {
        return;
    }
    let Some(RuleSpec { ty, redaction }) = config.rules.get(id).cloned().or_else(|| builtin(id))
    else {
        return;
    };
    if !seen.insert(id.to_string()) {
        return;
    }
    let redaction = match parent {
        Some((parent, _)) if *parent != RedactionSpec::Default => parent.clone(),
        _ => redaction,
    };
    let origin = parent.map_or(id, |(_, origin)| origin);
    match &ty {
        RuleType::Multiple { rules, hide_inner } => {
            for inner in rules {
                let parent = hide_inner.then_some((&redaction, origin));
                collect(config, inner, parent, depth + 1, seen, found);
            }
        }
        RuleType::Alias { rule, hide_inner } => {
            let parent = hide_inner.then_some((&redaction, origin));
            collect(config, rule, parent, depth + 1, seen, found);
        }
        _ => {
            found.insert(id.to_string(), (ty, redaction, origin.to_string()));
        }
    }
}

/// The rule `id`; `None` for a pattern that does not compile, which Relay
/// skips at run time and refuses when the config is saved.
fn build(id: &str, ty: &RuleType, redaction: RedactionSpec) -> Result<Option<Rule>, String> {
    let redaction = match redaction {
        RedactionSpec::Default | RedactionSpec::Remove => Redaction::Remove,
        RedactionSpec::Replace { text } => Redaction::Replace(text),
        RedactionSpec::Mask => Redaction::Mask,
        RedactionSpec::Hash => Redaction::Hash,
        RedactionSpec::Other => Redaction::Replace(String::new()),
    };
    let kind = match ty {
        RuleType::Anything => Kind::Anything,
        RuleType::Pattern {
            pattern,
            replace_groups,
        } => {
            let groups = replace_groups.as_ref().map_or(vec![0], |groups| {
                groups.iter().map(|&g| usize::from(g)).collect()
            });
            Kind::Pattern(compile(pattern)?, groups)
        }
        RuleType::RedactPair { key_pattern } => Kind::RedactPair(compile(key_pattern)?),
        RuleType::Imei => Kind::Imei,
        RuleType::Mac => Kind::Mac,
        RuleType::Uuid => Kind::Uuid,
        RuleType::Email => Kind::Email,
        RuleType::Ip => Kind::Ip,
        RuleType::Creditcard => Kind::Creditcard,
        RuleType::Iban => Kind::Iban,
        RuleType::Userpath => Kind::Userpath,
        RuleType::Pemkey => Kind::Pemkey,
        RuleType::UrlAuth => Kind::UrlAuth,
        RuleType::UsSsn => Kind::UsSsn,
        RuleType::Bearer => Kind::Bearer,
        RuleType::Jwt => Kind::Jwt,
        RuleType::Password => Kind::Password,
        RuleType::Cookies => Kind::Cookies,
        RuleType::UrlPassword => return Ok(Some(rules::url_password(id, redaction))),
        RuleType::Multiple { .. } | RuleType::Alias { .. } => return Ok(None),
    };
    Ok(Some(rules::of_kind(&kind, id, redaction)))
}

fn compile(pattern: &str) -> Result<Regex, String> {
    RegexBuilder::new(pattern)
        .size_limit(PATTERN_SIZE_LIMIT)
        .build()
        .map_err(|e| e.to_string())
}

/// Relay's built-in rules: `@<type>:<method>`, and `@<type>` for its usual
/// method.
fn builtin(id: &str) -> Option<RuleSpec> {
    let spec = |ty, redaction| Some(RuleSpec { ty, redaction });
    let alias = |rule: &str| {
        spec(
            RuleType::Alias {
                rule: rule.to_string(),
                hide_inner: true,
            },
            RedactionSpec::Default,
        )
    };
    let multiple = |rules: &[&str]| {
        spec(
            RuleType::Multiple {
                rules: rules.iter().map(|r| r.to_string()).collect(),
                hide_inner: false,
            },
            RedactionSpec::Default,
        )
    };
    match id {
        "@common" => {
            return multiple(&[
                "@iban",
                "@ip",
                "@email",
                "@creditcard",
                "@pemkey",
                "@urlauth",
                "@userpath",
                "@bearer",
                "@jwt",
                "@password",
                "@usssn",
            ]);
        }
        "@common:filter" => {
            return multiple(&[
                "@creditcard:filter",
                "@iban:filter",
                "@pemkey:filter",
                "@urlauth:legacy",
                "@userpath:filter",
                "@bearer:filter",
                "@jwt:filter",
                "@password:filter",
                "@usssn:filter",
            ]);
        }
        "@urlauth:legacy" => {
            return spec(
                RuleType::UrlPassword,
                RedactionSpec::Replace { text: filtered() },
            );
        }
        _ => {}
    }
    let (name, method) = id
        .strip_prefix('@')?
        .split_once(':')
        .unwrap_or((&id[1..], ""));
    // Each type: what `replace` puts in, whether it has `filter`, and the
    // method `@<type>` stands for.
    let (ty, text, filter, usual) = match name {
        "anything" => (RuleType::Anything, "[Filtered]", true, "replace"),
        "bearer" => (RuleType::Bearer, "Bearer [token]", true, "replace"),
        "jwt" => (RuleType::Jwt, "[jwt]", true, "replace"),
        "ip" => (RuleType::Ip, "[ip]", false, "replace"),
        "imei" => (RuleType::Imei, "[imei]", false, "replace"),
        "mac" => (RuleType::Mac, "[mac]", false, "mask"),
        "uuid" => (RuleType::Uuid, "[uuid]", false, "mask"),
        "email" => (RuleType::Email, "[email]", false, "replace"),
        "iban" => (RuleType::Iban, "[iban]", true, "replace"),
        "creditcard" => (RuleType::Creditcard, "[creditcard]", true, "replace"),
        "pemkey" => (RuleType::Pemkey, "[pemkey]", true, "replace"),
        "urlauth" => (RuleType::UrlAuth, "[auth]", false, "replace"),
        "usssn" => (RuleType::UsSsn, "[us-ssn]", true, "mask"),
        "userpath" => (RuleType::Userpath, "[user]", false, "replace"),
        "password" => (RuleType::Password, "[password]", true, "remove"),
        "cookies" if method == "filter" => (RuleType::Cookies, "", true, ""),
        _ => return None,
    };
    let redaction = match method {
        "" => return alias(&format!("@{name}:{usual}")),
        "replace" => RedactionSpec::Replace { text: text.into() },
        "filter" if filter => RedactionSpec::Replace { text: filtered() },
        "mask" => RedactionSpec::Mask,
        "hash" => RedactionSpec::Hash,
        "remove" => RedactionSpec::Remove,
        _ => return None,
    };
    spec(ty, redaction)
}
