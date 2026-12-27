//! Recursive-descent statement parser with a precedence-climbing (Pratt)
//! expression parser.
//!
//! The algorithm follows the reference implementation closely because the
//! language is defined by its behaviour: implicit function calls (`f a b`),
//! named arguments, pipes, the dynamic handling of newlines inside brackets
//! and after pipes, and the exact wording and location of syntax errors all
//! depend on the order in which tokens are consumed.
//!
//! The parser never panics. Nesting is bounded by
//! [`ParserOptions::expression_depth_limit`] (and by an absolute cap,
//! [`HARD_DEPTH_LIMIT`]); exceeding it aborts the parse with a diagnostic.

use std::collections::VecDeque;
use std::sync::Arc;

use num_bigint::{BigInt, BigUint, Sign};
use num_traits::{ToPrimitive, Zero};
use rust_decimal::Decimal;

use crate::ast::*;
use crate::diagnostics::{Category, Diagnostic, Diagnostics, Location, codes};
use crate::lexer::{Language, Lexer, LexerOptions, ScriptMode};
use crate::printer;
use crate::span::{Position, SourceFile, Span};
use crate::token::{Token, TokenKind};

/// Absolute nesting cap applied even when the configured limit is `0`
/// (unlimited) or larger, to protect the native stack.
pub const HARD_DEPTH_LIMIT: u32 = 1024;

/// Maximum native stack the parser may use, measured from its entry point,
/// on targets where [`crate::stack::grow`] cannot extend the stack (wasm).
/// Like the reference engine's `EnsureSufficientExecutionStack`, exceeding
/// it reports "The parser recursive depth limit was reached near a stack
/// overflow" instead of crashing. Elsewhere the stack grows on demand and
/// [`HARD_DEPTH_LIMIT`] bounds it.
pub const STACK_BUDGET: usize = 1024 * 1024;

/// Decimal digits of the largest integer of [`MAX_INTEGER_BITS`] bits:
/// more digits are rejected without converting them.
const MAX_INTEGER_DIGITS: usize = 19_748;

/// Parser options.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ParserOptions {
    /// Template or script mode.
    pub mode: ScriptMode,
    /// Language flavour.
    pub lang: Language,
    /// Maximum expression/statement nesting depth (`0` = only the hard cap).
    pub expression_depth_limit: u32,
    /// Parse float literals without suffix as decimals.
    pub parse_float_as_decimal: bool,
    /// Maximum source size in bytes; larger sources are rejected with
    /// `SBR1003` before lexing. Capped at [`MAX_SOURCE_LEN`] (spans are
    /// 32-bit), which is also the default.
    pub max_source_len: usize,
}

/// Distinct names per page that share one string (`Parser::name`).
const INTERNED_NAMES: usize = 64;

/// Largest source representable with 32-bit spans (4 GiB - 1).
pub const MAX_SOURCE_LEN: usize = u32::MAX as usize;

impl Default for ParserOptions {
    fn default() -> Self {
        Self {
            mode: ScriptMode::Template,
            lang: Language::Default,
            expression_depth_limit: 250,
            parse_float_as_decimal: false,
            max_source_len: MAX_SOURCE_LEN,
        }
    }
}

/// The result of parsing: a page (possibly partial) and its diagnostics.
#[derive(Clone, Debug)]
pub struct ParseResult {
    /// The parsed page. Only meaningful when there are no errors.
    pub page: Page,
    /// Parser diagnostics followed by lexer diagnostics.
    pub diagnostics: Diagnostics,
}

impl ParseResult {
    /// Returns `true` if the source contains errors.
    pub fn has_errors(&self) -> bool {
        self.diagnostics.has_errors()
    }
}

/// Parses a source document.
pub fn parse(source: &SourceFile, options: ParserOptions) -> ParseResult {
    let max = options.max_source_len.min(MAX_SOURCE_LEN);
    if source.text().len() > max {
        let message = format!("The source is {} bytes long, over the limit of {max} bytes", source.text().len());
        let diagnostic = Diagnostic::error(codes::INPUT_TOO_LARGE, Category::Parser, message);
        let empty = SourceFile::new(source.name(), "");
        return ParseResult {
            page: Page { source: empty, body: Default::default() },
            diagnostics: Diagnostics(vec![diagnostic]),
        };
    }
    let mut parser = Parser::new(source, options);
    let body = parser.run();
    let mut diagnostics = std::mem::take(&mut parser.messages);
    for error in parser.lexer.take_errors() {
        let location = Location::at(source, error.span, error.offset);
        diagnostics.push(Diagnostic::error(codes::LEXER, Category::Lexer, error.message).with_location(location));
    }
    ParseResult { page: Page { source: source.clone(), body }, diagnostics: Diagnostics(diagnostics) }
}

/// Parses the byte range `span` of `source` as a document of its own.
///
/// Spans in the result, and diagnostic locations, are in `source`'s
/// coordinates, so errors point at the line and column of the enclosing
/// file. Used by frontends that embed Scriban code in another syntax (the
/// HTML frontend, ADR 0019).
pub fn parse_range(source: &SourceFile, options: ParserOptions, span: Span) -> ParseResult {
    let mut parser = Parser::new_range(source, options, span);
    let body = parser.run();
    finish(source, parser, body)
}

/// The header of a `for` loop: `item in items offset: 1 limit: 2 reversed`.
#[derive(Clone, Debug, Default)]
pub struct ForHeader {
    /// Loop variable.
    pub variable: Option<Expr>,
    /// Iterated expression.
    pub iterator: Option<Expr>,
    /// Loop options.
    pub options: Vec<NamedArgument>,
}

/// Parses the byte range `span` of `source` as a `for` header without the
/// `for` keyword (`item in items limit: 3`). Spans are in `source`'s
/// coordinates (see [`parse_range`]).
pub fn parse_for_header(source: &SourceFile, options: ParserOptions, span: Span) -> (ForHeader, Diagnostics) {
    let options = ParserOptions { mode: ScriptMode::ScriptOnly, ..options };
    let mut parser = Parser::new_range(source, options, span);
    parser.in_code_section = true;
    let start = parser.cur_start();
    let header = match parser.parse_for_header_inner(Ctx::new(Node::For, start), start) {
        Ok(header) => {
            if parser.kind() != TokenKind::Eof && !parser.has_fatal_error {
                let message = format!("Unexpected token `{}` after the loop expression", parser.cur_log());
                parser.log_cur(message);
            }
            header
        }
        Err(Fatal) => ForHeader::default(),
    };
    let result = finish(source, parser, Block::default());
    (header, result.diagnostics)
}

fn finish(source: &SourceFile, mut parser: Parser<'_>, body: Block) -> ParseResult {
    let mut diagnostics = std::mem::take(&mut parser.messages);
    for error in parser.lexer.take_errors() {
        let location = Location::at(source, error.span, error.offset);
        diagnostics.push(Diagnostic::error(codes::LEXER, Category::Lexer, error.message).with_location(location));
    }
    ParseResult { page: Page { source: source.clone(), body }, diagnostics: Diagnostics(diagnostics) }
}

/// Raised to abort parsing after a fatal error (depth limit).
struct Fatal;

type PResult<T> = Result<T, Fatal>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Default,
    DefaultNoNamedArgument,
    BasicExpression,
    WhenExpression,
}

impl Mode {
    /// The operand of a unary operator ends at the `:` of a conditional
    /// expression; it is parsed in the default mode otherwise.
    fn unary_operand(self) -> Mode {
        if self == Mode::DefaultNoNamedArgument { self } else { Mode::Default }
    }
}

/// Syntax node kinds used for error wrapping (`Error while parsing <type>:
/// <message> in: <example>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Node {
    Page,
    ExprStmt,
    If,
    Else,
    Case,
    When,
    For,
    While,
    Capture,
    With,
    Wrap,
    Import,
    ReadOnly,
    Return,
    Function,
    Parameter,
    Binary,
    Unary(UnaryOp),
    IncDec,
    Call,
    Assign,
    Conditional,
    Nested,
    Indexer,
    Array,
    Object,
    InterpolatedString,
    InterpolatedExpr,
    Pipe,
}

impl Node {
    fn syntax(self) -> (&'static str, &'static str) {
        match self {
            Node::Page => ("ScriptPage", "..."),
            Node::ExprStmt => ("expression statement", "<expression>"),
            Node::If => ("if statement", "if <expression> ... end|else|else if"),
            Node::Else => ("else statement", "else | else if <expression> ... end|else|else if"),
            Node::Case => ("case statement", "case <expression> ... end|when|else"),
            Node::When => ("when statement", "when <expression> ... end|when|else"),
            Node::For => ("for statement", "for <variable> in <expression> ... end"),
            Node::While => ("while statement", "while <expression> ... end"),
            Node::Capture => ("capture statement", "capture <variable> ... end"),
            Node::With => ("with statement", "with <variable> ... end"),
            Node::Wrap => ("wrap statement", "wrap <function_call> ... end"),
            Node::Import => ("import statement", "import <expression>"),
            Node::ReadOnly => ("readonly statement", "readonly <variable>"),
            Node::Return => ("return statement", "return <expression>?"),
            Node::Function => ("function statement", "func <variable> ... end"),
            Node::Parameter => ("ScriptParameter", "..."),
            Node::Binary => ("binary expression", "<expression> operator <expression>"),
            Node::Unary(_) => ("unary expression", "<operator> <expression>"),
            Node::IncDec => ("increment/decrement expression", "<operator> <expression> or <expression> <operator>"),
            Node::Call => ("function call expression", "<target_expression> <arguemnt[0]> ... <arguement[n]>"),
            Node::Assign => ("assign expression", "<target_expression> = <value_expression>"),
            Node::Conditional => ("conditional expression", "<condition> ? <then_value> : <else_value>"),
            Node::Nested => ("nested expression", "(<expression>)"),
            Node::Indexer => ("indexer expression", "<expression>[<index_expression>]"),
            Node::Array => ("array initializer", "[item1, item2,...]"),
            Node::Object => ("object initializer expression", "{ member1: <expression>, member2: ... }"),
            Node::InterpolatedString => ("interpolated expression", "{<expression>}"),
            Node::InterpolatedExpr => ("interpolated string expression", "$\"string{<expression>}string\""),
            Node::Pipe => ("pipe expression", "<expression> | <expression>"),
        }
    }
}

/// A parent node: its kind and start offset.
#[derive(Clone, Copy, Debug)]
struct Ctx {
    node: Node,
    start: u32,
}

impl Ctx {
    fn new(node: Node, start: u32) -> Self {
        Self { node, start }
    }
}

/// Kind of the statement owning a block (drives `else`/`when` attachment).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Parent {
    Page,
    If,
    Else,
    Case,
    When,
    For,
    While,
    Capture,
    With,
    Wrap,
    Function,
}

/// What the last statement of the block being parsed was (for indentation
/// tracking of code-enter markers).
#[derive(Clone, Copy, Debug)]
enum Last {
    Empty,
    Raw(Span),
    Other,
}

/// Outcome of `try_parse_statement`.
struct Step {
    next: bool,
    stmt: Option<Stmt>,
    has_end: bool,
}

/// A location for diagnostics.
#[derive(Clone, Copy, Debug)]
struct Loc {
    span: Span,
    eof: bool,
}

/// State of one `parse_expression` invocation.
struct ExprState {
    parent: Ctx,
    parent_expr: bool,
    precedence: u32,
    entering_precedence: u32,
    original_mode: Mode,
    mode: Mode,
    allow_assignment: bool,
    function_call: Option<PendingCall>,
    expression_count: u32,
}

/// Result of parsing a primary expression.
enum Primary {
    Left(Expr),
    Return(Option<Expr>),
}

/// Control flow of the expression loop.
enum Flow {
    Continue,
    Break,
    /// Parse the next implicit-call argument (`goto parseExpression`).
    Next,
    Return(Option<Expr>),
}

/// Moves an expression out, leaving an error placeholder.
fn take_expr(expr: &mut Expr) -> Expr {
    std::mem::replace(expr, Expr::new(ExprKind::Error, Span::empty(expr.span.start)))
}

/// An implicit function call being accumulated (`f a b`).
struct PendingCall {
    target: Expr,
    args: Vec<Expr>,
    start: u32,
    end: u32,
}

impl PendingCall {
    fn new(target: Expr) -> Self {
        let start = target.span.start;
        let end = target.span.end;
        Self { target, args: Vec::new(), start, end }
    }

    fn push(&mut self, arg: Expr) {
        if !arg.span.is_empty() {
            self.end = self.end.max(arg.span.end);
        }
        self.args.push(arg);
    }

    fn finish(self) -> Expr {
        Expr::new(
            ExprKind::Call(Box::new(CallExpr { target: self.target, args: self.args, explicit: false })),
            Span::new(self.start, self.end),
        )
    }

    fn preview(&self) -> Expr {
        Expr::new(
            ExprKind::Call(Box::new(CallExpr {
                target: self.target.clone(),
                args: self.args.clone(),
                explicit: false,
            })),
            Span::new(self.start, self.end),
        )
    }
}

struct Parser<'a> {
    source: &'a SourceFile,
    text: &'a str,
    lexer: Lexer<'a>,
    options: ParserOptions,
    scientific: bool,
    preview: VecDeque<Token>,
    prev: Token,
    cur: Token,
    in_code_section: bool,
    block_level: u32,
    expression_depth: u32,
    expression_level: u32,
    allow_newline_level: u32,
    depth_limit_reached: bool,
    has_fatal_error: bool,
    messages: Vec<Diagnostic>,
    block_last: Vec<Last>,
    for_options: Vec<Vec<NamedArgument>>,
    interpolated_quotes: Vec<char>,
    stack_base: usize,
    /// Parsing a sub-range: the end of input is a position in the file.
    ranged: bool,
    /// Shared strings for the first [`INTERNED_NAMES`] distinct names of
    /// the page (see [`Self::name`]).
    names: Vec<Arc<str>>,
}

impl<'a> Parser<'a> {
    fn new(source: &'a SourceFile, options: ParserOptions) -> Self {
        let text = source.text();
        let lexer = Lexer::new(text, LexerOptions { mode: options.mode, lang: options.lang });
        Self::with_lexer(source, text, lexer, options, false)
    }

    fn new_range(source: &'a SourceFile, options: ParserOptions, span: Span) -> Self {
        let full = source.text();
        let mut end = (span.end as usize).min(full.len());
        while !full.is_char_boundary(end) {
            end -= 1;
        }
        let text = &full[..end];
        let lexer = Lexer::new_at(text, span.start as usize, LexerOptions { mode: options.mode, lang: options.lang });
        Self::with_lexer(source, text, lexer, options, true)
    }

    fn with_lexer(
        source: &'a SourceFile,
        text: &'a str,
        lexer: Lexer<'a>,
        options: ParserOptions,
        ranged: bool,
    ) -> Self {
        let mut parser = Self {
            source,
            text,
            lexer,
            options,
            scientific: options.lang == Language::Scientific,
            preview: VecDeque::new(),
            prev: Token::new(TokenKind::Invalid, 0, 0),
            cur: Token::new(TokenKind::Invalid, 0, 0),
            in_code_section: false,
            block_level: 0,
            expression_depth: 0,
            expression_level: 0,
            allow_newline_level: 0,
            depth_limit_reached: false,
            has_fatal_error: false,
            messages: Vec::new(),
            block_last: Vec::new(),
            for_options: Vec::new(),
            interpolated_quotes: Vec::new(),
            stack_base: crate::stack::marker(),
            ranged,
            names: Vec::new(),
        };
        parser.next_token();
        parser
    }

    fn run(&mut self) -> Block {
        if self.options.mode == ScriptMode::ScriptOnly {
            self.in_code_section = true;
        }
        match self.parse_block(Ctx::new(Node::Page, 0), Parent::Page, true) {
            Ok((block, _)) => block,
            Err(Fatal) => Block::default(),
        }
    }

    // ----------------------------------------------------------------------
    // Token stream
    // ----------------------------------------------------------------------

    fn is_hidden(&self, kind: TokenKind) -> bool {
        matches!(kind, TokenKind::Comment | TokenKind::CommentMulti | TokenKind::Whitespace | TokenKind::WhitespaceFull)
            || (kind == TokenKind::NewLine && self.allow_newline_level > 0)
    }

    fn next_token(&mut self) {
        self.prev = self.cur;
        while let Some(token) = self.preview.pop_front() {
            if !self.is_hidden(token.kind) {
                self.cur = token;
                return;
            }
        }
        loop {
            let token = self.lexer.next_token();
            if token.kind == TokenKind::Eof || !self.is_hidden(token.kind) {
                self.cur = token;
                return;
            }
        }
    }

    fn peek_token(&mut self) -> Token {
        for token in &self.preview {
            if !self.is_hidden(token.kind) {
                return *token;
            }
        }
        loop {
            let token = self.lexer.next_token();
            self.preview.push_back(token);
            if token.kind == TokenKind::Eof || !self.is_hidden(token.kind) {
                return token;
            }
        }
    }

    #[inline]
    fn kind(&self) -> TokenKind {
        self.cur.kind
    }

    fn token_text(&self, token: Token) -> &'a str {
        if token.kind == TokenKind::Eof {
            return "<eof>";
        }
        self.text.get(token.span.range()).unwrap_or("<error>")
    }

    fn cur_text(&self) -> &'a str {
        self.token_text(self.cur)
    }

    fn text_for_log(&self, token: Token) -> String {
        let text = self.token_text(token);
        if !text.chars().any(char::is_control) {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len() + 8);
        for c in text.chars() {
            match c {
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\x0b' => out.push_str("\\v"),
                '\x0c' => out.push_str("\\f"),
                '\x08' => out.push_str("\\b"),
                '\x07' => out.push_str("\\a"),
                '\0' => out.push_str("\\0"),
                c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out
    }

    fn cur_log(&self) -> String {
        self.text_for_log(self.cur)
    }

    fn is_previous_char_whitespace(&self) -> bool {
        if self.cur.kind == TokenKind::Eof {
            return false;
        }
        let start = self.cur.span.start as usize;
        self.text.get(..start).and_then(|s| s.chars().next_back()).is_some_and(char::is_whitespace)
    }

    #[inline]
    fn cur_start(&self) -> u32 {
        self.cur.span.start
    }

    #[inline]
    fn prev_end(&self) -> u32 {
        self.prev.span.end
    }

    fn span_from(&self, start: u32) -> Span {
        Span::new(start, self.prev_end().max(start))
    }

    // ----------------------------------------------------------------------
    // Diagnostics
    // ----------------------------------------------------------------------

    fn loc_token(&self, token: Token) -> Loc {
        Loc { span: token.span, eof: token.kind == TokenKind::Eof }
    }

    fn loc_cur(&self) -> Loc {
        self.loc_token(self.cur)
    }

    fn loc_offset(&self, offset: u32) -> Loc {
        Loc { span: Span::empty(offset), eof: false }
    }

    /// Location of the last character of the previous token.
    fn loc_prev_end(&self) -> Loc {
        if self.prev.kind == TokenKind::Eof {
            return Loc { span: self.prev.span, eof: true };
        }
        self.loc_offset(self.prev.span.end.saturating_sub(1).max(self.prev.span.start))
    }

    fn log(&mut self, loc: Loc, message: String, fatal: bool) {
        let position = if loc.eof && !self.ranged {
            Position::EOF
        } else if loc.eof {
            self.source.position(self.text.len() as u32)
        } else {
            self.source.position(loc.span.start)
        };
        let location = Location { file: self.source.name_arc().clone(), span: loc.span, position };
        self.messages.push(Diagnostic::error(codes::SYNTAX, Category::Parser, message).with_location(location));
        if fatal {
            self.has_fatal_error = true;
        }
    }

    fn log_cur(&mut self, message: String) {
        let loc = self.loc_cur();
        self.log(loc, message, false);
    }

    fn log_node(&mut self, node: Node, loc: Loc, message: &str) {
        let (type_name, example) = node.syntax();
        let in_message = if message.ends_with("after") { "" } else { " in" };
        self.log(loc, format!("Error while parsing {type_name}: {message}{in_message}: {example}"), false);
    }

    fn enter_expression(&mut self) -> PResult<()> {
        self.expression_depth += 1;
        if !crate::stack::CAN_GROW && self.stack_base.abs_diff(crate::stack::marker()) > STACK_BUDGET {
            let loc = self.loc_token(self.prev);
            self.log(loc, "The parser recursive depth limit was reached near a stack overflow".to_string(), true);
            return Err(Fatal);
        }
        let limit = self.options.expression_depth_limit;
        let effective = if limit == 0 { HARD_DEPTH_LIMIT } else { limit.min(HARD_DEPTH_LIMIT) };
        if self.expression_depth > effective {
            let loc = self.loc_token(self.prev);
            if limit == 0 || limit > HARD_DEPTH_LIMIT {
                self.log(loc, "The parser recursive depth limit was reached near a stack overflow".to_string(), true);
            } else if !self.depth_limit_reached {
                self.log(
                    loc,
                    format!("The statement depth limit `{limit}` was reached when parsing this statement"),
                    true,
                );
                self.depth_limit_reached = true;
            }
            return Err(Fatal);
        }
        Ok(())
    }

    fn leave_expression(&mut self) {
        self.expression_depth = self.expression_depth.saturating_sub(1);
    }

    // ----------------------------------------------------------------------
    // Token expectations
    // ----------------------------------------------------------------------

    /// Consumes the current token, logging an error if it is not `expected`.
    fn expect_token(&mut self, expected: TokenKind) {
        if self.kind() != expected {
            let message = format!(
                "Unexpected token found `{}` while expecting `{}`.",
                self.cur_log(),
                expected.text().unwrap_or("")
            );
            self.log_cur(message);
        }
        self.next_token();
    }

    fn expect_keyword(&mut self, keyword: &str) {
        if self.cur_text() != keyword || self.kind() == TokenKind::Eof {
            let message = format!("Unexpected keyword found `{}` while expecting `{keyword}`.", self.cur_log());
            self.log_cur(message);
        }
        self.next_token();
    }

    fn expect_end_of_statement(&mut self) -> bool {
        match self.kind() {
            TokenKind::NewLine | TokenKind::SemiColon => {
                self.next_token();
                true
            }
            TokenKind::CodeExit | TokenKind::Eof => true,
            _ => {
                let message = format!("Invalid token found `{}`. Expecting <EOL>/end of line.", self.cur_log());
                let loc = self.loc_cur();
                self.log(loc, message, true);
                false
            }
        }
    }

    // ----------------------------------------------------------------------
    // Statements
    // ----------------------------------------------------------------------

    fn parse_block(
        &mut self,
        parent_ctx: Ctx,
        parent: Parent,
        parse_eos_after_end: bool,
    ) -> PResult<(Block, Option<Stmt>)> {
        crate::stack::grow(|| self.parse_block_inner(parent_ctx, parent, parse_eos_after_end))
    }

    fn parse_block_inner(
        &mut self,
        parent_ctx: Ctx,
        parent: Parent,
        parse_eos_after_end: bool,
    ) -> PResult<(Block, Option<Stmt>)> {
        self.block_level += 1;
        self.enter_expression()?;
        let start = self.cur_start();
        self.block_last.push(Last::Empty);
        let mut stmts = Vec::new();
        let mut attach = None;
        let has_end;
        loop {
            let step = self.try_parse_statement(parent, parse_eos_after_end, &mut attach)?;
            if !step.next {
                has_end = step.has_end;
                break;
            }
            if let Some(stmt) = step.stmt {
                if let Some(last) = self.block_last.last_mut() {
                    *last = match stmt.kind {
                        StmtKind::Raw { .. } => Last::Raw(stmt.span),
                        _ => Last::Other,
                    };
                }
                stmts.push(stmt);
            }
            if step.has_end {
                if self.block_level == 1 {
                    let loc = self.loc_prev_end();
                    self.log_node(
                        parent_ctx.node,
                        loc,
                        "Found <end> statement without a corresponding beginning of a block",
                    );
                }
                has_end = true;
                break;
            }
        }
        if !has_end && self.block_level > 1 {
            let loc = self.loc_token(self.prev);
            self.log_node(parent_ctx.node, loc, "The <end> statement was not found");
        }
        self.block_last.pop();
        self.leave_expression();
        self.block_level -= 1;
        Ok((Block { stmts, span: self.span_from(start) }, attach))
    }

    fn try_parse_statement(
        &mut self,
        parent: Parent,
        parse_eos_after_end: bool,
        attach: &mut Option<Stmt>,
    ) -> PResult<Step> {
        loop {
            if self.has_fatal_error {
                return Ok(Step { next: false, stmt: None, has_end: false });
            }
            let mut step = Step { next: true, stmt: None, has_end: false };
            match self.kind() {
                TokenKind::Eof => step.next = false,
                TokenKind::Raw | TokenKind::Escape => {
                    let stmt = self.parse_raw_statement();
                    if parent == Parent::Case {
                        continue;
                    }
                    step.stmt = Some(stmt);
                }
                TokenKind::CodeEnter | TokenKind::CodeExit | TokenKind::EscapeEnter | TokenKind::EscapeExit => {
                    step.stmt = Some(self.parse_escape_statement());
                }
                kind if self.in_code_section => match kind {
                    TokenKind::NewLine | TokenKind::SemiColon => {
                        self.next_token();
                        continue;
                    }
                    TokenKind::Identifier | TokenKind::IdentifierSpecial => {
                        let identifier = self.cur_text();
                        self.parse_scriban_statement(identifier, parent, parse_eos_after_end, attach, &mut step)?;
                    }
                    _ => {
                        if self.is_start_of_expression() {
                            step.stmt = Some(self.parse_expression_statement()?);
                        } else {
                            step.next = false;
                            let message = format!("Unexpected token {}", self.cur_log());
                            self.log_cur(message);
                        }
                    }
                },
                _ => {
                    step.next = false;
                    let message = format!("Unexpected token {} while not in a code block {{ ... }}", self.cur_log());
                    self.log_cur(message);
                }
            }
            return Ok(step);
        }
    }

    fn check_not_in_case(&mut self, parent: Parent, token: Token) {
        if parent == Parent::Case {
            let message = format!(
                "Unexpected statement/expression `{}` in the body of a `case` statement. Only `when`/`else` are expected.",
                self.text_for_log(token)
            );
            let loc = self.loc_token(token);
            self.log(loc, message, false);
        }
    }

    fn parse_scriban_statement(
        &mut self,
        identifier: &str,
        parent: Parent,
        parse_eos_after_end: bool,
        attach: &mut Option<Stmt>,
        step: &mut Step,
    ) -> PResult<()> {
        let start_token = self.cur;
        match identifier {
            "end" => {
                step.has_end = true;
                let start = self.cur_start();
                self.expect_keyword("end");
                if parse_eos_after_end {
                    self.expect_end_of_statement();
                }
                step.stmt = Some(Stmt { kind: StmtKind::End, span: self.span_from(start) });
            }
            "wrap" => {
                self.check_not_in_case(parent, start_token);
                step.stmt = Some(self.parse_wrap_statement()?);
            }
            "if" => {
                self.check_not_in_case(parent, start_token);
                step.stmt = Some(self.parse_if_statement(false)?);
            }
            "case" => {
                self.check_not_in_case(parent, start_token);
                step.stmt = Some(self.parse_case_statement()?);
            }
            "when" => {
                let when = self.parse_when_statement()?;
                match parent {
                    Parent::When => *attach = Some(when),
                    Parent::Case => step.stmt = Some(when),
                    _ => {
                        step.next = false;
                        let loc = self.loc_token(start_token);
                        self.log(
                            loc,
                            "A `when` condition must be preceded by another `when`/`else`/`case` condition".to_string(),
                            false,
                        );
                    }
                }
                step.has_end = true;
            }
            "else" => {
                let next = self.parse_else_statement()?;
                match parent {
                    Parent::If | Parent::When => *attach = Some(next),
                    Parent::For => {
                        if matches!(next.kind, StmtKind::Else(_)) {
                            *attach = Some(next);
                        } else {
                            let loc = self.loc_offset(next.span.start);
                            self.log(loc, "Invalid if/else combination within a for statement.".to_string(), false);
                        }
                    }
                    _ => {
                        step.next = false;
                        let loc = self.loc_token(start_token);
                        self.log(
                            loc,
                            "A else condition must be preceded by another if/else/when condition or a for loop."
                                .to_string(),
                            false,
                        );
                    }
                }
                step.has_end = true;
            }
            "for" | "tablerow" | "while" if !(self.scientific && identifier == "tablerow") => {
                self.check_not_in_case(parent, start_token);
                if self.peek_token().kind == TokenKind::Dot {
                    step.stmt = Some(self.parse_expression_statement()?);
                } else if identifier == "while" {
                    step.stmt = Some(self.parse_while_statement()?);
                } else {
                    let kind = if identifier == "for" { ForKind::For } else { ForKind::TableRow };
                    step.stmt = Some(self.parse_for_statement(kind)?);
                }
            }
            "with" => {
                self.check_not_in_case(parent, start_token);
                step.stmt = Some(self.parse_with_statement()?);
            }
            "import" => {
                self.check_not_in_case(parent, start_token);
                let start = self.cur_start();
                self.expect_keyword("import");
                let expr = self.expect_and_parse_expression(
                    Ctx::new(Node::Import, start),
                    false,
                    0,
                    None,
                    Mode::Default,
                    true,
                )?;
                self.expect_end_of_statement();
                step.stmt = Some(Stmt {
                    kind: StmtKind::Import(expr.unwrap_or_else(|| self.error_expr())),
                    span: self.span_from(start),
                });
            }
            "readonly" => {
                self.check_not_in_case(parent, start_token);
                let start = self.cur_start();
                self.expect_keyword("readonly");
                let variable = self.expect_and_parse_variable(Ctx::new(Node::ReadOnly, start))?;
                self.expect_end_of_statement();
                step.stmt = Some(Stmt {
                    kind: match variable {
                        Some(variable) => StmtKind::ReadOnly(variable),
                        None => StmtKind::Nop,
                    },
                    span: self.span_from(start),
                });
            }
            "break" | "continue" => {
                self.check_not_in_case(parent, start_token);
                let start = self.cur_start();
                self.expect_keyword(identifier);
                self.expect_end_of_statement();
                step.stmt = Some(Stmt {
                    kind: if identifier == "break" { StmtKind::Break } else { StmtKind::Continue },
                    span: self.span_from(start),
                });
            }
            "func" => {
                self.check_not_in_case(parent, start_token);
                let decl = self.parse_function(false)?;
                let span = decl.span;
                step.stmt = Some(Stmt { kind: StmtKind::Function(Arc::new(decl)), span });
            }
            "ret" => {
                self.check_not_in_case(parent, start_token);
                let start = self.cur_start();
                self.expect_keyword("ret");
                let expr = if self.is_start_of_expression() {
                    self.parse_expression(Ctx::new(Node::Return, start), false, 0, Mode::Default, true)?
                } else {
                    None
                };
                self.expect_end_of_statement();
                step.stmt = Some(Stmt { kind: StmtKind::Return(expr), span: self.span_from(start) });
            }
            "capture" => {
                self.check_not_in_case(parent, start_token);
                let start = self.cur_start();
                self.expect_keyword("capture");
                let ctx = Ctx::new(Node::Capture, start);
                let target = self.expect_and_parse_expression(ctx, false, 0, None, Mode::Default, true)?;
                self.expect_end_of_statement();
                let (body, _) = self.parse_block(ctx, Parent::Capture, true)?;
                step.stmt = Some(Stmt {
                    kind: StmtKind::Capture(Box::new(CaptureStmt { target, body })),
                    span: self.span_from(start),
                });
            }
            _ => {
                self.check_not_in_case(parent, start_token);
                step.stmt = Some(self.parse_expression_statement()?);
            }
        }
        Ok(())
    }

    fn parse_raw_statement(&mut self) -> Stmt {
        let escape = self.kind() == TokenKind::Escape;
        let span = self.cur.span;
        self.next_token();
        Stmt { kind: StmtKind::Raw { text: span, escape }, span }
    }

    fn parse_escape_statement(&mut self) -> Stmt {
        let kind = self.kind();
        let is_escape = matches!(kind, TokenKind::EscapeEnter | TokenKind::EscapeExit);
        let is_code_enter = kind == TokenKind::CodeEnter;
        let is_enter = is_code_enter || kind == TokenKind::EscapeEnter;
        if is_code_enter {
            if self.in_code_section {
                self.log_cur("Unexpected token while already in a code block".to_string());
            }
        } else if !is_escape {
            if !self.in_code_section {
                self.log_cur(
                    "Unexpected code block exit '}}' while no code block enter '{{' has been found".to_string(),
                );
            } else if self.options.mode == ScriptMode::ScriptOnly {
                self.log_cur(
                    "Unexpected code clock exit '}}' while parsing in script only mode. '}}' is not allowed."
                        .to_string(),
                );
            }
        }
        self.in_code_section = is_code_enter;

        let token_text = self.cur_text();
        let whitespace_char =
            if is_enter { token_text.chars().next_back() } else { token_text.chars().next() }.unwrap_or(' ');
        let whitespace = match whitespace_char {
            '-' => WhitespaceMode::Greedy,
            '~' => WhitespaceMode::NonGreedy,
            _ => WhitespaceMode::None,
        };
        let mut escape_count = 0;
        if is_escape {
            let mut count = token_text.chars().count().saturating_sub(2);
            if whitespace_char != if is_enter { '{' } else { '}' } {
                count = count.saturating_sub(1);
            }
            escape_count = count as u32;
        }
        let span = self.cur.span;
        self.next_token();

        let mut indent = None;
        if is_code_enter && let Some(Last::Raw(raw)) = self.block_last.last().copied() {
            indent = Some(Arc::from(compute_indent(self.text, raw.end as usize)));
        }
        Stmt { kind: StmtKind::Escape(EscapeMarker { entering: is_enter, whitespace, escape_count, indent }), span }
    }

    fn parse_case_statement(&mut self) -> PResult<Stmt> {
        let start = self.cur_start();
        let ctx = Ctx::new(Node::Case, start);
        self.expect_keyword("case");
        let value = self.expect_and_parse_expression(ctx, false, 0, None, Mode::Default, false)?;
        let mut body = Block::default();
        if self.expect_end_of_statement() {
            body = self.parse_block(ctx, Parent::Case, true)?.0;
        }
        Ok(Stmt { kind: StmtKind::Case(Box::new(CaseStmt { value, body })), span: self.span_from(start) })
    }

    fn parse_when_statement(&mut self) -> PResult<Stmt> {
        let start = self.cur_start();
        let ctx = Ctx::new(Node::When, start);
        self.expect_keyword("when");
        let mut values = Vec::new();
        loop {
            if !self.is_start_of_expression() {
                break;
            }
            match self.parse_expression(ctx, false, 0, Mode::WhenExpression, false)? {
                Some(value) => values.push(value),
                None => break,
            }
            if matches!(self.kind(), TokenKind::Comma | TokenKind::DoubleVerticalBar) {
                self.next_token();
            }
        }
        if values.is_empty() {
            self.log_cur("When is expecting at least one value.".to_string());
        }
        let mut body = Block::default();
        let mut next = None;
        if self.expect_end_of_statement() {
            let (block, attached) = self.parse_block(ctx, Parent::When, true)?;
            body = block;
            next = attached.map(Box::new);
        }
        Ok(Stmt { kind: StmtKind::When(Box::new(WhenStmt { values, body, next })), span: self.span_from(start) })
    }

    fn parse_else_statement(&mut self) -> PResult<Stmt> {
        let next = self.peek_token();
        if next.kind == TokenKind::Identifier && self.token_text(next) == "if" {
            self.expect_keyword("else");
            return self.parse_if_statement(true);
        }
        let start = self.cur_start();
        let ctx = Ctx::new(Node::Else, start);
        self.expect_keyword("else");
        let mut body = Block::default();
        if self.expect_end_of_statement() {
            body = self.parse_block(ctx, Parent::Else, true)?.0;
        }
        Ok(Stmt { kind: StmtKind::Else(Box::new(ElseStmt { body })), span: self.span_from(start) })
    }

    fn parse_if_statement(&mut self, is_else_if: bool) -> PResult<Stmt> {
        let start = self.cur_start();
        let ctx = Ctx::new(Node::If, start);
        self.expect_keyword("if");
        let condition = self.expect_and_parse_expression(ctx, false, 0, None, Mode::Default, false)?;
        let mut then = Block::default();
        let mut else_branch = None;
        if self.expect_end_of_statement() {
            let (block, attached) = self.parse_block(ctx, Parent::If, true)?;
            then = block;
            else_branch = attached.map(Box::new);
        }
        Ok(Stmt {
            kind: StmtKind::If(Box::new(IfStmt { condition, then, else_branch, is_else_if })),
            span: self.span_from(start),
        })
    }

    /// Parses `variable in iterator options` (after the keyword).
    fn parse_for_header_inner(&mut self, ctx: Ctx, start: u32) -> PResult<ForHeader> {
        let variable = self.expect_and_parse_expression(ctx, false, 0, None, Mode::BasicExpression, true)?;
        let mut iterator = None;
        let mut options = Vec::new();
        if let Some(variable) = &variable {
            if !variable.is_variable_path() {
                let message = format!("Expecting a variable instead of `{}`", printer::expr_to_string(variable));
                let loc = self.loc_offset(start);
                self.log_node(Node::For, loc, &message);
            }
            if self.kind() != TokenKind::Identifier || self.cur_text() != "in" {
                let message = format!("Expecting 'in' word instead of `{}`", self.cur_log());
                let loc = self.loc_offset(start);
                self.log_node(Node::For, loc, &message);
            } else {
                self.expect_keyword("in");
            }
            self.for_options.push(Vec::new());
            let parsed = self.expect_and_parse_expression(ctx, false, 0, None, Mode::Default, true);
            options = self.for_options.pop().unwrap_or_default();
            iterator = parsed?;
        }
        Ok(ForHeader { variable, iterator, options })
    }

    fn parse_for_statement(&mut self, kind: ForKind) -> PResult<Stmt> {
        let start = self.cur_start();
        let ctx = Ctx::new(Node::For, start);
        self.expect_keyword(if kind == ForKind::For { "for" } else { "tablerow" });
        let header = self.parse_for_header_inner(ctx, start)?;
        let ForHeader { variable, iterator, options } = header;
        let mut body = Block::default();
        let mut else_body = None;
        if variable.is_some() && self.expect_end_of_statement() {
            let (block, attached) = self.parse_block(ctx, Parent::For, true)?;
            body = block;
            if let Some(Stmt { kind: StmtKind::Else(else_stmt), .. }) = attached {
                else_body = Some(else_stmt.body);
            }
        }
        Ok(Stmt {
            kind: StmtKind::For(Box::new(ForStmt { kind, variable, iterator, options, body, else_body })),
            span: self.span_from(start),
        })
    }

    fn parse_while_statement(&mut self) -> PResult<Stmt> {
        let start = self.cur_start();
        let ctx = Ctx::new(Node::While, start);
        self.expect_keyword("while");
        let condition = self.expect_and_parse_expression(ctx, false, 0, None, Mode::Default, false)?;
        let mut body = Block::default();
        if self.expect_end_of_statement() {
            body = self.parse_block(ctx, Parent::While, true)?.0;
        }
        Ok(Stmt { kind: StmtKind::While(Box::new(WhileStmt { condition, body })), span: self.span_from(start) })
    }

    fn parse_with_statement(&mut self) -> PResult<Stmt> {
        let start = self.cur_start();
        let ctx = Ctx::new(Node::With, start);
        self.expect_keyword("with");
        let target = self.expect_and_parse_expression(ctx, false, 0, None, Mode::Default, true)?;
        let mut body = Block::default();
        if self.expect_end_of_statement() {
            body = self.parse_block(ctx, Parent::With, true)?.0;
        }
        Ok(Stmt { kind: StmtKind::With(Box::new(WithStmt { target, body })), span: self.span_from(start) })
    }

    fn parse_wrap_statement(&mut self) -> PResult<Stmt> {
        let start = self.cur_start();
        let ctx = Ctx::new(Node::Wrap, start);
        self.expect_keyword("wrap");
        let target = self.expect_and_parse_expression(ctx, false, 0, None, Mode::Default, true)?;
        let mut body = Block::default();
        if self.expect_end_of_statement() {
            body = self.parse_block(ctx, Parent::Wrap, true)?.0;
        }
        Ok(Stmt {
            kind: StmtKind::Wrap(Box::new(WrapStmt { target, body: Arc::new(body) })),
            span: self.span_from(start),
        })
    }

    fn parse_function(&mut self, anonymous: bool) -> PResult<FunctionDecl> {
        let start = self.cur_start();
        let ctx = Ctx::new(Node::Function, start);
        let previous_level = self.expression_level;
        self.expression_level = 0;
        let result = self.parse_function_inner(ctx, anonymous);
        self.expression_level = previous_level;
        result
    }

    fn parse_function_inner(&mut self, ctx: Ctx, anonymous: bool) -> PResult<FunctionDecl> {
        let mut name = None;
        if anonymous {
            self.expect_keyword("do");
        } else {
            self.expect_keyword("func");
            name = self.expect_and_parse_variable(ctx)?;
        }
        let mut params = None;
        let mut header_end = self.prev_end();
        if self.kind() == TokenKind::OpenParen {
            self.next_token();
            let mut list = Vec::new();
            let mut has_variadic = false;
            let mut has_optionals = false;
            let mut is_first = true;
            let mut closed = false;
            loop {
                if self.kind() == TokenKind::CloseParen {
                    self.next_token();
                    closed = true;
                    break;
                }
                if !is_first {
                    if self.kind() == TokenKind::Comma {
                        self.next_token();
                    } else {
                        self.log_cur("Expecting a comma to separate arguments in a function call.".to_string());
                    }
                }
                is_first = false;
                if !self.is_start_of_expression() {
                    self.log_cur(
                        "Expecting an expression for argument function calls instead of this token.".to_string(),
                    );
                    break;
                }
                let param_start = self.cur_start();
                let Some(arg) = self.expect_and_parse_variable(ctx)? else {
                    break;
                };
                if arg.scope != VariableScope::Global {
                    let loc = self.loc_offset(arg.span.start);
                    self.log(loc, "Expecting only a simple name parameter for a function".to_string(), false);
                }
                let mut default = None;
                let mut variadic = false;
                if self.kind() == TokenKind::Equal {
                    if has_variadic {
                        let loc = self.loc_offset(arg.span.start);
                        self.log(
                            loc,
                            "Cannot declare an optional parameter after a variable parameter (`...`).".to_string(),
                            false,
                        );
                    }
                    has_optionals = true;
                    self.next_token();
                    let pctx = Ctx::new(Node::Parameter, param_start);
                    let value = self.expect_and_parse_expression(pctx, false, 0, None, Mode::Default, true)?;
                    match value {
                        Some(Expr { kind: ExprKind::Literal(literal), .. }) => default = Some(literal),
                        _ => {
                            let loc = self.loc_offset(arg.span.start);
                            self.log(
                                loc,
                                "Expecting only a literal for an optional parameter value.".to_string(),
                                false,
                            );
                        }
                    }
                } else if self.kind() == TokenKind::TripleDot {
                    if has_variadic {
                        let loc = self.loc_offset(arg.span.start);
                        self.log(loc, "Cannot declare multiple variable parameters.".to_string(), false);
                    }
                    has_variadic = true;
                    has_optionals = true;
                    variadic = true;
                    self.next_token();
                } else if has_optionals {
                    let loc = self.loc_offset(arg.span.start);
                    self.log(loc, "Cannot declare a normal parameter after an optional parameter.".to_string(), false);
                }
                list.push(Param { name: arg, default, variadic, span: self.span_from(param_start) });
            }
            if !closed {
                self.log_cur("Expecting a closing parenthesis for a function call.".to_string());
            }
            header_end = self.prev_end();
            params = Some(list);
        }
        let _ = header_end;
        self.expect_end_of_statement();
        let (body, _) = self.parse_block(ctx, Parent::Function, !anonymous)?;
        Ok(make_function(name, params, FunctionBody::Block(body), self.source.clone(), self.span_from(ctx.start)))
    }

    fn parse_expression_statement(&mut self) -> PResult<Stmt> {
        let start = self.cur_start();
        let ctx = Ctx::new(Node::ExprStmt, start);
        let expr = if self.is_start_of_expression() {
            self.parse_expression(ctx, false, 0, Mode::Default, true)?
        } else {
            let message = format!("Expecting <expression> instead of `{}`", self.cur_log());
            let loc = self.loc_cur();
            self.log_node(Node::ExprStmt, loc, &message);
            None
        };
        let Some(expr) = expr else {
            return Ok(Stmt { kind: StmtKind::Expr(self.error_expr()), span: self.span_from(start) });
        };
        if let ExprKind::Function(decl) = &expr.kind
            && decl.name.is_some()
        {
            return Ok(Stmt { kind: StmtKind::Function(decl.clone()), span: expr.span });
        }
        self.expect_end_of_statement();
        Ok(Stmt { kind: StmtKind::Expr(expr), span: self.span_from(start) })
    }

    fn expect_and_parse_variable(&mut self, ctx: Ctx) -> PResult<Option<Variable>> {
        if matches!(self.kind(), TokenKind::Identifier | TokenKind::IdentifierSpecial) {
            let expr = self.parse_variable()?;
            if let ExprKind::Variable(variable) = expr.kind {
                return Ok(Some(variable));
            }
            let message = format!("Unexpected variable `{}`", printer::expr_to_string(&expr));
            let loc = self.loc_offset(ctx.start);
            self.log_node(ctx.node, loc, &message);
        } else {
            let message = format!("Expecting a variable instead of `{}`", self.cur_log());
            let loc = self.loc_offset(ctx.start);
            self.log_node(ctx.node, loc, &message);
        }
        Ok(None)
    }

    // ----------------------------------------------------------------------
    // Expressions
    // ----------------------------------------------------------------------

    fn error_expr(&self) -> Expr {
        Expr::new(ExprKind::Error, Span::empty(self.cur.span.start))
    }

    fn is_starting_as_unary(&self) -> bool {
        match self.kind() {
            TokenKind::Exclamation
            | TokenKind::Minus
            | TokenKind::Plus
            | TokenKind::Arroba
            | TokenKind::DoublePlus
            | TokenKind::DoubleMinus => true,
            TokenKind::Caret => !self.scientific,
            TokenKind::DoubleCaret => self.scientific,
            _ => false,
        }
    }

    fn is_start_of_expression(&self) -> bool {
        self.is_starting_as_unary()
            || matches!(
                self.kind(),
                TokenKind::Identifier
                    | TokenKind::IdentifierSpecial
                    | TokenKind::Integer
                    | TokenKind::HexaInteger
                    | TokenKind::BinaryInteger
                    | TokenKind::Float
                    | TokenKind::String
                    | TokenKind::BeginInterpolatedString
                    | TokenKind::ContinuationInterpolatedString
                    | TokenKind::EndingInterpolatedString
                    | TokenKind::InterpolatedString
                    | TokenKind::ImplicitString
                    | TokenKind::VerbatimString
                    | TokenKind::OpenParen
                    | TokenKind::OpenBrace
                    | TokenKind::OpenBracket
            )
    }

    fn is_pipe(&self) -> bool {
        match self.kind() {
            TokenKind::PipeGreater => true,
            TokenKind::VerticalBar => !self.scientific,
            _ => false,
        }
    }

    fn try_binary_operator(&self) -> Option<BinaryOp> {
        Some(match self.kind() {
            TokenKind::Asterisk => BinaryOp::Multiply,
            TokenKind::Divide => BinaryOp::Divide,
            TokenKind::DoubleDivide => BinaryOp::DivideRound,
            TokenKind::Plus => BinaryOp::Add,
            TokenKind::Minus => BinaryOp::Subtract,
            TokenKind::Percent => BinaryOp::Modulus,
            TokenKind::DoubleLessThan => BinaryOp::ShiftLeft,
            TokenKind::DoubleGreaterThan => BinaryOp::ShiftRight,
            TokenKind::DoubleQuestion => BinaryOp::EmptyCoalescing,
            TokenKind::QuestionExclamation => BinaryOp::NotEmptyCoalescing,
            TokenKind::DoubleAmp => BinaryOp::And,
            TokenKind::DoubleVerticalBar => BinaryOp::Or,
            TokenKind::DoubleEqual => BinaryOp::CompareEqual,
            TokenKind::ExclamationEqual => BinaryOp::CompareNotEqual,
            TokenKind::Greater => BinaryOp::CompareGreater,
            TokenKind::GreaterEqual => BinaryOp::CompareGreaterOrEqual,
            TokenKind::Less => BinaryOp::CompareLess,
            TokenKind::LessEqual => BinaryOp::CompareLessOrEqual,
            TokenKind::DoubleDot => BinaryOp::RangeInclude,
            TokenKind::DoubleDotLess => BinaryOp::RangeExclude,
            TokenKind::Caret if self.scientific => BinaryOp::Power,
            TokenKind::Amp if self.scientific => BinaryOp::BinaryAnd,
            TokenKind::VerticalBar if self.scientific => BinaryOp::BinaryOr,
            _ => return None,
        })
    }

    fn assign_operator(&self) -> Option<AssignOp> {
        Some(match self.kind() {
            TokenKind::Equal => AssignOp::Assign,
            TokenKind::PlusEqual => AssignOp::Add,
            TokenKind::MinusEqual => AssignOp::Subtract,
            TokenKind::AsteriskEqual => AssignOp::Multiply,
            TokenKind::DivideEqual => AssignOp::Divide,
            TokenKind::DoubleDivideEqual => AssignOp::DivideRound,
            TokenKind::PercentEqual => AssignOp::Modulus,
            _ => return None,
        })
    }

    fn expect_and_parse_expression(
        &mut self,
        parent: Ctx,
        parent_expr: bool,
        precedence: u32,
        message: Option<&'static str>,
        mode: Mode,
        allow_assignment: bool,
    ) -> PResult<Option<Expr>> {
        if self.is_start_of_expression() {
            return self.parse_expression(parent, parent_expr, precedence, mode, allow_assignment);
        }
        // `message` is the text before the current token; the diagnostic is
        // only built here, on the error path
        let message = format!("{}{}`", message.unwrap_or("Expecting <expression> instead of `"), self.cur_log());
        let loc = self.loc_cur();
        self.log_node(parent.node, loc, &message);
        Ok(None)
    }

    fn parse_expression(
        &mut self,
        parent: Ctx,
        parent_expr: bool,
        precedence: u32,
        mode: Mode,
        allow_assignment: bool,
    ) -> PResult<Option<Expr>> {
        self.expression_level += 1;
        let depth_before = self.expression_depth;
        let result =
            crate::stack::grow(|| self.parse_expression_inner(parent, parent_expr, precedence, mode, allow_assignment));
        self.expression_depth = depth_before;
        self.expression_level -= 1;
        result
    }

    fn parse_expression_inner(
        &mut self,
        parent: Ctx,
        parent_expr: bool,
        precedence: u32,
        original_mode: Mode,
        allow_assignment: bool,
    ) -> PResult<Option<Expr>> {
        self.enter_expression()?;
        let mut st = ExprState {
            parent,
            parent_expr,
            precedence,
            entering_precedence: precedence,
            original_mode,
            mode: if original_mode == Mode::WhenExpression { Mode::Default } else { original_mode },
            allow_assignment,
            function_call: None,
            expression_count: 0,
        };
        loop {
            st.expression_count += 1;
            let mut left = match self.parse_primary(&mut st)? {
                Primary::Left(left) => left,
                Primary::Return(result) => return Ok(result),
            };
            let mut next = false;
            if !matches!(left.kind, ExprKind::Function(_)) {
                loop {
                    match self.expression_step(&mut st, &mut left)? {
                        Flow::Continue => {}
                        Flow::Break => break,
                        Flow::Next => {
                            next = true;
                            break;
                        }
                        Flow::Return(result) => return Ok(result),
                    }
                }
            }
            if next {
                continue;
            }
            if let Some(mut call) = st.function_call.take() {
                call.push(left);
                return Ok(Some(call.finish()));
            }
            return Ok(Some(left));
        }
    }

    #[inline(never)]
    fn parse_primary(&mut self, st: &mut ExprState) -> PResult<Primary> {
        let left = match self.kind() {
            TokenKind::Identifier | TokenKind::IdentifierSpecial => {
                let left = self.parse_variable()?;
                if let ExprKind::Variable(variable) = &left.kind
                    && variable.is_block_delegate()
                {
                    if st.expression_count != 1 || self.expression_level > 1 {
                        self.log_cur("Cannot use block delegate $$ in a nested expression".to_string());
                    }
                    if st.parent.node != Node::ExprStmt {
                        let loc = self.loc_offset(st.parent.start);
                        self.log_node(
                            st.parent.node,
                            loc,
                            "Cannot use block delegate $$ outside an expression statement",
                        );
                    }
                    return Ok(Primary::Return(Some(left)));
                }
                Some(left)
            }
            TokenKind::Integer => Some(self.parse_integer()),
            TokenKind::HexaInteger => Some(self.parse_hexa_integer()),
            TokenKind::BinaryInteger => Some(self.parse_binary_integer()),
            TokenKind::Float => Some(self.parse_float()),
            TokenKind::String => Some(self.parse_string()),
            TokenKind::ImplicitString => {
                let span = self.cur.span;
                let value = self.cur_text();
                self.next_token();
                Some(Expr::new(ExprKind::Literal(Literal::String(Arc::from(value), QuoteKind::Double)), span))
            }
            TokenKind::BeginInterpolatedString | TokenKind::InterpolatedString => {
                Some(self.parse_interpolated_string()?)
            }
            TokenKind::ContinuationInterpolatedString => Some(self.parse_interpolated_string_part()),
            TokenKind::VerbatimString => Some(self.parse_verbatim_string()),
            TokenKind::OpenParen => Some(self.parse_parenthesis()?),
            TokenKind::OpenBrace => Some(self.parse_object_initializer()?),
            TokenKind::OpenInterpolatedBrace => Some(self.parse_interpolated_expression()?),
            TokenKind::OpenBracket => Some(self.parse_array_initializer()?),
            TokenKind::DoublePlus | TokenKind::DoubleMinus => Some(self.parse_increment_decrement(st.mode)?),
            _ if self.is_starting_as_unary() => Some(self.parse_unary(st.mode)?),
            _ => None,
        };
        match left {
            Some(left) => Ok(Primary::Left(left)),
            None => {
                let message = match &st.function_call {
                    Some(call) => format!(
                        "Unexpected token `{}` while parsing function call `{}`",
                        self.cur_log(),
                        printer::expr_to_string(&call.preview())
                    ),
                    None => format!("Unexpected token `{}` while parsing expression", self.cur_log()),
                };
                self.log_cur(message);
                Ok(Primary::Return(None))
            }
        }
    }

    /// One iteration of the postfix/infix loop of the expression parser.
    #[inline(never)]
    fn expression_step(&mut self, st: &mut ExprState, left: &mut Expr) -> PResult<Flow> {
        if matches!(
            self.kind(),
            TokenKind::EndingInterpolatedString
                | TokenKind::CloseInterpolatedBrace
                | TokenKind::ContinuationInterpolatedString
                | TokenKind::OpenInterpolatedBrace
        ) {
            return Ok(Flow::Break);
        }
        if matches!(self.kind(), TokenKind::Dot | TokenKind::QuestionDot) {
            return self.step_member(left);
        }
        if matches!(self.kind(), TokenKind::DoublePlus | TokenKind::DoubleMinus) {
            self.step_postfix_increment(left);
        }
        if self.kind() == TokenKind::OpenBracket
            && (left.is_variable_path() || matches!(left.kind, ExprKind::Literal(_) | ExprKind::Call(_)))
            && !self.is_previous_char_whitespace()
        {
            return self.step_indexer(st, left);
        }
        if st.mode == Mode::BasicExpression || st.parent.node == Node::Unary(UnaryOp::FunctionAlias) {
            return Ok(Flow::Break);
        }
        if st.mode != Mode::DefaultNoNamedArgument && self.kind() == TokenKind::Colon {
            return self.step_named_argument(st, left);
        }
        if self.kind() == TokenKind::Equal && function_declaration_shape(left).is_some() {
            return self.step_inline_function(st, left);
        }
        if let Some(op) = self.assign_operator() {
            return self.step_assign(st, left, op);
        }
        if let Some(op) = self.try_binary_operator() {
            if st.original_mode == Mode::WhenExpression && op == BinaryOp::Or {
                return Ok(Flow::Break);
            }
            return self.step_binary(st, left, op, op.precedence(), false);
        }
        if self.kind() == TokenKind::Question {
            if st.precedence > 0 {
                return Ok(Flow::Break);
            }
            return self.step_conditional(st, left);
        }
        if self.is_start_of_expression() {
            if st.parent_expr {
                return Ok(Flow::Break);
            }
            return self.step_arguments(st, left);
        }
        if st.entering_precedence > 0 {
            return Ok(Flow::Break);
        }
        if !self.scientific && st.parent.node == Node::Pipe && st.function_call.is_none() && left.is_variable_path() {
            let target = take_expr(left);
            let span = target.span;
            *left = Expr::new(ExprKind::Call(Box::new(CallExpr { target, args: Vec::new(), explicit: false })), span);
        }
        if self.is_pipe() {
            return self.step_pipe(st, left);
        }
        Ok(Flow::Break)
    }

    #[inline(never)]
    fn step_member(&mut self, left: &mut Expr) -> PResult<Flow> {
        let next = self.peek_token();
        if next.kind != TokenKind::Identifier {
            let message = format!(
                "Invalid token `{:?}`. The dot operator is expected to be followed by a plain identifier",
                next.kind
            );
            let loc = self.loc_token(next);
            self.log(loc, message, false);
            return Ok(Flow::Return(Some(take_expr(left))));
        }
        self.enter_expression()?;
        let mut optional = self.kind() == TokenKind::QuestionDot;
        self.next_token();
        let member_text = self.cur_text();
        let start = left.span.start;
        let is_empty =
            (member_text == "empty" || member_text == "blank") && self.peek_token().kind == TokenKind::Question;
        if let ExprKind::Member(inner) = &left.kind {
            optional |= inner.optional;
        }
        let member = self.parse_variable()?;
        let ExprKind::Variable(member) = member.kind else {
            self.log_cur("Unexpected literal member `{member}`".to_string());
            return Ok(Flow::Return(None));
        };
        let target = take_expr(left);
        if is_empty {
            self.expect_token(TokenKind::Question);
            *left = Expr::new(ExprKind::IsEmpty(Box::new(IsEmptyExpr { target, member })), self.span_from(start));
        } else {
            *left =
                Expr::new(ExprKind::Member(Box::new(MemberExpr { target, member, optional })), self.span_from(start));
        }
        Ok(Flow::Continue)
    }

    #[inline(never)]
    fn step_postfix_increment(&mut self, left: &mut Expr) {
        if !left.is_variable_path() {
            self.log_cur(
                "The operand of an increment or decrement operator must be a variable, property or indexer".to_string(),
            );
        }
        let increment = self.kind() == TokenKind::DoublePlus;
        let start = left.span.start;
        self.next_token();
        let target = take_expr(left);
        *left =
            Expr::new(ExprKind::IncDec(Box::new(IncDecExpr { increment, post: true, target })), self.span_from(start));
    }

    #[inline(never)]
    fn step_indexer(&mut self, st: &mut ExprState, left: &mut Expr) -> PResult<Flow> {
        self.enter_expression()?;
        let start = left.span.start;
        self.expect_token(TokenKind::OpenBracket);
        let index = self.expect_and_parse_expression(
            Ctx::new(Node::Indexer, start),
            st.function_call.is_some(),
            0,
            Some("Expecting <index_expression> instead of `"),
            st.mode,
            true,
        )?;
        if self.kind() != TokenKind::CloseBracket {
            let message = format!("Unexpected `{}`. Expecting ']'", self.cur_log());
            self.log_cur(message);
        } else {
            self.next_token();
        }
        let index = index.unwrap_or_else(|| self.error_expr());
        let target = take_expr(left);
        *left = Expr::new(ExprKind::Index(Box::new(IndexExpr { target, index })), self.span_from(start));
        Ok(Flow::Continue)
    }

    #[inline(never)]
    fn step_named_argument(&mut self, st: &mut ExprState, left: &mut Expr) -> PResult<Flow> {
        let ExprKind::Variable(name) = &left.kind else {
            let loc = self.loc_offset(left.span.start);
            self.log(
                loc,
                "Expecting a simple global or local variable before `:` in order to create a named argument"
                    .to_string(),
                false,
            );
            return Ok(Flow::Break);
        };
        let name = name.clone();
        let start = left.span.start;
        self.next_token();
        let value = self.expect_and_parse_expression(st.parent, false, 0, None, Mode::Default, true)?;
        let span = self.span_from(start);
        *left = Expr::new(ExprKind::NamedArg(Box::new(NamedArgument { name, value, span })), span);
        Ok(Flow::Break)
    }

    #[inline(never)]
    fn step_inline_function(&mut self, st: &mut ExprState, left: &mut Expr) -> PResult<Flow> {
        let Some((name, params)) = function_declaration_shape(left) else {
            return Ok(Flow::Break);
        };
        if self.expression_level > 1 || !st.allow_assignment {
            let loc = self.loc_offset(left.span.start);
            self.log_node(Node::Call, loc, "Creating a function is only allowed for a top level assignment");
        }
        self.next_token();
        let body = self.parse_expression_statement()?;
        let span = Span::new(left.span.start, body.span.end.max(left.span.end));
        let decl =
            make_function(Some(name), Some(params), FunctionBody::Expr(Box::new(body)), self.source.clone(), span);
        *left = Expr::new(ExprKind::Function(Arc::new(decl)), span);
        Ok(Flow::Break)
    }

    #[inline(never)]
    fn step_assign(&mut self, st: &mut ExprState, left: &mut Expr, op: AssignOp) -> PResult<Flow> {
        let start = left.span.start;
        if !left.is_variable_path() || st.function_call.is_some() || self.expression_level > 1 || !st.allow_assignment {
            let loc = self.loc_offset(start);
            self.log_node(Node::Assign, loc, "Expression is only allowed for a top level assignment");
        }
        self.next_token();
        let value = self.expect_and_parse_expression(
            Ctx::new(Node::Assign, start),
            st.parent_expr,
            0,
            None,
            Mode::Default,
            true,
        )?;
        let value = value.unwrap_or_else(|| self.error_expr());
        let target = take_expr(left);
        *left = Expr::new(ExprKind::Assign(Box::new(AssignExpr { op, target, value })), self.span_from(start));
        Ok(Flow::Break)
    }

    /// Binary operator (or the implicit multiplication of scientific mode
    /// when `implicit` is set).
    #[inline(never)]
    fn step_binary(
        &mut self,
        st: &mut ExprState,
        left: &mut Expr,
        op: BinaryOp,
        new_precedence: u32,
        implicit: bool,
    ) -> PResult<Flow> {
        if new_precedence <= st.precedence {
            if st.entering_precedence == 0 {
                st.precedence = st.entering_precedence;
                return Ok(Flow::Continue);
            }
            return Ok(Flow::Break);
        }
        self.enter_expression()?;
        let start = left.span.start;
        let op_span = if implicit {
            Span::empty(start)
        } else {
            let span = self.cur.span;
            self.next_token();
            span
        };
        let right = self.expect_and_parse_expression(
            Ctx::new(Node::Binary, start),
            st.function_call.is_some() || st.parent_expr,
            new_precedence,
            Some("Expecting an <expression> to the right of the operator instead of `"),
            if implicit { Mode::Default } else { st.mode },
            true,
        )?;
        let right = right.unwrap_or_else(|| self.error_expr());
        let target = take_expr(left);
        *left = Expr::new(
            ExprKind::Binary(Box::new(BinaryExpr { op, left: target, right, op_span })),
            self.span_from(start),
        );
        Ok(Flow::Continue)
    }

    #[inline(never)]
    fn step_conditional(&mut self, st: &mut ExprState, left: &mut Expr) -> PResult<Flow> {
        if let Some(mut call) = st.function_call.take() {
            call.push(take_expr(left));
            *left = call.finish();
        }
        let start = left.span.start;
        let ctx = Ctx::new(Node::Conditional, start);
        self.expect_token(TokenKind::Question);
        let then_value = self.expect_and_parse_expression(ctx, false, 0, None, Mode::DefaultNoNamedArgument, true)?;
        self.expect_token(TokenKind::Colon);
        let else_value = self.expect_and_parse_expression(ctx, false, 0, None, Mode::DefaultNoNamedArgument, true)?;
        let then_value = then_value.unwrap_or_else(|| self.error_expr());
        let else_value = else_value.unwrap_or_else(|| self.error_expr());
        let condition = take_expr(left);
        *left = Expr::new(
            ExprKind::Conditional(Box::new(ConditionalExpr { condition, then_value, else_value })),
            self.span_from(start),
        );
        Ok(Flow::Break)
    }

    /// Function call arguments: named arguments, explicit `f(...)` calls,
    /// implicit `f a b` calls, and scientific implicit multiplication.
    #[inline(never)]
    fn step_arguments(&mut self, st: &mut ExprState, left: &mut Expr) -> PResult<Flow> {
        let param_container = st.parent.node == Node::For;
        if !self.scientific
            && self.kind() == TokenKind::Identifier
            && (param_container || self.peek_token().kind == TokenKind::Colon)
        {
            return self.step_named_arguments(st, left, param_container);
        }
        let explicit = self.kind() == TokenKind::OpenParen && !self.is_previous_char_whitespace();
        if st.function_call.is_none() || explicit {
            if self.scientific && !explicit {
                let precedence = BinaryOp::Multiply.precedence();
                return self.step_binary(st, left, BinaryOp::Multiply, precedence, true);
            }
            let pending = st.function_call.take();
            if explicit {
                self.step_explicit_call(left)?;
                st.function_call = pending;
                return Ok(Flow::Continue);
            }
            st.function_call = Some(PendingCall::new(take_expr(left)));
        } else if let Some(call) = &mut st.function_call {
            call.push(take_expr(left));
        }
        Ok(Flow::Next)
    }

    #[inline(never)]
    fn step_named_arguments(&mut self, st: &mut ExprState, left: &mut Expr, param_container: bool) -> PResult<Flow> {
        if !param_container {
            match &mut st.function_call {
                None => st.function_call = Some(PendingCall::new(left.clone())),
                Some(call) => call.push(left.clone()),
            }
        }
        loop {
            if self.kind() != TokenKind::Identifier || (!param_container && self.peek_token().kind != TokenKind::Colon)
            {
                break;
            }
            let start = self.cur_start();
            let variable = self.parse_variable()?;
            let ExprKind::Variable(name) = variable.kind else {
                let loc = self.loc_offset(variable.span.start);
                self.log(
                    loc,
                    "Invalid identifier passed as a named argument. Expecting a simple variable name".to_string(),
                    false,
                );
                break;
            };
            let mut value = None;
            if self.kind() == TokenKind::Colon {
                self.next_token();
                value = self.expect_and_parse_expression(st.parent, false, 0, None, Mode::BasicExpression, true)?;
            }
            let is_function = matches!(value, Some(Expr { kind: ExprKind::Function(_), .. }));
            let span = self.span_from(start);
            let argument = NamedArgument { name, value, span };
            if param_container {
                if let Some(options) = self.for_options.last_mut() {
                    options.push(argument);
                }
            } else if let Some(call) = &mut st.function_call {
                call.push(Expr::new(ExprKind::NamedArg(Box::new(argument)), span));
                if is_function {
                    break;
                }
            } else {
                break;
            }
        }
        if param_container || !self.is_start_of_expression() {
            if let Some(call) = st.function_call.take() {
                *left = call.finish();
            }
            if self.is_pipe() {
                return Ok(Flow::Continue);
            }
            return Ok(Flow::Break);
        }
        Ok(Flow::Next)
    }

    #[inline(never)]
    fn step_explicit_call(&mut self, left: &mut Expr) -> PResult<()> {
        self.enter_expression()?;
        let start = left.span.start;
        let call_ctx = Ctx::new(Node::Call, start);
        self.next_token();
        let mut args = Vec::new();
        let mut is_first = true;
        let mut closed = false;
        loop {
            if self.kind() == TokenKind::CloseParen {
                self.next_token();
                closed = true;
                break;
            }
            if !is_first {
                if self.kind() == TokenKind::Comma {
                    self.next_token();
                } else {
                    self.log_cur("Expecting a comma to separate arguments in a function call.".to_string());
                }
            }
            is_first = false;
            if self.is_start_of_expression() {
                match self.parse_expression(call_ctx, false, 0, Mode::Default, true)? {
                    Some(arg) => args.push(arg),
                    None => break,
                }
            } else {
                self.log_cur("Expecting an expression for argument function calls instead of this token.".to_string());
                break;
            }
        }
        if !closed {
            self.log_cur("Expecting a closing parenthesis for a function call.".to_string());
        }
        let target = take_expr(left);
        *left = Expr::new(ExprKind::Call(Box::new(CallExpr { target, args, explicit: true })), self.span_from(start));
        Ok(())
    }

    #[inline(never)]
    fn step_pipe(&mut self, st: &mut ExprState, left: &mut Expr) -> PResult<Flow> {
        if let Some(mut call) = st.function_call.take() {
            call.push(take_expr(left));
            *left = call.finish();
        }
        let start = left.span.start;
        let greater = self.kind() == TokenKind::PipeGreater;
        self.allow_newline_level += 1;
        self.next_token();
        self.allow_newline_level -= 1;
        let to = self.expect_and_parse_expression(Ctx::new(Node::Pipe, start), false, 0, None, Mode::Default, true)?;
        let to = to.unwrap_or_else(|| self.error_expr());
        let from = take_expr(left);
        Ok(Flow::Return(Some(Expr::new(
            ExprKind::Pipe(Box::new(PipeExpr { from, to, greater })),
            self.span_from(start),
        ))))
    }

    fn parse_variable(&mut self) -> PResult<Expr> {
        let token = self.cur;
        let span = token.span;
        let text = self.token_text(token);
        match text {
            "null" => {
                self.next_token();
                return Ok(Expr::new(ExprKind::Literal(Literal::Null), span));
            }
            "true" | "false" => {
                self.next_token();
                return Ok(Expr::new(ExprKind::Literal(Literal::Bool(text == "true")), span));
            }
            "do" => {
                let decl = self.parse_function(true)?;
                let span = decl.span;
                return Ok(Expr::new(ExprKind::Function(Arc::new(decl)), span));
            }
            "this" => {
                self.next_token();
                return Ok(Expr::new(ExprKind::This, span));
            }
            _ => {}
        }
        self.next_token();
        let mut scope = VariableScope::Global;
        let mut name = text;
        if let Some(rest) = text.strip_prefix('$') {
            scope = VariableScope::Local;
            name = rest;
            if let Ok(index) = rest.parse::<i32>()
                && !rest.starts_with('+')
            {
                let target = Expr::new(ExprKind::Variable(Variable::new("", VariableScope::Local, span)), span);
                let index = Expr::new(ExprKind::Literal(Literal::Int(i64::from(index))), span);
                return Ok(Expr::new(ExprKind::Index(Box::new(IndexExpr { target, index })), span));
            }
        } else if matches!(text, "for" | "while" | "tablerow") && self.kind() == TokenKind::Dot {
            let next = self.peek_token();
            if next.kind == TokenKind::Identifier {
                let loop_variable = self.token_text(next);
                let error = match loop_variable {
                    "first" | "even" | "odd" | "index" => None,
                    "last" | "changed" | "length" | "rindex" => {
                        (text == "while").then(|| format!("The loop variable <while.{loop_variable}> is invalid"))
                    }
                    "col" => (text != "tablerow").then(|| format!("The loop variable <{text}.col> is invalid")),
                    _ => Some(format!("The loop variable <{text}.{loop_variable}> is not supported")),
                };
                if let Some(message) = error {
                    let loc = self.loc_token(token);
                    self.log(loc, message, false);
                }
            } else {
                let message = format!(
                    "Invalid token `{}`. The loop variable <{text}> dot must be followed by an identifier",
                    self.cur_log()
                );
                let loc = self.loc_token(token);
                self.log(loc, message, false);
            }
        }
        let name = self.name(name);
        Ok(Expr::new(ExprKind::Variable(Variable::new(name, scope, span)), span))
    }

    /// The page's shared string for a variable or member name: every use of
    /// one name points to one allocation, so the interpreter can compare
    /// names by address before comparing their bytes (a loop variable and
    /// its reads, a member written and read back).
    ///
    /// A short list searched in order, without hashing: bounded work per
    /// name whatever the source holds, and nothing allocated for a page
    /// without names. Names past the first [`INTERNED_NAMES`] get their own
    /// string, which is only slower to compare.
    fn name(&mut self, name: &str) -> Arc<str> {
        let bytes = name.as_bytes();
        if let Some(shared) =
            self.names.iter().find(|n| n.len() == bytes.len() && n.as_bytes().first() == bytes.first() && ***n == *name)
        {
            return Arc::clone(shared);
        }
        let shared: Arc<str> = Arc::from(name);
        if self.names.len() < INTERNED_NAMES {
            self.names.push(Arc::clone(&shared));
        }
        shared
    }

    fn parse_unary(&mut self, mode: Mode) -> PResult<Expr> {
        let start = self.cur_start();
        let op = match self.kind() {
            TokenKind::Exclamation => UnaryOp::Not,
            TokenKind::Minus => UnaryOp::Negate,
            TokenKind::Plus => UnaryOp::Plus,
            TokenKind::Arroba => UnaryOp::FunctionAlias,
            _ => UnaryOp::ParametersExpand,
        };
        self.next_token();
        let context = Ctx::new(Node::Unary(op), start);
        let operand = self.expect_and_parse_expression(context, false, 200, None, mode.unary_operand(), true)?;
        let operand = operand.unwrap_or_else(|| self.error_expr());
        Ok(Expr::new(ExprKind::Unary(Box::new(UnaryExpr { op, operand })), self.span_from(start)))
    }

    fn parse_increment_decrement(&mut self, mode: Mode) -> PResult<Expr> {
        let start = self.cur_start();
        let increment = self.kind() == TokenKind::DoublePlus;
        self.next_token();
        let context = Ctx::new(Node::IncDec, start);
        let target = self.expect_and_parse_expression(context, false, 210, None, mode.unary_operand(), true)?;
        if !target.as_ref().is_some_and(Expr::is_variable_path) {
            self.log_cur(
                "The operand of an increment or decrement operator must be a variable, property or indexer".to_string(),
            );
        }
        let target = target.unwrap_or_else(|| self.error_expr());
        Ok(Expr::new(ExprKind::IncDec(Box::new(IncDecExpr { increment, post: false, target })), self.span_from(start)))
    }

    fn parse_parenthesis(&mut self) -> PResult<Expr> {
        let start = self.cur_start();
        self.expect_token(TokenKind::OpenParen);
        let inner =
            self.expect_and_parse_expression(Ctx::new(Node::Nested, start), false, 0, None, Mode::Default, true)?;
        if self.kind() == TokenKind::CloseParen {
            self.next_token();
        } else {
            let message = format!("Invalid token `{}`. Expecting a closing `)`.", self.cur_log());
            self.log_cur(message);
        }
        let inner = inner.unwrap_or_else(|| self.error_expr());
        Ok(Expr::new(ExprKind::Nested(Box::new(inner)), self.span_from(start)))
    }

    fn parse_array_initializer(&mut self) -> PResult<Expr> {
        self.enter_expression()?;
        let start = self.cur_start();
        let ctx = Ctx::new(Node::Array, start);
        self.allow_newline_level += 1;
        self.expect_token(TokenKind::OpenBracket);
        let mut values = Vec::new();
        let mut expecting_end = false;
        loop {
            if self.kind() == TokenKind::CloseBracket || expecting_end {
                break;
            }
            let Some(value) = self.expect_and_parse_expression(ctx, false, 0, None, Mode::Default, true)? else {
                break;
            };
            values.push(value);
            if self.kind() == TokenKind::Comma {
                self.next_token();
            } else {
                expecting_end = true;
            }
        }
        self.allow_newline_level -= 1;
        self.expect_token(TokenKind::CloseBracket);
        self.leave_expression();
        Ok(Expr::new(ExprKind::Array(values), self.span_from(start)))
    }

    fn parse_object_initializer(&mut self) -> PResult<Expr> {
        let start = self.cur_start();
        let ctx = Ctx::new(Node::Object, start);
        self.allow_newline_level += 1;
        self.expect_token(TokenKind::OpenBrace);
        let mut members = Vec::new();
        let mut expecting_end = false;
        let mut has_errors = false;
        loop {
            if self.kind() == TokenKind::CloseBrace {
                break;
            }
            if !expecting_end && (self.kind() == TokenKind::Identifier || self.kind().is_string()) {
                let position_before = self.cur;
                let key_expr = match self.kind() {
                    TokenKind::Identifier => self.parse_variable()?,
                    TokenKind::String => self.parse_string(),
                    TokenKind::BeginInterpolatedString | TokenKind::InterpolatedString => {
                        self.parse_interpolated_string()?
                    }
                    TokenKind::VerbatimString => self.parse_verbatim_string(),
                    _ => match self.parse_expression(ctx, false, 0, Mode::Default, true)? {
                        Some(expr) => expr,
                        None => {
                            has_errors = true;
                            break;
                        }
                    },
                };
                let key_span = key_expr.span;
                let (key, quoted) = match &key_expr.kind {
                    ExprKind::Variable(variable) => {
                        if variable.scope != VariableScope::Global {
                            has_errors = true;
                            self.log_cur("Expecting a simple identifier for member names".to_string());
                            break;
                        }
                        (variable.name.clone(), None)
                    }
                    ExprKind::Literal(Literal::String(value, quote)) => (value.clone(), Some(*quote)),
                    ExprKind::Literal(literal) => {
                        has_errors = true;
                        let (value, type_name) = match literal {
                            Literal::Bool(true) => ("True", "System.Boolean"),
                            Literal::Bool(false) => ("False", "System.Boolean"),
                            _ => ("", ""),
                        };
                        let message = format!(
                            "Invalid literal member `{value}/{type_name}` found for object initializer member name. Only literal string or identifier name are allowed"
                        );
                        let loc = self.loc_token(position_before);
                        self.log(loc, message, false);
                        break;
                    }
                    _ => {
                        has_errors = true;
                        let message = format!(
                            "Unexpected member type `{}/{}` found for object initializer member name",
                            printer::expr_to_string(&key_expr),
                            printer::expr_type_name(&key_expr)
                        );
                        let loc = self.loc_token(position_before);
                        self.log(loc, message, false);
                        break;
                    }
                };
                if self.kind() != TokenKind::Colon {
                    has_errors = true;
                    let name = if quoted.is_none() { &*key } else { "" };
                    let message = format!(
                        "Unexpected token `{}` Expecting a colon : after identifier `{name}` for object initializer member name",
                        self.cur_log()
                    );
                    self.log_cur(message);
                    break;
                }
                self.next_token();
                if !self.is_start_of_expression() {
                    has_errors = true;
                    let message = format!(
                        "Unexpected token `{}`. Expecting an expression for the value of the member.",
                        self.cur_log()
                    );
                    self.log_cur(message);
                    break;
                }
                let Some(value) = self.parse_expression(ctx, false, 0, Mode::Default, true)? else {
                    has_errors = true;
                    break;
                };
                members.push(ObjectMember { key, quoted, key_span, value });
                if self.kind() == TokenKind::Comma {
                    self.next_token();
                } else {
                    expecting_end = true;
                }
            } else {
                has_errors = true;
                let message = format!(
                    "Unexpected token `{}` while parsing object initializer. Expecting a simple identifier for the member name.",
                    self.cur_log()
                );
                self.log_cur(message);
                break;
            }
        }
        self.allow_newline_level -= 1;
        if !has_errors {
            self.expect_token(TokenKind::CloseBrace);
        }
        Ok(Expr::new(ExprKind::Object(members), self.span_from(start)))
    }

    fn parse_interpolated_string(&mut self) -> PResult<Expr> {
        let start = self.cur_start();
        let ctx = Ctx::new(Node::InterpolatedString, start);
        let mut parts = Vec::new();
        if self.kind() == TokenKind::InterpolatedString {
            parts.push(self.parse_interpolated_string_part());
        } else {
            parts.push(self.parse_interpolated_string_part());
            while self.kind() != TokenKind::EndingInterpolatedString {
                match self.parse_expression(ctx, false, 0, Mode::Default, true)? {
                    Some(expr) => parts.push(expr),
                    None => break,
                }
            }
            if self.kind() == TokenKind::EndingInterpolatedString {
                parts.push(self.parse_interpolated_string_part());
            }
        }
        Ok(Expr::new(ExprKind::InterpolatedString(parts), self.span_from(start)))
    }

    fn parse_interpolated_expression(&mut self) -> PResult<Expr> {
        let start = self.cur_start();
        self.expect_token(TokenKind::OpenInterpolatedBrace);
        let inner = self.expect_and_parse_expression(
            Ctx::new(Node::InterpolatedExpr, start),
            false,
            0,
            None,
            Mode::Default,
            true,
        )?;
        if self.kind() != TokenKind::CloseInterpolatedBrace {
            self.log_cur("Opened interpolated expression not closed on the same line.".to_string());
        } else {
            self.next_token();
        }
        let inner = inner.unwrap_or_else(|| self.error_expr());
        Ok(Expr::new(ExprKind::Interpolation(Box::new(inner)), self.span_from(start)))
    }

    fn parse_interpolated_string_part(&mut self) -> Expr {
        let token = self.cur;
        let span = token.span;
        let start = span.start as usize;
        let end = span.end as usize;
        let mut begin = start + 1;
        let mut quote = self.text.get(begin..).and_then(|s| s.chars().next()).unwrap_or('"');
        match token.kind {
            TokenKind::BeginInterpolatedString | TokenKind::InterpolatedString => {
                if token.kind == TokenKind::BeginInterpolatedString {
                    self.interpolated_quotes.push(quote);
                }
                begin += quote.len_utf8();
            }
            TokenKind::EndingInterpolatedString => {
                quote = self.interpolated_quotes.pop().unwrap_or('"');
            }
            _ => {}
        }
        let inner_end = end.saturating_sub(1).max(begin);
        let inner = self.text.get(begin..inner_end).unwrap_or("");
        let value: Arc<str> = Arc::from(self.unescape(inner, true).as_ref());
        self.next_token();
        let quote = if quote == '\'' { QuoteKind::Single } else { QuoteKind::Double };
        Expr::new(ExprKind::Literal(Literal::String(value, quote)), span)
    }

    fn parse_string(&mut self) -> Expr {
        let span = self.cur.span;
        let text = self.cur_text();
        let quote = if text.starts_with('\'') { QuoteKind::Single } else { QuoteKind::Double };
        let inner = text.get(1..text.len().saturating_sub(1)).unwrap_or("");
        let value: Arc<str> = Arc::from(self.unescape(inner, false).as_ref());
        self.next_token();
        Expr::new(ExprKind::Literal(Literal::String(value, quote)), span)
    }

    fn parse_verbatim_string(&mut self) -> Expr {
        let span = self.cur.span;
        let text = self.cur_text();
        let inner = text.get(1..text.len().saturating_sub(1)).unwrap_or("");
        let value = inner.replace("``", "`");
        self.next_token();
        Expr::new(ExprKind::Literal(Literal::String(Arc::from(value), QuoteKind::Verbatim)), span)
    }

    /// Decodes escape sequences of a string literal body.
    fn unescape<'s>(&mut self, inner: &'s str, interpolated: bool) -> std::borrow::Cow<'s, str> {
        if !inner.contains('\\') {
            // no escape: the literal is the source text (one copy, into the AST)
            return std::borrow::Cow::Borrowed(inner);
        }
        let chars: Vec<char> = inner.chars().collect();
        let mut out = String::with_capacity(inner.len());
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c != '\\' {
                out.push(c);
                i += 1;
                continue;
            }
            i += 1;
            let Some(&escape) = chars.get(i) else {
                break;
            };
            match escape {
                '0' => out.push('\0'),
                '\n' => {}
                '\r' => {
                    if chars.get(i + 1) == Some(&'\n') {
                        i += 1;
                    }
                }
                '\'' => out.push('\''),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '{' if interpolated => out.push('{'),
                'b' => out.push('\x08'),
                'f' => out.push('\x0c'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'v' => out.push('\x0b'),
                'u' | 'x' => {
                    let count = if escape == 'u' { 4 } else { 2 };
                    let mut value = 0u32;
                    for _ in 0..count {
                        if let Some(d) = chars.get(i + 1) {
                            value = (value << 4) | d.to_digit(16).unwrap_or(0);
                            i += 1;
                        }
                    }
                    out.push(char::from_u32(value).unwrap_or('\u{FFFD}'));
                }
                other => {
                    self.log_cur(format!("Unexpected escape character `{other}` in string"));
                }
            }
            i += 1;
        }
        std::borrow::Cow::Owned(out)
    }

    fn parse_integer(&mut self) -> Expr {
        let span = self.cur.span;
        let text = self.cur_text().replace('_', "");
        let literal = match parse_dotnet_integer(&text) {
            Ok(value) => self.bounded_integer(value),
            Err(IntegerError::TooLarge) => self.integer_too_large(),
            Err(IntegerError::Invalid) => {
                self.log_cur(format!("Unable to parse the integer {text}"));
                Literal::Null
            }
        };
        self.next_token();
        Expr::new(ExprKind::Literal(literal), span)
    }

    fn integer_too_large(&mut self) -> Literal {
        self.log_cur(format!(
            "Integer literal exceeds the maximum supported integer magnitude of `{MAX_INTEGER_BITS}` bits."
        ));
        Literal::Null
    }

    fn bounded_integer(&mut self, value: BigInt) -> Literal {
        if value.bits() > MAX_INTEGER_BITS { self.integer_too_large() } else { int_literal(value) }
    }

    fn parse_hexa_integer(&mut self) -> Expr {
        let span = self.cur.span;
        let full = self.cur_text();
        let mut text = full.get(2..).unwrap_or("").replace('_', "");
        let mut unsigned = false;
        if text.ends_with(['u', 'U']) {
            text.pop();
            unsigned = true;
        }
        let literal = match u64::from_str_radix(&text, 16) {
            Ok(value) if !text.is_empty() => {
                if value <= u64::from(u32::MAX) {
                    if unsigned { Literal::Int(value as i64) } else { Literal::Int(i64::from(value as u32 as i32)) }
                } else if unsigned {
                    Literal::BigInt(Arc::new(BigInt::from(value)))
                } else {
                    Literal::Int(value as i64)
                }
            }
            _ if text.trim_start_matches('0').len() as u64 > MAX_INTEGER_BITS / 4 => self.integer_too_large(),
            _ => match BigUint::parse_bytes(text.as_bytes(), 16) {
                Some(magnitude) => {
                    // .NET parses hexadecimal BigIntegers as two's complement.
                    let negative = text.chars().next().and_then(|c| c.to_digit(16)).is_some_and(|d| d >= 8);
                    let mut value = BigInt::from_biguint(Sign::Plus, magnitude);
                    if negative {
                        value -= BigInt::from(1) << (4 * text.len());
                    }
                    self.bounded_integer(value)
                }
                None => {
                    self.log_cur(format!("Unable to parse the integer {text}"));
                    Literal::Null
                }
            },
        };
        self.next_token();
        Expr::new(ExprKind::Literal(literal), span)
    }

    fn parse_binary_integer(&mut self) -> Expr {
        let span = self.cur.span;
        let mut text = self.cur_text().replace('_', "");
        let mut unsigned = false;
        if text.ends_with(['u', 'U']) {
            text.pop();
            unsigned = true;
        }
        let literal = match text.find('.') {
            Some(dot) if dot > 2 => {
                let mut is_float = false;
                if text.ends_with(['f', 'F']) {
                    text.pop();
                    is_float = true;
                } else if text.ends_with(['d', 'D']) {
                    text.pop();
                }
                let exponent = dot as i32 - 2;
                let end = dot + 1 + text[dot + 1..].trim_end_matches('0').len();
                let digits = text[2..end].replace('.', "");
                let significant = digits.trim_start_matches('0');
                if significant.len() as u64 > MAX_INTEGER_BITS {
                    self.integer_too_large()
                } else {
                    let number = BigUint::parse_bytes(significant.as_bytes(), 2).unwrap_or_default();
                    // nothing but zeros: not `0 * 2^n`, the scale may overflow
                    let scale = if number.is_zero() { 0.0 } else { 2f64.powi(exponent - digits.len() as i32) };
                    if is_float {
                        Literal::Float32(number.to_f32().unwrap_or(f32::INFINITY) * scale as f32)
                    } else {
                        Literal::Float(number.to_f64().unwrap_or(f64::INFINITY) * scale)
                    }
                }
            }
            _ => {
                let digits = text.get(2..).unwrap_or("").trim_start_matches('0');
                if digits.len() as u64 > MAX_INTEGER_BITS {
                    self.integer_too_large()
                } else {
                    let number = BigUint::parse_bytes(digits.as_bytes(), 2).unwrap_or_default();
                    match number.to_u64() {
                        Some(value) if value <= u64::from(u32::MAX) => {
                            if unsigned {
                                Literal::Int(value as i64)
                            } else {
                                Literal::Int(i64::from(value as u32 as i32))
                            }
                        }
                        Some(value) if !unsigned => Literal::Int(value as i64),
                        _ => Literal::BigInt(Arc::new(BigInt::from(number))),
                    }
                }
            }
        };
        self.next_token();
        Expr::new(ExprKind::Literal(literal), span)
    }

    fn parse_float(&mut self) -> Expr {
        let span = self.cur.span;
        let text = self.cur_text();
        let last = text.chars().next_back().unwrap_or('0');
        let literal = if matches!(last, 'f' | 'F') {
            match text[..text.len() - 1].parse::<f32>() {
                Ok(value) if is_dotnet_float_syntax(&text[..text.len() - 1]) => Some(Literal::Float32(value)),
                _ => {
                    self.log_cur(format!("Unable to parse float value `{text}`"));
                    None
                }
            }
        } else {
            let explicit_decimal = matches!(last, 'm' | 'M');
            let mut literal = None;
            if self.options.parse_float_as_decimal || explicit_decimal {
                let body = if explicit_decimal { &text[..text.len() - 1] } else { text };
                literal = parse_dotnet_decimal(body).map(Literal::Decimal);
            }
            if literal.is_none() {
                let body = if matches!(last, 'd' | 'D') { &text[..text.len() - 1] } else { text };
                if is_dotnet_float_syntax(body) {
                    literal = body.parse::<f64>().ok().map(Literal::Float);
                }
            }
            if literal.is_none() {
                self.log_cur(format!("Unable to parse double value `{text}`"));
            }
            literal
        };
        self.next_token();
        Expr::new(ExprKind::Literal(literal.unwrap_or(Literal::Null)), span)
    }
}

/// Builds a [`FunctionDecl`], computing parameter metadata.
fn make_function(
    name: Option<Variable>,
    params: Option<Vec<Param>>,
    body: FunctionBody,
    source: SourceFile,
    span: Span,
) -> FunctionDecl {
    let (required_params, var_params) = match &params {
        None => (0, VarParamKind::Direct),
        Some(list) => {
            let required = list.iter().filter(|p| p.default.is_none() && !p.variadic).count();
            let kind = if list.iter().any(|p| p.variadic) { VarParamKind::LastParameter } else { VarParamKind::None };
            (required, kind)
        }
    };
    let has_return = matches!(body, FunctionBody::Expr(_));
    FunctionDecl { name, params, body, required_params, var_params, has_return, source, span }
}

/// Recognizes `name(a, b)` (explicit call with only global variable
/// arguments), the left-hand side of an inline function declaration.
fn function_declaration_shape(expr: &Expr) -> Option<(Variable, Vec<Param>)> {
    let ExprKind::Call(call) = &expr.kind else {
        return None;
    };
    if !call.explicit {
        return None;
    }
    let ExprKind::Variable(name) = &call.target.kind else {
        return None;
    };
    if name.scope != VariableScope::Global {
        return None;
    }
    let mut params = Vec::with_capacity(call.args.len());
    for arg in &call.args {
        let ExprKind::Variable(variable) = &arg.kind else {
            return None;
        };
        if variable.scope != VariableScope::Global {
            return None;
        }
        params.push(Param { name: variable.clone(), default: None, variadic: false, span: arg.span });
    }
    Some((name.clone(), params))
}

/// Computes the indentation preceding a code-enter marker: the whitespace
/// between the last newline and `end` in `text`.
fn compute_indent(text: &str, end: usize) -> String {
    let end = end.min(text.len());
    let Some(prefix) = text.get(..end) else {
        return String::new();
    };
    for (index, c) in prefix.char_indices().rev() {
        if c == '\n' {
            return prefix[index + 1..].to_string();
        }
        if !c.is_whitespace() {
            return String::new();
        }
        if index == 0 {
            return prefix.to_string();
        }
    }
    String::new()
}

fn int_literal(value: BigInt) -> Literal {
    match value.to_i64() {
        Some(small) => Literal::Int(small),
        None => Literal::BigInt(Arc::new(value)),
    }
}

/// Why [`parse_dotnet_integer`] rejects a literal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IntegerError {
    Invalid,
    TooLarge,
}

/// Parses an unsigned integer the way the reference engine does (.NET
/// `NumberStyles.Integer | NumberStyles.AllowExponent`). The magnitude is
/// checked on the text, before any digit is converted: a short `1e999999`
/// or a very long literal costs nothing.
fn parse_dotnet_integer(text: &str) -> Result<BigInt, IntegerError> {
    use IntegerError::{Invalid, TooLarge};
    let is_digits = |digits: &str| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    let (mantissa, exponent) = match text.find(['e', 'E']) {
        Some(index) => (&text[..index], Some(&text[index + 1..])),
        None => (text, None),
    };
    if !is_digits(mantissa) {
        return Err(Invalid);
    }
    let digits = mantissa.trim_start_matches('0');
    if digits.is_empty() {
        return Ok(BigInt::zero());
    }
    let mut length = digits.len();
    let (mut kept, mut zeros) = (digits, 0);
    if let Some(exponent) = exponent {
        let (negative, exponent) = match exponent.as_bytes().first() {
            Some(b'-') => (true, &exponent[1..]),
            Some(b'+') => (false, &exponent[1..]),
            _ => (false, exponent),
        };
        if !is_digits(exponent) {
            return Err(Invalid);
        }
        let exponent = exponent.parse().unwrap_or(usize::MAX);
        if negative {
            // exact only when it removes trailing zeros
            if exponent > digits.len() - digits.trim_end_matches('0').len() {
                return Err(Invalid);
            }
            length -= exponent;
            kept = &digits[..length];
        } else {
            length = length.saturating_add(exponent);
            zeros = exponent;
        }
    }
    if length > MAX_INTEGER_DIGITS {
        return Err(TooLarge);
    }
    let value = BigInt::parse_bytes(kept.as_bytes(), 10).ok_or(Invalid)?;
    Ok(value * num_traits::pow(BigInt::from(10), zeros))
}

/// Parses a decimal (`1.50m`), keeping the scale.
fn parse_dotnet_decimal(text: &str) -> Option<Decimal> {
    if !is_dotnet_float_syntax(text) {
        return None;
    }
    if text.contains(['e', 'E']) {
        Decimal::from_scientific(text).ok()
    } else {
        text.parse::<Decimal>().ok().or_else(|| Decimal::from_str_exact(text).ok())
    }
}

/// Validates the `[digits][.digits][e[+-]digits]` shape accepted by .NET
/// `NumberStyles.Float` (Rust's float parser also accepts `inf`/`nan`).
fn is_dotnet_float_syntax(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut digits = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
        digits += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return false;
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return false;
        }
    }
    i == bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_template(text: &str) -> ParseResult {
        parse(&SourceFile::new("text", text), ParserOptions::default())
    }

    fn errors(text: &str) -> String {
        parse_template(text).diagnostics.to_string()
    }

    #[test]
    fn parses_simple_template() {
        let result = parse_template("Hello {{ name }}!");
        assert!(!result.has_errors(), "{}", result.diagnostics);
        assert_eq!(result.page.body.stmts.len(), 5);
    }

    #[test]
    fn reports_binary_error() {
        assert_eq!(
            errors("{{ 1 + }}"),
            "text(1,8) : error : Error while parsing binary expression: Expecting an <expression> to the right of the operator instead of `}}` in: <expression> operator <expression>"
        );
    }

    #[test]
    fn reports_missing_end() {
        assert_eq!(
            errors("{{ if true }}\nabc"),
            "text(1,14) : error : Error while parsing if statement: The <end> statement was not found in: if <expression> ... end|else|else if"
        );
    }

    #[test]
    fn reports_orphan_end() {
        assert_eq!(
            errors("{{ x = 1 }}{{ end }}"),
            "text(1,17) : error : Error while parsing ScriptPage: Found <end> statement without a corresponding beginning of a block in: ..."
        );
    }

    #[test]
    fn implicit_call_and_pipe() {
        let result = parse_template("{{ x | string.upcase | f a b }}");
        assert!(!result.has_errors(), "{}", result.diagnostics);
        let StmtKind::Expr(expr) = &result.page.body.stmts[1].kind else { panic!("expected expression") };
        assert!(matches!(expr.kind, ExprKind::Pipe(_)));
    }

    #[test]
    fn integers_follow_dotnet_rules() {
        assert_eq!(parse_dotnet_integer("1e15"), Ok(BigInt::from(1_000_000_000_000_000i64)));
        assert_eq!(parse_dotnet_integer("100e-2"), Ok(BigInt::from(1)));
        assert_eq!(parse_dotnet_integer("1e-7"), Err(IntegerError::Invalid));
    }

    #[test]
    fn indent_computation() {
        assert_eq!(compute_indent("a\n   ", 5), "   ");
        assert_eq!(compute_indent("  ", 2), "  ");
        assert_eq!(compute_indent("a  ", 3), "");
    }

    #[test]
    fn depth_limit_is_fatal() {
        let text = format!("{{{{ {} }}}}", "(".repeat(10_000));
        let result = parse_template(&text);
        assert!(result.has_errors());
        assert!(result.diagnostics.to_string().contains("depth limit"));
    }
}
