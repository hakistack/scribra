# Benchmark results, 2026-12-06

Three revisions measured in one session on an Apple M1 Max, macOS 15.8.3,
rustc 1.100.1 (see `docs/performance/benchmark-methodology.md`):

| Label | Source |
| --- | --- |
| `head` | commit `390cab5` |
| `wip` | the uncommitted tree before the performance work (small objects, fixed hash, `insert_many`, ...; ADR 0020) |
| `final` | the tree after the performance work |

`raw/verify-*.txt` are identical for the three: every workload produced
the same output, so the timings compare the same work.

| Path | Content |
| --- | --- |
| `raw/criterion-*.txt` | criterion output (`--warm-up-time 1 --measurement-time 3`) |
| `raw/latency-*.txt` | `latency` (percentiles; concurrent throughput) |
| `raw/alloc-*.txt` | `alloc` (dhat counts and peaks) |
| `criterion/` | criterion `estimates.json` of each saved baseline |
| `profiles/` | release-profile experiments (`profiles.txt`: build time and CLI size; `latency-p-*.txt`) and the top-of-stack summaries of the `sample` profiles of the final tree |
| `tables.md` | the tables used in `docs/performance/`, generated with `python3 benchmarks/scripts/tables.py raw head wip final` |

The `head` criterion, latency and alloc runs were taken in an earlier
session the same day, with the same binaries' sources and the same
settings. The `wip` and `final` runs were taken one after the other in the
second session.
