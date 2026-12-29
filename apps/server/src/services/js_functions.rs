//! Finds the functions of a JavaScript file, and what each is called.
//!
//! One pass over the tokens with a stack of what is open: no syntax tree and no
//! recursion, so it takes little more memory than the file, and a file nested
//! too deep is refused instead of overflowing the stack.
//!
//! It is not a parser. It tells a block from an object and a regular expression
//! from a division, which is what finding the end of a function takes, and
//! refuses (`None`) what it cannot follow. It does not validate: the files come
//! from a build, and a browser already ran them.
//!
//! The names are those of Sentry's `js-source-scopes`: `Class.method`,
//! `get object.key`, `new Class` for a constructor and the fields of a class,
//! and for a function without a name, what it is assigned to.

use std::borrow::Cow;

/// 0-indexed line and UTF-16 column, as browsers and source maps count them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub line: u32,
    pub column: u32,
}

/// An identifier of the file, whose original name a source map may know. A
/// private one includes its `#`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identifier<'a> {
    pub text: &'a str,
    pub start: Position,
    pub end: Position,
}

/// A piece of a function's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part<'a> {
    Text(Cow<'a, str>),
    Identifier(Identifier<'a>),
}

/// A function, from its first character to after its last. The name is empty
/// when nothing gives it one.
#[derive(Debug, PartialEq, Eq)]
pub struct Function<'a> {
    pub start: Position,
    pub end: Position,
    pub name: Vec<Part<'a>>,
    /// Whether it ends at its `}`, which that of `a => a` does not.
    pub has_braces: bool,
}

/// How deep a file can nest. The deepest of 29,500 files from npm has 163.
const MAX_DEPTH: usize = 500;

/// How many names of objects, keys and classes the name of a function can join.
const MAX_NAMES: usize = 32;

/// Calls `found` with every function of `source`, each after those inside it.
/// `None` when the file cannot be followed to its end, or `found` says so.
pub fn find_functions<'a>(
    source: &'a str,
    found: &mut dyn FnMut(Function<'a>) -> Option<()>,
) -> Option<()> {
    let mut lexer = Lexer::new(source);
    let mut scanner = Scanner {
        found,
        open: Vec::new(),
        functions: Vec::new(),
        last: Token::default(),
        ended: false,
        statement: true,
        members: None,
        arrow_start: None,
        function: None,
        body: None,
    };
    while let Some(token) = lexer.next(!scanner.ended)? {
        scanner.read(token, &mut lexer)?;
    }
    scanner.end_expression()?;
    let finished = scanner.open.is_empty() && scanner.function.is_none() && scanner.body.is_none();
    finished.then_some(())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Kind {
    /// An identifier, or a word read as one.
    #[default]
    Name,
    /// A word that means something to the scanner.
    Keyword,
    /// The name of a property or of a member, whatever word it is.
    Property,
    /// `#name`
    Private,
    Number,
    String,
    Template,
    Regex,
    Punctuator,
}

#[derive(Clone, Copy, Debug, Default)]
struct Token<'a> {
    kind: Kind,
    text: &'a str,
    start: Position,
    end: Position,
    /// Whether a line break comes before it.
    on_new_line: bool,
}

impl<'a> Token<'a> {
    fn is(&self, punctuator: &str) -> bool {
        self.kind == Kind::Punctuator && self.text == punctuator
    }

    fn is_keyword(&self, word: &str) -> bool {
        self.kind == Kind::Keyword && self.text == word
    }

    fn is_word(&self) -> bool {
        matches!(self.kind, Kind::Name | Kind::Keyword)
    }

    fn identifier(&self) -> Part<'a> {
        Part::Identifier(Identifier {
            text: self.text,
            start: self.start,
            end: self.end,
        })
    }

    /// A string or a number the way `js-source-scopes` writes it.
    fn literal(&self) -> Cow<'a, str> {
        match self.kind {
            Kind::String => format!("\"{}\"", &self.text[1..self.text.len() - 1]).into(),
            Kind::Number => match self.text.parse::<f64>() {
                Ok(number) => number.to_string().into(),
                Err(_) => self.text.into(),
            },
            _ => self.text.into(),
        }
    }
}

struct Lexer<'a> {
    source: &'a str,
    /// Where the next token starts, in bytes.
    at: usize,
    /// The position of the byte `counted`, which follows `at`.
    position: Position,
    counted: usize,
}

impl<'a> Lexer<'a> {
    fn new(source: &'a str) -> Self {
        // Browsers drop the byte order mark before they count columns.
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let mut lexer = Self {
            source,
            at: 0,
            position: Position::default(),
            counted: 0,
        };
        if source.starts_with("#!") {
            lexer.skip_line();
        }
        lexer
    }

    fn byte(&self, ahead: usize) -> u8 {
        let bytes = self.source.as_bytes();
        bytes.get(self.at + ahead).copied().unwrap_or(0)
    }

    fn rest(&self) -> &'a str {
        self.source.get(self.at..).unwrap_or_default()
    }

    /// The position of `at`.
    fn position(&mut self) -> Position {
        let mut rest = self.source[self.counted..self.at].chars().peekable();
        while let Some(char) = rest.next() {
            if is_line_break(char) && !(char == '\r' && rest.peek() == Some(&'\n')) {
                self.position.line += 1;
                self.position.column = 0;
            } else {
                self.position.column += char.len_utf16() as u32;
            }
        }
        self.counted = self.at;
        self.position
    }

    fn skip_line(&mut self) {
        let rest = self.rest();
        self.at += rest.find(is_line_break).unwrap_or(rest.len());
    }

    /// Skips spaces and comments, and tells whether they have a line break.
    fn skip_space(&mut self) -> Option<bool> {
        let mut line_break = false;
        loop {
            match self.byte(0) {
                b' ' | b'\t' => self.at += 1,
                b'/' if self.byte(1) == b'/' => self.skip_line(),
                // The comments of HTML, `-->` only where a line starts.
                b'<' if self.rest().starts_with("<!--") => self.skip_line(),
                b'-' if (line_break || self.counted == 0) && self.rest().starts_with("-->") => {
                    self.skip_line();
                }
                b'/' if self.byte(1) == b'*' => {
                    let comment = &self.rest()[2..];
                    let comment = &comment[..comment.find("*/")?];
                    line_break |= comment.contains(is_line_break);
                    self.at += comment.len() + 4;
                }
                b'\n' | b'\r' | 0x0b | 0x0c | 0x80.. => {
                    let char = self.rest().chars().next()?;
                    if !char.is_whitespace() && char != '\u{feff}' {
                        return Some(line_break);
                    }
                    line_break |= is_line_break(char);
                    self.at += char.len_utf8();
                }
                _ => return Some(line_break),
            }
        }
    }

    /// The next token, or `Some(None)` at the end of the file. A `/` starts a
    /// regular expression where an `operand` is due, and divides elsewhere.
    fn next(&mut self, operand: bool) -> Option<Option<Token<'a>>> {
        let on_new_line = self.skip_space()?;
        if self.rest().is_empty() {
            return Some(None);
        }
        let start = self.position();
        let from = self.at;
        let kind = match self.byte(0) {
            b'0'..=b'9' => self.number(),
            b'.' if self.byte(1).is_ascii_digit() => self.number(),
            quote @ (b'"' | b'\'') => self.string(quote)?,
            b'`' => {
                self.at += 1;
                Kind::Template
            }
            b'/' if operand => self.regex()?,
            b'#' => {
                self.at += 1;
                self.word()?;
                Kind::Private
            }
            byte if is_word_byte(byte) => {
                self.word()?;
                match is_keyword(&self.source[from..self.at]) {
                    true => Kind::Keyword,
                    false => Kind::Name,
                }
            }
            _ => {
                self.at += punctuator_length(self.rest())?;
                Kind::Punctuator
            }
        };
        Some(Some(Token {
            kind,
            text: self.source.get(from..self.at)?,
            start,
            end: self.position(),
            on_new_line,
        }))
    }

    /// The letters, digits and escapes (`\u0061`, `\u{61}`) of a word.
    fn word(&mut self) -> Option<()> {
        let from = self.at;
        loop {
            match self.byte(0) {
                b'\\' if self.rest().starts_with("\\u{") => self.at += self.rest().find('}')? + 1,
                b'\\' if self.byte(1) == b'u' => self.at += 2,
                b'\\' => return None,
                // A space of another alphabet ends it too.
                0x80.. => match self.rest().chars().next()? {
                    char if char.is_whitespace() || char == '\u{feff}' => break,
                    char => self.at += char.len_utf8(),
                },
                byte if is_word_byte(byte) => self.at += 1,
                _ => break,
            }
        }
        (self.at > from).then_some(())
    }

    fn number(&mut self) -> Kind {
        let from = self.at;
        let has_exponent = !matches!(self.byte(1), b'x' | b'X');
        loop {
            match self.byte(0) {
                b'+' | b'-' if has_exponent && self.source[from..self.at].ends_with(['e', 'E']) => {
                }
                b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'_' => {}
                // `1..toFixed()`: a number has one point.
                b'.' if !self.source[from..self.at].contains(['.', 'e', 'E', 'x', 'X']) => {}
                _ => return Kind::Number,
            }
            self.at += 1;
        }
    }

    fn string(&mut self, quote: u8) -> Option<Kind> {
        self.at += 1;
        loop {
            match self.char()? {
                '\\' => self.escaped()?,
                '\n' | '\r' => return None,
                char if char == quote as char => return Some(Kind::String),
                _ => {}
            }
        }
    }

    fn regex(&mut self) -> Option<Kind> {
        self.at += 1;
        let mut in_class = false;
        loop {
            match self.char()? {
                '\\' => self.escaped()?,
                '[' => in_class = true,
                ']' => in_class = false,
                '/' if !in_class => break,
                char if is_line_break(char) => return None,
                _ => {}
            }
        }
        while is_word_byte(self.byte(0)) {
            self.char()?;
        }
        Some(Kind::Regex)
    }

    /// Skips the text of a template, up to its end or to the next `${`, and
    /// tells whether it was that.
    fn template(&mut self) -> Option<bool> {
        loop {
            match self.char()? {
                '\\' => self.escaped()?,
                '`' => return Some(false),
                '$' if self.byte(0) == b'{' => {
                    self.at += 1;
                    return Some(true);
                }
                _ => {}
            }
        }
    }

    /// Skips what a backslash escapes, a line break of Windows as one.
    fn escaped(&mut self) -> Option<()> {
        if self.char()? == '\r' && self.byte(0) == b'\n' {
            self.at += 1;
        }
        Some(())
    }

    fn char(&mut self) -> Option<char> {
        let char = self.rest().chars().next()?;
        self.at += char.len_utf8();
        Some(char)
    }
}

fn is_line_break(char: char) -> bool {
    matches!(char, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$' | b'\\' | 0x80..)
}

/// The words that are never a value by themselves, and `this` and the like,
/// which are but name nothing. `let`, `async`, `get`, `static` or `of` are
/// names unless what is around them says otherwise.
fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "await"
            | "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "export"
            | "extends"
            | "false"
            | "finally"
            | "for"
            | "function"
            | "if"
            | "import"
            | "in"
            | "instanceof"
            | "new"
            | "null"
            | "return"
            | "super"
            | "switch"
            | "this"
            | "throw"
            | "true"
            | "try"
            | "typeof"
            | "var"
            | "void"
            | "while"
            | "with"
            | "yield"
    )
}

/// How long the punctuator at the start of `rest` is, the longest there is.
fn punctuator_length(rest: &str) -> Option<usize> {
    const LONG: [&[&str]; 3] = [
        &[">>>="],
        &[
            "...", "===", "!==", "**=", "<<=", ">>=", ">>>", "&&=", "||=", "??=",
        ],
        &[
            "=>", "==", "!=", "<=", ">=", "&&", "||", "??", "?.", "++", "--", "+=", "-=", "*=",
            "/=", "%=", "&=", "|=", "^=", "<<", ">>", "**",
        ],
    ];
    let bytes = rest.as_bytes();
    if !b"{}()[];,<>+-*/%&|^!~?:=.@".contains(bytes.first()?) {
        return None;
    }
    // Most are followed by something else.
    if !bytes
        .get(1)
        .is_some_and(|next| b"=>.&|?+-*<".contains(next))
    {
        return Some(1);
    }
    // `a?.5:b` has no `?.`.
    if rest.starts_with("?.") && bytes.get(2).is_some_and(u8::is_ascii_digit) {
        return Some(1);
    }
    let long = LONG.iter().copied().flatten();
    let long = long.copied().find(|long| rest.starts_with(long));
    Some(long.map_or(1, str::len))
}

/// The member of an object or class that is being read.
#[derive(Clone, Debug, Default)]
struct Member<'a> {
    start: Option<Position>,
    key: Option<Key<'a>>,
    /// `get` or `set`.
    accessor: Option<&'static str>,
    is_static: bool,
    /// Whether its key is behind and the rest is an expression.
    in_value: bool,
}

#[derive(Clone, Debug)]
enum Key<'a> {
    Name(Identifier<'a>),
    Private(Identifier<'a>),
    /// A string, a number or a computed key.
    Other(Cow<'a, str>),
}

impl<'a> Member<'a> {
    fn word(&self) -> Option<&'a str> {
        match self.key {
            Some(Key::Name(name)) => Some(name.text),
            _ => None,
        }
    }

    /// Another key follows, so the word read as one was a modifier.
    fn take_modifier(&mut self) {
        match self.word() {
            Some("get") => self.accessor = Some("get "),
            Some("set") => self.accessor = Some("set "),
            Some("static") => self.is_static = true,
            _ => {}
        }
        self.key = None;
    }

    fn is_constructor(&self) -> bool {
        let quoted = matches!(&self.key, Some(Key::Other(key)) if key == "<\"constructor\">");
        !self.is_static && (quoted || self.word() == Some("constructor"))
    }
}

/// What is open around a token.
#[derive(Debug)]
enum Open<'a> {
    // These end at their closing bracket.
    Block,
    Object(Member<'a>),
    Class {
        /// Whether it is a statement.
        is_statement: bool,
        name: Option<Part<'a>>,
        member: Member<'a>,
    },
    Parentheses {
        /// Where an arrow function starts if these are its parameters.
        start: Position,
        /// Whether a statement follows: `if (…)`.
        before_statement: bool,
    },
    Brackets {
        /// What the brackets are a member of.
        object: Option<Vec<Part<'a>>>,
        is_key: bool,
        /// How many tokens are in them, and the first when it can be a name.
        tokens: usize,
        first: Option<Part<'a>>,
    },
    Template,
    /// The arguments of a decorator, and whether a statement can start after.
    Decorator {
        statement: bool,
    },
    Parameters(FunctionKind),
    Body(FunctionKind),
    // These end with the expression they are in.
    Assignment(Option<Vec<Part<'a>>>),
    /// Between the `?` and the `:`.
    Condition,
    ArrowExpression,
    /// Between `class` and its `{`.
    ClassHead {
        start: Position,
        is_statement: bool,
        name: Option<Part<'a>>,
        extends: bool,
    },
}

impl Open<'_> {
    fn ends_with_expression(&self) -> bool {
        matches!(
            self,
            Open::Assignment(_) | Open::Condition | Open::ArrowExpression | Open::ClassHead { .. }
        )
    }
}

/// What a function is part of, which tells what can follow it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FunctionKind {
    Statement,
    Expression,
    Member,
}

/// A `function` whose parameters have not come yet.
struct FunctionHead<'a> {
    start: Position,
    kind: FunctionKind,
    name: Option<Part<'a>>,
}

struct Scanner<'a, 'f> {
    found: &'f mut dyn FnMut(Function<'a>) -> Option<()>,
    open: Vec<Open<'a>>,
    /// The start and the name of the functions in `open`, `None` for a
    /// constructor: its code belongs to `new Class`, which is the whole class.
    functions: Vec<Option<(Position, Vec<Part<'a>>)>>,
    last: Token<'a>,
    /// Whether an expression can end at the last token.
    ended: bool,
    /// Whether a statement can start after it.
    statement: bool,
    /// What the expression so far reads, when it is a name and its members:
    /// `a.b[c]`.
    members: Option<Vec<Part<'a>>>,
    /// Where an arrow function starts, if a `=>` comes next.
    arrow_start: Option<Position>,
    function: Option<FunctionHead<'a>>,
    /// The function whose body comes next.
    body: Option<FunctionKind>,
}

impl<'a> Scanner<'a, '_> {
    fn read(&mut self, token: Token<'a>, lexer: &mut Lexer<'a>) -> Option<()> {
        if self.open.len() > MAX_DEPTH {
            return None;
        }
        if let Some(kind) = self.body.take() {
            self.open.push(Open::Body(kind));
            self.start_statement();
            self.last = token;
            return token.is("{").then_some(());
        }
        if self.function.is_some() {
            return self.function_head(token);
        }
        if let Some(Open::Brackets { tokens, first, .. }) = self.open.last_mut()
            && !token.is("]")
        {
            *tokens += 1;
            *first = match token.kind {
                Kind::Name => Some(token.identifier()),
                Kind::Number | Kind::String | Kind::Regex => Some(Part::Text(token.literal())),
                Kind::Keyword if matches!(token.text, "null" | "true" | "false") => {
                    Some(Part::Text(token.text.into()))
                }
                _ => None,
            };
        }
        if token.on_new_line && self.member().is_none() {
            self.end_line(&token)?;
        }
        if token.is("@") {
            self.last = token;
            return self.decorator(lexer);
        }
        if self.member().is_some() && self.member_token(token)? {
            self.last = Token {
                kind: Kind::Property,
                ..token
            };
            return Some(());
        }
        // `for await (`: what matters next is the `for`.
        if token.is_keyword("await") && self.last.is_keyword("for") {
            return Some(());
        }
        let is_property = self.last.is(".") || self.last.is("?.");
        match token.kind {
            Kind::Name | Kind::Keyword | Kind::Private if is_property => {
                let object = self.members.take();
                self.end_operand();
                self.members = object.filter(|object| object.len() < 2 * MAX_NAMES);
                if let Some(members) = &mut self.members {
                    members.extend([Part::Text(".".into()), token.identifier()]);
                }
                self.last = Token {
                    kind: Kind::Property,
                    ..token
                };
                return Some(());
            }
            Kind::Name => self.name(token, lexer),
            // `export * as default from`
            Kind::Keyword
                if self.last.kind == Kind::Name
                    && self.last.text == "as"
                    && !token.on_new_line
                    && !matches!(token.text, "in" | "instanceof") =>
            {
                self.end_operand();
            }
            Kind::Keyword => self.keyword(token),
            // `#name in object`
            Kind::Private | Kind::Number | Kind::String | Kind::Regex | Kind::Property => {
                self.end_operand();
            }
            Kind::Template => self.template(lexer)?,
            Kind::Punctuator => self.punctuator(token, lexer)?,
        }
        self.last = token;
        // The rest of a template is read with the token before it.
        self.last.end = lexer.position();
        Some(())
    }

    // ── What the last token leaves behind ───────────────────────────────────

    fn end_operand(&mut self) {
        self.ended = true;
        self.statement = false;
        self.members = None;
        self.arrow_start = None;
    }

    fn start_operand(&mut self) {
        self.end_operand();
        self.ended = false;
    }

    fn start_statement(&mut self) {
        self.start_operand();
        self.statement = true;
    }

    /// After a function, a class or a block.
    fn end_braces(&mut self, is_statement: bool) {
        if is_statement {
            self.start_statement();
        } else {
            self.end_operand();
        }
    }

    // ── Ends without a token of their own ───────────────────────────────────

    /// A line break stands for a `;` where the code would make no sense
    /// without one.
    fn end_line(&mut self, token: &Token<'a>) -> Option<()> {
        if self.last.is_keyword("return") {
            self.start_statement();
            return Some(());
        }
        let goes_on = match token.kind {
            Kind::Punctuator => !matches!(token.text, "{" | "!" | "~" | "++" | "--" | "@"),
            Kind::Keyword => matches!(token.text, "in" | "instanceof"),
            Kind::Template => true,
            _ => false,
        };
        if goes_on || !self.ended || matches!(self.open.last(), Some(Open::ClassHead { .. })) {
            return Some(());
        }
        let around = self.open.iter().rfind(|open| !open.ends_with_expression());
        if let None | Some(Open::Block | Open::Body(_) | Open::Class { .. }) = around {
            self.end_statement()?;
        }
        Some(())
    }

    fn end_statement(&mut self) -> Option<()> {
        self.end_expression()?;
        self.next_member();
        self.start_statement();
        Some(())
    }

    fn end_expression(&mut self) -> Option<()> {
        while let Some(open) = self.open.pop_if(|open| open.ends_with_expression()) {
            match open {
                Open::ArrowExpression => self.end_function(self.last.end, false)?,
                Open::ClassHead { .. } => return None,
                _ => {}
            }
        }
        Some(())
    }

    fn end_function(&mut self, end: Position, has_braces: bool) -> Option<()> {
        match self.functions.pop()? {
            Some((start, name)) => (self.found)(Function {
                start,
                end,
                name,
                has_braces,
            }),
            None => Some(()),
        }
    }

    // ── Members of objects and classes ──────────────────────────────────────

    /// The member around the token, unless it is in the value of one.
    fn member(&mut self) -> Option<&mut Member<'a>> {
        match self.open.last_mut()? {
            Open::Object(member) | Open::Class { member, .. } if !member.in_value => Some(member),
            _ => None,
        }
    }

    fn next_member(&mut self) {
        if let Some(Open::Object(member) | Open::Class { member, .. }) = self.open.last_mut() {
            *member = Member::default();
        }
    }

    /// Reads a token of a key or its modifiers. `false` for any other, which
    /// means there what it does everywhere.
    fn member_token(&mut self, token: Token<'a>) -> Option<bool> {
        let in_class = matches!(self.open.last(), Some(Open::Class { .. }));
        let member = self.member()?;
        let is_key = !matches!(token.kind, Kind::Punctuator) || matches!(token.text, "[" | "*");
        if is_key {
            let is_modifier = match member.word() {
                Some("get" | "set") => token.text != "*",
                word => matches!(word, Some("static" | "accessor")),
            };
            if in_class && token.on_new_line && member.key.is_some() && !is_modifier {
                *member = Member::default();
            }
            member.start.get_or_insert(token.start);
            member.take_modifier();
        }
        let identifier = Identifier {
            text: token.text,
            start: token.start,
            end: token.end,
        };
        match token.kind {
            Kind::Name | Kind::Keyword => member.key = Some(Key::Name(identifier)),
            Kind::Private => member.key = Some(Key::Private(identifier)),
            Kind::String | Kind::Number => {
                member.key = Some(Key::Other(format!("<{}>", token.literal()).into()));
            }
            Kind::Punctuator => match token.text {
                "*" => {}
                "[" => {
                    self.open.push(Open::Brackets {
                        object: None,
                        is_key: true,
                        tokens: 0,
                        first: None,
                    });
                    self.start_operand();
                }
                "(" => {
                    let member = member.clone();
                    let start = member.start?;
                    self.functions
                        .push(match in_class && member.is_constructor() {
                            true => None,
                            false => Some((start, self.name_of(None, Some(&member)))),
                        });
                    self.open.push(Open::Parameters(FunctionKind::Member));
                    self.start_operand();
                }
                ":" | "=" => {
                    member.in_value = true;
                    // `{ a = 1 } = b`: the default of a variable, not a key.
                    if token.text == "=" {
                        member.key = None;
                    }
                    self.start_operand();
                }
                "..." => {
                    member.in_value = true;
                    self.start_operand();
                }
                "{" if in_class && member.word() == Some("static") => {
                    self.open.push(Open::Block);
                    self.start_statement();
                }
                "}" | "," | ";" => return Some(false),
                _ => return None,
            },
            Kind::Template | Kind::Regex | Kind::Property => return None,
        }
        Some(true)
    }

    // ── Tokens of an expression or a statement ──────────────────────────────

    fn name(&mut self, token: Token<'a>, lexer: &Lexer<'a>) {
        if let Some(Open::ClassHead {
            name: name @ None,
            extends: false,
            ..
        }) = self.open.last_mut()
        {
            *name = Some(token.identifier());
            return;
        }
        // `for (a of /b/)`, but not `for (async of => {};;)`.
        let in_header = matches!(
            self.open.last(),
            Some(Open::Parentheses {
                before_statement: true,
                ..
            })
        );
        if token.text == "of"
            && self.ended
            && (in_header || !token.on_new_line)
            && !lexer.rest().trim_start().starts_with("=>")
        {
            return self.start_operand();
        }
        // The label of a `break`, which nothing can follow.
        if (self.last.is_keyword("break") || self.last.is_keyword("continue")) && !token.on_new_line
        {
            return self.start_statement();
        }
        // `let [a] = b` is not a member of `let`.
        if token.text == "let" && (self.statement || self.last.is("(")) {
            return self.start_operand();
        }
        let start = self.start_with_async(&token);
        let statement = self.statement;
        self.end_operand();
        // `async function` is a statement where `function` is.
        self.statement = statement && token.text == "async";
        self.arrow_start = Some(start);
        self.members = Some(vec![token.identifier()]);
    }

    /// Where a function that starts at `token` does, with its `async`.
    fn start_with_async(&self, token: &Token<'a>) -> Position {
        let is_async = self.last.kind == Kind::Name && self.last.text == "async";
        match is_async && !token.on_new_line {
            true => self.last.start,
            false => token.start,
        }
    }

    fn keyword(&mut self, token: Token<'a>) {
        match token.text {
            "function" => {
                let kind = match self.statement {
                    true => FunctionKind::Statement,
                    false => FunctionKind::Expression,
                };
                self.function = Some(FunctionHead {
                    start: self.start_with_async(&token),
                    kind,
                    name: None,
                });
                self.start_operand();
            }
            "class" => {
                self.open.push(Open::ClassHead {
                    start: token.start,
                    is_statement: self.statement,
                    name: None,
                    extends: false,
                });
                self.start_operand();
            }
            "extends" => {
                if let Some(Open::ClassHead { extends, .. }) = self.open.last_mut() {
                    *extends = true;
                }
                self.start_operand();
            }
            "this" => {
                self.end_operand();
                self.members = Some(vec![Part::Text("this".into())]);
            }
            "false" | "null" | "super" | "true" => {
                self.end_operand();
            }
            "break" | "catch" | "continue" | "debugger" | "default" | "do" | "else" | "export"
            | "finally" | "for" | "if" | "switch" | "try" | "while" | "with" => {
                self.start_statement()
            }
            _ => self.start_operand(),
        }
    }

    /// What follows an `@`: `a.b(c)` or `(a)`. It leaves everything as it was
    /// for the class or the member after it.
    fn decorator(&mut self, lexer: &mut Lexer<'a>) -> Option<()> {
        if self.member().is_some() {
            self.next_member();
        }
        lexer.skip_space()?;
        if lexer.byte(0) != b'(' {
            loop {
                let name = lexer.next(false)??;
                if !name.is_word() && name.kind != Kind::Private {
                    return None;
                }
                lexer.skip_space()?;
                if lexer.byte(0) != b'.' {
                    break;
                }
                lexer.at += 1;
            }
        }
        if lexer.byte(0) == b'(' {
            lexer.at += 1;
            let statement = self.statement;
            self.open.push(Open::Decorator { statement });
            self.start_operand();
        }
        Some(())
    }

    /// The name, the `*` and the `(` after a `function`.
    fn function_head(&mut self, token: Token<'a>) -> Option<()> {
        let head = self.function.as_mut()?;
        if token.is_word() && head.name.is_none() {
            head.name = Some(token.identifier());
        } else if token.is("(") {
            let head = self.function.take()?;
            let name = self.name_of(head.name, None);
            self.functions.push(Some((head.start, name)));
            self.open.push(Open::Parameters(head.kind));
            self.start_operand();
        } else if !token.is("*") {
            return None;
        }
        self.last = token;
        Some(())
    }

    fn template(&mut self, lexer: &mut Lexer<'a>) -> Option<()> {
        if lexer.template()? {
            self.open.push(Open::Template);
            self.start_operand();
        } else {
            self.end_operand();
        }
        Some(())
    }

    fn punctuator(&mut self, token: Token<'a>, lexer: &mut Lexer<'a>) -> Option<()> {
        match token.text {
            "(" => {
                let last = &self.last;
                let before_statement = last.kind == Kind::Keyword
                    && matches!(
                        last.text,
                        "catch" | "for" | "if" | "switch" | "while" | "with"
                    );
                self.open.push(Open::Parentheses {
                    start: self.start_with_async(&token),
                    before_statement,
                });
                self.start_operand();
            }
            "[" => {
                let object = self.members.take();
                self.open.push(Open::Brackets {
                    object,
                    is_key: false,
                    tokens: 0,
                    first: None,
                });
                self.start_operand();
            }
            "{" => self.open_brace()?,
            ")" => {
                self.end_expression()?;
                match self.open.pop()? {
                    Open::Parameters(kind) => self.body = Some(kind),
                    Open::Decorator { statement } => {
                        self.start_operand();
                        self.statement = statement;
                    }
                    Open::Parentheses {
                        before_statement: true,
                        ..
                    } => self.start_statement(),
                    Open::Parentheses { start, .. } => {
                        self.end_operand();
                        self.arrow_start = Some(start);
                    }
                    _ => return None,
                }
            }
            "]" => self.close_bracket()?,
            "}" => self.close_brace(&token, lexer)?,
            ";" => self.end_statement()?,
            "," => {
                self.end_expression()?;
                self.next_member();
                self.start_operand();
            }
            "?" => {
                self.open.push(Open::Condition);
                self.start_operand();
            }
            ":" => {
                while let Some(open) = self
                    .open
                    .pop_if(|open| matches!(open, Open::Assignment(_) | Open::ArrowExpression))
                {
                    if let Open::ArrowExpression = open {
                        self.end_function(self.last.end, false)?;
                    }
                }
                match self.open.pop_if(|open| matches!(open, Open::Condition)) {
                    Some(_) => self.start_operand(),
                    // After a label or a `case`.
                    None => self.start_statement(),
                }
            }
            "=>" => {
                let start = self.arrow_start?;
                let name = self.name_of(None, None);
                self.functions.push(Some((start, name)));
                self.start_operand();
                lexer.skip_space()?;
                if lexer.byte(0) == b'{' {
                    self.body = Some(FunctionKind::Expression);
                } else {
                    self.open.push(Open::ArrowExpression);
                }
            }
            "." => {
                let object = self.members.take();
                self.start_operand();
                self.members = object;
            }
            "++" | "--" => {
                let ended = self.ended;
                self.start_operand();
                self.ended = ended;
            }
            "==" | "===" | "!=" | "!==" | "<=" | ">=" => self.start_operand(),
            operator if operator.ends_with('=') => {
                let target = self.members.take();
                let in_parameters = matches!(self.open.last(), Some(Open::Parameters(_)));
                let target = target.filter(|_| !in_parameters);
                self.open.push(Open::Assignment(target));
                self.start_operand();
            }
            _ => self.start_operand(),
        }
        Some(())
    }

    fn open_brace(&mut self) -> Option<()> {
        // `extends` comes before an expression, which can have braces.
        let is_class = matches!(self.open.last(), Some(Open::ClassHead { extends, .. }) if self.ended || !extends);
        if is_class {
            let Open::ClassHead {
                start,
                is_statement,
                name,
                ..
            } = self.open.pop()?
            else {
                return None;
            };
            let mut full = match is_statement {
                true => Vec::new(),
                false => self.name_of(None, None),
            };
            if let Some(name) = &name {
                if !full.is_empty() {
                    full.push(Part::Text(".".into()));
                }
                full.push(name.clone());
            }
            if !full.is_empty() {
                full.insert(0, Part::Text("new ".into()));
            }
            self.functions.push(Some((start, full)));
            self.open.push(Open::Class {
                is_statement,
                name,
                member: Member::default(),
            });
            self.start_operand();
        } else if self.statement
            && !self.last.is_keyword("default")
            && !self.last.is_keyword("export")
        {
            self.open.push(Open::Block);
            self.start_statement();
        } else {
            self.open.push(Open::Object(Member::default()));
            self.start_operand();
        }
        Some(())
    }

    fn close_brace(&mut self, token: &Token<'a>, lexer: &mut Lexer<'a>) -> Option<()> {
        self.end_expression()?;
        match self.open.pop()? {
            Open::Block => {
                // The `static { … }` of a class.
                self.next_member();
                self.start_statement();
            }
            Open::Object(_) => self.end_operand(),
            Open::Class { is_statement, .. } => {
                self.end_function(token.end, true)?;
                self.end_braces(is_statement);
            }
            Open::Body(kind) => {
                self.end_function(token.end, true)?;
                match kind {
                    FunctionKind::Member => {
                        self.next_member();
                        self.start_operand();
                    }
                    kind => self.end_braces(kind == FunctionKind::Statement),
                }
            }
            Open::Template => self.template(lexer)?,
            _ => return None,
        }
        Some(())
    }

    fn close_bracket(&mut self) -> Option<()> {
        self.end_expression()?;
        let Open::Brackets {
            object,
            is_key,
            tokens,
            first,
        } = self.open.pop()?
        else {
            return None;
        };
        self.end_operand();
        if is_key {
            self.member()?.key = Some(Key::Other("<computed>".into()));
        } else if let Some(mut members) = object.filter(|object| object.len() < 2 * MAX_NAMES) {
            members.push(Part::Text("[".into()));
            members.push(match first.filter(|_| tokens == 1) {
                Some(key) => key,
                None => Part::Text("<computed>".into()),
            });
            members.push(Part::Text("]".into()));
            self.members = Some(members);
        }
        Some(())
    }

    // ── Names ───────────────────────────────────────────────────────────────

    /// What a function that starts here is called: its `own` name or that of
    /// the `member` it is, after the classes, keys and variables it is assigned
    /// to, up to the function around it.
    fn name_of(&self, own: Option<Part<'a>>, member: Option<&Member<'a>>) -> Vec<Part<'a>> {
        // From the function outwards.
        let mut names: Vec<Vec<Part<'a>>> = Vec::new();
        let mut in_object = false;
        let mut around = self.open.iter().rev();
        if let Some(member) = member {
            names.extend(member.key.as_ref().map(Key::part).map(|key| vec![key]));
            in_object = matches!(around.clone().next(), Some(Open::Object(_)));
        }
        // The key of the member itself is there already.
        if in_object {
            around.next();
        }
        for open in around {
            match open {
                Open::Parameters(_) | Open::Body(_) | Open::ArrowExpression => break,
                Open::Object(object) => {
                    in_object = true;
                    if let Some(Key::Name(key)) = object.key {
                        names.push(vec![Part::Identifier(key)]);
                    }
                }
                Open::Class {
                    is_statement,
                    name: Some(name),
                    ..
                } => {
                    names.push(vec![name.clone()]);
                    if *is_statement {
                        in_object = false;
                        break;
                    }
                }
                Open::Assignment(Some(target)) => {
                    names.push(target.clone());
                    in_object = false;
                    break;
                }
                _ => {}
            }
            if names.len() > MAX_NAMES {
                return Vec::new();
            }
        }
        if let Some(own) = own {
            // It takes the place of the closest name: `a.b = function c() {}`
            // is `a.c`.
            match names.first_mut() {
                Some(closest) => {
                    let is_computed = closest.pop() == Some(Part::Text("]".into()));
                    if is_computed {
                        closest.truncate(closest.len().saturating_sub(2));
                        closest.push(Part::Text(".".into()));
                    }
                    closest.push(own);
                }
                None => names.push(vec![own]),
            }
        }
        let accessor = member.and_then(|member| member.accessor);
        let is_bare_accessor = accessor.is_some() && names.len() == 1;
        if in_object && !names.is_empty() && !is_bare_accessor {
            names.push(vec![Part::Text("<object>".into())]);
        }
        let mut full = Vec::from_iter(accessor.map(|accessor| Part::Text(accessor.into())));
        for (index, name) in names.into_iter().rev().enumerate() {
            if index > 0 {
                full.push(Part::Text(".".into()));
            }
            full.extend(name);
        }
        full
    }
}

impl<'a> Key<'a> {
    fn part(&self) -> Part<'a> {
        match self {
            Key::Name(name) | Key::Private(name) => Part::Identifier(*name),
            Key::Other(text) => Part::Text(text.clone()),
        }
    }
}
