# Python / FastAPI Benchmark Notes

> Archived 2026-12-21. These are the run-by-run notes as they stood before the trim; sections headed "current README numbers" are not current. The short, current version is [services/python-fastapi/BENCHMARK.md](../../../../services/python-fastapi/BENCHMARK.md).

## 2026-11-04 run9 (fixed loadgen; current README numbers)

Same node, pod shape, pinning, images of the servers under test (`colocated-rerun`) and SLO as the 2026-11-02/03 runs below; the load generator is the fixed one (`loadgen:harness-7cf15e8`: 4 KiB WebSocket read buffer instead of tungstenite's 128 KiB, which it zero-filled on every read attempt; `TCP_NODELAY` on; harness-integrity verdicts). The old loadgen's own overhead was charged to the server as latency, so every earlier ceiling in this file is understated. One full pass: in-cluster conformance on all 13 servers, then every 1-vCPU and 2-vCPU sweep (`scripts/bench/homelab/campaigns/full-pass.sh`). At every passing point every partial was verified and loadgen send-lag p99 stayed ≤ 5 ms; every sweep was bounded by the server. Single pass, so read each ceiling as ±1 step. Raw logs: `results/homelab/run9-full/` (gitignored).

| Pass | vCPU | Confirmed | First solid fail | Borderline | Fail reason at first solid fail | Server cores at that fail |
|---|---:|---:|---:|---|---|---:|
| 3.15.2t free-threaded run9 | 1 | **1450** | 1500 | — | `newest_p50=252>200;oldest_p50=1231>1200` | 1.00 |
| 3.15.2 GIL run9 | 1 | **1450** | 1500 | — | `newest_p50=257>200;newest_p95=374>350;oldest_p50=1240>1200` | 1.00 |
| 3.15.2t free-threaded run9 | 2 | **2500** | 2600 | — | `newest_p50=201>200` | 2.00 |
| 3.15.2 GIL run9 | 2 | **1950** | 2000 | — | `err_rate=2.22e-05>1e-5 (2/89909)` | 2.00 |

The GIL build's 2-vCPU edge fails on the error budget (2 connect timeouts), at 2.00 cores. 2 vCPU runs `GRANIAN_LOOPS=2` / `WORKER_THREADS=2`.

The server now ships on CPython 3.15.2 only: free-threaded 3.15.2t (image `python-fastapi-ft315`, chart key `pythonFt315`) and the GIL build 3.15.2 (image `python-fastapi-gil315`, chart key `pythonGil315`), from one lock in this directory. The measurements below were taken on the earlier CPython 3.14.4 / 3.14.4t images, which have been removed; they are kept as history until 3.15 numbers replace them.

## 2026-11-02/03 homelab runs (co-located, pinned, correctness-verified)

One k3s node (i9-13900F); server pinned to P-cores 0,2 with a 1- or 2-vCPU quota and 4 GiB, loadgen on 4-11 (8 Tokio workers), inference on 12-15. Two independent full passes (run3, run4) after in-cluster conformance on the same images, plus targeted re-runs where listed (run5: C++ 2 vCPU; run6: OCaml 2 vCPU; run7: re-measured with the step-down sweep fix); the README reports the lowest confirmed value. "Confirmed" = every repeat passed (≥2/2) and the next step failed. Raw logs: `results/homelab/` (gitignored).

| Pass | vCPU | Confirmed | First solid fail | Borderline | Fail reason at first solid fail | Server cores at that fail |
|---|---:|---:|---:|---|---|---:|
| *pythonGil315* | | | | | | |
| run3 | 1 | **1250** | 1300 | — | `newest_p50=215>200` | 1.00 |
| run4 | 1 | **1250** | 1300 | — | `newest_p50=214>200` | 1.00 |
| *pythonFt315* | | | | | | |
| run3 | 1 | **1250** | 1300 | — | `newest_p50=212>200` | 1.00 |
| run4 | 1 | **1250** | 1300 | — | `newest_p50=213>200` | 1.00 |
| *pythonGil315-2vcpu* | | | | | | |
| run3 | 2 | **1900** | 1950 | — | `err_rate=1.14e-05>1e-5` | 1.99 |
| run4 | 2 | **1950** | 2000 | — | `newest_p50=206>200;err_rate=1.11e-05>1e-5` | 1.99 |
| *pythonFt315-2vcpu* | | | | | | |
| run3 | 2 | **2000** | 2100 | — | `newest_p50=217>200` | 1.99 |
| run4 | 2 | **2000** | 2100 | — | `newest_p50=216>200` | 1.99 |

CPython 3.15.2 (GIL) and 3.15.2t (free-threaded), 2 vCPU with `GRANIAN_LOOPS=2` / `WORKER_THREADS=2`. In run3, measured side by side, the dropped 3.14.4 builds scored 1250 / 1900 (GIL) and 1150 / 1800 (3.14.4t) vs 1250 / 1900 and 1250 / 2000 for 3.15. Pinned vs unpinned, 3.15 GIL at 1250: 2/2 pass pinned, 2/2 fail unpinned.

## 2026-10-28 homelab re-run (split nodes, correctness-verified)

Split nodes: server + loadgen on node `cezar-4090`, one 6-CPU inference replica on node `2080` across the LAN; images tagged `gateway-fixes`. Every measured partial was verified client-side (exact stub values + per-session frame continuity) and `correctness_errors` was 0 on every point below. Same harness (`scripts/bench/run_point.sh`: 10 s warmup, 45 s measured, 30 s ramp, 1000 ms spread) and SLO; confirmed = 2/2 passes. Not directly comparable with the earlier single-node sections below, which are kept as history (see the README note).

| Runtime shape | 1 vCPU | 2 vCPU | Bottleneck |
|---|---:|---:|---|
| CPython 3.14.4 + uvloop + FastAPI / Granian | 1150 (2/2) ↔ 1200 | 1500 (2/2) ↔ 1550 | CPU / newest-p50 latency |
| CPython 3.14.4t free-threaded | 175 (2/2) ↔ 200 | 200 (2/2) ↔ 225 | send/close timeout reliability |

Shapes: 1 vCPU / 2 GiB with `WORKER_THREADS=1` / `GRANIAN_LOOPS=1`; 2 vCPU / 2 GiB with `WORKER_THREADS=2` / `GRANIAN_LOOPS=2`. Whether this 2-vCPU shape differs from the earlier 1750 "two worker processes" run, and explains the GIL drop to 1500, was not isolated.

Server fixes on this branch: a binary-first message or a text message after `start` now closes 1002 (previously closed without a code); a `{}` start is rejected; a quiet disconnect before `start` is handled.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 |
|---:|---|---:|---:|
| GIL 1 vCPU: 1150 | pass, confirmed (2/2) | 195-196 / 241-248 ms | 1176-1177 / 1226-1232 ms |
| GIL 1 vCPU: 1200 | fail, newest p50 | 214 / 271 ms | 1195 / 1257 ms |
| GIL 2 vCPU: 1500 | pass, confirmed (2/2) | 193-197 / 280-287 ms | 1172-1177 / 1264-1271 ms |
| GIL 2 vCPU: 1550 | fail, newest p50/p95 + oldest p50 | 228 / 369 ms | 1205 / 1343 ms |
| FT 1 vCPU: 50 | fail, 2 errors (1 send + 1 close timeout) | 102 / 132 ms | 1083 / 1113 ms |
| FT 1 vCPU: 175 | pass, confirmed (2/2) | 100-101 / 128-129 ms | 1080-1081 / 1109 ms |
| FT 1 vCPU: 200 | fail, 1 send timeout | 102 / 132 ms | 1082 / 1113 ms |
| FT 2 vCPU: 200 | pass, confirmed (2/2) | 100 / 128-130 ms | 1080-1081 / 1109-1110 ms |
| FT 2 vCPU: 225 | fail, 3 errors (2 send + 1 close timeout) | 102 / 131 ms | 1082 / 1112 ms |

Free-threaded failures are still sporadic send/close timeouts at ~100 ms latency, even at 50 sessions, so its "ceiling" is a reliability figure, not a capacity edge.

## Summary (earlier single-node runs)

| Runtime shape | 1 vCPU | 2 vCPU | Bottleneck |
|---|---:|---:|---|
| CPython 3.14.4 + uvloop + FastAPI / Granian | 1100 | 1750 | CPU/latency |
| CPython 3.14.4t free-threaded + uvloop + FastAPI / Granian | 180 | 205 | send/close timeout reliability |

The GIL-on stack is the leanest async implementation and punches above expectations. The free-threaded `mt` stack is reliability-limited in this combination and should not be treated as a verdict on no-GIL Python.

## Implementation Shape

Raw production size: 581 LOC across 11 files (`python3 scripts/loc_count.py`).

Boundary safety is Pydantic with `extra="forbid"` plus `ty` static checking. The flush loop and writer loop are separate long-running tasks, keeping inference time independent of WebSocket send time. GIL-on and free-threaded builds share one codebase via a startup runtime assertion.

Rough edge: the inflight invariant is a runtime task guard rather than a type-enforced primitive.

## Capacity Evidence

All k3s runs use 1000 ms flush cadence, 10 s warmup, 45 s measured, 30 s ramp, and 1000 ms session-start spread.

**CPython 3.14.4, 1 vCPU** — CPU/latency-bound, roughly 400 MiB at the edge.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 | Flush lateness p50 / p95 |
|---:|---|---:|---:|---:|
| 1000 | pass | 177 / 214 ms | 1157 / 1196 ms | 9 / 44 ms |
| 1100 @ 2Gi | pass, rerun | 199 / 237 ms | 1180 / 1224 ms | 11 / 46 ms |
| 1150 @ 2Gi | latency fail | 205 / 248 ms | 1186 / 1235 ms | 9 / 37 ms |
| 1200 | latency fail | 235 / 280 ms | 1214 / 1265 ms | 9 / 37 ms |

**CPython 3.14.4, 2 vCPU / 2 worker processes** — process-level scale-out; server CPU-bound at the edge.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 | Flush lateness p50 / p95 |
|---:|---|---:|---:|---:|
| 1500 | pass, rerun | 163 / 204 ms | 1144 / 1185 ms | 5 / 40 ms |
| 1750 | pass, edge | 197 / 258 ms | 1177 / 1246 ms | 11 / 47 ms |
| 1775 | latency fail | 422 / 666 ms | 1403 / 1647 ms | 8 / 41 ms |
| 1800 | latency fail | 828 / 1452 ms | 1773 / 2431 ms | 8 / 41 ms |
| 2000 | collapse | 2077 / 6771 ms | 2966 / 7639 ms | 12 / 44 ms |

**CPython 3.14.4t free-threaded `mt`, 1 vCPU** — reliability-limited before latency.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 | Flush lateness p50 / p95 |
|---:|---|---:|---:|---:|
| 180 | pass, rerun | 99 / 127 ms | 1079 / 1107 ms | 0.3 / 1.0 ms |
| 190 | fail, 1 send + 1 close timeout | 99 / 128 ms | 1079 / 1109 ms | 0.3 / 1.0 ms |
| 195 | fail, 2 send timeouts | 102 / 132 ms | 1082 / 1112 ms | 0.3 / 0.9 ms |
| 200 | fail, 2 send + 1 close timeout | 99 / 127 ms | 1079 / 1108 ms | 0.5 / 1.0 ms |

**CPython 3.14.4t free-threaded `mt`, 2 vCPU** — same shape, marginal lift.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 | Flush lateness p50 / p95 |
|---:|---|---:|---:|---:|
| 200 | pass | 99 / 127 ms | 1079 / 1107 ms | 0.5 / 1.0 ms |
| 205 | pass | 99 / 126 ms | 1079 / 1107 ms | 0.4 / 1.0 ms |
| 210 | fail, 3 send timeouts | 102 / 132 ms | 1082 / 1113 ms | 0.4 / 1.0 ms |
| 215 | fail, 1 send + 1 close timeout | 98 / 127 ms | 1079 / 1108 ms | 0.4 / 1.0 ms |
| 225 | fail, 1 send + 1 close timeout | 102 / 133 ms | 1082 / 1114 ms | 0.4 / 1.0 ms |

## Interpretation

The `mt` failure mode is not latency: newest p50 sits near 99 ms up to the failing point. Failures are send/close timeouts, likely stack/runtime interaction in Granian/FastAPI/Starlette rather than the interpreter alone.
