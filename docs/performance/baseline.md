# Baseline

The reference measurements against which the 2026-12 work is compared.
Method and environment: `benchmark-methodology.md`. Raw data:
`benchmarks/results/2026-12-06-390cab5/` (`head` and `wip`).

Two baselines:

- **`head`:** commit `390cab5`, the last commit before this work.
- **`wip`:** the uncommitted tree as found at the start of this work. It
  already contained the ADR 0020 changes (small objects, fixed hash for
  builtin names, `insert_many`, reused argument vectors, ASCII case
  mapping). Its results show what those changes gave.

All 47 workloads produce byte-identical output in both (`verify`).

## Warm render (criterion mean)

| Workload | head | wip |
| --- | ---: | ---: |
| `basic/static_text` | 956 ns | 960 ns |
| `basic/single_variable` | 2.3 µs | 2.3 µs |
| `basic/nested_member` | 9.9 µs | 8.6 µs |
| `basic/number_format` | 131 µs | 91.3 µs |
| `basic/number_output` | 99.2 µs | 62.3 µs |
| `expression/int_arith_1k` | 686 µs | 370 µs |
| `expression/string_compare_1k` | 578 µs | 281 µs |
| `expression/interpolation_1k` | 704 µs | 393 µs |
| `control/for_10k_sum` | 5.58 ms | 2.48 ms |
| `control/for_10k_output` | 4.99 ms | 2.21 ms |
| `control/member_access_10k` | 7.66 ms | 3.92 ms |
| `control/script_function_1k` | 1.28 ms | 683 µs |
| `control/recursive_fib_15` | 1.43 ms | 1.15 ms |
| `data/sort_ints_1k` | 343 µs | 328 µs |
| `data/sort_strings_1k` | 978 µs | 988 µs |
| `data/contains_1k` | 530 µs | 484 µs |
| `data/regex_replace_1k` | 3.97 ms | 3.87 ms |
| `data/html_escape_1k` | 874 µs | 467 µs |
| `data/print_array_1k` | 201 µs | 199 µs |
| `data/to_json_1k` | 394.6 ms | 394.7 ms |
| `real/typical_page_10` | 40.9 µs | 29.6 µs |
| `real/typical_page_100` | 364 µs | 256 µs |
| `real/html_page_100` | 382 µs | 274 µs |
| `real/email` | 23.9 µs | 18.1 µs |
| `real/json_output_1k` | 2.31 ms | 1.66 ms |
| `real/report_10k` | 49.6 ms | 37.0 ms |
| `real/codegen` | 437 µs | 272 µs |
| `real/include_heavy` | 25.2 µs | 22.7 µs |
| `compile/large_100kb` (≈100 KB) | 1.76 ms | 1.75 ms |

All 88 criterion benchmarks are in `tables.md` of the results directory.

What stands out:

- **`data/to_json_1k`:** 395 ms for 1000 small objects, the quadratic
  length check of audit P0 #6.
- **`data/regex_replace_1k`** (4 ms) and **`data/print_array_1k`** (201 µs):
  the same pattern, at a smaller scale.
- **Loops:** about 7 allocations per iteration at `head`
  (`expression/int_arith_1k`: 7,039 allocations per render), from the
  loop bookkeeping (`for.*` keys, argument vectors). `wip` removed them
  (40 allocations per render). Integer arithmetic itself does not
  allocate for small values, but it goes through the general `BigInt`
  path.
- **`data/sort_*`:** no gain from `wip`. The sort comparator allocates, and
  `wip` did not touch it.

## Latency and concurrency

| Workload | head p50 | head p99 | wip p50 | wip p99 |
| --- | ---: | ---: | ---: | ---: |
| `real/typical_page_10` | 41.5 µs | 50.7 µs | 30.2 µs | 33.8 µs |
| `real/typical_page_100` | 359 µs | 448 µs | 259 µs | 303 µs |
| `real/email` | 23.7 µs | 28.7 µs | 17.9 µs | 19.2 µs |
| `real/report_10k` | 50.4 ms | 61.7 ms | 37.3 ms | 46.9 ms |

Renders per second with one template shared by all threads:

| Workload | Threads | head | head scaling | wip | wip scaling |
| --- | ---: | ---: | ---: | ---: | ---: |
| `typical_page_10` | 1 | 24,605 | 1.00× | 33,583 | 1.00× |
| `typical_page_10` | 4 | 33,259 | 1.35× | 51,843 | 1.54× |
| `typical_page_10` | 8 | 28,590 | 1.16× | 28,231 | 0.84× |
| `typical_page_100` | 8 | 2,640 | 0.95× | 2,515 | 0.65× |
| `for_10k_output` | 8 | 359 | 1.80× | 322 | 0.69× |

The baseline does not scale past 2–4 threads, and at 8 threads it is
slower than with one thread for some workloads. `concurrency-analysis.md`
explains why.

## Allocations

| Workload | head allocs/render | wip allocs/render |
| --- | ---: | ---: |
| `control/for_10k_sum` | 70,039 | 40 |
| `control/for_10k_output` | 80,049 | 10,051 |
| `data/sort_doubles_1k` | 21,563 | 21,558 |
| `real/typical_page_100` | 4,594 | 2,488 |
| `real/report_10k` | 679,866 | 409,864 |

Streaming 100 MB of output into an `io::sink()` writer peaks at 13 KB of
heap in both. Into a `String`, it peaks at 98.6 MB.
