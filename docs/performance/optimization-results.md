# Optimization results

Measured effect of the 2026-12 work. Every number comes from
`benchmarks/results/2026-12-06-390cab5/`:
- **`head`:** commit `390cab5`;
- **`wip`:** the uncommitted tree at the start, with the ADR 0020 changes;
- **`final`:** the tree after this work.

Method: `benchmark-methodology.md`. All 47 workloads produce identical
output in the three revisions (`raw/verify-*.txt`). Ratios are
`head / final`: 2.00× means half the time.

Criterion's noise on this machine is about ±2%. Differences below that
are "no change".

## Summary

| Area | head → final | Main cause |
| --- | --- | --- |
| Real-world templates (warm render) | 1.22×–1.70× faster; `include_heavy` 2.58× | ADR 0020 (`wip`), then allocation-free output, fewer refcount writes, the engine include cache |
| Loops and expressions | 1.6×–3.3× faster | `wip` loop bookkeeping, then the `Int` fast path, borrowed strings, integer output |
| Data builtins | 1.3×–24× faster; `to_json` 770× | linear-time fixes (P0 #6, #7), sort and `uniq` fast paths, in-place reads |
| Concurrency (8 threads, shared template) | `typical_page_100`: 0.95× → 3.32× scaling, 2,640 → 12,481 renders/s | removed shared-`Arc` refcount writes and allocations on the hot path |
| Tail latency (p99) | `report_10k` 61.7 → 45.0 ms; `typical_page_100` 448 → 290 µs | as above |
| Compile | 1.01×–1.12× faster | lexer byte scans, lazy parser messages, `unescape` without copies |

Regressions against `wip`, explained below: `basic/number_format`
+13%, `real/email` +8%, `real/report_*` +2%, `real/typical_page_*` +3–4%.
All come from the `math.format` correctness fix (audit P0 #12).

## Warm render (criterion mean)

| Workload | head | wip | final | head/final |
| --- | ---: | ---: | ---: | ---: |
| `basic/static_text` | 956 ns | 960 ns | 932 ns | 1.03× |
| `basic/nested_member` | 9.9 µs | 8.6 µs | 8.2 µs | 1.22× |
| `basic/number_format` | 131 µs | 91.3 µs | 103 µs | 1.28× |
| `basic/number_output` | 99.2 µs | 62.3 µs | 57.6 µs | 1.72× |
| `expression/int_arith_1k` | 686 µs | 370 µs | 253 µs | 2.71× |
| `expression/float_arith_1k` | 564 µs | 251 µs | 251 µs | 2.25× |
| `expression/bool_logic_1k` | 715 µs | 379 µs | 298 µs | 2.40× |
| `expression/conditional_1k` | 521 µs | 211 µs | 187 µs | 2.79× |
| `expression/string_compare_1k` | 578 µs | 281 µs | 193 µs | 3.00× |
| `expression/string_concat_500` | 359 µs | 214 µs | 148 µs | 2.42× |
| `expression/interpolation_1k` | 704 µs | 393 µs | 389 µs | 1.81× |
| `expression/constant_1k` | 540 µs | 255 µs | 165 µs | 3.27× |
| `expression/nested_calls_1k` | 1.09 ms | 650 µs | 638 µs | 1.71× |
| `control/for_10k_sum` | 5.58 ms | 2.48 ms | 2.08 ms | 2.68× |
| `control/for_10k_output` | 4.99 ms | 2.21 ms | 1.67 ms | 3.00× |
| `control/while_10k` | 5.55 ms | 2.85 ms | 2.25 ms | 2.47× |
| `control/nested_loops_100x100` | 5.84 ms | 2.55 ms | 2.15 ms | 2.71× |
| `control/member_access_10k` | 7.66 ms | 3.92 ms | 3.58 ms | 2.14× |
| `control/script_function_1k` | 1.28 ms | 683 µs | 590 µs | 2.17× |
| `control/host_function_1k` | 764 µs | 385 µs | 347 µs | 2.20× |
| `control/builtin_1k` | 779 µs | 413 µs | 408 µs | 1.91× |
| `control/pipe_chain_1k` | 1.37 ms | 810 µs | 789 µs | 1.74× |
| `control/recursive_fib_15` | 1.43 ms | 1.15 ms | 899 µs | 1.59× |
| `data/sort_ints_1k` | 343 µs | 328 µs | 49.5 µs | 6.92× |
| `data/sort_doubles_1k` | 822 µs | 812 µs | 78.0 µs | 10.55× |
| `data/sort_strings_1k` | 978 µs | 988 µs | 206 µs | 4.75× |
| `data/sort_by_member_1k` | 163 µs | 121 µs | 53.7 µs | 3.04× |
| `data/filter_1k` | 390 µs | 320 µs | 265 µs | 1.47× |
| `data/map_join_1k` | 110 µs | 85.0 µs | 85.8 µs | 1.28× |
| `data/uniq_1k` | 51.0 µs | 50.9 µs | 31.9 µs | 1.60× |
| `data/contains_1k` | 530 µs | 484 µs | 57.4 µs | 9.23× |
| `data/string_ops_1k` | 1.76 ms | 1.10 ms | 1.09 ms | 1.61× |
| `data/regex_replace_1k` | 3.97 ms | 3.87 ms | 162 µs | 24.45× |
| `data/html_escape_1k` | 874 µs | 467 µs | 414 µs | 2.11× |
| `data/print_array_1k` | 201 µs | 199 µs | 52.8 µs | 3.81× |
| `data/to_json_1k` | 394.6 ms | 394.7 ms | 512 µs | 770× |
| `real/typical_page_10` | 40.9 µs | 29.6 µs | 30.9 µs | 1.33× |
| `real/typical_page_100` | 364 µs | 256 µs | 264 µs | 1.38× |
| `real/html_page_100` | 382 µs | 274 µs | 262 µs | 1.46× |
| `real/email` | 23.9 µs | 18.1 µs | 19.6 µs | 1.22× |
| `real/json_output_1k` | 2.31 ms | 1.66 ms | 1.50 ms | 1.55× |
| `real/report_1k` | 4.97 ms | 3.69 ms | 3.77 ms | 1.32× |
| `real/report_10k` | 49.6 ms | 37.0 ms | 37.8 ms | 1.31× |
| `real/codegen` | 437 µs | 272 µs | 257 µs | 1.70× |
| `real/include_heavy` | 25.2 µs | 22.7 µs | 9.7 µs | 2.58× |

`basic/single_variable` and `basic/multiple_variables` change by less than
4%, at about 2–3 µs: context setup dominates them.

## Other groups

| Benchmark | head | wip | final | head/final |
| --- | ---: | ---: | ---: | ---: |
| `compile/typical_page` | 8.3 µs | 8.3 µs | 7.6 µs | 1.10× |
| `compile/large_100kb` | 1.76 ms | 1.75 ms | 1.57 ms | 1.12× |
| `compile/email` | 15.5 µs | 15.6 µs | 13.8 µs | 1.12× |
| `compile/html_page_100` | 14.7 µs | 14.6 µs | 14.6 µs | 1.01× |
| `cold/basic_static_text` | 10.4 µs | 9.5 µs | 4.9 µs | 2.11× |
| `cold/real_typical_page_100` | 366 µs | 265 µs | 272 µs | 1.35× |
| `cold/real_include_heavy` | 29.3 µs | 27.1 µs | 13.9 µs | 2.11× |
| `reuse/typical_page_100` | 362 µs | 253 µs | 261 µs | 1.39× |
| `reuse/include_heavy` | 24.8 µs | 22.3 µs | 9.3 µs | 2.67× |
| `serde/to_value/100` | 60.7 µs | 42.4 µs | 43.3 µs | 1.40× |
| `serde/typical_page_render/100` | 418 µs | 301 µs | 306 µs | 1.37× |
| `expression/evaluate_rule` | 1.4 µs | 1.3 µs | 1.2 µs | 1.17× |
| `expression/evaluate_script` | 1.3 µs | 1.2 µs | 1.1 µs | 1.22× |

`compile/large_100kb` is about 100 KB of template: 1.76 ms → 1.57 ms, that
is 53.5 → 59.9 MiB/s (criterion throughput).

`cold/basic_static_text` halves because the 2 KB static text no longer
goes through the per-character raw-text loop of the lexer.

## Latency and concurrency

| Workload | head p50 | head p99 | final p50 | final p99 |
| --- | ---: | ---: | ---: | ---: |
| `real/typical_page_10` | 41.5 µs | 50.7 µs | 29.6 µs | 32.6 µs |
| `real/typical_page_100` | 359 µs | 448 µs | 263 µs | 290 µs |
| `real/html_page_100` | 378 µs | 438 µs | 260 µs | 320 µs |
| `real/email` | 23.7 µs | 28.7 µs | 19.4 µs | 20.9 µs |
| `real/json_output_1k` | 2.35 ms | 2.84 ms | 1.46 ms | 1.66 ms |
| `real/report_10k` | 50.4 ms | 61.7 ms | 38.2 ms | 45.0 ms |
| `real/include_heavy` | 25.0 µs | 30.3 µs | 9.7 µs | 10.5 µs |

Concurrent throughput and scaling are in `concurrency-analysis.md`.

## Allocations per render

| Workload | head | wip | final |
| --- | ---: | ---: | ---: |
| `expression/string_compare_1k` | 9,046 | 2,046 | 45 |
| `expression/constant_1k` | 8,045 | 1,047 | 47 |
| `control/for_10k_output` | 80,049 | 10,051 | 51 |
| `control/recursive_fib_15` | 23,715 | 17,795 | 13,848 |
| `data/sort_doubles_1k` | 21,563 | 21,558 | 42 |
| `data/contains_1k` (bytes) | 2,434,507 B | 2,410,023 B | 10,004 B |
| `data/html_escape_1k` | 13,170 | 3,172 | 1,287 |
| `real/typical_page_100` | 4,594 | 2,488 | 2,972 |
| `real/report_10k` | 679,866 | 409,864 | 459,862 |
| `real/include_heavy` | 407 | 369 | 166 |

More in `allocation-analysis.md`.

## Contribution of each change

The table attributes the `wip` → `final` gains. It is based on which
workloads moved and on the allocation counts, which are deterministic, not
on one isolated run per change.

| Change | Workloads that moved (wip → final) |
| --- | --- |
| `(Int, Int)` fast path | `int_arith` 370 → 253 µs, `for_10k_sum` 2.48 → 2.08 ms, `while_10k`, `nested_loops`, `recursive_fib_15` |
| Integer and boolean output without allocation | `for_10k_output` 10,051 → 51 allocations, 2.21 → 1.67 ms; `number_output`; `constant_1k` 1,047 → 47 allocations |
| Borrowed string comparison and concatenation | `string_compare_1k` 2,046 → 45 allocations, 281 → 193 µs; `string_concat_500` 214 → 148 µs |
| Script calls without declaration clone or name allocation | `script_function_1k` 683 → 590 µs; `recursive_fib_15` 1.15 ms → 899 µs, peak heap 333 → 181 KB |
| Sort pre-check and fast comparators | `sort_*` 4.7×–10.5× |
| Linear-time stringify, JSON, regex | `print_array`, `to_json`, `regex_replace` |
| In-place `contains`/`limit`/`offset` | `contains_1k` 484 → 57 µs |
| `html_encode` borrowed | `html_escape_1k` 3,172 → 1,287 allocations; `html_page_100` 274 → 262 µs |
| Engine include cache | `include_heavy` 22.7 → 9.7 µs, 369 → 166 allocations |
| Lexer byte scans | `compile/*` 6–12%; `cold/basic_static_text` 9.5 → 4.9 µs |
| Fewer shared refcount writes (indent, source, functions) | concurrency, see `concurrency-analysis.md` |

## Report template (ReportForge comparison)

ReportForge's `compare_with_minijinja` renders 5,000 rows (a `for`, an
`if`, `string.upcase` and a host `format` per active row; two thirds are
active). Each Scribra render converts ReportForge's rows to a model,
renders, and drops the model. Same machine, release builds, times as the
benchmark prints them; it checks that both outputs are identical.

| | MiniJinja | Scribra |
| --- | ---: | ---: |
| Before this work (ReportForge's numbers) | 4.38–4.45 ms | 6.09–6.30 ms |
| After (5 runs) | 4.48–4.59 ms | 3.42–3.51 ms |

A scratch harness with the same template, data and host function split the
Scribra time (medians of 15 runs):

| Part | Time |
| --- | ---: |
| Render over a converted model | 2.58 ms |
| Conversion, render and drop | 3.35–3.40 ms |
| Same, rows built with `Object::sealed` | 3.32–3.36 ms |

About 0.75 ms of the render is ReportForge's own `format` function (decimal
formatting and its allocations). Changes, measured one at a time on the
render alone:

| Change | Before | After |
| --- | ---: | ---: |
| Positional host calls without named-argument handling, scalar loop state | 3,379 µs | 3,124 µs |
| Scope cache for builtin and global names | 3,138 µs | 2,959 µs |
| Pipes into member functions, without building a call node | 3,069 µs | 2,891 µs |
| `eval_value` for expression statements and `if` conditions | 2,884 µs | 2,818 µs |
| `check_abort` split into an inline count and a cold check | 2,833 µs | 2,698 µs |
| `enter_native`/`enter_recursive` split the same way | 2,727 µs | 2,660 µs |
| Innermost loop store looked up first | ~2,624 µs | ~2,599 µs |
| Escape markers without indent work when there is no indent | 2,728 µs | 2,589 µs (noisier run) |
| Names interned per page, compared by address first (with call-path changes made in parallel by another session) | 2,639–2,651 µs | 2,442–2,461 µs |
| Member position hints for small objects | 2,442–2,461 µs | 2,357–2,359 µs |

Name interning alone, criterion against the same tree without it: render
1–11% faster on 33 of 36 render workloads (`real/report_1k` −9.8%,
`real/include_heavy` −8.4%, `real/html_page_100` −7.6%), compile between
−10.5% (`large_100kb`) and +3.1%. A first version with a `HashSet` made
compilation 12–20% slower and was replaced by a bounded list of 64 names.
Member hints: `control/member_access_10k` −4.9%, `real/report_*` −1 to −2%.

After these steps the ReportForge comparison measured 3.29–3.59 ms for
Scribra against 4.60–4.89 ms for MiniJinja (5 runs under heavy system
load, load average 19–30).

Rows are sequential steps, each measured against the build just before it
in the same session; absolute values moved with system load between
steps. Rebuilding identical source moved results by up to 2.3% (code
layout), so changes under about 2% were compared against an identical
rebuild before being kept or discarded (`remaining-opportunities.md`).

## Regressions and their cause

Custom number formats now follow .NET: the first 15 significant digits,
rounded half away from zero (audit P0 #12, a compatibility fix). Getting
those digits (`{:.14e}` and a rounding pass) costs more than the previous
`{:.2}`, which was wrong for some inputs.

The cost is about 0.12 µs and 5 allocations per call (`number_format`,
100 calls: 1,366 → 1,866 allocations, 91 → 103 µs). Every template that
formats prices pays it: `email`, `report_*` (one format per row), and the
product pages.

After the measured session, one allocation per call was removed (rounding
without a temporary vector). Measured on its own: 1,766 allocations and
102 µs p50 for `number_format`. The rest is the price of correct output.

## Release profile experiments

`[profile.release]` variants, measured on the final tree. Build times are
from clean target directories; the CLI binary size is the `scribra`
binary. The release profile kept for this table is `debug = 0`.

| Profile | Build | CLI size | `typical_page_100` p50 | `report_10k` p50 | `json_output_1k` p50 |
| --- | ---: | ---: | ---: | ---: | ---: |
| default | 14 s | 4.75 MB | 265 µs | 38.2 ms | 1.48 ms |
| `lto = "thin"` | 26 s | 4.75 MB | 260 µs | 37.8 ms | 1.44 ms |
| `lto = "fat"`, `codegen-units = 1` | 28 s | 3.54 MB | 275 µs | 39.2 ms | 1.58 ms |
| `opt-level = "z"`, fat LTO, `strip` | 21 s | 2.03 MB | 519 µs | 72.3 ms | 3.08 ms |

Decision: keep the workspace profile as it is.
- **Thin LTO:** about 1–3% faster, inside or near the noise, for almost
  twice the build time.
- **Fat LTO:** no faster on this machine.
- **`opt-level = "z"`:** halves the binary but doubles render time.

Consumers choose their own profile anyway (profiles of dependencies are
ignored). `dependency-analysis.md` lists the recommendations.
