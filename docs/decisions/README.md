# Architecture Decision Records

This folder records the significant design decisions in Scribra, a Rust
reimplementation of Scriban 7.7.0. Each record follows the same format:
Context, Decision, Consequences, Alternatives considered and, where
relevant, Compatibility impact. Records whose compatibility impact is
marked as an intentional divergence say how the divergence is tested.

| # | Title | Status |
|---|---|---|
| [0001](0001-workspace-and-crate-boundaries.md) | Workspace and crate boundaries | Accepted (amended by 0017, 0018) |
| [0002](0002-spans-and-source-files.md) | Spans and source files | Accepted |
| [0003](0003-hand-written-mode-based-lexer.md) | Hand-written, mode-based lexer | Accepted |
| [0004](0004-parser-and-depth-limits.md) | Parser: recursive descent with precedence climbing, and depth limits | Accepted |
| [0005](0005-ast-with-spans-instead-of-cst.md) | AST with spans instead of a concrete syntax tree | Accepted |
| [0006](0006-tree-walking-interpreter.md) | Execution: tree-walking interpreter over an immutable `Arc<Page>` | Accepted |
| [0007](0007-value-model.md) | Value model | Accepted (amended; storage amended by 0023) |
| [0008](0008-isolation-and-reference-cycles.md) | Isolation between renders and reference cycles | Accepted |
| [0009](0009-limits-and-capabilities.md) | Resource limits, cancellation and capabilities | Accepted |
| [0010](0010-host-function-abi.md) | Host-function ABI shared with the standard library | Accepted |
| [0011](0011-errors-and-diagnostics.md) | Errors and diagnostics | Accepted (amended) |
| [0012](0012-regex-engine.md) | Regular expressions on the `regex` crate | Accepted (cache amended by 0020) |
| [0013](0013-dates-times-and-cultures.md) | Dates, times and cultures | Accepted (amended; representation superseded by 0017) |
| [0014](0014-native-stack-safety.md) | Native stack safety | Accepted (check interval amended by 0020) |
| [0015](0015-reference-oracle-and-differential-testing.md) | Reference oracle and differential testing | Accepted |
| [0016](0016-numeric-and-library-choices.md) | Numeric types and supporting library choices | Accepted |
| [0017](0017-in-house-calendar.md) | In-house calendar: `DateTime` as .NET ticks, no chrono | Accepted |
| [0018](0018-msrv-1-88.md) | Minimum supported Rust version 1.88 | Accepted |
| [0019](0019-html-frontend.md) | HTML frontend: attribute directives compiled to the Scribra AST | Accepted (Addendum A accepted; A5 in phase 2) |
| [0020](0020-interpreter-hot-paths.md) | Interpreter hot paths: object storage, a fixed hash for engine names, sparse stack checks | Accepted |
| [0021](0021-engine-include-cache.md) | Engine-level cache of compiled included templates | Accepted (amended by 0026) |
| [0022](0022-no-bytecode-vm-yet.md) | Keep the tree-walking interpreter; no bytecode VM for now | Accepted |
| [0023](0023-sealed-collections-and-scope-cache.md) | Sealed collections, render-owned loop variables and a scope cache | Accepted (amends 0007) |
| [0024](0024-host-data-read-in-place.md) | Host data read in place | Accepted |
| [0025](0025-async-rendering-worker-bridge.md) | Asynchronous rendering through a worker-thread bridge | Superseded by 0027 (kept as its fallback) |
| [0026](0026-loader-cache-policies-and-get-template.md) | Loader cache policies and compiled templates by name | Accepted (amends 0021) |
| [0027](0027-async-rendering-by-replay.md) | Asynchronous rendering by replay on the caller's thread | Accepted (supersedes 0025) |
| [0028](0028-auto-escape-text-templates.md) | Auto-escape for text templates | Accepted |

## Intentional divergences at a glance

| Divergence | ADR | How it is tested |
|---|---|---|
| One 64-bit integer variant (`-2147483648` typed `int`, not `long`) | 0007 | 92 cases in `tests/differential/known-divergences.toml` |
| Characters modeled as one-character strings | 0007 | 97 listed differential cases |
| Object entries as `{key, value}` objects instead of `KeyValuePair` | 0007 | 3 listed differential cases |
| Lazy sequences built once: their items count once, with no nesting limit | 0007 | Not listed: results are identical, only loop budgets differ |
| Date enum members (`DayOfWeek`, `Kind`) not printed as .NET enums | 0007, 0013 | 1 listed differential case |
| .NET-only regex constructs rejected (linear-time engine) | 0012 | `tests/tests/security.rs::catastrophic_regex_runs_in_linear_time`; regex builtin differential cases |
| Dates are local times in a UTC zone | 0013 | Oracle pinned to `TZ=UTC`, invariant culture |

## Adding a record

Copy the structure of an existing record, use the next number, and add a
row to the table above. Records are not rewritten when a decision changes.
A new record supersedes the old one, and the old one's status becomes
`Superseded by NNNN`.
