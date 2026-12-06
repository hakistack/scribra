# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- Cargo workspace: `scribra-syntax` (lexer, parser, AST, diagnostics,
  visitors), `scribra-runtime` (values, interpreter, limits, loaders,
  output), `scribra-stdlib` (the eight Scriban builtin namespaces) and the
  `scribra` facade (`Engine`, `Template`, `Script`, `Expression`,
  `context!`, serde bridge, `FileSystemLoader` behind the `fs` feature).
- The Scriban 7.6.1 language in template, script-only and expression modes,
  including `wrap`, `capture`, `readonly`, `import`, `with`, `tablerow`,
  `case`/`when`, functions in all forms, pipes and implicit calls.
- The `array`, `date`, `html`, `math`, `object`, `regex`, `string` and
  `timespan` builtins.
- Sandbox: loop, recursion, string, output, collection, instruction and
  include-depth limits, wall-clock timeout, cancellation, capabilities, and
  native stack protection on any thread size.
- Compatibility suite over the vendored Scriban 7.6.1 fixtures and builtin
  documentation examples, a differential suite against a .NET oracle with
  recorded answers, security and integration tests, fuzz targets and CI.
- Documentation: architecture, language specification, runtime semantics,
  security model, performance strategy, compatibility matrix and report,
  roadmap, implementation status and ADRs.
- Criterion benchmarks (`cargo bench -p scribra --bench render`) with a
  recorded baseline and profile in `docs/performance-strategy.md`.
- Property tests for numeric operators and conversions in
  `scribra-runtime` (`ops.rs`).
- HTML mode (ADR 0019, feature `html`, crate `scribra-html`):
  - valid-HTML templates with `sb-for`, `sb-if`/`sb-else-if`/`sb-else`,
    `sb-with`, `sb-attr:NAME`, `sb-text`, `sb-html`, `sb-raw` and
    `<template sb-*>`, each also as `data-sb-*`;
  - context-aware escaping (text, attributes, URL scheme allowlist), with
    compile errors for dynamic values in script, style, event-handler and
    SVG animation contexts;
  - the `raw_html` capability for unescaped output;
  - optional `data-sb-n` node ids and `Template::html_nodes`;
  - diagnostics `SBR1101`–`SBR1105` with HTML lines and columns.
- `scribra` command line (`crates/scribra-cli`):
  - `scribra check` reports `file:line:column` diagnostics or versioned
    JSON, with exit status 0/1/2;
  - `scribra gen-editor-data` writes VS Code `html.customData` and
    JetBrains `web-types` files.

### Fixed

- `for ... reversed` over a range with more than `usize::MAX` values
  started from the wrong value (`u64::MAX`). It now counts exactly from
  the end.

- A range with big-integer bounds reserved its whole size up front:
  `{{ 0..100000000000000000000 }}` with `Limits::unlimited()` aborted the
  process. Ranges are now lazy for any bounds, and materializing one is
  bounded and cancellable.
- `for` and `tablerow` copied the whole collection before applying
  `offset`, `limit` and `reversed` (`for i in 1..5000000000` tried to
  allocate about 150 GB with the loop limit disabled). They now read their
  source by index, and changing a directly enumerated array or object in
  the loop body fails with `Collection was modified`, as in Scriban.
- Printing a range, serializing it and passing it to serde no longer
  materialize it first.
- The compatibility tests report `passed X/Y, skipped Z (reasons)` and pin
  the number of skipped fixtures, so skips are no longer silent.

### Changed

- `Range` is opaque: build it with `Range::new` or `Range::from_bigint`;
  `get` and `iter` yield `Value`s; `count` gives the exact length.
- Removed the `liquid` crate keyword until the Liquid frontend exists.
