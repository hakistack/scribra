//! The `date` builtins: strftime-like formatting (`%d %b %Y`) on top of
//! .NET date formats, parsing, and date arithmetic.
//!
//! The `date` object is copied for each render so `date.format` (the format
//! used when a date is written to the output) can be changed by templates.

use scribra_runtime::{Args, Context, DateTime, Object, ParamKind, Result, Span, Value};

use crate::culture::{self, Culture};
use crate::datefmt;
use crate::util::{Ns, f64_arg, fail, int_arg, opt, opt_str, req, req_nn, verify_len};

use ParamKind::{Double, Int, OptionalString as Str};

/// The default format of `date.to_string` and of dates written to output.
pub(crate) const DEFAULT_FORMAT: &str = "%d %b %Y";

const UNREPRESENTABLE: &str = "The added or subtracted value results in an un-representable DateTime.";

fn culture_arg(args: &Args, value: &Value) -> Result<&'static Culture> {
    match opt_str(value) {
        Some(name) => culture::find(name).map_err(|m| fail(args, m)),
        None => Ok(&culture::INVARIANT),
    }
}

/// Appends the strftime-like conversion of `c` directly into `out` (zero
/// intermediate `String` allocations for common specifiers). Returns `false`
/// if `c` is not a recognized specifier.
fn push_strftime_part(out: &mut String, date: DateTime, c: char, culture: &'static Culture) -> bool {
    use std::fmt::Write as _;
    let d = date;
    let push_2 = |out: &mut String, v: u32| {
        out.push(char::from(b'0' + (v / 10) as u8));
        out.push(char::from(b'0' + (v % 10) as u8));
    };
    let push_4 = |out: &mut String, v: i32| {
        let _ = write!(out, "{v:04}");
    };
    let dotnet = |out: &mut String, f: &str| {
        if let Ok(s) = datefmt::format(date, f, culture) {
            out.push_str(&s);
        }
    };
    match c {
        'a' => out.push_str(culture.abbr_days[d.day_of_week() as usize]),
        'A' => out.push_str(culture.days[d.day_of_week() as usize]),
        'b' | 'h' => out.push_str(culture.abbr_months[(d.month() - 1) as usize]),
        'B' => out.push_str(culture.months[(d.month() - 1) as usize]),
        'c' => dotnet(out, "ddd MMM dd HH:mm:ss yyyy"),
        'C' => push_2(out, (d.year() / 100) as u32),
        'd' => push_2(out, d.day()),
        'D' => {
            let sep = if culture.short_date.contains('.') { "." } else { "/" };
            push_2(out, d.month());
            out.push_str(sep);
            push_2(out, d.day());
            out.push_str(sep);
            push_2(out, (d.year() % 100) as u32);
        }
        'e' => {
            let _ = write!(out, "{:>2}", d.day());
        }
        'F' => {
            push_4(out, d.year());
            out.push('-');
            push_2(out, d.month());
            out.push('-');
            push_2(out, d.day());
        }
        'H' => push_2(out, d.hour()),
        'I' => {
            let h = d.hour() % 12;
            push_2(out, if h == 0 { 12 } else { h });
        }
        'j' => {
            let _ = write!(out, "{:03}", d.day_of_year());
        }
        'k' => {
            let _ = write!(out, "{:>2}", d.hour());
        }
        'l' => {
            let h = d.hour() % 12;
            let _ = write!(out, "{:>2}", if h == 0 { 12 } else { h });
        }
        'L' => {
            let _ = write!(out, "{:03}", d.millisecond());
        }
        'm' => push_2(out, d.month()),
        'M' => push_2(out, d.minute()),
        'n' => out.push('\n'),
        'N' => dotnet(out, "fffffff00"),
        'p' => out.push_str(if d.hour() < 12 { culture.am } else { culture.pm }),
        'P' => {
            let s = if d.hour() < 12 { culture.am } else { culture.pm };
            for ch in s.chars() {
                for low in ch.to_lowercase() {
                    out.push(low);
                }
            }
        }
        'r' => dotnet(out, "hh:mm:ss tt"),
        'R' => {
            push_2(out, d.hour());
            out.push(':');
            push_2(out, d.minute());
        }
        's' => {
            let _ = write!(out, "{}", d.unix_nanos().div_euclid(1_000_000_000));
        }
        'S' => push_2(out, d.second()),
        't' => out.push('\t'),
        'T' => {
            push_2(out, d.hour());
            out.push(':');
            push_2(out, d.minute());
            out.push(':');
            push_2(out, d.second());
        }
        'u' => {
            let w = d.day_of_week();
            let _ = write!(out, "{}", if w == 0 { 7 } else { w });
        }
        'U' => {
            let _ = write!(out, "{:02}", datefmt::week_of_year(d.date(), 0, false));
        }
        'v' => {
            let abbr = culture::INVARIANT.abbr_months[(d.month() - 1) as usize];
            let _ = write!(out, "{:>2}-", d.day());
            for ch in abbr.chars() {
                for up in ch.to_uppercase() {
                    out.push(up);
                }
            }
            let _ = write!(out, "-{:04}", d.year());
        }
        'V' => {
            let _ = write!(out, "{:02}", datefmt::week_of_year(d.date(), 1, true));
        }
        'W' => {
            let _ = write!(out, "{:02}", datefmt::week_of_year(d.date(), 1, false));
        }
        'w' => {
            let _ = write!(out, "{}", d.day_of_week());
        }
        'x' => dotnet(out, "d"),
        'X' => dotnet(out, "T"),
        'y' => push_2(out, (d.year() % 100) as u32),
        'Y' => push_4(out, d.year()),
        'Z' => out.push_str("+00:00"),
        '%' => out.push('%'),
        _ => return false,
    }
    true
}

/// The .NET pattern of a strftime conversion usable for parsing.
fn parse_pattern(c: char) -> Option<Option<&'static str>> {
    Some(match c {
        'a' => Some("ddd"),
        'A' => Some("dddd"),
        'b' | 'h' => Some("MMM"),
        'B' => Some("MMMM"),
        'c' => Some("ddd MMM dd HH:mm:ss yyyy"),
        'd' => Some("dd"),
        'D' => Some("MM/dd/yy"),
        'e' => Some("%d"),
        'F' => Some("yyyy-MM-dd"),
        'H' => Some("HH"),
        'I' => Some("hh"),
        'k' => Some("%H"),
        'l' => Some("%h"),
        'L' => Some("fff"),
        'm' => Some("MM"),
        'M' => Some("mm"),
        'N' => Some("fffffff00"),
        'p' | 'P' => Some("tt"),
        'r' => Some("hh:mm:ss tt"),
        'R' => Some("HH:mm"),
        'S' => Some("ss"),
        'T' => Some("HH:mm:ss"),
        'x' => Some("d"),
        'X' => Some("T"),
        'y' => Some("yy"),
        'Y' => Some("yyyy"),
        'Z' => Some("zzz"),
        'C' | 'j' | 'n' | 's' | 't' | 'u' | 'U' | 'v' | 'V' | 'W' | 'w' | '%' => None,
        _ => return None,
    })
}

/// Formats a date with a strftime-like pattern.
pub(crate) fn strftime(
    ctx: &Context<'_>,
    args: Option<&Args>,
    date: DateTime,
    pattern: &str,
    culture: &'static Culture,
) -> Result<String> {
    let mut culture = culture;
    let mut out = String::with_capacity(pattern.len().saturating_add(16));
    let limit = ctx.limits.limit_to_string as u64;
    let check = |len: usize| -> Result<()> {
        if limit > 0
            && len as u64 > limit
            && let Some(args) = args
        {
            verify_len(ctx, args, len as u64)?;
        }
        Ok(())
    };
    // UTF-16 length of `out[..counted]` (checking stays linear)
    let (mut units, mut counted) = (0usize, 0usize);
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c == '%'
            && let Some(f) = chars.next()
        {
            if f == 'g' {
                culture = &culture::INVARIANT;
                continue;
            }
            if !push_strftime_part(&mut out, date, f, culture) {
                out.push('%');
                out.push(f);
            }
        } else {
            out.push(c);
        }
        units += crate::util::utf16_len(&out[counted..]);
        counted = out.len();
        check(units)?;
    }
    Ok(out)
}

fn custom_parse_format(
    pattern: &str,
    culture: &'static Culture,
) -> std::result::Result<(String, &'static Culture), String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut culture = culture;
    let mut i = 0;
    while i + 1 < chars.len() {
        if chars[i] == '%' {
            i += 1;
            if chars[i] == 'g' {
                culture = &culture::INVARIANT;
                break;
            }
        }
        i += 1;
    }
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '%' && i + 1 < chars.len() {
            i += 1;
            let f = chars[i];
            if f == 'g' {
                i += 1;
                continue;
            }
            match parse_pattern(f) {
                Some(Some(p)) => out.push_str(&datefmt::expand_standard(p, culture)),
                Some(None) => {
                    return Err(format!(
                        "The pattern %{f} is not supported for the parse method (Parameter 'pattern')"
                    ));
                }
                None => {
                    out.push('%');
                    out.push(f);
                }
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    Ok((out, culture))
}

fn today(ctx: &mut Context<'_>, span: Span) -> DateTime {
    ctx.now(span).map(DateTime::date).unwrap_or(DateTime::MIN)
}

/// `ParseDateTime` of the reference engine: `None` for empty input, the
/// minimum date when the text cannot be parsed.
fn parse_date(
    ctx: &mut Context<'_>,
    args: &Args,
    text: Option<&str>,
    pattern: Option<&str>,
    culture: &'static Culture,
) -> Result<Option<DateTime>> {
    let Some(text) = text.filter(|t| !t.is_empty()) else { return Ok(None) };
    let parsed = match pattern {
        Some(p) => {
            let (format, culture) = custom_parse_format(p, culture).map_err(|m| fail(args, m))?;
            // A one-character format is a standard specifier; `TryParseExact`
            // throws for an unknown one instead of failing the parse.
            let mut chars = format.chars();
            if let (Some(c), None) = (chars.next(), chars.next())
                && !"dDfFgGmMoOrRsStTuUyY".contains(c)
            {
                return Err(fail(args, "Input string was not in a correct format."));
            }
            datefmt::parse_exact(text, &format, culture)
        }
        None => datefmt::parse(text, culture, today(ctx, args.span())),
    };
    Ok(Some(parsed.unwrap_or(DateTime::MIN)))
}

fn add_ticks(args: &Args, date: &Value, value: f64, ticks_per_unit: i64) -> Result<Value> {
    let Value::DateTime(d) = date else { return Ok(Value::Null) };
    if !value.is_finite() {
        return Err(fail(args, "Value to add was out of range. (Parameter 'value')"));
    }
    let integral = value.trunc();
    let fraction = value - integral;
    let ticks = (integral * ticks_per_unit as f64) + (fraction * ticks_per_unit as f64).trunc();
    if ticks.abs() >= 3.2e18 {
        return Err(fail(args, "Value to add was out of range. (Parameter 'value')"));
    }
    d.checked_add(scribra_runtime::TimeSpan::from_ticks(ticks as i64))
        .map(Value::DateTime)
        .ok_or_else(|| fail(args, format!("{UNREPRESENTABLE} (Parameter 'value')")))
}

/// The current `date.format` of a render.
fn current_format(ctx: &Context<'_>) -> String {
    if let Some(Value::Object(date)) = ctx.builtin("date")
        && let Some(Value::String(f)) = date.get("format")
    {
        return f.to_string();
    }
    DEFAULT_FORMAT.to_string()
}

pub(crate) fn namespace() -> Object {
    let ns = Ns::new("date");
    use scribra_runtime::time::{
        TICKS_PER_DAY, TICKS_PER_HOUR, TICKS_PER_MILLISECOND, TICKS_PER_MINUTE, TICKS_PER_SECOND,
    };
    ns.constant("default_format", Value::from(DEFAULT_FORMAT), true);
    ns.constant("format", Value::from(DEFAULT_FORMAT), false);
    ns.add("now", &[], |ctx, args| Ok(Value::DateTime(ctx.now(args.span())?)));
    ns.add("utc_now", &[], |ctx, args| Ok(Value::DateTime(ctx.now(args.span())?)));
    let unit = |name: &'static str, ticks: i64| {
        move |_: &mut Context<'_>, args: &mut Args| -> Result<Value> {
            let _ = name;
            add_ticks(args, &args.get(0).clone(), f64_arg(args.get(1)), ticks)
        }
    };
    let date_param = || req_nn("date", ParamKind::DateTime);
    ns.add("add_days", &[date_param(), req("days", Double)], unit("days", TICKS_PER_DAY));
    ns.add("add_hours", &[date_param(), req("hours", Double)], unit("hours", TICKS_PER_HOUR));
    ns.add("add_minutes", &[date_param(), req("minutes", Double)], unit("minutes", TICKS_PER_MINUTE));
    ns.add("add_seconds", &[date_param(), req("seconds", Double)], unit("seconds", TICKS_PER_SECOND));
    ns.add("add_milliseconds", &[date_param(), req("millis", Double)], unit("millis", TICKS_PER_MILLISECOND));
    ns.add("add_months", &[date_param(), req("months", Int)], |_, args| {
        let Value::DateTime(d) = args.get(0).clone() else { return Ok(Value::Null) };
        let months = int_arg(args.get(1));
        if !(-120_000..=120_000).contains(&months) {
            return Err(fail(args, "Months value must be between +/-120000. (Parameter 'months')"));
        }
        d.checked_add_months(months)
            .map(Value::DateTime)
            .ok_or_else(|| fail(args, format!("{UNREPRESENTABLE} (Parameter 'months')")))
    });
    ns.add("add_years", &[date_param(), req("years", Int)], |_, args| {
        let Value::DateTime(d) = args.get(0).clone() else { return Ok(Value::Null) };
        let years = int_arg(args.get(1));
        if !(-10_000..=10_000).contains(&years) {
            return Err(fail(args, "Years value must be between +/-10000. (Parameter 'years')"));
        }
        d.checked_add_months(years * 12)
            .map(Value::DateTime)
            .ok_or_else(|| fail(args, "Value to add was out of range. (Parameter 'years')"))
    });
    ns.add(
        "parse",
        &[req("text", Str), opt("pattern", Str, Value::Null), opt("culture", Str, Value::Null)],
        |ctx, args| {
            // Empty input returns before the culture is resolved.
            if opt_str(args.get(0)).is_none_or(str::is_empty) {
                return Ok(Value::Null);
            }
            let culture = culture_arg(args, args.get(2))?;
            Ok(parse_date(ctx, args, opt_str(args.get(0)), opt_str(args.get(1)), culture)?
                .map_or(Value::Null, Value::DateTime))
        },
    );
    ns.add(
        "parse_to_string",
        &[
            req("text", Str),
            opt("output_pattern", Str, Value::Null),
            opt("output_culture", Str, Value::Null),
            opt("input_pattern", Str, Value::Null),
            opt("input_culture", Str, Value::Null),
        ],
        |ctx, args| {
            if opt_str(args.get(0)).is_none_or(str::is_empty) {
                return Ok(Value::Null);
            }
            let input_culture = culture_arg(args, args.get(4))?;
            let Some(date) = parse_date(ctx, args, opt_str(args.get(0)), opt_str(args.get(3)), input_culture)? else {
                return Ok(Value::Null);
            };
            let output_culture = culture_arg(args, args.get(2))?;
            let pattern = opt_str(args.get(1)).unwrap_or(DEFAULT_FORMAT).to_string();
            Ok(Value::from(strftime(ctx, Some(args), date, &pattern, output_culture)?))
        },
    );
    ns.add(
        "to_string",
        &[req("date", ParamKind::DateTime), req("pattern", Str), opt("culture", Str, Value::Null)],
        |ctx, args| {
            let culture = culture_arg(args, args.get(2))?;
            let Some(pattern) = opt_str(args.get(1)) else {
                return Err(fail(args, "Value cannot be null. (Parameter 'pattern')"));
            };
            let Value::DateTime(date) = *args.get(0) else { return Ok(Value::Null) };
            let owned;
            let pattern = if pattern == "%g" {
                owned = format!("%g {}", current_format(ctx));
                owned.as_str()
            } else {
                pattern
            };
            Ok(Value::from(strftime(ctx, Some(args), date, pattern, culture)?))
        },
    );
    let object = ns.finish();
    object.set_member_readonly("format", false);
    object
}

/// Formats a date written to the output with the render's `date.format`.
pub(crate) fn format_for_output(ctx: &mut Context<'_>, date: DateTime) -> Result<String> {
    format_in_culture(ctx, date, &culture::INVARIANT)
}

/// [`format_for_output`] with the names of `culture`.
pub(crate) fn format_in_culture(ctx: &mut Context<'_>, date: DateTime, culture: &'static Culture) -> Result<String> {
    let format = current_format(ctx);
    strftime(ctx, None, date, &format, culture)
}
