//! Runtime errors.

use std::fmt;

use scribra_syntax::diagnostics::codes;
use scribra_syntax::{Category, Diagnostic, Diagnostics, Location, SourceFile, Span};

/// The category of a runtime error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The template failed to parse.
    Parse,
    /// A semantic error raised while evaluating (type mismatch, unknown
    /// function, invalid argument, ...).
    Runtime,
    /// A resource limit was exceeded (loop, recursion, output, string,
    /// collection, nesting).
    ResourceLimit,
    /// The render exceeded its time budget.
    Timeout,
    /// The render was cancelled by the host.
    Cancelled,
    /// A capability required by the template is not granted (filesystem,
    /// include, ...).
    Permission,
    /// A host function returned an error.
    HostFunction,
    /// Writing the output failed.
    Io,
}

/// An error raised while rendering or evaluating.
#[derive(Clone, Debug)]
pub struct RuntimeError {
    kind: ErrorKind,
    message: String,
    span: Span,
    source: Option<SourceFile>,
    diagnostics: Option<Box<Diagnostics>>,
    /// An internal signal of asynchronous renders (ADR 0027): the value is
    /// not known yet. Never returned to callers.
    suspended: bool,
}

impl RuntimeError {
    /// Creates a runtime error at `span`.
    pub fn new(span: Span, message: impl Into<String>) -> Self {
        Self::with_kind(ErrorKind::Runtime, span, message)
    }

    /// Creates an error with an explicit kind.
    pub fn with_kind(kind: ErrorKind, span: Span, message: impl Into<String>) -> Self {
        Self { kind, message: message.into(), span, source: None, diagnostics: None, suspended: false }
    }

    /// The internal "value not known yet" signal of asynchronous renders.
    pub(crate) fn suspend(span: Span) -> Self {
        let mut error = Self::with_kind(ErrorKind::Runtime, span, "The value is not known yet.");
        error.suspended = true;
        error
    }

    /// Whether this is the internal signal of [`Self::suspend`].
    pub(crate) fn is_suspend(&self) -> bool {
        self.suspended
    }

    /// Creates a resource limit error.
    pub fn limit(span: Span, message: impl Into<String>) -> Self {
        Self::with_kind(ErrorKind::ResourceLimit, span, message)
    }

    /// Creates an error from parse diagnostics.
    pub fn parse(source: SourceFile, diagnostics: Diagnostics) -> Self {
        let message = diagnostics.to_string();
        Self {
            kind: ErrorKind::Parse,
            message,
            span: Span::default(),
            source: Some(source),
            diagnostics: Some(Box::new(diagnostics)),
            suspended: false,
        }
    }

    /// A host-function error without a location (the call site is filled in
    /// by the interpreter).
    pub fn host(message: impl Into<String>) -> Self {
        Self::with_kind(ErrorKind::HostFunction, Span::default(), message)
    }

    /// The kind.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The message, without location.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The span in [`Self::source_file`].
    pub fn span(&self) -> Span {
        self.span
    }

    /// The source the span refers to.
    pub fn source_file(&self) -> Option<&SourceFile> {
        self.source.as_ref()
    }

    /// Parse diagnostics, for [`ErrorKind::Parse`].
    pub fn diagnostics(&self) -> Option<&Diagnostics> {
        self.diagnostics.as_deref()
    }

    /// Attaches the source the span refers to, if none is set yet.
    pub fn in_source(mut self, source: &SourceFile) -> Self {
        if self.source.is_none() {
            self.source = Some(source.clone());
        }
        self
    }

    /// Moves the error to `span`.
    pub fn relocate(mut self, span: Span) -> Self {
        self.span = span;
        self
    }

    /// Sets the span if the error has none yet.
    pub fn at(mut self, span: Span) -> Self {
        if self.span == Span::default() && self.source.is_none() {
            self.span = span;
        }
        self
    }

    /// Converts the error into a structured diagnostic.
    pub fn to_diagnostic(&self) -> Diagnostic {
        if let Some(first) = self.diagnostics.as_ref().and_then(|d| d.0.first()) {
            return first.clone();
        }
        let (code, category) = match self.kind {
            ErrorKind::Parse => (codes::SYNTAX, Category::Parser),
            ErrorKind::Runtime => (codes::RUNTIME, Category::Runtime),
            ErrorKind::ResourceLimit => (limit_code(&self.message), Category::ResourceLimit),
            ErrorKind::Timeout => (codes::TIMEOUT, Category::ResourceLimit),
            ErrorKind::Cancelled => (codes::CANCELLED, Category::ResourceLimit),
            ErrorKind::Permission => (codes::PERMISSION_DENIED, Category::Permission),
            ErrorKind::HostFunction => (codes::HOST_FUNCTION, Category::HostFunction),
            ErrorKind::Io => (codes::IO, Category::Io),
        };
        let diagnostic = Diagnostic::error(code, category, self.message.clone());
        match &self.source {
            Some(source) => diagnostic.with_location(Location::new(source, self.span)),
            None => diagnostic,
        }
    }

    /// Formats the error like the reference engine:
    /// `name(line,col) : error : message`.
    pub fn to_reference_string(&self) -> String {
        if let Some(diags) = &self.diagnostics {
            return diags.to_string();
        }
        match &self.source {
            Some(source) => {
                format!("{}({}) : error : {}", source.name(), source.position(self.span.start), self.message)
            }
            None => format!("<input>(0,0) : error : {}", self.message),
        }
    }
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_reference_string())
    }
}

impl std::error::Error for RuntimeError {}

/// Result alias.
pub type Result<T, E = RuntimeError> = std::result::Result<T, E>;

/// The specific code of a resource-limit error, recognized from the
/// (reference-compatible, stable) message text.
fn limit_code(message: &str) -> scribra_syntax::diagnostics::Code {
    if message.contains("iteration limit") || message.contains("LoopLimit") {
        codes::LOOP_LIMIT
    } else if message.contains("recursive depth limit") || message.contains("include depth") {
        codes::RECURSION_LIMIT
    } else if message.contains("OutputLimit") {
        codes::OUTPUT_LIMIT
    } else if message.contains("LimitToString") || message.contains("maximum supported magnitude") {
        codes::STRING_LIMIT
    } else if message.contains("collection size") {
        codes::COLLECTION_LIMIT
    } else if message.contains("reference loops") {
        codes::OBJECT_RECURSION
    } else {
        codes::INSTRUCTION_LIMIT
    }
}

#[cfg(test)]
mod limit_code_tests {
    use super::*;

    #[test]
    fn resource_limits_get_specific_codes() {
        let code = |m: &str| RuntimeError::limit(Span::default(), m).to_diagnostic().code;
        assert_eq!(code("Exceeding number of iteration limit `1000` for loop statement."), codes::LOOP_LIMIT);
        assert_eq!(code("Exceeding number of recursive depth limit `100` for node: `f`"), codes::RECURSION_LIMIT);
        assert_eq!(code("Rendered output exceeds OutputLimit `10`."), codes::OUTPUT_LIMIT);
        assert_eq!(code("String multiplication exceeds LimitToString `5`."), codes::STRING_LIMIT);
        assert_eq!(code("The collection size `5` exceeds the limit `1`."), codes::COLLECTION_LIMIT);
        assert_eq!(code("Structure is too deeply nested or contains reference loops."), codes::OBJECT_RECURSION);
        assert_eq!(code("Exceeding the instruction budget `10`."), codes::INSTRUCTION_LIMIT);
    }
}
