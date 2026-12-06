# 0011. Errors and diagnostics

- Status: Accepted (amended 2026-12-06: resource-limit errors now emit their specific `SBR300x` code, see "Amendment" below)
- Date: 2026-12-06

## Context

Hosts need to tell errors apart in code: a syntax error, a template bug,
an exhausted budget, a timeout, a cancellation and a sandbox denial each
call for a different response. Tests and users also expect Scriban's error
text, `name(line,col) : error : message`, byte for byte. A parse can find
several errors, and Scriban reports all of them. Tooling needs structured
data: codes, categories and spans.

## Decision

One error type crosses the public API:
`scribra-runtime::error::RuntimeError`, re-exported by the facade as
`scribra::Error`.

- It carries:
  - an `ErrorKind`;
  - a message without location;
  - a `Span`;
  - an optional `SourceFile`;
  - for parse errors, every `Diagnostics` entry.
- `ErrorKind` is `#[non_exhaustive]` and has these variants: `Parse`,
  `Runtime`, `ResourceLimit`, `Timeout`, `Cancelled`, `Permission`,
  `HostFunction`, `Io`.
- Constructors: `RuntimeError::new` (`Runtime`), `with_kind`, `limit`
  (`ResourceLimit`), `parse(SourceFile, Diagnostics)`, and `host`
  (`HostFunction`, located later via `at`). `in_source`, `relocate` and
  `at` attach or adjust the location.
- `Display` and `to_reference_string()` produce the Scriban format:
  - for parse errors, the diagnostics, one per line;
  - otherwise `{name}({line},{col}) : error : {message}`;
  - with no source, `<input>(0,0) : error : {message}`.
- `to_diagnostic()` maps an error to a structured
  `scribra_syntax::Diagnostic`. For parse errors it returns the first parse
  diagnostic. Otherwise it maps by kind:
  - `Runtime` → `SBR2001`;
  - `ResourceLimit` → `SBR3001`;
  - `Timeout` → `SBR3007`;
  - `Cancelled` → `SBR3008`;
  - `Permission` → `SBR4001`;
  - `HostFunction` → `SBR5001`;
  - `Io` → `SBR6001`.

Diagnostics (`scribra-syntax::diagnostics`) have these parts:
- a `Code` (`SBRnnnn`; ranges 0xxx lexer, 1xxx parser, 2xxx runtime,
  3xxx limits, 4xxx permissions, 5xxx host, 6xxx I/O; see `codes`);
- a `Severity` and a `Category`;
- a `Location` (file, span and position resolved at creation);
- optional help, notes and related locations.

`to_compat_string()` gives the one-line Scriban form, and `render()` gives
a multi-line snippet with carets.

Engines fail compilation when `ParseResult::has_errors()`. The resulting
`RuntimeError::parse` holds all lexer and parser diagnostics, so one
compile reports every syntax error.

Message texts are copied from the reference engine wherever the
differential or fixture suites cover them. Scribra-only conditions, such as
sandbox denials, include depth, instruction budget, timeout and bigint
size, have their own messages.

## Consequences

Positive:
- `match err.kind()` is enough for host policy decisions, and
  `tests/tests/security.rs` relies on it.
- `to_string()` output matches Scriban for every compared case, and the
  differential suite compares error strings byte for byte.
- One type keeps the facade simple (`scribra::Result<T>`).

Negative:
- Runtime errors keep only the message and span, not a structured cause
  chain. Host-function errors are stringified through `Display`.
- `to_diagnostic` maps every `ResourceLimit` to `SBR3001`
  (`INSTRUCTION_LIMIT`). The finer codes in `codes` (`LOOP_LIMIT`,
  `RECURSION_LIMIT`, `OUTPUT_LIMIT`, ...) are defined but not yet emitted.
- Positions are resolved eagerly in `Location`. That is cheap but
  duplicated per diagnostic.

## Alternatives considered

- **Separate error types per stage (`ParseError`, `RenderError`).** More
  precise types, but every facade method would need an umbrella enum
  anyway.
- **`thiserror`-derived enum with one variant per message.** Hundreds of
  variants would be needed to reproduce Scriban's texts. Messages stay
  strings, and the kind carries the policy-relevant distinction.
- **Failing on the first parse error.** Simpler, but Scriban reports all of
  them, and fixtures compare the full list.

## Compatibility impact

No intentional divergence in message text or location format where the
suites compare them. The `ErrorKind` classification and the `SBR` codes
are Scribra additions with no effect on Scriban-compatible output.

## Amendment (2026-12-06)

`to_diagnostic` now gives each `ResourceLimit` error its specific code. The
code is recognized from the stable, reference-compatible message text by
`limit_code` in `scribra-runtime/src/error.rs`:

- `LOOP_LIMIT` (`SBR3002`) for iteration and range limits;
- `RECURSION_LIMIT` (`SBR3003`) for recursion, include depth and native stack;
- `OUTPUT_LIMIT` (`SBR3004`);
- `STRING_LIMIT` (`SBR3005`) for `LimitToString` and oversized shifts;
- `COLLECTION_LIMIT` (`SBR3006`);
- `OBJECT_RECURSION` (`SBR3009`).

Anything else, such as the instruction budget, keeps `INSTRUCTION_LIMIT`
(`SBR3001`). This mapping is covered by the unit test
`resource_limits_get_specific_codes`.
