# 0014. Native stack safety

- Status: Accepted
- Date: 2026-12-06

## Context

The parser (ADR 0004) and the interpreter (ADR 0006) recurse on the native
stack. Logical limits (`expression_depth_limit`, `recursion_limit`) bound
how deep they go, but not how many bytes each level uses. Frame sizes
differ between debug and release builds, and thread stacks differ:

- 8 MiB on a typical main thread;
- 2 MiB for spawned Rust threads and the test harness;
- often much less on thread pools.

A stack overflow aborts the whole process, so it cannot be turned into an
error.

The first design measured stack use by address. It recorded the address at
render entry and failed once the distance exceeded a byte budget. The
budget assumed an 8 MiB main-thread stack, so renders aborted on 2 MiB test
threads, and no single budget is safe for every thread. Scriban uses
`RuntimeHelpers.EnsureSufficientExecutionStack` and reports "Exceeding
recursive depth limit, near to stack overflow".

## Decision

1. **Grow the stack on demand.** `scribra-syntax::stack::grow` wraps
   `stacker::maybe_grow(RED_ZONE, SEGMENT_SIZE, f)`, with `RED_ZONE` =
   256 KiB and `SEGMENT_SIZE` = 4 MiB. When less than 256 KiB of stack
   remains, the closure runs on a new 4 MiB heap-allocated segment. Every
   recursion point goes through it:
   - parser: `Parser::parse_block` and `Parser::parse_expression`;
   - interpreter: `eval_stmt` and `eval_mode` in
     `scribra-runtime/src/interp.rs`. (Amended by ADR 0020: the interpreter
     calls `grow` on one frame in 4.)
2. **Bound the total with a logical native depth.**
   `Context::enter_native(span)` / `leave_native` wrap the same two
   interpreter functions.
   - `Context::max_native_depth` defaults to `DEFAULT_MAX_NATIVE_DEPTH` =
     10,000 frames. This is far above what `recursion_limit` (100 calls)
     reaches.
   - Past it, the render fails with `ErrorKind::ResourceLimit` and
     Scriban's message "Exceeding recursive depth limit, near to stack
     overflow". This bounds heap use for stack segments even when
     `Limits::unlimited()` disables every other limit.
   - In the parser, `HARD_DEPTH_LIMIT` (1024) plays the same role.
3. **wasm fallback.** `stack::CAN_GROW` is `false` on
   `target_family = "wasm"`, where stack switching is not available. There
   `grow` calls the closure directly, and address-based budgets apply,
   measured with `stack::marker()`:
   - in the interpreter, `Context::stack_budget` (default
     `DEFAULT_STACK_BUDGET`: 512 KiB in release builds, 2 MiB in debug
     builds), checked by `Context::check_stack`;
   - in the parser, `parser::STACK_BUDGET` (1 MiB), checked in
     `enter_expression`.

   `Template::render_in` calls `Context::reset_stack_base` so the
   measurement starts at the render's entry point.
4. **Dependency and `unsafe`.** `stacker` (0.1, MIT/Apache-2.0, maintained
   under the rust-lang organization) is a target-conditional dependency of
   `scribra-syntax`:
   `[target.'cfg(not(target_family = "wasm"))'.dependencies]`. All Scribra
   crates keep `#![forbid(unsafe_code)]`. The `unsafe` stack switching lives
   in the dependency.

## Consequences

Positive:
- Renders and parses are safe on any thread, whatever its stack size.
  `tests/tests/security.rs::renders_are_safe_on_small_thread_stacks` runs
  unbounded recursion and 200 nested parentheses on a 128 KiB thread.
- `unlimited_recursion_is_still_bounded_by_the_native_depth_budget` shows
  that with `recursion_limit: 0`, runaway recursion still ends in a
  structured error.
- The other security tests run on the default 2 MiB test-thread stack.

Negative:
- Adds a dependency with `unsafe` and platform-specific code (stack
  switching, plus `psm` underneath).
- Each `maybe_grow` call checks the remaining stack, which adds a small
  constant cost per statement and expression.
- Deep recursion allocates 4 MiB segments on the heap, up to the logical
  depth bound.
- On wasm, the address-based budget is still a heuristic tied to the host
  engine's stack size.

## Alternatives considered

- **Address-based budget only (the previous design).** Rejected. It assumed
  an 8 MiB main-thread stack and aborted on 2 MiB test threads, and no
  fixed budget is right for every thread.
- **Running every render on a dedicated large-stack thread.** Adds a thread
  spawn per render and conflicts with hosts that manage their own threads
  or async runtimes.
- **Rewriting the parser and interpreter without recursion.** This would be
  the most robust option, but it means a large rewrite away from the
  reference algorithms (ADR 0004, ADR 0006). It may come with a bytecode VM.
- **Documenting a minimum stack size.** Pushes the problem to every host,
  and a mistake aborts the process.

## Compatibility impact

No divergence in normal templates. The near-stack-overflow message matches
Scriban's. The point at which it triggers differs, because Scriban checks
real stack space and Scribra counts frames. No differential case reaches
either limit.

## Amendment (2026-12-24): dropping nested data

The decision covered parsing and evaluation, but dropping their results is
also recursive, and compiler-generated drops do not go through `grow`:

- a template of 200 nested blocks used 114 KiB of stack to drop in a
  Windows debug build (79 KiB on macOS arm64), too much for a 128 KiB
  thread;
- a template can nest values as deep as its loop limit allows (`a = [a]`),
  and dropping 60,000 levels overflowed a 2 MiB thread in a release build.

Changes:

- **Values:** `Storage` (arrays and objects) drops nested collections
  iteratively, with an explicit list. Their depth has no fixed bound, so
  growing the stack would only turn the overflow into unbounded memory use.
  Collections of scalars allocate nothing.
- **AST:** `Block` and `FunctionDecl` implement `Drop` through
  `stack::grow_to_drop`, which switches segments when less than 1 MiB
  remains. The parser bounds the depth of a tree (`HARD_DEPTH_LIMIT`), and
  the larger margin covers the expressions between two blocks. On wasm the
  drop is not guarded; the depth limits are the only bound there.
- **Traversal:** `walk_block`, `walk_expr` and the expression printer go
  through `grow`.

Tests: `deeply_nested_values_are_dropped_iteratively`,
`deeply_nested_host_values_are_dropped_iteratively` and
`deeply_nested_templates_are_dropped_on_small_stacks` in
`tests/tests/security.rs`.
