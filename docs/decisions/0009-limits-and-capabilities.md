# 0009. Resource limits, cancellation and capabilities

- Status: Accepted
- Date: 2026-12-06

## Context

Scribra must run templates written by untrusted users. Scriban provides
`LoopLimit` (1000 cumulative iterations), `RecursiveLimit` (100),
`LimitToString` (1,048,576 characters) and `ObjectRecursionLimit` (20).
Existing templates rely on these defaults, including their exact error
messages. Hostile templates also need wall-clock, instruction, output and
collection budgets, a way for the host to cancel a render, and a way to
deny access to the outside world.

## Decision

`scribra-runtime::limits` defines the following. A value of `0` or `None`
disables a limit.

| `Limits` field | Default | Notes |
|---|---|---|
| `loop_limit` | `1000` | Cumulative across nested loops and internal iterations of collection builtins. Message: "Exceeding number of iteration limit `N` for loop statement." |
| `recursion_limit` | `100` | Function call and include depth (`Context::enter_recursive`) |
| `limit_to_string` | `1_048_576` | UTF-16 units of a converted string. Also the default output limit. |
| `output_limit` | `None` | `None` means use `limit_to_string`. Output past the limit is truncated with `...` unless `output_limit_throws`. |
| `output_limit_throws`, `string_limit_throws` | `false` | Fail instead of truncating |
| `object_recursion_limit` | `20` | Nesting when formatting or comparing (ADR 0008) |
| `max_instructions` | `None` | Counted in `Context::check_abort` |
| `timeout` | `None` | Checked every 1024 instructions; ignored on `wasm32-unknown-unknown` |
| `max_collection_size` | `None` | `Context::check_collection_size` |
| `max_include_depth` | `64` | "Exceeding the maximum include depth `N`." |

`Limits::unlimited()` (trusted templates) and `Limits::strict()` provide
presets. The strict preset sets loops 100,000, recursion 64, a 4 MiB
throwing output limit, 10M instructions, a 2 s timeout, 100,000 items and
include depth 16.

`CancellationToken` wraps an `Arc<AtomicBool>`. It is passed to
`Template::render_to_output` and checked with the deadline in `check_abort`
(error kind `Cancelled`, message "The operation was canceled.").

`Capabilities { include, clock }` defaults to both `true`, which matches
Scriban: `include` works when a loader is configured, and `date.now` reads
the clock. `Capabilities::none()` denies both and is meant for hostile
templates.
- Denied `include` produces `ErrorKind::Permission`: "Unable to include
  <name>. Including templates is not allowed by the sandbox."
  (`include.rs`).
- Denied clock produces `ErrorKind::Permission`: "Access to the clock is not
  allowed by the sandbox." (`Context::now`).
- When `include` is allowed but no loader is configured, `include` fails
  with Scriban's message ("... No TemplateLoader registered in
  TemplateContext.TemplateLoader").

The native stack is protected separately (ADR 0014), and `ops` caps big
integers (`MAX_BIGINT_BITS`, shifts up to `MAX_SHIFT`).

## Consequences

Positive:
- Defaults reproduce Scriban's limits and messages, so existing templates
  behave the same.
- Each attack in `tests/tests/security.rs` ends in a structured error:
  infinite loops, nested loops, unbounded recursion, exponential string
  growth, huge ranges, huge integers, timeouts, instruction budgets,
  cancellation, output and collection limits, and include recursion.
- Limits are copied into each `Context`, so a host can adjust them per
  render.

Negative:
- The defaults are permissive for hostile input, because no timeout or
  instruction budget is set and both capabilities are on. Hosts must opt in
  with `Limits::strict()` and `Capabilities::none()`.
- Timeout and cancellation are polled every 1024 instructions, not
  preemptively. A single long builtin call is bounded by the other limits,
  not by the clock, unless the builtin calls `Context::check_cancelled`.
- **No process heap limit is claimed.** Memory is bounded indirectly by
  string, output, collection, loop and bigint limits. A host that needs a
  hard memory cap must enforce it outside the engine, for example with a
  separate process or an allocator limit.

## Alternatives considered

- **Secure-by-default capabilities (`include: false`, `clock: false`).**
  Rejected for the default because it breaks Scriban templates that use
  `date.now` or `include` with a configured loader. `none()` is one call
  away.
- **Preemptive timeouts (thread kill or signal).** Not possible safely in
  Rust. Cooperative checks are used instead.
- **Counting memory through a custom global allocator.** Process-wide, and
  intrusive for a library. Rejected.

## Compatibility impact

Defaults and messages for `loop_limit`, `recursion_limit`, `limit_to_string`
and `object_recursion_limit` follow Scriban 7.6.1. The other budgets and the
capability errors have no Scriban counterpart, and they are off or
permissive by default. The upstream fixtures for the reference limits
(for example the recursive-function error fixtures) pass, and the security
tests cover the extensions.
