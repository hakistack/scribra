# 0027. Asynchronous rendering by replay on the caller's thread

- Status: Accepted (supersedes the execution model of 0025, which stays as a fallback)
- Date: 2026-12-21

## Context

ADR 0025 ran asynchronous renders on a worker thread and handed each host
future to the render's task. It left three limitations:

1. **Cost.** Every render paid a thread handoff (about 22 µs for a trivial
   render against 1 µs synchronously) and every await two more (about
   8 µs), even for futures that were ready at once.
2. **No concurrency within a render.** Awaits ran one after the other: a
   loop of 20 independent lookups waited 20 times.
3. **No WASM.** The bridge needs threads, which `wasm32-unknown-unknown`
   does not have.

Removing all three needs a render that can stop at a pending future
without a thread of its own. The interpreter is a synchronous tree walker
(ADR 0006, ADR 0022), and builtins call back into it, so an asynchronous
copy of it (Scriban's approach) would double the code that matters most for
compatibility. Stackful coroutines need `unsafe` stack switching and do not
exist on WASM.

## Decision

**Replay.** An asynchronous render runs the unchanged synchronous
interpreter inside its future's `poll`, on the caller's thread. A *pass* is
one complete run of the template on a fresh `Context` attached to the
render's `AsyncRun` (`Context::set_async`).

- **Asynchronous calls** (`Function::host_async`, asynchronous loads) go
  through `AsyncRun`. A call answered earlier gets its recorded answer.
  Otherwise its future is created and polled once, there and then. If it is
  ready, it costs no more than a synchronous call. If it is pending, the
  pass cannot finish: it goes on *speculatively* (below), and the task
  returns `Pending`. When the future completes, the task runs a new pass
  from the start.
- **Exactly once.** Impure host functions (`Effects::Impure`, the default),
  synchronous or not, are recorded in call order. A later pass gets each
  answer back instead of calling again, after checking that the call has the
  same target and the same arguments (a hash). A different path ("An
  asynchronous render took a different path when it ran again") is an error,
  never a silent mix. The clock is recorded the same way, and the random seed
  (`Context::render_seed`) is kept for the render. Templates loaded once stay
  loaded for every pass. The deadline is the render's, not the pass's.
- **Fresh answers.** A recorded value is copied (`fresh_value`: new arrays
  and objects; sealed ones are shared) whenever it is handed to a pass. Changes
  a template makes to a host result therefore never leak into the next pass.
- **Speculation.** After the first pending future, the rest of the pass:
  - skips any statement that needs an answer not known yet. The interpreter
    restores the stacks the statement pushed (`Context::spec_marks`,
    `skip_statement`) and marks the variables it may assign unknown, so
    reading them skips the next statement too;
  - does not call impure functions or read the clock (their values are
    unknown);
  - calls pure functions (`Effects::Pure`: builtins, `pure_function`,
    `pure_async_function`, template loads) and starts their futures at once.

  Those futures run concurrently on the caller's executor. A loop of
  independent pure lookups therefore costs about two passes instead of one
  wait per iteration. Pure calls are recorded by their arguments (strict
  structural equality), so identical calls share one answer. At most
  `MAX_PREFETCHES` (1024) calls start speculatively per render. Output of a
  pass that did not finish is discarded: only a pass that needed no pending
  answer produces the result, and that pass is exactly a synchronous render.
- **The worst case moves to a thread.** A render that keeps stopping on
  impure calls runs one pass per call, each longer than the last. After
  `MAX_REPLAYS` (8) passes, on targets with threads, it finishes on a worker
  thread using ADR 0025's bridge: one more pass, which waits for each future
  instead. The recorded answers and the futures in flight move with it. On
  `wasm32-unknown-unknown` it keeps replaying.
- **Timeouts.** A pass checks the render's deadline as usual. While a task
  waits for host futures, a process-wide timer thread wakes it at the
  deadline (on targets with a clock), and the next pass fails with the
  timeout error.
- **API.** `RenderTask::new(work)` runs passes of `work(&mut AsyncRun)`;
  `RenderTask::ready`; `AsyncRun`; `Effects` with `Function::with_effects` and
  `Function::host_async(name, signature, effects, imp)`; the facade's
  `EngineBuilder::pure_function`, `pure_async_function` and
  `function_value`. Typed asynchronous closures are called when their
  future is first polled, so they may create runtime-bound futures (a
  `tokio::time::sleep`) directly. The public `Context::block_on` and
  `set_async_bridge` of ADR 0025 are removed: the bridge is internal.

## Consequences

Positive (macOS arm64, release, minimal executor):
- A trivial asynchronous render costs 1.09 µs (synchronous: 0.87 µs), down
  from 22 µs. A template with 100 awaits that are ready at once costs 26 µs,
  down from 816 µs.
- 100 pending pure awaits in a loop take 70 µs of CPU and one wait, instead
  of 100 waits in a row. In the tests, 20 lookups of 20 ms each finish in
  about 20 ms.
- No threads: asynchronous rendering works on `wasm32-unknown-unknown`
  (checked by running a render with pending, concurrent futures in Node).
- The interpreter and the standard library are unchanged, apart from a
  statement-level hook and recording points. Every differential case
  (over 20,000) renders identically asynchronously, both in one pass and
  behind a pending call that forces a speculative first pass
  (`tests/tests/async_equivalence.rs`).

Negative:
- Correctness relies on determinism: during one render, functions declared
  pure, host data (`HostData`, ADR 0024) and loaders must give the same
  answers. A function wrongly declared pure is called again in each pass. A
  violation that changes the arguments of a recorded impure call is
  reported. Other violations make the final pass use the newer data, which
  is still one consistent render of it.
- A pass that stops early is wasted work, and so are speculative pure calls
  whose arguments the real run does not use. Both are bounded by the limits,
  by `MAX_PREFETCHES` and by `MAX_REPLAYS`.
- Recording impure synchronous host functions costs a hash and a copy of
  their result in asynchronous renders: 100 such calls added about 10 µs in
  the measurement above. `pure_function` avoids it.
- The render runs inside `poll`: a long render occupies the executor thread
  for as long as it computes, like any synchronous work inside a task.
  Limits (`timeout`, `max_instructions`) stop runaway templates. A host that
  renders very large templates may still use its executor's blocking pool.
- Speculation is best effort. It skips whole statements and marks only
  directly assigned variables unknown. A skipped statement's other effects
  (a template function's global assignments, changes through aliases) are
  not tracked. That only makes speculative calls less accurate; it never
  affects the result.

## Alternatives considered

- **Keep the worker bridge** (ADR 0025): exact and linear, but with the
  three limitations above. It stays as the fallback for many impure waits.
- **An asynchronous copy of the interpreter:** linear and without
  determinism requirements, but it doubles the evaluator, needs boxed
  recursion (slower asynchronous evaluation), and still cannot run
  independent calls concurrently without speculation.
- **Stackful coroutines:** one execution with cheap switches, but `unsafe`
  stack switching, no WASM, and a future that is `Send` only by assertion.
- **Explicit concurrency in the language** (an `await_all` builtin): it
  would diverge from Scriban, and templates would need rewriting. Speculation
  gets the same concurrency for unchanged templates.

## Compatibility impact

None in template output: the final pass is a synchronous render with
recorded answers. Every differential case is checked in both modes. The
public API changes listed above replace ADR 0025's, which was never released.
