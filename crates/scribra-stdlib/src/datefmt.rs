//! .NET date and time format strings (`DateTime.ToString(format, culture)`)
//! and date parsing (`DateTime.TryParse`, `TryParseExact`).
//!
//! Dates have no time zone: "local" time is the date as given, and
//! offsets (`Z`, `+02:00`) are converted to UTC. This is a documented
//! divergence (the reference engine converts to the machine's time zone).

use scribra_runtime::DateTime;

use crate::culture::Culture;

fn pad(value: i64, width: usize) -> String {
    format!("{value:0width$}")
}

/// The full pattern of a one-letter standard format.
fn standard_pattern(letter: char, culture: &Culture) -> Option<String> {
    let long_date = "dddd, dd MMMM yyyy";
    let short_time = culture.long_time.replace(":ss", "");
    Some(match letter {
        'd' => culture.short_date.to_string(),
        'D' => long_date.to_string(),
        'f' => format!("{long_date} {short_time}"),
        'F' => format!("{long_date} {}", culture.long_time),
        'g' => format!("{} {short_time}", culture.short_date),
        'G' => format!("{} {}", culture.short_date, culture.long_time),
        'M' | 'm' => "MMMM dd".to_string(),
        'O' | 'o' => "yyyy'-'MM'-'dd'T'HH':'mm':'ss'.'fffffffK".to_string(),
        'R' | 'r' => "ddd, dd MMM yyyy HH':'mm':'ss 'GMT'".to_string(),
        's' => "yyyy'-'MM'-'dd'T'HH':'mm':'ss".to_string(),
        't' => short_time,
        'T' => culture.long_time.to_string(),
        'u' => "yyyy'-'MM'-'dd HH':'mm':'ss'Z'".to_string(),
        'U' => format!("{long_date} {}", culture.long_time),
        'Y' | 'y' => "yyyy MMMM".to_string(),
        _ => return None,
    })
}

fn date_separator(culture: &Culture) -> &'static str {
    if culture.short_date.contains('.') { "." } else { "/" }
}

fn day_of_week(date: &DateTime) -> usize {
    date.day_of_week() as usize
}

/// Formats a date with a .NET format string.
pub(crate) fn format(date: DateTime, format: &str, culture: &'static Culture) -> Result<String, String> {
    let format = if format.is_empty() { "G" } else { format };
    let mut chars: Vec<char> = format.chars().collect();
    let invariant_upper = matches!(format, "R" | "r" | "O" | "o" | "s" | "u");
    if chars.len() == 1 {
        match standard_pattern(chars[0], culture) {
            Some(pattern) => chars = pattern.chars().collect(),
            None => return Err("Input string was not in a correct format.".to_string()),
        }
    }
    let culture = if invariant_upper { &crate::culture::INVARIANT } else { culture };
    let d = date;
    let mut out = String::new();
    let mut i = 0;
    let mut runs = crate::util::Runs::default();
    let ticks_fraction = i64::from(d.nanosecond() % 1_000_000_000) / 100;
    while i < chars.len() {
        let c = chars[i];
        let n = runs.len_at(&chars, i);
        match c {
            'd' => {
                match n {
                    1 => out.push_str(&d.day().to_string()),
                    2 => out.push_str(&pad(i64::from(d.day()), 2)),
                    3 => out.push_str(culture.abbr_days[day_of_week(&d)]),
                    _ => out.push_str(culture.days[day_of_week(&d)]),
                }
                i += n;
            }
            'f' | 'F' => {
                if n > 7 {
                    return Err("Input string was not in a correct format.".to_string());
                }
                let digits = pad(ticks_fraction, 7);
                let mut part = digits[..n].to_string();
                if c == 'F' {
                    part = part.trim_end_matches('0').to_string();
                    if part.is_empty() && out.ends_with('.') {
                        out.pop();
                    }
                }
                out.push_str(&part);
                i += n;
            }
            'g' => {
                out.push_str("A.D.");
                i += n;
            }
            'h' => {
                let h = d.hour() % 12;
                let h = if h == 0 { 12 } else { h };
                out.push_str(&if n == 1 { h.to_string() } else { pad(i64::from(h), 2) });
                i += n;
            }
            'H' => {
                out.push_str(&if n == 1 { d.hour().to_string() } else { pad(i64::from(d.hour()), 2) });
                i += n;
            }
            'K' => {
                // Dates are local times in a UTC zone (ADR 0013); the
                // default `DateTime` (a failed parse) has no kind.
                if date != DateTime::min_value() {
                    out.push_str("+00:00");
                }
                i += n;
            }
            'm' => {
                out.push_str(&if n == 1 { d.minute().to_string() } else { pad(i64::from(d.minute()), 2) });
                i += n;
            }
            'M' => {
                match n {
                    1 => out.push_str(&d.month().to_string()),
                    2 => out.push_str(&pad(i64::from(d.month()), 2)),
                    3 => out.push_str(culture.abbr_months[(d.month() - 1) as usize]),
                    _ => out.push_str(culture.months[(d.month() - 1) as usize]),
                }
                i += n;
            }
            's' => {
                out.push_str(&if n == 1 { d.second().to_string() } else { pad(i64::from(d.second()), 2) });
                i += n;
            }
            't' => {
                let designator = if d.hour() < 12 { culture.am } else { culture.pm };
                if n == 1 {
                    out.extend(designator.chars().next());
                } else {
                    out.push_str(designator);
                }
                i += n;
            }
            'y' => {
                let year = i64::from(d.year());
                match n {
                    1 => out.push_str(&(year % 100).to_string()),
                    2 => out.push_str(&pad(year % 100, 2)),
                    _ => out.push_str(&pad(year, n)),
                }
                i += n;
            }
            'z' => {
                out.push_str(match n {
                    1 => "+0",
                    2 => "+00",
                    _ => "+00:00",
                });
                i += n;
            }
            ':' => {
                out.push(':');
                i += 1;
            }
            '/' => {
                out.push_str(date_separator(culture));
                i += 1;
            }
            '\'' | '"' => {
                i += 1;
                while i < chars.len() && chars[i] != c {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        i += 1;
                    }
                    out.push(chars[i]);
                    i += 1;
                }
                i += 1;
            }
            '%' => {
                // A single custom specifier: format the next char alone.
                if i + 1 < chars.len() && chars[i + 1] != '%' {
                    let single = format_single(date, chars[i + 1], culture);
                    out.push_str(&single);
                    i += 2;
                } else {
                    return Err("Input string was not in a correct format.".to_string());
                }
            }
            '\\' => {
                if i + 1 < chars.len() {
                    out.push(chars[i + 1]);
                }
                i += 2;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    Ok(out)
}

fn format_single(date: DateTime, c: char, culture: &'static Culture) -> String {
    // Format a one-char custom pattern (escape the standard meaning).
    let pattern: String = [c, '\''].iter().collect::<String>() + "'";
    format(date, &pattern, culture).unwrap_or_default()
}

/// .NET `Calendar.GetWeekOfYear` with `FirstDay` / `FirstFourDayWeek`.
pub(crate) fn week_of_year(date: DateTime, first_day_of_week: i32, four_day: bool) -> i32 {
    let day_of_year = date.day_of_year() as i32 - 1;
    let day_of_week = date.day_of_week() as i32;
    let day_for_jan1 = day_of_week - (day_of_year % 7);
    if !four_day {
        let offset = (day_for_jan1 - first_day_of_week + 14) % 7;
        return (day_of_year + offset) / 7 + 1;
    }
    let mut offset = (first_day_of_week - day_for_jan1 + 14) % 7;
    if offset != 0 && offset >= 4 {
        offset -= 7;
    }
    let day = day_of_year - offset;
    if day >= 0 {
        return day / 7 + 1;
    }
    match date.checked_add_days(-i64::from(day_of_year + 1)) {
        Some(previous) => week_of_year(previous, first_day_of_week, true),
        None => 1,
    }
}

// ----------------------------------------------------------------------
// Parsing
// ----------------------------------------------------------------------

fn two_digit_year(y: i64) -> i64 {
    if y < 50 { 2000 + y } else { 1900 + y }
}

fn month_from_name(word: &str, culture: &Culture) -> Option<u32> {
    let lower = word.to_lowercase();
    let lower = lower.trim_end_matches('.');
    for (i, (full, abbr)) in culture.months.iter().zip(culture.abbr_months.iter()).enumerate() {
        if full.to_lowercase() == lower || abbr.to_lowercase().trim_end_matches('.') == lower {
            return Some(i as u32 + 1);
        }
    }
    if culture.name != crate::culture::INVARIANT.name {
        return month_from_name(word, &crate::culture::INVARIANT);
    }
    None
}

fn is_day_name(word: &str, culture: &Culture) -> bool {
    let lower = word.to_lowercase();
    let lower = lower.trim_end_matches('.');
    culture.days.iter().chain(culture.abbr_days.iter()).any(|d| d.to_lowercase().trim_end_matches('.') == lower)
        || crate::culture::INVARIANT
            .days
            .iter()
            .chain(crate::culture::INVARIANT.abbr_days.iter())
            .any(|d| d.to_lowercase() == lower)
}

#[derive(Debug)]
enum Tok {
    Num(i64, usize),
    Word(String),
    Sep(char),
}

fn tokenize(text: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let s: String = chars[start..i].iter().collect();
            out.push(Tok::Num(s.parse().unwrap_or(i64::MAX), i - start));
        } else if c.is_alphabetic() {
            let start = i;
            while i < chars.len() && (chars[i].is_alphabetic() || chars[i] == '.') {
                i += 1;
            }
            out.push(Tok::Word(chars[start..i].iter().collect()));
        } else {
            if !c.is_whitespace() {
                out.push(Tok::Sep(c));
            } else if !matches!(out.last(), Some(Tok::Sep(' '))) {
                out.push(Tok::Sep(' '));
            }
            i += 1;
        }
    }
    out
}

fn build(year: i64, month: i64, day: i64, h: i64, m: i64, s: i64, fraction_ticks: i64) -> Option<DateTime> {
    DateTime::from_parts(
        i32::try_from(year).ok()?,
        u32::try_from(month).ok()?,
        u32::try_from(day).ok()?,
        u32::try_from(h).ok()?,
        u32::try_from(m).ok()?,
        u32::try_from(s).ok()?,
        fraction_ticks,
    )
}

/// Applies a parsed UTC offset (minutes) to get UTC time.
fn apply_offset(date: DateTime, offset_minutes: Option<i64>) -> Option<DateTime> {
    match offset_minutes {
        Some(m) => date.checked_sub(scribra_runtime::TimeSpan::from_ticks(
            m.checked_mul(scribra_runtime::time::TICKS_PER_MINUTE)?,
        )),
        None => Some(date),
    }
}

/// Zero-allocation fast path for ISO-8601 dates: `YYYY-MM-DD`,
/// `YYYY-MM-DD HH:MM`, `YYYY-MM-DD HH:MM:SS`, `YYYY-MM-DDTHH:MM:SS` (with
/// optional trailing `Z`).
fn parse_iso_fast(text: &str) -> Option<DateTime> {
    let b = text.as_bytes();
    let len = b.len();
    if len < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let d4 = |s: &[u8]| -> Option<i64> {
        if s.iter().all(u8::is_ascii_digit) {
            Some(
                i64::from(s[0] - b'0') * 1000
                    + i64::from(s[1] - b'0') * 100
                    + i64::from(s[2] - b'0') * 10
                    + i64::from(s[3] - b'0'),
            )
        } else {
            None
        }
    };
    let d2 = |s: &[u8]| -> Option<i64> {
        if s[0].is_ascii_digit() && s[1].is_ascii_digit() {
            Some(i64::from(s[0] - b'0') * 10 + i64::from(s[1] - b'0'))
        } else {
            None
        }
    };
    let year = d4(&b[0..4])?;
    let month = d2(&b[5..7])?;
    let day = d2(&b[8..10])?;
    if len == 10 {
        return build(year, month, day, 0, 0, 0, 0);
    }
    if !matches!(b[10], b' ' | b'T' | b't') {
        return None;
    }
    let rest = if b[len - 1] == b'Z' || b[len - 1] == b'z' { &b[11..len - 1] } else { &b[11..] };
    let (h, m, s) = match rest.len() {
        5 if rest[2] == b':' => (d2(&rest[0..2])?, d2(&rest[3..5])?, 0),
        8 if rest[2] == b':' && rest[5] == b':' => (d2(&rest[0..2])?, d2(&rest[3..5])?, d2(&rest[6..8])?),
        _ => return None,
    };
    if h > 23 || m > 59 || s > 59 {
        return None;
    }
    build(year, month, day, h, m, s, 0)
}

/// `DateTime.TryParse` (approximation of the .NET heuristics).
pub(crate) fn parse(text: &str, culture: &Culture, today: DateTime) -> Option<DateTime> {
    let text = text.trim();
    // A date never starts with a sign (`-2.5` is not a date for .NET).
    if text.starts_with(['-', '+']) {
        return None;
    }
    if let Some(dt) = parse_iso_fast(text) {
        return Some(dt);
    }
    let tokens = tokenize(text);
    let mut numbers: Vec<(i64, usize)> = Vec::new();
    let mut time: Vec<i64> = Vec::new();
    let mut fraction: i64 = 0;
    let mut month_name: Option<u32> = None;
    let mut pm: Option<bool> = None;
    let mut offset: Option<i64> = None;
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            Tok::Num(v, len) => {
                let next_colon = matches!(tokens.get(i + 1), Some(Tok::Sep(':')));
                let prev_colon = i > 0 && matches!(tokens[i - 1], Tok::Sep(':'));
                let prev_sign = i > 0 && matches!(tokens[i - 1], Tok::Sep('+') | Tok::Sep('-'));
                if prev_sign && !time.is_empty() {
                    // Offset: +hh:mm or +hhmm.
                    let sign = if matches!(tokens[i - 1], Tok::Sep('-')) { -1 } else { 1 };
                    let (hours, mut minutes) = if *len == 4 { (v / 100, v % 100) } else { (*v, 0) };
                    if next_colon && let Some(Tok::Num(mm, _)) = tokens.get(i + 2) {
                        minutes = *mm;
                        i += 2;
                    }
                    // checked: an offset made of huge digit runs is not a date
                    offset = Some(hours.checked_mul(60)?.checked_add(minutes)?.checked_mul(sign)?);
                } else if next_colon || prev_colon {
                    time.push(*v);
                    if prev_colon
                        && matches!(tokens.get(i + 1), Some(Tok::Sep('.')))
                        && let Some(Tok::Num(f, flen)) = tokens.get(i + 2)
                    {
                        let digits = format!("{:0>width$}", f, width = *flen);
                        let padded = format!("{:0<7}", &digits[..digits.len().min(7)]);
                        fraction = padded.parse().unwrap_or(0);
                        i += 2;
                    }
                } else {
                    numbers.push((*v, *len));
                }
            }
            Tok::Word(w) => {
                let lower = w.to_lowercase();
                if lower == "t" {
                } else if lower == "z" || lower == "utc" || lower == "gmt" {
                    offset = Some(0);
                } else if lower == "am" || lower == culture.am.to_lowercase() {
                    pm = Some(false);
                } else if lower == "pm" || lower == culture.pm.to_lowercase() {
                    pm = Some(true);
                } else if let Some(m) = month_from_name(w, culture) {
                    month_name = Some(m);
                } else if lower.starts_with('t') && lower.len() > 1 && lower[1..].chars().all(|c| c.is_ascii_digit()) {
                } else if !is_day_name(w, culture) {
                    return None;
                }
            }
            Tok::Sep(_) => {}
        }
        i += 1;
    }
    let (mut h, mut m, mut s) = match time.as_slice() {
        [] => (0, 0, 0),
        [h, m] => (*h, *m, 0),
        [h, m, s] => (*h, *m, *s),
        _ => return None,
    };
    if let Some(is_pm) = pm {
        if h > 12 {
            return None;
        }
        if is_pm && h < 12 {
            h += 12;
        } else if !is_pm && h == 12 {
            h = 0;
        }
    }
    if s > 59 || m > 59 || h > 23 {
        return None;
    }
    let year_of = |(v, len): (i64, usize)| if len <= 2 { two_digit_year(v) } else { v };
    let day_first = culture.short_date.starts_with('d');
    let (year, month, day) = match (month_name, numbers.as_slice()) {
        (Some(mo), []) => (i64::from(today.year()), i64::from(mo), 1),
        (Some(mo), [a]) => {
            if a.1 >= 3 || a.0 > 31 {
                (a.0, i64::from(mo), 1)
            } else {
                (i64::from(today.year()), i64::from(mo), a.0)
            }
        }
        (Some(mo), [a, b]) => {
            if a.1 >= 3 || a.0 > 31 {
                (a.0, i64::from(mo), b.0)
            } else {
                (year_of(*b), i64::from(mo), a.0)
            }
        }
        (None, []) if !time.is_empty() => (i64::from(today.year()), i64::from(today.month()), i64::from(today.day())),
        (None, [a, b]) => {
            if a.1 >= 3 {
                (a.0, b.0, 1)
            } else if day_first {
                (i64::from(today.year()), b.0, a.0)
            } else {
                (i64::from(today.year()), a.0, b.0)
            }
        }
        (None, [a, b, c]) => {
            if a.1 >= 3 {
                (a.0, b.0, c.0)
            } else if day_first {
                (year_of(*c), b.0, a.0)
            } else {
                (year_of(*c), a.0, b.0)
            }
        }
        _ => return None,
    };
    let _ = &mut s;
    let _ = &mut m;
    apply_offset(build(year, month, day, h, m, s, fraction)?, offset)
}

/// `DateTime.TryParseExact` with a .NET custom format.
pub(crate) fn parse_exact(text: &str, format: &str, culture: &Culture) -> Option<DateTime> {
    let fmt: Vec<char> = format.chars().collect();
    let input: Vec<char> = text.chars().collect();
    let mut pos = 0usize;
    let (mut year, mut month, mut day) = (1i64, 1i64, 1i64);
    let (mut hour, mut minute, mut second, mut fraction) = (0i64, 0i64, 0i64, 0i64);
    let mut pm: Option<bool> = None;
    let mut offset: Option<i64> = None;
    let read_digits = |pos: &mut usize, min: usize, max: usize| -> Option<(i64, usize)> {
        let start = *pos;
        while *pos < input.len() && *pos - start < max && input[*pos].is_ascii_digit() {
            *pos += 1;
        }
        let len = *pos - start;
        if len < min {
            return None;
        }
        input[start..*pos].iter().collect::<String>().parse().ok().map(|v| (v, len))
    };
    let read_word = |pos: &mut usize| -> String {
        let start = *pos;
        while *pos < input.len() && (input[*pos].is_alphabetic() || input[*pos] == '.') {
            *pos += 1;
        }
        input[start..*pos].iter().collect()
    };
    let mut runs = crate::util::Runs::default();
    let mut i = 0;
    while i < fmt.len() {
        let c = fmt[i];
        let n = runs.len_at(&fmt, i);
        match c {
            'd' => {
                if n <= 2 {
                    day = read_digits(&mut pos, n, 2)?.0;
                } else {
                    let word = read_word(&mut pos);
                    if !is_day_name(&word, culture) {
                        return None;
                    }
                }
                i += n;
            }
            'M' => {
                if n <= 2 {
                    month = read_digits(&mut pos, n, 2)?.0;
                } else {
                    month = i64::from(month_from_name(&read_word(&mut pos), culture)?);
                }
                i += n;
            }
            'y' => {
                let (v, len) =
                    read_digits(&mut pos, if n == 1 { 1 } else { n.min(4) }, if n <= 2 { 2 } else { n.max(4) })?;
                year = if n <= 2 && len <= 2 { two_digit_year(v) } else { v };
                i += n;
            }
            'H' | 'h' => {
                hour = read_digits(&mut pos, n.min(2), 2)?.0;
                i += n;
            }
            'm' => {
                minute = read_digits(&mut pos, n.min(2), 2)?.0;
                i += n;
            }
            's' => {
                second = read_digits(&mut pos, n.min(2), 2)?.0;
                i += n;
            }
            'f' | 'F' => {
                let (v, len) = read_digits(&mut pos, if c == 'f' { n } else { 0 }, n)?;
                fraction = v * 10i64.pow(7 - len.min(7) as u32);
                i += n;
            }
            't' => {
                let word = read_word(&mut pos).to_lowercase();
                if word.starts_with('a') || word == culture.am.to_lowercase() {
                    pm = Some(false);
                } else if word.starts_with('p') || word == culture.pm.to_lowercase() {
                    pm = Some(true);
                } else {
                    return None;
                }
                i += n;
            }
            'z' => {
                let sign = match input.get(pos) {
                    Some('+') => 1,
                    Some('-') => -1,
                    _ => return None,
                };
                pos += 1;
                let h = read_digits(&mut pos, 1, 2)?.0;
                let mut mm = 0;
                if n >= 3 {
                    if input.get(pos) != Some(&':') {
                        return None;
                    }
                    pos += 1;
                    mm = read_digits(&mut pos, 2, 2)?.0;
                }
                offset = Some(sign * (h * 60 + mm));
                i += n;
            }
            'K' => {
                if input.get(pos) == Some(&'Z') {
                    pos += 1;
                    offset = Some(0);
                }
                i += n;
            }
            '\'' | '"' => {
                i += 1;
                while i < fmt.len() && fmt[i] != c {
                    if input.get(pos) != Some(&fmt[i]) {
                        return None;
                    }
                    pos += 1;
                    i += 1;
                }
                i += 1;
            }
            '\\' => {
                if input.get(pos) != fmt.get(i + 1) {
                    return None;
                }
                pos += 1;
                i += 2;
            }
            '%' => {
                i += 1;
            }
            '/' => {
                let sep = date_separator(culture);
                let sc: Vec<char> = sep.chars().collect();
                if input.get(pos..pos + sc.len()) != Some(&sc[..]) {
                    return None;
                }
                pos += sc.len();
                i += 1;
            }
            other => {
                if other.is_whitespace() {
                    if !input.get(pos).is_some_and(|c| c.is_whitespace()) {
                        return None;
                    }
                    pos += 1;
                } else {
                    if input.get(pos) != Some(&other) {
                        return None;
                    }
                    pos += 1;
                }
                i += 1;
            }
        }
    }
    if pos != input.len() {
        return None;
    }
    if let Some(is_pm) = pm {
        if hour > 12 {
            return None;
        }
        if is_pm && hour < 12 {
            hour += 12;
        } else if !is_pm && hour == 12 {
            hour = 0;
        }
    }
    apply_offset(build(year, month, day, hour, minute, second, fraction)?, offset)
}

/// Expands a culture-dependent standard format used inside a parse pattern.
pub(crate) fn expand_standard(format: &str, culture: &Culture) -> String {
    match format {
        "d" => culture.short_date.to_string(),
        "T" => culture.long_time.to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::culture::INVARIANT;

    fn date(text: &str) -> DateTime {
        parse(text, &INVARIANT, DateTime::from_ymd(2020, 1, 1).unwrap()).unwrap()
    }

    #[test]
    fn parses_common_forms() {
        assert_eq!(date("2016/01/05").to_iso_string(), "2016-01-05T00:00:00");
        assert_eq!(date("01/05/2016 21:22:23").to_iso_string(), "2016-01-05T21:22:23");
        assert_eq!(date("March 14, 2016").to_iso_string(), "2016-03-14T00:00:00");
        assert_eq!(date("05 January 2016").to_iso_string(), "2016-01-05T00:00:00");
        assert_eq!(date("2016-01-05T10:00:00Z").to_iso_string(), "2016-01-05T10:00:00");
        assert_eq!(date("2016/01/05 21:22:23.024").to_iso_string(), "2016-01-05T21:22:23.024");
    }

    #[test]
    fn formats_custom() {
        let d = date("2016/01/05 21:22:23.024");
        assert_eq!(format(d, "ddd MMM dd HH:mm:ss yyyy", &INVARIANT).unwrap(), "Tue Jan 05 21:22:23 2016");
        assert_eq!(format(d, "hh:mm:ss tt", &INVARIANT).unwrap(), "09:22:23 PM");
        assert_eq!(format(d, "%d", &INVARIANT).unwrap(), "5");
        assert_eq!(format(d, "d", &INVARIANT).unwrap(), "01/05/2016");
        assert_eq!(format(d, "fffffff00", &INVARIANT).unwrap(), "024000000");
    }
}
