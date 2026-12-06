# 0008. Isolation between renders and reference cycles

- Status: Accepted
- Date: 2026-12-06

## Context

Arrays and objects are `Arc`-shared and mutable (ADR 0007). Two problems
follow:

1. **Isolation.** A compiled template, the engine globals and the host's
   model may be shared by concurrent renders. One render must not be able
   to mutate data that another render sees.
2. **Cycles.** Templates can build cycles, for example
   `a = {}; a.self = a` or `a = [1]; a[1] = a`. With reference counting,
   cycles leak memory. A server rendering hostile templates in a loop would
   grow without bound. Scriban, on a tracing GC, has no leak, and printing
   such a structure fails with "Structure is too deeply nested or contains
   reference loops." once `ObjectRecursionLimit` (20) is exceeded.

## Decision

**Freeze shared data.**
- `serde_bridge::to_value`, used by `Template::render`, `Script::evaluate`,
  `Engine::render` and so on, calls `Value::freeze`. Freezing makes every
  reachable array and object read-only.
- `EngineBuilder::global` freezes each global value, and `build` marks the
  globals' members read-only.
- The stdlib builtin object is frozen (`scribra_stdlib::builtins`).
- `Context::new` makes a per-render copy of each namespace in
  `Environment::per_render_namespaces` (currently `date`; ADR 0013).
- `Engine::new_context` copies the model's top-level entries into a fresh
  per-render global object. Assignments therefore go to the render's own
  scope and shadow model or engine globals, as in Scriban.
- `Template::render_value` with a hand-built `Value` does not freeze it. Its
  top-level object is copied, but nested collections are shared as given.

**Break cycles at the end of a render.**
- Collections created by a render go through `Context::new_array`,
  `new_iterator` and `new_object`. When `Options::break_cycles` is on (the
  default), each is recorded as a `WeakCollection` in `Context::allocated`.
- On `Drop`, `Context::break_cycles` runs:
  1. It clears the render's own scopes.
  2. It upgrades the weak references that are still alive.
  3. It marks everything reachable from host globals and from
     `Context::keep_alive` roots, such as an evaluation result returned to
     the host.
  4. It calls `force_clear` on every live render-allocated collection that
     was not reached.
- Only collections that would otherwise leak are cleared. Collections the
  host still references outside those roots stay intact.

**Bounded traversal.**
- Formatting (`Context::stringify_level`) and comparisons
  (`Context::enter_compare`) count nesting against
  `Limits::object_recursion_limit` (default 20).
- Past the limit they fail with `ErrorKind::ResourceLimit` and the
  reference message "Structure is too deeply nested or contains reference
  loops.". `object.to_json` reports the same message (`scribra-stdlib`
  `object.rs`).

## Consequences

Positive:
- Hostile cyclic templates cannot leak.
  `tests/tests/security.rs::self_referencing_objects_are_rejected_and_dropped`
  repeats cyclic renders 100 times. `self_referencing_arrays_compare_safely`
  checks that structural comparison of cycles terminates.
- Model data is shared across renders without copying, and it cannot be
  mutated (`input_data_is_frozen_and_shared_across_renders`,
  `engine_globals_are_shared_but_never_mutated` in
  `tests/tests/integration.rs`).

Negative:
- The end-of-render sweep costs time proportional to the number of
  collections the render allocated.
- A host that keeps a value created during a render without
  `keep_alive`, for example through a host function stashing it elsewhere,
  may find it cleared if it was only reachable through a cycle.
- Writing to frozen model data is an error, where in Scriban the host's
  own `ScriptObject` would be mutated.

## Alternatives considered

- **Tracing garbage collector or cycle collector crate.** Heavier
  dependency and runtime cost for a problem confined to one render's
  allocations.
- **Deep-copy the model per render.** Simple isolation, but O(model size)
  per render.
- **Arena per render with indices instead of `Arc`.** Removes cycles
  entirely, but values could not outlive the render or cross threads, and
  the host API would be much harder to use.

## Compatibility impact

Printing or comparing self-referencing structures fails with Scriban's
message and limit. Freezing host data makes template writes to model
collections an error. This is a sandboxing choice, not a listed
differential divergence, because the differential suite does not mutate
host data.
