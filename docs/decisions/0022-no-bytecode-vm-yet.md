# 0022. Keep the tree-walking interpreter; no bytecode VM for now

- Status: Accepted
- Date: 2026-12-06

## Context

ADR 0006 chose a tree-walking interpreter over the AST and left a
bytecode VM as a later option "if profiles show dispatch overhead". The
2026-12 performance work (`docs/performance/`) profiled the warm render of
the real-world workloads with macOS `sample`, after the P0 and P1 fixes.

Where time goes:

- `real/report_10k`, `real/typical_page_100`: member paths
  (`Context::get_path`, `Object::get`), function calls (`call`,
  `call_with_values`, argument conversion), the allocator
  (`malloc`/`free`: 12–17% of the samples), and output
  (`write`, `write_chunk`). The evaluation functions (`eval_mode`,
  `eval_block`, `eval_stmt`) account for 12–14% of the samples
  together, and this includes the work the compiler inlined into them.
- `control/for_10k_output`: loop bookkeeping (`insert_many` for the
  `for.*` object, `set_shared`), value drops and output.

A VM removes recursion and match dispatch over AST nodes. It does not
remove lock-protected member reads, reference counting, value clones,
allocations or the per-call argument conversion, which dominate these
profiles. It would also be a second implementation of every construct,
next to the interpreter that the compatibility suite, the differential
suite against Scriban 7.6.1 and the security tests cover today. Scriban's
semantics are dynamic: `include` and `with` change scopes, functions
assign to globals, and members are resolved at run time. These limit what
a compiler can resolve ahead of time anyway.

## Decision

Keep the tree-walking interpreter. Address the costs that profiles show
directly, in the interpreter and the value model:
- borrowed member paths;
- lock-free reads of frozen collections (to be proposed as an amendment
  to ADR 0007);
- fewer allocations per call.

Revisit when a profile of a representative workload shows dispatch
(`eval_*` self time) above 25% of a render after those changes.

## Consequences

- One execution engine to keep compatible and safe.
- Optimizations stay local and can each be measured and reverted alone.
- The ceiling of the tree walker remains: a template doing pure
  arithmetic in loops (`control/for_10k_sum`) runs at roughly 200 ns per
  iteration, slower than a VM would. Typical templates spend that time on
  data access and output, not on arithmetic.

## Alternatives considered

- **Bytecode VM with a register machine:** the largest expected gain on
  arithmetic loops, and the largest cost: a second engine, a compiler
  pass, and a new class of bugs (stack effects, jumps) that the fuzzers
  would have to learn.
- **Closure compilation (AST to nested closures):** removes the dispatch
  match at a smaller cost, but keeps every other cost in the profile and
  complicates spans and error reporting.
