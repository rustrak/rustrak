//! CODEOWNERS as Gitea reads it, which is not as GitHub does: a pattern is a
//! regular expression over the whole path, or a glob whose `*` crosses `/`,
//! and every rule that matches adds its owners. Forgejo reads a subset.
use regex::{Regex, RegexBuilder};
use std::collections::{BTreeMap, BTreeSet};

/// Compiling a rule takes microseconds, but a file can hold any number.
const MAX_RULES: usize = 5_000;

pub(super) struct Rule {
    section: String,
    pattern: String,
    owners: Vec<String>,
}

/// Words, with `\` keeping the next character and `#` starting a comment.
fn words(line: &str) -> Vec<String> {
    let mut words = vec![];
    let mut word = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => word.extend(chars.next()),
            '#' => break,
            c if c.is_whitespace() => words.push(std::mem::take(&mut word)),
            c => word.push(c),
        }
    }
    words.push(word);
    words.retain(|word| !word.is_empty());
    words
}

/// The rules that name an owner, with a section's default owners filled in.
pub(super) fn rules(content: &str) -> Vec<Rule> {
    let mut rules = vec![];
    let mut section = String::new();
    let mut defaults = vec![];
    for line in content.lines().map(str::trim) {
        if let Some((name, rest)) = line.strip_prefix('[').and_then(|l| l.split_once(']'))
            && !name.is_empty()
            && (rest.is_empty() || rest.starts_with([' ', '\t']))
        {
            section = name.into();
            defaults = words(rest);
            continue;
        }
        let mut words = words(line).into_iter();
        let Some(pattern) = words.next() else {
            continue;
        };
        let mut owners: Vec<_> = words.collect();
        if owners.is_empty() {
            owners.clone_from(&defaults);
        }
        if !owners.is_empty() && rules.len() < MAX_RULES {
            rules.push(Rule {
                section: section.clone(),
                pattern,
                owners,
            });
        }
    }
    rules
}

/// A glob as a regular expression. `*`, `**` and `?` match a `/` too.
fn glob(pattern: &str) -> String {
    let mut out = String::new();
    let mut chars = pattern.chars().peekable();
    let (mut class, mut choices) = (false, 0);
    while let Some(c) = chars.next() {
        match c {
            ']' if class => {
                class = false;
                out.push(c);
            }
            c if class => out.push(c),
            '*' => {
                while chars.next_if_eq(&'*').is_some() {}
                out.push_str(".*");
            }
            '?' => out.push('.'),
            '[' => {
                class = true;
                out.push('[');
                if chars.next_if(|c| matches!(c, '!' | '^')).is_some() {
                    out.push('^');
                }
            }
            '{' => {
                choices += 1;
                out.push_str("(?:");
            }
            '}' if choices > 0 => {
                choices -= 1;
                out.push(')');
            }
            ',' if choices > 0 => out.push('|'),
            c => out.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
        }
    }
    out
}

/// `None` for a pattern this engine cannot run, such as a lookahead.
fn compile(pattern: &str) -> Option<Regex> {
    let pattern = pattern.strip_prefix('/').unwrap_or(pattern);
    let body = if pattern.starts_with('*') || pattern.contains("/*") {
        glob(pattern)
    } else {
        pattern.to_owned()
    };
    RegexBuilder::new(&format!("^(?:{body})$"))
        .dot_matches_new_line(true)
        .size_limit(1 << 20)
        .build()
        .ok()
}

/// Who owns `path`: everyone a matching rule names. Within a section only the
/// last matching rule counts, and `!` makes a rule match every other path.
pub(super) fn owners(content: &str, path: &str) -> Vec<String> {
    let mut found = BTreeSet::new();
    let mut sections = BTreeMap::new();
    for rule in rules(content) {
        let (pattern, negative) = match rule.pattern.strip_prefix('!') {
            Some(pattern) => (pattern, true),
            None => (rule.pattern.as_str(), false),
        };
        if compile(pattern).is_none_or(|regex| regex.is_match(path) == negative) {
            continue;
        }
        if rule.section.is_empty() {
            found.extend(rule.owners);
        } else {
            sections.insert(rule.section, rule.owners);
        }
    }
    found.extend(sections.into_values().flatten());
    found.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_is_a_regular_expression_over_the_whole_path() {
        let content = "src/.*\\\\.rs @rust\n/docs/guide.md @docs # the guide\nsrc @nobody\n";
        assert_eq!(owners(content, "src/a/b.rs"), ["@rust"]);
        assert!(owners(content, "src/a/b.rst").is_empty());
        assert!(owners(content, "lib/src/a.rs").is_empty());
        assert_eq!(owners(content, "docs/guide.md"), ["@docs"]);
    }

    #[test]
    fn a_star_first_or_after_a_slash_makes_it_a_glob_that_crosses_folders() {
        let content = "*.md @docs\nweb/*.{ts,tsx} @web\n";
        assert_eq!(owners(content, "a/b/README.md"), ["@docs"]);
        assert!(owners(content, "README_md").is_empty());
        assert_eq!(owners(content, "web/a/b.tsx"), ["@web"]);
        assert!(owners(content, "web/a/b.js").is_empty());
    }

    #[test]
    fn every_matching_rule_adds_owners_and_a_negative_one_matches_the_rest() {
        let content = ".* @all\nsrc/.* @src @acme/core\n!docs/.* @code\nbare\n";
        assert_eq!(
            owners(content, "src/main.rs"),
            ["@acme/core", "@all", "@code", "@src"]
        );
        assert_eq!(owners(content, "docs/a.md"), ["@all"]);
    }

    #[test]
    fn a_section_counts_its_last_match_and_lends_its_owners() {
        let content = "[Back end] @back\nsrc/.*\nsrc/db/.* @dba\n[Docs]\n*.md\n";
        assert_eq!(owners(content, "src/main.rs"), ["@back"]);
        assert_eq!(owners(content, "src/db/a.rs"), ["@dba"]);
        assert!(owners(content, "a.md").is_empty());
        assert_eq!(rules(content).len(), 2);
    }

    #[test]
    fn a_pattern_that_cannot_run_is_skipped_even_when_negative() {
        let content = "(?!a).* @a\n![ @b\n(((( @c\n.* @all\n";
        assert_eq!(owners(content, "src/main.rs"), ["@all"]);
    }
}
