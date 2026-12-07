## warm render (criterion mean)

| Workload | head | wip | final | head/final |
| --- | ---: | ---: | ---: | ---: |
| `basic/static_text` | 956 ns | 960 ns | 932 ns | 1.03× |
| `basic/single_variable` | 2.3 µs | 2.3 µs | 2.2 µs | 1.04× |
| `basic/multiple_variables` | 3.5 µs | 3.5 µs | 3.4 µs | 1.02× |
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
| `data/to_json_1k` | 394.6 ms | 394.7 ms | 512 µs | 770.07× |
| `real/typical_page_10` | 40.9 µs | 29.6 µs | 30.9 µs | 1.33× |
| `real/typical_page_100` | 364 µs | 256 µs | 264 µs | 1.38× |
| `real/html_page_100` | 382 µs | 274 µs | 262 µs | 1.46× |
| `real/email` | 23.9 µs | 18.1 µs | 19.6 µs | 1.22× |
| `real/json_output_1k` | 2.31 ms | 1.66 ms | 1.50 ms | 1.55× |
| `real/report_1k` | 4.97 ms | 3.69 ms | 3.77 ms | 1.32× |
| `real/report_10k` | 49.6 ms | 37.0 ms | 37.8 ms | 1.31× |
| `real/codegen` | 437 µs | 272 µs | 257 µs | 1.70× |
| `real/include_heavy` | 25.2 µs | 22.7 µs | 9.7 µs | 2.58× |
| `compile/typical_page` | 8.3 µs | 8.3 µs | 7.6 µs | 1.10× |
| `compile/large_100kb` | 1.76 ms | 1.75 ms | 1.57 ms | 1.12× |
| `compile/typical_page_10` | 8.3 µs | 8.3 µs | 7.5 µs | 1.11× |
| `compile/typical_page_100` | 8.4 µs | 8.3 µs | 7.5 µs | 1.12× |
| `compile/html_page_100` | 14.7 µs | 14.6 µs | 14.6 µs | 1.01× |
| `compile/email` | 15.5 µs | 15.6 µs | 13.8 µs | 1.12× |
| `compile/json_output_1k` | 4.4 µs | 4.3 µs | 4.0 µs | 1.08× |
| `compile/report_1k` | 7.5 µs | 7.5 µs | 7.0 µs | 1.06× |
| `compile/report_10k` | 7.5 µs | 7.5 µs | 7.0 µs | 1.08× |
| `compile/codegen` | 8.2 µs | 8.1 µs | 7.4 µs | 1.11× |
| `compile/include_heavy` | 4.0 µs | 4.0 µs | 3.7 µs | 1.10× |
| `cold/basic_static_text` | 10.4 µs | 9.5 µs | 4.9 µs | 2.11× |
| `cold/basic_single_variable` | 3.0 µs | 2.8 µs | 2.8 µs | 1.06× |
| `cold/basic_multiple_variables` | 6.5 µs | 6.6 µs | 6.4 µs | 1.03× |
| `cold/basic_nested_member` | 24.7 µs | 23.4 µs | 21.8 µs | 1.13× |
| `cold/basic_number_format` | 132 µs | 89.4 µs | 104 µs | 1.27× |
| `cold/basic_number_output` | 102 µs | 63.2 µs | 59.1 µs | 1.73× |
| `cold/real_typical_page_10` | 49.4 µs | 38.3 µs | 37.9 µs | 1.30× |
| `cold/real_typical_page_100` | 366 µs | 265 µs | 272 µs | 1.35× |
| `cold/real_html_page_100` | 393 µs | 290 µs | 278 µs | 1.42× |
| `cold/real_email` | 40.4 µs | 34.5 µs | 33.9 µs | 1.19× |
| `cold/real_json_output_1k` | 2.33 ms | 1.63 ms | 1.50 ms | 1.56× |
| `cold/real_report_1k` | 4.95 ms | 3.71 ms | 3.76 ms | 1.31× |
| `cold/real_report_10k` | 49.0 ms | 36.8 ms | 38.0 ms | 1.29× |
| `cold/real_codegen` | 445 µs | 282 µs | 267 µs | 1.67× |
| `cold/real_include_heavy` | 29.3 µs | 27.1 µs | 13.9 µs | 2.11× |
| `reuse/typical_page_10` | 40.8 µs | 29.3 µs | 29.0 µs | 1.41× |
| `reuse/typical_page_100` | 362 µs | 253 µs | 261 µs | 1.39× |
| `reuse/html_page_100` | 378 µs | 273 µs | 260 µs | 1.46× |
| `reuse/email` | 23.5 µs | 17.6 µs | 19.4 µs | 1.21× |
| `reuse/json_output_1k` | 2.30 ms | 1.62 ms | 1.48 ms | 1.56× |
| `reuse/report_1k` | 4.98 ms | 3.68 ms | 3.77 ms | 1.32× |
| `reuse/report_10k` | 50.3 ms | 37.4 ms | 37.7 ms | 1.33× |
| `reuse/codegen` | 438 µs | 271 µs | 257 µs | 1.71× |
| `reuse/include_heavy` | 24.8 µs | 22.3 µs | 9.3 µs | 2.67× |
| `serde/to_value/10` | 6.8 µs | 4.7 µs | 4.6 µs | 1.47× |
| `serde/typical_page_render/10` | 47.7 µs | 34.6 µs | 34.9 µs | 1.37× |
| `serde/to_value/100` | 60.7 µs | 42.4 µs | 43.3 µs | 1.40× |
| `serde/typical_page_render/100` | 418 µs | 301 µs | 306 µs | 1.37× |
| `expression/evaluate_rule` | 1.4 µs | 1.3 µs | 1.2 µs | 1.17× |
| `expression/evaluate_script` | 1.3 µs | 1.2 µs | 1.1 µs | 1.22× |

## latency p50 / p99

| Workload | head p50 | head p99 | wip p50 | wip p99 | final p50 | final p99 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `basic/static_text` | 1.0 µs | 1.1 µs | 958 ns | 1.1 µs | 958 ns | 1.1 µs |
| `basic/single_variable` | 2.3 µs | 2.5 µs | 2.3 µs | 2.5 µs | 2.2 µs | 2.5 µs |
| `basic/multiple_variables` | 3.5 µs | 4.0 µs | 3.5 µs | 3.8 µs | 3.4 µs | 3.6 µs |
| `basic/nested_member` | 9.8 µs | 10.8 µs | 8.5 µs | 9.2 µs | 8.0 µs | 8.6 µs |
| `basic/number_format` | 129 µs | 154 µs | 90.0 µs | 101 µs | 103 µs | 121 µs |
| `basic/number_output` | 100 µs | 119 µs | 61.7 µs | 67.9 µs | 57.6 µs | 69.4 µs |
| `expression/int_arith_1k` | 683 µs | 750 µs | 364 µs | 396 µs | 253 µs | 294 µs |
| `expression/float_arith_1k` | 555 µs | 613 µs | 251 µs | 273 µs | 247 µs | 269 µs |
| `expression/bool_logic_1k` | 709 µs | 793 µs | 382 µs | 489 µs | 288 µs | 315 µs |
| `expression/conditional_1k` | 522 µs | 592 µs | 211 µs | 236 µs | 184 µs | 203 µs |
| `expression/string_compare_1k` | 580 µs | 640 µs | 276 µs | 306 µs | 192 µs | 215 µs |
| `expression/string_concat_500` | 363 µs | 409 µs | 214 µs | 234 µs | 149 µs | 175 µs |
| `expression/interpolation_1k` | 705 µs | 791 µs | 390 µs | 419 µs | 385 µs | 410 µs |
| `expression/constant_1k` | 544 µs | 603 µs | 256 µs | 287 µs | 163 µs | 178 µs |
| `expression/nested_calls_1k` | 1.10 ms | 1.22 ms | 659 µs | 712 µs | 637 µs | 698 µs |
| `control/for_10k_sum` | 5.52 ms | 5.82 ms | 2.47 ms | 2.63 ms | 2.07 ms | 2.17 ms |
| `control/for_10k_output` | 5.03 ms | 5.33 ms | 2.19 ms | 2.32 ms | 1.65 ms | 1.80 ms |
| `control/while_10k` | 5.49 ms | 5.81 ms | 2.86 ms | 2.98 ms | 2.22 ms | 2.39 ms |
| `control/nested_loops_100x100` | 5.86 ms | 6.24 ms | 2.48 ms | 2.59 ms | 2.14 ms | 2.27 ms |
| `control/member_access_10k` | 7.68 ms | 8.48 ms | 3.92 ms | 4.12 ms | 3.53 ms | 3.70 ms |
| `control/script_function_1k` | 1.29 ms | 1.54 ms | 681 µs | 813 µs | 584 µs | 664 µs |
| `control/host_function_1k` | 753 µs | 842 µs | 383 µs | 417 µs | 343 µs | 373 µs |
| `control/builtin_1k` | 770 µs | 840 µs | 414 µs | 456 µs | 407 µs | 489 µs |
| `control/pipe_chain_1k` | 1.33 ms | 1.45 ms | 809 µs | 892 µs | 783 µs | 875 µs |
| `control/recursive_fib_15` | 1.41 ms | 1.58 ms | 1.14 ms | 1.23 ms | 889 µs | 981 µs |
| `data/sort_ints_1k` | 293 µs | 331 µs | 291 µs | 331 µs | 49.4 µs | 53.8 µs |
| `data/sort_doubles_1k` | 787 µs | 889 µs | 821 µs | 922 µs | 78.7 µs | 88.6 µs |
| `data/sort_strings_1k` | 974 µs | 1.07 ms | 972 µs | 1.08 ms | 206 µs | 244 µs |
| `data/sort_by_member_1k` | 162 µs | 205 µs | 119 µs | 132 µs | 54.1 µs | 59.9 µs |
| `data/filter_1k` | 392 µs | 481 µs | 320 µs | 352 µs | 268 µs | 310 µs |
| `data/map_join_1k` | 107 µs | 138 µs | 85.3 µs | 98.9 µs | 84.6 µs | 96.5 µs |
| `data/uniq_1k` | 51.5 µs | 60.9 µs | 51.3 µs | 58.5 µs | 31.2 µs | 36.7 µs |
| `data/contains_1k` | 534 µs | 598 µs | 482 µs | 531 µs | 57.5 µs | 63.5 µs |
| `data/string_ops_1k` | 1.74 ms | 1.99 ms | 1.13 ms | 1.25 ms | 1.08 ms | 1.18 ms |
| `data/regex_replace_1k` | 3.93 ms | 4.21 ms | 3.84 ms | 4.06 ms | 161 µs | 194 µs |
| `data/html_escape_1k` | 889 µs | 1.00 ms | 470 µs | 523 µs | 406 µs | 453 µs |
| `data/print_array_1k` | 197 µs | 229 µs | 197 µs | 214 µs | 51.1 µs | 56.1 µs |
| `data/to_json_1k` | 392.1 ms | 401.6 ms | 389.4 ms | 414.3 ms | 510 µs | 567 µs |
| `real/typical_page_10` | 41.5 µs | 50.7 µs | 30.2 µs | 33.8 µs | 29.6 µs | 32.6 µs |
| `real/typical_page_100` | 359 µs | 448 µs | 259 µs | 303 µs | 263 µs | 290 µs |
| `real/html_page_100` | 378 µs | 438 µs | 275 µs | 322 µs | 260 µs | 320 µs |
| `real/email` | 23.7 µs | 28.7 µs | 17.9 µs | 19.2 µs | 19.4 µs | 20.9 µs |
| `real/json_output_1k` | 2.35 ms | 2.84 ms | 1.63 ms | 1.90 ms | 1.46 ms | 1.66 ms |
| `real/report_1k` | 4.93 ms | 5.96 ms | 3.70 ms | 4.47 ms | 3.79 ms | 4.30 ms |
| `real/report_10k` | 50.4 ms | 61.7 ms | 37.3 ms | 46.9 ms | 38.2 ms | 45.0 ms |
| `real/codegen` | 432 µs | 488 µs | 284 µs | 320 µs | 259 µs | 313 µs |
| `real/include_heavy` | 25.0 µs | 30.3 µs | 22.8 µs | 24.9 µs | 9.7 µs | 10.5 µs |

## concurrency (renders/s, scaling vs 1 thread, p99)

| Workload | threads | head renders/s | head scaling | head p99 | wip renders/s | wip scaling | wip p99 | final renders/s | final scaling | final p99 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| typical_page_10 | 1 | 24,605 | 1.00x | 55.4 µs | 33,583 | 1.00x | 33.4 µs | 33,627 | 1.00x | 32.8 µs |
| typical_page_10 | 2 | 32,151 | 1.31x | 121 µs | 43,562 | 1.30x | 99.9 µs | 52,263 | 1.55x | 78.3 µs |
| typical_page_10 | 4 | 33,259 | 1.35x | 192 µs | 51,843 | 1.54x | 158 µs | 87,520 | 2.60x | 88.1 µs |
| typical_page_10 | 8 | 28,590 | 1.16x | 374 µs | 28,231 | 0.84x | 380 µs | 96,263 | 2.86x | 108 µs |
| typical_page_100 | 1 | 2,793 | 1.00x | 433 µs | 3,863 | 1.00x | 296 µs | 3,762 | 1.00x | 302 µs |
| typical_page_100 | 2 | 3,783 | 1.35x | 986 µs | 5,185 | 1.34x | 831 µs | 6,483 | 1.72x | 509 µs |
| typical_page_100 | 4 | 3,740 | 1.34x | 1.49 ms | 5,114 | 1.32x | 1.39 ms | 10,886 | 2.89x | 592 µs |
| typical_page_100 | 8 | 2,640 | 0.95x | 6.94 ms | 2,515 | 0.65x | 5.38 ms | 12,481 | 3.32x | 1.39 ms |
| email | 1 | 40,613 | 1.00x | 29.2 µs | 55,225 | 1.00x | 19.4 µs | 50,673 | 1.00x | 20.9 µs |
| email | 2 | 56,108 | 1.38x | 74.0 µs | 75,172 | 1.36x | 60.0 µs | 84,389 | 1.67x | 41.4 µs |
| email | 4 | 69,530 | 1.71x | 111 µs | 66,058 | 1.20x | 101 µs | 125,922 | 2.49x | 61.0 µs |
| email | 8 | 61,443 | 1.51x | 273 µs | 64,898 | 1.18x | 215 µs | 141,759 | 2.80x | 80.2 µs |
| for_10k_output | 1 | 199 | 1.00x | 5.58 ms | 465 | 1.00x | 2.27 ms | 584 | 1.00x | 1.86 ms |
| for_10k_output | 2 | 324 | 1.63x | 9.18 ms | 695 | 1.49x | 6.05 ms | 1,162 | 1.99x | 1.79 ms |
| for_10k_output | 4 | 467 | 2.34x | 12.0 ms | 741 | 1.59x | 10.2 ms | 2,307 | 3.95x | 1.77 ms |
| for_10k_output | 8 | 359 | 1.80x | 26.4 ms | 322 | 0.69x | 33.6 ms | 4,269 | 7.31x | 5.72 ms |

## allocations per render (and bytes)

| Workload | head allocs | head bytes | wip allocs | wip bytes | final allocs | final bytes | peak head | peak wip | peak final |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `basic/static_text` | 20 | 5,160 | 20 | 6,136 | 20 | 6,136 | 7,596 | 8,572 | 8,572 |
| `basic/single_variable` | 41 | 5,616 | 39 | 6,740 | 39 | 6,737 | 9,944 | 11,168 | 11,175 |
| `basic/multiple_variables` | 44 | 5,840 | 42 | 6,964 | 42 | 6,995 | 13,480 | 14,704 | 14,713 |
| `basic/nested_member` | 45 | 6,189 | 43 | 7,313 | 41 | 7,616 | 23,860 | 25,084 | 25,144 |
| `basic/number_format` | 2,463 | 63,167 | 1,366 | 33,339 | 1,866 | 43,168 | 10,904 | 12,128 | 12,128 |
| `basic/number_output` | 1,330 | 37,671 | 630 | 21,123 | 530 | 19,223 | 11,016 | 12,240 | 12,240 |
| `expression/int_arith_1k` | 7,039 | 173,779 | 40 | 5,863 | 39 | 5,844 | 7,024 | 7,408 | 7,408 |
| `expression/float_arith_1k` | 7,041 | 173,789 | 42 | 5,873 | 42 | 5,873 | 6,928 | 7,312 | 7,312 |
| `expression/bool_logic_1k` | 7,039 | 173,779 | 40 | 5,863 | 39 | 5,844 | 7,904 | 8,288 | 8,288 |
| `expression/conditional_1k` | 7,045 | 181,724 | 47 | 13,828 | 47 | 13,828 | 10,620 | 11,024 | 11,024 |
| `expression/string_compare_1k` | 9,046 | 190,507 | 2,046 | 22,503 | 45 | 6,484 | 53,340 | 54,288 | 54,288 |
| `expression/string_concat_500` | 5,535 | 603,089 | 2,036 | 519,453 | 1,043 | 266,454 | 9,166 | 9,574 | 9,068 |
| `expression/interpolation_1k` | 14,048 | 340,910 | 7,050 | 173,014 | 7,050 | 173,014 | 35,444 | 35,872 | 35,872 |
| `expression/constant_1k` | 8,045 | 200,724 | 1,047 | 32,828 | 47 | 13,828 | 10,508 | 10,931 | 10,912 |
| `expression/nested_calls_1k` | 13,041 | 293,788 | 47 | 6,320 | 47 | 6,320 | 7,304 | 8,040 | 8,040 |
| `control/for_10k_sum` | 70,039 | 1,685,779 | 40 | 5,863 | 39 | 5,844 | 6,832 | 7,216 | 7,216 |
| `control/for_10k_output` | 80,049 | 2,006,604 | 10,051 | 326,708 | 51 | 136,708 | 71,788 | 72,211 | 72,192 |
| `control/while_10k` | 70,039 | 1,685,779 | 40 | 5,863 | 39 | 5,844 | 6,696 | 7,080 | 7,080 |
| `control/nested_loops_100x100` | 72,044 | 1,930,547 | 1,545 | 146,631 | 1,544 | 146,612 | 22,612 | 23,240 | 23,240 |
| `control/member_access_10k` | 70,050 | 1,687,223 | 48 | 7,271 | 47 | 7,252 | 9,436 | 9,784 | 9,784 |
| `control/script_function_1k` | 19,049 | 1,158,675 | 9,050 | 1,014,759 | 7,050 | 950,756 | 169,248 | 169,680 | 169,632 |
| `control/host_function_1k` | 10,039 | 213,779 | 43 | 6,183 | 42 | 6,164 | 7,152 | 7,840 | 7,840 |
| `control/builtin_1k` | 13,038 | 277,760 | 3,042 | 64,164 | 3,042 | 64,164 | 7,128 | 7,810 | 7,810 |
| `control/pipe_chain_1k` | 19,039 | 357,779 | 3,047 | 67,439 | 3,046 | 67,420 | 7,432 | 8,293 | 8,293 |
| `control/recursive_fib_15` | 23,715 | 1,824,267 | 17,795 | 1,951,495 | 13,848 | 1,839,804 | 331,300 | 332,832 | 180,984 |
| `data/sort_ints_1k` | 44 | 92,419 | 39 | 93,215 | 38 | 93,196 | 84,792 | 85,616 | 85,616 |
| `data/sort_doubles_1k` | 21,563 | 436,702 | 21,558 | 437,498 | 42 | 93,242 | 84,792 | 85,616 | 85,616 |
| `data/sort_strings_1k` | 21,561 | 587,252 | 21,554 | 588,040 | 1,054 | 147,061 | 85,384 | 86,232 | 86,232 |
| `data/sort_by_member_1k` | 2,057 | 197,738 | 2,052 | 198,598 | 54 | 166,630 | 85,557 | 86,437 | 86,437 |
| `data/filter_1k` | 8,058 | 633,875 | 7,054 | 622,687 | 5,054 | 582,684 | 202,884 | 203,704 | 203,680 |
| `data/map_join_1k` | 1,069 | 161,353 | 1,063 | 162,157 | 1,062 | 162,138 | 84,665 | 85,777 | 85,777 |
| `data/uniq_1k` | 44 | 29,899 | 40 | 30,751 | 40 | 31,824 | 52,412 | 53,360 | 53,360 |
| `data/contains_1k` | 1,246 | 2,434,507 | 249 | 2,410,023 | 148 | 10,004 | 53,780 | 54,728 | 54,728 |
| `data/string_ops_1k` | 27,055 | 598,101 | 9,061 | 177,596 | 9,061 | 177,596 | 53,812 | 54,760 | 54,760 |
| `data/regex_replace_1k` | 2,887 | 98,201 | 2,880 | 98,893 | 2,878 | 98,867 | 53,124 | 54,072 | 54,072 |
| `data/html_escape_1k` | 13,170 | 300,809 | 3,172 | 92,741 | 1,287 | 60,923 | 52,812 | 53,760 | 53,760 |
| `data/print_array_1k` | 1,042 | 71,364 | 1,039 | 71,848 | 1,039 | 71,848 | 51,812 | 52,760 | 52,760 |
| `data/to_json_1k` | 5,159 | 603,683 | 5,155 | 604,535 | 5,154 | 604,516 | 211,240 | 212,112 | 212,112 |
| `real/typical_page_10` | 541 | 20,740 | 325 | 15,947 | 359 | 15,687 | 16,940 | 17,548 | 17,716 |
| `real/typical_page_100` | 4,594 | 128,430 | 2,488 | 78,367 | 2,972 | 86,541 | 27,755 | 28,363 | 28,244 |
| `real/html_page_100` | 5,960 | 162,563 | 3,864 | 112,657 | 3,353 | 97,941 | 31,021 | 31,629 | 28,208 |
| `real/email` | 322 | 13,091 | 231 | 10,788 | 288 | 12,054 | 21,548 | 22,156 | 22,232 |
| `real/json_output_1k` | 19,052 | 607,197 | 9,056 | 399,601 | 7,054 | 433,406 | 116,768 | 117,456 | 146,128 |
| `real/report_1k` | 68,061 | 1,870,656 | 41,059 | 1,111,060 | 46,057 | 1,208,138 | 174,769 | 176,149 | 176,149 |
| `real/report_10k` | 679,866 | 18,558,350 | 409,864 | 10,958,754 | 459,862 | 11,929,825 | 1,600,353 | 1,601,733 | 1,601,733 |
| `real/codegen` | 3,857 | 211,416 | 1,223 | 113,648 | 1,223 | 113,648 | 39,016 | 39,612 | 39,612 |
| `real/include_heavy` | 407 | 36,099 | 369 | 36,615 | 166 | 13,993 | 24,860 | 26,070 | 26,504 |

## compile allocations

| Workload | head allocs | head bytes | wip allocs | wip bytes | final allocs | final bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `basic/static_text` | 8 | 2,484 | 8 | 2,484 | 8 | 2,484 |
| `basic/single_variable` | 11 | 972 | 11 | 972 | 11 | 972 |
| `basic/multiple_variables` | 31 | 7,644 | 31 | 7,644 | 31 | 7,644 |
| `basic/nested_member` | 176 | 21,708 | 176 | 21,708 | 176 | 21,708 |
| `basic/number_format` | 25 | 2,080 | 25 | 2,080 | 24 | 2,076 |
| `basic/number_output` | 22 | 2,636 | 22 | 2,636 | 22 | 2,636 |
| `expression/int_arith_1k` | 48 | 2,851 | 48 | 2,851 | 40 | 2,300 |
| `expression/float_arith_1k` | 36 | 2,569 | 36 | 2,569 | 30 | 2,153 |
| `expression/bool_logic_1k` | 79 | 4,484 | 79 | 4,484 | 61 | 3,248 |
| `expression/conditional_1k` | 35 | 2,267 | 35 | 2,267 | 29 | 1,980 |
| `expression/string_compare_1k` | 38 | 2,715 | 38 | 2,715 | 33 | 2,430 |
| `expression/string_concat_500` | 40 | 2,647 | 40 | 2,647 | 35 | 2,368 |
| `expression/interpolation_1k` | 38 | 2,522 | 38 | 2,522 | 34 | 2,373 |
| `expression/constant_1k` | 38 | 2,317 | 38 | 2,317 | 32 | 1,902 |
| `expression/nested_calls_1k` | 42 | 2,505 | 42 | 2,505 | 38 | 2,226 |
| `control/for_10k_sum` | 36 | 2,353 | 36 | 2,353 | 32 | 2,075 |
| `control/for_10k_output` | 25 | 1,831 | 25 | 1,831 | 23 | 1,690 |
| `control/while_10k` | 34 | 2,121 | 34 | 2,121 | 30 | 1,843 |
| `control/nested_loops_100x100` | 42 | 2,475 | 42 | 2,475 | 36 | 2,060 |
| `control/member_access_10k` | 53 | 3,754 | 53 | 3,754 | 49 | 3,476 |
| `control/script_function_1k` | 47 | 3,407 | 47 | 3,407 | 43 | 3,130 |
| `control/host_function_1k` | 40 | 2,655 | 40 | 2,655 | 36 | 2,378 |
| `control/builtin_1k` | 36 | 2,391 | 36 | 2,391 | 33 | 2,249 |
| `control/pipe_chain_1k` | 42 | 2,418 | 42 | 2,418 | 39 | 2,273 |
| `control/recursive_fib_15` | 52 | 3,423 | 52 | 3,423 | 44 | 2,873 |
| `data/sort_ints_1k` | 20 | 1,148 | 20 | 1,148 | 20 | 1,148 |
| `data/sort_doubles_1k` | 20 | 1,148 | 20 | 1,148 | 20 | 1,148 |
| `data/sort_strings_1k` | 28 | 1,637 | 28 | 1,637 | 27 | 1,636 |
| `data/sort_by_member_1k` | 31 | 1,845 | 31 | 1,845 | 29 | 1,836 |
| `data/filter_1k` | 33 | 2,144 | 33 | 2,144 | 31 | 2,002 |
| `data/map_join_1k` | 31 | 1,833 | 31 | 1,833 | 29 | 1,828 |
| `data/uniq_1k` | 20 | 1,148 | 20 | 1,148 | 20 | 1,148 |
| `data/contains_1k` | 49 | 3,187 | 49 | 3,187 | 44 | 2,906 |
| `data/string_ops_1k` | 40 | 2,888 | 40 | 2,888 | 38 | 2,886 |
| `data/regex_replace_1k` | 33 | 1,870 | 33 | 1,870 | 31 | 1,868 |
| `data/html_escape_1k` | 21 | 1,868 | 21 | 1,868 | 21 | 1,868 |
| `data/print_array_1k` | 9 | 500 | 9 | 500 | 9 | 500 |
| `data/to_json_1k` | 20 | 1,156 | 20 | 1,156 | 20 | 1,156 |
| `real/typical_page_10` | 108 | 12,323 | 108 | 12,323 | 103 | 12,304 |
| `real/typical_page_100` | 108 | 12,323 | 108 | 12,323 | 103 | 12,304 |
| `real/html_page_100` | 304 | 38,857 | 304 | 38,857 | 300 | 38,844 |
| `real/email` | 206 | 22,059 | 206 | 22,059 | 193 | 21,484 |
| `real/json_output_1k` | 56 | 7,412 | 56 | 7,412 | 56 | 7,412 |
| `real/report_1k` | 119 | 9,917 | 119 | 9,917 | 116 | 9,907 |
| `real/report_10k` | 119 | 9,917 | 119 | 9,917 | 116 | 9,907 |
| `real/codegen` | 102 | 11,730 | 102 | 11,730 | 100 | 11,724 |
| `real/include_heavy` | 63 | 6,702 | 63 | 6,702 | 53 | 6,652 |

## streaming peak heap (bytes)

| Output | head sink | head String | wip sink | wip String | final sink | final String |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000 | 13,250 | 6,560 | 13,910 | 7,220 | 22,102 | 7,220 |
| 10,000 | 13,250 | 17,088 | 13,910 | 17,748 | 22,102 | 17,748 |
| 100,000 | 13,250 | 101,312 | 13,910 | 101,972 | 22,102 | 101,972 |
| 1,000,000 | 13,250 | 1,545,152 | 13,910 | 1,545,812 | 22,102 | 1,545,812 |
| 10,000,000 | 13,250 | 12,325,824 | 13,910 | 12,326,484 | 22,102 | 12,326,484 |
| 100,000,000 | 13,250 | 98,571,200 | 13,910 | 98,571,860 | 22,102 | 98,571,860 |

## peak heap with N threads (typical_page_100)

| Threads | head | wip | final |
| ---: | ---: | ---: | ---: |
| 1 | 19,027 | 19,635 | 19,516 |
| 2 | 38,014 | 39,228 | 38,044 |
| 4 | 75,671 | 78,268 | 74,964 |
| 8 | 139,209 | 156,260 | 148,534 |

## other criterion groups

| Benchmark | head | wip | final | head/final |
| --- | ---: | ---: | ---: | ---: |
| `compile/typical_page` | 8.3 µs | 8.3 µs | 7.6 µs | 1.10× |
| `compile/large_100kb` | 1.76 ms | 1.75 ms | 1.57 ms | 1.12× |
| `compile/typical_page_10` | 8.3 µs | 8.3 µs | 7.5 µs | 1.11× |
| `compile/typical_page_100` | 8.4 µs | 8.3 µs | 7.5 µs | 1.12× |
| `compile/html_page_100` | 14.7 µs | 14.6 µs | 14.6 µs | 1.01× |
| `compile/email` | 15.5 µs | 15.6 µs | 13.8 µs | 1.12× |
| `compile/json_output_1k` | 4.4 µs | 4.3 µs | 4.0 µs | 1.08× |
| `compile/report_1k` | 7.5 µs | 7.5 µs | 7.0 µs | 1.06× |
| `compile/report_10k` | 7.5 µs | 7.5 µs | 7.0 µs | 1.08× |
| `compile/codegen` | 8.2 µs | 8.1 µs | 7.4 µs | 1.11× |
| `compile/include_heavy` | 4.0 µs | 4.0 µs | 3.7 µs | 1.10× |
| `cold/basic_static_text` | 10.4 µs | 9.5 µs | 4.9 µs | 2.11× |
| `cold/basic_single_variable` | 3.0 µs | 2.8 µs | 2.8 µs | 1.06× |
| `cold/basic_multiple_variables` | 6.5 µs | 6.6 µs | 6.4 µs | 1.03× |
| `cold/basic_nested_member` | 24.7 µs | 23.4 µs | 21.8 µs | 1.13× |
| `cold/basic_number_format` | 132 µs | 89.4 µs | 104 µs | 1.27× |
| `cold/basic_number_output` | 102 µs | 63.2 µs | 59.1 µs | 1.73× |
| `cold/real_typical_page_10` | 49.4 µs | 38.3 µs | 37.9 µs | 1.30× |
| `cold/real_typical_page_100` | 366 µs | 265 µs | 272 µs | 1.35× |
| `cold/real_html_page_100` | 393 µs | 290 µs | 278 µs | 1.42× |
| `cold/real_email` | 40.4 µs | 34.5 µs | 33.9 µs | 1.19× |
| `cold/real_json_output_1k` | 2.33 ms | 1.63 ms | 1.50 ms | 1.56× |
| `cold/real_report_1k` | 4.95 ms | 3.71 ms | 3.76 ms | 1.31× |
| `cold/real_report_10k` | 49.0 ms | 36.8 ms | 38.0 ms | 1.29× |
| `cold/real_codegen` | 445 µs | 282 µs | 267 µs | 1.67× |
| `cold/real_include_heavy` | 29.3 µs | 27.1 µs | 13.9 µs | 2.11× |
| `reuse/typical_page_10` | 40.8 µs | 29.3 µs | 29.0 µs | 1.41× |
| `reuse/typical_page_100` | 362 µs | 253 µs | 261 µs | 1.39× |
| `reuse/html_page_100` | 378 µs | 273 µs | 260 µs | 1.46× |
| `reuse/email` | 23.5 µs | 17.6 µs | 19.4 µs | 1.21× |
| `reuse/json_output_1k` | 2.30 ms | 1.62 ms | 1.48 ms | 1.56× |
| `reuse/report_1k` | 4.98 ms | 3.68 ms | 3.77 ms | 1.32× |
| `reuse/report_10k` | 50.3 ms | 37.4 ms | 37.7 ms | 1.33× |
| `reuse/codegen` | 438 µs | 271 µs | 257 µs | 1.71× |
| `reuse/include_heavy` | 24.8 µs | 22.3 µs | 9.3 µs | 2.67× |
| `serde/to_value/10` | 6.8 µs | 4.7 µs | 4.6 µs | 1.47× |
| `serde/typical_page_render/10` | 47.7 µs | 34.6 µs | 34.9 µs | 1.37× |
| `serde/to_value/100` | 60.7 µs | 42.4 µs | 43.3 µs | 1.40× |
| `serde/typical_page_render/100` | 418 µs | 301 µs | 306 µs | 1.37× |
