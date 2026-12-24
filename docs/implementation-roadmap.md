# Implementation roadmap

Scribra is delivered in phases. Each phase ends with:
- an updated [implementation-status.md](implementation-status.md);
- a regenerated [compatibility-report.md](compatibility-report.md);
- updated rows in [compatibility-matrix.md](compatibility-matrix.md).

Compatibility is claimed only for behavior an automated test compares with
Scriban 7.6.1.

| Phase | Scope | Status |
|---|---|---|
| 0 | Research, documentation, ADRs, workspace, CI, vendored upstream fixtures, .NET oracle | **Done** |
| 1 | Language frontend: spans, lexer, parser, AST, visitors, printer, diagnostics | **Done** |
| 2 | Core runtime: values, conversions, operators, scopes, control flow, functions, limits | **Done** |
| 3 | Template rendering and public API: whitespace, output sinks, loaders, includes, `Engine`/`Template`/`Script`/`Expression`, serde bridge, `context!` | **Done** |
| 4 | Language compatibility: the eight builtin namespaces, `wrap`/`import`/`with`/`readonly`/`tablerow`, AST analysis, compatibility and differential harnesses | **Done** |
| 5 | Async rendering (async loaders and host functions), compiled-template caching, include caching (ADR 0026, ADR 0027) | **Done** |
| 6 | Performance: reproducible benchmarks (criterion and the same workloads on Scriban), allocation reduction, a bytecode VM that reuses `scribra-runtime::ops` | In progress (benchmarks and allocation work done; VM deferred by ADR 0022) |
| 7 | Liquid frontend (the `500-liquid` fixtures, with `Language::Liquid` parsing into the same AST) | Planned |
| 8 | Tooling: CLI beyond `check`/`gen-editor-data` (which shipped with HTML mode, ADR 0019), LSP (formatting may need a concrete syntax tree; ADR 0005), schema/type checking of models, proc-macros for host types | Planned |
| 9 | WASM bindings (`wasm-bindgen` package) on top of the wasm-compatible core | Planned |
| HTML | HTML mode (ADR 0019): frontend, escaping, data-sb-* aliases, `scribra check`, editor data | **Done** |
| HTML-2 | HTML components (`<sb-component>`), typed models from `.types.ts` files (ADR 0019 A5), `check --consistent-prefix` | Planned |

## Next steps (Phase 6 preparation)

1. **Comparative benchmarks.** `tools/scriban-bench` runs the workloads of
   `benchmarks/` on Scriban 7.6.1 and checks that the output is identical;
   the first results are in
   [`benchmarks/results/2026-12-21-phase6`](../benchmarks/results/2026-12-21-phase6/comparison.md).
   Still to do: repeat the concurrent runs until they are stable, and
   compare with other Rust engines.
2. **Oracle coverage gaps.** Run the differential suite in `StrictVariables`
   mode, and with non-invariant cultures, by extending the oracle's request
   format.
3. **Cultures.** Generate the culture table from ICU/CLDR data, so formatting
   in non-invariant cultures can move from Partial to Verified.
4. **Regex.** Evaluate `fancy-regex` behind a feature for .NET constructs
   such as backreferences and lookaround. It would run with a backtracking
   budget, and the linear-time engine stays the default.
