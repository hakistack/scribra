# 0025. Asynchronous rendering through a worker-thread bridge

- Status: Superseded by 0027 (the bridge remains as its fallback)
- Date: 2026-12-21

## Context

Phase 5 of the roadmap asks for asynchronous rendering: templates that call
asynchronous host functions (a database query, an HTTP call) and include
templates from asynchronous loaders (an object store), awaited from an
`async` host without blocking its executor.

The interpreter (ADR 0006) is a synchronous tree walker, and it is not the
only synchronous caller of template code: builtins such as `array.each`,
`array.sort` or `array.filter` call template functions, which may call host
functions. Scriban answers this by generating an asynchronous copy of its
whole evaluator. The options for Scribra were:

1. **A second, asynchronous interpreter** (by hand, or generated from one
   source with a macro). Every evaluation function and every builtin that
   calls back into templates would exist twice, and recursion in `async fn`
   needs a boxed future per call.
2. **Re-running the render.** Abort at the first pending future, await it
   outside, store its result, and render again from the start, replaying
   the stored results. Each await costs a full re-render (quadratic in the
   number of awaits), and synchronous host functions with side effects run
   again on each replay unless their results are recorded too, which breaks
   when they mutate their arguments.
3. **Stackful coroutines** (`corosensei` and similar): run the interpreter
   on its own stack and switch back to the caller at an await. One
   execution, no threads, but an `unsafe`-heavy dependency, no support on
   some targets, and a render future that is `Send` only if everything the
   render touches is.
4. **A worker thread and a bridge.** Run the unchanged synchronous render on
   a worker thread. When host code needs a future's output, the worker hands
   the future to the render's task and waits; the task polls it inside the
   caller's own `poll` (so it runs on the caller's executor) and sends the
   output back.

## Decision

Option 4, behind the facade's `async` feature (no new dependency).

- **Runtime (`scribra-runtime::bridge`).**
  - `RenderTask<T>` is the future of an asynchronous render. It is `Send`,
    `Unpin`, and works with any executor: it only uses the `Waker` it is
    given. `RenderTask::spawn(work)` runs `work(AsyncBridge)` on a worker;
    `RenderTask::ready(value)` is a finished task (used for errors found
    before starting, like a model that does not convert).
  - `AsyncBridge::block_on(future, cancel, remaining)` hands a `Send +
    'static` future to the task and waits on a condition variable for its
    output. It returns `Interrupted::Cancelled` when the task is dropped or
    a cancellation token is cancelled, and `Interrupted::Timeout` when the
    render's deadline passes while waiting. The worker re-checks tokens it
    cannot be notified about every 20 ms.
  - Each submitted future has a generation number. A future the worker gave
    up on (timeout, cancellation) is dropped by the task at its next poll,
    and a late output is never taken for the output of a later future.
  - The task never holds its lock while waking, polling or dropping host
    futures.
  - Panics are re-raised where the caller awaits: a panic on the worker
    (in a synchronous host function) is caught and resumed in `poll`; a
    panicking host future also cancels the worker.
  - Workers come from a small pool: at most 16 idle threads, each exiting
    after 30 s without work.
- **Context.** `Context::set_async_bridge` makes a render asynchronous;
  `Context::block_on(future, span)` returns `None` in a synchronous render
  and maps interruptions to the usual `Cancelled` and `Timeout` errors.
- **Host functions.** `Function::host_async(name, signature, imp)`, where
  `imp` binds arguments synchronously and returns a `BoxFuture`. Typed
  closures use `IntoAsyncFunction` (`Fn(A1..A6) -> impl Future<Output = R>
  + Send`, same `FromValue`/`IntoResult` rules as ADR 0010). In a
  synchronous render they fail with "The function `f` is asynchronous: it
  can only be called by an asynchronous render (`render_async`,
  `evaluate_async`)."
- **Loaders.** `AsyncTemplateLoader` with a synchronous `resolve` (default:
  the name is the path) and an asynchronous `load`, plus `cache_policy` and
  an asynchronous `fingerprint` (ADR 0026). `Environment::async_loader` is
  used when `Environment::loader` is `None`; the builder's `loader` and
  `async_loader` replace each other. A synchronous render that includes
  through it fails with an error naming `render_async`.
- **Facade.** With the `async` feature:
  `Template::render_async`/`render_value_async`,
  `Script::evaluate_async`/`evaluate_value_async`/`evaluate_as_async`/
  `run_value_async`, the same `evaluate_*_async` on `Expression`,
  `Engine::get_template_async`, and `EngineBuilder::async_function`,
  `raw_async_function` and `async_loader`. Dropping a task cancels its
  render through the bridge's cancellation token.

## Consequences

Positive:
- The interpreter, the standard library and the sandbox are unchanged.
  Asynchronous functions work everywhere synchronous ones do, including
  inside builtins that call back into templates, and each runs exactly
  once, in template order.
- Limits apply unchanged. The render's timeout also covers time spent
  waiting for host futures.
- A long synchronous render, or a blocking synchronous loader, no longer
  blocks the executor when started with `render_async`.

Negative:
- Each asynchronous render costs a thread handoff, and each await two.
  Measured on macOS arm64 (release, a minimal executor): a trivial render
  takes about 22 µs asynchronously against 1 µs synchronously, and an
  awaited future that is ready at once adds about 8 µs. That is small next
  to the I/O an asynchronous function exists for, but synchronous rendering
  stays the right choice when nothing needs awaiting.
- One render runs one host future at a time: two independent awaits in a
  template are sequential. Many renders still run concurrently.
- Needs threads: on `wasm32-unknown-unknown` starting an asynchronous
  render panics. Asynchronous rendering for WASM (Phase 9) needs another
  mechanism; option 2 or 3 could be added later behind the same API.
- A worker blocked inside a synchronous host function cannot be
  interrupted; dropping the task only stops it at its next check, as for a
  synchronous render.

## Alternatives considered

Options 1 to 3 above. Option 1 doubles the code that matters most for
compatibility. Option 2 is quadratic and changes how often host code runs.
Option 3 brings `unsafe` stack switching and target limits for a gain (no
thread handoff) that matters only for futures that are ready at once.

## Compatibility impact

None in template output: asynchronous renders run the same interpreter.
Scriban's `RenderAsync` has no language-level differences either. The
public API gains the items listed above, and `Environment` gains the
`async_loader` field (code that builds `Environment` with a struct literal
must add it).
