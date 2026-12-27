//! The `object` builtins.

use std::fmt::Write as _;

use scribra_runtime::{
    Args, Context, DateEnum, ErrorKind, Object, ParamKind, Result, RuntimeError, Span, TimeSpan, Value,
};
use scribra_syntax::numfmt::{write_f32, write_f64};
use scribra_syntax::{ParserOptions, ScriptMode, SourceFile};

use crate::culture;
use crate::json::{Reader, write_string};
use crate::math::{format_number_value, verify_format_precision};
use crate::numfmt::Num;
use crate::util::{Ns, array, enumerate, fail, opt, opt_str, req, str_or_empty, utf16_len, verify_len};

use ParamKind::{Any, OptionalString as Str};

fn parse(ctx: &Context<'_>, text: &str, mode: ScriptMode) -> std::result::Result<scribra_syntax::ast::Page, String> {
    let options =
        ParserOptions { mode, lang: ctx.environment().include_parser_options.lang, ..ParserOptions::default() };
    let source = SourceFile::new("<input>", text);
    let parsed = scribra_syntax::parse(&source, options);
    if parsed.has_errors() {
        return Err(parsed.diagnostics.to_string());
    }
    Ok(parsed.page)
}

/// Wraps an error raised while evaluating `object.eval` input like the
/// reference engine (an `ArgumentException` on `value`). Limits, timeouts
/// and cancellation stay what they are, so hosts can tell them apart.
fn eval_error(args: &Args, error: RuntimeError) -> RuntimeError {
    if matches!(error.kind(), ErrorKind::ResourceLimit | ErrorKind::Timeout | ErrorKind::Cancelled) {
        return error;
    }
    fail(args, format!("{} (Parameter 'value')", error.to_reference_string()))
}

fn eval(ctx: &mut Context<'_>, args: &Args, template: bool) -> Result<Value> {
    let value = args.get(0).clone();
    match &value {
        Value::String(text) => {
            let span = args.span();
            ctx.enter_recursive(span, &|| "object.eval".to_string())?;
            let result = (|| {
                let mode = if template { ScriptMode::Template } else { ScriptMode::ScriptOnly };
                let page = match parse(ctx, text, mode) {
                    Ok(p) => p,
                    Err(messages) => {
                        let inner = RuntimeError::new(span, messages).in_source(ctx.current_source());
                        return Err(eval_error(args, inner));
                    }
                };
                let source = ctx.current_source().clone();
                let outcome = if template {
                    ctx.push_capture();
                    let r = ctx.evaluate_page(&page);
                    let text = ctx.pop_capture();
                    r.map(|_| Value::from(text))
                } else if page.body.stmts.len() == 1 {
                    let previous = ctx.enable_output;
                    ctx.enable_output = false;
                    let r = ctx.evaluate_page(&page);
                    ctx.enable_output = previous;
                    r
                } else {
                    ctx.evaluate_page(&page)
                };
                ctx.set_current_source(source);
                outcome.map_err(|e| eval_error(args, e))
            })();
            ctx.exit_recursive();
            result
        }
        Value::Function(f) => {
            let f = f.clone();
            ctx.call_function(&f, Vec::new(), args.span())
        }
        _ => Ok(value),
    }
}

/// .NET `TimeSpan.ToString(format)`.
fn format_timespan(t: TimeSpan, format: &str) -> std::result::Result<String, String> {
    let ticks = t.ticks;
    let negative = ticks < 0;
    let abs = ticks.unsigned_abs();
    let days = abs / 864_000_000_000;
    let hours = (abs / 36_000_000_000) % 24;
    let minutes = (abs / 600_000_000) % 60;
    let seconds = (abs / 10_000_000) % 60;
    let fraction = abs % 10_000_000;
    let sign = if negative { "-" } else { "" };
    match format {
        "" | "c" | "t" | "T" => Ok(t.to_string()),
        "g" => {
            let mut out = sign.to_string();
            if days > 0 {
                let _ = write!(out, "{days}:");
            }
            let _ = write!(out, "{hours}:{minutes:02}:{seconds:02}");
            if fraction > 0 {
                let f = format!("{fraction:07}");
                let _ = write!(out, ".{}", f.trim_end_matches('0'));
            }
            Ok(out)
        }
        "G" => Ok(format!("{sign}{days}:{hours:02}:{minutes:02}:{seconds:02}.{fraction:07}")),
        custom => {
            let chars: Vec<char> = custom.chars().collect();
            let mut out = String::new();
            let mut runs = crate::util::Runs::default();
            let mut i = 0;
            while i < chars.len() {
                let c = chars[i];
                let n = runs.len_at(&chars, i);
                match c {
                    'd' => {
                        let _ = write!(out, "{:0width$}", days, width = n);
                        i += n;
                    }
                    'h' => {
                        let _ = write!(out, "{:0width$}", hours, width = n.min(2));
                        i += n;
                    }
                    'm' => {
                        let _ = write!(out, "{:0width$}", minutes, width = n.min(2));
                        i += n;
                    }
                    's' => {
                        let _ = write!(out, "{:0width$}", seconds, width = n.min(2));
                        i += n;
                    }
                    'f' | 'F' => {
                        if n > 7 {
                            return Err("Input string was not in a correct format.".into());
                        }
                        let digits = format!("{fraction:07}");
                        let part = &digits[..n];
                        out.push_str(if c == 'F' { part.trim_end_matches('0') } else { part });
                        i += n;
                    }
                    '\\' => {
                        if let Some(next) = chars.get(i + 1) {
                            out.push(*next);
                        }
                        i += 2;
                    }
                    '\'' | '"' => {
                        i += 1;
                        while i < chars.len() && chars[i] != c {
                            out.push(chars[i]);
                            i += 1;
                        }
                        i += 1;
                    }
                    '%' => i += 1,
                    _ => return Err("Input string was not in a correct format.".into()),
                }
            }
            Ok(out)
        }
    }
}

fn json_number(out: &mut String, value: &Value) {
    match value {
        Value::Int(i) => {
            let _ = write!(out, "{i}");
        }
        Value::Long(i) => {
            let _ = write!(out, "{i}");
        }
        // System.Text.Json has no converter for `BigInteger`: it writes the
        // public properties
        Value::BigInt(b) => {
            use num_bigint::Sign;
            let sign = match b.sign() {
                Sign::Minus => -1,
                Sign::NoSign => 0,
                Sign::Plus => 1,
            };
            let power_of_two = sign == 1 && b.magnitude().count_ones() == 1;
            let _ = write!(
                out,
                r#"{{"IsPowerOfTwo":{power_of_two},"IsZero":{},"IsOne":{},"IsEven":{},"Sign":{sign}}}"#,
                sign == 0,
                **b == 1.into(),
                !b.bit(0),
            );
        }
        Value::DateEnum(e) => {
            let _ = write!(out, "{}", e.number());
        }
        Value::Double(d) => {
            let mut buf = [0u8; 32];
            out.push_str(write_f64(*d, &mut buf));
        }
        Value::Float(f) => {
            let mut buf = [0u8; 32];
            out.push_str(write_f32(*f, &mut buf));
        }
        Value::Decimal(d) => {
            let _ = write!(out, "{d}");
        }
        _ => {}
    }
}

/// .NET `Enum.ToString(format)`.
fn format_enum(value: DateEnum, format: &str) -> std::result::Result<String, String> {
    match format {
        "" | "G" | "g" | "F" | "f" => Ok(value.name().to_string()),
        "D" | "d" => Ok(value.number().to_string()),
        "X" | "x" => Ok(format!("{:08X}", value.number())),
        _ => Err("Format string can be only \"G\", \"g\", \"X\", \"x\", \"F\", \"f\", \"D\" or \"d\".".to_string()),
    }
}

struct JsonWriter<'a, 'c, 'o> {
    ctx: &'c mut Context<'o>,
    args: &'a Args,
    out: String,
    path: Vec<usize>,
    /// UTF-16 length of `out[..counted]`: `check` measures only what was
    /// written since the last check, so checking stays linear overall.
    units: usize,
    counted: usize,
}

impl JsonWriter<'_, '_, '_> {
    fn check(&mut self) -> Result<()> {
        self.units += utf16_len(&self.out[self.counted..]);
        self.counted = self.out.len();
        verify_len(self.ctx, self.args, self.units as u64)
    }

    fn too_deep(&self) -> RuntimeError {
        fail(self.args, "Structure is too deeply nested or contains reference loops.")
    }

    fn value(&mut self, value: &Value, depth: usize) -> Result<()> {
        let span = self.args.span();
        self.ctx.check_abort(span)?;
        let depth = depth + 1;
        let limit = self.ctx.limits.object_recursion_limit;
        if limit != 0 && depth > limit as usize {
            return Err(self.too_deep());
        }
        match value {
            Value::Null | Value::Empty => self.out.push_str("null"),
            Value::Bool(b) => self.out.push_str(if *b { "true" } else { "false" }),
            Value::Int(_) | Value::Long(_) | Value::BigInt(_) | Value::Decimal(_) | Value::DateEnum(_) => {
                json_number(&mut self.out, value)
            }
            Value::Char(c) => write_string(&mut self.out, c.encode_utf8(&mut [0; 4])),
            Value::Double(_) | Value::Float(_) => {
                let f = match value {
                    Value::Double(d) => *d,
                    Value::Float(f) => f64::from(*f),
                    _ => 0.0,
                };
                if !f.is_finite() {
                    return Err(fail(
                        self.args,
                        ".NET number values such as positive and negative infinity cannot be written as valid JSON. To make it work when using 'JsonSerializer', consider specifying 'JsonNumberHandling.AllowNamedFloatingPointLiterals' (see https://docs.microsoft.com/dotnet/api/system.text.json.serialization.jsonnumberhandling).",
                    ));
                }
                json_number(&mut self.out, value);
            }
            Value::String(s) => {
                verify_len(self.ctx, self.args, utf16_len(s) as u64)?;
                write_string(&mut self.out, s);
            }
            Value::DateTime(d) => {
                // System.Text.Json writes local dates with their offset (UTC
                // here, ADR 0013); the default date has no kind.
                let mut text = d.to_iso_string();
                if *d != scribra_runtime::DateTime::min_value() {
                    text.push_str("+00:00");
                }
                // Dates are written verbatim (no escaping of `+`).
                self.out.push('"');
                self.out.push_str(&text);
                self.out.push('"');
            }
            Value::TimeSpan(t) => write_string(&mut self.out, &t.to_string()),
            Value::Array(a) => {
                let id = a.id();
                if self.path.contains(&id) {
                    return Err(self.too_deep());
                }
                self.path.push(id);
                self.out.push('[');
                if let Some(slice) = a.sealed_items() {
                    for (i, item) in slice.iter().enumerate() {
                        self.ctx.step_loop_internal(span, 1)?;
                        if i > 0 {
                            self.out.push(',');
                        }
                        self.value(item, depth)?;
                        self.check()?;
                    }
                } else {
                    for (i, item) in a.to_vec().iter().enumerate() {
                        self.ctx.step_loop_internal(span, 1)?;
                        if i > 0 {
                            self.out.push(',');
                        }
                        self.value(item, depth)?;
                        self.check()?;
                    }
                }
                self.out.push(']');
                self.path.pop();
            }
            Value::Range(r) => {
                self.out.push('[');
                for (i, item) in r.iter().enumerate() {
                    self.ctx.step_loop_internal(span, 1)?;
                    if i > 0 {
                        self.out.push(',');
                    }
                    self.value(&item, depth)?;
                    self.check()?;
                }
                self.out.push(']');
            }
            Value::Object(o) => {
                let id = o.id();
                if self.path.contains(&id) {
                    return Err(self.too_deep());
                }
                self.path.push(id);
                self.out.push('{');
                let mut i = 0usize;
                if let Some(res) = o.for_each_sealed(|k, v| {
                    self.ctx.step_loop_internal(span, 1)?;
                    verify_len(self.ctx, self.args, utf16_len(k) as u64)?;
                    if i > 0 {
                        self.out.push(',');
                    }
                    i += 1;
                    write_string(&mut self.out, k);
                    self.out.push(':');
                    self.value(v, depth)?;
                    self.check()
                }) {
                    res?;
                } else {
                    for (idx, (k, v)) in o.entries().iter().enumerate() {
                        self.ctx.step_loop_internal(span, 1)?;
                        verify_len(self.ctx, self.args, utf16_len(k) as u64)?;
                        if idx > 0 {
                            self.out.push(',');
                        }
                        write_string(&mut self.out, k);
                        self.out.push(':');
                        self.value(v, depth)?;
                        self.check()?;
                    }
                }
                self.out.push('}');
                self.path.pop();
            }
            Value::Function(_) => self.out.push_str("{}"),
        }
        self.check()
    }
}

pub(crate) fn namespace() -> Object {
    let ns = Ns::new("object");
    ns.add("default", &[req("value", Any), req("default", Any)], |_, args| {
        let value = args.get(0);
        Ok(match value {
            Value::Null => args.get(1).clone(),
            Value::String(s) if s.is_empty() => args.get(1).clone(),
            other => other.clone(),
        })
    });
    ns.add("eval", &[req("value", Any)], |ctx, args| eval(ctx, args, false));
    ns.add("eval_template", &[req("value", Any)], |ctx, args| eval(ctx, args, true));
    ns.add("format", &[req("value", Any), req("format", Str), opt("culture", Str, Value::Null)], |ctx, args| {
        let value = args.get(0).clone();
        if value.is_null() {
            return Ok(Value::from(""));
        }
        let format = str_or_empty(args.get(1)).to_string();
        let culture_name = opt_str(args.get(2)).map(str::to_string);
        verify_format_precision(ctx, args, &format)?;
        if let Some(num) = Num::from_value(&value) {
            return format_number_value(args, &num, &format, culture_name.as_deref());
        }
        match &value {
            // `char` ignores the format
            Value::Char(c) => return Ok(Value::from(c.to_string())),
            Value::DateEnum(e) => return format_enum(*e, &format).map(Value::from).map_err(|m| fail(args, m)),
            _ => {}
        }
        if !matches!(&value, Value::DateTime(_) | Value::TimeSpan(_))
            && !value.as_object().is_some_and(|o| !o.is_pair())
        {
            let shown = crate::util::display(ctx, &value)?;
            return Err(RuntimeError::new(args.span(), format!("Unexpected `{shown}`. Must be a formattable object")));
        }
        let culture = match &culture_name {
            Some(name) => culture::find(name).map_err(|m| fail(args, m))?,
            None => &culture::INVARIANT,
        };
        match &value {
            Value::DateTime(d) => {
                crate::datefmt::format(*d, &format, culture).map(Value::from).map_err(|m| fail(args, m))
            }
            Value::TimeSpan(t) => format_timespan(*t, &format).map(Value::from).map_err(|m| fail(args, m)),
            // `ScriptObject` is `IFormattable`: it formats like output, with
            // its numbers and dates in the culture.
            other if culture_name.is_some() => {
                let formatter = move |ctx: &mut Context<'_>, item: &Value| match item {
                    Value::DateTime(d) => crate::date::format_in_culture(ctx, *d, culture).map(Some),
                    _ => match Num::from_value(item) {
                        Some(num) => crate::numfmt::format(&num, "", culture)
                            .map(Some)
                            .map_err(|m| RuntimeError::new(Span::default(), m)),
                        None => Ok(None),
                    },
                };
                ctx.to_string_with(other, std::sync::Arc::new(formatter)).map(Value::from)
            }
            other => Ok(Value::from(ctx.to_string_or_empty(other)?)),
        }
    });
    ns.add("has_key", &[req("value", ParamKind::Dictionary), req("key", Str)], |_, args| {
        Ok(Value::Bool(match (args.get(0), opt_str(args.get(1))) {
            (Value::Object(o), Some(k)) => o.contains_key(k),
            _ => false,
        }))
    });
    ns.add("has_value", &[req("value", ParamKind::Dictionary), req("key", Str)], |_, args| {
        Ok(Value::Bool(match (args.get(0), opt_str(args.get(1))) {
            (Value::Object(o), Some(k)) => o.get(k).is_some_and(|v| !v.is_null()),
            _ => false,
        }))
    });
    ns.add("keys", &[req("value", Any)], |ctx, args| {
        let keys: Vec<Value> = match args.get(0) {
            Value::Object(o) => o.keys().into_iter().map(Value::String).collect(),
            other => scribra_runtime::builtin_member_names(other).iter().map(|k| Value::from(*k)).collect(),
        };
        ctx.enter_loop_scope();
        let stepped = ctx.step_loop_internal(args.span(), keys.len() as u64);
        ctx.exit_loop_scope();
        stepped?;
        Ok(array(ctx, keys))
    });
    ns.add("size", &[req("value", Any)], |ctx, args| {
        Ok(Value::from(match args.get(0).clone() {
            Value::Null => 0,
            Value::String(s) => utf16_len(&s) as i64,
            Value::Array(a) => a.len() as i64,
            Value::Object(o) if !o.is_pair() => o.len() as i64,
            v @ Value::Range(_) => enumerate(ctx, args.span(), &v)?.len() as i64,
            _ => 0,
        }))
    });
    ns.add("typeof", &[req("value", Any)], |_, args| {
        Ok(match args.get(0) {
            Value::Null => Value::Null,
            Value::String(_) => Value::from("string"),
            Value::Bool(_) => Value::from("boolean"),
            // a `char` is a .NET primitive
            v if v.is_number() || matches!(v, Value::Char(_)) => Value::from("number"),
            Value::Range(_) => Value::from("iterator"),
            Value::Array(a) => Value::from(if a.is_iterator() { "iterator" } else { "array" }),
            _ => Value::from("object"),
        })
    });
    ns.add("kind", &[req("value", Any)], |_, args| {
        Ok(match args.get(0) {
            Value::Null => Value::Null,
            other => Value::from(other.type_name()),
        })
    });
    ns.add("values", &[req("value", Any)], |ctx, args| {
        let target = args.get(0).clone();
        let values: Vec<Value> = match &target {
            Value::Object(o) => o.values(),
            other => {
                let mut values = Vec::new();
                for name in scribra_runtime::builtin_member_names(other) {
                    values.push(ctx.member_value(other, name, args.span())?.unwrap_or(Value::Null));
                }
                values
            }
        };
        ctx.enter_loop_scope();
        let stepped = ctx.step_loop_internal(args.span(), values.len() as u64);
        ctx.exit_loop_scope();
        stepped?;
        Ok(array(ctx, values))
    });
    ns.add("from_json", &[req("json", Str)], |ctx, args| {
        let Some(text) = opt_str(args.get(0)).map(str::to_string) else {
            return Err(fail(args, "Value cannot be null. (Parameter 'json')"));
        };
        ctx.check_abort(args.span())?;
        let span = args.span();
        let mut reader = Reader::new(&text);
        match reader.document(ctx, span) {
            Ok(result) => result,
            Err(message) => Err(fail(args, message)),
        }
    });
    ns.add("to_json", &[req("value", Any)], |ctx, args| {
        let value = args.get(0).clone();
        if let Value::Function(_) = value {
            return Err(fail(args, "Can not serialize functions to JSON. (Parameter 'value')"));
        }
        let mut writer = JsonWriter { ctx, args, out: String::new(), path: Vec::new(), units: 0, counted: 0 };
        writer.ctx.enter_loop_scope();
        let result = writer.value(&value, 0);
        writer.ctx.exit_loop_scope();
        result?;
        Ok(Value::from(writer.out))
    });
    ns.finish()
}
