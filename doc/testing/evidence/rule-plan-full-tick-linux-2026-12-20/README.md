# Linux Full-Tick `RulePlan` Release Benchmark Summary (#9170)

- Environment: `linux` `x86_64` | `rustc 1.96.0 (ac68faa20 2026-05-25)` | profile `release` | logical cores `4`
- Worker SHA-256: `746bd0d22bb836a3ff869ab62a9287cfb768e97de17cf28e4fd26f453f24cd2c`
- Release Threshold Profile (`oasis7.rule_plan.linux_x86_64_4core_spawned_worker.v1`): `all_release_thresholds_satisfied = true`, `production_threshold_approved = true`, `local_33ms_diagnostic_only = true`
- `#8604` Steady-State & Committed State-Progression Verification: `fixed_snapshot_10000_tick_rss_verified = true` (`2` `>= 10,000`-tick RSS-checkpoint scenarios), `advancing_committed_state_verified = true` (`4` committed state-advancing `>= 64`-tick scenarios), `steady_state_10000_tick_verified = false` (`0` advancing `>= 10,000`-tick scenarios), `all_within_8604_512mib_envelope = true`

## Full-Tick Latency, Native Delta, Throughput & Threshold Gate

| Scenario | Mode | State Progression | Rows | Batch | Fanout | Cold (ms) | p50 (ms) | p95 (ms) | p99 (ms) | Native p95 Delta (ms) | Ticks/s | Threshold Pass | Calls | Spawns (Par) | Req/Resp Bytes |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|---:|---:|
| `diamond_r0_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 0 | 256 | 0 | 9.551 | 8.279 | 10.991 | 10.991 | +0.000 | 115.43 | `true` | 0 | 0 (0) | 0/0 |
| `diamond_r0_wasm_synonymous_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 0 | 256 | 0 | 13.841 | 12.141 | 16.414 | 16.414 | +5.422 | 79.88 | `true` | 0 | 0 (0) | 0/0 |
| `diamond_r0_wasm_serial_4mod` | `wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 0 | 256 | 0 | 20.934 | 21.742 | 23.692 | 23.692 | +12.701 | 45.96 | `true` | 0 | 0 (0) | 0/0 |
| `diamond_r0_wasm_parallel_4mod` | `wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 0 | 256 | 0 | 21.668 | 21.965 | 23.684 | 23.684 | +12.693 | 45.14 | `true` | 0 | 0 (0) | 0/0 |
| `diamond_r1_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 1 | 256 | 0 | 8.929 | 8.312 | 9.136 | 9.136 | +0.000 | 117.93 | `true` | 0 | 0 (0) | 0/0 |
| `diamond_r1_wasm_synonymous_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 1 | 256 | 0 | 53.033 | 50.901 | 53.516 | 53.516 | +44.380 | 19.67 | `true` | 16 | 16 (0) | 451248/4064 |
| `diamond_r1_wasm_serial_4mod` | `wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 1 | 256 | 0 | 160.640 | 162.197 | 169.904 | 169.904 | +160.768 | 6.08 | `true` | 64 | 64 (0) | 1662672/16096 |
| `diamond_r1_wasm_parallel_4mod` | `wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 1 | 256 | 0 | 150.041 | 146.573 | 170.444 | 170.444 | +161.308 | 6.70 | `true` | 64 | 64 (64) | 1662672/16096 |
| `diamond_r255_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 255 | 256 | 0 | 8.599 | 8.293 | 9.018 | 9.018 | +0.000 | 119.11 | `true` | 0 | 0 (0) | 0/0 |
| `diamond_r255_wasm_synonymous_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 255 | 256 | 0 | 63.216 | 64.063 | 66.974 | 66.974 | +57.956 | 15.58 | `true` | 16 | 16 (0) | 606736/41920 |
| `diamond_r255_wasm_serial_4mod` | `wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 255 | 256 | 0 | 192.860 | 188.402 | 195.457 | 195.457 | +186.439 | 5.27 | `true` | 64 | 64 (0) | 2000208/125120 |
| `diamond_r255_wasm_parallel_4mod` | `wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 255 | 256 | 0 | 170.728 | 174.201 | 191.791 | 191.791 | +182.773 | 5.67 | `true` | 64 | 64 (64) | 2000208/125120 |
| `diamond_r256_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 256 | 256 | 0 | 8.758 | 8.309 | 8.724 | 8.724 | +0.000 | 120.28 | `true` | 0 | 0 (0) | 0/0 |
| `diamond_r256_wasm_synonymous_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 256 | 256 | 0 | 64.617 | 63.760 | 74.468 | 74.468 | +65.744 | 15.28 | `true` | 16 | 16 (0) | 607328/42064 |
| `diamond_r256_wasm_serial_4mod` | `wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 256 | 256 | 0 | 188.808 | 190.559 | 208.184 | 208.184 | +199.460 | 5.16 | `true` | 64 | 64 (0) | 2001456/125600 |
| `diamond_r256_wasm_parallel_4mod` | `wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 256 | 256 | 0 | 179.483 | 176.898 | 191.064 | 191.064 | +182.340 | 5.64 | `true` | 64 | 64 (64) | 2001456/125600 |
| `diamond_r257_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 257 | 256 | 0 | 9.638 | 8.289 | 11.126 | 11.126 | +0.000 | 114.96 | `true` | 0 | 0 (0) | 0/0 |
| `diamond_r257_wasm_synonymous_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 257 | 256 | 0 | 104.871 | 104.310 | 119.915 | 119.915 | +108.790 | 9.36 | `true` | 32 | 32 (0) | 1058672/46112 |
| `diamond_r257_wasm_serial_4mod` | `wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 257 | 256 | 0 | 336.334 | 334.246 | 345.348 | 345.348 | +334.223 | 2.98 | `true` | 128 | 128 (0) | 3664112/141760 |
| `diamond_r257_wasm_parallel_4mod` | `wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 257 | 256 | 0 | 299.802 | 296.440 | 313.434 | 313.434 | +302.308 | 3.35 | `true` | 128 | 128 (128) | 3664112/141760 |
| `diamond_r4096_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 4096 | 256 | 0 | 8.505 | 8.220 | 9.173 | 9.173 | +0.000 | 120.05 | `true` | 0 | 0 (0) | 0/0 |
| `diamond_r4096_wasm_synonymous_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 4096 | 256 | 0 | 1146.663 | 812.931 | 1369.569 | 1369.569 | +1360.397 | 1.17 | `true` | 256 | 256 (0) | 9721104/716896 |
| `diamond_r4096_wasm_serial_4mod` | `wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 4096 | 256 | 0 | 2767.556 | 2735.049 | 2779.450 | 2779.450 | +2770.278 | 0.37 | `true` | 1024 | 1024 (0) | 32026464/2254688 |
| `diamond_r4096_wasm_parallel_4mod` | `wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 4096 | 256 | 0 | 2489.615 | 2521.858 | 2614.272 | 2614.272 | +2605.100 | 0.40 | `true` | 1024 | 1024 (1024) | 32026464/2254688 |
| `chain4_r256_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 256 | 256 | 0 | 8.656 | 8.498 | 9.280 | 9.280 | +0.000 | 116.71 | `true` | 0 | 0 (0) | 0/0 |
| `chain4_r256_wasm_synonymous_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 256 | 256 | 0 | 65.712 | 64.139 | 70.678 | 70.678 | +61.398 | 15.58 | `true` | 16 | 16 (0) | 607328/42064 |
| `chain4_r256_wasm_serial_4mod` | `wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 256 | 256 | 0 | 189.097 | 193.113 | 199.220 | 199.220 | +189.941 | 5.20 | `true` | 64 | 64 (0) | 1998512/124992 |
| `chain4_r256_wasm_parallel_4mod` | `wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 256 | 256 | 0 | 185.377 | 191.045 | 201.874 | 201.874 | +192.594 | 5.23 | `true` | 64 | 64 (64) | 1998512/124992 |
| `diamond_r256_fanout1_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 256 | 256 | 1 | 22.819 | 20.448 | 23.750 | 23.750 | +0.000 | 48.22 | `true` | 16 | 16 (0) | 57216/1504 |
| `diamond_r256_fanout1_wasm_synonymous_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 256 | 256 | 1 | 75.445 | 76.019 | 90.133 | 90.133 | +66.382 | 12.83 | `true` | 32 | 32 (0) | 664544/43568 |
| `diamond_r256_fanout1_wasm_serial_4mod` | `wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 256 | 256 | 1 | 212.710 | 208.432 | 231.088 | 231.088 | +207.338 | 4.76 | `true` | 80 | 80 (0) | 2058672/127104 |
| `diamond_r256_fanout1_wasm_parallel_4mod` | `wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 256 | 256 | 1 | 188.570 | 193.060 | 209.472 | 209.472 | +185.722 | 5.17 | `true` | 80 | 80 (64) | 2058672/127104 |
| `diamond_r256_fanout2_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 256 | 256 | 2 | 33.834 | 32.019 | 39.784 | 39.784 | +0.000 | 30.46 | `true` | 32 | 32 (0) | 114432/3008 |
| `diamond_r256_fanout2_wasm_synonymous_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 256 | 256 | 2 | 92.373 | 88.806 | 95.313 | 95.313 | +55.530 | 11.17 | `true` | 48 | 48 (0) | 721760/45072 |
| `diamond_r256_fanout2_wasm_serial_4mod` | `wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 256 | 256 | 2 | 317.876 | 311.998 | 351.383 | 351.383 | +311.600 | 3.53 | `true` | 96 | 96 (0) | 2115888/128608 |
| `diamond_r256_fanout2_wasm_parallel_4mod` | `wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 256 | 256 | 2 | 202.440 | 199.990 | 211.173 | 211.173 | +171.389 | 4.98 | `true` | 96 | 96 (64) | 2115888/128608 |
| `f8_factory_wear_r0_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 0 | 256 | 0 | 8.636 | 8.371 | 14.575 | 14.575 | +0.000 | 106.96 | `true` | 0 | 0 (0) | 0/0 |
| `f8_factory_wear_r0_wasm_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 0 | 256 | 0 | 53.695 | 46.374 | 49.908 | 49.908 | +35.333 | 21.31 | `true` | 0 | 0 (0) | 0/0 |
| `f8_factory_wear_r1_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 1 | 256 | 0 | 8.752 | 8.144 | 8.621 | 8.621 | +0.000 | 122.21 | `true` | 0 | 0 (0) | 0/0 |
| `f8_factory_wear_r1_wasm_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 1 | 256 | 0 | 492.281 | 499.663 | 521.348 | 521.348 | +512.727 | 1.99 | `true` | 16 | 16 (0) | 4607696/4288 |
| `f8_factory_wear_r255_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 255 | 256 | 0 | 13.632 | 13.467 | 13.986 | 13.986 | +0.000 | 74.10 | `true` | 0 | 0 (0) | 0/0 |
| `f8_factory_wear_r255_wasm_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 255 | 256 | 0 | 516.566 | 522.112 | 560.998 | 560.998 | +547.012 | 1.90 | `true` | 16 | 16 (0) | 4697184/24480 |
| `f8_factory_wear_r256_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 256 | 256 | 0 | 14.394 | 13.528 | 15.318 | 15.318 | +0.000 | 71.88 | `true` | 0 | 0 (0) | 0/0 |
| `f8_factory_wear_r256_wasm_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 256 | 256 | 0 | 520.699 | 528.292 | 573.000 | 573.000 | +557.682 | 1.87 | `true` | 16 | 16 (0) | 4697504/24576 |
| `f8_factory_wear_r257_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 257 | 256 | 0 | 13.652 | 13.721 | 18.670 | 18.670 | +0.000 | 70.29 | `true` | 0 | 0 (0) | 0/0 |
| `f8_factory_wear_r257_wasm_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 257 | 256 | 0 | 998.115 | 979.754 | 1024.906 | 1024.906 | +1006.236 | 1.02 | `true` | 32 | 32 (0) | 9305280/28864 |
| `f8_factory_wear_r4096_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 4096 | 256 | 0 | 95.921 | 95.545 | 100.801 | 100.801 | +0.000 | 10.40 | `true` | 0 | 0 (0) | 0/0 |
| `f8_factory_wear_r4096_wasm_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 4096 | 256 | 0 | 8027.468 | 7670.345 | 9507.808 | 9507.808 | +9407.007 | 0.13 | `true` | 256 | 256 (0) | 75161264/456576 |
| `steady_10000t_f8_factory_wear_r256_native_v0` | `native_v0` | `fixed_snapshot_shadow_tick` | 256 | 256 | 0 | 13.431 | 13.350 | 14.925 | 21.232 | +0.000 | 73.08 | `true` | 0 | 0 (0) | 0/0 |
| `steady_10000t_f8_factory_wear_r256_wasm_1mod` | `wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 256 | 256 | 0 | 550.763 | 506.028 | 571.108 | 776.861 | +556.183 | 1.94 | `true` | 10000 | 10000 (0) | 2935940000/15360000 |
| `advancing_64t_diamond_r256_native_v0` | `native_v0` | `advancing_committed_state` | 256 | 256 | 0 | 30.496 | 31.702 | 33.023 | 33.784 | +0.000 | 17.51 | `true` | 0 | 0 (0) | 0/0 |
| `advancing_64t_diamond_r256_wasm_synonymous_1mod` | `wasm_synonymous_1mod` | `advancing_committed_state` | 256 | 256 | 0 | 84.327 | 93.492 | 101.345 | 111.076 | +68.322 | 8.16 | `true` | 64 | 64 (0) | 2429621/168256 |
| `advancing_64t_f8_factory_wear_r256_native_v0` | `native_v0` | `advancing_committed_state` | 256 | 256 | 0 | 36.201 | 37.300 | 41.341 | 41.498 | +0.000 | 15.82 | `true` | 0 | 0 (0) | 0/0 |
| `advancing_64t_f8_factory_wear_r256_wasm_1mod` | `wasm_synonymous_1mod` | `advancing_committed_state` | 256 | 256 | 0 | 543.407 | 552.938 | 594.503 | 609.059 | +553.162 | 1.71 | `true` | 64 | 64 (0) | 18790052/98304 |

## Process & Child RSS Observation (KiB)

| Scenario | State Progression | Ticks | Backlog Delta | Parent VmRSS | Parent VmHWM | Waited Child MaxRSS | Cgroup Peak (B) | Exact Tree Peak | `<= 512 MiB` (#8604) | Ckpt 3..10 `<= +16 MiB` |
|---|---|---:|---:|---:|---:|---:|---:|---|---|---|
| `diamond_r0_native_v0` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42584 | 42584 | 29052 | none | `false` | `true` | n/a |
| `diamond_r0_wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42584 | 42584 | 29052 | none | `false` | `true` | n/a |
| `diamond_r0_wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42584 | 42584 | 29052 | none | `false` | `true` | n/a |
| `diamond_r0_wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42584 | 42584 | 29052 | none | `false` | `true` | n/a |
| `diamond_r1_native_v0` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42648 | 42648 | 29052 | none | `false` | `true` | n/a |
| `diamond_r1_wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42648 | 42648 | 29052 | none | `false` | `true` | n/a |
| `diamond_r1_wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42648 | 42648 | 29052 | none | `false` | `true` | n/a |
| `diamond_r1_wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42648 | 42648 | 29052 | none | `false` | `true` | n/a |
| `diamond_r255_native_v0` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42648 | 42648 | 29052 | none | `false` | `true` | n/a |
| `diamond_r255_wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42648 | 42648 | 29052 | none | `false` | `true` | n/a |
| `diamond_r255_wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42648 | 42648 | 29052 | none | `false` | `true` | n/a |
| `diamond_r255_wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42648 | 42648 | 29052 | none | `false` | `true` | n/a |
| `diamond_r256_native_v0` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42648 | 42648 | 29052 | none | `false` | `true` | n/a |
| `diamond_r256_wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42648 | 42648 | 29052 | none | `false` | `true` | n/a |
| `diamond_r256_wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42656 | 42656 | 29052 | none | `false` | `true` | n/a |
| `diamond_r256_wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42648 | 42648 | 29052 | none | `false` | `true` | n/a |
| `diamond_r257_native_v0` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42648 | 42648 | 29052 | none | `false` | `true` | n/a |
| `diamond_r257_wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42648 | 42648 | 29052 | none | `false` | `true` | n/a |
| `diamond_r257_wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42648 | 42648 | 29052 | none | `false` | `true` | n/a |
| `diamond_r257_wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42652 | 42652 | 29052 | none | `false` | `true` | n/a |
| `diamond_r4096_native_v0` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42652 | 42652 | 29052 | none | `false` | `true` | n/a |
| `diamond_r4096_wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42816 | 42824 | 29052 | none | `false` | `true` | n/a |
| `diamond_r4096_wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42812 | 42876 | 29052 | none | `false` | `true` | n/a |
| `diamond_r4096_wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42812 | 42948 | 29052 | none | `false` | `true` | n/a |
| `chain4_r256_native_v0` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42656 | 42656 | 29052 | none | `false` | `true` | n/a |
| `chain4_r256_wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42652 | 42652 | 29052 | none | `false` | `true` | n/a |
| `chain4_r256_wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42660 | 42660 | 29052 | none | `false` | `true` | n/a |
| `chain4_r256_wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 42660 | 42660 | 29052 | none | `false` | `true` | n/a |
| `diamond_r256_fanout1_native_v0` | `fixed_snapshot_shadow_tick` | 16 | -1 | 43292 | 43292 | 29052 | none | `false` | `true` | n/a |
| `diamond_r256_fanout1_wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 43292 | 43292 | 29052 | none | `false` | `true` | n/a |
| `diamond_r256_fanout1_wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 43300 | 43300 | 29052 | none | `false` | `true` | n/a |
| `diamond_r256_fanout1_wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 43304 | 43304 | 29052 | none | `false` | `true` | n/a |
| `diamond_r256_fanout2_native_v0` | `fixed_snapshot_shadow_tick` | 16 | -1 | 43296 | 43296 | 29052 | none | `false` | `true` | n/a |
| `diamond_r256_fanout2_wasm_synonymous_1mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 43296 | 43296 | 29052 | none | `false` | `true` | n/a |
| `diamond_r256_fanout2_wasm_serial_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 43304 | 43304 | 29052 | none | `false` | `true` | n/a |
| `diamond_r256_fanout2_wasm_parallel_4mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 43308 | 43308 | 29052 | none | `false` | `true` | n/a |
| `f8_factory_wear_r0_native_v0` | `fixed_snapshot_shadow_tick` | 16 | -1 | 45016 | 45016 | 29052 | none | `false` | `true` | n/a |
| `f8_factory_wear_r0_wasm_1mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 45192 | 45192 | 29052 | none | `false` | `true` | n/a |
| `f8_factory_wear_r1_native_v0` | `fixed_snapshot_shadow_tick` | 16 | -1 | 45388 | 45388 | 29052 | none | `false` | `true` | n/a |
| `f8_factory_wear_r1_wasm_1mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 45388 | 45388 | 45644 | none | `false` | `true` | n/a |
| `f8_factory_wear_r255_native_v0` | `fixed_snapshot_shadow_tick` | 16 | -1 | 45824 | 45824 | 45644 | none | `false` | `true` | n/a |
| `f8_factory_wear_r255_wasm_1mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 46504 | 46504 | 45644 | none | `false` | `true` | n/a |
| `f8_factory_wear_r256_native_v0` | `fixed_snapshot_shadow_tick` | 16 | -1 | 46628 | 46628 | 45644 | none | `false` | `true` | n/a |
| `f8_factory_wear_r256_wasm_1mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 46688 | 46688 | 45864 | none | `false` | `true` | n/a |
| `f8_factory_wear_r257_native_v0` | `fixed_snapshot_shadow_tick` | 16 | -1 | 46688 | 46688 | 45864 | none | `false` | `true` | n/a |
| `f8_factory_wear_r257_wasm_1mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 46708 | 46708 | 45864 | none | `false` | `true` | n/a |
| `f8_factory_wear_r4096_native_v0` | `fixed_snapshot_shadow_tick` | 16 | -1 | 71572 | 71572 | 45864 | none | `false` | `true` | n/a |
| `f8_factory_wear_r4096_wasm_1mod` | `fixed_snapshot_shadow_tick` | 16 | -1 | 71760 | 71760 | 45932 | none | `false` | `true` | n/a |
| `steady_10000t_f8_factory_wear_r256_native_v0` | `fixed_snapshot_shadow_tick` | 10000 | -1 | 71760 | 71760 | 45932 | none | `false` | `true` | `true` |
| `steady_10000t_f8_factory_wear_r256_wasm_1mod` | `fixed_snapshot_shadow_tick` | 10000 | -1 | 71760 | 71760 | 47368 | none | `false` | `true` | `true` |
| `advancing_64t_diamond_r256_native_v0` | `advancing_committed_state` | 64 | -1 | 81812 | 81812 | 46076 | none | `false` | `true` | n/a |
| `advancing_64t_diamond_r256_wasm_synonymous_1mod` | `advancing_committed_state` | 64 | -1 | 82084 | 82084 | 46076 | none | `false` | `true` | n/a |
| `advancing_64t_f8_factory_wear_r256_native_v0` | `advancing_committed_state` | 64 | -1 | 82788 | 82788 | 46076 | none | `false` | `true` | n/a |
| `advancing_64t_f8_factory_wear_r256_wasm_1mod` | `advancing_committed_state` | 64 | -1 | 82788 | 82788 | 46272 | none | `false` | `true` | n/a |

> Note: Scenarios with `state_progression = advancing_committed_state` seal and install every completed tick into `PagedActionWorld`, submit and drain fresh FIFO actions with zero backlog accumulation (`pending_fifo_backlog_after = 0`), advance `simulation_tick` and `RootSetV1::height`, and run mark-and-sweep page GC at `#8604` `1,000`-tick checkpoints. Scenarios with `state_progression = fixed_snapshot_shadow_tick` isolate per-scale/topology/fanout full-tick evaluation over a fixed baseline snapshot. Parent `VmHWM` and `getrusage(RUSAGE_CHILDREN)` `ru_maxrss` are independent high-water marks and are never summed (`exact_tree_peak = false` unless a dedicated cgroup `memory.peak` is present). `33 ms` remains a local simulator diagnostic indicator while release approval gates on `oasis7.rule_plan.linux_x86_64_4core_spawned_worker.v1`.
