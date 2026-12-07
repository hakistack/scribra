# 0012. Regular expressions on the `regex` crate

- Status: Accepted
- Date: 2026-12-06

## Context

Scriban's `regex.*` builtins (`escape`, `match`, `matches`, `replace`,
`split`, `unescape`) use .NET `System.Text.RegularExpressions`. That is a
backtracking engine, protected only by a match timeout
(`TemplateContext.RegexTimeOut`, 10 s by default). With untrusted
templates, a pattern such as `(a+)+$` causes catastrophic backtracking and
ties up a CPU for the whole timeout.

The `.NET` dialect also supports backreferences, lookaround, atomic groups
and other features that need backtracking. Replacement strings use .NET
substitutions (`$1`, `${name}`, `$$`, `$&`, `` $` ``, `$'`, `$+`, `$_`), and
.NET numbers unnamed groups before named groups.

## Decision

`scribra-stdlib/src/regex.rs` uses the `regex` crate (features `std`,
`perf`, `unicode`), which matches in linear time.

- **Compilation.** `RegexBuilder` is used with `size_limit` and
  `dfa_size_limit` of 10 MiB and `nest_limit(250)`. The options string maps
  `i` to case-insensitive, `m` to multi-line, `s` to dot-matches-newline and
  `x` to ignore-whitespace. Other characters are ignored, as in Scriban's
  `GetOptions`.
- **Unsupported constructs are errors.** If the crate rejects a pattern
  (backreferences, lookahead/lookbehind, atomic groups and similar), the
  builtin fails with `Invalid pattern '<pattern>'. <first line of the
  crate's error>`. Scribra never emulates or silently drops a construct.
- **.NET group numbering.** `Compiled::order` lists the crate's group
  indices in .NET order: group 0, then unnamed groups, then named groups.
  `groups` (for `match` / `matches`) and `expand` (for `replace`) use this
  order. Unmatched groups produce `""`.
- **.NET substitutions** are implemented by hand in `expand`, including
  .NET's rule of taking the longest group number that exists for `$12`.
  `split` includes captured groups in the output, like .NET `Regex.Split`.
  `escape` and `unescape` reimplement `Regex.Escape` and `Regex.Unescape`,
  including their error messages.
- **Budgets.** `matches` counts each match against `loop_limit`
  (`step_loop_internal`). `replace` and `escape` check output length against
  `limit_to_string`.
- **Cache.** Compiled patterns are cached per thread, keyed by
  `(pattern, options)`. Each thread's cache is cleared when it reaches 256
  entries. (Amended 2026-12-06: the cache was process-wide behind a
  `Mutex`, which serialized concurrent renders; see ADR 0020 and
  performance-strategy section 2.3.)

## Consequences

Positive:
- No pattern can cause super-linear matching.
  `tests/tests/security.rs::catastrophic_regex_runs_in_linear_time` runs
  `(a+)+$` over 5,000 characters, bounded at 5 s and in practice
  immediate.
- No timeout machinery is needed for regexes.
- Common patterns, group numbering and substitutions behave like .NET. All
  6 `regex` documentation examples pass (`docs/compatibility-report.md`).

Negative:
- Templates that use backreferences, lookaround, atomic or possessive
  constructs, conditionals or balancing groups fail to compile in Scribra.
- Syntax that both engines accept can still differ at the edges, for
  example Unicode class definitions and `\w` / `\b` semantics. Such cases
  are not exhaustively verified.
- Each thread compiles and keeps its own copy of a pattern, so memory for
  compiled patterns grows with the number of rendering threads (up to 256
  patterns per thread, each bounded by the 10 MiB compile size limit).
- The `Invalid pattern` message text after the pattern comes from the
  `regex` crate, not from .NET.

## Alternatives considered

- **`fancy-regex`.** It supports backreferences and lookaround through
  backtracking, which brings back the catastrophic cases this decision
  exists to remove. A budget would be needed, recreating .NET's timeout
  model.
- **`pcre2` bindings.** Close to .NET syntax, but it is C code, needs
  `unsafe` FFI, and backtracks.
- **Implementing a .NET-compatible backtracking engine with a step
  budget.** Large effort, and each budget hit becomes an error mid-render.

## Compatibility impact

**Intentional divergence.** Patterns that use .NET-only constructs fail
with an `Invalid pattern` runtime error where Scriban would match.
Supported patterns follow .NET semantics for options, group order and
substitutions. The builtin differential cases for `regex.*` and the
upstream documentation examples verify this. The security test above
verifies the linear-time guarantee. `known-divergences.toml` currently
lists no regex case. This means only that the recorded cases avoid .NET-only
constructs, not that the dialects match in general.
