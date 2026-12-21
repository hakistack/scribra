## Warm render: Scribra vs Scriban 7.6.1 (.NET 10)

| Workload | Scribra p50 | Scriban p50 | Speedup (p50) | Scribra p99 | Scriban p99 | Scribra bytes | Scriban bytes | Bytes ratio |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `basic/static_text` | 417 ns | 42.04 µs | **100.82×** | 541 ns | 190.7 µs | 2.8 KB | 45.6 KB | 16.13× |
| `basic/single_variable` | 1.79 µs | 16.67 µs | **9.31×** | 1.96 µs | 122.9 µs | 3.4 KB | 34.5 KB | 10.13× |
| `basic/multiple_variables` | 2.88 µs | 10.63 µs | **3.69×** | 3.12 µs | 136.3 µs | 3.7 KB | 35.5 KB | 9.69× |
| `basic/nested_member` | 5.42 µs | 13.75 µs | **2.54×** | 5.96 µs | 71.88 µs | 4.3 KB | 37.1 KB | 8.69× |
| `basic/number_format` | 41.46 µs | 77.71 µs | **1.87×** | 61.88 µs | 260.7 µs | 12.7 KB | 60.9 KB | 4.80× |
| `basic/number_output` | 34.62 µs | 53.54 µs | **1.55×** | 53.08 µs | 219.5 µs | 9.7 KB | 53.0 KB | 5.47× |
| `expression/int_arith_1k` | 124.1 µs | 363.4 µs | **2.93×** | 320.9 µs | 696.0 µs | 2.5 KB | 199.1 KB | 81.18× |
| `expression/float_arith_1k` | 124.9 µs | 333.7 µs | **2.67×** | 158.4 µs | 591.3 µs | 2.5 KB | 128.5 KB | 52.38× |
| `expression/bool_logic_1k` | 162.6 µs | 352.8 µs | **2.17×** | 201.0 µs | 601.4 µs | 2.5 KB | 228.8 KB | 93.28× |
| `expression/conditional_1k` | 101.1 µs | 187.3 µs | **1.85×** | 125.5 µs | 458.9 µs | 10.2 KB | 105.4 KB | 10.29× |
| `expression/string_compare_1k` | 87.21 µs | 127.5 µs | **1.46×** | 112.1 µs | 298.2 µs | 3.1 KB | 59.9 KB | 19.47× |
| `expression/string_concat_500` | 87.79 µs | 95.04 µs | **1.08×** | 117.8 µs | 293.5 µs | 260.2 KB | 304.7 KB | 1.17× |
| `expression/interpolation_1k` | 200.0 µs | 292.2 µs | **1.46×** | 258.4 µs | 536.3 µs | 89.5 KB | 364.0 KB | 4.07× |
| `expression/constant_1k` | 85.62 µs | 236.3 µs | **2.76×** | 122.6 µs | 468.0 µs | 10.2 KB | 173.5 KB | 16.93× |
| `expression/nested_calls_1k` | 300.4 µs | 701.4 µs | **2.33×** | 392.9 µs | 971.1 µs | 6.1 KB | 364.4 KB | 59.34× |
| `control/for_10k_sum` | 853.8 µs | 1.86 ms | **2.18×** | 1.02 ms | 2.18 ms | 2.5 KB | 741.5 KB | 302.28× |
| `control/for_10k_output` | 924.9 µs | 1.51 ms | **1.63×** | 1.14 ms | 4.21 ms | 130.2 KB | 891.0 KB | 6.84× |
| `control/while_10k` | 957.2 µs | 2.40 ms | **2.51×** | 1.16 ms | 2.74 ms | 2.5 KB | 741.6 KB | 302.32× |
| `control/nested_loops_100x100` | 809.8 µs | 1.85 ms | **2.28×** | 964.3 µs | 2.13 ms | 2.5 KB | 759.0 KB | 309.42× |
| `control/member_access_10k` | 1.40 ms | 2.75 ms | **1.96×** | 1.58 ms | 3.32 ms | 3.7 KB | 742.9 KB | 199.78× |
| `control/script_function_1k` | 290.8 µs | 641.7 µs | **2.21×** | 411.9 µs | 914.8 µs | 4.3 KB | 482.6 KB | 111.50× |
| `control/host_function_1k` | 182.4 µs | 534.8 µs | **2.93×** | 316.2 µs | 890.4 µs | 6.0 KB | 285.9 KB | 47.52× |
| `control/builtin_1k` | 178.1 µs | 352.5 µs | **1.98×** | 207.3 µs | 599.9 µs | 29.5 KB | 191.5 KB | 6.50× |
| `control/pipe_chain_1k` | 383.4 µs | 937.4 µs | **2.44×** | 442.5 µs | 1.22 ms | 29.7 KB | 443.5 KB | 14.93× |
| `control/recursive_fib_15` | 552.0 µs | 1.02 ms | **1.85×** | 607.9 µs | 1.48 ms | 17.4 KB | 956.8 KB | 55.12× |
| `data/sort_ints_1k` | 42.00 µs | 101.4 µs | **2.41×** | 56.29 µs | 285.0 µs | 52.0 KB | 87.1 KB | 1.67× |
| `data/sort_doubles_1k` | 64.17 µs | 134.4 µs | **2.09×** | 85.58 µs | 417.9 µs | 52.0 KB | 86.8 KB | 1.67× |
| `data/sort_strings_1k` | 156.8 µs | 377.1 µs | **2.40×** | 201.7 µs | 1.94 ms | 96.8 KB | 114.5 KB | 1.18× |
| `data/sort_by_member_1k` | 48.46 µs | 211.5 µs | **4.36×** | 64.38 µs | 3.23 ms | 138.4 KB | 87.6 KB | 0.63× |
| `data/filter_1k` | 114.0 µs | 467.7 µs | **4.10×** | 150.9 µs | 1.18 ms | 53.9 KB | 185.0 KB | 3.43× |
| `data/map_join_1k` | 43.42 µs | 90.08 µs | **2.07×** | 273.7 µs | 297.2 µs | 99.9 KB | 91.1 KB | 0.91× |
| `data/uniq_1k` | 32.42 µs | 53.88 µs | **1.66×** | 242.4 µs | 126.0 µs | 31.2 KB | 36.5 KB | 1.17× |
| `data/contains_1k` | 35.00 µs | 87.88 µs | **2.51×** | 43.42 µs | 292.7 µs | 6.6 KB | 59.2 KB | 8.92× |
| `data/string_ops_1k` | 539.7 µs | 1.19 ms | **2.20×** | 1.25 ms | 1.64 ms | 94.4 KB | 538.3 KB | 5.70× |
| `data/regex_replace_1k` | 100.5 µs | 388.6 µs | **3.87×** | 1.99 ms | 818.6 µs | 60.2 KB | 488.7 KB | 8.12× |
| `data/html_escape_1k` | 200.1 µs | 452.5 µs | **2.26×** | 6.63 ms | 862.6 µs | 28.2 KB | 380.9 KB | 13.49× |
| `data/print_array_1k` | 27.42 µs | 59.88 µs | **2.18×** | 375.6 µs | 326.0 µs | 48.4 KB | 151.3 KB | 3.12× |
| `data/to_json_1k` | 374.3 µs | 1.18 ms | **3.15×** | 7.69 ms | 3.66 ms | 334.6 KB | 517.6 KB | 1.55× |
| `data/date_format_1k` | 511.7 µs | 1.61 ms | **3.15×** | 11.7 ms | 2.86 ms | 133.1 KB | 1.05 MB | 8.08× |
| `data/date_parse_1k` | 621.5 µs | 1.54 ms | **2.48×** | 1.12 ms | 6.73 ms | 8.4 KB | 564.3 KB | 66.88× |
| `real/typical_page_10` | 16.58 µs | 44.83 µs | **2.70×** | 19.21 µs | 373.2 µs | 12.7 KB | 52.0 KB | 4.11× |
| `real/typical_page_100` | 126.2 µs | 305.3 µs | **2.42×** | 302.7 µs | 4.81 ms | 43.1 KB | 165.5 KB | 3.84× |
| `real/email` | 8.88 µs | 29.46 µs | **3.32×** | 10.62 µs | 157.6 µs | 7.9 KB | 41.0 KB | 5.21× |
| `real/json_output_1k` | 803.1 µs | 1.37 ms | **1.71×** | 954.4 µs | 4.09 ms | 310.1 KB | 908.4 KB | 2.93× |
| `real/report_1k` | 1.80 ms | 3.16 ms | **1.76×** | 2.10 ms | 6.01 ms | 536.5 KB | 1.46 MB | 2.79× |
| `real/report_10k` | 18.1 ms | 33.2 ms | **1.84×** | 20.2 ms | 45.3 ms | 4.82 MB | 14.34 MB | 2.97× |
| `real/codegen` | 134.2 µs | 217.2 µs | **1.62×** | 179.5 µs | 499.3 µs | 74.5 KB | 149.3 KB | 2.00× |
| `real/include_heavy` | 8.62 µs | 28.54 µs | **3.31×** | 9.38 µs | 209.0 µs | 15.3 KB | 86.4 KB | 5.65× |

Workloads compared: 48 (all byte-identical). Geometric mean p50 speedup: **2.55×** (min 1.08×, median 2.33×, max 100.82×).

## Concurrent throughput: Scribra vs Scriban 7.6.1

| Workload | Threads | Scribra renders/s | Scribra scaling | Scriban renders/s | Scriban scaling | Speedup | Scribra p99 | Scriban p99 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `typical_page_10` | 1 | 64,210 | 1.00x | 3,855 | 1.00x | **16.66×** | 19.92 µs | 529.5 µs |
| `typical_page_10` | 2 | 87,251 | 1.36x | 6,713 | 1.74x | **13.00×** | 44.08 µs | 753.2 µs |
| `typical_page_10` | 4 | 113,338 | 1.77x | 29,179 | 7.57x | **3.88×** | 91.75 µs | 848.7 µs |
| `typical_page_10` | 8 | 157,933 | 2.46x | 45,477 | 11.80x | **3.47×** | 194.4 µs | 1.79 ms |
| `typical_page_100` | 1 | 7,173 | 1.00x | 3,679 | 1.00x | **1.95×** | 185.1 µs | 608.8 µs |
| `typical_page_100` | 2 | 8,683 | 1.21x | 5,373 | 1.46x | **1.62×** | 418.8 µs | 849.0 µs |
| `typical_page_100` | 4 | 11,060 | 1.54x | 8,370 | 2.27x | **1.32×** | 499.6 µs | 1.72 ms |
| `typical_page_100` | 8 | 14,100 | 1.97x | 7,958 | 2.16x | **1.77×** | 3.60 ms | 6.80 ms |
| `email` | 1 | 108,348 | 1.00x | 37,370 | 1.00x | **2.90×** | 9.71 µs | 76.25 µs |
| `email` | 2 | 154,929 | 1.43x | 66,138 | 1.77x | **2.34×** | 28.50 µs | 232.5 µs |
| `email` | 4 | 187,762 | 1.73x | 79,372 | 2.12x | **2.37×** | 45.46 µs | 460.7 µs |
| `email` | 8 | 157,199 | 1.45x | 107,445 | 2.88x | **1.46×** | 450.8 µs | 671.9 µs |
| `for_10k_output` | 1 | 815 | 1.00x | 642 | 1.00x | **1.27×** | 7.00 ms | 3.78 ms |
| `for_10k_output` | 2 | 1,937 | 2.38x | 1,197 | 1.87x | **1.62×** | 2.21 ms | 6.05 ms |
| `for_10k_output` | 4 | 3,667 | 4.50x | 2,159 | 3.36x | **1.70×** | 2.91 ms | 6.18 ms |
| `for_10k_output` | 8 | 5,302 | 6.50x | 2,935 | 4.57x | **1.81×** | 9.25 ms | 7.48 ms |
