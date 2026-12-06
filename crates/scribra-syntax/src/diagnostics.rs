//! Structured diagnostics shared by every Scribra component.
//!
//! A [`Diagnostic`] carries a stable error code, a severity, a category, a
//! primary location and optional help/notes/related locations. Rendering is
//! decoupled from the model: [`Diagnostic::to_compat_string`] produces the
//! one-line format used by the reference engine (`file(line,col) : error :
//! message`), and [`Diagnostic::render`] produces a human-friendly snippet.

use std::fmt;
use std::sync::Arc;

use crate::span::{Position, SourceFile, Span};

/// Severity of a diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "lowercase"))]
pub enum Severity {
    /// The input cannot be processed.
    Error,
    /// The input can be processed but is probably wrong.
    Warning,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        })
    }
}

/// Broad classification of a diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Category {
    /// Invalid characters, literals or delimiters.
    Lexer,
    /// Invalid syntax.
    Parser,
    /// Static validation failures.
    Validation,
    /// Errors raised while executing a program.
    Runtime,
    /// An execution limit was exceeded.
    ResourceLimit,
    /// A capability required by the program was not granted.
    Permission,
    /// A registered host function failed.
    HostFunction,
    /// I/O failure (output writer, template loader).
    Io,
}

/// A stable diagnostic code such as `SBR1001`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Code(pub u16);

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SBR{:04}", self.0)
    }
}

/// Well-known diagnostic codes.
///
/// Ranges: `0xxx` lexer, `1xxx` parser, `2xxx` runtime, `3xxx` resource
/// limits, `4xxx` permissions, `5xxx` host functions, `6xxx` I/O.
pub mod codes {
    use super::Code;

    /// Invalid character, malformed literal or unterminated string.
    pub const LEXER: Code = Code(1);
    /// Generic syntax error.
    pub const SYNTAX: Code = Code(1001);
    /// Parser nesting depth limit exceeded.
    pub const PARSER_DEPTH: Code = Code(1002);
    /// Input larger than the configured limit.
    pub const INPUT_TOO_LARGE: Code = Code(1003);
    /// HTML frontend: malformed markup (unterminated tag or comment,
    /// mismatched or missing end tag, nesting too deep). ADR 0019.
    pub const HTML_MARKUP: Code = Code(1101);
    /// HTML frontend: invalid directive (unknown, misplaced, missing or
    /// unexpected value, invalid combination, duplicate attribute).
    pub const HTML_DIRECTIVE: Code = Code(1102);
    /// HTML frontend: a dynamic value in a context that cannot be escaped
    /// (`script`, `style`, event handler or `style` attributes, ...).
    pub const HTML_UNSAFE_CONTEXT: Code = Code(1103);
    /// HTML frontend: a block statement inside `{{ }}`.
    pub const HTML_STATEMENT: Code = Code(1104);
    /// HTML frontend: unescaped output without the `raw_html` capability.
    pub const HTML_RAW_DENIED: Code = Code(1105);
    /// Generic runtime error.
    pub const RUNTIME: Code = Code(2001);
    /// Unknown variable (strict mode).
    pub const UNKNOWN_VARIABLE: Code = Code(2004);
    /// Unknown function.
    pub const UNKNOWN_FUNCTION: Code = Code(2005);
    /// Invalid argument count or type.
    pub const INVALID_ARGUMENT: Code = Code(2006);
    /// Instruction budget exceeded.
    pub const INSTRUCTION_LIMIT: Code = Code(3001);
    /// Loop iteration budget exceeded.
    pub const LOOP_LIMIT: Code = Code(3002);
    /// Recursion depth limit exceeded.
    pub const RECURSION_LIMIT: Code = Code(3003);
    /// Output size limit exceeded.
    pub const OUTPUT_LIMIT: Code = Code(3004);
    /// String size limit exceeded.
    pub const STRING_LIMIT: Code = Code(3005);
    /// Collection size limit exceeded.
    pub const COLLECTION_LIMIT: Code = Code(3006);
    /// Wall-clock timeout exceeded.
    pub const TIMEOUT: Code = Code(3007);
    /// Execution was cancelled by the host.
    pub const CANCELLED: Code = Code(3008);
    /// Structure too deeply nested or cyclic.
    pub const OBJECT_RECURSION: Code = Code(3009);
    /// A capability was denied by the sandbox.
    pub const PERMISSION_DENIED: Code = Code(4001);
    /// A host function returned an error.
    pub const HOST_FUNCTION: Code = Code(5001);
    /// Output writer or loader I/O failure.
    pub const IO: Code = Code(6001);
}

/// A resolved source location.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Location {
    /// Source document name.
    pub file: Arc<str>,
    /// Byte span in the document.
    pub span: Span,
    /// Zero-based position of `span.start`.
    pub position: Position,
}

impl Location {
    /// Resolves `span` in `source`.
    pub fn new(source: &SourceFile, span: Span) -> Self {
        Self { file: source.name_arc().clone(), span, position: source.position(span.start) }
    }

    /// Resolves a location at an explicit offset, keeping `span` for display.
    pub fn at(source: &SourceFile, span: Span, offset: u32) -> Self {
        Self { file: source.name_arc().clone(), span, position: source.position(offset) }
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}({})", self.file, self.position)
    }
}

/// A secondary location with an explanatory label.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Related {
    /// The location.
    pub location: Location,
    /// What this location means.
    pub message: String,
}

/// A structured diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Diagnostic {
    /// Stable code.
    pub code: Code,
    /// Severity.
    pub severity: Severity,
    /// Category.
    pub category: Category,
    /// Main message (reference-compatible wording where applicable).
    pub message: String,
    /// Primary location, if any.
    pub location: Option<Location>,
    /// Optional suggestion.
    pub help: Option<String>,
    /// Additional notes (e.g. call or include stack).
    pub notes: Vec<String>,
    /// Related locations.
    pub related: Vec<Related>,
}

impl Diagnostic {
    /// Creates an error diagnostic.
    pub fn error(code: Code, category: Category, message: impl Into<String>) -> Self {
        Self {
            code,
            severity: Severity::Error,
            category,
            message: message.into(),
            location: None,
            help: None,
            notes: Vec::new(),
            related: Vec::new(),
        }
    }

    /// Sets the primary location.
    pub fn with_location(mut self, location: Location) -> Self {
        self.location = Some(location);
        self
    }

    /// Sets the help text.
    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// Adds a note.
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    /// Formats the diagnostic in the single-line format of the reference
    /// engine: `file(line,col) : error : message`.
    pub fn to_compat_string(&self) -> String {
        match &self.location {
            Some(location) => format!("{location} : {} : {}", self.severity, self.message),
            None => format!("{} : {}", self.severity, self.message),
        }
    }

    /// Renders a multi-line, human-readable report including a source excerpt
    /// when `source` matches the diagnostic location.
    pub fn render(&self, source: Option<&SourceFile>) -> String {
        let mut out = format!("{}[{}]: {}\n", self.severity, self.code, self.message);
        if let Some(location) = &self.location {
            if location.position == crate::span::Position::EOF {
                out.push_str(&format!("  --> {}: end of input\n", location.file));
            } else {
                out.push_str(&format!(
                    "  --> {}:{}:{}\n",
                    location.file,
                    location.position.line + 1,
                    location.position.column + 1
                ));
            }
            if let Some(source) =
                source.filter(|s| s.name() == &*location.file && location.position != crate::span::Position::EOF)
            {
                let line_index = location.position.line as usize;
                if let Some(line) = source.text().split_inclusive(['\n']).nth(line_index) {
                    let line = line.trim_end_matches(['\r', '\n']);
                    let number = (line_index + 1).to_string();
                    let pad = " ".repeat(number.len());
                    out.push_str(&format!("{pad} |\n{number} | {line}\n"));
                    let col = location.position.column as usize;
                    let line_width = line.chars().count();
                    let width = (location.span.len() as usize).clamp(1, line_width.saturating_sub(col).max(1));
                    out.push_str(&format!("{pad} | {}{}\n", " ".repeat(col), "^".repeat(width)));
                }
            }
        }
        if let Some(help) = &self.help {
            out.push_str(&format!("  = help: {help}\n"));
        }
        for note in &self.notes {
            out.push_str(&format!("  = note: {note}\n"));
        }
        for related in &self.related {
            out.push_str(&format!("  = related: {}: {}\n", related.location, related.message));
        }
        out
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_compat_string())
    }
}

impl std::error::Error for Diagnostic {}

/// A list of diagnostics produced by one operation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Diagnostics(pub Vec<Diagnostic>);

impl Diagnostics {
    /// Returns `true` if any diagnostic is an error.
    pub fn has_errors(&self) -> bool {
        self.0.iter().any(|d| d.severity == Severity::Error)
    }

    /// Iterates over the diagnostics.
    pub fn iter(&self) -> std::slice::Iter<'_, Diagnostic> {
        self.0.iter()
    }

    /// Number of diagnostics.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if there are no diagnostics.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Display for Diagnostics {
    /// Formats all diagnostics in reference-compatible form, one per line.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, d) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            f.write_str(&d.to_compat_string())?;
        }
        Ok(())
    }
}

impl std::error::Error for Diagnostics {}

impl IntoIterator for Diagnostics {
    type Item = Diagnostic;
    type IntoIter = std::vec::IntoIter<Diagnostic>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a> IntoIterator for &'a Diagnostics {
    type Item = &'a Diagnostic;
    type IntoIter = std::slice::Iter<'a, Diagnostic>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}
