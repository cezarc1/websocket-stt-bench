# Rust / No-Async-Runtime Benchmark Notes

> Archived 2026-12-21. These are the run-by-run notes as they stood before the trim; sections headed "current README numbers" are not current. The short, current version is [services/rust-sync/BENCHMARK.md](../../../../services/rust-sync/BENCHMARK.md).

## 2026-11-04 run9 (fixed loadgen; current README numbers)

Same node, pod shape, pinning, images of the servers under test (`colocated-rerun`) and SLO as the 2026-11-02/03 runs below; the load generator is the fixed one (`loadgen:harness-7cf15e8`: 4 KiB WebSocket read buffer instead of tungstenite's 128 KiB, which it zero-filled on every read attempt; `TCP_NODELAY` on; harness-integrity verdicts). The old loadgen's own overhead was charged to the server as latency, so every earlier ceiling in this file is understated. One full pass: in-cluster conformance on all 13 servers, then every 1-vCPU and 2-vCPU sweep (`scripts/bench/homelab/campaigns/full-pass.sh`). At every passing point every partial was verified and loadgen send-lag p99 stayed ≤ 5 ms; every sweep was bounded by the server. Single pass, so read each ceiling as ±1 step. Raw logs: `results/homelab/run9-full/` (gitignored).

| Pass | vCPU | Confirmed | First solid fail | Borderline | Fail reason at first solid fail | Server cores at that fail |
|---|---:|---:|---:|---|---|---:|
| run9 | 1 | **7500** | 7600 | — | `newest_p50=202>200` | 1.00 |
| run9 | 2 | **8700** | 8900 | 8800 (1/2 pass) | `newest_p50=200>200` | 1.18 |

At 2 vCPU the two-thread design uses about 1.17 cores, unthrottled, so 2 vCPU gives 1.16×; the gate it fails is newest p50 sitting at 200 ms.

## 2026-11-02/03 homelab runs (co-located, pinned, correctness-verified)

One k3s node (i9-13900F); server pinned to P-cores 0,2 with a 1- or 2-vCPU quota and 4 GiB, loadgen on 4-11 (8 Tokio workers), inference on 12-15. Two independent full passes (run3, run4) after in-cluster conformance on the same images, plus targeted re-runs where listed (run5: C++ 2 vCPU; run6: OCaml 2 vCPU; run7: re-measured with the step-down sweep fix); the README reports the lowest confirmed value. "Confirmed" = every repeat passed (≥2/2) and the next step failed. Raw logs: `results/homelab/` (gitignored).

| Pass | vCPU | Confirmed | First solid fail | Borderline | Fail reason at first solid fail | Server cores at that fail |
|---|---:|---:|---:|---|---|---:|
| run3 | 1 | **4800** | 5000 | 4900 (1/2 pass) | `newest_p50=209>200` | 1.00 |
| run4 | 1 | **4800** | 5000 | 4900 (1/2 pass) | `newest_p50=213>200` | 1.00 |
| run3 | 2 | **5100** | 5300 | 5200 (1/2 pass) | `newest_p50=201>200` | 1.14 |
| run4 | 2 | **5200** | 5300 | — | `newest_p50=202>200` | 1.14 |

Two OS threads by design: the server uses about 1.14 of its 2 cores at 2 vCPU (host `/proc/stat` on cores 0,2 agrees), so 2 vCPU adds little. Pinned vs unpinned at 4800 (1 vCPU): 2/2 pass pinned, 2/2 fail unpinned (newest p50 196 → 419-469 ms) — unpinned, the server competed with the loadgen for its cores 4-11.

## 2026-10-28 homelab re-run (split nodes, correctness-verified)

Split nodes: server + loadgen on node `cezar-4090`, one 6-CPU inference replica on node `2080` across the LAN; images tagged `gateway-fixes`. Every measured partial was verified client-side (exact stub values + per-session frame continuity) and `correctness_errors` was 0 on every point below. Same harness (`scripts/bench/run_point.sh`: 10 s warmup, 45 s measured, 30 s ramp, 1000 ms spread) and SLO; confirmed = 2/2 passes. Not directly comparable with the earlier single-node sections below, which are kept as history (see the README note).

| Shape | Result | Bottleneck |
|---|---:|---|
| 1 vCPU / 2 GiB | 3900 confirmed (2/2) ↔ 4000 first fail | newest-p50 latency |
| 2 vCPU / 2 GiB | 4400 confirmed (2/2) ↔ 4500 first fail | newest-p50 latency (WS loop is the heavy thread) |

Server fixes on this branch: a late inference result arriving after a timeout was attached to the next batch (results are now tagged by `oldest_seq`); a Close was missed on readable+writable edge-triggered events; stale response bytes were kept across a retry.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 |
|---:|---|---:|---:|
| 1 vCPU: 3900 | pass, confirmed (2/2) | 193-194 / 271-273 ms | 1175-1177 / 1265 ms |
| 1 vCPU: 4000 | fail, newest p50 | 200 / 278 ms | 1182 / 1273 ms |
| 2 vCPU: 4400 | pass, confirmed (2/2) | 196 / 264-266 ms | 1174-1176 / 1255-1258 ms |
| 2 vCPU: 4500 | fail, newest p50 | 202 / 272 ms | 1184 / 1265 ms |

**A/B on 1 vCPU (why 4400 → 3900).** The `main` image on the split setup matches the fixed image (3900 pass, 4000 and 4400 fail), so the code changes are not the cause. The fixed image with inference co-located also passes 3900 and fails 4400 (single repeats); nothing between those was run co-located, so the split's share of the drop was not bracketed. The rest is environmental (candidates: the new client payload, the loadgen's verification thread on the same node, node/kernel/k3s changes since May) but not isolated. The 2-vCPU lift is 1.13X (4400/3900).

## Summary (earlier single-node runs)

| Shape | Result | Bottleneck |
|---|---:|---|
| 1 vCPU / 2 GiB | 4400 confirmed (2/2) ↔ 4600 first solid fail (2/2) | newest-p50 latency |
| 2 vCPU / 2 GiB | 5500 confirmed (2/2) ↔ 5600 first solid fail (2/2) | newest-p50 latency (WS loop is the heavy thread) |

No async runtime. The server is **two OS threads, each its own `mio`/epoll loop**: a WebSocket loop (thread A) and a dedicated inference loop (thread B), connected by `std::sync::mpsc` + a `mio::Waker`. This is the structural mirror of the C++23 server (uWebSockets loop + a libcurl `std::jthread`). **At 1 vCPU it beats validated C++ (4400 vs 4350, same harness/SLO/cluster)** and is ~27% above async Rust/Axum (3475), on plain HTTP/1.1, with zero external dependencies beyond `mio`/`tungstenite`/`serde`.

## Implementation Shape

Like-for-like size: 870 LoC (the README chart number; it leaves out 462 lines of hand-written HTTP/1.1: `src/http.rs`, `src/inference/slot.rs`, `src/inference/pool.rs`). Raw production size: 1332 LoC across 11 files (`python3 scripts/loc_count.py`) (the +110 over the prior single-loop revision is almost entirely the thread/channel/waker plumbing, now under `src/inference/`).

The path to this result is the finding, in three evidence-driven stages on the identical 1-vCPU / 2-GiB constraint:

1. **Thread-per-connection blocking I/O collapsed at ~825.** Hundreds of OS threads each waking ~50×/s on one CFS-quota'd core throttle-froze the quota (`cpu.stat nr_throttled` 8%→66% over 800→875). The per-connection work was trivial; the scheduler was the wall.
2. **A single hand-rolled `mio`/epoll loop reached 3150.** Removing the freeze exposed the next wall: one inference socket per session created fd fan-out *inside the one loop*. A bounded shared inference connection pool fixed that and got to 3150 (~91% of async Rust).
3. **Splitting inference onto its own OS thread reached 4400 — past C++.** The residual 3150→3475 gap to async Rust was assumed to be hand-rolled `mio` + HTTP/1.1 vs Tokio + `reqwest` HTTP/2. **That assumption was wrong.** The real ceiling was *cooperative single-loop contention*: inference connect/send/recv/JSON-parse interleaved with WebSocket flushes on one thread, so any inference burst delayed every connection's flush. Moving inference to a second thread — same HTTP/1.1, same pool, same `serde_json`, no async runtime — lets the kernel preempt the two halves independently and lifted the confirmed ceiling from 3150 to 4400, **above validated C++ (4350)**. The transport (HTTP/1.1 vs HTTP/2) was never the gap; the architecture was.

The one-inflight-per-connection invariant stays structural on thread A's per-`Conn` `pending` gate; thread B owns the pool and slot lifecycle. `compute_poll_timeout` follows the proven C++ design (10 ms park while requests are in flight, 1000 ms when idle — the Rust equivalent of uWebSockets' `kActivePollTimeoutMs` + `queue_cv_.wait_for(1000ms)`).

## Capacity Evidence

All k3s runs use 1000 ms flush cadence, 10 s warmup, 45 s measured, 30 s ramp, 1000 ms session-start spread; harness/SLO `scripts/bench/{run_point,eval_slo}`, identical for every runtime. Isolated single-tenant node. Measured 2026-05-17 on image `sha-1485d85`. Zero protocol errors and zero restarts across the entire campaign (50→7000).

**1 vCPU / 2 GiB — 4400 confirmed (2/2) ↔ 4600 first solid fail (2/2)**, a clean newest-p50 latency edge.

| Sessions | Result | Newest p50 / p95 |
|---:|---|---:|
| 3300 | pass | 149 / 197 ms |
| 3500 | pass | 153 / 207 ms |
| 4000 | pass | 182 / 252 ms |
| 4300 | pass | 188 / 282 ms |
| 4400 | pass (2/2) | 195 / 194 p50 |
| 4500 | borderline | 198 pass / 200 fail |
| 4600 | fail (2/2) | 206 / 210 p50 |
| 4700 | fail | 220 / 324 ms |

**2 vCPU / 2 GiB — 5500 confirmed (2/2) ↔ 5600 first solid fail (2/2).**

| Sessions | Result | Newest p50 / p95 |
|---:|---|---:|
| 4400 | pass | 182 / 236 ms |
| 5000 | pass | 187 / 279 ms |
| 5500 | pass (2/2) | 195 / 196 p50 |
| 5600 | fail (2/2) | 200 / 203 p50 |
| 5750 | fail | 211 / 301 ms |
| 6000 | fail | 211 / 299 ms |

## vs the other runtimes (same harness)

- **vs the single-loop rust-sync baseline (3150 / replica-only):** +40% at 1 vCPU, and the 2-vCPU story flips entirely — the single loop was one core (zero in-pod lift, replica-only); two threads give genuine in-pod scaling.
- **vs async Rust / Axum (3475 @1, 4250 @2):** +27% at 1 vCPU, +29% at 2 vCPU.
- **vs validated C++ / uWebSockets (4350 confirmed @1):** **rust-sync 4400 confirmed beats it.** Narrow (~1.1%) but reproducible on the same harness — and note the symmetry: C++'s own *first solid fail* was 4400, exactly where rust-sync is still confirmed (2/2). At 1221 LOC vs C++'s 1551, rust-sync now **strictly Pareto-dominates C++**: more capacity, less code. C++ 2-vCPU remains unmeasured; rust-sync's 5500 is the highest 2-vCPU figure in the suite.

## Gaps

2-vCPU in-pod lift is ~1.25× (5500/4400), not ~2×, because the two threads are asymmetric: the WebSocket loop (tungstenite framing + `serde_json` + epoll over thousands of sockets) is the heavy thread and becomes the single-core bottleneck once inference has its own core. Pushing 2-vCPU further would require sharding the WebSocket loop across cores (loop-per-core + `SO_REUSEPORT`), which is a different architecture (closer to C++ `WORKER_THREADS>1` or Axum multi-worker) and out of scope for the canonical no-async-runtime experiment. Replica fan-out is the other 2-vCPU lever and is not separately swept.
