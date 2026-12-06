# Contributing to Scribra

Thanks for your interest! Scribra is a Rust implementation of the
[Scriban](https://github.com/scriban/scriban) language. Its main promise is
**verified compatibility**, so every behavior change comes with tests.

## Getting started

```sh
cargo test --workspace --all-features     # unit, compatibility, differential, security, integration
cargo run -p scribra --example basic      # examples live in crates/scribra/examples
```

Requirements: Rust 1.88+ (see `rust-version`). The .NET 10 SDK is needed
only to run the reference oracle.

## Before sending a change

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo test -p scribra --no-default-features
cargo doc --workspace --all-features --no-deps
```

## Compatibility rules

- Scriban **7.6.1** is the reference. A behavior is "compatible" only when an
  automated test compares it with the reference: an upstream fixture
  (`tests/compatibility`), a builtin documentation example, or a
  differential case recorded from the oracle (`tests/differential`).
- Divergences must be intentional, documented in
  `docs/compatibility-matrix.md` (and an ADR when they are design
  decisions), and listed in `tests/differential/known-divergences.toml` or
  `tests/compatibility/known-failures.toml`. A listed case that starts
  passing fails the suite, so the lists cannot go stale.
- After changing behavior, regenerate the report:
  `cargo run -p scribra-tests --bin compat-report`.

## The reference oracle

`tools/scriban-oracle` is a small .NET program that evaluates cases with
Scriban 7.6.1. Recorded answers live in `tests/differential/golden.jsonl`, so
CI runs without .NET. To add differential cases:

```sh
dotnet build tools/scriban-oracle -c Release -o /tmp/oracle
SCRIBRA_ORACLE=/tmp/oracle/scriban-oracle cargo run -p scribra-tests --bin differential-golden
cargo test -p scribra-tests --test differential
```

## Code rules

- `#![forbid(unsafe_code)]` in every crate.
- No panics on any input: return structured errors. Fuzz targets live in
  `fuzz/` (`cargo +nightly fuzz run parser`).
- Keep semantics in `scribra-runtime::ops`/`convert`, not in the tree walker.
- Significant design decisions get an ADR in `docs/decisions/`.
- No benchmark numbers without a reproducible benchmark in the repository.

## License

By contributing you agree that your contributions are licensed under the
BSD 2-Clause license of this repository. Files under
`tests/compatibility/upstream` are Scriban's and keep their own notice.
