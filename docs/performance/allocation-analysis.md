# Allocation analysis

Heap allocations per compile and per render, measured with `dhat` as the
global allocator (`cargo run -p scribra-benchmarks --release --bin alloc`).
Counts are deterministic: the same revision gives the same numbers on
every run. Raw data: `benchmarks/results/2026-12-06-390cab5/raw/alloc-*.txt`.

Columns:
- **allocs / bytes:** allocations and bytes requested by one warm
  render (the mean of 10);
- **peak:** heap high-water mark of the process during the workload,
  including the compiled template and the model.

## Per render

| Workload | head allocs | final allocs | head bytes | final bytes | head peak | final peak |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `basic/static_text` | 20 | 20 | 5,160 | 6,136 | 7,596 | 8,572 |
| `basic/number_output` | 1,330 | 530 | 37,671 | 19,223 | 11,016 | 12,240 |
| `expression/int_arith_1k` | 7,039 | 39 | 173,779 | 5,844 | 7,024 | 7,408 |
| `expression/string_compare_1k` | 9,046 | 45 | 190,507 | 6,484 | 53,340 | 54,288 |
| `expression/string_concat_500` | 5,535 | 1,043 | 603,089 | 266,454 | 9,166 | 9,068 |
| `expression/interpolation_1k` | 14,048 | 7,050 | 340,910 | 173,014 | 35,444 | 35,872 |
| `control/for_10k_output` | 80,049 | 51 | 2,006,604 | 136,708 | 71,788 | 72,192 |
| `control/script_function_1k` | 19,049 | 7,050 | 1,158,675 | 950,756 | 169,248 | 169,632 |
| `control/recursive_fib_15` | 23,715 | 13,848 | 1,824,267 | 1,839,804 | 331,300 | 180,984 |
| `data/sort_doubles_1k` | 21,563 | 42 | 436,702 | 93,242 | 84,792 | 85,616 |
| `data/sort_strings_1k` | 21,561 | 1,054 | 587,252 | 147,061 | 85,384 | 86,232 |
| `data/contains_1k` | 1,246 | 148 | 2,434,507 | 10,004 | 53,780 | 54,728 |
| `data/string_ops_1k` | 27,055 | 9,061 | 598,101 | 177,596 | 53,812 | 54,760 |
| `data/html_escape_1k` | 13,170 | 1,287 | 300,809 | 60,923 | 52,812 | 53,760 |
| `real/typical_page_100` | 4,594 | 2,972 | 128,430 | 86,541 | 27,755 | 28,244 |
| `real/html_page_100` | 5,960 | 3,353 | 162,563 | 97,941 | 31,021 | 28,208 |
| `real/email` | 322 | 288 | 13,091 | 12,054 | 21,548 | 22,232 |
| `real/json_output_1k` | 19,052 | 7,054 | 607,197 | 433,406 | 116,768 | 146,128 |
| `real/report_10k` | 679,866 | 459,862 | 18,558,350 | 11,929,825 | 1,600,353 | 1,601,733 |
| `real/codegen` | 3,857 | 1,223 | 211,416 | 113,648 | 39,016 | 39,612 |
| `real/include_heavy` | 407 | 166 | 36,099 | 13,993 | 24,860 | 26,504 |

The full table (47 workloads, three revisions) is `tables.md` in the
results directory.

## Where allocations went

- **Loop bookkeeping** (`wip`, ADR 0020): allocating the `for.*` keys and
  argument vectors on each iteration cost about 7 allocations per
  iteration (`for_10k_sum` 70,039 → 40).
- **Integer output:** one `String` per printed integer
  (`for_10k_output` 10,051 → 51 from `wip`).
- **String operators:** two or three temporary `String`s per comparison
  or concatenation (`string_compare_1k` 2,046 → 45 from `wip`).
- **Sort comparators:** big-integer rationals for every comparison of
  doubles, and `Vec<char>` for strings.
- **Whole-array copies** in `contains`/`limit`/`offset`: `contains_1k`
  went from 2.4 MB to 10 KB requested.
- **Escaping:** a copy of every interpolated string in the HTML frontend
  and in `html.escape`.
- **Includes:** loading and parsing each included template on every
  render (`include_heavy` 369 → 166).

## Small increases

- **Base bytes per render: +976 B** (`static_text` 5,160 → 6,136 B). It
  appears with the ADR 0020 changes (`wip`) and was not investigated
  further. The allocation count is unchanged (20).
- **Output preallocation.** `render_value` reserves the template's static
  text length (capped at 64 KiB) up front. With a different starting
  capacity, the doubling growth of the output `String` can end on a
  larger final buffer: the peak of `json_output_1k` grew from 117 KB to
  146 KB for a 70 KB output, with fewer allocations (19,052 → 7,054).
- **Custom number formats:** 5 more allocations per call, the cost of the
  .NET-compatible digit buffer (`optimization-results.md`, regressions).
  Since reduced to 4.
- **Streaming to a writer:** 8 KiB more for the `BufWriter`, see below.

## Compile

Compilation allocates up to 23% less, and never more, in the measured
workloads:
- `bool_logic_1k`: 79 → 61 allocations;
- `include_heavy`: 63 → 53;
- `email`: 206 → 193;
- templates without operators or string literals: unchanged. The parser no longer builds an error message on every binary operator
and indexer, and string literals without escapes are copied once.

## Streaming

`alloc --stream N` renders a loop producing about N bytes, once into an
`io::sink()` writer through `render_to_writer` and once into a `String`.
Peak heap in bytes:

| Output | head (writer) | final (writer) | head (String) | final (String) |
| ---: | ---: | ---: | ---: | ---: |
| 1 KB | 13,250 | 22,102 | 6,560 | 7,220 |
| 1 MB | 13,250 | 22,102 | 1,545,152 | 1,545,812 |
| 100 MB | 13,250 | 22,102 | 98,571,200 | 98,571,860 |

Rendering to a writer keeps a flat footprint whatever the output size.
The final tree adds the 8 KiB `BufWriter` of `render_to_writer`, a fixed
cost that turns many small writes into few. A `String` holds the whole
output plus growth slack.

## Process-level memory

There is no global memory cap (`security-model.md`). The structures a
template can grow are bounded separately:
- `limit_to_string` and `output_limit` bound strings and output;
- `max_collection_size` bounds collections (unset by default);
- the parser limits bound templates.

Two internal tables that could grow during a render are now bounded:
- the cycle registry, compacted (audit P0 #9);
- the regex cache, 256 entries with single-entry eviction.
