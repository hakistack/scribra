//! Compiles the element tree to a Scribra [`Page`] (ADR 0019).
//!
//! Static markup becomes [`StmtKind::Raw`] spans of the HTML source
//! (contiguous spans are merged), generated markup becomes string-literal
//! expression statements, directives become `for`/`if`/`with` statements
//! and every dynamic value is wrapped in an [`ExprKind::Escape`] node for
//! its HTML context.

use std::collections::HashSet;
use std::sync::Arc;

use scribra_syntax::ast::{
    Block, ElseStmt, EscapeContext, EscapeExpr, Expr, ExprKind, ForKind, ForStmt, IfStmt, Literal, Page, QuoteKind,
    Stmt, StmtKind, UrlPolicy, WithStmt,
};
use scribra_syntax::diagnostics::codes;
use scribra_syntax::{
    Category, Code, Diagnostic, Diagnostics, Location, ParserOptions, Position, ScriptMode, SourceFile, Span,
    parse_for_header, parse_range,
};

use crate::prefix::{Prefix, computed_attribute_name};
use crate::tokenizer::{Attribute, escape_level, is_raw_text, tokenize};
use crate::tree::{self, Element, Node, is_void};
use crate::unsafe_attrs::unsafe_reason;
use crate::{HtmlNode, HtmlOptions, HtmlResult, MAX_ELEMENT_DEPTH};

pub(crate) fn compile(source: &SourceFile, options: &HtmlOptions, parser: ParserOptions, raw_html: bool) -> HtmlResult {
    let text = source.text();
    let max = parser.max_source_len.min(scribra_syntax::parser::MAX_SOURCE_LEN);
    if text.len() > max {
        let message = format!("The source is {} bytes long, over the limit of {max} bytes", text.len());
        let diagnostic = Diagnostic::error(codes::INPUT_TOO_LARGE, Category::Parser, message);
        return HtmlResult {
            page: Page { source: SourceFile::new(source.name(), ""), body: Block::default() },
            nodes: Vec::new(),
            diagnostics: Diagnostics(vec![diagnostic]),
        };
    }
    let prefix = options.prefix.to_ascii_lowercase();
    let mut compiler = Compiler {
        source,
        options,
        prefixes: Prefix::new(&prefix),
        prefix,
        parser,
        raw_html,
        schemes: options.url_schemes.iter().map(|s| Arc::from(s.to_ascii_lowercase())).collect(),
        diagnostics: Vec::new(),
    };
    let (tokens, token_errors) = tokenize(text);
    for error in token_errors {
        compiler.error(codes::HTML_MARKUP, error.span, error.message);
    }
    let hard = scribra_syntax::parser::HARD_DEPTH_LIMIT;
    let limit = parser.expression_depth_limit;
    let directives = if limit == 0 { hard } else { limit.min(hard) } as usize;
    let depth = tree::Depth { elements: MAX_ELEMENT_DEPTH, directives };
    let (nodes, tree_errors) = tree::build(tokens, &compiler.prefixes, &depth);
    for error in tree_errors {
        compiler.error(codes::HTML_MARKUP, error.span, error.message);
    }
    let mut html_nodes = Vec::new();
    collect_nodes(source, &nodes, &mut html_nodes);
    html_nodes.sort_by_key(|n| n.id);
    let mut out = Out::default();
    compiler.children(&nodes, &mut out);
    let span = Span::new(0, text.len() as u32);
    HtmlResult {
        page: Page { source: source.clone(), body: out.block(span) },
        nodes: html_nodes,
        diagnostics: Diagnostics(compiler.diagnostics),
    }
}

/// Collects the elements in pre-order, which is source order.
fn collect_nodes(source: &SourceFile, nodes: &[Node], into: &mut Vec<HtmlNode>) {
    let mut pending: Vec<&Node> = nodes.iter().rev().collect();
    let mut cursor: Option<(u32, Position)> = None;
    while let Some(node) = pending.pop() {
        let Node::Element(element) = node else { continue };
        let start = element.tag.span.start;
        // Positions are computed incrementally along a line, so many
        // elements on one long line stay linear.
        let position = match cursor {
            Some((offset, previous)) if offset <= start => {
                let gap = source.slice(Span::new(offset, start));
                if gap.contains(['\n', '\r']) {
                    source.position(start)
                } else {
                    let columns: usize = gap.chars().map(char::len_utf16).sum();
                    Position { line: previous.line, column: previous.column + columns as u32 }
                }
            }
            _ => source.position(start),
        };
        cursor = Some((start, position));
        into.push(HtmlNode {
            id: element.id,
            tag: Arc::from(element.tag.name.as_str()),
            span: element.tag.span,
            position,
        });
        pending.extend(element.children.iter().rev());
    }
}

/// Output statements under construction.
#[derive(Default)]
struct Out {
    stmts: Vec<Stmt>,
}

impl Out {
    /// Emits a span of the source, merged with a preceding adjacent span.
    fn raw(&mut self, span: Span) {
        if span.is_empty() {
            return;
        }
        if let Some(Stmt { kind: StmtKind::Raw { text, escape: false }, span: stmt_span }) = self.stmts.last_mut()
            && text.end == span.start
        {
            text.end = span.end;
            stmt_span.end = span.end;
            return;
        }
        self.stmts.push(Stmt { kind: StmtKind::Raw { text: span, escape: false }, span });
    }

    /// Emits generated text.
    fn literal(&mut self, text: &str, at: Span) {
        self.expr(Expr::new(ExprKind::Literal(Literal::String(Arc::from(text), QuoteKind::Double)), at));
    }

    fn expr(&mut self, expr: Expr) {
        let span = expr.span;
        self.stmts.push(Stmt { kind: StmtKind::Expr(expr), span });
    }

    fn push(&mut self, stmt: Stmt) {
        self.stmts.push(stmt);
    }

    fn append(&mut self, other: Out) {
        let mut stmts = other.stmts.into_iter();
        if let Some(first) = stmts.next() {
            match first.kind {
                StmtKind::Raw { text, escape: false } => self.raw(text),
                _ => self.stmts.push(first),
            }
        }
        self.stmts.extend(stmts);
    }

    fn block(self, span: Span) -> Block {
        Block { stmts: self.stmts, span }
    }
}

fn escape(context: EscapeContext, value: Expr) -> Expr {
    let span = value.span;
    Expr::new(ExprKind::Escape(Box::new(EscapeExpr { context, value })), span)
}

/// A piece of a `{{ }}`-bearing text or attribute value.
enum Piece {
    Raw(Span),
    Expr(Expr),
    /// An assignment statement (text only).
    Stmt(Stmt),
}

/// The directives of one element.
#[derive(Default)]
struct Directives<'t> {
    for_: Option<&'t Attribute>,
    if_: Option<&'t Attribute>,
    else_if: Option<&'t Attribute>,
    else_: Option<&'t Attribute>,
    with: Option<&'t Attribute>,
    text: Option<&'t Attribute>,
    html: Option<&'t Attribute>,
    raw: Option<&'t Attribute>,
    /// `sb-attr:NAME`, by attribute index.
    attrs: Vec<(usize, String)>,
}

impl Directives<'_> {
    fn continues_chain(&self) -> bool {
        self.else_if.is_some() || self.else_.is_some()
    }
}

/// Attributes whose value is a URL, and how it is checked.
fn url_kind(tag: &str, attr: &str) -> Option<bool> {
    match attr {
        "href" | "src" | "action" | "formaction" | "cite" | "poster" | "background" | "longdesc" | "usemap"
        | "ping" | "manifest" | "codebase" | "xlink:href" | "lowsrc" | "dynsrc" | "classid" | "archive" | "profile"
        | "icon" => Some(false),
        "data" if tag == "object" => Some(false),
        "srcset" | "imagesrcset" => Some(true),
        _ => None,
    }
}

/// Diagnostics kept per template; later ones are dropped (each costs a
/// line/column computation).
const MAX_DIAGNOSTICS: usize = 100;

struct Compiler<'a> {
    source: &'a SourceFile,
    options: &'a HtmlOptions,
    /// The plain prefix, for messages.
    prefix: String,
    prefixes: Prefix,
    parser: ParserOptions,
    raw_html: bool,
    schemes: Arc<[Arc<str>]>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Compiler<'a> {
    fn error(&mut self, code: Code, span: Span, message: impl Into<String>) {
        if self.diagnostics.len() >= MAX_DIAGNOSTICS {
            return;
        }
        let category = if code == codes::HTML_RAW_DENIED { Category::Permission } else { Category::Parser };
        let location = Location::new(self.source, span);
        self.diagnostics.push(Diagnostic::error(code, category, message).with_location(location));
    }

    fn extend_diagnostics(&mut self, diagnostics: Diagnostics) {
        let room = MAX_DIAGNOSTICS.saturating_sub(self.diagnostics.len());
        self.diagnostics.extend(diagnostics.0.into_iter().take(room));
    }

    fn slice(&self, span: Span) -> &'a str {
        let source: &'a SourceFile = self.source;
        source.slice(span)
    }

    fn url_policy(&self, tag: &str, attr: &str) -> Option<UrlPolicy> {
        url_kind(tag, attr).map(|srcset| UrlPolicy { srcset, schemes: self.schemes.clone() })
    }

    fn directive_name(&self, attr: &Attribute) -> String {
        self.slice(attr.name_span).to_string()
    }

    // ----- children and directive chains ---------------------------------

    fn children(&mut self, nodes: &[Node], out: &mut Out) {
        scribra_syntax::stack::grow(|| self.children_inner(nodes, out));
    }

    fn children_inner(&mut self, nodes: &[Node], out: &mut Out) {
        let mut lead = None;
        let mut i = 0;
        while i < nodes.len() {
            match &nodes[i] {
                Node::Text(span) => {
                    if nodes.get(i + 1).is_some_and(|n| self.is_structural(n)) {
                        let (keep, owned) = self.split_indent(*span);
                        self.text(keep, out, false);
                        lead = owned;
                    } else {
                        self.text(*span, out, false);
                    }
                    i += 1;
                }
                node @ Node::Element(_) if self.is_structural(node) => {
                    i = self.structural(nodes, i, lead.take(), out);
                }
                Node::Element(element) => {
                    let directives = self.directives(element);
                    self.element(element, &directives, out);
                    i += 1;
                }
                Node::Comment(span) => {
                    if self.slice(*span).contains("{{") {
                        self.error(
                            codes::HTML_MARKUP,
                            *span,
                            "`{{ }}` inside an HTML comment is never evaluated; move it out of the comment or remove it",
                        );
                    }
                    out.raw(*span);
                    i += 1;
                }
                Node::RawText(span) | Node::Markup(span) | Node::StrayEnd(span) => {
                    out.raw(*span);
                    i += 1;
                }
            }
        }
    }

    /// An element with `sb-for`, `sb-if`, `sb-else-if` or `sb-else`.
    fn is_structural(&self, node: &Node) -> bool {
        let Node::Element(element) = node else { return false };
        element.directive
            && element.tag.attrs.iter().any(|a| {
                self.prefixes.strip(&a.name).is_some_and(|(d, _)| matches!(d, "for" | "if" | "else-if" | "else"))
            })
    }

    /// Splits the indentation of the line that a structural element starts
    /// on off the preceding text: from its last line break to its end, when
    /// that part is whitespace.
    fn split_indent(&self, span: Span) -> (Span, Option<Span>) {
        let text = self.slice(span);
        let Some(newline) = text.rfind('\n') else { return (span, None) };
        if !text[newline..].bytes().all(|b| b.is_ascii_whitespace()) {
            return (span, None);
        }
        let start = if newline > 0 && text.as_bytes()[newline - 1] == b'\r' { newline - 1 } else { newline };
        let at = span.start + start as u32;
        (Span::new(span.start, at), Some(Span::new(at, span.end)))
    }

    fn is_blank_text(&self, node: &Node) -> Option<Span> {
        match node {
            Node::Text(span) if self.slice(*span).bytes().all(|b| b.is_ascii_whitespace()) => Some(*span),
            _ => None,
        }
    }

    /// Compiles a structural element and the `sb-else-if`/`sb-else`
    /// siblings that continue it. Returns the index after the chain.
    fn structural(&mut self, nodes: &[Node], index: usize, lead: Option<Span>, out: &mut Out) -> usize {
        let Node::Element(first) = &nodes[index] else { return index + 1 };
        let first_d = self.directives(first);
        if first_d.continues_chain() {
            let attr = first_d.else_if.or(first_d.else_).map_or(first.tag.span, |a| a.name_span);
            self.error(
                codes::HTML_DIRECTIVE,
                attr,
                format!(
                    "`{0}else-if` and `{0}else` must be on the element sibling that directly follows an element with `{0}if`, `{0}else-if` or `{0}for` (only whitespace may come between them)",
                    self.prefix
                ),
            );
            if let Some(lead) = lead {
                out.raw(lead);
            }
            self.element(first, &first_d, out);
            return index + 1;
        }

        // Collect the chain: (element, directives, leading whitespace).
        let mut members = vec![(&**first, first_d, lead)];
        let mut next = index + 1;
        loop {
            let last = &members.last().expect("chain has a first member").1;
            let open = last.if_.is_some() && last.for_.is_none() || last.else_if.is_some();
            let for_else = members.len() == 1 && last.for_.is_some() && last.if_.is_none();
            if !open && !for_else {
                break;
            }
            let (gap, candidate) = match nodes.get(next) {
                Some(node) => match self.is_blank_text(node) {
                    Some(gap) => (Some(gap), next + 1),
                    None => (None, next),
                },
                None => break,
            };
            let Some(Node::Element(element)) = nodes.get(candidate) else { break };
            // Look at the names first: analyzing a sibling that is not part
            // of the chain would report its errors twice.
            let continues = element
                .tag
                .attrs
                .iter()
                .any(|a| self.prefixes.strip(&a.name).is_some_and(|(d, _)| matches!(d, "else" | "else-if")));
            if !continues {
                break;
            }
            let d = self.directives(element);
            if !d.continues_chain() {
                break;
            }
            if for_else && d.else_if.is_some() {
                let span = d.else_if.map_or(element.tag.span, |a| a.name_span);
                self.error(
                    codes::HTML_DIRECTIVE,
                    span,
                    format!("`{0}else-if` cannot follow `{0}for`; only `{0}else` can (it renders when the loop does not iterate)", self.prefix),
                );
            }
            members.push((&**element, d, gap));
            next = candidate + 1;
            if members.last().is_some_and(|m| m.1.else_.is_some()) {
                break;
            }
        }

        let span = first.span();
        let mut members = members.into_iter();
        let (first, first_d, lead) = members.next().expect("chain has a first member");
        if let Some(for_attr) = first_d.for_ {
            let mut body = self.member(first, &first_d, lead);
            if let Some(if_attr) = first_d.if_
                && let Some(condition) = self.directive_expr(if_attr)
            {
                body = Self::wrap_if(condition, body, None, false, span);
            }
            let else_body = members.next().map(|(element, d, gap)| self.member(element, &d, gap).block(element.span()));
            match self.for_header(for_attr) {
                Some((variable, iterator, options)) => out.push(Stmt {
                    kind: StmtKind::For(Box::new(ForStmt {
                        kind: ForKind::For,
                        variable: Some(variable),
                        iterator: Some(iterator),
                        options,
                        body: body.block(span),
                        else_body,
                    })),
                    span,
                }),
                None => out.append(body),
            }
            return next;
        }

        // An if chain.
        let rest: Vec<_> = members.collect();
        let first_body = self.member(first, &first_d, lead);
        let condition = first_d.if_.and_then(|a| self.directive_expr(a));
        let else_branch = self.chain_rest(rest);
        match condition {
            Some(condition) => {
                let stmt = Self::wrap_if(condition, first_body, else_branch, false, span);
                out.append(stmt);
            }
            None => out.append(first_body),
        }
        next
    }

    /// Builds the `else if`/`else` branch of an if chain.
    fn chain_rest(&mut self, mut rest: Vec<(&Element, Directives<'_>, Option<Span>)>) -> Option<Box<Stmt>> {
        if rest.is_empty() {
            return None;
        }
        let (element, d, gap) = rest.remove(0);
        let span = element.span();
        let body = self.member(element, &d, gap);
        if d.else_.is_some() {
            return Some(Box::new(Stmt { kind: StmtKind::Else(Box::new(ElseStmt { body: body.block(span) })), span }));
        }
        let condition = d.else_if.and_then(|a| self.directive_expr(a))?;
        let else_branch = self.chain_rest(rest);
        let mut wrapped = Self::wrap_if(condition, body, else_branch, true, span);
        wrapped.stmts.pop().map(Box::new)
    }

    fn wrap_if(condition: Expr, body: Out, else_branch: Option<Box<Stmt>>, is_else_if: bool, span: Span) -> Out {
        let stmt = Stmt {
            kind: StmtKind::If(Box::new(IfStmt {
                condition: Some(condition),
                then: body.block(span),
                else_branch,
                is_else_if,
            })),
            span,
        };
        Out { stmts: vec![stmt] }
    }

    /// One member of a chain: its leading whitespace and the element.
    fn member(&mut self, element: &Element, d: &Directives<'_>, lead: Option<Span>) -> Out {
        let mut out = Out::default();
        if let Some(lead) = lead {
            out.raw(lead);
        }
        self.element(element, d, &mut out);
        out
    }

    // ----- directives ------------------------------------------------------

    fn directives<'t>(&mut self, element: &'t Element) -> Directives<'t> {
        let mut d = Directives::default();
        if !element.directive {
            return d;
        }
        let tag = element.tag.name.as_str();
        let static_names: HashSet<&str> = element
            .tag
            .attrs
            .iter()
            .filter(|a| !self.prefixes.is_directive(&a.name))
            .map(|a| a.name.as_str())
            .collect();
        let mut seen = HashSet::new();
        let mut form: Option<bool> = None;
        for (index, attr) in element.tag.attrs.iter().enumerate() {
            let Some((directive, data_form)) = self.prefixes.strip(&attr.name) else { continue };
            match form {
                None => form = Some(data_form),
                Some(first) if first != data_form => {
                    let (used, other) = if data_form {
                        (&self.prefixes.data, &self.prefixes.plain)
                    } else {
                        (&self.prefixes.plain, &self.prefixes.data)
                    };
                    let message = format!(
                        "`{}` uses the `{used}` form, but this element already uses the `{other}` form; use one form per element",
                        self.directive_name(attr)
                    );
                    self.error(codes::HTML_DIRECTIVE, attr.name_span, message);
                }
                Some(_) => {}
            }
            if data_form && directive == "n" {
                let message = format!(
                    "`{}` is reserved for node ids (`node_ids`) and cannot be used in a template",
                    self.directive_name(attr)
                );
                self.error(codes::HTML_DIRECTIVE, attr.name_span, message);
                continue;
            }
            if !seen.insert(attr.name.as_str()) {
                let message = format!("Duplicate directive `{}`", self.directive_name(attr));
                self.error(codes::HTML_DIRECTIVE, attr.name_span, message);
                continue;
            }
            let (slot, needs_value) = match directive {
                "for" => (&mut d.for_, true),
                "if" => (&mut d.if_, true),
                "else-if" => (&mut d.else_if, true),
                "else" => (&mut d.else_, false),
                "with" => (&mut d.with, true),
                "text" => (&mut d.text, true),
                "html" => (&mut d.html, true),
                "raw" => (&mut d.raw, false),
                _ => {
                    if let Some(name) = computed_attribute_name(directive) {
                        self.attr_directive(tag, attr, name, &static_names);
                        d.attrs.push((index, name.to_string()));
                    } else {
                        let p = &self.prefix;
                        let message = format!(
                            "Unknown directive `{}`; the directives are {p}for, {p}if, {p}else-if, {p}else, {p}with, {p}text, {p}html, {p}raw and {p}attr:NAME (each also as data-{p}...)",
                            self.directive_name(attr),
                        );
                        self.error(codes::HTML_DIRECTIVE, attr.name_span, message);
                    }
                    continue;
                }
            };
            *slot = Some(attr);
            let has_value = attr.value.is_some_and(|v| !self.slice(v.inner).trim().is_empty());
            if needs_value && !has_value {
                let message = format!("The directive `{}` needs a value", self.directive_name(attr));
                self.error(codes::HTML_DIRECTIVE, attr.name_span, message);
            } else if !needs_value && has_value {
                let message = format!("The directive `{}` takes no value", self.directive_name(attr));
                self.error(codes::HTML_DIRECTIVE, attr.span, message);
            }
        }
        self.check_combinations(element, &d);
        d
    }

    fn attr_directive(&mut self, tag: &str, attr: &Attribute, name: &str, static_names: &HashSet<&str>) {
        let full = self.directive_name(attr);
        if name.is_empty() || name.contains(['"', '\'', '<', '{', '}']) {
            self.error(codes::HTML_DIRECTIVE, attr.name_span, format!("`{full}` does not name a valid attribute"));
        } else if let Some(reason) = unsafe_reason(tag, name) {
            self.error(
                codes::HTML_UNSAFE_CONTEXT,
                attr.name_span,
                format!("`{full}`: the attribute `{name}` {reason}, which escaping cannot make safe; dynamic values are not allowed in it"),
            );
        } else if static_names.contains(name) {
            self.error(
                codes::HTML_DIRECTIVE,
                attr.name_span,
                format!("`{full}` conflicts with the static attribute `{name}` on the same element"),
            );
        } else if tag == "template" {
            self.error(
                codes::HTML_DIRECTIVE,
                attr.name_span,
                format!(
                    "`{full}`: a `<template>` with directives is not emitted, so it cannot have computed attributes"
                ),
            );
        }
        if attr.value.is_none_or(|v| self.slice(v.inner).trim().is_empty()) {
            self.error(codes::HTML_DIRECTIVE, attr.name_span, format!("The directive `{full}` needs a value"));
        }
    }

    fn check_combinations(&mut self, element: &Element, d: &Directives<'_>) {
        let p = self.prefix.clone();
        let tag = element.tag.name.as_str();
        if let (Some(_), Some(html)) = (d.text, d.html) {
            self.error(
                codes::HTML_DIRECTIVE,
                html.name_span,
                format!("`{p}text` and `{p}html` cannot be used together"),
            );
        }
        if d.for_.is_some()
            && let Some(attr) = d.else_if.or(d.else_)
        {
            self.error(
                codes::HTML_DIRECTIVE,
                attr.name_span,
                format!("`{p}else` and `{p}else-if` cannot be combined with `{p}for` on the same element"),
            );
        }
        if d.if_.is_some()
            && let Some(attr) = d.else_if.or(d.else_)
        {
            self.error(
                codes::HTML_DIRECTIVE,
                attr.name_span,
                format!("`{p}if` cannot be combined with `{p}else-if` or `{p}else` on the same element"),
            );
        }
        if let (Some(_), Some(attr)) = (d.else_if, d.else_) {
            self.error(
                codes::HTML_DIRECTIVE,
                attr.name_span,
                format!("`{p}else-if` and `{p}else` cannot be used together"),
            );
        }
        if let Some(attr) = d.raw {
            if !matches!(tag, "script" | "style") {
                self.error(
                    codes::HTML_DIRECTIVE,
                    attr.name_span,
                    format!("`{p}raw` is only allowed on `<script>` and `<style>`"),
                );
            } else if let Some(other) = d.text.or(d.html) {
                self.error(
                    codes::HTML_DIRECTIVE,
                    other.name_span,
                    format!("`{p}raw` cannot be combined with `{p}text` or `{p}html`"),
                );
            }
        }
        if is_void(tag)
            && let Some(attr) = d.text.or(d.html)
        {
            let message = format!(
                "`{}` is not allowed on the void element `<{tag}>`, which has no content",
                self.directive_name(attr)
            );
            self.error(codes::HTML_DIRECTIVE, attr.name_span, message);
        }
        if !self.raw_html
            && let Some(attr) = d.html.or(d.raw)
        {
            let message = format!(
                "`{}` writes unescaped HTML, which requires the `raw_html` capability",
                self.directive_name(attr)
            );
            self.error(codes::HTML_RAW_DENIED, attr.name_span, message);
        }
    }

    /// Parses a directive value as one expression.
    fn directive_expr(&mut self, attr: &Attribute) -> Option<Expr> {
        let value = attr.value?;
        if self.slice(value.inner).trim().is_empty() {
            return None;
        }
        let options = ParserOptions { mode: ScriptMode::ScriptOnly, ..self.parser };
        let mut result = parse_range(self.source, options, value.inner);
        if result.has_errors() {
            self.extend_diagnostics(result.diagnostics);
            return None;
        }
        let mut stmts = std::mem::take(&mut result.page.body.stmts)
            .into_iter()
            .filter(|s| !matches!(s.kind, StmtKind::Nop | StmtKind::Escape(_)));
        match (stmts.next(), stmts.next()) {
            (Some(Stmt { kind: StmtKind::Expr(expr), .. }), None) if !matches!(expr.kind, ExprKind::Assign(_)) => {
                Some(expr)
            }
            _ => {
                let message = format!("The value of `{}` must be a single expression", self.directive_name(attr));
                self.error(codes::HTML_DIRECTIVE, value.inner, message);
                None
            }
        }
    }

    fn for_header(&mut self, attr: &Attribute) -> Option<(Expr, Expr, Vec<scribra_syntax::ast::NamedArgument>)> {
        let value = attr.value?;
        if self.slice(value.inner).trim().is_empty() {
            return None;
        }
        let (header, diagnostics) = parse_for_header(self.source, self.parser, value.inner);
        if diagnostics.has_errors() {
            self.extend_diagnostics(diagnostics);
            return None;
        }
        match (header.variable, header.iterator) {
            (Some(variable), Some(iterator)) => Some((variable, iterator, header.options)),
            _ => {
                let message = format!(
                    "The value of `{}` must be `item in collection` with optional loop options",
                    self.directive_name(attr)
                );
                self.error(codes::HTML_DIRECTIVE, value.inner, message);
                None
            }
        }
    }

    // ----- elements ----------------------------------------------------------

    /// Emits an element: `sb-with` around its tags and content.
    fn element(&mut self, element: &Element, d: &Directives<'_>, out: &mut Out) {
        let unwrap = element.tag.name == "template" && element.directive;
        let mut inner = Out::default();
        if !unwrap {
            self.start_tag(element, d, &mut inner);
        }
        if !is_void(&element.tag.name) {
            self.content(element, d, &mut inner);
        }
        if !unwrap && let Some(end) = element.end {
            inner.raw(end);
        }
        match d.with.and_then(|attr| self.directive_expr(attr)) {
            Some(target) => {
                let span = element.span();
                out.push(Stmt {
                    kind: StmtKind::With(Box::new(WithStmt { target: Some(target), body: inner.block(span) })),
                    span,
                });
            }
            None => out.append(inner),
        }
    }

    fn start_tag(&mut self, element: &Element, d: &Directives<'_>, out: &mut Out) {
        let tag = &element.tag;
        if tag.name.contains(['{', '}']) {
            self.error(codes::HTML_MARKUP, tag.head, "`{{ }}` is not allowed in tag names");
        }
        let node_id = self.options.node_ids.then(|| format!(" data-sb-n=\"{}\"", element.id));
        let dynamic = element.directive
            || tag.attrs.iter().any(|a| {
                self.slice(a.name_span).contains("{{") || a.value.is_some_and(|v| self.slice(v.inner).contains("{{"))
            });
        out.raw(tag.head);
        if let Some(id) = &node_id {
            out.literal(id, tag.head);
        }
        if !dynamic {
            out.raw(Span::new(tag.head.end, tag.span.end));
            return;
        }
        for (index, attr) in tag.attrs.iter().enumerate() {
            if self.prefixes.is_directive(&attr.name) {
                if let Some((_, name)) = d.attrs.iter().find(|(i, _)| *i == index) {
                    self.computed_attribute(&tag.name, attr, name, out);
                }
                continue;
            }
            let name = self.slice(attr.name_span);
            if name.contains("{{") || name.contains("}}") {
                self.error(
                    codes::HTML_MARKUP,
                    attr.name_span,
                    "`{{ }}` is not allowed in attribute names or between attributes; use `sb-attr:NAME`"
                        .replace("sb-", &self.prefix),
                );
                continue;
            }
            match attr.value {
                Some(value) if self.slice(value.inner).contains("{{") => self.dynamic_attribute(&tag.name, attr, out),
                _ => out.raw(attr.span),
            }
        }
        out.raw(tag.close);
    }

    fn computed_attribute(&mut self, tag: &str, attr: &Attribute, name: &str, out: &mut Out) {
        if name.is_empty() || unsafe_reason(tag, name).is_some() {
            return;
        }
        let Some(value) = self.directive_expr(attr) else { return };
        let url = self.url_policy(tag, name);
        out.expr(escape(EscapeContext::OptionalAttribute { name: Arc::from(name), url }, value));
    }

    fn dynamic_attribute(&mut self, tag: &str, attr: &Attribute, out: &mut Out) {
        let Some(value) = attr.value else { return };
        if value.quote.is_none() {
            self.error(
                codes::HTML_UNSAFE_CONTEXT,
                value.inner,
                format!(
                    "Quote the value of `{}`: an unquoted attribute value cannot hold `{{{{ }}}}` safely",
                    attr.name
                ),
            );
            return;
        }
        if let Some(reason) = unsafe_reason(tag, &attr.name) {
            self.error(
                codes::HTML_UNSAFE_CONTEXT,
                value.inner,
                format!(
                    "The attribute `{}` {reason}, which escaping cannot make safe; `{{{{ }}}}` is not allowed in it",
                    attr.name
                ),
            );
            return;
        }
        let pieces = self.pieces(value.inner, true);
        out.raw(Span::new(attr.span.start, value.inner.start));
        match self.url_policy(tag, &attr.name) {
            Some(policy) => {
                let parts = pieces
                    .into_iter()
                    .filter_map(|piece| match piece {
                        Piece::Raw(span) => Some(Expr::new(
                            ExprKind::Literal(Literal::String(Arc::from(self.slice(span)), QuoteKind::Double)),
                            span,
                        )),
                        Piece::Expr(expr) => Some(expr),
                        Piece::Stmt(_) => None,
                    })
                    .collect();
                out.expr(escape(EscapeContext::Url(policy), Expr::new(ExprKind::Array(parts), value.inner)));
            }
            None => {
                for piece in pieces {
                    match piece {
                        Piece::Raw(span) => out.raw(span),
                        Piece::Expr(expr) => out.expr(escape(EscapeContext::Attribute, expr)),
                        Piece::Stmt(stmt) => out.push(stmt),
                    }
                }
            }
        }
        out.raw(Span::new(value.inner.end, attr.span.end));
    }

    fn content(&mut self, element: &Element, d: &Directives<'_>, out: &mut Out) {
        if let Some(attr) = d.text {
            if let Some(value) = self.directive_expr(attr) {
                out.expr(escape(EscapeContext::Text, value));
            }
            return;
        }
        if let Some(attr) = d.html {
            if let Some(value) = self.directive_expr(attr) {
                out.expr(escape(EscapeContext::Raw, value));
            }
            return;
        }
        let tag = element.tag.name.as_str();
        if !is_raw_text(tag) {
            self.children(&element.children, out);
            return;
        }
        for child in &element.children {
            let span = match child {
                Node::RawText(span) | Node::Text(span) => *span,
                _ => continue,
            };
            if matches!(tag, "textarea" | "title") && self.has_code(span) {
                self.text(span, out, false);
            } else if d.raw.is_some() && matches!(tag, "script" | "style") {
                self.text(span, out, true);
            } else if self.slice(span).contains("{{") {
                self.error(
                    codes::HTML_UNSAFE_CONTEXT,
                    span,
                    format!(
                        "`{{{{ }}}}` is not allowed inside `<{tag}>`: its content cannot be escaped. Pass data through a `data-` attribute, or add `{}raw` to `<script>`/`<style>` to insert it unescaped",
                        self.prefix
                    ),
                );
            } else {
                out.raw(span);
            }
        }
    }

    // ----- text and {{ }} ----------------------------------------------------

    fn has_code(&self, span: Span) -> bool {
        let text = self.slice(span);
        text.contains("{{") || text.match_indices("{%").any(|(i, _)| escape_level(&text.as_bytes()[i..]).is_some())
    }

    /// Emits text, compiling its `{{ }}` blocks. `raw` writes values
    /// unescaped (`sb-raw`).
    fn text(&mut self, span: Span, out: &mut Out, raw: bool) {
        let pieces = if self.has_code(span) { self.pieces(span, false) } else { vec![Piece::Raw(span)] };
        let context = if raw { EscapeContext::Raw } else { EscapeContext::Text };
        for piece in pieces {
            match piece {
                Piece::Raw(span) => {
                    if !raw {
                        self.refuse_open_tag(span);
                    }
                    out.raw(span);
                }
                Piece::Expr(expr) => out.expr(escape(context.clone(), expr)),
                Piece::Stmt(stmt) => out.push(stmt),
            }
        }
    }

    /// Refuses static text that ends in `<` or `</`: a value written right
    /// after it would become a tag name and attributes, which hold no
    /// character that escaping changes. What follows does not matter,
    /// because directives can remove it from the output.
    fn refuse_open_tag(&mut self, span: Span) {
        let text = self.slice(span);
        let before_slash = text.strip_suffix('/').unwrap_or(text);
        if before_slash.ends_with('<') {
            let start = span.start + before_slash.len() as u32 - 1;
            self.error(
                codes::HTML_UNSAFE_CONTEXT,
                Span::new(start, span.end),
                "This `<` can turn the text after it into a tag, which escaping cannot make safe; write `&lt;`",
            );
        }
    }

    /// Parses a range in template mode and keeps text, expressions and
    /// (outside attributes) assignments.
    fn pieces(&mut self, span: Span, in_attribute: bool) -> Vec<Piece> {
        let options = ParserOptions { mode: ScriptMode::Template, ..self.parser };
        let mut result = parse_range(self.source, options, span);
        if result.has_errors() {
            self.extend_diagnostics(result.diagnostics);
            return Vec::new();
        }
        let mut pieces = Vec::new();
        for stmt in std::mem::take(&mut result.page.body.stmts) {
            match stmt.kind {
                StmtKind::Raw { text, .. } => pieces.push(Piece::Raw(text)),
                StmtKind::Escape(_) | StmtKind::Nop => {}
                StmtKind::Expr(ref expr) if matches!(expr.kind, ExprKind::Assign(_)) => {
                    if in_attribute {
                        self.error(codes::HTML_STATEMENT, stmt.span, "Assignments are not allowed in attribute values");
                    } else {
                        pieces.push(Piece::Stmt(stmt));
                    }
                }
                StmtKind::Expr(expr) => pieces.push(Piece::Expr(expr)),
                ref other => {
                    let message = self.statement_message(other);
                    self.error(codes::HTML_STATEMENT, stmt.span, message);
                }
            }
        }
        pieces
    }

    fn statement_message(&self, kind: &StmtKind) -> String {
        let p = &self.prefix;
        let (name, hint) = match kind {
            StmtKind::If(_) | StmtKind::Else(_) => {
                ("if", format!("use `{p}if`, `{p}else-if` and `{p}else` on the elements to show or hide"))
            }
            StmtKind::For(f) if f.kind == ForKind::TableRow => {
                ("tablerow", format!("use `{p}for` on the `<tr>` or `<td>` that repeats"))
            }
            StmtKind::For(_) => ("for", format!("use `{p}for` on the element that repeats")),
            StmtKind::With(_) => ("with", format!("use `{p}with` on the element")),
            StmtKind::Case(_) | StmtKind::When(_) => {
                ("case", format!("use `{p}if` / `{p}else-if` on the elements, one per case"))
            }
            StmtKind::While(_) => ("while", "loops other than `for` are not available in HTML mode".to_string()),
            StmtKind::Capture(_) => ("capture", "`capture` is not available in HTML mode".to_string()),
            StmtKind::Wrap(_) => ("wrap", "`wrap` is not available in HTML mode".to_string()),
            StmtKind::Function(_) => ("func", "functions cannot be declared in HTML mode".to_string()),
            StmtKind::Import(_) => ("import", format!("use `{p}with` on the element instead")),
            StmtKind::ReadOnly(_) => ("readonly", "`readonly` is not available in HTML mode".to_string()),
            StmtKind::Return(_) => ("ret", "`ret` is not available in HTML mode".to_string()),
            StmtKind::Break => ("break", "`break` is not available in HTML mode".to_string()),
            StmtKind::Continue => ("continue", "`continue` is not available in HTML mode".to_string()),
            _ => ("end", format!("blocks are written as `{p}*` attributes, so there is nothing to end")),
        };
        format!("`{{{{ {name} }}}}` is not allowed in HTML templates, where `{{{{ }}}}` holds only expressions: {hint}")
    }
}
