//! The `regex` builtins.
//!
//! Patterns run on the `regex` crate (linear time, no catastrophic
//! backtracking). Constructs it does not support (backreferences,
//! lookaround, atomic groups) fail with an "Invalid pattern" error; this is
//! a documented divergence from .NET regular expressions. Group numbering
//! and replacement substitutions (`$1`, `${name}`, `$$`, `$&`, `` $` ``,
//! `$'`, `$+`, `$_`) follow .NET.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use regex::{Captures, Regex, RegexBuilder};
use scribra_runtime::{Args, Object, ParamKind, Result, Value};

use crate::util::{Ns, array, fail, opt, opt_str, req, req_nn, str_or_empty, utf16_len, verify_len};

use ParamKind::OptionalString as Str;

/// A compiled pattern with .NET group numbering.
struct Compiled {
    regex: Regex,
    /// Rust group indices in .NET order (unnamed groups first, then named).
    order: Vec<usize>,
}

/// Compiled patterns keyed by `(pattern, options)`.
type Cache = HashMap<(String, String), Arc<Compiled>>;

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
const CACHE_LIMIT: usize = 256;
const SIZE_LIMIT: usize = 10 * 1024 * 1024;

fn compile(args: &Args, pattern: &str, options: Option<&str>) -> Result<Arc<Compiled>> {
    let options = options.unwrap_or("").to_string();
    let key = (pattern.to_string(), options.clone());
    if let Some(found) = CACHE.lock().unwrap_or_else(PoisonError::into_inner).as_ref().and_then(|c| c.get(&key)) {
        return Ok(found.clone());
    }
    let mut builder = RegexBuilder::new(pattern);
    builder.size_limit(SIZE_LIMIT).dfa_size_limit(SIZE_LIMIT).nest_limit(250);
    for c in options.chars() {
        match c {
            'i' => {
                builder.case_insensitive(true);
            }
            'm' => {
                builder.multi_line(true);
            }
            's' => {
                builder.dot_matches_new_line(true);
            }
            'x' => {
                builder.ignore_whitespace(true);
            }
            _ => {}
        }
    }
    let regex = builder
        .build()
        .map_err(|e| fail(args, format!("Invalid pattern '{pattern}'. {}", first_line(&e.to_string()))))?;
    let names: Vec<Option<&str>> = regex.capture_names().collect();
    let mut order = vec![0];
    order.extend((1..names.len()).filter(|&i| names[i].is_none()));
    order.extend((1..names.len()).filter(|&i| names[i].is_some()));
    let compiled = Arc::new(Compiled { regex, order });
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    let map = cache.get_or_insert_with(HashMap::new);
    if map.len() >= CACHE_LIMIT {
        map.clear();
    }
    map.insert(key, compiled.clone());
    Ok(compiled)
}

fn first_line(text: &str) -> String {
    text.lines().rfind(|l| !l.trim().is_empty()).unwrap_or(text).trim().to_string()
}

/// .NET `Regex.Escape`.
fn escape(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len() + 4);
    for c in pattern.chars() {
        match c {
            '\\' | '*' | '+' | '?' | '|' | '{' | '[' | '(' | ')' | '^' | '$' | '.' | '#' | ' ' => {
                out.push('\\');
                out.push(c);
            }
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{c}' => out.push_str("\\f"),
            c => out.push(c),
        }
    }
    out
}

/// .NET `Regex.Unescape`.
fn unescape(args: &Args, pattern: &str) -> Result<String> {
    let mut out = String::with_capacity(pattern.len());
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    let hex = |s: &[char]| -> Option<u32> { u32::from_str_radix(&s.iter().collect::<String>(), 16).ok() };
    while i < chars.len() {
        let c = chars[i];
        if c != '\\' {
            out.push(c);
            i += 1;
            continue;
        }
        i += 1;
        let Some(&e) = chars.get(i) else {
            return Err(fail(
                args,
                format!("Invalid pattern '{pattern}' at offset {}. Illegal \\ at end of pattern.", i),
            ));
        };
        i += 1;
        match e {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            'f' => out.push('\u{c}'),
            'v' => out.push('\u{b}'),
            'a' => out.push('\u{7}'),
            'b' => out.push('\u{8}'),
            'e' => out.push('\u{1b}'),
            'x' if i + 2 <= chars.len() => {
                let v = hex(&chars[i..i + 2]).ok_or_else(|| {
                    fail(args, format!("Invalid pattern '{pattern}'. Insufficient hexadecimal digits."))
                })?;
                out.extend(char::from_u32(v));
                i += 2;
            }
            'u' if i + 4 <= chars.len() => {
                let v = hex(&chars[i..i + 4]).ok_or_else(|| {
                    fail(args, format!("Invalid pattern '{pattern}'. Insufficient hexadecimal digits."))
                })?;
                out.push(char::from_u32(v).unwrap_or('\u{fffd}'));
                i += 4;
            }
            '0'..='7' => {
                let mut v = e.to_digit(8).unwrap_or(0);
                let mut n = 1;
                while n < 3 && i < chars.len() && chars[i].is_digit(8) {
                    v = v * 8 + chars[i].to_digit(8).unwrap_or(0);
                    i += 1;
                    n += 1;
                }
                out.extend(char::from_u32(v & 0xFF));
            }
            'c' if i < chars.len() => {
                out.extend(char::from_u32((chars[i].to_ascii_uppercase() as u32) ^ 0x40));
                i += 1;
            }
            other => out.push(other),
        }
    }
    Ok(out)
}

/// Group values of a match in .NET order (unmatched groups are `""`).
fn groups(compiled: &Compiled, caps: &Captures<'_>) -> Vec<Value> {
    compiled.order.iter().map(|&i| Value::from(caps.get(i).map_or("", |m| m.as_str()))).collect()
}

/// Expands a .NET replacement pattern for one match.
fn expand(compiled: &Compiled, caps: &Captures<'_>, text: &str, replacement: &str, out: &mut String) {
    let bytes = replacement.as_bytes();
    let group_count = compiled.order.len();
    let group = |n: usize| -> &str { compiled.order.get(n).and_then(|&i| caps.get(i)).map_or("", |m| m.as_str()) };
    let whole = caps.get(0).map_or(0..0, |m| m.range());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'$' || i + 1 >= bytes.len() {
            let next = replacement[i..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&replacement[i..i + next]);
            i += next;
            continue;
        }
        let rest = &replacement[i + 1..];
        let first = rest.as_bytes()[0];
        match first {
            b'$' => {
                out.push('$');
                i += 2;
            }
            b'&' => {
                out.push_str(group(0));
                i += 2;
            }
            b'`' => {
                out.push_str(&text[..whole.start]);
                i += 2;
            }
            b'\'' => {
                out.push_str(&text[whole.end..]);
                i += 2;
            }
            b'+' => {
                out.push_str(if group_count > 1 { group(group_count - 1) } else { "" });
                i += 2;
            }
            b'_' => {
                out.push_str(text);
                i += 2;
            }
            b'{' => match rest.find('}') {
                Some(end) => {
                    let name = &rest[1..end];
                    let value = if let Ok(n) = name.parse::<usize>() {
                        (n < group_count).then(|| group(n))
                    } else {
                        caps.name(name).map(|m| m.as_str())
                    };
                    match value {
                        Some(v) => {
                            out.push_str(v);
                            i += 2 + end;
                        }
                        None => {
                            out.push('$');
                            i += 1;
                        }
                    }
                }
                None => {
                    out.push('$');
                    i += 1;
                }
            },
            b'0'..=b'9' => {
                let digits: Vec<u8> = rest.bytes().take_while(u8::is_ascii_digit).collect();
                let mut best: Option<(usize, usize)> = None;
                let mut value = 0usize;
                for (k, d) in digits.iter().enumerate() {
                    value = value.saturating_mul(10).saturating_add(usize::from(d - b'0'));
                    if value < group_count {
                        best = Some((value, k + 1));
                    }
                }
                match best {
                    Some((n, len)) => {
                        out.push_str(group(n));
                        i += 1 + len;
                    }
                    None => {
                        out.push('$');
                        i += 1;
                    }
                }
            }
            _ => {
                out.push('$');
                i += 1;
            }
        }
    }
}

pub(crate) fn namespace() -> Object {
    let ns = Ns::new("regex");
    ns.add("escape", &[req("pattern", Str)], |ctx, args| {
        let Some(pattern) = opt_str(args.get(0)) else {
            return Err(fail(args, "Value cannot be null. (Parameter 'str')"));
        };
        let escaped = escape(pattern);
        if ctx.limits.limit_to_string > 0 && utf16_len(pattern) as u64 * 2 > ctx.limits.limit_to_string as u64 {
            verify_len(ctx, args, utf16_len(&escaped) as u64)?;
        }
        Ok(Value::from(escaped))
    });
    ns.add("match", &[req_nn("text", Str), req_nn("pattern", Str), opt("options", Str, Value::Null)], |ctx, args| {
        let compiled = compile(args, str_or_empty(args.get(1)), opt_str(args.get(2)))?;
        let text = str_or_empty(args.get(0));
        let items = compiled.regex.captures(text).map(|caps| groups(&compiled, &caps)).unwrap_or_default();
        Ok(array(ctx, items))
    });
    ns.add("matches", &[req_nn("text", Str), req_nn("pattern", Str), opt("options", Str, Value::Null)], |ctx, args| {
        let compiled = compile(args, str_or_empty(args.get(1)), opt_str(args.get(2)))?;
        let text = str_or_empty(args.get(0)).to_string();
        let span = args.span();
        let mut all = Vec::new();
        ctx.enter_loop_scope();
        for caps in compiled.regex.captures_iter(&text) {
            if let Err(e) = ctx.step_loop_internal(span, 1) {
                ctx.exit_loop_scope();
                return Err(e);
            }
            let items = groups(&compiled, &caps);
            all.push(array(ctx, items));
        }
        ctx.exit_loop_scope();
        Ok(array(ctx, all))
    });
    ns.add(
        "replace",
        &[req_nn("text", Str), req_nn("pattern", Str), req_nn("replace", Str), opt("options", Str, Value::Null)],
        |ctx, args| {
            let compiled = compile(args, str_or_empty(args.get(1)), opt_str(args.get(3)))?;
            let text = str_or_empty(args.get(0));
            let replacement = str_or_empty(args.get(2));
            let limit = ctx.limits.limit_to_string as u64;
            let mut out = String::with_capacity(text.len());
            let mut last = 0;
            for caps in compiled.regex.captures_iter(text) {
                let m = caps.get(0).map_or(0..0, |m| m.range());
                out.push_str(&text[last..m.start]);
                expand(&compiled, &caps, text, replacement, &mut out);
                last = m.end;
                if limit > 0 {
                    verify_len(ctx, args, utf16_len(&out) as u64)?;
                }
            }
            out.push_str(&text[last..]);
            verify_len(ctx, args, utf16_len(&out) as u64)?;
            Ok(Value::from(out))
        },
    );
    ns.add("split", &[req_nn("text", Str), req_nn("pattern", Str), opt("options", Str, Value::Null)], |ctx, args| {
        let compiled = compile(args, str_or_empty(args.get(1)), opt_str(args.get(2)))?;
        let text = str_or_empty(args.get(0));
        let mut parts = Vec::new();
        let mut last = 0;
        for caps in compiled.regex.captures_iter(text) {
            let m = caps.get(0).map_or(0..0, |m| m.range());
            parts.push(Value::from(&text[last..m.start]));
            for &i in compiled.order.iter().skip(1) {
                if let Some(g) = caps.get(i) {
                    parts.push(Value::from(g.as_str()));
                }
            }
            last = m.end;
        }
        parts.push(Value::from(&text[last..]));
        Ok(array(ctx, parts))
    });
    ns.add("unescape", &[req_nn("pattern", Str)], |_, args| {
        Ok(Value::from(unescape(args, str_or_empty(args.get(0)))?))
    });
    ns.finish()
}
