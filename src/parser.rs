//! Tokenization and iterative reading of Lisp syntax and quoted data.

use super::{LispContext, LispExp, Location, SourceMap};
use std::collections::HashMap;
use std::sync::Arc;

/// Default limit on the containers and prefixes open at once while reading;
/// [`LispContext::read_depth_limit`] and [`Parser::with_max_depth`] change it.
pub(crate) const MAX_READ_DEPTH: usize = 256;

/// Character lookahead with the line and column of the next character.
struct Source<'source> {
    chars: std::iter::Peekable<std::str::Chars<'source>>,
    line: u32,
    column: u32,
}

impl<'source> Source<'source> {
    fn new(text: &'source str, first_line: u32) -> Self {
        Self {
            chars: text.chars().peekable(),
            line: first_line,
            column: 1,
        }
    }

    fn peek(&mut self) -> Option<&char> {
        self.chars.peek()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.chars.next()?;
        if c == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(c)
    }
}

/// Source-map destination and source name for located forms.
struct Located {
    map: Arc<SourceMap>,
    file: Arc<str>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Token {
    Uninitialized,
    Void,
    LParen,
    RParen,
    LSquared,
    RSquared,
    LBracket,
    RBracket,
    Quote,
    /// `#'`: reads the next expression as `(function EXP)`.
    SharpQuote,
    BackQuote,
    Comma,
    CommaAt,
    Dot,
    Number(f64),
    String(String),
    Symbol(String),
}

enum ParserLexerState {
    Default,
    InComment,
    InSymbol,
    InString,
    InStringSlash,
    InNumber,
    InNumberSignStart,
    InNumberAfterDot,
    InNumberExponent,
    InDotStart,
}

/// Lexical or structural reader failure.
///
/// `VoidExp` is the clean end of the text: nothing more to read. Text that
/// stops inside an expression gives an error for which
/// [`ParserError::is_incomplete`] is true, so a REPL can ask for more input.
/// New variants may be added; match with a fallback arm.
#[derive(Debug, PartialEq)]
#[non_exhaustive]
pub enum ParserError {
    /// A closing `)` has no matching opening `(`.
    UnbalancedRParen,
    /// A closing `]` has no matching opening `[`.
    UnbalancedRSquared,
    /// A closing `}` has no matching opening `{`.
    UnbalancedRBracket,
    /// The contained token cannot be read as a number.
    NumberParseError(String),
    /// Invalid character in a numeric token; retained for compatibility.
    NumberInvadidChar(char),
    /// Input ended inside a string or a string escape.
    UnclosedString,
    /// The text ended, possibly after whitespace and comments, before any
    /// further expression began.
    VoidExp,
    /// The text ended after a reader prefix (`'`, `#'`, a backquote, `,` or
    /// `,@`) that has no expression after it.
    DanglingPrefix,
    /// Input ended before a list was closed.
    UnclosedList,
    /// Input ended before a vector was closed.
    UnclosedVector,
    /// Input ended before a map was closed.
    UnclosedMap,
    /// A map key is neither a symbol nor a string.
    InvalidMapKey,
    /// A map closes with a key that has no value.
    MapKeyMissingValue,
    /// The contained token is not valid at the current reader position.
    UnexpectedToken(String),
    /// A dotted list has a missing or additional tail expression or closing delimiter.
    MalformedDottedList,
    /// Reading would exceed the limit on nested reader frames, 256 unless the
    /// parser was built with [`Parser::with_max_depth`].
    TooDeep,
}

impl ParserError {
    /// Whether the text ended inside an expression, so that more text could
    /// complete it: an unclosed list, vector, map or string, or a prefix
    /// with nothing after it. The clean end of the text is `VoidExp`.
    pub fn is_incomplete(&self) -> bool {
        matches!(
            self,
            Self::UnclosedList
                | Self::UnclosedVector
                | Self::UnclosedMap
                | Self::UnclosedString
                | Self::DanglingPrefix
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
/// Quote keeps descendant lists as data; unquote restores code inside a template.
enum Mode {
    Code,
    Data,
    Template,
}

enum Tail<T: LispContext> {
    Proper,
    Missing,
    Value(LispExp<T>),
}

enum Kind<T: LispContext> {
    List {
        items: Vec<LispExp<T>>,
        tail: Tail<T>,
        opened: Option<(u32, u32)>,
    },
    Vector(Vec<LispExp<T>>),
    Map {
        items: HashMap<String, LispExp<T>>,
        key: Option<String>,
    },
    Prefix(&'static str),
}

struct ReadFrame<T: LispContext> {
    mode: Mode,
    kind: Kind<T>,
}

impl<T: LispContext> ReadFrame<T> {
    fn child_mode(&self) -> Mode {
        if self.mode == Mode::Data {
            return Mode::Data;
        }

        let head = match &self.kind {
            Kind::List { items, .. } => match items.first() {
                Some(LispExp::Symbol(name)) => Some(name.as_str()),
                _ => None,
            },
            Kind::Prefix(name) => Some(*name),
            _ => None,
        };

        match head {
            Some("quote") if self.mode == Mode::Code => Mode::Data,
            Some("backquote") => Mode::Template,
            Some("unquote") | Some("unquote-splicing") => Mode::Code,
            _ => self.mode,
        }
    }

    fn eof_error(&self) -> ParserError {
        match &self.kind {
            Kind::List {
                tail: Tail::Missing,
                ..
            } => ParserError::UnexpectedToken(".".into()),

            Kind::List {
                tail: Tail::Value(_),
                ..
            } => ParserError::MalformedDottedList,

            Kind::List { .. } => ParserError::UnclosedList,
            Kind::Vector(_) => ParserError::UnclosedVector,
            Kind::Map { .. } => ParserError::UnclosedMap,
            Kind::Prefix(_) => ParserError::DanglingPrefix,
        }
    }
}

/// A stateful reader over borrowed Lisp source.
///
/// Call [`Self::next`] repeatedly to read successive expressions. Ordinary code
/// lists become [`LispExp::Form`] nodes; quoted lists and dotted lists become
/// cons data. No evaluation fuel is charged while reading.
pub struct Parser<'source> {
    source: Source<'source>,
    token: String,
    current_token: Token,
    parens_stack: Vec<Token>,
    lexer_state: ParserLexerState,
    /// Optional source-map recording and source name.
    located: Option<Located>,
    /// Position just after the current token; updated only while recording locations.
    current_end: (u32, u32),
    /// Mode of a top-level expression: code, or data for [`Self::for_data`].
    root_mode: Mode,
    /// Containers and prefixes that may be open at once; see [`Self::with_max_depth`].
    max_depth: usize,
}

/// Convert syntax forms to proper data lists without recursive traversal.
///
/// Visit vector and map contents, preserving those container types.
/// Other values, including existing cons lists, are cloned unchanged.
pub fn form_to_data<T: LispContext>(exp: &LispExp<T>) -> LispExp<T> {
    enum Task<'a, T: LispContext> {
        Visit(&'a LispExp<T>),
        FinishList(usize),
        FinishVector(usize),
        FinishMap(Vec<String>),
    }

    if !matches!(exp, LispExp::Form(_) | LispExp::Vector(_) | LispExp::Map(_)) {
        return exp.clone();
    }

    let mut pending = vec![Task::Visit(exp)];
    let mut converted = Vec::new();

    while let Some(task) = pending.pop() {
        match task {
            Task::Visit(value) => match value {
                LispExp::Form(items) => {
                    pending.push(Task::FinishList(items.len()));
                    pending.extend(items.iter().rev().map(Task::Visit));
                }

                LispExp::Vector(items) => {
                    pending.push(Task::FinishVector(items.len()));
                    pending.extend(items.iter().rev().map(Task::Visit));
                }

                LispExp::Map(items) => {
                    let (keys, values): (Vec<_>, Vec<_>) = items
                        .iter()
                        .map(|(key, value)| (key.clone(), value))
                        .unzip();

                    pending.push(Task::FinishMap(keys));
                    pending.extend(values.into_iter().rev().map(Task::Visit));
                }

                other => converted.push(other.clone()),
            },

            Task::FinishList(count) => {
                let items = converted.split_off(converted.len() - count);
                converted.push(LispExp::proper_list(items));
            }

            Task::FinishVector(count) => {
                let items = converted.split_off(converted.len() - count);
                converted.push(LispExp::vec(items));
            }

            Task::FinishMap(keys) => {
                let values = converted.split_off(converted.len() - keys.len());
                converted.push(LispExp::map(keys.into_iter().zip(values).collect()));
            }
        }
    }

    converted.pop().expect("conversion produces one root value")
}

/// Whether `name`, written alone, reads back as the symbol with that name.
///
/// Runs the lexer only, so checking a name does not intern it.
pub(crate) fn reads_as_symbol(name: &str) -> bool {
    let mut parser = Parser::new(name);
    matches!(parser.next_token(), Ok(Some(Token::Symbol(read))) if read == name)
        && matches!(parser.next_token(), Ok(None))
}

/// The number `text` spells, when the reader would read it as one number.
///
/// Runs the lexer only, so it shares the reader's grammar: finite values
/// only, and nothing but whitespace around the number. A `;` would start a
/// comment for the reader, but here it is other text.
pub(crate) fn read_number(text: &str) -> Option<f64> {
    if text.contains(';') {
        return None;
    }
    let mut parser = Parser::new(text);
    match (parser.next_token(), parser.next_token()) {
        (Ok(Some(Token::Number(number))), Ok(None)) => Some(number),
        _ => None,
    }
}

impl<'source> Parser<'source> {
    /// Create a reader without source-location tracking.
    pub fn new(source: &'source str) -> Self {
        Self {
            source: Source::new(source, 1),
            token: String::new(),
            current_token: Token::Uninitialized,
            parens_stack: Vec::new(),
            lexer_state: ParserLexerState::Default,
            located: None,
            current_end: (1, 1),
            root_mode: Mode::Code,
            max_depth: MAX_READ_DEPTH,
        }
    }

    /// Set how many containers and prefixes may be open at once, 256 by
    /// default; one more is [`ParserError::TooDeep`]. The reader keeps its
    /// frames on the heap, so a larger limit costs memory, not native stack.
    /// The primitives that read text (`read`, `eval-string`) take the limit
    /// from [`LispContext::read_depth_limit`].
    pub fn with_max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }

    /// Create a reader that returns data: every list becomes cons data, as if
    /// the whole input were quoted, and no [`LispExp::Form`] is produced.
    pub fn for_data(source: &'source str) -> Self {
        let mut parser = Self::new(source);
        parser.root_mode = Mode::Data;
        parser
    }

    /// Create a parser that records list locations in `map` under `file`.
    ///
    /// `first_line` is the starting line number, normally 1. Use 0 when a caller
    /// prefixes the input with one synthetic line to preserve original numbering.
    pub fn with_source_map(
        source: &'source str,
        map: Arc<SourceMap>,
        file: &str,
        first_line: u32,
    ) -> Self {
        let mut parser = Self::new(source);
        parser.source = Source::new(source, first_line);
        parser.located = Some(Located {
            map,
            file: file.into(),
        });
        parser
    }

    /// Discard cached state belonging to a failed expression.
    #[cold]
    fn reset_after_error(&mut self) {
        self.token.clear();
        self.lexer_state = ParserLexerState::Default;
        self.current_token = Token::Uninitialized;
        self.parens_stack.clear();
    }

    /// Consume the remainder of a malformed numeric token. Keep its delimiter
    /// available to the normal lexer, including a following comment marker.
    #[cold]
    fn discard_numeric_tail(&mut self) {
        while let Some(&c) = self.source.peek() {
            if matches!(
                c,
                ' ' | '\t'
                    | '\n'
                    | '\r'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | ';'
                    | '"'
                    | '\''
                    | '`'
                    | ','
            ) {
                break;
            }
            self.source.next();
        }
    }

    /// An incomplete exponent remains a symbol; an overflowing number is invalid.
    fn finish_exponent(&mut self) -> Result<Token, ParserError> {
        let token = std::mem::take(&mut self.token);
        match token.parse::<f64>() {
            Ok(number) if number.is_finite() => Ok(Token::Number(number)),
            Ok(_) => Err(ParserError::NumberParseError(token)),
            Err(_) => Ok(Token::Symbol(token)),
        }
    }

    pub(super) fn next_token(&mut self) -> Result<Option<Token>, ParserError> {
        match self.lex_next_token() {
            Ok(token) => Ok(token),
            Err(err) => {
                match &err {
                    ParserError::NumberParseError(_) => self.discard_numeric_tail(),
                    ParserError::UnbalancedRParen
                    | ParserError::UnbalancedRSquared
                    | ParserError::UnbalancedRBracket => {
                        // These branches detected, but did not consume, the delimiter.
                        self.source.next();
                    }
                    _ => {}
                }
                self.reset_after_error();
                Err(err)
            }
        }
    }

    fn lex_next_token(&mut self) -> Result<Option<Token>, ParserError> {
        while let Some(c) = self.source.peek() {
            match self.lexer_state {
                ParserLexerState::Default => match c {
                    ';' => {
                        self.lexer_state = ParserLexerState::InComment;
                    }
                    '\'' => {
                        self.source.next();
                        return Ok(Some(Token::Quote));
                    }
                    '`' => {
                        self.source.next();
                        return Ok(Some(Token::BackQuote));
                    }
                    ',' => {
                        self.source.next();
                        if self.source.peek() == Some(&'@') {
                            self.source.next();
                            return Ok(Some(Token::CommaAt));
                        }
                        return Ok(Some(Token::Comma));
                    }
                    '(' => {
                        self.parens_stack.push(Token::LParen);
                        self.source.next();
                        return Ok(Some(Token::LParen));
                    }
                    ')' => {
                        if Some(Token::LParen) == self.parens_stack.pop() {
                            self.source.next();
                            return Ok(Some(Token::RParen));
                        } else {
                            return Err(ParserError::UnbalancedRParen);
                        }
                    }
                    '[' => {
                        self.parens_stack.push(Token::LSquared);
                        self.source.next();
                        return Ok(Some(Token::LSquared));
                    }
                    ']' => {
                        if Some(Token::LSquared) == self.parens_stack.pop() {
                            self.source.next();
                            return Ok(Some(Token::RSquared));
                        } else {
                            return Err(ParserError::UnbalancedRSquared);
                        }
                    }
                    '{' => {
                        self.parens_stack.push(Token::LBracket);
                        self.source.next();
                        return Ok(Some(Token::LBracket));
                    }
                    '}' => {
                        if Some(Token::LBracket) == self.parens_stack.pop() {
                            self.source.next();
                            return Ok(Some(Token::RBracket));
                        } else {
                            return Err(ParserError::UnbalancedRBracket);
                        }
                    }
                    ' ' | '\t' | '\n' | '\r' => {}
                    '"' => {
                        self.lexer_state = ParserLexerState::InString;
                    }
                    '+' | '-' => {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InNumberSignStart;
                    }
                    '0'..='9' => {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InNumber;
                    }
                    '.' => {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InDotStart;
                    }
                    _ => {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InSymbol;
                    }
                },
                ParserLexerState::InComment => match c {
                    '\n' => {
                        self.lexer_state = ParserLexerState::Default;
                    }
                    _ => {}
                },
                ParserLexerState::InSymbol => match c {
                    ';' => {
                        let mut token_string = String::new();
                        core::mem::swap(&mut token_string, &mut self.token);
                        self.lexer_state = ParserLexerState::InComment;
                        self.source.next();
                        return Ok(Some(Token::Symbol(token_string)));
                    }
                    ' ' | '\t' | '\n' | '\r' => {
                        let mut token_string = String::new();
                        core::mem::swap(&mut token_string, &mut self.token);
                        self.lexer_state = ParserLexerState::Default;
                        self.source.next();
                        return Ok(Some(Token::Symbol(token_string)));
                    }
                    '\'' if self.token == "#" => {
                        // A lone # before a quote is the #' prefix, not a symbol.
                        self.token.clear();
                        self.lexer_state = ParserLexerState::Default;
                        self.source.next();
                        return Ok(Some(Token::SharpQuote));
                    }
                    '(' | '[' | '{' | ')' | ']' | '}' | '"' | '\'' | '`' | ',' => {
                        let mut token_string = String::new();
                        core::mem::swap(&mut token_string, &mut self.token);
                        self.lexer_state = ParserLexerState::Default;
                        return Ok(Some(Token::Symbol(token_string)));
                    }
                    _ => {
                        self.token.push(*c);
                    }
                },
                ParserLexerState::InString => match c {
                    '"' => {
                        let mut token_string = String::new();
                        core::mem::swap(&mut token_string, &mut self.token);
                        self.lexer_state = ParserLexerState::Default;
                        self.source.next();
                        return Ok(Some(Token::String(token_string)));
                    }
                    '\\' => {
                        self.lexer_state = ParserLexerState::InStringSlash;
                    }
                    _ => {
                        self.token.push(*c);
                    }
                },
                // Decode named escapes; preserve other backslashes for downstream regex parsers.
                ParserLexerState::InStringSlash => match c {
                    '"' | '\\' => {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InString;
                    }
                    'n' => {
                        self.token.push('\n');
                        self.lexer_state = ParserLexerState::InString;
                    }
                    't' => {
                        self.token.push('\t');
                        self.lexer_state = ParserLexerState::InString;
                    }
                    'r' => {
                        self.token.push('\r');
                        self.lexer_state = ParserLexerState::InString;
                    }
                    'e' => {
                        self.token.push('\u{1b}');
                        self.lexer_state = ParserLexerState::InString;
                    }
                    '0' => {
                        self.token.push('\0');
                        self.lexer_state = ParserLexerState::InString;
                    }
                    _ => {
                        self.token.push('\\');
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InString;
                    }
                },
                ParserLexerState::InNumber => match c {
                    ';' => {
                        let mut token_string = String::new();
                        core::mem::swap(&mut token_string, &mut self.token);
                        if let Some(number) =
                            token_string.parse::<f64>().ok().filter(|n| n.is_finite())
                        {
                            self.lexer_state = ParserLexerState::InComment;
                            return Ok(Some(Token::Number(number)));
                        } else {
                            return Err(ParserError::NumberParseError(token_string));
                        }
                    }
                    '0'..='9' => {
                        self.token.push(*c);
                    }
                    'e' | 'E' => {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InNumberExponent;
                    }
                    '.' => {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InNumberAfterDot;
                    }
                    '(' | '[' | '{' | ')' | ']' | '}' => {
                        let mut token_string = String::new();
                        core::mem::swap(&mut token_string, &mut self.token);
                        if let Some(number) =
                            token_string.parse::<f64>().ok().filter(|n| n.is_finite())
                        {
                            self.lexer_state = ParserLexerState::Default;
                            return Ok(Some(Token::Number(number)));
                        } else {
                            return Err(ParserError::NumberParseError(token_string));
                        }
                    }
                    ' ' | '\t' | '\n' | '\r' => {
                        let mut token_string = String::new();
                        core::mem::swap(&mut token_string, &mut self.token);
                        if let Some(number) =
                            token_string.parse::<f64>().ok().filter(|n| n.is_finite())
                        {
                            self.lexer_state = ParserLexerState::Default;
                            self.source.next();
                            return Ok(Some(Token::Number(number)));
                        } else {
                            return Err(ParserError::NumberParseError(token_string));
                        }
                    }
                    _ => {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InSymbol;
                    }
                },
                ParserLexerState::InNumberSignStart => match c {
                    ';' => {
                        let mut token_string = String::new();
                        core::mem::swap(&mut token_string, &mut self.token);
                        self.lexer_state = ParserLexerState::InComment;
                        return Ok(Some(Token::Symbol(token_string)));
                    }
                    '0'..='9' => {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InNumber;
                    }
                    '.' => {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InNumberAfterDot;
                    }
                    '(' | '[' | '{' | ')' | ']' | '}' => {
                        let mut token_string = String::new();
                        core::mem::swap(&mut token_string, &mut self.token);
                        self.lexer_state = ParserLexerState::Default;
                        return Ok(Some(Token::Symbol(token_string)));
                    }
                    ' ' | '\t' | '\n' | '\r' => {
                        let mut token_string = String::new();
                        core::mem::swap(&mut token_string, &mut self.token);
                        self.lexer_state = ParserLexerState::Default;
                        return Ok(Some(Token::Symbol(token_string)));
                    }
                    _ => {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InSymbol;
                    }
                },
                ParserLexerState::InNumberAfterDot => match c {
                    ';' => {
                        let mut token_string = String::new();
                        core::mem::swap(&mut token_string, &mut self.token);
                        if let Some(number) =
                            token_string.parse::<f64>().ok().filter(|n| n.is_finite())
                        {
                            self.lexer_state = ParserLexerState::InComment;
                            return Ok(Some(Token::Number(number)));
                        } else {
                            return Err(ParserError::NumberParseError(token_string));
                        }
                    }
                    'e' | 'E' if self.token.bytes().any(|c| c.is_ascii_digit()) => {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InNumberExponent;
                    }
                    '0'..='9' => {
                        self.token.push(*c);
                    }
                    '(' | '[' | '{' | ')' | ']' | '}' => {
                        let mut token_string = String::new();
                        core::mem::swap(&mut token_string, &mut self.token);
                        if let Some(number) =
                            token_string.parse::<f64>().ok().filter(|n| n.is_finite())
                        {
                            self.lexer_state = ParserLexerState::Default;
                            return Ok(Some(Token::Number(number)));
                        } else {
                            return Err(ParserError::NumberParseError(token_string));
                        }
                    }
                    ' ' | '\t' | '\n' | '\r' => {
                        let mut token_string = String::new();
                        core::mem::swap(&mut token_string, &mut self.token);
                        if let Some(number) =
                            token_string.parse::<f64>().ok().filter(|n| n.is_finite())
                        {
                            self.lexer_state = ParserLexerState::Default;
                            self.source.next();
                            return Ok(Some(Token::Number(number)));
                        } else {
                            return Err(ParserError::NumberParseError(token_string));
                        }
                    }
                    _ if c.is_alphabetic()
                        && self.token.ends_with(|c: char| c.is_ascii_digit()) =>
                    {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InSymbol;
                    }
                    _ => {
                        self.token.push(*c);
                        return Err(ParserError::NumberParseError(self.token.clone()));
                    }
                },

                ParserLexerState::InNumberExponent => match c {
                    '0'..='9' => self.token.push(*c),
                    '+' | '-' if self.token.ends_with(['e', 'E']) => self.token.push(*c),
                    ' ' | '\t' | '\n' | '\r' | '(' | ')' | '[' | ']' | '{' | '}' | ';' => {
                        let in_comment = *c == ';';
                        let token = self.finish_exponent()?;
                        self.lexer_state = if in_comment {
                            ParserLexerState::InComment
                        } else {
                            ParserLexerState::Default
                        };
                        return Ok(Some(token));
                    }
                    '.' => {
                        self.token.push(*c);
                        return Err(ParserError::NumberParseError(self.token.clone()));
                    }
                    _ => {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InSymbol;
                    }
                },

                ParserLexerState::InDotStart => match c {
                    '0'..='9' => {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InNumberAfterDot;
                    }
                    ';' => {
                        self.token.clear();
                        self.lexer_state = ParserLexerState::InComment;
                        return Ok(Some(Token::Dot));
                    }
                    '(' | '[' | '{' | ')' | ']' | '}' => {
                        self.token.clear();
                        self.lexer_state = ParserLexerState::Default;
                        return Ok(Some(Token::Dot));
                    }
                    ' ' | '\t' | '\n' | '\r' => {
                        self.token.clear();
                        self.lexer_state = ParserLexerState::Default;
                        return Ok(Some(Token::Dot));
                    }
                    _ => {
                        self.token.push(*c);
                        self.lexer_state = ParserLexerState::InSymbol;
                    }
                },
            }
            self.source.next();
        }

        match self.lexer_state {
            ParserLexerState::Default => {
                if !self.token.is_empty() {
                    match self.token.as_str() {
                        ")" => {
                            if Some(Token::LParen) == self.parens_stack.pop() {
                                self.source.next();
                                return Ok(Some(Token::RParen));
                            } else {
                                return Err(ParserError::UnbalancedRParen);
                            }
                        }
                        "]" => {
                            if Some(Token::LSquared) == self.parens_stack.pop() {
                                self.source.next();
                                return Ok(Some(Token::RSquared));
                            } else {
                                return Err(ParserError::UnbalancedRSquared);
                            }
                        }
                        "}" => {
                            if Some(Token::LBracket) == self.parens_stack.pop() {
                                self.source.next();
                                return Ok(Some(Token::RBracket));
                            } else {
                                return Err(ParserError::UnbalancedRBracket);
                            }
                        }
                        _ => {
                            return Err(ParserError::UnexpectedToken(std::mem::take(
                                &mut self.token,
                            )));
                        }
                    }
                } else {
                    return Ok(None);
                }
            }
            ParserLexerState::InComment => {
                return Ok(None);
            }
            ParserLexerState::InSymbol | ParserLexerState::InNumberSignStart => {
                self.lexer_state = ParserLexerState::Default;
                let mut token_string = String::new();
                core::mem::swap(&mut token_string, &mut self.token);
                self.source.next();
                return Ok(Some(Token::Symbol(token_string)));
            }
            ParserLexerState::InNumber | ParserLexerState::InNumberAfterDot => {
                let mut token_string = String::new();
                core::mem::swap(&mut token_string, &mut self.token);
                if let Some(number) = token_string.parse::<f64>().ok().filter(|n| n.is_finite()) {
                    self.lexer_state = ParserLexerState::Default;
                    self.source.next();
                    return Ok(Some(Token::Number(number)));
                } else {
                    return Err(ParserError::NumberParseError(token_string));
                }
            }
            ParserLexerState::InNumberExponent => {
                let token = self.finish_exponent()?;
                self.lexer_state = ParserLexerState::Default;
                return Ok(Some(token));
            }
            ParserLexerState::InDotStart => {
                self.lexer_state = ParserLexerState::Default;

                self.token.clear();
                return Ok(Some(Token::Dot));
            }
            ParserLexerState::InString | ParserLexerState::InStringSlash => {
                return Err(ParserError::UnclosedString);
            }
        }
    }

    fn advance_token(&mut self) -> Result<(), ParserError> {
        self.current_token = if let Some(token) = self.next_token()? {
            token
        } else {
            Token::Void
        };
        if self.located.is_some() {
            self.current_end = (self.source.line, self.source.column);
        }
        Ok(())
    }

    /// Position of the current delimiter when source tracking is enabled.
    /// The lexer has already consumed it, so subtract one column.
    fn paren_position(&self) -> Option<(u32, u32)> {
        self.located.as_ref()?;
        let (line, column) = self.current_end;
        Some((line, column - 1))
    }

    /// Read the next expression.
    ///
    /// # Errors
    ///
    /// Returns `VoidExp` when no expression is available. This includes both
    /// clean end of input and a dangling quote or other reader prefix.
    /// Malformed input returns a lexical or structural error; nesting beyond
    /// 256 reader frames returns `TooDeep`. After an error, cached state for the
    /// failed expression is discarded. Malformed numeric tokens are skipped to
    /// their next delimiter; general structural resynchronization is not guaranteed.
    pub fn next<T: LispContext>(&mut self) -> Result<LispExp<T>, ParserError> {
        let result = self.read_next();
        if result.is_err() {
            self.reset_after_error();
        }
        result
    }

    fn read_next<T: LispContext>(&mut self) -> Result<LispExp<T>, ParserError> {
        let mut frames: Vec<ReadFrame<T>> = Vec::new();
        let mut ready: Option<LispExp<T>> = None;

        if self.current_token == Token::Uninitialized {
            self.advance_token()?;
        }

        loop {
            if let Some(value) = ready.take() {
                let Some(frame) = frames.last_mut() else {
                    return Ok(value);
                };

                match &mut frame.kind {
                    Kind::Prefix(name) => {
                        let items = vec![LispExp::symbol((*name).into()), value];
                        ready = Some(if frame.mode == Mode::Data {
                            LispExp::proper_list(items)
                        } else {
                            LispExp::form(items)
                        });

                        let _ = frames.pop();
                    }

                    Kind::List { items, tail, .. } => match tail {
                        Tail::Proper => items.push(value),
                        Tail::Missing => *tail = Tail::Value(value),
                        Tail::Value(_) => {
                            return Err(ParserError::MalformedDottedList);
                        }
                    },

                    Kind::Vector(items) => items.push(value),

                    Kind::Map { items, key } => {
                        let key = key.take().ok_or(ParserError::InvalidMapKey)?;

                        items.insert(key, value);
                    }
                }

                continue;
            }

            if matches!(
                frames.last(),
                Some(ReadFrame {
                    kind: Kind::List {
                        tail: Tail::Value(_),
                        ..
                    },
                    ..
                })
            ) && self.current_token != Token::RParen
            {
                return Err(ParserError::MalformedDottedList);
            }

            if let Some(ReadFrame {
                kind: Kind::Map { key, .. },
                ..
            }) = frames.last_mut()
            {
                if key.is_none() {
                    match &self.current_token {
                        Token::Symbol(name) | Token::String(name) => {
                            *key = Some(name.clone());
                            self.advance_token()?;
                            continue;
                        }

                        Token::RBracket | Token::Void => {}

                        _ => return Err(ParserError::InvalidMapKey),
                    }
                }
            }

            let mode = frames.last().map_or(self.root_mode, ReadFrame::child_mode);

            match self.current_token.clone() {
                Token::Void => {
                    return Err(frames
                        .last()
                        .map_or(ParserError::VoidExp, ReadFrame::eof_error));
                }

                Token::Symbol(name) => {
                    self.advance_token()?;
                    ready = Some(LispExp::symbol(name));
                }

                Token::String(value) => {
                    self.advance_token()?;
                    ready = Some(LispExp::string(value));
                }

                Token::Number(value) => {
                    self.advance_token()?;
                    ready = Some(LispExp::number(value));
                }

                Token::LParen
                | Token::LSquared
                | Token::LBracket
                | Token::Quote
                | Token::SharpQuote
                | Token::BackQuote
                | Token::Comma
                | Token::CommaAt => {
                    if frames.len() >= self.max_depth {
                        return Err(ParserError::TooDeep);
                    }

                    let kind = match self.current_token {
                        Token::LParen => Kind::List {
                            items: Vec::new(),
                            tail: Tail::Proper,
                            opened: self.paren_position(),
                        },

                        Token::LSquared => Kind::Vector(Vec::new()),

                        Token::LBracket => Kind::Map {
                            items: HashMap::new(),
                            key: None,
                        },

                        Token::Quote => Kind::Prefix("quote"),
                        Token::SharpQuote => Kind::Prefix("function"),
                        Token::BackQuote => Kind::Prefix("backquote"),
                        Token::Comma => Kind::Prefix("unquote"),
                        Token::CommaAt => Kind::Prefix("unquote-splicing"),

                        _ => return Err(ParserError::VoidExp),
                    };

                    frames.push(ReadFrame { mode, kind });
                    self.advance_token()?;
                }

                Token::Dot => {
                    match frames.last_mut() {
                        Some(ReadFrame {
                            kind: Kind::List { items, tail, .. },
                            ..
                        }) if !items.is_empty() && matches!(&*tail, Tail::Proper) => {
                            *tail = Tail::Missing;
                        }

                        _ => return Err(ParserError::UnexpectedToken(".".into())),
                    }

                    self.advance_token()?;
                }

                close @ (Token::RParen | Token::RSquared | Token::RBracket) => {
                    let spelling = match close {
                        Token::RParen => ")",
                        Token::RSquared => "]",
                        _ => "}",
                    };

                    let closed = self.paren_position();

                    let frame = frames
                        .pop()
                        .ok_or_else(|| ParserError::UnexpectedToken(spelling.into()))?;

                    let value = match frame.kind {
                        Kind::List {
                            items,
                            tail,
                            opened,
                        } if close == Token::RParen => {
                            let value = match tail {
                                Tail::Missing => {
                                    return Err(ParserError::UnexpectedToken(".".into()));
                                }

                                Tail::Value(tail) => LispExp::improper_list(items, tail),

                                Tail::Proper if frame.mode == Mode::Data => {
                                    LispExp::proper_list(items)
                                }

                                Tail::Proper => LispExp::form(items),
                            };

                            if let (
                                Some((line, column)),
                                Some((end_line, end_column)),
                                Some(located),
                                LispExp::Form(form),
                            ) = (opened, closed, &self.located, &value)
                            {
                                located.map.record(
                                    form,
                                    Location {
                                        file: located.file.clone(),
                                        line,
                                        column,
                                        end_line,
                                        end_column,
                                    },
                                );
                            }

                            value
                        }

                        Kind::Vector(items) if close == Token::RSquared => LispExp::vec(items),

                        Kind::Map { items, key } if close == Token::RBracket => {
                            if key.is_some() {
                                return Err(ParserError::MapKeyMissingValue);
                            }

                            LispExp::map(items)
                        }

                        _ => return Err(ParserError::UnexpectedToken(spelling.into())),
                    };

                    self.advance_token()?;
                    ready = Some(value);
                }

                Token::Uninitialized => self.advance_token()?,
            }
        }
    }
}
