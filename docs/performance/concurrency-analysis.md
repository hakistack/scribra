# Concurrency analysis

How Scribra behaves when several threads render one compiled template over
one shared model. This is the normal server setup: an `Engine` and its
`Template`s built once and shared, with one render per request.

## Model

- `Engine`, `Template` and `Value` are `Send + Sync`. A render owns its
  `Context`: scopes, output, budgets, argument buffers, and the per-render
  include cache.
- Shared between threads during a render:
  - the AST, made of `Arc` nodes and `Arc<str>` names;
  - the `Environment`: builtins, loader, limits, and the include cache of
    ADR 0021;
  - the model's arrays and objects, each an `Arc<RwLock<..>>`, frozen.
- Not shared: the regex cache, which is per thread (ADR 0020).
- Cost of sharing: writes, not reads. Each of these writes to a cache line
  that every thread also writes, and the line moves between cores:
  - cloning an `Arc` (an atomic increment, and a decrement when dropped);
  - taking an `RwLock` read lock (an atomic update of the lock word).

## Measurements

`latency` concurrent section: every thread renders the same template and
model for 1.5 s; renders per second over all threads, and percentiles over
all samples. On this machine 8 threads are the 8 performance cores.

| Workload | Threads | head renders/s | head scaling | final renders/s | final scaling | head p99 | final p99 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `typical_page_10` | 1 | 24,605 | 1.00× | 33,627 | 1.00× | 55.4 µs | 32.8 µs |
| `typical_page_10` | 2 | 32,151 | 1.31× | 52,263 | 1.55× | 121 µs | 78.3 µs |
| `typical_page_10` | 4 | 33,259 | 1.35× | 87,520 | 2.60× | 192 µs | 88.1 µs |
| `typical_page_10` | 8 | 28,590 | 1.16× | 96,263 | 2.86× | 374 µs | 108 µs |
| `typical_page_100` | 1 | 2,793 | 1.00× | 3,762 | 1.00× | 433 µs | 302 µs |
| `typical_page_100` | 2 | 3,783 | 1.35× | 6,483 | 1.72× | 986 µs | 509 µs |
| `typical_page_100` | 4 | 3,740 | 1.34× | 10,886 | 2.89× | 1.49 ms | 592 µs |
| `typical_page_100` | 8 | 2,640 | 0.95× | 12,481 | 3.32× | 6.94 ms | 1.39 ms |
| `email` | 1 | 40,613 | 1.00× | 50,673 | 1.00× | 29.2 µs | 20.9 µs |
| `email` | 4 | 69,530 | 1.71× | 125,922 | 2.49× | 111 µs | 61.0 µs |
| `email` | 8 | 61,443 | 1.51× | 141,759 | 2.80× | 273 µs | 80.2 µs |
| `for_10k_output` | 1 | 199 | 1.00× | 584 | 1.00× | 5.58 ms | 1.86 ms |
| `for_10k_output` | 4 | 467 | 2.34× | 2,307 | 3.95× | 12.0 ms | 1.77 ms |
| `for_10k_output` | 8 | 359 | 1.80× | 4,269 | 7.31× | 26.4 ms | 5.72 ms |

At 8 threads `typical_page_100` went from 2,640 to 12,481 renders per
second (4.7×), while single-thread speed improved 1.35×. The difference is
scaling.

`wip` (ADR 0020 alone) scaled worse than `head` at 8 threads
(`typical_page_100`: 0.65×, `for_10k_output`: 0.69×), even though it was
faster on one thread. A faster single thread only pushes the contended
cache lines harder.

## What changed the scaling

The changes that removed writes to shared memory from the per-statement
and per-call paths:

| Shared write removed | Change |
| --- | --- |
| Indent `Arc<str>` clone on every statement | inline copy for indents up to 22 bytes, clone only at escape markers (`context.rs` `Indent`) |
| `SourceFile` `Arc` clone on every raw block and host call | spare source swapped, borrowed for errors |
| `Function` `Arc` clone before every call | moved, not cloned |
| Script function declaration clone, special names | cached per render |
| Allocations (the allocator's shared state) | integer output, string comparison and concatenation, `html_encode`, include cache |

`for_10k_output` scales almost linearly (7.31× at 8 threads). Its loop now
touches no shared counter: the range, the loop object and the output
belong to the render.

## What still limits it

`typical_page_*` and `email` stop near 3× at 8 threads. Their remaining
shared writes are:

1. **The read lock of every model object or array read.** `product.name`
   takes `product`'s lock, and `products` is read once per iteration.
   `get_path` and `Object::get` are the two largest entries by self time
   in the profile (`profiles/sample-top-page.txt`).
2. **The refcount of every value read from the model.** `Object::get`
   returns a clone: an `Arc<str>` for strings, the `Arc` of nested
   objects.
3. **The per-render copy of the builtins for `date`** (about 50 shared
   refcount increments per render, `remaining-opportunities.md` #3).
4. **The engine include cache's read lock** (one per include, ADR 0021).

Items 1 and 2 need lock-free frozen collections and borrowed member paths
(`remaining-opportunities.md` #1, #2).

Update (ADR 0023): items 1–3 are addressed for sealed data. Models from
`scribra::to_value`, models built with `Object::sealed`/`Array::sealed`,
engine globals and the builtins are read without locks, and `date` uses
a per-render overlay instead of a copy of the builtins. Models that are
only frozen still take a read lock per member read. The tables above
were measured before these changes and have not been re-measured.

## Memory under concurrency

The peak heap of N concurrent `typical_page_100` renders grows linearly
with N (each render owns its context and output), with no shared growth:

| Threads | head | final |
| ---: | ---: | ---: |
| 1 | 19,027 B | 19,516 B |
| 2 | 38,014 B | 38,044 B |
| 4 | 75,671 B | 74,964 B |
| 8 | 139,209 B | 148,534 B |

## Safety notes

- **No new shared mutable state, except the include cache.** That cache is
  an `RwLock` that only holds immutable `Arc<Page>`s. Parsing happens
  outside the lock, and a poisoned lock disables the cache instead of
  panicking.
- **Regex caches stay per thread**, bounded at 256 entries each.
- **`tests/tests/integration.rs`:** covers isolation between concurrent
  renders (`one_template_renders_concurrently_with_isolated_state`) and
  the shared include cache (`include_cache::concurrent_renders_share_the_cache`).
