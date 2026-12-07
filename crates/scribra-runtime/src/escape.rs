//! HTML escaping and URL checks for the HTML frontend (ADR 0019).
//!
//! [`html_encode`] is also the implementation of the `html.escape` builtin,
//! so HTML-mode output is byte-identical to text-mode templates that call
//! `html.escape` explicitly.

use std::borrow::Cow;
use std::fmt::Write as _;

/// Replacement for a URL whose scheme is not allowed.
pub const BLOCKED_URL: &str = "about:invalid#sb-blocked";

/// .NET `WebUtility.HtmlEncode`: `<`, `>`, `"`, `'` and `&`, plus numeric
/// references for U+00A0..U+00FF and characters outside the BMP.
///
/// Text with nothing to encode is returned borrowed: most interpolated
/// values (names, numbers, plain words) are, so the common case neither
/// allocates nor copies.
pub fn html_encode(text: &str) -> Cow<'_, str> {
    // bytes that may start something to encode: the five ASCII characters,
    // the lead bytes of U+0080..U+00FF (0xC2, 0xC3) and of characters
    // outside the BMP (0xF0..)
    let first = text.bytes().position(|b| matches!(b, b'<' | b'>' | b'"' | b'\'' | b'&' | 0xC2 | 0xC3 | 0xF0..));
    let Some(first) = first else {
        return Cow::Borrowed(text);
    };
    let mut out = String::with_capacity(text.len() + 16);
    out.push_str(&text[..first]);
    for c in text[first..].chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '&' => out.push_str("&amp;"),
            c if ('\u{a0}'..='\u{ff}').contains(&c) || (c as u32) > 0xFFFF => {
                let _ = write!(out, "&#{};", c as u32);
            }
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// Whether a URL may be emitted: relative URLs always, absolute URLs only
/// when their scheme (lowercase) is in `schemes`.
///
/// The scheme is found the way browsers do: leading and trailing C0
/// controls and spaces are ignored, and ASCII tab, CR and LF are removed
/// anywhere. With `srcset`, every comma-separated candidate is checked.
pub fn url_allowed(url: &str, srcset: bool, schemes: &[impl AsRef<str>]) -> bool {
    if srcset {
        return url.split(',').all(|candidate| {
            let candidate = candidate.trim_matches(|c: char| c.is_ascii_whitespace());
            let address = candidate.split(|c: char| c.is_ascii_whitespace()).next().unwrap_or("");
            single_url_allowed(address, schemes)
        });
    }
    single_url_allowed(url, schemes)
}

fn single_url_allowed(url: &str, schemes: &[impl AsRef<str>]) -> bool {
    let cleaned: String =
        url.trim_matches(|c: char| c <= ' ').chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let Some(scheme) = scheme_of(&cleaned) else {
        return true;
    };
    let scheme = scheme.to_ascii_lowercase();
    schemes.iter().any(|allowed| allowed.as_ref().eq_ignore_ascii_case(&scheme))
}

/// The scheme of an absolute URL (`[A-Za-z][A-Za-z0-9+.-]*` before `:`).
fn scheme_of(url: &str) -> Option<&str> {
    let colon = url.find(':')?;
    let scheme = &url[..colon];
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')) {
        // A `/`, `?` or `#` before the colon makes it a relative URL; any
        // other character is not a valid scheme either.
        return None;
    }
    Some(scheme)
}

/// Decodes the character references of template text that can change how
/// a URL's scheme is read: numeric references (with or without `;`), and
/// the named references for ASCII characters that may appear in a scheme
/// or around it. Other text is kept as is.
pub fn decode_for_url_check(text: &str) -> String {
    const NAMED: &[(&str, char)] = &[
        ("colon;", ':'),
        ("Tab;", '\t'),
        ("NewLine;", '\n'),
        ("plus;", '+'),
        ("period;", '.'),
        ("hyphen;", '-'),
        ("dash;", '-'),
        ("sol;", '/'),
        ("quest;", '?'),
        ("num;", '#'),
        ("amp;", '&'),
        ("amp", '&'),
        ("lt;", '<'),
        ("gt;", '>'),
        ("quot;", '"'),
        ("apos;", '\''),
        ("nbsp;", '\u{a0}'),
    ];
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        if let Some(numeric) = after.strip_prefix('#') {
            let (digits, radix, prefix) = match numeric.strip_prefix(['x', 'X']) {
                Some(hex) => (hex, 16, 1),
                None => (numeric, 10, 0),
            };
            let len = digits.chars().take_while(|c| c.is_digit(radix)).count();
            if len > 0 {
                // Browsers accept any number of leading zeros
                // (`&#0000000058;` is `:`); out-of-range values, zero and
                // surrogates decode to U+FFFD.
                let significant = digits[..len].trim_start_matches('0');
                let value = if significant.len() > 8 { None } else { u32::from_str_radix(significant, radix).ok() };
                let decoded = value.filter(|v| *v != 0).and_then(char::from_u32).unwrap_or('\u{fffd}');
                out.push(decoded);
                let mut consumed = 1 + prefix + len;
                if digits[len..].starts_with(';') {
                    consumed += 1;
                }
                rest = &after[consumed..];
                continue;
            }
        } else if let Some((name, c)) = NAMED.iter().find(|(name, _)| after.starts_with(name)) {
            out.push(*c);
            rest = &after[name.len()..];
            continue;
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMES: &[&str] = &["http", "https", "mailto", "tel"];

    #[test]
    fn relative_and_allowed_urls_pass() {
        for url in ["/a/b", "a/b?c:d", "#x", "?q=a:b", "https://x.test/", "HTTPS://x", "mailto:a@b", "", "//cdn.test/x"]
        {
            assert!(url_allowed(url, false, SCHEMES), "{url}");
        }
    }

    #[test]
    fn dangerous_schemes_are_blocked() {
        for url in [
            "javascript:alert(1)",
            " JaVaScRiPt:alert(1)",
            "java\tscript:alert(1)",
            "java\nscript:alert(1)",
            "\u{1}javascript:alert(1)",
            "vbscript:x",
            "data:text/html,<script>",
            "file:///etc/passwd",
        ] {
            assert!(!url_allowed(url, false, SCHEMES), "{url:?}");
        }
    }

    #[test]
    fn srcset_checks_every_candidate() {
        assert!(url_allowed("a.png 1x, /b.png 2x", true, SCHEMES));
        assert!(!url_allowed("a.png 1x, javascript:x 2x", true, SCHEMES));
    }

    #[test]
    fn references_are_decoded_for_the_check() {
        assert_eq!(decode_for_url_check("jav&#x61;script&colon;"), "javascript:");
        assert_eq!(decode_for_url_check("&#106avascript:"), "javascript:");
        assert_eq!(decode_for_url_check("javascript&#0000000058;"), "javascript:");
        assert_eq!(decode_for_url_check("javascript&#x000000000003a"), "javascript:");
        assert_eq!(decode_for_url_check("&#0;&#x110000;&#xD800;&#99999999999;"), "\u{fffd}".repeat(4));
        assert_eq!(decode_for_url_check("a&amp;b &unknown; &"), "a&b &unknown; &");
    }
}
