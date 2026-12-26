//! A span-preserving HTML tokenizer for templates (ADR 0019).
//!
//! It follows the WHATWG tokenization states that templates need (data,
//! tags, attributes, comments, markup declarations, raw text) and records
//! the byte span of every token, attribute name and attribute value.
//! Character references are not decoded: the compiler copies source bytes
//! verbatim wherever no directive applies.
//!
//! In text, `{{ ... }}` and `{%{ ... }%}` are skipped as a unit, so a `<`
//! inside an expression (`{{ a < b }}`) does not start a tag.
//!
//! Markup whose extent depends on browser state that the tokenizer does not
//! track (namespaces, scripting) or that ends earlier than it seems is an
//! error: a value after it could land in a `<script>`.

use scribra_syntax::Span;

/// One token of the template.
#[derive(Clone, Debug)]
pub(crate) enum Token {
    /// Character data (possibly with `{{ }}` blocks).
    Text(Span),
    /// The content of a raw-text element (`script`, `style`, ...).
    RawText(Span),
    /// `<!-- ... -->`.
    Comment(Span),
    /// `<!DOCTYPE ...>`, `<?...>`, `<![CDATA[...]]>` and other declarations.
    Markup(Span),
    /// A start tag.
    StartTag(StartTag),
    /// An end tag.
    EndTag(EndTag),
}

/// A start tag with its attributes.
#[derive(Clone, Debug)]
pub(crate) struct StartTag {
    /// Lowercase tag name.
    pub name: String,
    /// `<` through the end of the tag name.
    pub head: Span,
    /// The whole tag, `<` through `>`.
    pub span: Span,
    /// Attributes in source order.
    pub attrs: Vec<Attribute>,
    /// Whitespace after the last attribute through `>` or `/>`.
    pub close: Span,
    /// Written as `<x ... />`.
    pub self_closing: bool,
}

/// An attribute of a start tag.
#[derive(Clone, Debug)]
pub(crate) struct Attribute {
    /// Lowercase name.
    pub name: String,
    /// The name as written.
    pub name_span: Span,
    /// Leading whitespace through the end of the value (or name).
    pub span: Span,
    /// The value, when there is one.
    pub value: Option<AttrValue>,
}

/// An attribute value.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AttrValue {
    /// The value without its quotes.
    pub inner: Span,
    /// The quote character, `None` for an unquoted value.
    pub quote: Option<char>,
}

/// An end tag.
#[derive(Clone, Debug)]
pub(crate) struct EndTag {
    /// Lowercase tag name.
    pub name: String,
    /// The whole tag.
    pub span: Span,
}

/// A tokenizer error.
#[derive(Clone, Debug)]
pub(crate) struct TokenError {
    pub span: Span,
    pub message: String,
}

/// Elements whose content is raw text: never parsed as markup.
pub(crate) fn is_raw_text(name: &str) -> bool {
    matches!(name, "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" | "textarea" | "title" | "plaintext")
}

fn span(start: usize, end: usize) -> Span {
    Span::new(start as u32, end as u32)
}

/// The number of `%` in the escape block marker (`{%{`, `{%%{`, ...) that
/// `bytes` starts with. The closing marker has the same number.
pub(crate) fn escape_level(bytes: &[u8]) -> Option<usize> {
    let level = bytes.strip_prefix(b"{")?.iter().take_while(|&&b| b == b'%').count();
    (level > 0 && bytes.get(level + 1) == Some(&b'{')).then_some(level)
}

/// Tokenizes `text`. Errors are collected; tokenizing continues after them
/// where it can.
pub(crate) fn tokenize(text: &str) -> (Vec<Token>, Vec<TokenError>) {
    let mut t = Tokenizer::new(text, false);
    t.run();
    (t.tokens, t.errors)
}

/// Whether `content` as a whole fits in a raw-text element that a browser
/// may parse as markup (inside `<svg>` or `<math>`): no `<` that starts
/// anything, except CDATA sections when `cdata`.
fn is_text_in_foreign(content: &str, cdata: bool) -> bool {
    let mut rest = content;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        if cdata && let Some((_, after)) = rest.strip_prefix("![CDATA[").and_then(|r| r.split_once("]]>")) {
            rest = after;
        } else if rest.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?')) {
            return false;
        }
    }
    true
}

struct Tokenizer<'a> {
    text: &'a str,
    bytes: &'a [u8],
    /// `{{` and `{%{` are plain text (the content of an escape block).
    literal: bool,
    pos: usize,
    tokens: Vec<Token>,
    errors: Vec<TokenError>,
    text_start: usize,
    /// Open `svg` (`true`) and `math` (`false`) elements.
    foreign: Vec<bool>,
    /// `<noscript>` content is checked up to here.
    noscript_end: usize,
}

impl<'a> Tokenizer<'a> {
    fn new(text: &'a str, literal: bool) -> Self {
        Tokenizer {
            text,
            bytes: text.as_bytes(),
            literal,
            pos: 0,
            tokens: Vec::new(),
            errors: Vec::new(),
            text_start: 0,
            foreign: Vec::new(),
            noscript_end: 0,
        }
    }

    /// Tokenizes `start..end` as literal text. Returns whether it ends
    /// inside a tag, a comment or a raw-text element, so that the text after
    /// it would land there, and the `foreign` elements open at its end.
    fn check_literal(&self, start: usize, end: usize, noscript_end: usize) -> (bool, Vec<bool>) {
        let mut t = Tokenizer::new(&self.text[start..end], true);
        t.foreign.clone_from(&self.foreign);
        t.noscript_end = noscript_end;
        t.run();
        let last_tag = t.tokens.iter().rev().find(|t| matches!(t, Token::StartTag(_) | Token::EndTag(_)));
        let open = !t.errors.is_empty() || matches!(last_tag, Some(Token::StartTag(t)) if is_raw_text(&t.name));
        (open, t.foreign)
    }

    fn error(&mut self, start: usize, end: usize, message: impl Into<String>) {
        self.errors.push(TokenError { span: span(start, end), message: message.into() });
    }

    fn starts_with(&self, at: usize, s: &str) -> bool {
        self.bytes.get(at..at + s.len()).is_some_and(|b| b == s.as_bytes())
    }

    fn starts_with_ci(&self, at: usize, s: &str) -> bool {
        self.bytes.get(at..at + s.len()).is_some_and(|b| b.eq_ignore_ascii_case(s.as_bytes()))
    }

    fn find(&self, from: usize, needle: &str) -> Option<usize> {
        self.text.get(from..)?.find(needle).map(|i| from + i)
    }

    fn flush_text(&mut self, end: usize) {
        if end > self.text_start {
            self.tokens.push(Token::Text(span(self.text_start, end)));
        }
    }

    fn run(&mut self) {
        let len = self.bytes.len();
        while self.pos < len {
            let b = self.bytes[self.pos];
            if b == b'{' && !self.literal && self.starts_with(self.pos, "{{") {
                self.skip_code_block();
                continue;
            }
            if !self.literal
                && let Some(level) = escape_level(&self.bytes[self.pos..])
            {
                let start = self.pos;
                let content = start + level + 2;
                let end = self.find(content, &format!("}}{}}}", "%".repeat(level)));
                self.pos = end.map_or(len, |i| i + level + 2);
                let (open, foreign) = self.check_literal(content, end.unwrap_or(len), 0);
                if open {
                    self.error(start, self.pos, "Close the markup opened inside `{%{ }%}` before the block ends");
                }
                self.foreign = foreign;
                continue;
            }
            if b != b'<' {
                self.pos += 1;
                continue;
            }
            let start = self.pos;
            let next = self.bytes.get(start + 1).copied().unwrap_or(0);
            if self.starts_with(start, "<!--") {
                self.flush_text(start);
                let end = match self.find(start + 4, "-->") {
                    Some(i) => i + 3,
                    None => {
                        self.error(start, len, "Unterminated comment: missing `-->`");
                        len
                    }
                };
                let content = &self.text[start + 4..end];
                if content.starts_with('>') || content.starts_with("->") || content.contains("--!>") {
                    self.error(
                        start,
                        end,
                        "Browsers end this comment before its `-->`: remove the `>` or `--!>` in it",
                    );
                }
                self.tokens.push(Token::Comment(span(start, end)));
                self.pos = end;
                self.text_start = end;
            } else if self.starts_with(start, "<![CDATA[") {
                self.flush_text(start);
                let end = self.find(start + 9, "]]>").map_or(len, |i| i + 3);
                if !self.text[start..end].ends_with("]]>") {
                    self.error(start, end, "Unterminated CDATA section: missing `]]>`");
                } else if self.text[start..end - 1].contains('>') {
                    self.error(
                        start,
                        end,
                        "Outside `<svg>` and `<math>`, browsers end a CDATA section at its first `>`: write text with `&gt;` instead",
                    );
                }
                self.tokens.push(Token::Markup(span(start, end)));
                self.pos = end;
                self.text_start = end;
            } else if next == b'!' || next == b'?' {
                self.flush_text(start);
                let end = self.find(start + 2, ">").map_or(len, |i| i + 1);
                if self.bytes[end - 1] != b'>' {
                    self.error(start, end, "Unterminated declaration: missing `>`");
                }
                self.tokens.push(Token::Markup(span(start, end)));
                self.pos = end;
                self.text_start = end;
            } else if next == b'/' && self.bytes.get(start + 2).is_some_and(u8::is_ascii_alphabetic) {
                self.flush_text(start);
                self.end_tag(start);
            } else if next.is_ascii_alphabetic() {
                self.flush_text(start);
                self.start_tag(start);
            } else if next == b'/' && !matches!(self.bytes.get(start + 2), None | Some(b'{')) {
                self.error(start, start + 2, "`</` without a tag name starts a comment in browsers; write `&lt;/`");
                self.pos += 2;
            } else {
                // A lone `<` is text. The compiler refuses it where a value
                // could complete it into a tag.
                self.pos += 1;
            }
        }
        self.flush_text(len);
    }

    /// Skips `{{ ... }}`, honoring string literals so that `}}` inside a
    /// string does not end the block.
    fn skip_code_block(&mut self) {
        let len = self.bytes.len();
        let mut i = self.pos + 2;
        let mut quote: Option<u8> = None;
        while i < len {
            let b = self.bytes[i];
            match quote {
                Some(q) => {
                    if b == b'\\' && q != b'`' {
                        i += 1;
                    } else if b == q {
                        quote = None;
                    }
                }
                None => {
                    if b == b'"' || b == b'\'' || b == b'`' {
                        quote = Some(b);
                    } else if b == b'}' && self.bytes.get(i + 1) == Some(&b'}') {
                        self.pos = i + 2;
                        return;
                    }
                }
            }
            i += 1;
        }
        // Unterminated: the Scriban parser reports it when the text is
        // compiled.
        self.pos = len;
    }

    fn tag_name_end(&self, from: usize) -> usize {
        let mut i = from;
        while i < self.bytes.len() && !matches!(self.bytes[i], b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b'/' | b'>') {
            i += 1;
        }
        i
    }

    fn skip_whitespace(&self, from: usize) -> usize {
        let mut i = from;
        while i < self.bytes.len() && matches!(self.bytes[i], b' ' | b'\t' | b'\n' | b'\r' | b'\x0c') {
            i += 1;
        }
        i
    }

    fn end_tag(&mut self, start: usize) {
        let name_end = self.tag_name_end(start + 2);
        let name = self.text[start + 2..name_end].to_ascii_lowercase();
        let end = match self.find(name_end, ">") {
            Some(i) => i + 1,
            None => {
                self.error(start, self.bytes.len(), format!("Unterminated end tag `</{name}`"));
                self.bytes.len()
            }
        };
        if self.text[name_end..end].contains(['"', '\'']) {
            self.error(start, end, format!("The end tag `</{name}>` cannot have attributes"));
        }
        if matches!(name.as_str(), "svg" | "math")
            && let Some(i) = self.foreign.iter().rposition(|&svg| svg == (name == "svg"))
        {
            self.foreign.truncate(i);
        }
        self.tokens.push(Token::EndTag(EndTag { name, span: span(start, end) }));
        self.pos = end;
        self.text_start = end;
    }

    fn start_tag(&mut self, start: usize) {
        let len = self.bytes.len();
        let name_end = self.tag_name_end(start + 1);
        let name = self.text[start + 1..name_end].to_ascii_lowercase();
        let mut attrs = Vec::new();
        let mut i = name_end;
        let (close_start, end, self_closing) = loop {
            let ws_start = i;
            i = self.skip_whitespace(i);
            if i >= len {
                self.error(start, len, format!("Unterminated start tag `<{name}`: missing `>`"));
                break (ws_start, len, false);
            }
            match self.bytes[i] {
                b'>' => break (ws_start, i + 1, false),
                b'/' if self.bytes.get(i + 1) == Some(&b'>') => break (ws_start, i + 2, true),
                b'/' => {
                    i += 1;
                    continue;
                }
                _ => {}
            }
            // Attribute name: the first character may be `=`.
            let name_start = i;
            i += 1;
            while i < len && !matches!(self.bytes[i], b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b'/' | b'>' | b'=') {
                i += 1;
            }
            let name_span = span(name_start, i);
            let attr_name = self.text[name_start..i].to_ascii_lowercase();
            let after_name = i;
            let j = self.skip_whitespace(i);
            let mut value = None;
            let mut attr_end = after_name;
            if j < len && self.bytes[j] == b'=' {
                let k = self.skip_whitespace(j + 1);
                match self.bytes.get(k) {
                    Some(&q) if q == b'"' || q == b'\'' => match self.find(k + 1, if q == b'"' { "\"" } else { "'" }) {
                        Some(close) => {
                            value = Some(AttrValue { inner: span(k + 1, close), quote: Some(q as char) });
                            attr_end = close + 1;
                        }
                        None => {
                            self.error(k, len, format!("Unterminated value of attribute `{attr_name}`"));
                            value = Some(AttrValue { inner: span(k + 1, len), quote: Some(q as char) });
                            attr_end = len;
                        }
                    },
                    Some(_) => {
                        let mut e = k;
                        while e < len && !matches!(self.bytes[e], b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b'>') {
                            e += 1;
                        }
                        value = Some(AttrValue { inner: span(k, e), quote: None });
                        attr_end = e;
                    }
                    None => attr_end = k,
                }
            }
            i = attr_end;
            attrs.push(Attribute { name: attr_name, name_span, span: span(ws_start, attr_end), value });
        };
        let tag = StartTag {
            name: name.clone(),
            head: span(start, name_end),
            span: span(start, end),
            attrs,
            close: span(close_start.min(end), end),
            self_closing,
        };
        self.tokens.push(Token::StartTag(tag));
        self.pos = end;
        self.text_start = end;
        if is_raw_text(&name) {
            if !self_closing {
                self.raw_text(&name);
            } else if self.literal || !self.foreign.is_empty() {
                // The tree reports the other self-closing elements.
                self.error(start, end, format!("Write `<{name}></{name}>`: `/>` does not always close `<{name}>`"));
            }
        } else if !self_closing && matches!(name.as_str(), "svg" | "math") {
            if self.foreign.len() < crate::MAX_ELEMENT_DEPTH {
                self.foreign.push(name == "svg");
            } else {
                self.error(start, end, format!("`<{name}>` is nested more than {} levels deep", self.foreign.len()));
            }
        } else if name == "noscript" && end >= self.noscript_end {
            self.noscript(start);
        }
    }

    /// With scripting on, browsers read `<noscript>` as raw text up to the
    /// first `</noscript>`, wherever it is.
    fn noscript(&mut self, start: usize) {
        let mut i = self.pos;
        self.noscript_end = loop {
            match self.find(i, "</") {
                Some(found) if self.starts_with_ci(found + 2, "noscript") => break found,
                Some(found) => i = found + 2,
                None => break self.bytes.len(),
            }
        };
        // the content is raw text: a `<noscript>` in it needs no check
        if self.check_literal(self.pos, self.noscript_end, usize::MAX).0 {
            self.error(start, self.pos, "Close the markup opened inside `<noscript>` before its first `</noscript>`");
        }
    }

    /// Reads the content of a raw-text element up to its end tag.
    fn raw_text(&mut self, name: &str) {
        let len = self.bytes.len();
        let start = self.pos;
        if name == "plaintext" {
            self.tokens.push(Token::RawText(span(start, len)));
            self.pos = len;
            self.text_start = len;
            return;
        }
        let mut i = start;
        let end = loop {
            let Some(found) = self.find(i, "</") else { break None };
            let after = found + 2 + name.len();
            if self.starts_with_ci(found + 2, name)
                && self
                    .bytes
                    .get(after)
                    .is_none_or(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b'/' | b'>'))
            {
                break Some(found);
            }
            i = found + 2;
        };
        let end = end.unwrap_or(len);
        let content = &self.text[start..end];
        if !self.foreign.is_empty() && !is_text_in_foreign(content, matches!(name, "script" | "style")) {
            let message =
                format!("Inside `<svg>` and `<math>`, browsers read tags in `<{name}>`: write `&lt;` for `<`");
            self.error(start, end, message);
        }
        if name == "script"
            && let Some((_, after)) = content.split_once("<!--")
            && after.to_ascii_lowercase().contains("<script")
        {
            self.error(start, end, "`<!--` before `<script` in a script hides its `</script>` from browsers");
        }
        if end > start {
            self.tokens.push(Token::RawText(span(start, end)));
        }
        self.pos = end;
        self.text_start = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slice(text: &str, s: Span) -> &str {
        &text[s.start as usize..s.end as usize]
    }

    #[test]
    fn spans_cover_the_source() {
        let src = r#"<!DOCTYPE html><p class="a" sb-if='x > 1' hidden data-x=y>Hi {{ a < b }}</p><!-- c --><br/>"#;
        let (tokens, errors) = tokenize(src);
        assert!(errors.is_empty(), "{errors:?}");
        let Token::StartTag(p) = &tokens[1] else { panic!("{tokens:?}") };
        assert_eq!(p.name, "p");
        assert_eq!(slice(src, p.head), "<p");
        let names: Vec<&str> = p.attrs.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["class", "sb-if", "hidden", "data-x"]);
        assert_eq!(slice(src, p.attrs[1].value.expect("value").inner), "x > 1");
        assert_eq!(slice(src, p.attrs[0].span), r#" class="a""#);
        assert_eq!(slice(src, p.attrs[3].value.expect("value").inner), "y");
        assert!(matches!(&tokens[2], Token::Text(s) if slice(src, *s) == "Hi {{ a < b }}"));
        assert!(matches!(&tokens[5], Token::StartTag(t) if t.self_closing));
    }

    #[test]
    fn raw_text_runs_to_its_end_tag() {
        let src = "<script>if (a<b) { x = '</div>'; }</SCRIPT >x";
        let (tokens, _) = tokenize(src);
        assert!(matches!(&tokens[1], Token::RawText(s) if slice(src, *s) == "if (a<b) { x = '</div>'; }"));
        assert!(matches!(&tokens[2], Token::EndTag(t) if t.name == "script"));
    }

    #[test]
    fn unterminated_constructs_are_errors() {
        for src in ["<p class=\"a", "<!-- x", "<div", "</div"] {
            let (_, errors) = tokenize(src);
            assert!(!errors.is_empty(), "{src}");
        }
    }
}
