//! Lexer, parser, abstract syntax tree and diagnostics for the Scribra
//! template and scripting language.
//!
//! The language is compatible with [Scriban](https://github.com/scriban/scriban).
//! This crate is the frontend: it turns source text into an immutable
//! [`ast::Page`] plus structured [`Diagnostic`]s. It never panics on any
//! input and bounds its own recursion (see [`ParserOptions`]).
//!
//! ```
//! use scribra_syntax::{parse, ParserOptions, SourceFile};
//!
//! let source = SourceFile::new("hello", "Hello {{ name | string.upcase }}!");
//! let result = parse(&source, ParserOptions::default());
//! assert!(!result.has_errors());
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod ast;
pub mod diagnostics;
pub mod lexer;
pub mod numfmt;
pub mod parser;
pub mod printer;
pub mod span;
pub mod stack;
pub mod token;
pub mod visit;

pub use diagnostics::{Category, Code, Diagnostic, Diagnostics, Location, Severity};
pub use lexer::{Language, LexerOptions, ScriptMode};
pub use parser::{ForHeader, ParseResult, ParserOptions, parse, parse_for_header, parse_range};
pub use span::{Position, SourceFile, Span};
