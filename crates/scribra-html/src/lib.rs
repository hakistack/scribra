//! HTML frontend for Scribra (ADR 0019).
//!
//! Compiles a valid-HTML template with attribute directives (`sb-for`,
//! `sb-if`, `sb-else-if`, `sb-else`, `sb-with`, `sb-attr:NAME`, `sb-text`,
//! `sb-html`, `sb-raw`) and `{{ }}` expressions into an ordinary
//! [`scribra_syntax::ast::Page`]. Dynamic values are wrapped in
//! [`ExprKind::Escape`](scribra_syntax::ast::ExprKind::Escape) nodes so the
//! interpreter escapes them for their HTML context: text, attribute value or
//! URL. Static markup is emitted byte for byte.
//!
//! ```
//! use scribra_html::{compile, HtmlOptions};
//! use scribra_syntax::{ParserOptions, SourceFile};
//!
//! let source = SourceFile::new("page.html", r#"<ul><li sb-for="x in items">{{ x }}</li></ul>"#);
//! let result = compile(&source, &HtmlOptions::default(), ParserOptions::default(), false);
//! assert!(!result.has_errors());
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod catalog;
mod compiler;
mod prefix;
mod tokenizer;
mod tree;
mod unsafe_attrs;

use std::sync::Arc;

pub use catalog::{COMMON_COMPUTED_ATTRIBUTES, DIRECTIVES, DirectiveInfo};

use scribra_syntax::ast::Page;
use scribra_syntax::{Diagnostics, ParserOptions, Position, SourceFile, Span};

/// Options of the HTML frontend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HtmlOptions {
    /// Directive attribute prefix (default `sb-`). Matched without regard
    /// to ASCII case. Every directive also has a `data-` form
    /// (`data-sb-for`); one element cannot mix the two forms.
    pub prefix: String,
    /// Emit `data-sb-n="<id>"` on every element that comes from the
    /// template, where `<id>` is the element's pre-order index (see
    /// [`HtmlResult::nodes`]). A compile option: templates compiled without
    /// it pay nothing.
    pub node_ids: bool,
    /// Schemes allowed in URL attributes with dynamic values (lowercase).
    /// Relative URLs are always allowed. Default: `http`, `https`, `mailto`,
    /// `tel`.
    pub url_schemes: Vec<String>,
}

impl Default for HtmlOptions {
    fn default() -> Self {
        Self {
            prefix: "sb-".into(),
            node_ids: false,
            url_schemes: ["http", "https", "mailto", "tel"].map(String::from).to_vec(),
        }
    }
}

/// An element of the template, for mapping rendered markup back to source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HtmlNode {
    /// Pre-order index of the element; the value of `data-sb-n`.
    pub id: u32,
    /// Lowercase tag name.
    pub tag: Arc<str>,
    /// Span of the start tag.
    pub span: Span,
    /// Zero-based line and column (UTF-16 code units) of the start tag.
    pub position: Position,
}

/// The result of [`compile`].
#[derive(Clone, Debug)]
pub struct HtmlResult {
    /// The compiled page. Only meaningful when there are no errors.
    pub page: Page,
    /// Every element of the template, indexed by id.
    pub nodes: Vec<HtmlNode>,
    /// Diagnostics, with spans into the HTML source.
    pub diagnostics: Diagnostics,
}

impl HtmlResult {
    /// Returns `true` if the template contains errors.
    pub fn has_errors(&self) -> bool {
        self.diagnostics.has_errors()
    }
}

/// Elements nested deeper than this are a compile error.
pub const MAX_ELEMENT_DEPTH: usize = 512;

/// Compiles an HTML template.
///
/// `parser` configures the parsing of directive values and `{{ }}` blocks
/// (its `mode` is ignored). `raw_html` states whether unescaped output
/// (`sb-html`, `sb-raw`) is allowed; without it those directives are
/// compile errors (`SBR1105`), and the interpreter also refuses them at
/// render time unless the `raw_html` capability is granted.
pub fn compile(source: &SourceFile, options: &HtmlOptions, parser: ParserOptions, raw_html: bool) -> HtmlResult {
    compiler::compile(source, options, parser, raw_html)
}

#[cfg(test)]
mod tests;
