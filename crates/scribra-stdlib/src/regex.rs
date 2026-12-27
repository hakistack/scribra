//! The `regex` builtins.
//!
//! Patterns run on the `regex` crate (linear time, no catastrophic
//! backtracking). Constructs it does not support (backreferences,
//! lookaround, atomic groups) fail with an "Invalid pattern" error; this is
//! a documented divergence from .NET regular expressions. Group numbering
//! and replacement substitutions (`$1`, `${name}`, `$$`, `$&`, `` $` ``,
//! `$'`, `$+`, `$_`) follow .NET.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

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

/// Compiled patterns by options, then pattern: two maps keyed by `String`
/// can be searched with `&str`, so a hit allocates nothing.
#[derive(Default)]
struct Cache {
    by_options: HashMap<String, HashMap<String, Rc<Compiled>>>,
    len: usize,
}

impl Cache {
    fn get(&self, options: &str, pattern: &str) -> Option<Rc<Compiled>> {
        self.by_options.get(options)?.get(pattern).cloned()
    }

    fn insert(&mut self, options: &str, pattern: &str, compiled: Rc<Compiled>) {
        if self.len >= CACHE_LIMIT {
            // evict one pattern: a template cycling through more patterns
            // than fit keeps most of them, instead of losing all at once
            if let Some(patterns) = self.by_options.values_mut().find(|p| !p.is_empty())
                && let Some(victim) = patterns.keys().next().cloned()
            {
                patterns.remove(&victim);
                self.len -= 1;
            }
        }
        let patterns = self.by_options.entry(options.to_string()).or_default();
        if patterns.insert(pattern.to_string(), compiled).is_none() {
            self.len += 1;
        }
    }
}

thread_local! {
    /// One cache per thread, so that threads rendering at the same time do
    /// not wait on a shared lock. A render runs on one thread, so it sees
    /// every pattern it compiled.
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}
/// Patterns kept per thread; one is evicted for each new one past this.
const CACHE_LIMIT: usize = 256;
const SIZE_LIMIT: usize = 10 * 1024 * 1024;

fn compile(args: &Args, pattern: &str, options: Option<&str>) -> Result<Rc<Compiled>> {
    let options = options.unwrap_or("");
    if let Some(found) = CACHE.with_borrow(|c| c.get(options, pattern)) {
        return Ok(found);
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
    let compiled = Rc::new(Compiled { regex, order });
    CACHE.with_borrow_mut(|cache| cache.insert(options, pattern, Rc::clone(&compiled)));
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

/// UTF-16 length of the text of the groups from the `from`-th on.
fn captured_units(compiled: &Compiled, caps: &Captures<'_>, from: usize) -> u64 {
    compiled.order.iter().skip(from).filter_map(|&i| caps.get(i)).map(|m| utf16_len(m.as_str()) as u64).sum()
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
        let mut units = 0;
        ctx.enter_loop_scope();
        let result = compiled.regex.captures_iter(&text).try_for_each(|caps| {
            // one step per group, the whole match included
            ctx.step_loop_internal(span, compiled.order.len() as u64)?;
            units += captured_units(&compiled, &caps, 0);
            verify_len(ctx, args, units)?;
            let items = groups(&compiled, &caps);
            all.push(array(ctx, items));
            Ok(())
        });
        ctx.exit_loop_scope();
        result?;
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
            // UTF-16 length of `out[..counted]`, extended by what each match
            // adds, so the limit check stays linear in the output
            let (mut units, mut counted) = (0usize, 0usize);
            if !replacement.contains('$') {
                for (n, m) in compiled.regex.find_iter(text).enumerate() {
                    if n & 0x3ff == 0x3ff {
                        ctx.check_cancelled(args.span())?;
                    }
                    out.push_str(&text[last..m.start()]);
                    out.push_str(replacement);
                    last = m.end();
                    if limit > 0 {
                        units += utf16_len(&out[counted..]);
                        counted = out.len();
                        verify_len(ctx, args, units as u64)?;
                    }
                }
            } else {
                for (n, caps) in compiled.regex.captures_iter(text).enumerate() {
                    if n & 0x3ff == 0x3ff {
                        ctx.check_cancelled(args.span())?;
                    }
                    let m = caps.get(0).map_or(0..0, |m| m.range());
                    out.push_str(&text[last..m.start]);
                    expand(&compiled, &caps, text, replacement, &mut out);
                    last = m.end;
                    if limit > 0 {
                        units += utf16_len(&out[counted..]);
                        counted = out.len();
                        verify_len(ctx, args, units as u64)?;
                    }
                }
            }
            out.push_str(&text[last..]);
            units += utf16_len(&out[counted..]);
            verify_len(ctx, args, units as u64)?;
            Ok(Value::from(out))
        },
    );
    ns.add("split", &[req_nn("text", Str), req_nn("pattern", Str), opt("options", Str, Value::Null)], |ctx, args| {
        let compiled = compile(args, str_or_empty(args.get(1)), opt_str(args.get(2)))?;
        let text = str_or_empty(args.get(0));
        let mut parts = Vec::new();
        let mut last = 0;
        let mut units = 0;
        ctx.enter_loop_scope();
        let result = compiled.regex.captures_iter(text).try_for_each(|caps| {
            // one step per part: the text before the match and each group
            ctx.step_loop_internal(args.span(), compiled.order.len() as u64)?;
            ctx.check_collection_size(args.span(), parts.len())?;
            let m = caps.get(0).map_or(0..0, |m| m.range());
            units += utf16_len(&text[last..m.start]) as u64 + captured_units(&compiled, &caps, 1);
            verify_len(ctx, args, units)?;
            parts.push(Value::from(&text[last..m.start]));
            for &i in compiled.order.iter().skip(1) {
                if let Some(g) = caps.get(i) {
                    parts.push(Value::from(g.as_str()));
                }
            }
            last = m.end;
            Ok(())
        });
        ctx.exit_loop_scope();
        result?;
        verify_len(ctx, args, units + utf16_len(&text[last..]) as u64)?;
        parts.push(Value::from(&text[last..]));
        ctx.check_collection_size(args.span(), parts.len())?;
        Ok(array(ctx, parts))
    });
    ns.add("unescape", &[req_nn("pattern", Str)], |_, args| {
        Ok(Value::from(unescape(args, str_or_empty(args.get(0)))?))
    });
    ns.finish()
}
