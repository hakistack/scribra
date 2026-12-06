# 0004. Parser: recursive descent with precedence climbing, and depth limits

- Status: Accepted
- Date: 2026-12-06

## Context

The Scriban grammar is defined by its implementation more than by a formal
grammar. Several of its features depend on the exact order in which tokens
are consumed:

- implicit calls (`f a b`);
- named arguments (`f x: 1`);
- pipes (`x | f a`);
- newlines that are significant except inside brackets and after a pipe;
- `when` and `for` parameter lists;
- scientific mode, where `^` is power and `2x` is an implicit
  multiplication;
- the wording and location of syntax errors, such as
  `Error while parsing <node>: <message> in: <example>`.

Templates can be hostile. For example, 10,000 nested parentheses must
produce an error, not a stack overflow.

## Decision

`scribra-syntax::parser` (entry point `parse(&SourceFile, ParserOptions) ->
ParseResult`) is hand-written:

- **Statements** use recursive descent (`parse_block`, `parse_scriban_statement`, `parse_if_statement`,
  `parse_for_statement`, ...). `parse_block` wraps its body in `crate::stack::grow` (ADR 0014).
- **Expressions** use precedence climbing (Pratt style).
  `parse_expression(parent, parent_expr, precedence, mode, allow_assignment)`
  also goes through `stack::grow`. Its loop handles binary operators, member
  and indexer chains, explicit `f(...)` calls, implicit calls and named
  arguments (`step_arguments`, `step_named_arguments`), pipes, and
  scientific implicit multiplication. An internal `Mode` (`Default`,
  `DefaultNoNamedArgument`, `BasicExpression`, `WhenExpression`) reproduces
  the reference engine's context-dependent rules.
- **Errors** are collected as `Diagnostic`s (`codes::SYNTAX`,
  `Category::Parser`). Parsing continues after ordinary errors, so one parse
  reports every error, as Scriban does. `ParseResult` returns the
  (possibly partial) `Page` together with parser diagnostics followed by
  lexer diagnostics.
- **Depth limits.** `ParserOptions::expression_depth_limit` (default `250`,
  the Scriban default) bounds the nesting counted by
  `enter_expression`/`leave_expression`. Exceeding it logs
  "The statement depth limit `N` was reached when parsing this statement"
  and aborts with an internal `Fatal`. A limit of `0`, or any value above
  `HARD_DEPTH_LIMIT` (`1024`), is capped at 1024. Hitting that cap reports
  "The parser recursive depth limit was reached near a stack overflow".
- **wasm fallback.** On targets where the stack cannot grow
  (`stack::CAN_GROW == false`), `enter_expression` also compares the stack
  address with the parser's entry point against `STACK_BUDGET` (1 MiB).
  Exceeding it reports the same near-stack-overflow message.
- Integer literals are bounded (`MAX_INTEGER_EXPONENT = 4096` for forms such
  as `1e300`). `parse_float_as_decimal` parses float literals without a
  suffix as `decimal`.

## Consequences

Positive:
- Implicit calls, pipes and named arguments parse exactly as in Scriban.
  This is shown by 149/149 supported upstream fixtures and by the generated
  precedence differential group (600/600, `docs/compatibility-report.md`).
- Deep nesting is always a diagnostic. `tests/tests/security.rs` covers
  10,000 parentheses, 5,000 nested arrays and 5,000 nested `if` blocks, and
  `renders_are_safe_on_small_thread_stacks` parses 200 nested parentheses on
  a 128 KiB thread.
- The parser never panics. `crates/scribra-syntax/tests/no_panic.rs` checks
  this with property tests.

Negative:
- `parser.rs` is about 3,000 lines that mirror the reference algorithm
  closely, so it is hard to refactor independently.
- The depth limit counts parser frames, not syntactic nesting as a user
  sees it. As in Scriban, a long chain such as `a.b.c...` also counts
  against it.

## Alternatives considered

- **Parser generator (LALR or PEG).** Implicit calls, newline sensitivity and
  the error wording are not context-free in practice. Matching them would
  need so many semantic hooks that the generator would add little.
- **Explicit-stack (non-recursive) parser.** Removes stack risk entirely,
  but makes porting the reference algorithm, which is itself recursive,
  much harder. Stack growth plus depth limits is enough (ADR 0014).

## Compatibility impact

The default `expression_depth_limit` and the depth-limit message match
Scriban. The hard cap of 1024 and the near-stack-overflow message replace
the reference engine's `EnsureSufficientExecutionStack` check. Neither is a
listed divergence because the differential cases do not reach that depth.
