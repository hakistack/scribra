//! A light element tree over the token stream (ADR 0019, section 2).
//!
//! No HTML5 tree construction is done: the tree only records the extent of
//! each element. Void elements have no end tag; an end tag closes the
//! nearest matching open element; elements with optional end tags may be
//! closed implicitly. An element carrying directives must be closed
//! explicitly, so its extent is never a guess.

use scribra_syntax::Span;

use crate::prefix::Prefix;
use crate::tokenizer::{StartTag, Token};

/// A node of the tree.
#[derive(Debug)]
pub(crate) enum Node {
    Text(Span),
    RawText(Span),
    Comment(Span),
    Markup(Span),
    /// An end tag without a matching open element, kept verbatim.
    StrayEnd(Span),
    Element(Box<Element>),
}

/// An element and its content.
#[derive(Debug)]
pub(crate) struct Element {
    pub id: u32,
    pub tag: StartTag,
    pub children: Vec<Node>,
    /// The end tag, when the element was closed explicitly.
    pub end: Option<Span>,
    /// End offset of the element's extent.
    pub extent_end: u32,
    /// The element carries at least one directive attribute.
    pub directive: bool,
}

impl Drop for Element {
    /// Drops the subtree iteratively: deep markup must not overflow the
    /// stack of the thread that compiles it.
    fn drop(&mut self) {
        let mut pending = std::mem::take(&mut self.children);
        while let Some(node) = pending.pop() {
            if let Node::Element(mut element) = node {
                pending.append(&mut element.children);
            }
        }
    }
}

impl Element {
    pub fn span(&self) -> Span {
        Span::new(self.tag.span.start, self.extent_end)
    }
}

/// A tree error.
#[derive(Debug)]
pub(crate) struct TreeError {
    pub span: Span,
    pub message: String,
}

pub(crate) fn is_void(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
            | "basefont"
            | "bgsound"
            | "frame"
            | "keygen"
    )
}

/// Elements whose end tag may be omitted (HTML spec, "optional tags").
fn has_optional_end_tag(name: &str) -> bool {
    matches!(
        name,
        "html"
            | "head"
            | "body"
            | "li"
            | "dt"
            | "dd"
            | "p"
            | "rt"
            | "rp"
            | "optgroup"
            | "option"
            | "colgroup"
            | "caption"
            | "thead"
            | "tbody"
            | "tfoot"
            | "tr"
            | "td"
            | "th"
    )
}

/// Whether a start tag `new` implicitly closes the open element `open`.
fn closes_on_start(open: &str, new: &str) -> bool {
    match open {
        "li" => new == "li",
        "dt" | "dd" => matches!(new, "dt" | "dd"),
        "rt" | "rp" => matches!(new, "rt" | "rp"),
        "option" => matches!(new, "option" | "optgroup"),
        "optgroup" => new == "optgroup",
        "tr" => matches!(new, "tr" | "tbody" | "thead" | "tfoot"),
        "td" | "th" => matches!(new, "td" | "th" | "tr" | "tbody" | "thead" | "tfoot"),
        "thead" | "tbody" | "tfoot" => matches!(new, "tbody" | "tfoot"),
        "colgroup" | "caption" => matches!(new, "thead" | "tbody" | "tfoot" | "tr" | "colgroup" | "caption"),
        "p" => matches!(
            new,
            "address"
                | "article"
                | "aside"
                | "blockquote"
                | "details"
                | "dialog"
                | "div"
                | "dl"
                | "fieldset"
                | "figcaption"
                | "figure"
                | "footer"
                | "form"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "header"
                | "hgroup"
                | "hr"
                | "main"
                | "menu"
                | "nav"
                | "ol"
                | "p"
                | "pre"
                | "section"
                | "table"
                | "ul"
        ),
        _ => false,
    }
}

/// Depth limits of the tree.
pub(crate) struct Depth {
    /// Open elements.
    pub elements: usize,
    /// Open elements with directives (each nests statements in the AST).
    pub directives: usize,
}

/// Builds the tree. Building stops at the first depth error.
pub(crate) fn build(tokens: Vec<Token>, prefix: &Prefix, depth: &Depth) -> (Vec<Node>, Vec<TreeError>) {
    let mut builder =
        Builder { root: Vec::new(), open: Vec::new(), errors: Vec::new(), next_id: 0, directives_open: 0 };
    for token in tokens {
        if !builder.token(token, prefix, depth) {
            break;
        }
    }
    let end = builder.last_end();
    while let Some(element) = builder.open.pop() {
        if element.directive {
            builder.errors.push(TreeError {
                span: element.tag.span,
                message: format!(
                    "The element `<{}>` carries directives but has no end tag `</{}>`",
                    element.tag.name, element.tag.name
                ),
            });
        }
        builder.close(element, None, end);
    }
    (builder.root, builder.errors)
}

struct Builder {
    root: Vec<Node>,
    open: Vec<Element>,
    errors: Vec<TreeError>,
    next_id: u32,
    directives_open: usize,
}

impl Builder {
    fn push(&mut self, node: Node) {
        match self.open.last_mut() {
            Some(parent) => parent.children.push(node),
            None => self.root.push(node),
        }
    }

    fn last_end(&self) -> u32 {
        fn node_end(node: &Node) -> u32 {
            match node {
                Node::Text(s) | Node::RawText(s) | Node::Comment(s) | Node::Markup(s) | Node::StrayEnd(s) => s.end,
                Node::Element(e) => e.extent_end,
            }
        }
        let mut end = 0;
        for element in &self.open {
            end = end.max(element.tag.span.end);
            if let Some(last) = element.children.last() {
                end = end.max(node_end(last));
            }
        }
        if let Some(last) = self.root.last() {
            end = end.max(node_end(last));
        }
        end
    }

    /// Closes `element` (already popped) and attaches it to its parent.
    fn close(&mut self, mut element: Element, end: Option<Span>, extent_end: u32) {
        if element.directive {
            self.directives_open -= 1;
        }
        element.end = end;
        element.extent_end = extent_end.max(element.tag.span.end);
        self.push(Node::Element(Box::new(element)));
    }

    /// Closes the top element implicitly at `at`.
    fn close_implicitly(&mut self, at: u32, reason: &str) {
        let Some(element) = self.open.pop() else { return };
        if element.directive {
            self.errors.push(TreeError {
                span: element.tag.span,
                message: format!(
                    "The element `<{}>` carries directives, so it needs an explicit end tag `</{}>` (it is closed implicitly by {reason})",
                    element.tag.name, element.tag.name
                ),
            });
        } else if !has_optional_end_tag(&element.tag.name) {
            self.errors.push(TreeError {
                span: element.tag.span,
                message: format!("Missing end tag `</{}>` (the element is closed by {reason})", element.tag.name),
            });
        }
        self.close(element, None, at);
    }

    /// Adds a token; `false` when building must stop.
    fn token(&mut self, token: Token, prefix: &Prefix, depth: &Depth) -> bool {
        match token {
            Token::Text(s) => self.push(Node::Text(s)),
            Token::RawText(s) => self.push(Node::RawText(s)),
            Token::Comment(s) => self.push(Node::Comment(s)),
            Token::Markup(s) => self.push(Node::Markup(s)),
            Token::StartTag(tag) => {
                while let Some(top) = self.open.last() {
                    if !closes_on_start(&top.tag.name, &tag.name) {
                        break;
                    }
                    let reason = format!("`<{}>`", tag.name);
                    self.close_implicitly(tag.span.start, &reason);
                }
                let id = self.next_id;
                self.next_id += 1;
                let directive = tag.attrs.iter().any(|a| prefix.is_directive(&a.name));
                let foreign = matches!(tag.name.as_str(), "svg" | "math")
                    || self.open.iter().any(|e| matches!(e.tag.name.as_str(), "svg" | "math"));
                let element = Element { id, tag, children: Vec::new(), end: None, extent_end: 0, directive };
                if is_void(&element.tag.name) || (element.tag.self_closing && foreign) {
                    let end = element.tag.span.end;
                    if element.directive {
                        self.directives_open += 1;
                    }
                    self.close(element, None, end);
                    return true;
                }
                if element.tag.self_closing {
                    self.errors.push(TreeError {
                        span: element.tag.span,
                        message: format!(
                            "`<{0} />` does not close the element in HTML; write `<{0}></{0}>`",
                            element.tag.name
                        ),
                    });
                }
                if self.open.len() >= depth.elements {
                    self.errors.push(TreeError {
                        span: element.tag.span,
                        message: format!("Elements are nested more than {} levels deep", depth.elements),
                    });
                    return false;
                }
                if element.directive && self.directives_open >= depth.directives {
                    self.errors.push(TreeError {
                        span: element.tag.span,
                        message: format!(
                            "Elements with directives are nested more than {} levels deep (`expression_depth_limit`)",
                            depth.directives
                        ),
                    });
                    return false;
                }
                if element.directive {
                    self.directives_open += 1;
                }
                self.open.push(element);
            }
            Token::EndTag(end) => {
                let Some(index) = self.open.iter().rposition(|e| e.tag.name == end.name) else {
                    // Outside directives a stray end tag is kept verbatim:
                    // layout partials close elements opened elsewhere.
                    if self.directives_open > 0 {
                        self.errors.push(TreeError {
                            span: end.span,
                            message: format!("Unexpected end tag `</{}>`: no open element matches it", end.name),
                        });
                    }
                    self.push(Node::StrayEnd(end.span));
                    return true;
                };
                let reason = format!("`</{}>`", end.name);
                while self.open.len() > index + 1 {
                    self.close_implicitly(end.span.start, &reason);
                }
                if let Some(element) = self.open.pop() {
                    self.close(element, Some(end.span), end.span.end);
                }
            }
        }
        true
    }
}
