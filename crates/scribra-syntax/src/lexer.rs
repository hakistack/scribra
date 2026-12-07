//! A handwritten, mode-based lexer.
//!
//! The lexer switches between three block types:
//!
//! * **Raw** – plain template text outside `{{ ... }}`;
//! * **Code** – the inside of a code block (or a whole script in script mode);
//! * **Escape** – the inside of an escape block `{%{ ... }%}`.
//!
//! Tokens borrow nothing: they are a kind plus a byte [`Span`](crate::Span)
//! into the source text, so no `String` is allocated per token.
//!
//! The tokenization rules (whitespace trimming markers, number and string
//! forms, interpolated strings) follow the reference Scriban implementation
//! precisely, because they determine the rendered output byte for byte. The
//! lexer never panics: malformed input produces [`TokenKind::Invalid`] tokens
//! and [`LexError`]s.

use std::cell::Cell;
use std::collections::VecDeque;

use crate::token::{Token, TokenKind};

/// Lexing mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ScriptMode {
    /// Template: text with embedded `{{ ... }}` code blocks.
    #[default]
    Template,
    /// Script: the whole input is code, without delimiters.
    ScriptOnly,
}

/// Language flavour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Language {
    /// The default Scriban language.
    #[default]
    Default,
    /// Scientific mode (`^` is power, implicit multiplication).
    Scientific,
}

/// Lexer options.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct LexerOptions {
    /// Template or script mode.
    pub mode: ScriptMode,
    /// Language flavour.
    pub lang: Language,
}

/// An error found while tokenizing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexError {
    /// Byte offset the error points at.
    pub offset: u32,
    /// Byte span of the offending text.
    pub span: crate::Span,
    /// Reference-compatible message.
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockType {
    Code,
    Escape,
    Raw,
}

const STRIP_FULL: char = '-';
const STRIP_RESTRICTED: char = '~';
const RAW_ESCAPE: char = '%';

/// ASCII bytes that `char::is_whitespace` accepts (tab, LF, VT, FF, CR, space).
#[inline]
fn is_ascii_space(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | 0x0B | 0x0C | b'\r' | b' ')
}

/// Streaming lexer over a source text.
#[derive(Debug)]
pub struct Lexer<'a> {
    text: &'a str,
    options: LexerOptions,
    pos: usize,
    c: char,
    block: BlockType,
    open_brace_count: u32,
    escape_raw_char_count: u32,
    opening_string_chars: Vec<char>,
    interp_just_opened: bool,
    interp_just_closed: bool,
    pending: VecDeque<Token>,
    eof_emitted: bool,
    errors: Vec<LexError>,
    /// The last run of `%` measured by [`Self::is_code_exit`] (its start
    /// and exclusive end), so a run is scanned once however often the exit
    /// test runs at the same position.
    escape_run: Cell<(usize, usize)>,
}

impl<'a> Lexer<'a> {
    /// Creates a lexer.
    pub fn new(text: &'a str, options: LexerOptions) -> Self {
        let c = text.chars().next().unwrap_or('\0');
        Self {
            text,
            options,
            pos: 0,
            c,
            block: if options.mode == ScriptMode::ScriptOnly { BlockType::Code } else { BlockType::Raw },
            open_brace_count: 0,
            escape_raw_char_count: 0,
            opening_string_chars: Vec::new(),
            interp_just_opened: false,
            interp_just_closed: false,
            pending: VecDeque::new(),
            eof_emitted: false,
            errors: Vec::new(),
            escape_run: Cell::new((usize::MAX, 0)),
        }
    }

    /// Creates a lexer over `text[start..]`. Token spans stay relative to
    /// the start of `text`, so a sub-range of a document lexes with the
    /// document's offsets. `start` is clamped to a character boundary.
    pub fn new_at(text: &'a str, start: usize, options: LexerOptions) -> Self {
        let mut start = start.min(text.len());
        while !text.is_char_boundary(start) {
            start -= 1;
        }
        let mut lexer = Self::new(text, options);
        lexer.pos = start;
        lexer.c = text[start..].chars().next().unwrap_or('\0');
        lexer
    }

    /// The source text.
    pub fn text(&self) -> &'a str {
        self.text
    }

    /// The lexer options.
    pub fn options(&self) -> LexerOptions {
        self.options
    }

    /// Errors found so far.
    pub fn errors(&self) -> &[LexError] {
        &self.errors
    }

    /// Takes the errors found so far.
    pub fn take_errors(&mut self) -> Vec<LexError> {
        std::mem::take(&mut self.errors)
    }

    #[inline]
    fn len(&self) -> usize {
        self.text.len()
    }

    #[inline]
    fn next_char(&mut self) {
        if self.pos < self.len() {
            self.pos += self.c.len_utf8();
        }
        self.c = if self.pos < self.len() {
            self.text[self.pos..].chars().next().unwrap_or('\0')
        } else {
            self.pos = self.len();
            '\0'
        };
    }

    /// Returns the character `count` characters ahead of the current one
    /// (`peek(0)` is the current character), or `'\0'` past the end.
    #[inline]
    fn peek(&self, count: usize) -> char {
        if self.pos >= self.len() {
            return '\0';
        }
        self.text[self.pos..].chars().nth(count).unwrap_or('\0')
    }

    /// Offset just past the character starting at `offset` (the reference
    /// engine reports single-character error tokens with inclusive ends).
    fn after(&self, offset: usize) -> usize {
        self.text.get(offset..).and_then(|s| s.chars().next()).map_or(offset, |c| offset + c.len_utf8())
    }

    /// Records an error covering `start..end` (exclusive) and returns an
    /// invalid token for it.
    fn add_error(&mut self, message: impl Into<String>, start: usize, end: usize) -> Token {
        let token = Token::new(TokenKind::Invalid, start, end);
        self.errors.push(LexError { offset: start as u32, span: token.span, message: message.into() });
        token
    }

    /// Produces the next token. After the end of input, keeps returning
    /// [`TokenKind::Eof`].
    pub fn next_token(&mut self) -> Token {
        let mut previous_pos = usize::MAX;
        loop {
            if let Some(token) = self.pending.pop_front() {
                return token;
            }
            if self.eof_emitted || self.pos >= self.len() {
                self.eof_emitted = true;
                return Token::eof(self.len());
            }
            // Safety net: guarantee progress, even on internal inconsistencies.
            if previous_pos == self.pos {
                let start = self.pos;
                self.next_char();
                return Token::new(TokenKind::Invalid, start, self.pos);
            }
            previous_pos = self.pos;

            if self.options.mode != ScriptMode::ScriptOnly {
                if self.block == BlockType::Raw && self.is_code_enter_or_escape().is_some() {
                    return self.read_code_enter_or_escape();
                }
                if self.block != BlockType::Raw && self.is_code_exit() {
                    let was_code = self.block == BlockType::Code;
                    let token = self.read_code_exit_or_escape();
                    if was_code && let Some(token) = token {
                        return token;
                    }
                    continue;
                }
            }

            if self.pos >= self.len() {
                self.eof_emitted = true;
                return Token::eof(self.len());
            }

            let token = if self.block == BlockType::Code { self.read_code() } else { self.read_raw() };
            if let Some(token) = token {
                return token;
            }
        }
    }

    /// Checks for `{{`, `{%{`… at the current position and returns the
    /// whitespace mode (`None` when no marker) wrapped in `Some`.
    fn is_code_enter_or_escape(&self) -> Option<Option<TokenKind>> {
        if self.c != '{' {
            return None;
        }
        // The markers are ASCII, so bytes compare like characters: a UTF-8
        // continuation byte never equals an ASCII byte. Scanning bytes keeps
        // a long run of `%` linear (`peek(i)` would make it quadratic).
        let bytes = self.text.as_bytes();
        let mut i = self.pos + 1;
        while bytes.get(i) == Some(&(RAW_ESCAPE as u8)) {
            i += 1;
        }
        if bytes.get(i) == Some(&b'{') {
            let mode = match bytes.get(i + 1).copied().map(char::from) {
                Some(STRIP_FULL) => Some(TokenKind::WhitespaceFull),
                Some(STRIP_RESTRICTED) => Some(TokenKind::Whitespace),
                _ => None,
            };
            return Some(mode);
        }
        None
    }

    fn read_code_enter_or_escape(&mut self) -> Token {
        let start = self.pos;
        self.next_char(); // {
        while self.c == RAW_ESCAPE {
            self.escape_raw_char_count += 1;
            self.next_char();
        }
        self.next_char(); // {
        if self.c == STRIP_FULL || self.c == STRIP_RESTRICTED {
            self.next_char();
        }
        let end = self.pos;
        if self.escape_raw_char_count > 0 {
            self.block = BlockType::Escape;
            Token::new(TokenKind::EscapeEnter, start, end)
        } else {
            self.block = BlockType::Code;
            Token::new(TokenKind::CodeEnter, start, end)
        }
    }

    fn is_code_exit(&self) -> bool {
        if self.open_brace_count > 0 {
            return false;
        }
        let mut start = self.pos;
        if self.c == STRIP_FULL || self.c == STRIP_RESTRICTED {
            start += 1;
        }
        // ASCII markers: compare bytes (see `is_code_enter_or_escape`).
        let bytes = self.text.as_bytes();
        if bytes.get(start) != Some(&b'}') || !self.opening_string_chars.is_empty() {
            return false;
        }
        let run_start = start + 1;
        let count = self.escape_raw_char_count as usize;
        if count == 0 {
            return bytes.get(run_start) == Some(&b'}');
        }
        if bytes.get(run_start) != Some(&(RAW_ESCAPE as u8)) {
            return false;
        }
        // Exactly `count` `%`, then `}`: the run must end at `run_start + count`.
        let (cached_start, cached_end) = self.escape_run.get();
        let run_end = if cached_start == run_start {
            cached_end
        } else {
            let end =
                bytes[run_start..].iter().position(|&b| b != RAW_ESCAPE as u8).map_or(bytes.len(), |n| run_start + n);
            self.escape_run.set((run_start, end));
            end
        };
        run_end == run_start + count && bytes.get(run_end) == Some(&b'}')
    }

    fn read_code_exit_or_escape(&mut self) -> Option<Token> {
        let start = self.pos;
        let mut ws_mode = None;
        if self.c == STRIP_FULL {
            ws_mode = Some(TokenKind::WhitespaceFull);
            self.next_char();
        } else if self.c == STRIP_RESTRICTED {
            ws_mode = Some(TokenKind::Whitespace);
            self.next_char();
        }
        self.next_char(); // }
        for _ in 0..self.escape_raw_char_count {
            self.next_char(); // %
        }
        self.next_char(); // }
        let end = self.pos;

        let token = if self.escape_raw_char_count > 0 {
            self.pending.push_back(Token::new(TokenKind::EscapeExit, start, end));
            self.escape_raw_char_count = 0;
            None
        } else {
            Some(Token::new(TokenKind::CodeExit, start, end))
        };

        // Eat spaces after an exit marker.
        if let Some(mode) = ws_mode {
            let restricted = mode == TokenKind::Whitespace;
            let space_start = self.pos;
            if self.consume_whitespace(restricted, restricted) {
                self.pending.push_back(Token::new(mode, space_start, self.pos));
            }
        }
        self.block = BlockType::Raw;
        token
    }

    fn read_raw(&mut self) -> Option<Token> {
        let start = self.pos;
        // Exclusive end of the last consumed character.
        let mut end: Option<usize> = None;
        let mut next_enter_or_exit = false;
        let mut ws_mode: Option<TokenKind> = None;
        let mut is_empty_raw = false;

        // Start of the trailing whitespace run, and the end of the text that
        // precedes it (`None` when the run starts the raw block).
        let mut last_space_full: Option<usize> = None;
        let mut before_space_full: Option<Option<usize>> = None;
        let mut last_space_restricted: Option<usize> = None;
        let mut before_space_restricted: Option<Option<usize>> = None;

        while self.pos < self.len() {
            if self.block == BlockType::Raw {
                if let Some(mode) = self.is_code_enter_or_escape() {
                    ws_mode = mode;
                    is_empty_raw = end.is_none();
                    next_enter_or_exit = true;
                    break;
                }
                // Fast path: a run of ASCII text that is neither `{` nor
                // whitespace is plain text whatever it contains, so it is
                // skipped at once instead of character by character. It ends
                // any trailing whitespace run, like the loop below would.
                let bytes = self.text.as_bytes();
                let run_end = bytes[self.pos..]
                    .iter()
                    .position(|&b| b == b'{' || b >= 0x80 || is_ascii_space(b))
                    .map_or(bytes.len(), |n| self.pos + n);
                if run_end > self.pos {
                    last_space_full = None;
                    before_space_full = None;
                    last_space_restricted = None;
                    before_space_restricted = None;
                    self.pos = run_end;
                    self.c = self.text[run_end..].chars().next().unwrap_or('\0');
                    end = Some(run_end);
                    continue;
                }
            } else if self.block == BlockType::Escape && self.is_code_exit() {
                is_empty_raw = end.is_none();
                next_enter_or_exit = true;
                break;
            }

            if self.c.is_whitespace() {
                if last_space_full.is_none() {
                    last_space_full = Some(self.pos);
                    before_space_full = Some(end);
                }
                let is_newline = self.c == '\n' || (self.c == '\r' && self.peek(1) != '\n');
                if !is_newline {
                    if last_space_restricted.is_none() {
                        last_space_restricted = Some(self.pos);
                        before_space_restricted = Some(end);
                    }
                } else {
                    last_space_restricted = None;
                    before_space_restricted = None;
                }
            } else {
                last_space_full = None;
                before_space_full = None;
                last_space_restricted = None;
                before_space_restricted = None;
            }
            self.next_char();
            end = Some(self.pos);
        }

        let mut end = end.unwrap_or(start);

        let (last_space, before_space) = if ws_mode == Some(TokenKind::Whitespace) {
            (last_space_restricted, before_space_restricted)
        } else {
            (last_space_full, before_space_full)
        };

        if let (Some(mode), Some(last_space)) = (ws_mode, last_space) {
            self.pending.push_back(Token::new(mode, last_space, end));
            {
                let before = before_space.flatten()?;
                end = before
            }
        }

        if next_enter_or_exit && is_empty_raw {
            end = start;
        }
        let kind = if self.block == BlockType::Escape { TokenKind::Escape } else { TokenKind::Raw };
        Some(Token::new(kind, start, end))
    }

    fn read_code(&mut self) -> Option<Token> {
        let start = self.pos;

        if self.interp_just_opened {
            self.interp_just_opened = false;
            let at = self.pos.saturating_sub(1);
            return Some(Token::new(TokenKind::OpenInterpolatedBrace, at, self.pos));
        } else if self.interp_just_closed {
            self.interp_just_closed = false;
            return Some(self.read_interpolated_string());
        }

        macro_rules! single {
            ($kind:expr) => {{
                self.next_char();
                Token::new($kind, start, self.pos)
            }};
        }
        macro_rules! choice {
            ($default:expr, $( $ch:literal => $kind:expr ),+ ) => {{
                self.next_char();
                $( if self.c == $ch { self.next_char(); Token::new($kind, start, self.pos) } else )+
                { Token::new($default, start, self.pos) }
            }};
        }

        let token = match self.c {
            '\n' => {
                self.next_char();
                self.consume_whitespace(false, false);
                Token::new(TokenKind::NewLine, start, self.pos)
            }
            ';' => single!(TokenKind::SemiColon),
            '\r' => {
                self.next_char();
                if self.c == '\n' {
                    self.next_char();
                }
                self.consume_whitespace(false, false);
                Token::new(TokenKind::NewLine, start, self.pos)
            }
            ':' => single!(TokenKind::Colon),
            '@' => single!(TokenKind::Arroba),
            '^' => choice!(TokenKind::Caret, '^' => TokenKind::DoubleCaret),
            '*' => choice!(TokenKind::Asterisk, '=' => TokenKind::AsteriskEqual),
            '/' => {
                self.next_char();
                if self.c == '/' {
                    self.next_char();
                    if self.c == '=' {
                        self.next_char();
                        Token::new(TokenKind::DoubleDivideEqual, start, self.pos)
                    } else {
                        Token::new(TokenKind::DoubleDivide, start, self.pos)
                    }
                } else if self.c == '=' {
                    self.next_char();
                    Token::new(TokenKind::DivideEqual, start, self.pos)
                } else {
                    Token::new(TokenKind::Divide, start, self.pos)
                }
            }
            '+' => choice!(TokenKind::Plus, '+' => TokenKind::DoublePlus, '=' => TokenKind::PlusEqual),
            '-' => choice!(TokenKind::Minus, '-' => TokenKind::DoubleMinus, '=' => TokenKind::MinusEqual),
            '%' => choice!(TokenKind::Percent, '=' => TokenKind::PercentEqual),
            ',' => single!(TokenKind::Comma),
            '&' => choice!(TokenKind::Amp, '&' => TokenKind::DoubleAmp),
            '?' => choice!(TokenKind::Question,
                '?' => TokenKind::DoubleQuestion,
                '.' => TokenKind::QuestionDot,
                '!' => TokenKind::QuestionExclamation),
            '|' => choice!(TokenKind::VerticalBar, '|' => TokenKind::DoubleVerticalBar, '>' => TokenKind::PipeGreater),
            '.' => {
                self.next_char();
                if self.c == '.' {
                    let index = self.pos;
                    self.next_char();
                    if self.c == '<' {
                        self.next_char();
                        Token::new(TokenKind::DoubleDotLess, start, self.pos)
                    } else if self.c == '.' {
                        self.next_char();
                        Token::new(TokenKind::TripleDot, start, self.pos)
                    } else {
                        Token::new(TokenKind::DoubleDot, start, index + 1)
                    }
                } else {
                    Token::new(TokenKind::Dot, start, self.pos)
                }
            }
            '!' => choice!(TokenKind::Exclamation, '=' => TokenKind::ExclamationEqual),
            '=' => choice!(TokenKind::Equal, '=' => TokenKind::DoubleEqual),
            '<' => choice!(TokenKind::Less, '=' => TokenKind::LessEqual, '<' => TokenKind::DoubleLessThan),
            '>' => choice!(TokenKind::Greater, '=' => TokenKind::GreaterEqual, '>' => TokenKind::DoubleGreaterThan),
            '(' => single!(TokenKind::OpenParen),
            ')' => single!(TokenKind::CloseParen),
            '[' => single!(TokenKind::OpenBracket),
            ']' => single!(TokenKind::CloseBracket),
            '{' => {
                self.open_brace_count += 1;
                single!(TokenKind::OpenBrace)
            }
            '}' => {
                if !self.opening_string_chars.is_empty() {
                    self.interp_just_closed = true;
                    Token::new(TokenKind::CloseInterpolatedBrace, start, start + 1)
                } else if self.open_brace_count > 0 {
                    self.open_brace_count -= 1;
                    single!(TokenKind::CloseBrace)
                } else if self.options.mode != ScriptMode::ScriptOnly && self.is_code_exit() {
                    return None;
                } else {
                    self.errors.push(LexError {
                        offset: start as u32,
                        span: crate::Span::new(start as u32, start as u32 + 1),
                        message: "Unexpected } while no matching {".to_string(),
                    });
                    single!(TokenKind::CloseBrace)
                }
            }
            '#' => self.read_comment(),
            '"' | '\'' => self.read_string(),
            '`' => self.read_verbatim_string(),
            '\0' if self.pos >= self.len() => Token::eof(self.len()),
            c => {
                if self.consume_whitespace(true, false) {
                    return Some(Token::new(TokenKind::Whitespace, start, self.pos));
                }
                let special = c == '$';
                let next = self.peek(1);
                if special && (next == '"' || next == '\'') {
                    self.read_interpolated_string()
                } else if is_first_identifier_letter(c) || special {
                    self.read_identifier(special)
                } else if c.is_ascii_digit() {
                    self.read_number()
                } else {
                    single!(TokenKind::Invalid)
                }
            }
        };
        Some(token)
    }

    fn consume_whitespace(&mut self, stop_at_newline: bool, keep_newline: bool) -> bool {
        let start = self.pos;
        while self.pos < self.len() && self.c.is_whitespace() {
            if stop_at_newline && self.c == '\n' {
                if keep_newline {
                    self.next_char();
                }
                break;
            }
            self.next_char();
        }
        start != self.pos
    }

    fn read_identifier(&mut self, special: bool) -> Token {
        let start = self.pos;
        let mut first = true;
        loop {
            self.next_char();
            if first && special && self.c == '$' {
                self.next_char();
                return Token::new(TokenKind::IdentifierSpecial, start, self.pos);
            }
            first = false;
            if !is_identifier_letter(self.c) {
                break;
            }
        }
        let kind = if special { TokenKind::IdentifierSpecial } else { TokenKind::Identifier };
        Token::new(kind, start, self.pos)
    }

    fn read_number(&mut self) -> Token {
        let start = self.pos;
        let is_zero = self.c == '0';
        self.next_char();
        let mut end = self.pos;
        let mut is_float = false;

        if is_zero && self.c == 'x' {
            return self.read_hexa(start);
        }
        if is_zero && self.c == 'b' {
            return self.read_binary(start);
        }

        while self.c.is_ascii_digit() || self.c == '_' {
            self.next_char();
            end = self.pos;
        }

        if self.c == '.' {
            let nc = self.peek(1);
            if nc != '.'
                && (is_number_postfix(nc) || nc.is_ascii_digit() || !nc.is_alphabetic() || nc == 'e' || nc == 'E')
            {
                is_float = true;
                self.next_char();
                end = self.pos;
                while self.c.is_ascii_digit() {
                    self.next_char();
                    end = self.pos;
                }
            }
        }

        if self.c == 'e' || self.c == 'E' {
            self.next_char();
            end = self.pos;
            if self.c == '+' || self.c == '-' {
                self.next_char();
                end = self.pos;
            }
            if !self.c.is_ascii_digit() {
                let at = self.pos;
                return self.add_error("Expecting at least one digit after the exponent", at, self.after(at));
            }
            while self.c.is_ascii_digit() {
                self.next_char();
                end = self.pos;
            }
        }

        if !is_identifier_letter(self.peek(1)) && is_number_postfix(self.c) {
            is_float = true;
            self.next_char();
            end = self.pos;
        }

        Token::new(if is_float { TokenKind::Float } else { TokenKind::Integer }, start, end)
    }

    fn read_hexa(&mut self, start: usize) -> Token {
        self.next_char(); // x
        let mut end = self.pos;
        let mut has_hexa = false;
        loop {
            if self.c.is_ascii_hexdigit() {
                has_hexa = true;
            } else if self.c != '_' {
                break;
            }
            self.next_char();
            end = self.pos;
        }
        if !is_identifier_letter(self.peek(1)) && (self.c == 'u' || self.c == 'U') {
            self.next_char();
            end = self.pos;
        }
        if !has_hexa {
            return self.add_error(
                "Invalid hex number, expecting at least a hex digit [0-9a-fA-F] after 0x",
                start,
                end,
            );
        }
        Token::new(TokenKind::HexaInteger, start, end)
    }

    fn read_binary(&mut self, start: usize) -> Token {
        self.next_char(); // b
        let mut end = self.pos;
        let mut has_binary = false;
        let mut has_dot = false;
        loop {
            if self.c == '0' || self.c == '1' {
                has_binary = true;
            } else if self.c != '_' {
                break;
            }
            self.next_char();
            end = self.pos;
            if self.c == '.' {
                if has_dot {
                    break;
                }
                let nc = self.peek(1);
                if nc != '0' && nc != '1' {
                    break;
                }
                has_dot = true;
                self.next_char();
            }
        }
        if !is_identifier_letter(self.peek(1))
            && (self.c == 'u' || self.c == 'U' || has_dot && matches!(self.c, 'f' | 'F' | 'd' | 'D'))
        {
            self.next_char();
            end = self.pos;
        }
        if !has_binary {
            return self.add_error(
                "Invalid binary number, expecting at least a binary digit 0 or 1 after 0b",
                start,
                end,
            );
        }
        Token::new(TokenKind::BinaryInteger, start, end)
    }

    /// Validates a backslash escape at the current position (the character
    /// after `\`). Returns `true` if the escape was consumed successfully.
    fn read_escape(&mut self, allow_brace: bool) -> bool {
        match self.c {
            '\n' => {
                self.next_char();
                true
            }
            '\r' => {
                self.next_char();
                if self.c == '\n' {
                    self.next_char();
                }
                true
            }
            '0' | '\'' | '"' | '\\' | 'b' | 'f' | 'n' | 'r' | 't' | 'v' => {
                self.next_char();
                true
            }
            '{' if allow_brace => {
                self.next_char();
                true
            }
            'u' => {
                self.next_char();
                for _ in 0..4 {
                    if self.c.is_ascii_hexdigit() {
                        self.next_char();
                    } else {
                        let at = self.pos;
                        let c = self.c;
                        self.push_error(
                            format!("Unexpected hex number `{c}` following `\\u`. Expecting `\\u0000` to `\\uffff`."),
                            at,
                        );
                        self.push_escape_error(at);
                        return false;
                    }
                }
                true
            }
            'x' => {
                self.next_char();
                for _ in 0..2 {
                    if self.c.is_ascii_hexdigit() {
                        self.next_char();
                    } else {
                        let at = self.pos;
                        let c = self.c;
                        self.push_error(
                            format!("Unexpected hex number `{c}` following `\\x`. Expecting `\\x00` to `\\xff`"),
                            at,
                        );
                        self.push_escape_error(at);
                        return false;
                    }
                }
                true
            }
            _ => {
                let at = self.pos;
                self.push_escape_error(at);
                false
            }
        }
    }

    fn push_escape_error(&mut self, at: usize) {
        let c = self.c;
        self.push_error(
            format!("Unexpected escape character `{c}` in string. Only 0 ' \\ \" b f n r t v u0000-uFFFF x00-xFF are allowed"),
            at,
        );
    }

    fn push_error(&mut self, message: String, at: usize) {
        self.errors.push(LexError { offset: at as u32, span: crate::Span::new(at as u32, at as u32), message });
    }

    fn read_string(&mut self) -> Token {
        let start = self.pos;
        let start_char = self.c;
        let mut last = self.pos;
        self.next_char(); // opening quote
        loop {
            if self.c == '\\' {
                last = self.pos;
                self.next_char();
                if self.pos >= self.len() {
                    return self.add_error(
                        format!("Unexpected end of file while parsing a string not terminated by a {start_char}"),
                        last,
                        self.after(last),
                    );
                }
                self.read_escape(false);
            } else if self.pos >= self.len() {
                return self.add_error(
                    format!("Unexpected end of file while parsing a string not terminated by a {start_char}"),
                    last,
                    self.after(last),
                );
            } else if self.c == start_char {
                self.next_char();
                break;
            } else {
                last = self.pos;
                self.next_char();
            }
        }
        Token::new(TokenKind::String, start, self.pos)
    }

    fn read_verbatim_string(&mut self) -> Token {
        let start = self.pos;
        let mut last = self.pos;
        self.next_char(); // `
        loop {
            if self.pos >= self.len() {
                return self.add_error(
                    "Unexpected end of file while parsing a verbatim string not terminated by a `",
                    last,
                    self.after(last),
                );
            } else if self.c == '`' {
                self.next_char();
                if self.c != '`' {
                    break;
                }
                last = self.pos;
                self.next_char();
            } else {
                last = self.pos;
                self.next_char();
            }
        }
        Token::new(TokenKind::VerbatimString, start, self.pos)
    }

    fn read_interpolated_string(&mut self) -> Token {
        let start = self.pos;
        let mut last = self.pos;
        let mut start_char = self.c;
        let reading_interpolation = !(self.c == '"' || self.c == '\'' || self.c == '$');
        if reading_interpolation {
            start_char = self.opening_string_chars.last().copied().unwrap_or('"');
        }
        if start_char == '$' {
            self.next_char();
            start_char = self.c;
        }
        self.next_char(); // ", ', { or }
        loop {
            if self.c == '\\' {
                last = self.pos;
                self.next_char();
                if self.pos >= self.len() {
                    return self.add_error(
                        format!("Unexpected end of file while parsing a string not terminated by a {start_char}"),
                        last,
                        self.after(last),
                    );
                }
                self.read_escape(true);
            } else if self.pos >= self.len() {
                return self.add_error(
                    format!("Unexpected end of file while parsing a string not terminated by a {start_char}"),
                    last,
                    self.after(last),
                );
            } else if self.c == '{' {
                let end = self.pos + 1;
                let token = if !reading_interpolation {
                    self.opening_string_chars.push(start_char);
                    Token::new(TokenKind::BeginInterpolatedString, start, end)
                } else {
                    Token::new(TokenKind::ContinuationInterpolatedString, start, end)
                };
                self.next_char();
                self.interp_just_opened = true;
                return token;
            } else if self.c == start_char {
                self.next_char();
                break;
            } else {
                last = self.pos;
                self.next_char();
            }
        }
        if reading_interpolation {
            self.opening_string_chars.pop();
            Token::new(TokenKind::EndingInterpolatedString, start, self.pos)
        } else {
            Token::new(TokenKind::InterpolatedString, start, self.pos)
        }
    }

    fn read_comment(&mut self) -> Token {
        let start = self.pos;
        self.next_char(); // #
        let multi = self.c == '#';
        if multi {
            self.next_char();
            while !self.is_code_exit() {
                if self.pos >= self.len() {
                    break;
                }
                let maybe_end = self.c == '#';
                self.next_char();
                if maybe_end && self.c == '#' {
                    self.next_char();
                    break;
                }
            }
        } else {
            while self.options.mode == ScriptMode::ScriptOnly || !self.is_code_exit() {
                if self.pos >= self.len() || self.c == '\r' || self.c == '\n' {
                    break;
                }
                self.next_char();
            }
        }
        Token::new(if multi { TokenKind::CommentMulti } else { TokenKind::Comment }, start, self.pos)
    }
}

impl Iterator for Lexer<'_> {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        if self.eof_emitted && self.pending.is_empty() {
            return None;
        }
        Some(self.next_token())
    }
}

#[inline]
fn is_first_identifier_letter(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

#[inline]
fn is_identifier_letter(c: char) -> bool {
    is_first_identifier_letter(c) || c.is_ascii_digit() || (c > '\x7f' && c.is_numeric())
}

#[inline]
fn is_number_postfix(c: char) -> bool {
    matches!(c, 'f' | 'F' | 'd' | 'D' | 'm' | 'M')
}

/// Tokenizes a whole text. Convenience for tests and tools.
pub fn tokenize(text: &str, options: LexerOptions) -> (Vec<Token>, Vec<LexError>) {
    let mut lexer = Lexer::new(text, options);
    let mut tokens = Vec::new();
    loop {
        let token = lexer.next_token();
        tokens.push(token);
        if token.kind == TokenKind::Eof {
            break;
        }
    }
    (tokens, lexer.take_errors())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<(TokenKind, String)> {
        let (tokens, _) = tokenize(text, LexerOptions::default());
        tokens.into_iter().map(|t| (t.kind, text[t.span.range()].to_string())).collect()
    }

    #[test]
    fn raw_and_code() {
        use TokenKind::*;
        assert_eq!(
            kinds("a {{ x }} b"),
            vec![
                (Raw, "a ".into()),
                (CodeEnter, "{{".into()),
                (Whitespace, " ".into()),
                (Identifier, "x".into()),
                (Whitespace, " ".into()),
                (CodeExit, "}}".into()),
                (Raw, " b".into()),
                (Eof, "".into()),
            ]
        );
    }

    #[test]
    fn greedy_trim() {
        use TokenKind::*;
        let toks = kinds("a  \n {{- x -}} \n b");
        assert_eq!(toks[0], (Raw, "a".into()));
        assert_eq!(toks[1], (WhitespaceFull, "  \n ".into()));
        assert_eq!(toks[2], (CodeEnter, "{{-".into()));
        assert!(toks.contains(&(CodeExit, "-}}".into())));
        assert!(toks.contains(&(WhitespaceFull, " \n ".into())));
        assert!(toks.contains(&(Raw, "b".into())));
    }

    #[test]
    fn restricted_trim_keeps_previous_newline() {
        use TokenKind::*;
        let toks = kinds("a\n  {{~ x ~}}  \nb");
        assert_eq!(toks[0], (Raw, "a\n".into()));
        assert_eq!(toks[1], (Whitespace, "  ".into()));
        assert!(toks.contains(&(Whitespace, "  \n".into())));
        assert!(toks.contains(&(Raw, "b".into())));
    }

    #[test]
    fn numbers() {
        use TokenKind::*;
        let toks = kinds("{{1 1.5 1e3 0x1F 0b101 1.5f 1..3 2m}}");
        let nums: Vec<_> = toks
            .into_iter()
            .filter(|(k, _)| matches!(k, Integer | Float | HexaInteger | BinaryInteger | DoubleDot))
            .collect();
        assert_eq!(
            nums,
            vec![
                (Integer, "1".into()),
                (Float, "1.5".into()),
                (Integer, "1e3".into()),
                (HexaInteger, "0x1F".into()),
                (BinaryInteger, "0b101".into()),
                (Float, "1.5f".into()),
                (Integer, "1".into()),
                (DoubleDot, "..".into()),
                (Integer, "3".into()),
                (Float, "2m".into()),
            ]
        );
    }

    #[test]
    fn interpolated_string() {
        use TokenKind::*;
        let toks = kinds(r#"{{ $"a{x}b" }}"#);
        let k: Vec<_> = toks.iter().map(|t| t.0).filter(|k| *k != Whitespace).collect();
        assert_eq!(
            k,
            vec![
                CodeEnter,
                BeginInterpolatedString,
                OpenInterpolatedBrace,
                Identifier,
                CloseInterpolatedBrace,
                EndingInterpolatedString,
                CodeExit,
                Eof
            ]
        );
    }

    #[test]
    fn escape_block() {
        use TokenKind::*;
        let toks = kinds("{%{ {{x}} }%}");
        assert_eq!(toks[0], (EscapeEnter, "{%{".into()));
        assert_eq!(toks[1], (Escape, " {{x}} ".into()));
        assert_eq!(toks[2], (EscapeExit, "}%}".into()));
    }

    #[test]
    fn never_panics_on_garbage() {
        for text in ["{{", "{{\"", "{{`", "{{ $\"{", "}}", "{{ 1e }}", "{%{", "\0{{\0}}", "{{0x}}", "{{ '\\u12' }}"] {
            let _ = tokenize(text, LexerOptions::default());
            let _ = tokenize(text, LexerOptions { mode: ScriptMode::ScriptOnly, ..Default::default() });
        }
    }
}
