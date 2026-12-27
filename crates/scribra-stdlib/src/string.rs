//! The `string` builtins.
//!
//! Indexes and lengths are in UTF-16 code units like .NET strings; case
//! mappings are per character (invariant culture, no length change).

use base64::Engine as _;
use hmac::{Hmac, KeyInit, Mac};
use md5::Md5;
use scribra_runtime::{Args, Context, ParamKind, Result, RuntimeError, Value};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};

use crate::util::{
    Ns, fail, from_utf16, int_arg, iterator, opt, opt_str, req, req_nn, str_or_empty, to_utf16, utf16_len, verify_len,
};

use ParamKind::{Any, Int, OptionalString as Str};

/// The invariant upper case of one character, or the character itself when
/// the mapping is not one character (`ß` -> `SS`): .NET maps per UTF-16
/// unit and never changes the length.
fn upper_char(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_uppercase();
    }
    let mut it = c.to_uppercase();
    match (it.next(), it.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

/// The invariant lower case of one character (see [`upper_char`]).
fn lower_char(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let mut it = c.to_lowercase();
    match (it.next(), it.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// `value` itself when `result` is all of its text (nothing changed, no
/// copy), otherwise a new string.
fn same_or(value: &Value, text: &str, result: &str) -> Value {
    if result.len() == text.len() { value.clone() } else { Value::from(result) }
}

/// `upcase`/`downcase` of `value`: the value itself when the text does
/// not change; ASCII text is mapped in place in the one new allocation
/// (no intermediate `String`).
fn change_case(value: Value, map: fn(char) -> char, upper_case: bool) -> Value {
    let Value::String(text) = &value else { return value };
    if !text.chars().any(|c| map(c) != c) {
        return value;
    }
    if text.is_ascii() {
        let mut out: std::sync::Arc<str> = std::sync::Arc::from(&**text);
        if let Some(bytes) = std::sync::Arc::get_mut(&mut out) {
            if upper_case {
                bytes.make_ascii_uppercase()
            } else {
                bytes.make_ascii_lowercase()
            }
            return Value::String(out);
        }
    }
    Value::from(text.chars().map(map).collect::<String>())
}

fn lower(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    text.chars().map(lower_char).collect()
}

/// Builds a [`Value::String`] from a small formatted string without an
/// intermediate heap `String` when `len <= 256` bytes.
fn build_small_str(cap: usize, fill: impl FnOnce(&mut String)) -> Value {
    let mut s = String::with_capacity(cap);
    fill(&mut s);
    Value::from(s)
}

/// `string.escape` of the reference engine.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    escape_into(text, &mut out);
    out
}

fn needs_escape(text: &str) -> bool {
    text.bytes().any(|b| b == b'"' || b == b'\\' || b < 32)
}

fn escape_into(text: &str, out: &mut String) {
    let bytes = text.as_bytes();
    let mut start = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'"' => Some("\\\""),
            b'\\' => Some("\\\\"),
            0x07 => Some("\\a"),
            0x08 => Some("\\b"),
            b'\t' => Some("\\t"),
            b'\r' => Some("\\r"),
            0x0b => Some("\\v"),
            0x0c => Some("\\f"),
            b'\n' => Some("\\n"),
            0..=31 => None,
            _ => continue,
        };
        if start < i {
            out.push_str(&text[start..i]);
        }
        match esc {
            Some(s) => out.push_str(s),
            None => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\x{:02x}", b);
            }
        }
        start = i + 1;
    }
    if start < text.len() {
        out.push_str(&text[start..]);
    }
}

/// `value` (a string) escaped: the same value when nothing needs escaping.
fn escape_to_value(value: Value) -> Value {
    let text = opt_str(&value).unwrap_or("");
    if !needs_escape(text) {
        return value;
    }
    if text.len() <= 128 {
        let mut buf = [0u8; 256];
        let mut len = 0usize;
        let mut ok = true;
        let push = |buf: &mut [u8; 256], len: &mut usize, bytes: &[u8]| -> bool {
            if *len + bytes.len() <= buf.len() {
                buf[*len..*len + bytes.len()].copy_from_slice(bytes);
                *len += bytes.len();
                true
            } else {
                false
            }
        };
        let bytes = text.as_bytes();
        let mut start = 0;
        for (i, &b) in bytes.iter().enumerate() {
            let esc: &[u8] = match b {
                b'"' => b"\\\"",
                b'\\' => b"\\\\",
                0x07 => b"\\a",
                0x08 => b"\\b",
                b'\t' => b"\\t",
                b'\r' => b"\\r",
                0x0b => b"\\v",
                0x0c => b"\\f",
                b'\n' => b"\\n",
                0..=31 => {
                    const HEX: &[u8; 16] = b"0123456789abcdef";
                    let seq = [b'\\', b'x', HEX[(b >> 4) as usize], HEX[(b & 0x0f) as usize]];
                    if !push(&mut buf, &mut len, &bytes[start..i]) || !push(&mut buf, &mut len, &seq) {
                        ok = false;
                        break;
                    }
                    start = i + 1;
                    continue;
                }
                _ => continue,
            };
            if !push(&mut buf, &mut len, &bytes[start..i]) || !push(&mut buf, &mut len, esc) {
                ok = false;
                break;
            }
            start = i + 1;
        }
        if ok
            && push(&mut buf, &mut len, &bytes[start..])
            && let Ok(s) = std::str::from_utf8(&buf[..len])
        {
            return Value::from(s);
        }
    }
    Value::from(escape(text))
}

fn escaped_len(text: &str) -> u64 {
    let mut length = utf16_len(text) as u64;
    for c in text.chars() {
        match c {
            '"' | '\\' | '\u{7}' | '\u{8}' | '\t' | '\r' | '\u{b}' | '\u{c}' | '\n' => length += 1,
            c if (c as u32) < 32 => length += 3,
            _ => {}
        }
    }
    length
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// .NET `String.Replace` / `IndexOf` with ordinal comparison, optionally
/// ignoring case (first or last match).
fn find_ignore_case(text: &str, pattern: &str, last: bool) -> Option<usize> {
    let lower_text = lower(text);
    let lower_pattern = lower(pattern);
    // Lowercasing is per char (same UTF-8 lengths are not guaranteed), so
    // search on chars to map back.
    let text_chars: Vec<(usize, char)> = text.char_indices().collect();
    let lt: Vec<char> = lower_text.chars().collect();
    let lp: Vec<char> = lower_pattern.chars().collect();
    if lp.is_empty() || lp.len() > lt.len() {
        return None;
    }
    let positions: Box<dyn Iterator<Item = usize>> =
        if last { Box::new((0..=lt.len() - lp.len()).rev()) } else { Box::new(0..=lt.len() - lp.len()) };
    for i in positions {
        if lt[i..i + lp.len()] == lp[..] {
            return text_chars.get(i).map(|(b, _)| *b);
        }
    }
    None
}

fn replace_first(text: &str, pattern: &str, replace: &str, from_end: bool) -> String {
    if text.is_empty() {
        return String::new();
    }
    if pattern.is_empty() {
        return text.to_string();
    }
    match find_ignore_case(text, pattern, from_end) {
        None => text.to_string(),
        Some(start) => {
            let end = start + text[start..].chars().take(pattern.chars().count()).map(char::len_utf8).sum::<usize>();
            format!("{}{}{}", &text[..start], replace, &text[end..])
        }
    }
}

fn slice(text: &str, start: i64, length: Option<i64>) -> String {
    if let Some(length) = length {
        return slice1(text, start, length);
    }
    let units = to_utf16(text);
    let len = units.len() as i64;
    if units.is_empty() || start >= len {
        return String::new();
    }
    let mut start = start;
    if start < 0 {
        start += len;
    }
    if start < 0 {
        // before the beginning of the text: no remaining characters
        return String::new();
    }
    from_utf16(&units[start as usize..])
}

fn slice1(text: &str, start: i64, length: i64) -> String {
    let units = to_utf16(text);
    let len = units.len() as i64;
    if units.is_empty() || start >= len || length <= 0 {
        return String::new();
    }
    let mut start = start;
    let mut length = length;
    if start < 0 {
        start += len;
    }
    if start < 0 {
        length += start;
        start = 0;
    }
    if start + length > len {
        length = len - start;
    }
    if length <= 0 {
        return String::new();
    }
    from_utf16(&units[start as usize..(start + length) as usize])
}

/// .NET `int.TryParse(text, NumberStyles.Integer, invariant)`.
fn parse_integer(text: &str) -> Option<i128> {
    let t = text.trim_matches(|c: char| c.is_ascii_whitespace());
    let (negative, digits) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: i128 = digits.trim_start_matches('0').parse().unwrap_or(0);
    let value = if digits.trim_start_matches('0').len() > 30 { return None } else { value };
    Some(if negative { -value } else { value })
}

/// .NET `double.TryParse(text, Float | AllowThousands, invariant)`.
fn parse_float(text: &str) -> Option<f64> {
    let t = text.trim_matches(|c: char| c.is_ascii_whitespace());
    match t {
        "Infinity" | "+Infinity" | "\u{221e}" => return Some(f64::INFINITY),
        "-Infinity" | "-\u{221e}" => return Some(f64::NEG_INFINITY),
        "NaN" => return Some(f64::NAN),
        _ => {}
    }
    let bytes = t.as_bytes();
    let mut i = 0;
    let mut cleaned = String::with_capacity(t.len());
    if i < bytes.len() && (bytes[i] == b'-' || bytes[i] == b'+') {
        cleaned.push(bytes[i] as char);
        i += 1;
    }
    let mut digits = 0;
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b',') {
        if bytes[i] != b',' {
            cleaned.push(bytes[i] as char);
            digits += 1;
        }
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        cleaned.push('.');
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            cleaned.push(bytes[i] as char);
            digits += 1;
            i += 1;
        }
    }
    if digits == 0 {
        return None;
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        cleaned.push('e');
        i += 1;
        if i < bytes.len() && (bytes[i] == b'-' || bytes[i] == b'+') {
            cleaned.push(bytes[i] as char);
            i += 1;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            cleaned.push(bytes[i] as char);
            i += 1;
        }
        if start == i {
            return None;
        }
    }
    if i != bytes.len() {
        return None;
    }
    cleaned.parse().ok()
}

fn hash<D: Digest>(text: &str) -> String {
    hex(&D::digest(text.as_bytes()))
}

fn hmac_hex<M: Mac + KeyInit>(text: &str, key: &str) -> String {
    match <M as KeyInit>::new_from_slice(key.as_bytes()) {
        Ok(mut mac) => {
            mac.update(text.as_bytes());
            hex(&mac.finalize().into_bytes())
        }
        Err(_) => String::new(),
    }
}

fn pad_check(ctx: &Context<'_>, args: &Args, width: i64) -> Result<()> {
    let limit = ctx.limits.limit_to_string;
    if limit > 0 && width > limit as i64 {
        return Err(RuntimeError::limit(
            args.span(),
            format!("Padding width `{width}` exceeds the configured LimitToString `{limit}`. (Parameter 'width')"),
        ));
    }
    if width < 0 {
        return Err(fail(
            args,
            "Non-negative number required. (Parameter 'totalWidth')\nActual value was ".to_string()
                + &width.to_string()
                + ".",
        ));
    }
    Ok(())
}

fn comparison(name: Option<&str>) -> std::result::Result<bool, String> {
    // Returns whether the comparison ignores case.
    match name {
        None => Ok(false),
        Some("Ordinal" | "CurrentCulture" | "InvariantCulture") => Ok(false),
        Some("OrdinalIgnoreCase" | "CurrentCultureIgnoreCase" | "InvariantCultureIgnoreCase") => Ok(true),
        Some(other) => match other.parse::<i32>() {
            Ok(0 | 2 | 4) => Ok(false),
            Ok(1 | 3 | 5) => Ok(true),
            _ => Err(format!("'{other}' is not a valid stringComparison (Parameter 'stringComparison')")),
        },
    }
}

pub(crate) fn namespace() -> scribra_runtime::Object {
    let ns = Ns::new("string");
    ns.add("escape", &[req("text", Str)], |ctx, args| {
        let Some(text) = opt_str(args.get(0)) else { return Ok(Value::Null) };
        let limit = ctx.limits.limit_to_string as u64;
        if limit > 0 && utf16_len(text) as u64 * 4 > limit {
            verify_len(ctx, args, escaped_len(text))?;
        }
        Ok(escape_to_value(args.take(0)))
    });
    ns.add("append", &[req("text", Str), req("with", Str)], |ctx, args| {
        let (t, w) = (str_or_empty(args.get(0)), str_or_empty(args.get(1)));
        verify_len(ctx, args, (utf16_len(t) + utf16_len(w)) as u64)?;
        if w.is_empty() && matches!(args.get(0), Value::String(_)) {
            return Ok(args.take(0));
        }
        if t.is_empty() && matches!(args.get(1), Value::String(_)) {
            return Ok(args.take(1));
        }
        let total = t.len() + w.len();
        if total <= 256 {
            let mut buf = [0u8; 256];
            buf[..t.len()].copy_from_slice(t.as_bytes());
            buf[t.len()..total].copy_from_slice(w.as_bytes());
            return Ok(Value::from(std::str::from_utf8(&buf[..total]).unwrap_or("")));
        }
        Ok(build_small_str(total, |s| {
            s.push_str(t);
            s.push_str(w);
        }))
    });
    ns.add("capitalize", &[req("text", Str)], |_, args| {
        let text = str_or_empty(args.get(0));
        if let Some(&first) = text.as_bytes().first()
            && first.is_ascii()
        {
            if !first.is_ascii_lowercase() {
                return Ok(if args.get(0).is_null() { Value::from("") } else { args.take(0) });
            }
            if text.len() <= 32 {
                let mut buf = [0u8; 32];
                buf[..text.len()].copy_from_slice(text.as_bytes());
                buf[0] = first.to_ascii_uppercase();
                return Ok(Value::from(std::str::from_utf8(&buf[..text.len()]).unwrap_or("")));
            }
            let mut buf = [0u8; 256];
            if text.len() <= buf.len() {
                buf[..text.len()].copy_from_slice(text.as_bytes());
                buf[0] = first.to_ascii_uppercase();
                return Ok(Value::from(std::str::from_utf8(&buf[..text.len()]).unwrap_or("")));
            }
            let mut s = String::with_capacity(text.len());
            s.push(first.to_ascii_uppercase() as char);
            s.push_str(&text[1..]);
            return Ok(Value::from(s));
        }
        let mut chars = text.chars();
        Ok(Value::from(match chars.next() {
            Some(first) if !first.is_uppercase() => {
                let mut out = String::with_capacity(text.len());
                out.push(upper_char(first));
                out.push_str(chars.as_str());
                out
            }
            _ => return Ok(if args.get(0).is_null() { Value::from("") } else { args.take(0) }),
        }))
    });
    ns.add("capitalizewords", &[req("text", Str)], |_, args| {
        let text = str_or_empty(args.get(0));
        let mut out = String::with_capacity(text.len());
        let mut previous_space = true;
        for c in text.chars() {
            if c.is_whitespace() {
                previous_space = true;
                out.push(c);
            } else if previous_space && c.is_alphabetic() {
                out.push(upper_char(c));
                previous_space = false;
            } else {
                out.push(c);
            }
        }
        Ok(Value::from(out))
    });
    ns.add("contains", &[req("text", Str), req("value", Str)], |_, args| {
        let (t, v) = (str_or_empty(args.get(0)), str_or_empty(args.get(1)));
        Ok(Value::Bool(!t.is_empty() && !v.is_empty() && t.contains(v)))
    });
    ns.add("empty", &[req("text", Str)], |_, args| Ok(Value::Bool(str_or_empty(args.get(0)).is_empty())));
    ns.add("whitespace", &[req("text", Str)], |_, args| {
        Ok(Value::Bool(str_or_empty(args.get(0)).chars().all(char::is_whitespace)))
    });
    ns.add("downcase", &[req("text", Str)], |_, args| {
        // Unchanged text keeps its allocation.
        Ok(change_case(args.take(0), lower_char, false))
    });
    ns.add("ends_with", &[req("text", Str), req("value", Str)], |_, args| {
        let (t, v) = (str_or_empty(args.get(0)), str_or_empty(args.get(1)));
        Ok(Value::Bool(!t.is_empty() && !v.is_empty() && t.ends_with(v)))
    });
    ns.add("equals_ignore_case", &[req("text", Str), req("value", Str)], |_, args| {
        Ok(Value::Bool(match (opt_str(args.get(0)), opt_str(args.get(1))) {
            (Some(t), Some(v)) => lower(t) == lower(v),
            _ => false,
        }))
    });
    ns.add("handleize", &[req("text", Str)], |_, args| {
        let Some(text) = opt_str(args.get(0)) else {
            return Err(fail(args, "Object reference not set to an instance of an object."));
        };
        let mut out = String::with_capacity(text.len());
        let mut last = '\0';
        for c in text.chars() {
            if c.is_alphanumeric() {
                last = c;
                out.push(lower_char(c));
            } else if last != '-' {
                out.push('-');
                last = '-';
            }
        }
        if out.ends_with('-') {
            out.pop();
        }
        Ok(Value::from(out))
    });
    ns.add("literal", &[req("text", Str)], |ctx, args| {
        let Some(text) = opt_str(args.get(0)) else { return Ok(Value::Null) };
        verify_len(ctx, args, escaped_len(text) + 2)?;
        Ok(Value::from(format!("\"{}\"", escape(text))))
    });
    ns.add("lstrip", &[req("text", Str)], |_, args| {
        Ok(opt_str(args.get(0)).map_or(Value::Null, |t| same_or(args.get(0), t, t.trim_start())))
    });
    ns.add("pluralize", &[req("number", Int), req_nn("singular", Str), req_nn("plural", Str)], |_, args| {
        let chosen = if int_arg(args.get(0)) == 1 { args.get(1) } else { args.get(2) };
        Ok(chosen.clone())
    });
    ns.add("prepend", &[req("text", Str), req("by", Str)], |ctx, args| {
        let (t, b) = (str_or_empty(args.get(0)), str_or_empty(args.get(1)));
        verify_len(ctx, args, (utf16_len(t) + utf16_len(b)) as u64)?;
        if b.is_empty() && matches!(args.get(0), Value::String(_)) {
            return Ok(args.take(0));
        }
        if t.is_empty() && matches!(args.get(1), Value::String(_)) {
            return Ok(args.take(1));
        }
        let total = b.len() + t.len();
        if total <= 256 {
            let mut buf = [0u8; 256];
            buf[..b.len()].copy_from_slice(b.as_bytes());
            buf[b.len()..total].copy_from_slice(t.as_bytes());
            return Ok(Value::from(std::str::from_utf8(&buf[..total]).unwrap_or("")));
        }
        Ok(build_small_str(total, |s| {
            s.push_str(b);
            s.push_str(t);
        }))
    });
    // Marks text as already encoded for the reference engine's opt-in
    // `ValueEncoder`. Without one it is the text itself: `auto_escape` still
    // encodes it, `html.raw` is what needs the `raw_html` capability.
    ns.add("raw", &[req("text", Str)], |_, args| Ok(args.take(0)));
    ns.add("remove", &[req("text", Str), req("remove", Str)], |_, args| {
        let text = args.get(0).clone();
        let (Some(t), Some(r)) = (opt_str(&text), opt_str(args.get(1))) else { return Ok(text) };
        if t.is_empty() || r.is_empty() {
            return Ok(text);
        }
        Ok(Value::from(t.replace(r, "")))
    });
    ns.add("remove_first", &[req("text", Str), req("remove", Str)], |_, args| {
        let text = args.get(0).clone();
        let (Some(t), Some(r)) = (opt_str(&text), opt_str(args.get(1))) else { return Ok(text) };
        if t.is_empty() || r.is_empty() {
            return Ok(text);
        }
        Ok(Value::from(replace_first(t, r, "", false)))
    });
    ns.add("remove_last", &[req("text", Str), req("remove", Str)], |_, args| {
        let text = args.get(0).clone();
        let (Some(t), Some(r)) = (opt_str(&text), opt_str(args.get(1))) else { return Ok(text) };
        if t.is_empty() || r.is_empty() {
            return Ok(text);
        }
        Ok(Value::from(replace_first(t, r, "", true)))
    });
    ns.add("replace", &[req("text", Str), req("match", Str), req("replace", Str)], |ctx, args| {
        let text = str_or_empty(args.get(0));
        if text.is_empty() {
            return Ok(Value::from(""));
        }
        let (m, r) = (str_or_empty(args.get(1)), str_or_empty(args.get(2)));
        if m.is_empty() {
            return Err(fail(args, "String cannot be of zero length. (Parameter 'oldValue')"));
        }
        if !text.contains(m) {
            return Ok(args.take(0));
        }
        let limit = ctx.limits.limit_to_string as u64;
        if limit > 0 && utf16_len(r) > utf16_len(m) {
            let count = text.matches(m).count() as u64;
            let length = utf16_len(text) as u64 + count * (utf16_len(r) - utf16_len(m)) as u64;
            verify_len(ctx, args, length)?;
        }
        // Single-byte ASCII replacement into a stack buffer for short strings.
        if text.len() <= 256 && m.len() == 1 && r.len() == 1 && m.is_ascii() && r.is_ascii() {
            let mut buf = [0u8; 256];
            let (from, to) = (m.as_bytes()[0], r.as_bytes()[0]);
            for (dst, &src) in buf[..text.len()].iter_mut().zip(text.as_bytes()) {
                *dst = if src == from { to } else { src };
            }
            return Ok(Value::from(std::str::from_utf8(&buf[..text.len()]).unwrap_or("")));
        }
        let result = text.replace(m, r);
        verify_len(ctx, args, utf16_len(&result) as u64)?;
        Ok(Value::from(result))
    });
    ns.add(
        "replace_first",
        &[req("text", Str), req("match", Str), req("replace", Str), opt("from_end", ParamKind::Bool, false)],
        |ctx, args| {
            let from_end = matches!(args.get(3), Value::Bool(true));
            let result = replace_first(
                str_or_empty(args.get(0)),
                str_or_empty(args.get(1)),
                str_or_empty(args.get(2)),
                from_end,
            );
            verify_len(ctx, args, utf16_len(&result) as u64)?;
            Ok(Value::from(result))
        },
    );
    ns.add("rstrip", &[req("text", Str)], |_, args| {
        Ok(opt_str(args.get(0)).map_or(Value::Null, |t| same_or(args.get(0), t, t.trim_end())))
    });
    ns.add("size", &[req("text", Str)], |_, args| Ok(Value::from(utf16_len(str_or_empty(args.get(0))) as i64)));
    ns.add("slice", &[req("text", Str), req("start", Int), opt("length", Any, Value::Null)], |ctx, args| {
        let length = match args.get(2) {
            Value::Null => None,
            other => Some(i64::from(scribra_runtime::convert::to_int(args.arg_span(2), other)?)),
        };
        let _ = ctx;
        Ok(Value::from(slice(str_or_empty(args.get(0)), int_arg(args.get(1)), length)))
    });
    ns.add("slice1", &[req("text", Str), req("start", Int), opt("length", Int, 1)], |_, args| {
        Ok(Value::from(slice1(str_or_empty(args.get(0)), int_arg(args.get(1)), int_arg(args.get(2)))))
    });
    ns.add("split", &[req("text", Str), req("match", Str)], |ctx, args| {
        let text = str_or_empty(args.get(0));
        let pattern = str_or_empty(args.get(1));
        let items: Vec<Value> = if text.is_empty() {
            Vec::new()
        } else if pattern.is_empty() {
            vec![Value::from(text)]
        } else {
            // one step per separator, and one for the text after the last
            let parts: Vec<&str> = text.split(pattern).collect();
            let steps = parts.len() - usize::from(parts.last().is_some_and(|last| last.is_empty()));
            ctx.enter_loop_scope();
            let stepped = ctx.step_loop_internal(args.span(), steps as u64);
            ctx.exit_loop_scope();
            stepped?;
            parts.into_iter().filter(|s| !s.is_empty()).map(Value::from).collect()
        };
        Ok(iterator(ctx, items))
    });
    ns.add("starts_with", &[req("text", Str), req("value", Str)], |_, args| {
        let (t, v) = (str_or_empty(args.get(0)), str_or_empty(args.get(1)));
        Ok(Value::Bool(!t.is_empty() && !v.is_empty() && t.starts_with(v)))
    });
    ns.add("strip", &[req("text", Str)], |_, args| {
        Ok(opt_str(args.get(0)).map_or(Value::Null, |t| same_or(args.get(0), t, t.trim())))
    });
    ns.add("strip_newlines", &[req("text", Str)], |_, args| {
        Ok(Value::from(str_or_empty(args.get(0)).replace(['\r', '\n'], "")))
    });
    ns.add("to_int", &[req("text", Str)], |_, args| {
        Ok(opt_str(args.get(0))
            .and_then(parse_integer)
            .and_then(|v| i32::try_from(v).ok())
            .map_or(Value::Null, |v| Value::Int(i64::from(v))))
    });
    ns.add("to_long", &[req("text", Str)], |_, args| {
        Ok(opt_str(args.get(0))
            .and_then(parse_integer)
            .and_then(|v| i64::try_from(v).ok())
            .map_or(Value::Null, Value::Int))
    });
    ns.add("to_float", &[req("text", Str)], |_, args| {
        Ok(opt_str(args.get(0)).and_then(parse_float).map_or(Value::Null, |v| Value::Float(v as f32)))
    });
    ns.add("to_double", &[req("text", Str)], |_, args| {
        Ok(opt_str(args.get(0)).and_then(parse_float).map_or(Value::Null, Value::Double))
    });
    ns.add("truncate", &[req("text", Str), req("length", Int), opt("ellipsis", Str, Value::Null)], |_, args| {
        let text = str_or_empty(args.get(0));
        let length = int_arg(args.get(1));
        if text.is_empty() {
            return Ok(Value::from(""));
        }
        if text.is_ascii() {
            if text.len() as i64 <= length {
                return Ok(args.take(0));
            }
            let ellipsis = opt_str(args.get(2)).unwrap_or("...");
            let keep = (length - utf16_len(ellipsis) as i64).max(0) as usize;
            let prefix = &text[..keep.min(text.len())];
            let total = prefix.len() + ellipsis.len();
            if total <= 32 {
                let mut buf = [0u8; 32];
                buf[..prefix.len()].copy_from_slice(prefix.as_bytes());
                buf[prefix.len()..total].copy_from_slice(ellipsis.as_bytes());
                return Ok(Value::from(std::str::from_utf8(&buf[..total]).unwrap_or("")));
            }
            if total <= 256 {
                let mut buf = [0u8; 256];
                buf[..prefix.len()].copy_from_slice(prefix.as_bytes());
                buf[prefix.len()..total].copy_from_slice(ellipsis.as_bytes());
                return Ok(Value::from(std::str::from_utf8(&buf[..total]).unwrap_or("")));
            }
            let mut out = String::with_capacity(total);
            out.push_str(prefix);
            out.push_str(ellipsis);
            return Ok(Value::from(out));
        }
        let ellipsis = opt_str(args.get(2)).unwrap_or("...");
        if utf16_len(text) as i64 <= length {
            return Ok(args.take(0));
        }
        let units = to_utf16(text);
        let keep = (length - utf16_len(ellipsis) as i64).max(0) as usize;
        let mut out = from_utf16(&units[..keep.min(units.len())]);
        out.push_str(ellipsis);
        Ok(Value::from(out))
    });
    ns.add("truncatewords", &[req("text", Str), req("count", Int), opt("ellipsis", Str, Value::Null)], |ctx, args| {
        let text = str_or_empty(args.get(0));
        if text.is_empty() {
            return Ok(Value::from(""));
        }
        let count = usize::try_from(int_arg(args.get(1))).unwrap_or(0);
        let ellipsis = opt_str(args.get(2)).unwrap_or("...");
        let mut out = String::new();
        let mut words = text.split_whitespace();
        for (i, word) in words.by_ref().take(count).enumerate() {
            if i > 0 {
                out.push(' ');
            }
            out.push_str(word);
        }
        if words.next().is_none() {
            // no more words than `count`: the text as it is
            verify_len(ctx, args, utf16_len(text) as u64)?;
            return Ok(args.take(0));
        }
        out.push_str(ellipsis);
        verify_len(ctx, args, utf16_len(&out) as u64)?;
        Ok(Value::from(out))
    });
    ns.add("upcase", &[req("text", Str)], |_, args| Ok(change_case(args.take(0), upper_char, true)));
    ns.add("md5", &[req("text", Str)], |_, args| Ok(Value::from(hash::<Md5>(str_or_empty(args.get(0))))));
    ns.add("sha1", &[req("text", Str)], |_, args| Ok(Value::from(hash::<Sha1>(str_or_empty(args.get(0))))));
    ns.add("sha256", &[req("text", Str)], |_, args| Ok(Value::from(hash::<Sha256>(str_or_empty(args.get(0))))));
    ns.add("sha512", &[req("text", Str)], |_, args| Ok(Value::from(hash::<Sha512>(str_or_empty(args.get(0))))));
    ns.add("hmac_sha1", &[req("text", Str), req("secret_key", Str)], |_, args| {
        Ok(Value::from(hmac_hex::<Hmac<Sha1>>(str_or_empty(args.get(0)), str_or_empty(args.get(1)))))
    });
    ns.add("hmac_sha256", &[req("text", Str), req("secret_key", Str)], |_, args| {
        Ok(Value::from(hmac_hex::<Hmac<Sha256>>(str_or_empty(args.get(0)), str_or_empty(args.get(1)))))
    });
    ns.add("hmac_sha512", &[req("text", Str), req("secret_key", Str)], |_, args| {
        Ok(Value::from(hmac_hex::<Hmac<Sha512>>(str_or_empty(args.get(0)), str_or_empty(args.get(1)))))
    });
    ns.add("pad_left", &[req("text", Str), req("width", Int)], |ctx, args| {
        let width = int_arg(args.get(1));
        pad_check(ctx, args, width)?;
        let text = str_or_empty(args.get(0));
        let pad = (width as usize).saturating_sub(utf16_len(text));
        if pad == 0 {
            return Ok(if args.get(0).is_null() { Value::from("") } else { args.take(0) });
        }
        let total = pad + text.len();
        if total <= 32 {
            let mut buf = [b' '; 32];
            buf[pad..total].copy_from_slice(text.as_bytes());
            return Ok(Value::from(std::str::from_utf8(&buf[..total]).unwrap_or("")));
        }
        if total <= 256 {
            let mut buf = [b' '; 256];
            buf[pad..total].copy_from_slice(text.as_bytes());
            return Ok(Value::from(std::str::from_utf8(&buf[..total]).unwrap_or("")));
        }
        Ok(build_small_str(total, |s| {
            s.extend(std::iter::repeat_n(' ', pad));
            s.push_str(text);
        }))
    });
    ns.add("pad_right", &[req("text", Str), req("width", Int)], |ctx, args| {
        let width = int_arg(args.get(1));
        pad_check(ctx, args, width)?;
        let text = str_or_empty(args.get(0));
        let pad = (width as usize).saturating_sub(utf16_len(text));
        if pad == 0 {
            return Ok(if args.get(0).is_null() { Value::from("") } else { args.take(0) });
        }
        let total = text.len() + pad;
        if total <= 32 {
            let mut buf = [b' '; 32];
            buf[..text.len()].copy_from_slice(text.as_bytes());
            return Ok(Value::from(std::str::from_utf8(&buf[..total]).unwrap_or("")));
        }
        if total <= 256 {
            let mut buf = [b' '; 256];
            buf[..text.len()].copy_from_slice(text.as_bytes());
            return Ok(Value::from(std::str::from_utf8(&buf[..total]).unwrap_or("")));
        }
        Ok(build_small_str(total, |s| {
            s.push_str(text);
            s.extend(std::iter::repeat_n(' ', pad));
        }))
    });
    ns.add("base64_encode", &[req("text", Str)], |ctx, args| {
        let text = str_or_empty(args.get(0));
        verify_len(ctx, args, (text.len() as u64).div_ceil(3) * 4)?;
        Ok(Value::from(base64::engine::general_purpose::STANDARD.encode(text.as_bytes())))
    });
    ns.add("base64_decode", &[req("text", Str)], |_, args| {
        let text = str_or_empty(args.get(0));
        let cleaned: String = text.chars().filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n')).collect();
        match base64::engine::general_purpose::STANDARD.decode(cleaned.as_bytes()) {
            Ok(bytes) => Ok(Value::from(String::from_utf8_lossy(&bytes).into_owned())),
            Err(_) => Err(fail(
                args,
                "The input is not a valid Base-64 string as it contains a non-base 64 character, more than two padding characters, or an illegal character among the padding characters.",
            )),
        }
    });
    ns.add(
        "index_of",
        &[
            req("text", Str),
            req("search", Str),
            opt("start_index", Any, Value::Null),
            opt("count", Any, Value::Null),
            opt("string_comparison", Str, Value::Null),
        ],
        |_, args| {
            let Some(text) = opt_str(args.get(0)) else {
                return Err(fail(args, "Value cannot be null. (Parameter 'text')"));
            };
            let Some(search) = opt_str(args.get(1)) else {
                return Err(fail(args, "Value cannot be null. (Parameter 'search')"));
            };
            let ignore_case = comparison(opt_str(args.get(4))).map_err(|m| fail(args, m))?;
            let units = to_utf16(text);
            let len = units.len() as i64;
            let start = match args.get(2) {
                Value::Null => 0,
                v => i64::from(scribra_runtime::convert::to_int(args.arg_span(2), v)?),
            };
            if start < 0 || start > len {
                return Err(fail(
                    args,
                    "Index was out of range. Must be non-negative and less than or equal to the size of the collection. (Parameter 'startIndex')",
                ));
            }
            let count = match args.get(3) {
                Value::Null => len - start,
                v => i64::from(scribra_runtime::convert::to_int(args.arg_span(3), v)?),
            };
            if count < 0 || start + count > len {
                return Err(fail(args, "Count must be positive and count must refer to a location within the string/array/collection. (Parameter 'count')"));
            }
            let window = from_utf16(&units[start as usize..(start + count) as usize]);
            let found = if ignore_case {
                find_ignore_case(&window, search, false).map(|b| utf16_len(&window[..b]))
            } else if search.is_empty() {
                Some(0)
            } else {
                window.find(search).map(|b| utf16_len(&window[..b]))
            };
            Ok(Value::from(found.map_or(-1, |i| i as i64 + start)))
        },
    );
    ns.finish()
}
