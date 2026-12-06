//! The `timespan` builtins.

use scribra_runtime::{Args, Object, ParamKind, Result, TimeSpan, Value};

use crate::util::{Ns, f64_arg, fail, req, req_nn, str_or_empty};

const OVERFLOW: &str = "TimeSpan overflowed because the duration is too long.";

fn from_units(args: &Args, value: f64, ticks_per_unit: f64) -> Result<Value> {
    if value.is_nan() {
        return Err(fail(args, "TimeSpan does not accept floating point Not-a-Number values."));
    }
    let ticks = value * ticks_per_unit;
    if !ticks.is_finite() || ticks >= i64::MAX as f64 || ticks <= i64::MIN as f64 {
        return Err(fail(args, OVERFLOW));
    }
    Ok(Value::TimeSpan(TimeSpan::from_ticks(ticks.round() as i64)))
}

/// .NET `TimeSpan.Parse` (invariant, `[-][d.]hh:mm[:ss[.fffffff]]` or `d`).
pub(crate) fn parse(text: &str) -> Option<TimeSpan> {
    let t = text.trim();
    let (negative, body) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t),
    };
    if body.is_empty() {
        return None;
    }
    let number = |s: &str| -> Option<i64> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) { None } else { s.parse().ok() }
    };
    let ticks: i128 = if !body.contains(':') {
        i128::from(number(body)?) * i128::from(scribra_runtime::time::TICKS_PER_DAY)
    } else {
        let (days, time) = match body.split_once('.') {
            Some((d, rest)) if rest.contains(':') && !d.contains(':') => (number(d)?, rest),
            _ => (0, body),
        };
        let (time, fraction) = match time.rsplit_once('.') {
            Some((t, f)) if t.matches(':').count() == 2 => (t, Some(f)),
            _ => (time, None),
        };
        let parts: Vec<&str> = time.split(':').collect();
        if parts.len() < 2 || parts.len() > 3 {
            return None;
        }
        let hours = number(parts[0])?;
        let minutes = number(parts[1])?;
        let seconds = if parts.len() == 3 { number(parts[2])? } else { 0 };
        if hours > 23 || minutes > 59 || seconds > 59 {
            return None;
        }
        let mut fraction_ticks = 0i64;
        if let Some(f) = fraction {
            if f.is_empty() || f.len() > 7 || !f.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let padded = format!("{f:0<7}");
            fraction_ticks = padded.parse().ok()?;
        }
        i128::from(days) * i128::from(scribra_runtime::time::TICKS_PER_DAY)
            + i128::from(hours) * i128::from(scribra_runtime::time::TICKS_PER_HOUR)
            + i128::from(minutes) * i128::from(scribra_runtime::time::TICKS_PER_MINUTE)
            + i128::from(seconds) * i128::from(scribra_runtime::time::TICKS_PER_SECOND)
            + i128::from(fraction_ticks)
    };
    let ticks = if negative { -ticks } else { ticks };
    i64::try_from(ticks).ok().map(TimeSpan::from_ticks)
}

pub(crate) fn namespace() -> Object {
    let ns = Ns::new("timespan");
    use ParamKind::Double;
    ns.constant("zero", Value::TimeSpan(TimeSpan::from_ticks(0)), true);
    ns.add("from_days", &[req("days", Double)], |_, args| {
        from_units(args, f64_arg(args.get(0)), scribra_runtime::time::TICKS_PER_DAY as f64)
    });
    ns.add("from_hours", &[req("hours", Double)], |_, args| {
        from_units(args, f64_arg(args.get(0)), scribra_runtime::time::TICKS_PER_HOUR as f64)
    });
    ns.add("from_minutes", &[req("minutes", Double)], |_, args| {
        from_units(args, f64_arg(args.get(0)), scribra_runtime::time::TICKS_PER_MINUTE as f64)
    });
    ns.add("from_seconds", &[req("seconds", Double)], |_, args| {
        from_units(args, f64_arg(args.get(0)), scribra_runtime::time::TICKS_PER_SECOND as f64)
    });
    ns.add("from_milliseconds", &[req("millis", Double)], |_, args| {
        from_units(args, f64_arg(args.get(0)), scribra_runtime::time::TICKS_PER_MILLISECOND as f64)
    });
    ns.add("parse", &[req_nn("text", ParamKind::OptionalString)], |_, args| {
        let text = str_or_empty(args.get(0));
        parse(text)
            .map(Value::TimeSpan)
            .ok_or_else(|| fail(args, "String '".to_string() + text + "' was not recognized as a valid TimeSpan."))
    });
    ns.finish()
}
