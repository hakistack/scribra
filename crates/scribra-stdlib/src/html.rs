//! The `html` builtins.

use std::sync::LazyLock;

use regex::Regex;
use scribra_runtime::{Object, ParamKind, Value};

use crate::util::{Ns, opt_str, req, utf16_len, verify_len};

static STRIP: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"(?is)<script.*?</script>|<!--.*?-->|<style.*?</style>|<(?:[^>=]|='[^']*'|="[^"]*"|=[^'"][^\s>]*)*>"#)
        .ok()
});

/// .NET `WebUtility.HtmlEncode` (shared with the HTML frontend's escaping).
pub(crate) use scribra_runtime::escape::html_encode;

fn unreserved(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~')
}

fn allowed_in_url(c: char) -> bool {
    unreserved(c)
        || matches!(
            c,
            ':' | '/' | '?' | '#' | '[' | ']' | '@' | '!' | '$' | '&' | '\'' | '(' | ')' | '*' | '+' | ',' | ';' | '='
        )
}

/// .NET `Uri.EscapeDataString` (with `keep` deciding unescaped chars).
fn percent_encode(text: &str, keep: fn(char) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut buf = [0u8; 4];
    for c in text.chars() {
        if keep(c) {
            out.push(c);
        } else {
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

fn url_length(text: &str, keep: fn(char) -> bool) -> u64 {
    text.chars().map(|c| if keep(c) { 1 } else { 3 * c.len_utf8() as u64 }).sum()
}

pub(crate) fn namespace() -> Object {
    let ns = Ns::new("html");
    use ParamKind::OptionalString as Str;
    ns.add("strip", &[req("text", Str)], |_, args| {
        let value = args.get(0).clone();
        let Some(text) = opt_str(&value) else { return Ok(value) };
        if text.is_empty() {
            return Ok(value);
        }
        Ok(match STRIP.as_ref() {
            Some(re) => Value::from(re.replace_all(text, "").into_owned()),
            None => value.clone(),
        })
    });
    ns.add("escape", &[req("text", Str)], |ctx, args| {
        let value = args.get(0).clone();
        let Some(text) = opt_str(&value) else { return Ok(value) };
        if text.is_empty() {
            return Ok(value);
        }
        verify_len(ctx, args, utf16_len(text) as u64)?;
        match html_encode(text) {
            // nothing to encode: the same string, already within the limit
            std::borrow::Cow::Borrowed(_) => Ok(value),
            std::borrow::Cow::Owned(encoded) => {
                verify_len(ctx, args, utf16_len(&encoded) as u64)?;
                Ok(Value::from(encoded))
            }
        }
    });
    ns.add("newline_to_br", &[req("text", Str)], |ctx, args| {
        let value = args.get(0).clone();
        let Some(text) = opt_str(&value) else {
            verify_len(ctx, args, 0)?;
            return Ok(value);
        };
        let mut out = String::with_capacity(text.len() + 16);
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' if chars.peek() == Some(&'\n') => {
                    chars.next();
                    out.push_str("<br />\r\n");
                }
                '\r' | '\n' => {
                    out.push_str("<br />");
                    out.push(c);
                }
                c => out.push(c),
            }
        }
        verify_len(ctx, args, utf16_len(&out) as u64)?;
        Ok(Value::from(out))
    });
    ns.add("url_encode", &[req("text", Str)], |ctx, args| {
        let value = args.get(0).clone();
        let Some(text) = opt_str(&value) else { return Ok(value) };
        if ctx.limits.limit_to_string > 0 {
            verify_len(ctx, args, url_length(text, unreserved))?;
        }
        if text.is_empty() {
            return Ok(value);
        }
        Ok(Value::from(percent_encode(text, unreserved)))
    });
    ns.add("url_escape", &[req("text", Str)], |ctx, args| {
        let value = args.get(0).clone();
        let Some(text) = opt_str(&value) else { return Ok(value) };
        if ctx.limits.limit_to_string > 0 {
            verify_len(ctx, args, url_length(text, allowed_in_url))?;
        }
        if text.is_empty() {
            return Ok(value);
        }
        Ok(Value::from(percent_encode(text, allowed_in_url)))
    });
    ns.finish()
}
