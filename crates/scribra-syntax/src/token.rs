//! Tokens produced by the lexer.

use crate::span::Span;

/// Kind of a lexical token.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum TokenKind {
    Invalid,
    FrontMatterMarker,
    /// `{{`, `{{-` or `{{~`.
    CodeEnter,
    /// `}}`, `-}}` or `~}}`.
    CodeExit,
    /// Plain template text.
    Raw,
    /// Text inside an escape block `{%{ ... }%}`.
    Escape,
    EscapeEnter,
    EscapeExit,
    NewLine,
    /// Whitespace consumed by a `~` marker (or whitespace inside code).
    Whitespace,
    /// Whitespace consumed by a `-` marker.
    WhitespaceFull,
    Comment,
    CommentMulti,
    /// An identifier starting with `$` (`$`, `$$`, `$0`, `$name`).
    IdentifierSpecial,
    Identifier,
    Integer,
    HexaInteger,
    BinaryInteger,
    Float,
    String,
    InterpolatedString,
    BeginInterpolatedString,
    ContinuationInterpolatedString,
    EndingInterpolatedString,
    ImplicitString,
    VerbatimString,
    SemiColon,
    Arroba,
    Caret,
    DoubleCaret,
    Colon,
    Equal,
    VerticalBar,
    PipeGreater,
    Exclamation,
    DoubleAmp,
    DoubleVerticalBar,
    Amp,
    Question,
    DoubleQuestion,
    QuestionDot,
    QuestionExclamation,
    DoubleEqual,
    ExclamationEqual,
    Less,
    Greater,
    LessEqual,
    GreaterEqual,
    Divide,
    DivideEqual,
    DoubleDivide,
    DoubleDivideEqual,
    Asterisk,
    AsteriskEqual,
    Plus,
    PlusEqual,
    DoublePlus,
    Minus,
    MinusEqual,
    DoubleMinus,
    Percent,
    PercentEqual,
    DoubleLessThan,
    DoubleGreaterThan,
    Comma,
    Dot,
    DoubleDot,
    TripleDot,
    DoubleDotLess,
    OpenParen,
    CloseParen,
    OpenBrace,
    CloseBrace,
    OpenBracket,
    CloseBracket,
    OpenInterpolatedBrace,
    CloseInterpolatedBrace,
    Eof,
}

impl TokenKind {
    /// Canonical text of fixed tokens, as used in diagnostics.
    pub fn text(self) -> Option<&'static str> {
        use TokenKind::*;
        Some(match self {
            CodeEnter => "{{",
            CodeExit => "}}",
            EscapeEnter => "{%{",
            EscapeExit => "}%}",
            NewLine => "\n",
            SemiColon => ";",
            Arroba => "@",
            Caret => "^",
            DoubleCaret => "^^",
            Colon => ":",
            Equal => "=",
            VerticalBar => "|",
            PipeGreater => "|>",
            Exclamation => "!",
            DoubleAmp => "&&",
            DoubleVerticalBar => "||",
            Amp => "&",
            Question => "?",
            DoubleQuestion => "??",
            QuestionDot => "?.",
            QuestionExclamation => "?!",
            DoubleEqual => "==",
            ExclamationEqual => "!=",
            Less => "<",
            Greater => ">",
            LessEqual => "<=",
            GreaterEqual => ">=",
            Divide => "/",
            DivideEqual => "/=",
            DoubleDivide => "//",
            DoubleDivideEqual => "//=",
            Asterisk => "*",
            AsteriskEqual => "*=",
            Plus => "+",
            PlusEqual => "+=",
            DoublePlus => "++",
            Minus => "-",
            MinusEqual => "-=",
            DoubleMinus => "--",
            Percent => "%",
            PercentEqual => "%=",
            DoubleLessThan => "<<",
            DoubleGreaterThan => ">>",
            Comma => ",",
            Dot => ".",
            DoubleDot => "..",
            TripleDot => "...",
            DoubleDotLess => "..<",
            OpenParen => "(",
            CloseParen => ")",
            OpenBrace => "{",
            CloseBrace => "}",
            OpenBracket => "[",
            CloseBracket => "]",
            OpenInterpolatedBrace => "{",
            CloseInterpolatedBrace => "}",
            _ => return None,
        })
    }

    /// Returns `true` for string literal tokens.
    pub fn is_string(self) -> bool {
        matches!(
            self,
            TokenKind::String
                | TokenKind::VerbatimString
                | TokenKind::InterpolatedString
                | TokenKind::BeginInterpolatedString
                | TokenKind::ImplicitString
        )
    }
}

/// A token: a kind plus the byte span of its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    /// Token kind.
    pub kind: TokenKind,
    /// Byte span in the source.
    pub span: Span,
}

impl Token {
    /// Creates a token.
    #[inline]
    pub const fn new(kind: TokenKind, start: usize, end: usize) -> Self {
        Self { kind, span: Span { start: start as u32, end: if end < start { start as u32 } else { end as u32 } } }
    }

    /// End-of-file token at `offset`.
    #[inline]
    pub const fn eof(offset: usize) -> Self {
        Self::new(TokenKind::Eof, offset, offset)
    }
}
