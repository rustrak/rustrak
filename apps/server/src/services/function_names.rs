//! Which function each position of a minified file is in, by its original name.
//!
//! A source map says where code came from, not which function it is in. The
//! minified file does ([`js_functions`]), and the map knows what the
//! identifiers that name those functions were called, as in Symbolicator.
//!
//! [`js_functions`]: crate::services::js_functions

use sourcemap::DecodedMap;

use crate::services::js_functions::{Function, Identifier, Part, Position, find_functions};
use crate::services::sourcemap::find_token;

/// No real bundle is this large.
pub const MAX_FILE_SIZE: usize = 64 * 1024 * 1024;

/// What the functions of one file can take. A bundle of 6 MB takes 2 MB.
const MAX_SIZE: usize = 32 * 1024 * 1024;

pub struct FunctionNames(Box<[NamedFunction]>);

struct NamedFunction {
    start: Position,
    /// After its last character.
    end: Position,
    /// Empty when nothing names it.
    name: Box<str>,
    /// The index of the function around it.
    parent: Option<u32>,
}

impl FunctionNames {
    /// The functions of a minified file, named by its source map. `None` when
    /// the file is not JavaScript that can be followed.
    pub fn new(minified: &[u8], map: &DecodedMap) -> Option<Self> {
        let minified = std::str::from_utf8(minified).ok()?;
        let mut functions = Vec::new();
        let mut size = 0;
        find_functions(minified, &mut |function| {
            let name = original_name(&function, map);
            size += size_of::<NamedFunction>() + name.len();
            functions.push(NamedFunction {
                start: function.start,
                end: function.end,
                name,
                parent: None,
            });
            (size <= MAX_SIZE).then_some(())
        })?;

        functions
            .sort_unstable_by_key(|function| (function.start, std::cmp::Reverse(function.end)));
        let mut around: Vec<u32> = Vec::new();
        for index in 0..functions.len() {
            let start = functions[index].start;
            while around
                .pop_if(|last| functions[*last as usize].end <= start)
                .is_some()
            {}
            functions[index].parent = around.last().copied();
            around.push(index as u32);
        }
        Some(Self(functions.into()))
    }

    /// How much memory it takes.
    pub fn size(&self) -> usize {
        size_of_val(&*self.0) + self.0.iter().map(|f| f.name.len()).sum::<usize>()
    }

    /// The name of the innermost function at a 0-indexed position: empty for
    /// one that nothing names, and `None` outside every function.
    pub fn at(&self, line: u32, column: u32) -> Option<&str> {
        let position = Position { line, column };
        let after = self.0.partition_point(|f| f.start <= position);
        let mut function = &self.0[after.checked_sub(1)?];
        while function.end <= position {
            function = &self.0[function.parent? as usize];
        }
        Some(&function.name)
    }
}

/// The name of a function with its identifiers as the source map has them.
fn original_name(function: &Function, map: &DecodedMap) -> Box<str> {
    let mut name = String::new();
    let mut is_renamed = false;
    for part in &function.name {
        match part {
            Part::Text(text) => name.push_str(text),
            Part::Identifier(identifier) => {
                let original = original_identifier(identifier, map).unwrap_or(identifier.text);
                is_renamed |= original != identifier.text;
                // Some maps leave out the `#` of a private name.
                if identifier.text.starts_with('#') && !original.starts_with('#') {
                    name.push('#');
                }
                name.push_str(original);
            }
        }
    }
    if !is_renamed
        && function.has_braces
        && let Some(closing) = name_at_the_end(function, map)
    {
        return closing.into();
    }
    name.into()
}

/// The name on the token of an identifier or, as some tools place it, on the
/// one after it or on the `function` before it: the rules of `NameResolver` in
/// Sentry's `js-source-scopes`.
fn original_identifier<'m>(identifier: &Identifier, map: &'m DecodedMap) -> Option<&'m str> {
    name_at(identifier.start, map).or_else(|| name_at(identifier.end, map))
}

fn name_at(position: Position, map: &DecodedMap) -> Option<&str> {
    let found = find_token(map, position.line, position.column)?;
    let token = found.token;
    let (line, column) = token.get_dst();
    if line != found.line || column < found.col.saturating_sub(1) {
        return None;
    }
    if let Some(name) = token.get_name() {
        return Some(name);
    }
    let before = found.map.lookup_token(line, column.checked_sub(1)?)?;
    let is_same_code =
        before.get_src_id() == token.get_src_id() && before.get_src() == token.get_src();
    is_same_code.then(|| before.get_name())?
}

/// The compiler of Dart puts the name of a function on its last character
/// (`try_resolve_closing_name` in Sentry's `symbolic-sourcemapcache`). Only one
/// with braces: `a => a` ends in the name of something else.
fn name_at_the_end<'m>(function: &Function, map: &'m DecodedMap) -> Option<&'m str> {
    let end = function.end;
    let last = find_token(map, end.line, end.column.checked_sub(1)?)?;
    if last.token.get_dst() != (last.line, last.col) {
        return None;
    }
    let after = find_token(map, end.line, end.column);
    if after.is_some_and(|after| after == last) {
        return None;
    }
    last.token.get_name()
}
