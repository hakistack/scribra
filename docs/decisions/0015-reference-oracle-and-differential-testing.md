# 0015. Reference oracle and differential testing

- Status: Accepted
- Date: 2026-12-06

## Context

"Compatible with Scriban" only means something if it is measured. The
upstream test fixtures cover the language, but not the long tail of builtin
argument combinations, operator and type pairs, or exact error texts. The
reference engine is a .NET library, and CI for a Rust crate should not
need .NET. Lists of known differences tend to rot: entries stay listed long
after the difference is fixed, and new differences slip in unnoticed.

## Decision

**Oracle.** `tools/scriban-oracle` is a .NET 10 console app
(`ScribanOracle.csproj`) pinned to the `Scriban` NuGet package version
7.6.1. Its `PackageReference` comment says to keep it in sync with
`tests/compatibility/upstream/VERSION`. It reads JSON-lines requests on
stdin:

```json
{"id": "...", "mode": "template", "source": "...", "model": {}, "templates": {}, "fixture": true, "strict": false}
```

The `mode` field is `template` or `script`. The oracle writes one JSON line
per request with `ok`, `output`, `value`, `type` or `error`.

For determinism:
- `Program.Main` sets the process culture and UI culture to
  `CultureInfo.InvariantCulture`;
- `<InvariantGlobalization>false</InvariantGlobalization>` keeps ICU, so
  templates can still name cultures;
- `tests/src/differential.rs::run_oracle` starts the oracle with `TZ=UTC`
  (ADR 0013).

The oracle is a development and test tool only. No Scribra crate depends
on .NET.

**Recorded answers.** Reference results are stored in
`tests/differential/golden.jsonl`, one `{id, source, result}` per case
(20,916 lines).
- `tests/tests/differential.rs` compares Scribra against that file offline.
  With `SCRIBRA_ORACLE=<executable>` set, it queries the live oracle
  instead.
- `cargo run -p scribra-tests --bin differential-golden` regenerates the
  file.
- A case whose source changed or that has no recorded answer fails the
  test with a regeneration hint.

Cases come from two places:
- `tests/differential/curated.txt`;
- generated groups in `tests/src/differential.rs`: builtin functions,
  binary and unary operators, and precedence. Generated expressions are
  wrapped as `{{ x = EXPR }}{{ x }}|{{ x | object.typeof }}`, so the value
  and its type are both compared.

**Anti-staleness rules.**
- `tests/differential/known-divergences.toml` maps a case id to a reason.
  An unlisted mismatch fails the run. A listed case that now matches also
  fails the run ("known divergences now match; remove them").
- `tests/compatibility/known-failures.toml` applies the same rule to
  upstream fixtures (`tests/tests/compatibility.rs`). It is currently empty.

**Vendored upstream fixtures.** `tests/compatibility/upstream` contains:
- `TestFiles/` (Scriban's `src/Scriban.Tests/TestFiles`);
- `builtins/` (the builtin documentation pages);
- `UPSTREAM_LICENSE` (BSD-2-Clause), `NOTICE`, and `VERSION` (tag 7.6.1,
  commit `6e278bc7f0058e12da0265b3eff69109b2ffaede`).

The `compat-report` binary regenerates `docs/compatibility-report.md` from
these results. That file must not be edited by hand.

## Consequences

Positive. The current verified numbers, from `docs/compatibility-report.md`:
- **149/149** supported upstream fixtures pass. The 18 Liquid fixtures
  (`500-liquid`, a frontend not yet implemented) and 2 AST-visualizer
  fixtures (`600-ast`) are not run.
- **117/117** builtin documentation examples pass. Examples using
  `math.uuid` / `math.random` are excluded because their output is random.
- **20,722/20,916** differential cases are byte-identical (99.07%). The
  remaining **194** are all listed with reasons in
  `known-divergences.toml`:
  - 92 long-typed literal;
  - 97 char model;
  - 3 key/value pairs;
  - 1 date enum members.

Other positives:
- CI needs no .NET, and results are reproducible from the recorded file.
- Divergence lists can only shrink silently. They never grow silently.

Negative:
- `golden.jsonl` must be regenerated whenever a case changes or a new case
  is added, which needs the .NET SDK locally.
- The oracle pins one time zone and process culture. Behavior under other
  zones or cultures is not compared (ADR 0013).
- The differential suite renders in template mode with a fixed model
  (`fixture: true`). Host APIs, loaders other than the test loader, and
  limits beyond defaults are covered by Rust tests, not by the oracle.

## Alternatives considered

- **Hand-written expected outputs only.** Error-prone, and does not scale to
  thousands of operator and type combinations.
- **Running the oracle in every CI job.** Needs .NET in CI and makes runs
  slower and less hermetic. Recorded answers plus an optional live mode
  avoid both.
- **Free-form allowlists (by pattern or group).** Easier to maintain, but
  would hide new differences. Every divergence is listed by case id.

## Compatibility impact

This ADR defines how compatibility claims are made. Only the numbers in
`docs/compatibility-report.md`, produced by `compat-report`, may be quoted
as verified. Each intentional divergence is explained in its own ADR
(0007, 0012, 0013).

## Amendment (2026-12-27): reference 7.7.0

The oracle, the vendored fixtures and the recorded answers moved from Scriban
7.6.1 to 7.7.0 (commit `f6b75dec9fda9d8dec82c049a460c6153dc6b9fc`). The
numbers above are those of 7.6.1; the current ones are in
[compatibility-report.md](../compatibility-report.md).
