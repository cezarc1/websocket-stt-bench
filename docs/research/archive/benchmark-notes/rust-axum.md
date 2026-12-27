# Rust / Axum Benchmark Notes

> Archived 2026-12-21. These are the run-by-run notes as they stood before the trim; sections headed "current README numbers" are not current. The short, current version is [services/rust-axum/BENCHMARK.md](../../../../services/rust-axum/BENCHMARK.md).

## 2026-12-19 one task per session (current README numbers)

Harness v2, pinned homelab node, image `lean-only`, load generator connecting by Service IP. The session loop was rewritten after a CPU profile (one task per session, no flusher task, channel or lock); the two-task loop it replaced held 6100 / 10500 with 16 connections and 5300 / 10600 with 512 (image `review-fixes`). Evidence and limits: `docs/research/findings.md` items 17 and 18.

| Inference connections | vCPU | Confirmed | First fail | Fails on |
|---|---:|---:|---:|---|
| 16 (`INFERENCE_HTTP_CLIENTS=16`, the README row) | 1 | **7400** | 7600 | newest-frame p50 |
| 16 | 2 | **10800** | 11000 | error rate only (0.35% of flushes); latency gates pass |
| 64 | 1 | below 7400 | 7400 (twice) | newest-frame p50; edge not searched |
| 64 | 2 | **11200** | 11400 | newest-frame p50; no failed calls |
| 512 (default) | 1 | **6400** | 6600 (6500: 1 pass, 1 fail) | newest-frame p50 |
| 512 (default) | 2 | **11800** | 12000 | newest-frame p50 |

## 2026-11-04 run9 (fixed loadgen; current README numbers)

Same node, pod shape, pinning, images of the servers under test (`colocated-rerun`) and SLO as the 2026-11-02/03 runs below; the load generator is the fixed one (`loadgen:harness-7cf15e8`: 4 KiB WebSocket read buffer instead of tungstenite's 128 KiB, which it zero-filled on every read attempt; `TCP_NODELAY` on; harness-integrity verdicts). The old loadgen's own overhead was charged to the server as latency, so every earlier ceiling in this file is understated. One full pass: in-cluster conformance on all 13 servers, then every 1-vCPU and 2-vCPU sweep (`scripts/bench/homelab/campaigns/full-pass.sh`). At every passing point every partial was verified and loadgen send-lag p99 stayed ≤ 5 ms; every sweep was bounded by the server. Single pass, so read each ceiling as ±1 step. Raw logs: `results/homelab/run9-full/` (gitignored).

| Pass | vCPU | Confirmed | First solid fail | Borderline | Fail reason at first solid fail | Server cores at that fail |
|---|---:|---:|---:|---|---|---:|
| run9 | 1 | **5100** | 5300 | 5200 (1/2 pass) | `newest_p95=351>350` | 1.00 |
| run9 | 2 | **8300** | 8400 | 8500 (1/2 pass) | `newest_p50=207>200` | 1.99 |

## 2026-11-02/03 homelab runs (co-located, pinned, correctness-verified)

One k3s node (i9-13900F); server pinned to P-cores 0,2 with a 1- or 2-vCPU quota and 4 GiB, loadgen on 4-11 (8 Tokio workers), inference on 12-15. Two independent full passes (run3, run4) after in-cluster conformance on the same images, plus targeted re-runs where listed (run5: C++ 2 vCPU; run6: OCaml 2 vCPU; run7: re-measured with the step-down sweep fix); the README reports the lowest confirmed value. "Confirmed" = every repeat passed (≥2/2) and the next step failed. Raw logs: `results/homelab/` (gitignored).

| Pass | vCPU | Confirmed | First solid fail | Borderline | Fail reason at first solid fail | Server cores at that fail |
|---|---:|---:|---:|---|---|---:|
| run3 | 1 | **3400** | 3500 | — | `newest_p95=385>350` | 1.00 |
| run4 | 1 | **3350** | 3400 | — | `newest_p95=358>350` | 0.99 |
| run3 | 2 | **5000** | 5050 | — | `newest_p95=364>350` | 1.99 |
| run4 | 2 | **5000** | 5050 | — | `newest_p95=355>350` | 1.99 |

## 2026-10-28 homelab re-run (split nodes, correctness-verified)

Split nodes: server + loadgen on node `cezar-4090`, one 6-CPU inference replica on node `2080` across the LAN; images tagged `gateway-fixes`. Every measured partial was verified client-side (exact stub values + per-session frame continuity) and `correctness_errors` was 0 on every point below. Same harness (`scripts/bench/run_point.sh`: 10 s warmup, 45 s measured, 30 s ramp, 1000 ms spread) and SLO; confirmed = 2/2 passes. Not directly comparable with the earlier single-node sections below, which are kept as history (see the README note).

| Shape | Result | Bottleneck |
|---|---:|---|
| 1 vCPU / 2 GiB | 3300 confirmed (2/2) ↔ 3400 (1 pass / 1 fail) | newest-p95 latency |
| 2 vCPU / 2 GiB | 5350 confirmed (3/3) ↔ 5400 (1 pass / 1 fail) | newest-p50 latency |

Server fix on this branch: a ping/pong before `start` no longer closes 1002.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 |
|---:|---|---:|---:|
| 1 vCPU: 3300 | pass, confirmed (2/2) | 168-169 / 319-322 ms | 1156-1157 / 1318-1322 ms |
| 1 vCPU: 3400 | 1 pass / 1 fail, newest p95 351 | 177-179 / 346-351 ms | 1167-1168 / 1347-1353 ms |
| 1 vCPU: 3500 | fail, newest p50 + p95 | 201 / 407 ms | 1196 / 1417 ms |
| 2 vCPU: 5350 | pass, confirmed (3/3) | 192-195 / 316-320 ms | 1175-1177 / 1312-1314 ms |
| 2 vCPU: 5400 | 1 pass / 1 fail, newest p50 201 | 198-201 / 326-334 ms | 1180-1184 / 1322-1329 ms |
| 2 vCPU: 5500 | fail, newest p50 | 205 / 346 ms | 1188 / 1341 ms |

**A/B on 2 vCPU (why 4250 → 5350).** The `main` image on the same split setup passes 4250 and 5300 (single repeats), so the gain over the earlier 4250 is environmental, not the code change; the exact environmental cause is not isolated.

## Summary (earlier single-node runs)

| Shape | Result | Bottleneck |
|---|---:|---|
| 1 vCPU | 3475 confirmed | CPU / newest p95 |
| 2 vCPU | 4250 confirmed | CPU / latency |

Async Rust is the best balance in this benchmark: 635 raw production LOC and 3475 sessions/vCPU.

## Implementation Shape

Raw production size: 635 LOC across 6 files (`python3 scripts/loc_count.py`).

The server uses Tokio + Axum, `Arc<Semaphore>::new(1)` for the one-inflight invariant, `BytesMut` for zero-copy frame batching, and biased `tokio::select!` to drain partials before reading new frames so backpressure surfaces as oldest-frame latency growth. Serde `deny_unknown_fields` validates the wire protocol.

Rough edges noted in the main review: `Mutex.lock().expect(...)` panics on poisoning, server-local tests are still sparse, and runtime version constants are manually kept in sync with `Cargo.toml`.

## Capacity Evidence

All k3s runs use 1000 ms flush cadence, 10 s warmup, 45 s measured, 30 s ramp, and 1000 ms session-start spread.

**1 vCPU** — confirmed ceiling 3475. The tuned run uses `INFERENCE_HTTP_CLIENTS=512` plus direct flush-loop inference. 3485 and 3500 each produced one clean pass but failed confirmation on newest p95, so they are not headline numbers.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 | Flush lateness p50 / p95 |
|---:|---|---:|---:|---:|
| 3000 | pass | 122 / 188 ms | 1105 / 1171 ms | 53 / 187 ms |
| 3250 | pass | 188 / 342 ms | 1174 / 1336 ms | 210 / 589 ms |
| 3300 | pass | 186 / 342 ms | 1171 / 1333 ms | 195 / 565 ms |
| 3350 | pass | 184 / 336 ms | 1169 / 1330 ms | 204 / 565 ms |
| 3400 | pass | 177 / 331 ms | 1163 / 1328 ms | 208 / 613 ms |
| 3450 | pass, confirmed | 178 / 348 ms | 1168 / 1352 ms | 263 / 737 ms |
| 3475 | pass, confirmed | 167 / 317 ms | 1155 / 1317 ms | 223 / 618 ms |
| 3485 | borderline, confirm failed newest p95 | 185 / 362 ms | 1177 / 1367 ms | 282 / 769 ms |
| 3500 | borderline, confirm failed newest p95 | 192 / 385 ms | 1186 / 1391 ms | 300 / 794 ms |
| 3510 | fail, newest p95 | 183 / 358 ms | 1175 / 1362 ms | 271 / 732 ms |
| 3525 | fail, newest p95 | 186 / 370 ms | 1178 / 1374 ms | 288 / 773 ms |
| 3550 | fail, newest p50+p95, 2 inference errors | 202 / 413 ms | 1197 / 1421 ms | 314 / 883 ms |
| 3600 | fail, newest p50+p95 | 205 / 420 ms | 1200 / 1428 ms | 353 / 923 ms |

**2 vCPU** — bound 4250. 4375 is borderline; latest rerun crossed newest p50 by 1.9 ms. 5000 collapses.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 | Flush lateness p50 / p95 |
|---:|---|---:|---:|---:|
| 4000 | pass | 114 / 185 ms | 1097 / 1163 ms | 45 / 131 ms |
| 4250 | pass | 166 / 262 ms | 1150 / 1246 ms | 116 / 293 ms |
| 4375 | borderline | 202 / 346 ms | 1187 / 1332 ms | 163 / 401 ms |
| 4500 | latency fail | 294 / 593 ms | 1279 / 1579 ms | 176 / 446 ms |
| 5000 | fail, 9 inference errors | 1037 / 1648 ms | 2521 / 3473 ms | 269 / 653 ms |
