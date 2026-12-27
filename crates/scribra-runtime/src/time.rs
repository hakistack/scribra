//! Date and duration values modeled on .NET `DateTime` and `TimeSpan`.

use std::fmt;

/// The `day_of_week` or `kind` of a date: .NET `DayOfWeek` and
/// `DateTimeKind`, a named number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DateEnum {
    /// The day of the week.
    DayOfWeek(DayOfWeek),
    /// How a date relates to a time zone.
    Kind(DateKind),
}

/// A day of the week, numbered from `Sunday` (0) like .NET `DayOfWeek`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[expect(missing_docs)]
pub enum DayOfWeek {
    Sunday,
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
}

/// .NET `DateTimeKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DateKind {
    /// Neither local nor UTC: the default date.
    Unspecified,
    /// UTC.
    Utc,
    /// Local time: every other date.
    Local,
}

impl DateEnum {
    /// The number of the member.
    pub fn number(self) -> i32 {
        match self {
            DateEnum::DayOfWeek(day) => day as i32,
            DateEnum::Kind(kind) => kind as i32,
        }
    }

    /// The name of the .NET type.
    pub(crate) fn clr_type_name(self) -> &'static str {
        match self {
            DateEnum::DayOfWeek(_) => "System.DayOfWeek",
            DateEnum::Kind(_) => "System.DateTimeKind",
        }
    }

    /// The names of the members of its type, in number order.
    pub fn names(self) -> &'static [&'static str] {
        match self {
            DateEnum::DayOfWeek(_) => &["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"],
            DateEnum::Kind(_) => &["Unspecified", "Utc", "Local"],
        }
    }

    /// The name of the member, as it prints.
    pub fn name(self) -> &'static str {
        self.names()[self.number() as usize]
    }
}

/// Number of 100 ns ticks per unit.
pub const TICKS_PER_MILLISECOND: i64 = 10_000;
/// Ticks per second.
pub const TICKS_PER_SECOND: i64 = 10_000_000;
/// Ticks per minute.
pub const TICKS_PER_MINUTE: i64 = 60 * TICKS_PER_SECOND;
/// Ticks per hour.
pub const TICKS_PER_HOUR: i64 = 60 * TICKS_PER_MINUTE;
/// Ticks per day.
pub const TICKS_PER_DAY: i64 = 24 * TICKS_PER_HOUR;

/// A duration with 100 ns resolution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeSpan {
    /// Signed number of 100 ns ticks.
    pub ticks: i64,
}

impl TimeSpan {
    /// Zero.
    pub const ZERO: TimeSpan = TimeSpan { ticks: 0 };

    /// From ticks.
    pub const fn from_ticks(ticks: i64) -> Self {
        Self { ticks }
    }

    /// From a (possibly fractional) number of units, rounded to the nearest
    /// tick (modern .NET keeps full tick precision in `TimeSpan.FromX`).
    pub fn from_f64(value: f64, ticks_per_unit: i64) -> Option<Self> {
        let ticks = value * ticks_per_unit as f64;
        if !ticks.is_finite() || ticks > i64::MAX as f64 || ticks < i64::MIN as f64 {
            return None;
        }
        Some(Self { ticks: ticks.round() as i64 })
    }

    /// Whole days.
    pub fn days(self) -> i64 {
        self.ticks / TICKS_PER_DAY
    }
    /// Hours component (0..23, signed).
    pub fn hours(self) -> i64 {
        (self.ticks / TICKS_PER_HOUR) % 24
    }
    /// Minutes component.
    pub fn minutes(self) -> i64 {
        (self.ticks / TICKS_PER_MINUTE) % 60
    }
    /// Seconds component.
    pub fn seconds(self) -> i64 {
        (self.ticks / TICKS_PER_SECOND) % 60
    }
    /// Milliseconds component.
    pub fn milliseconds(self) -> i64 {
        (self.ticks / TICKS_PER_MILLISECOND) % 1000
    }
    /// Total days.
    pub fn total_days(self) -> f64 {
        self.ticks as f64 / TICKS_PER_DAY as f64
    }
    /// Total hours.
    pub fn total_hours(self) -> f64 {
        self.ticks as f64 / TICKS_PER_HOUR as f64
    }
    /// Total minutes.
    pub fn total_minutes(self) -> f64 {
        self.ticks as f64 / TICKS_PER_MINUTE as f64
    }
    /// Total seconds.
    pub fn total_seconds(self) -> f64 {
        self.ticks as f64 / TICKS_PER_SECOND as f64
    }
    /// Total milliseconds.
    pub fn total_milliseconds(self) -> f64 {
        self.ticks as f64 / TICKS_PER_MILLISECOND as f64
    }

    /// Checked addition.
    pub fn checked_add(self, other: TimeSpan) -> Option<TimeSpan> {
        self.ticks.checked_add(other.ticks).map(TimeSpan::from_ticks)
    }

    /// Checked subtraction.
    pub fn checked_sub(self, other: TimeSpan) -> Option<TimeSpan> {
        self.ticks.checked_sub(other.ticks).map(TimeSpan::from_ticks)
    }
}

impl fmt::Display for TimeSpan {
    /// .NET constant ("c") format: `[-][d.]hh:mm:ss[.fffffff]`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let negative = self.ticks < 0;
        let ticks = self.ticks.unsigned_abs();
        let tpd = TICKS_PER_DAY as u64;
        let days = ticks / tpd;
        let rem = ticks % tpd;
        let hours = rem / TICKS_PER_HOUR as u64;
        let minutes = (rem / TICKS_PER_MINUTE as u64) % 60;
        let seconds = (rem / TICKS_PER_SECOND as u64) % 60;
        let fraction = rem % TICKS_PER_SECOND as u64;
        if negative {
            f.write_str("-")?;
        }
        if days > 0 {
            write!(f, "{days}.")?;
        }
        write!(f, "{hours:02}:{minutes:02}:{seconds:02}")?;
        if fraction > 0 {
            write!(f, ".{fraction:07}")?;
        }
        Ok(())
    }
}

/// Ticks in 400 Gregorian years (146 097 days).
const DAYS_PER_400_YEARS: i64 = 146_097;

/// Days from 0001-01-01 to 9999-12-31 inclusive.
const DAYS_TO_10000: i64 = 3_652_059;

/// A calendar date and time without time zone, with 100 ns resolution,
/// limited to the .NET range (0001-01-01 to 9999-12-31 23:59:59.9999999).
///
/// Like .NET `DateTime`, the value is a count of 100 ns ticks since
/// 0001-01-01T00:00:00 in the proleptic Gregorian calendar; calendar fields
/// are computed from it (see ADR 0017).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateTime {
    ticks: i64,
}

/// Whether `year` is a Gregorian leap year.
pub const fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// Days in `month` (1-12) of `year`; `0` for an invalid month.
pub const fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days from 0001-01-01 to the given date (which must be valid).
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    const CUMULATIVE: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let y = i64::from(year) - 1;
    let mut days = y * 365 + y / 4 - y / 100 + y / 400 + CUMULATIVE[(month - 1) as usize] + i64::from(day) - 1;
    if month > 2 && is_leap_year(year) {
        days += 1;
    }
    days
}

/// The `(year, month, day)` of a day number counted from 0001-01-01.
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let n400 = days / DAYS_PER_400_YEARS;
    let mut rem = days % DAYS_PER_400_YEARS;
    // 100-year cycles have 36 524 days, except the last of each 400 years.
    let n100 = (rem / 36_524).min(3);
    rem -= n100 * 36_524;
    let n4 = rem / 1_461;
    rem -= n4 * 1_461;
    // Likewise the fourth year of a 4-year cycle is the leap year.
    let n1 = (rem / 365).min(3);
    rem -= n1 * 365;
    let year = (n400 * 400 + n100 * 100 + n4 * 4 + n1 + 1) as i32;
    let mut month = 1;
    let mut day_of_year = rem as u32;
    while day_of_year >= days_in_month(year, month) {
        day_of_year -= days_in_month(year, month);
        month += 1;
    }
    (year, month, day_of_year + 1)
}

impl DateTime {
    /// The .NET `DateTime.MinValue` (0001-01-01T00:00:00).
    pub const MIN: DateTime = DateTime { ticks: 0 };

    /// The .NET `DateTime.MaxValue` (9999-12-31T23:59:59.9999999).
    pub const MAX: DateTime = DateTime { ticks: DAYS_TO_10000 * TICKS_PER_DAY - 1 };

    /// The .NET `DateTime.MinValue`.
    pub fn min_value() -> DateTime {
        DateTime::MIN
    }

    /// Creates a value from .NET ticks, if in range.
    pub const fn from_ticks(ticks: i64) -> Option<DateTime> {
        if ticks >= 0 && ticks <= DateTime::MAX.ticks { Some(DateTime { ticks }) } else { None }
    }

    /// The .NET `Ticks`: 100 ns intervals since 0001-01-01T00:00:00.
    pub const fn ticks(self) -> i64 {
        self.ticks
    }

    /// Creates a date at midnight.
    pub fn from_ymd(year: i32, month: u32, day: u32) -> Option<DateTime> {
        DateTime::from_parts(year, month, day, 0, 0, 0, 0)
    }

    /// Creates a date and time; `fraction` is the sub-second part in ticks
    /// (0 to 9 999 999).
    pub fn from_parts(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
        fraction: i64,
    ) -> Option<DateTime> {
        if !(1..=9999).contains(&year)
            || !(1..=12).contains(&month)
            || day == 0
            || day > days_in_month(year, month)
            || hour > 23
            || minute > 59
            || second > 59
            || !(0..TICKS_PER_SECOND).contains(&fraction)
        {
            return None;
        }
        let ticks = days_from_civil(year, month, day) * TICKS_PER_DAY
            + i64::from(hour) * TICKS_PER_HOUR
            + i64::from(minute) * TICKS_PER_MINUTE
            + i64::from(second) * TICKS_PER_SECOND
            + fraction;
        DateTime::from_ticks(ticks)
    }

    /// Converts a Unix time (seconds and nanoseconds since 1970-01-01).
    pub fn from_unix(seconds: i64, nanos: u32) -> Option<DateTime> {
        const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
        let ticks = seconds.checked_mul(TICKS_PER_SECOND)?.checked_add(i64::from(nanos / 100))?;
        DateTime::from_ticks(ticks.checked_add(UNIX_EPOCH_TICKS)?)
    }

    /// Nanoseconds since the Unix epoch (negative before 1970).
    pub fn unix_nanos(self) -> i128 {
        const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
        i128::from(self.ticks - UNIX_EPOCH_TICKS) * 100
    }

    /// Adds a duration.
    pub fn checked_add(self, span: TimeSpan) -> Option<DateTime> {
        DateTime::from_ticks(self.ticks.checked_add(span.ticks)?)
    }

    /// Subtracts a duration.
    pub fn checked_sub(self, span: TimeSpan) -> Option<DateTime> {
        DateTime::from_ticks(self.ticks.checked_sub(span.ticks)?)
    }

    /// Adds whole days.
    pub fn checked_add_days(self, days: i64) -> Option<DateTime> {
        self.checked_add(TimeSpan::from_ticks(days.checked_mul(TICKS_PER_DAY)?))
    }

    /// Adds calendar months like .NET `AddMonths`: the day is clamped to
    /// the last day of the resulting month.
    pub fn checked_add_months(self, months: i64) -> Option<DateTime> {
        let (year, month, day) = self.ymd();
        let index = i64::from(year) * 12 + i64::from(month) - 1 + months;
        let year = i32::try_from(index.div_euclid(12)).ok()?;
        let month = (index.rem_euclid(12) + 1) as u32;
        if !(1..=9999).contains(&year) {
            return None;
        }
        let day = day.min(days_in_month(year, month));
        let date = DateTime::from_ymd(year, month, day)?;
        DateTime::from_ticks(date.ticks + self.ticks % TICKS_PER_DAY)
    }

    /// The duration between two dates.
    pub fn difference(self, other: DateTime) -> TimeSpan {
        TimeSpan::from_ticks(self.ticks - other.ticks)
    }

    /// The date part (midnight of the same day).
    pub fn date(self) -> DateTime {
        DateTime { ticks: self.ticks - self.ticks % TICKS_PER_DAY }
    }

    /// The time elapsed since midnight.
    pub fn time_of_day(self) -> TimeSpan {
        TimeSpan::from_ticks(self.ticks % TICKS_PER_DAY)
    }

    fn ymd(self) -> (i32, u32, u32) {
        civil_from_days(self.ticks / TICKS_PER_DAY)
    }

    /// Year (1-9999).
    pub fn year(self) -> i32 {
        self.ymd().0
    }
    /// Month (1-12).
    pub fn month(self) -> u32 {
        self.ymd().1
    }
    /// Day of month (1-31).
    pub fn day(self) -> u32 {
        self.ymd().2
    }
    /// Hour (0-23).
    pub fn hour(self) -> u32 {
        ((self.ticks / TICKS_PER_HOUR) % 24) as u32
    }
    /// Minute (0-59).
    pub fn minute(self) -> u32 {
        ((self.ticks / TICKS_PER_MINUTE) % 60) as u32
    }
    /// Second (0-59).
    pub fn second(self) -> u32 {
        ((self.ticks / TICKS_PER_SECOND) % 60) as u32
    }
    /// Sub-second part in ticks (0 to 9 999 999).
    pub fn fraction_ticks(self) -> i64 {
        self.ticks % TICKS_PER_SECOND
    }
    /// Millisecond (0-999).
    pub fn millisecond(self) -> u32 {
        (self.fraction_ticks() / TICKS_PER_MILLISECOND) as u32
    }
    /// Sub-second part in nanoseconds (multiples of 100).
    pub fn nanosecond(self) -> u32 {
        (self.fraction_ticks() * 100) as u32
    }
    /// Day of year (1-366).
    pub fn day_of_year(self) -> u32 {
        let (year, _, _) = self.ymd();
        (self.ticks / TICKS_PER_DAY - days_from_civil(year, 1, 1)) as u32 + 1
    }
    /// Day of week, `0` = Sunday (.NET `DayOfWeek`).
    pub fn day_of_week(self) -> u32 {
        self.weekday() as u32
    }

    /// Day of the week.
    pub fn weekday(self) -> DayOfWeek {
        use DayOfWeek::*;
        // 0001-01-01 was a Monday.
        const DAYS: [DayOfWeek; 7] = [Monday, Tuesday, Wednesday, Thursday, Friday, Saturday, Sunday];
        DAYS[(self.ticks / TICKS_PER_DAY % 7) as usize]
    }

    /// ISO 8601 text `yyyy-MM-ddTHH:mm:ss[.fffffff]`, with the fraction's
    /// trailing zeros removed (the form System.Text.Json writes).
    pub fn to_iso_string(self) -> String {
        let mut out = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            self.year(),
            self.month(),
            self.day(),
            self.hour(),
            self.minute(),
            self.second()
        );
        let fraction = self.fraction_ticks();
        if fraction != 0 {
            let digits = format!("{fraction:07}");
            out.push('.');
            out.push_str(digits.trim_end_matches('0'));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip_matches_a_day_by_day_walk() {
        let (mut year, mut month, mut day) = (1, 1, 1);
        // Walk every day up to year 2500 plus the end of the range.
        for days in (0..913_000).chain(DAYS_TO_10000 - 800..DAYS_TO_10000) {
            if days == DAYS_TO_10000 - 800 {
                (year, month, day) = civil_from_days(days);
            }
            assert_eq!(civil_from_days(days), (year, month, day), "day {days}");
            assert_eq!(days_from_civil(year, month, day), days);
            day += 1;
            if day > days_in_month(year, month) {
                day = 1;
                month += 1;
                if month > 12 {
                    month = 1;
                    year += 1;
                }
            }
        }
    }

    #[test]
    fn fields_and_arithmetic_match_dotnet() {
        let d = DateTime::from_parts(2016, 1, 5, 21, 22, 23, 240_000).unwrap();
        assert_eq!(DateTime::from_ticks(d.ticks() + 1).unwrap().to_iso_string(), "2016-01-05T21:22:23.0240001");
        assert_eq!(d.ticks(), 635_876_257_430_240_000); // Python: (datetime(2016,1,5,21,22,23,24000) - datetime(1,1,1)) in ticks
        assert_eq!((d.year(), d.month(), d.day(), d.hour(), d.minute(), d.second()), (2016, 1, 5, 21, 22, 23));
        assert_eq!((d.millisecond(), d.day_of_year(), d.day_of_week()), (24, 5, 2));
        assert_eq!(d.to_iso_string(), "2016-01-05T21:22:23.024");
        let jan31 = DateTime::from_ymd(2020, 1, 31).unwrap();
        assert_eq!(jan31.checked_add_months(1), DateTime::from_ymd(2020, 2, 29));
        assert_eq!(jan31.checked_add_months(-11), DateTime::from_ymd(2019, 2, 28));
        assert_eq!(DateTime::MAX.checked_add_days(1), None);
        assert_eq!(DateTime::MIN.checked_add_months(-1), None);
        assert_eq!(DateTime::from_unix(0, 0).unwrap(), DateTime::from_ymd(1970, 1, 1).unwrap());
        assert_eq!(DateTime::from_ymd(2024, 2, 30), None);
    }
}
