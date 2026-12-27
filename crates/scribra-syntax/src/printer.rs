//! Printing of syntax nodes.
//!
//! Two printers exist:
//!
//! * [`source_text`] returns the exact source of a node from its span. Because
//!   every node keeps its span and the page keeps its source, round-tripping
//!   a template is lossless by construction.
//! * [`expr_to_string`] produces the canonical, trivia-free form the
//!   reference engine uses when a node appears inside a diagnostic message
//!   (`Invalid target function `x.y` ...`). Tokens are written without
//!   spaces, except around `-` (where `a-b` would be an identifier) and
//!   between the arguments of an implicit call.

use crate::ast::*;
use crate::numfmt;
use crate::span::{SourceFile, Span};

/// Returns the exact source text covered by `span`.
pub fn source_text(source: &SourceFile, span: Span) -> &str {
    source.slice(span)
}

/// Formats an expression the way the reference engine prints nodes in
/// diagnostics.
pub fn expr_to_string(expr: &Expr) -> String {
    let mut printer = Printer::default();
    printer.expr(expr);
    printer.out
}

/// Formats a literal value as source.
pub fn literal_to_string(literal: &Literal) -> String {
    let mut printer = Printer::default();
    printer.literal(literal);
    printer.out
}

/// The syntax type name of an expression (`binary expression`, `variable`,
/// ...), as used in diagnostics.
pub fn expr_type_name(expr: &Expr) -> &'static str {
    match &expr.kind {
        ExprKind::Literal(_) => "literal",
        ExprKind::Variable(_) => "variable",
        ExprKind::This => "this expression",
        ExprKind::Member(_) => "member expression",
        ExprKind::IsEmpty(_) => "empty expression",
        ExprKind::Index(_) => "indexer expression",
        ExprKind::Call(_) => "function call expression",
        ExprKind::NamedArg(_) => "ScriptNamedArgument",
        ExprKind::Pipe(_) => "pipe expression",
        ExprKind::Binary(_) => "binary expression",
        ExprKind::Unary(_) => "unary expression",
        ExprKind::IncDec(_) => "increment/decrement expression",
        ExprKind::Assign(_) => "assign expression",
        ExprKind::Conditional(_) => "conditional expression",
        ExprKind::Nested(_) => "nested expression",
        ExprKind::Array(_) => "array initializer",
        ExprKind::Object(_) => "object initializer expression",
        ExprKind::InterpolatedString(_) => "interpolated expression",
        ExprKind::Interpolation(_) => "interpolated string expression",
        ExprKind::Function(_) => "ScriptAnonymousFunction",
        ExprKind::Error => "unknown",
        ExprKind::Escape(_) => "html escape expression",
    }
}

#[derive(Default)]
struct Printer {
    out: String,
    expect_space: bool,
    /// The character that would form another token with the last one
    /// written: `+` or `-` after a sign.
    expect_space_before: Option<char>,
}

impl Printer {
    fn write(&mut self, text: &str) {
        let joins = self.expect_space_before.take().is_some_and(|c| text.starts_with(c));
        if (self.expect_space || joins) && !self.out.ends_with(char::is_whitespace) && !self.out.is_empty() {
            self.out.push(' ');
        }
        self.expect_space = false;
        self.out.push_str(text);
    }

    fn previous_has_space(&self) -> bool {
        self.out.ends_with(char::is_whitespace)
    }

    fn list(&mut self, items: &[Expr]) {
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                self.write(",");
            }
            self.expr(item);
        }
    }

    fn expr(&mut self, expr: &Expr) {
        crate::stack::grow(|| self.expr_inner(expr));
    }

    fn expr_inner(&mut self, expr: &Expr) {
        match &expr.kind {
            // Not Scriban syntax: printed as the equivalent filter for
            // debugging (ADR 0019).
            ExprKind::Escape(escape) => {
                self.expr(&escape.value);
                self.write(match escape.context {
                    EscapeContext::Raw => " | html.raw",
                    EscapeContext::Url(_) | EscapeContext::OptionalAttribute { url: Some(_), .. } => " | html.url",
                    _ => " | html.escape",
                });
            }
            ExprKind::Literal(literal) => self.literal(literal),
            ExprKind::Variable(variable) => self.write(&variable.display_name()),
            ExprKind::This => self.write("this"),
            ExprKind::Member(member) => {
                self.expr(&member.target);
                self.write(if member.optional { "?." } else { "." });
                self.write(&member.member.display_name());
            }
            ExprKind::IsEmpty(empty) => {
                self.expr(&empty.target);
                self.write(".");
                self.write(&empty.member.display_name());
                self.write("?");
            }
            ExprKind::Index(index) => {
                self.expr(&index.target);
                let is_arguments = matches!(&index.target.kind, ExprKind::Variable(v) if v.is_arguments())
                    && matches!(index.index.kind, ExprKind::Literal(Literal::Int(i)) if i >= 0);
                if is_arguments {
                    self.expr(&index.index);
                } else {
                    self.write("[");
                    self.expr(&index.index);
                    self.write("]");
                }
            }
            ExprKind::Call(call) => {
                self.expr(&call.target);
                if call.explicit {
                    self.write("(");
                    self.list(&call.args);
                    self.write(")");
                } else {
                    for arg in &call.args {
                        self.expect_space = true;
                        self.expr(arg);
                    }
                }
            }
            ExprKind::NamedArg(arg) => {
                self.write(&arg.name.display_name());
                if let Some(value) = &arg.value {
                    self.write(":");
                    self.expr(value);
                }
            }
            ExprKind::Pipe(pipe) => {
                self.expr(&pipe.from);
                self.write(if pipe.greater { "|>" } else { "|" });
                self.expr(&pipe.to);
            }
            ExprKind::Binary(binary) => {
                self.expr(&binary.left);
                let subtract = binary.op == BinaryOp::Subtract;
                if subtract && !self.previous_has_space() {
                    self.expect_space = true;
                }
                self.write(binary.op.as_str());
                if subtract {
                    self.expect_space = true;
                } else if binary.op == BinaryOp::Add {
                    // `x++y` is an increment
                    self.expect_space_before = Some('+');
                }
                self.expr(&binary.right);
            }
            ExprKind::Unary(unary) => {
                self.write(unary.op.as_str());
                self.expect_space_before = match unary.op {
                    UnaryOp::Negate => Some('-'),
                    UnaryOp::Plus => Some('+'),
                    _ => None,
                };
                self.expr(&unary.operand);
            }
            ExprKind::IncDec(incdec) => {
                let op = if incdec.increment { "++" } else { "--" };
                if incdec.post {
                    self.expr(&incdec.target);
                    self.write(op);
                } else {
                    self.write(op);
                    self.expr(&incdec.target);
                }
            }
            ExprKind::Assign(assign) => {
                self.expr(&assign.target);
                self.write(assign.op.as_str());
                self.expr(&assign.value);
            }
            ExprKind::Conditional(conditional) => {
                self.expr(&conditional.condition);
                self.write("?");
                // `x?!y` is the `?!` operator
                self.expect_space = true;
                self.expr(&conditional.then_value);
                self.write(":");
                self.expr(&conditional.else_value);
            }
            ExprKind::Nested(inner) => {
                self.write("(");
                self.expr(inner);
                self.write(")");
            }
            ExprKind::Array(items) => {
                self.write("[");
                self.list(items);
                self.write("]");
            }
            ExprKind::Object(members) => {
                self.write("{");
                for (i, member) in members.iter().enumerate() {
                    if i > 0 {
                        self.write(",");
                    }
                    match member.quoted {
                        Some(quote) => self.write(&quote_string(&member.key, quote, false, true, true)),
                        None => self.write(&member.key),
                    }
                    self.write(":");
                    self.expr(&member.value);
                }
                self.write("}");
            }
            ExprKind::InterpolatedString(parts) => {
                let last = parts.len().saturating_sub(1);
                for (i, part) in parts.iter().enumerate() {
                    match &part.kind {
                        ExprKind::Literal(Literal::String(value, quote)) => {
                            let text = quote_string(value, *quote, true, i == 0, i == last);
                            if i == 0 {
                                self.write("$");
                                self.out.push_str(&text);
                            } else {
                                self.write(&text);
                            }
                        }
                        _ => self.expr(part),
                    }
                }
            }
            ExprKind::Interpolation(inner) => {
                self.write("{");
                self.expr(inner);
                self.write("}");
            }
            ExprKind::Function(decl) => {
                let text = decl.source.slice(decl.span).to_string();
                self.write(&text);
            }
            ExprKind::Error => {}
        }
    }

    fn literal(&mut self, literal: &Literal) {
        match literal {
            Literal::Null => self.write("null"),
            Literal::Bool(value) => self.write(if *value { "true" } else { "false" }),
            Literal::Int(value) => self.write(&value.to_string()),
            Literal::BigInt(value) => self.write(&value.to_string()),
            Literal::Float(value) => self.write(&numfmt::append_decimal_point(numfmt::format_f64(*value))),
            Literal::Float32(value) => {
                self.write(&numfmt::append_decimal_point(numfmt::format_f32(*value)));
                self.write("f");
            }
            Literal::Decimal(value) => {
                self.write(&numfmt::append_decimal_point(value.to_string()));
                self.write("m");
            }
            Literal::String(value, quote) => self.write(&quote_string(value, *quote, false, true, true)),
        }
    }
}

/// Quotes and escapes a string literal like the reference printer.
pub fn quote_string(input: &str, quote: QuoteKind, interpolated: bool, open: bool, close: bool) -> String {
    let quote_char = match quote {
        QuoteKind::Double => '"',
        QuoteKind::Single => '\'',
        QuoteKind::Verbatim => '`',
    };
    let mut out = String::with_capacity(input.len() + 2);
    if open {
        out.push(quote_char);
    }
    if quote == QuoteKind::Verbatim {
        out.push_str(&input.replace('`', "``"));
    } else {
        for c in input.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '\0' => out.push_str("\\0"),
                '\x07' => out.push_str("\\a"),
                '\x08' => out.push_str("\\b"),
                '\x0c' => out.push_str("\\f"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\x0b' => out.push_str("\\v"),
                '{' if interpolated => out.push_str("\\{"),
                c if c == quote_char => {
                    out.push('\\');
                    out.push(c);
                }
                c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
    }
    if close {
        out.push(quote_char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::ScriptMode;
    use crate::parser::{ParserOptions, parse};

    fn print(script: &str) -> String {
        let source = SourceFile::new("t", script);
        let result = parse(&source, ParserOptions { mode: ScriptMode::ScriptOnly, ..ParserOptions::default() });
        assert!(!result.has_errors(), "{}", result.diagnostics);
        match &result.page.body.stmts[0].kind {
            StmtKind::Expr(expr) => expr_to_string(expr),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn canonical_forms() {
        assert_eq!(print("a + b"), "a+b");
        assert_eq!(print("a - b"), "a - b");
        assert_eq!(print("f a b"), "f a b");
        assert_eq!(print("f(a, b)"), "f(a,b)");
        assert_eq!(print("x.y[0]"), "x.y[0]");
        assert_eq!(print("\"a\\nb\""), "\"a\\nb\"");
        assert_eq!(print("1.0"), "1.0");
        assert_eq!(print("[1, 2]"), "[1,2]");
        assert_eq!(print("$0"), "$0");
    }
}
