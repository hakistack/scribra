# 0001. Workspace and crate boundaries

- Status: Accepted; MSRV amended by [0018](0018-msrv-1-88.md), chrono removed by [0017](0017-in-house-calendar.md)
- Date: 2026-12-06

## Context

Scribra reimplements the Scriban 7.6.1 template and scripting language in Rust
(edition 2024, MSRV 1.85). The project has four concerns with different
dependency footprints and audiences:

- a frontend (lexing, parsing, AST, diagnostics) that tools such as linters or
  an LSP could use without a runtime;
- a runtime (value model, operators, interpreter, limits, host-function ABI);
- a standard library that pulls in regex, chrono, hashing and base64 crates;
- a user-facing API that should be small and stable.

The project also needs a test harness that compares against the reference
engine, and a .NET tool that runs that engine. Neither may become a
dependency of the library.

## Decision

The Cargo workspace (`Cargo.toml`, resolver 3) has these members:

| Crate | Path | Responsibility |
|---|---|---|
| `scribra-syntax` | `crates/scribra-syntax` | `span`, `lexer`, `token`, `parser`, `ast`, `visit`, `printer`, `numfmt`, `stack`, `diagnostics` |
| `scribra-runtime` | `crates/scribra-runtime` | `value`, `convert`, `ops`, `interp`, `context`, `function`, `limits`, `loader`, `include`, `output`, `time`, `iter`, `error` |
| `scribra-stdlib` | `crates/scribra-stdlib` | `array`, `date`, `datefmt`, `culture`, `html`, `json`, `math`, `numfmt`, `object`, `regex`, `string`, `timespan`, `util` |
| `scribra` | `crates/scribra` | facade: `Engine`, `EngineBuilder`, `Template`, `Script`, `Expression`, the `context!` macro, `serde_bridge`, and `FileSystemLoader` (in `fs.rs`, behind the `fs` feature) |
| `scribra-tests` | `tests` | `publish = false`; compatibility, differential, security and integration tests; binaries `differential-golden` and `compat-report` |

`tools/scriban-oracle` is a .NET 10 console project pinned to the Scriban
7.6.1 NuGet package. It is not a Cargo member and is used only to produce
reference answers (ADR 0015).

The dependency direction is strictly
`scribra-syntax` <- `scribra-runtime` <- `scribra-stdlib` <- `scribra`.
`default-members` excludes the tests crate, so a plain `cargo build` builds
only the library crates.

Diagnostics (`Diagnostic`, `Diagnostics`, `Code`, `Category`, `Location`)
live in `scribra-syntax::diagnostics`. That is the lowest crate, so the
runtime (`scribra-runtime::error::RuntimeError::to_diagnostic`) and future
tools share one model without a separate crate.

Facade features: `serde` and `stdlib` are on by default, `fs` is opt-in.
Without `stdlib`, `Engine::builder` installs only `empty`, `blank` and
`include`.

Every crate sets `#![forbid(unsafe_code)]`, and the workspace lints set
`unsafe_code = "forbid"`.

These parts are deferred and have no crate yet: a bytecode VM, the Liquid
frontend, async rendering, a CLI, an LSP server and WASM bindings. The
README lists them under "Not yet available".

## Consequences

Positive:
- The frontend builds with no runtime dependency except `num-bigint`,
  `num-traits` and `rust_decimal` (for literals), optional `serde`, and
  `stacker` on non-wasm targets (ADR 0014).
- Users can embed the runtime without the stdlib's regex and crypto crates
  (`default-features = false` on `scribra`).
- The facade is the only crate most users need, so the inner crates can
  change faster.

Negative:
- Changes to shared types (for example `Span` or `Value`) touch several
  crates and require coordinated versions (all are 0.1.0 and share
  `workspace.package`).
- Diagnostics sit in the syntax crate, so runtime-only categories
  (`ResourceLimit`, `Permission`, `Io`) are defined in a crate that never
  emits them.

## Alternatives considered

- **Single crate with modules.** Simpler, but every user would compile regex,
  chrono and the crypto crates, and a frontend-only tool would be impossible.
- **Separate `scribra-diagnostics` crate.** Rejected as one crate too many:
  the syntax crate already has to be a dependency of everything else.
- **Shipping the oracle as a Cargo build step.** Rejected: it would make .NET
  a build dependency. Recorded golden answers keep CI offline (ADR 0015).
