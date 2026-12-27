# 0013. Dates, times and cultures

- Status: Accepted; the `DateTime` representation (chrono) is superseded by [0017](0017-in-house-calendar.md)
- Date: 2026-12-06

## Context

Scriban's `date` and `timespan` builtins wrap .NET `DateTime` and
`TimeSpan`, .NET format strings, `DateTime.TryParse` / `TryParseExact`, and
`CultureInfo` data, which comes from ICU on modern .NET. The reference
results depend on:

- the machine's time zone, because `DateTime.Now` and parsed offsets become
  local time, and `K` / JSON print the local offset;
- the process culture.

A Rust library cannot depend on ICU or on the host's time zone and still be
deterministic, portable and wasm-friendly. Templates can also change
`date.format`, the format used when a date is written to output. One
render's change must not leak into another.

## Decision

- **Representation.** `scribra-runtime::time` defines:
  - `DateTime`, a wrapper over `chrono::NaiveDateTime`. It has
    `DateTime::min_value()` for .NET `DateTime.MinValue` and checked
    arithmetic.
  - `TimeSpan { ticks: i64 }` with 100 ns ticks and .NET component and
    total accessors.

  chrono is used with `default-features = false` (`std`, `alloc`), so it
  pulls in no time-zone database.
- **Dates are local times in a UTC zone.** As the module header of
  `scribra-stdlib/src/datefmt.rs` puts it, "local" time is the date as
  given, and parsed offsets (`Z`, `+02:00`) are converted to UTC.
  - Format specifier `K` (`datefmt.rs`) and `object.to_json` (`object.rs`)
    write `+00:00`. The exception is `DateTime.MinValue`, which stands for a
    failed or default parse and is written without an offset, like a .NET
    `Unspecified` date.
  - `z` / `zz` / `zzz` print `+0`, `+00` and `+00:00`.
- **Formatting.** `datefmt.rs` is a custom formatter for .NET standard
  formats (`d D f F g G M O R s t T u U Y`) and custom patterns. `date.rs`
  adds Scriban's strftime-like `%` conversions on top of it. Parsing
  follows .NET `TryParse` / `TryParseExact` rules for the supported
  patterns.
- **Cultures.** `scribra-stdlib/src/culture.rs` ships a small table:
  invariant, `en-US`, `en-GB`, `fr-FR`, `de-DE` and `es-ES`. Each entry has
  separators, currency and percent patterns, month and day names, AM/PM
  designators, the short date pattern and the long time pattern.
  `culture::find`:
  1. validates names like .NET in ICU mode (2-85 ASCII letters, digits,
     `-`, at most one `_`, and a 2-8 letter language subtag). Invalid names
     fail with "Culture is not supported. (Parameter 'name')...".
  2. maps `""`, `iv` and `invariant` to the invariant culture, and a bare
     language (`en`, `fr`, `de`, `es`) to its main culture.
  3. resolves well-formed unknown names to a known culture of the same
     language, or else to invariant data.

  Every render uses the invariant culture unless a builtin is given one.
- **Per-render `date` namespace.** `scribra_stdlib::install` adds `date` to
  `Environment::per_render_namespaces`. `Context::new` shallow-copies that
  namespace for each render, so `date.format` (writable, default
  `%d %b %Y`) can change in one render without affecting others. All other
  builtins stay shared and frozen. The output formatter
  (`date::format_for_output`) reads the current `date.format`.
- **Clock.** `date.now` and `date.utc_now` call `Context::now`. That
  requires `Capabilities::clock` (ADR 0009) and uses the injected clock from
  `EngineBuilder::clock(...)` if one is set, or else the system clock in
  UTC. On `wasm32-unknown-unknown` without an injected clock, `date.now`
  fails with a `Permission` error.

## Consequences

Positive:
- Output is deterministic for a given clock, with no ICU, no tz database
  and no dependence on the host's time zone.
- Tests inject a fixed clock with `EngineBuilder::clock`.
- All 8 `date` and 5 `timespan` documentation examples pass.

Negative:
- Templates relying on the server's local time zone get UTC instead.
  `date.now` and `date.utc_now` return the same value.
- Culture data is an approximation for six cultures. Other languages fall
  back to invariant data, where ICU would use its root locale or real
  locale data.
- When the clock capability is denied, parsing a time-only string uses
  0001-01-01 as the date (`date.rs::today`) instead of today's date.

## Alternatives considered

- **`chrono-tz` or system time zone (`iana-time-zone`).** Makes output
  depend on the host, and makes the binary larger.
- **ICU4X for culture data.** Accurate, but a large dependency.
  Reconsider if broader culture support becomes a requirement.
- **A shared, mutable `date` namespace.** Simpler, but one render's
  `date.format = ...` would leak into concurrent renders.

## Compatibility impact

**Intentional divergence**, made invisible in testing by pinning the
oracle. Scriban converts to and prints the machine's local zone, and the
oracle runs with `TZ=UTC` and the invariant process culture
(`tests/src/differential.rs::run_oracle`, `tools/scriban-oracle`). Under
those conditions, outputs match. One listed divergence remains
(`builtin/object.values/8`, "date enum members"): `DayOfWeek` prints as a
number and `Kind` as a string, not as .NET enum names.

Note: code comments in `datefmt.rs` (`'K'` arm) and `object.rs` (JSON date
writer) refer to this decision as "ADR 0012". This ADR is the one they
mean.

## Amendment (2026-12-27): culture names

Scriban 7.7.0 accepts only the cultures .NET has installed. `culture::find`
now does the same: `culture_names.txt` lists the names .NET 10 reports with
ICU, and their aliases (`zh-CN` for `zh-Hans-CN`, `zh-CHS`, `no`) are
recognized. Any other name fails with ``Culture `xx` is not supported.``,
including `iv`, `fr_FR` and `xx`, which Scribra 0.1 accepted. The
culture data did not change: an accepted culture without data of its own
still uses the data of its language, or else invariant data.
