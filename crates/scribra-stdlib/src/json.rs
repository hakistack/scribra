//! JSON reading and writing for `object.from_json` / `object.to_json`,
//! following System.Text.Json: numbers are read as decimals, strings are
//! written with the default JavaScript encoder (HTML-sensitive and non-ASCII
//! characters escaped as `\uXXXX`).

use std::fmt::Write as _;

use rust_decimal::Decimal;
use scribra_runtime::{Context, Object, Result, Span, Value};

/// System.Text.Json's default maximum depth.
const MAX_DEPTH: usize = 64;

pub(crate) struct Reader<'a> {
    text: &'a [u8],
    pos: usize,
}

fn position(text: &[u8], pos: usize) -> (usize, usize) {
    let before = &text[..pos.min(text.len())];
    let line = before.iter().filter(|&&b| b == b'\n').count();
    let column = before.iter().rev().take_while(|&&b| b != b'\n').count();
    (line, column)
}

impl<'a> Reader<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Self { text: text.as_bytes(), pos: 0 }
    }

    fn error(&self, what: String) -> String {
        let (line, column) = position(self.text, self.pos);
        format!("{what} LineNumber: {line} | BytePositionInLine: {column}.")
    }

    fn skip_ws(&mut self) {
        while self.pos < self.text.len() && matches!(self.text[self.pos], b' ' | b'\t' | b'\n' | b'\r') {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.get(self.pos).copied()
    }

    /// Parses a complete document.
    pub(crate) fn document(&mut self, ctx: &mut Context<'_>, span: Span) -> std::result::Result<Result<Value>, String> {
        self.skip_ws();
        if self.peek().is_none() {
            return Err(self.error("The input does not contain any JSON tokens. Expected the input to start with a valid JSON token, when isFinalBlock is true.".into()));
        }
        let value = self.value(ctx, span, 0)?;
        let value = match value {
            Ok(v) => v,
            Err(e) => return Ok(Err(e)),
        };
        self.skip_ws();
        if let Some(c) = self.peek() {
            return Err(
                self.error(format!("'{}' is invalid after a single JSON value. Expected end of data.", c as char))
            );
        }
        Ok(Ok(value))
    }

    fn value(&mut self, ctx: &mut Context<'_>, span: Span, depth: usize) -> std::result::Result<Result<Value>, String> {
        self.skip_ws();
        let Some(c) = self.peek() else {
            return Err(self.error("Expected a value but reached the end of the data.".into()));
        };
        match c {
            b'{' | b'[' if depth >= MAX_DEPTH => Err(self.error(format!(
                "The maximum configured depth of {MAX_DEPTH} has been exceeded. Cannot read next JSON {}.",
                if c == b'{' { "object" } else { "array" }
            ))),
            b'{' => {
                self.pos += 1;
                let object = ctx.new_object();
                ctx.enter_loop_scope();
                let result = self.object_body(ctx, span, depth, &object);
                ctx.exit_loop_scope();
                result.map(|r| r.map(|()| Value::Object(object)))
            }
            b'[' => {
                self.pos += 1;
                let mut items = Vec::new();
                ctx.enter_loop_scope();
                let result = self.array_body(ctx, span, depth, &mut items);
                ctx.exit_loop_scope();
                match result {
                    Ok(Ok(())) => Ok(Ok(Value::Array(ctx.new_array(items)))),
                    Ok(Err(e)) => Ok(Err(e)),
                    Err(e) => Err(e),
                }
            }
            b'"' => self.string().map(|s| Ok(Value::from(s))),
            b't' => self.literal("true", Value::Bool(true)),
            b'f' => self.literal("false", Value::Bool(false)),
            b'n' => self.literal("null", Value::Null),
            b'-' | b'0'..=b'9' => self.number().map(Ok),
            other => Err(self.error(format!("'{}' is an invalid start of a value.", other as char))),
        }
    }

    fn object_body(
        &mut self,
        ctx: &mut Context<'_>,
        span: Span,
        depth: usize,
        object: &Object,
    ) -> std::result::Result<Result<()>, String> {
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Ok(()));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                let c = self.peek().map_or(' ', |c| c as char);
                return Err(self.error(format!("'{c}' is an invalid start of a property name. Expected a '\"'.")));
            }
            let key = self.string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                let c = self.peek().map_or(' ', |c| c as char);
                return Err(self.error(format!("'{c}' is invalid after a property name. Expected a ':'.")));
            }
            self.pos += 1;
            if let Err(e) = ctx.step_loop_internal(span, 1) {
                return Ok(Err(e));
            }
            match self.value(ctx, span, depth + 1)? {
                Ok(v) => object.insert(key, v),
                Err(e) => return Ok(Err(e)),
            }
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Ok(()));
                }
                Some(c) => {
                    return Err(self.error(format!(
                        "'{}' is invalid after a value. Expected either ',', '}}', or ']'.",
                        c as char
                    )));
                }
                None => return Err(self.error("Expected depth to be zero at the end of the JSON payload. There is an open JSON object or array that should be closed.".into())),
            }
        }
    }

    fn array_body(
        &mut self,
        ctx: &mut Context<'_>,
        span: Span,
        depth: usize,
        items: &mut Vec<Value>,
    ) -> std::result::Result<Result<()>, String> {
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Ok(()));
        }
        loop {
            if let Err(e) = ctx.step_loop_internal(span, 1) {
                return Ok(Err(e));
            }
            match self.value(ctx, span, depth + 1)? {
                Ok(v) => items.push(v),
                Err(e) => return Ok(Err(e)),
            }
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Ok(()));
                }
                Some(c) => {
                    return Err(self.error(format!(
                        "'{}' is invalid after a value. Expected either ',', '}}', or ']'.",
                        c as char
                    )));
                }
                None => return Err(self.error("Expected depth to be zero at the end of the JSON payload. There is an open JSON object or array that should be closed.".into())),
            }
        }
    }

    fn literal(&mut self, word: &str, value: Value) -> std::result::Result<Result<Value>, String> {
        if self.text[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(Ok(value))
        } else {
            Err(self.error(format!(
                "'{}' is an invalid JSON literal. Expected the literal '{word}'.",
                self.text[self.pos] as char
            )))
        }
    }

    fn number(&mut self) -> std::result::Result<Value, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let digits_start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.pos == digits_start {
            return Err(self.error("'-' is an invalid end of a number. Expected a digit ('0'-'9').".into()));
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            let frac_start = self.pos;
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1;
            }
            if self.pos == frac_start {
                return Err(self.error("Expected a digit ('0'-'9').".into()));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        let text = std::str::from_utf8(&self.text[start..self.pos]).unwrap_or("0");
        let parsed = Decimal::from_str_exact(text).or_else(|_| Decimal::from_scientific(text));
        parsed.map(Value::Decimal).map_err(|_| {
            "Either the JSON value is not in a supported format, or is out of bounds for a Decimal.".to_string()
        })
    }

    fn string(&mut self) -> std::result::Result<String, String> {
        self.pos += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                return Err(self.error("Expected end of string, but instead reached end of data.".into()));
            };
            match c {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let Some(e) = self.peek() else {
                        return Err(self.error("Expected end of string, but instead reached end of data.".into()));
                    };
                    self.pos += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let mut code = self.hex4()?;
                            if (0xD800..0xDC00).contains(&code) && self.text[self.pos..].starts_with(b"\\u") {
                                self.pos += 2;
                                let low = self.hex4()?;
                                code = 0x10000 + ((code - 0xD800) << 10) + (low.wrapping_sub(0xDC00) & 0x3FF);
                            }
                            out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                        }
                        other => {
                            return Err(self.error(format!(
                                "'{}' is an invalid escapable character within a JSON string. The string should be correctly escaped.",
                                other as char
                            )));
                        }
                    }
                }
                c if c < 0x20 => {
                    return Err(self.error(format!(
                        "'0x{c:02X}' is invalid within a JSON string. The string should be correctly escaped."
                    )));
                }
                _ => {
                    // copy the run up to the next quote, escape or control
                    // character at once: those are ASCII, so the run ends on
                    // a character boundary of the (UTF-8) source
                    let run = self.text[self.pos..]
                        .iter()
                        .position(|&b| b == b'"' || b == b'\\' || b < 0x20)
                        .map_or(self.text.len(), |n| self.pos + n);
                    out.push_str(std::str::from_utf8(&self.text[self.pos..run]).unwrap_or("\u{fffd}"));
                    self.pos = run;
                }
            }
        }
    }

    fn hex4(&mut self) -> std::result::Result<u32, String> {
        // four hex digits exactly (`from_str_radix` alone would accept a sign)
        let digits = self
            .text
            .get(self.pos..self.pos + 4)
            .filter(|d| d.iter().all(u8::is_ascii_hexdigit))
            .and_then(|d| std::str::from_utf8(d).ok());
        match digits.and_then(|d| u32::from_str_radix(d, 16).ok()) {
            Some(v) => {
                self.pos += 4;
                Ok(v)
            }
            None => Err(self.error("Expected a hex digit.".into())),
        }
    }
}

/// Writes a JSON string with System.Text.Json's default encoder.
pub(crate) fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\\' => out.push_str("\\\\"),
            '"' | '<' | '>' | '&' | '\'' | '+' | '`' => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    let _ = write!(out, "\\u{:04X}", unit);
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
