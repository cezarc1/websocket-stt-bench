# Java / Helidon Níma Benchmark Notes

> Archived 2026-12-21. These are the run-by-run notes as they stood before the trim; sections headed "current README numbers" are not current. The short, current version is [services/java-helidon-nima/BENCHMARK.md](../../../../services/java-helidon-nima/BENCHMARK.md).

## 2026-11-04 run9 (fixed loadgen; current README numbers)

Same node, pod shape, pinning, images of the servers under test (`colocated-rerun`) and SLO as the 2026-11-02/03 runs below; the load generator is the fixed one (`loadgen:harness-7cf15e8`: 4 KiB WebSocket read buffer instead of tungstenite's 128 KiB, which it zero-filled on every read attempt; `TCP_NODELAY` on; harness-integrity verdicts). The old loadgen's own overhead was charged to the server as latency, so every earlier ceiling in this file is understated. One full pass: in-cluster conformance on all 13 servers, then every 1-vCPU and 2-vCPU sweep (`scripts/bench/homelab/campaigns/full-pass.sh`). At every passing point every partial was verified and loadgen send-lag p99 stayed ≤ 5 ms; every sweep was bounded by the server. Single pass, so read each ceiling as ±1 step. Raw logs: `results/homelab/run9-full/` (gitignored).

| Pass | vCPU | Confirmed | First solid fail | Borderline | Fail reason at first solid fail | Server cores at that fail |
|---|---:|---:|---:|---|---|---:|
| run9 | 1 | **3200** | 3300 | — | `newest_p95=531>350;oldest_p95=6468>1650;err_rate=1.32e-01>1e-5 (2844/21517)` | 0.16 |
| run9 | 2 | **5600** | 5650 | — | `newest_p95=3690>350;oldest_p95=5927>1650;err_rate=1.30e-02>1e-5 (2583/198249)` | 1.87 |

Both edges are tail-latency cliffs rather than gradual degradation: at 1 vCPU 3300 the server stalls (0.16 cores, 2,844 errors, oldest p95 6.5 s); at 2 vCPU 5650 newest p95 jumps to 3.7 s.

## 2026-11-02/03 homelab runs (co-located, pinned, correctness-verified)

One k3s node (i9-13900F); server pinned to P-cores 0,2 with a 1- or 2-vCPU quota and 4 GiB, loadgen on 4-11 (8 Tokio workers), inference on 12-15. Two independent full passes (run3, run4) after in-cluster conformance on the same images, plus targeted re-runs where listed (run5: C++ 2 vCPU; run6: OCaml 2 vCPU; run7: re-measured with the step-down sweep fix); the README reports the lowest confirmed value. "Confirmed" = every repeat passed (≥2/2) and the next step failed. Raw logs: `results/homelab/` (gitignored).

| Pass | vCPU | Confirmed | First solid fail | Borderline | Fail reason at first solid fail | Server cores at that fail |
|---|---:|---:|---:|---|---|---:|
| run3 | 1 | **2600** | 2700 | — | `newest_p50=353>200;newest_p95=2081>350;oldest_p50=1403>1200;oldest_p95=2918>1650;err_rate=3.97e-02>1e-5` | 1.00 |
| run4 | 1 | **2500** | 2600 | — | `newest_p50=235>200;newest_p95=1584>350;oldest_p50=1236>1200;oldest_p95=2558>1650` | 1.00 |
| run3 | 2 | **3900** | 4000 | — | `newest_p50=226>200;newest_p95=1594>350;oldest_p50=1207>1200;oldest_p95=2720>1650;err_rate=3.24e-02>1e-5` | 1.96 |
| run4 | 2 | **4000** | 4100 | — | `newest_p95=606>350` | 1.98 |

## 2026-10-28 homelab re-run (split nodes, correctness-verified)

Split nodes: server + loadgen on node `cezar-4090`, one 6-CPU inference replica on node `2080` across the LAN; images tagged `gateway-fixes`. Every measured partial was verified client-side (exact stub values + per-session frame continuity) and `correctness_errors` was 0 on every point below. Same harness (`scripts/bench/run_point.sh`: 10 s warmup, 45 s measured, 30 s ramp, 1000 ms spread) and SLO; confirmed = 2/2 passes. Not directly comparable with the earlier single-node sections below, which are kept as history (see the README note).

| Shape | Result | Bottleneck |
|---|---:|---|
| 1 vCPU / 2 GiB | 2300 confirmed (2/2) ↔ 2400 (1 pass / 1 fail) | connect timeouts, then tail latency |
| 2 vCPU / 2 GiB | 3600 confirmed (2/2) ↔ 3650 first fail | connect timeouts, then send timeouts |

Server fixes on this branch: fragmented messages are reassembled; Helidon sends (not thread-safe) are serialized behind a bounded-wait lock; pings get pongs; unexpected flush exceptions become error frames.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 |
|---:|---|---:|---:|
| 1 vCPU: 2300 | pass, confirmed (2/2) | 107-108 / 206-211 ms | 1086 / 1236-1243 ms |
| 1 vCPU: 2400 | 1 pass / 1 fail (2 connect timeouts) | 111 / 231-241 ms | 1090-1091 / 1264-1271 ms |
| 1 vCPU: 2500 | 1 pass / 1 fail (5 connect timeouts) | 115-137 / 258-298 ms | 1094-1122 / 1293-1334 ms |
| 1 vCPU: 2600 | fail, latency + 5 connect timeouts | 303 / 3619 ms | 1314 / 6136 ms |
| 2 vCPU: 3600 | pass, confirmed (2/2) | 111-112 / 195-214 ms | 1090-1092 / 1207-1228 ms |
| 2 vCPU: 3650 | fail, 3 connect timeouts | 114 / 221 ms | 1092 / 1245 ms |
| 2 vCPU: 3800 | fail, tail latency + send timeouts | 168 / 1503 ms | 1149 / 2560 ms |

The 1-vCPU edge fails on a handful of connect timeouts (above the 1/100k error budget) while latency still passes; the earlier heap/OOM cliff was not hit in this run's sweep.

## Summary (earlier single-node runs)

| Shape | Result | Bottleneck |
|---|---:|---|
| 1 vCPU / 2 GiB | 2625 upper bound | latency, then heap/OOM cliff |
| 2 vCPU / 2 GiB | 3750 upper bound | tail latency, then heap/OOM cliff |

Java is the strongest GC'd runtime in this benchmark. It stays in the Rust-adjacent band, but higher probes show heap pressure in the Helidon WebSocket read path under the 2 GiB pod limit.

## Implementation Shape

Raw production size: 998 LOC across 18 files (`python3 scripts/loc_count.py`).

The server uses Java 25 instance `void main()`, markdown doc comments, Helidon Níma virtual threads for receive/write/flush work, a one-slot `AtomicBoolean` inflight guard, sealed outbound messages, Jackson records for strict wire mapping, and a bounded four-slot outbox.

## Capacity Evidence

All k3s runs use 1000 ms flush cadence, 10 s warmup, 45 s measured, 30 s ramp, and 1000 ms session-start spread.

**1 vCPU / 2 GiB** — bracketed 2625 pass ↔ 2650 first fail. Artifacts were under `results/java-helidon-nima-1vcpu-2gib-probefix-20260511/`; analyzer input sanitized failed loadgen summaries to strip warning lines before final JSON.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 | Flush lateness p50 / p95 |
|---:|---|---:|---:|---:|
| 2500 | pass | 128 / 282 ms | 1116 / 1327 ms | 21 / 175 ms |
| 2550 | pass | 113 / 237 ms | 1095 / 1260 ms | 2.5 / 133 ms |
| 2600 | pass | 114 / 251 ms | 1097 / 1268 ms | 2.9 / 135 ms |
| 2625 | pass | 117 / 259 ms | 1101 / 1282 ms | 5.4 / 151 ms |
| 2650 | fail, latency | 300 / 4358 ms | 1332 / 6914 ms | 121 / 3049 ms |
| 2750 | fail, protocol errors + heap OOM | 1861 / 3533 ms | 4035 / 5599 ms | 462 / 2550 ms |
| 3000 | fail, protocol errors + heap OOM | 1437 / 4424 ms | 4776 / 5054 ms | 2636 / 2757 ms |

The 2650 point is the first balanced-SLO failure: no loadgen errors, but newest/oldest p50 and p95 all miss. Higher points fail as reliability/memory cliffs with `OutOfMemoryError: Java heap space` in the Helidon timer/listener path.

**2 vCPU / 2 GiB** — bracketed 3750 pass ↔ 3800 first fail. Artifacts were under `results/java-helidon-nima-2vcpu-2gib-20260511/`.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 | Flush lateness p50 / p95 |
|---:|---|---:|---:|---:|
| 3500 | pass | 107 / 185 ms | 1086 / 1179 ms | 0.18 / 75 ms |
| 3750 | pass | 110 / 204 ms | 1091 / 1208 ms | 0.31 / 92 ms |
| 3800 | fail, tail latency | 125 / 2316 ms | 1113 / 4010 ms | 8.6 / 1888 ms |
| 3825 | fail, send timeouts | 134 / 2648 ms | 1138 / 4026 ms | 16 / 1322 ms |
| 3900 | fail, send/close timeouts + heap OOM | 123 / 1620 ms | 1117 / 3219 ms | 5.8 / 862 ms |
| 4000 | fail, send timeouts + heap OOM | 5042 / 7213 ms | 7676 / 9994 ms | 1865 / 6169 ms |

Scale-up is useful but not linear: 2625 to 3750 is a 1.43X lift. The first 2-vCPU failure is tail latency at 3800; higher probes hit send timeout reliability and heap pressure.
