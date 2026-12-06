# 0017. In-house calendar: `DateTime` as .NET ticks, no chrono

- Status: Accepted (supersedes the `DateTime` representation in [0013](0013-dates-times-and-cultures.md))
- Date: 2026-12-06

## Context

ADR 0013 based `scribra-runtime::time::DateTime` on `chrono::NaiveDateTime`,
and exposed it as a public tuple field (`DateTime(pub NaiveDateTime)`).

`cargo deny check advisories` then reported **RUSTSEC-2026-0543: chrono is
unmaintained**, with no safe upgrade. The advisory recommends `jiff` or
`time`. This left three problems:

- an unmaintained crate on the path of every render that touches a date;
- a third-party type in our public API, so replacing it later would be a
  breaking change;
- a mismatch with the reference model: .NET `DateTime` is a count of 100 ns
  ticks since 0001-01-01 in the proleptic Gregorian calendar, limited to
  years 1–9999. chrono needed range checks and nanosecond-to-tick
  conversions at every boundary.

Scribra needs only a small part of a date library:
- civil date and time fields;
- tick arithmetic;
- .NET `AddMonths` clamping;
- day of week and day of year;
- Unix time for the clock.

It needs no time zones, because dates are local times in a UTC zone
(ADR 0013).

## Decision

Replace chrono with an in-house calendar in `scribra-runtime/src/time.rs`.

- `DateTime` is `struct DateTime { ticks: i64 }` with a **private** field:
  - it ranges from `DateTime::MIN` to `DateTime::MAX`, the .NET range;
  - `from_ticks` and `ticks()` convert to and from ticks;
  - `from_parts` and `from_ymd` validate every field.
- Calendar math uses closed-form conversions: `days_from_civil` and
  `civil_from_days` (the 400/100/4/1-year cycle decomposition .NET uses).
- Operations:
  - `checked_add` and `checked_sub` take a `TimeSpan`;
  - `checked_add_days`;
  - `checked_add_months` clamps the day to the end of the month, like .NET;
  - `difference`, `date` and `time_of_day`;
  - field accessors, `day_of_year`, and `day_of_week` (0 = Sunday, the
    .NET `DayOfWeek`).
- `from_unix` and `unix_nanos` cover the system clock and `date.to_string '%s'`.
- `to_iso_string` writes `yyyy-MM-ddTHH:mm:ss[.fffffff]` with trailing zeros
  trimmed, which is the form System.Text.Json writes. It is used by
  `object.to_json`, the serde bridge and `Value`'s `Serialize`.
- The `chrono` dependency is removed from the workspace.

## Consequences

Positive:
- No unmaintained dependency: `cargo deny check` passes, and CI runs it.
- The public API no longer exposes a third-party date type.
- Arithmetic is exact in ticks, with no nanosecond rounding. Overflow and
  range checks are a single comparison.
- Smaller dependency graph and faster builds; still wasm-compatible.

Negative:
- We own about 200 lines of calendar code. They are covered by:
  - a unit test that compares `civil_from_days` and `days_from_civil`
    against a day-by-day walk over years 1–2500 and the end of the range;
  - field and arithmetic tests (ticks checked against an independent Python
    computation; month clamping; range edges);
  - the upstream date fixtures, the `date` documentation examples, and the
    date-heavy part of the 12,876 builtin differential cases. All of them
    produced identical results before and after the change.
- Fractional seconds in JSON/serde output now trim to at most 7 digits
  (.NET style) instead of chrono's 3/6/9-digit groups. This is closer to the
  reference engine.

## Alternatives considered

- **Keep chrono and ignore the advisory.** Rejected: it is unmaintained,
  with no safe upgrade, and it sits in our public API.
- **Migrate to `jiff` or `time`.** Both are maintained, but either one adds a
  dependency for a few hundred lines of logic. Neither models .NET ticks or
  the 1–9999 range directly. Not rejected for future needs such as time-zone
  support, which would sit behind the same private representation.

## Compatibility impact

None observed: every compatibility and differential suite passes unchanged.
