# Benchmark methodology

How Scribra's performance is measured, so that every number in
`docs/performance/` can be reproduced and every comparison between
revisions is fair. The rules in `docs/performance-strategy.md` §4 still
apply: no number is published without the command that produced it, and
no comparison with another engine is made without identical output.

## Tools

All measurements use the `scribra-benchmarks` crate (`benchmarks/`, a
workspace member that is not published and not in `default-members`). Each
tool runs the same 47 workloads, defined once in `benchmarks/src/lib.rs`:

| Tool | Command | Measures |
| --- | --- | --- |
| `verify` | `cargo run -p scribra-benchmarks --release --bin verify` | length and FNV-1a hash of every workload's output; `verify <group/name>` prints one output |
| criterion | `cargo bench -p scribra-benchmarks --bench workloads` | mean time per render (warm), compile, cold (compile + render), buffer reuse, serde model conversion, expression evaluation |
| `latency` | `cargo run -p scribra-benchmarks --release --bin latency` | p50 / p95 / p99 / max of single renders; throughput and tail latency with 1, 2, 4 and 8 threads sharing one template |
| `alloc` | `cargo run -p scribra-benchmarks --release --bin alloc` | allocations and bytes per compile and per render, peak heap per workload, peak heap while streaming 1 KB–100 MB of output, peak heap with N threads |

`alloc` uses `dhat` as its global allocator and runs every workload in its
own child process, because the heap high-water mark is per process.
`latency` sorts the raw samples to compute percentiles (no estimation).

The older suite in `crates/scribra/benches/render.rs` is kept; the numbers
in `docs/performance/` come from the shared workloads.

## Workloads

Data is deterministic: models are built from a 64-bit LCG with fixed seeds,
so every run and every revision renders the same input. The engine keeps
every default limit except `loop_limit: 0`, which would stop the larger
loops; an in-memory loader serves the included partials and one host
function (`double`) is registered.

| Group | Workloads |
| --- | --- |
| basic | static text (2 KB), one variable, ten variables, `a.b.c` member chains, `math.format`, plain number output |
| expression | int, float and boolean arithmetic, conditional, string comparison, string concatenation, interpolation, constant expression, nested builtin calls (1k iterations each) |
| control | 10k-iteration `for` (sum and output), `while`, nested 100×100 loops, member access, script function, host function, builtin, pipe chain, recursive `fib 15` |
| data | `array.sort` (ints, doubles, strings, by member), `filter`, `map` + `join`, `uniq`, `contains`, string pipeline, `regex.replace`, `html.escape`, printing an array, `object.to_json` (1k elements) |
| real | product page with includes (10 and 100 products), the same page through the HTML frontend, transactional email, JSON document (1k items), tabular report (1k and 10k rows), code generation, a page with 10 includes |

The criterion suite also has:

- `compile`: the product page and a generated ~100 KB template, both with byte throughput, plus every `real` workload.
- `cold`: compile and render together.
- `reuse`: render into a reused `String`.
- `serde`: converting a `#[derive(Serialize)]` model, alone and on every render.
- `expression`: evaluating a compiled expression and a compiled script.

## Comparing two revisions

1. Run `verify` on both revisions. They are compared only if every
   workload's hash matches. A workload whose output changed on purpose
   (a bug fix) is reported apart, never as a speedup.
2. Build each revision in its own checkout, so the source being measured
   is fixed for the whole run. The baseline of HEAD was taken from a
   `git worktree`, and the uncommitted tree from an `rsync` snapshot.
3. Run the tools one after another on an idle machine: no builds, tests
   or other benchmarks in parallel. The runner script builds first, then
   runs criterion, `latency` and `alloc` in sequence.
4. Criterion settings: `--warm-up-time 1 --measurement-time 3`, saved with
   `--save-baseline <name>`, so later runs can compare with
   `--baseline <name>`. The reported value is the mean, with its 95%
   confidence interval. Changes inside that noise (about ±2% on this
   machine) are reported as "no change".
5. Allocation counts are deterministic: the same revision gives the same
   count on every run, so a difference of one allocation is real.

Raw outputs are kept under `benchmarks/results/<date>-<rev>/`, with the
criterion JSON (`target/criterion`) of each saved baseline.

## Environment

| | |
| --- | --- |
| CPU | Apple M1 Max (8 performance + 2 efficiency cores) |
| Memory | 64 GiB |
| OS | macOS 15.8.3 (24H241) |
| Compiler | rustc 1.100.1 (20ddd0171 2026-11-25) |
| Profile | `release` as in the workspace `Cargo.toml` (criterion uses `bench`, which inherits it) |
| Features | `scribra` with `serde`, `stdlib`, `html` |

Thread-scaling numbers on this machine stop meaning much above 8 threads,
because the last two cores are efficiency cores.

## Profiling

- **CPU:** macOS `sample <pid> <seconds>` on a release binary looping one
  workload, with debug info enabled through
  `CARGO_PROFILE_RELEASE_DEBUG=line-tables-only`. Time Profiler
  (`xctrace`) was available but was not needed.
- **Allocations:** `dhat` through the `alloc` tool. For a call-site
  breakdown, `dhat::Profiler` can write `dhat-heap.json` (open it in the
  dhat viewer).
- **Build:** `cargo build --timings`. Binary sizes are taken from the
  release CLI binary.

## What is not measured

- Engines in other languages, and Rust engines with different semantics,
  appear only in `docs/performance/` comparisons that state what each
  engine does differently (see `remaining-opportunities.md` for status).
- Windows and Linux. All numbers are from one macOS machine. CI does not
  run benchmarks, because shared runners are too noisy for regression
  gates.
