# 0006. Execution: tree-walking interpreter over an immutable `Arc<Page>`

- Status: Accepted
- Date: 2026-12-06

## Context

Compatibility, not raw speed, is what makes or breaks a Scriban
reimplementation. Its semantics are subtle:

- auto-calling functions read through a variable path, unless they are
  aliased with `@f`;
- pipe-argument stacks;
- `empty` comparisons;
- numeric promotion with integer fitting;
- auto-indentation of output.

A bytecode VM would have to encode all of this in a second representation.
Compiled templates must also be shareable across threads and rendered
concurrently.

## Decision

- **Compile once, share immutably.** `Engine::compile` / `compile_named` /
  `compile_script` / `compile_expression` parse into an
  `Arc<scribra_syntax::ast::Page>`. `Template`, `Script` and `Expression`
  hold that `Arc` and a cloned `Engine` (itself an `Arc<Environment>`).
  They are `Send + Sync`, and rendering never mutates the tree. User
  functions (`Function::script`) hold `Arc<FunctionDecl>` pointing into the
  same tree. Templates loaded by `include` are parsed into `Arc<Page>` and
  cached per render (`Context::template_cache`).
- **Per-render state in `Context`.** Each render gets a fresh
  `scribra-runtime::context::Context`. It holds:
  - scopes: builtins, host globals, render globals, function and local frames;
  - loop and call counters, and the output sink;
  - the allocation registry (ADR 0008);
  - per-render builtin state (`Context::state`, for example `array.cycle`).
- **Tree-walking evaluation** in `scribra-runtime::interp`:
  - `Context::evaluate_page` → `eval_block` → `eval_stmt` → `eval_mode`
    for expressions.
  - Auto-call is a `Mode { level, alias }` threaded through path evaluation,
    like the reference `_getOrSetValueLevel` and `_isFunctionCallDisabled`.
  - Pending pipe sources are an explicit `Vec<&Expr>` stack, like the
    reference `CurrentPipeArguments`.
  - Each statement and expression frame passes through
    `Context::enter_native` and `stack::grow` (ADR 0014), and through
    `check_abort` for budgets (ADR 0009).
- **Semantics live outside the interpreter.** Operator semantics are in
  `scribra-runtime::ops` (`binary`, `unary`, `values_equal`, list operators,
  numeric promotion). Conversions are in `scribra-runtime::convert`
  (`to_bool`, `to_int`, `bigint_to_f64`, .NET parse helpers, banker's
  rounding). The interpreter only dispatches to them. A future bytecode VM
  must call the same functions, so it cannot drift semantically.

## Consequences

Positive:
- The interpreter mirrors the reference engine node by node, so behavior
  can be checked against Scriban's `Evaluate` methods one construct at a
  time.
- There is no compile step beyond parsing. Templates are ready as soon as
  they parse.
- Concurrency is safe by construction. `tests/tests/integration.rs`
  (`one_template_renders_concurrently_with_isolated_state`) renders one
  template from 16 threads with mutating templates.

Negative:
- A tree walker is slower than a register or stack VM for loop-heavy
  scripts, and it recurses on the native stack. ADR 0014 handles stack
  safety.
- `Context` is a large struct. Every render allocates it and copies
  `Options` and `Limits` from the environment.

## Alternatives considered

- **Bytecode VM now.** Deferred. Its value depends on profiling real
  workloads, and keeping `ops` and `convert` separate keeps the door open.
- **Closure compilation (AST to boxed closures).** Faster than tree walking,
  but harder to debug and still dependent on the same semantics. Possible
  later, behind the same `ops` boundary.
- **Mutable, cached AST (memoized lookups in nodes).** Rejected: it would
  break `Send + Sync` sharing or require interior mutability in hot paths.

## Compatibility impact

None by itself. Executing node by node like the reference engine is the
reason the upstream fixtures and differential cases match (ADR 0015).
