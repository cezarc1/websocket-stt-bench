# oxcaml-epoll Benchmark Notes

> Archived 2026-12-21. These are the run-by-run notes as they stood before the trim; sections headed "current README numbers" are not current. The short, current version is [services/ocaml-oxcaml-epoll/BENCHMARK.md](../../../../services/ocaml-oxcaml-epoll/BENCHMARK.md).

## 2026-11-04 run9 (fixed loadgen; current README numbers)

Same node, pod shape, pinning, images of the servers under test (`colocated-rerun`) and SLO as the 2026-11-02/03 runs below; the load generator is the fixed one (`loadgen:harness-7cf15e8`: 4 KiB WebSocket read buffer instead of tungstenite's 128 KiB, which it zero-filled on every read attempt; `TCP_NODELAY` on; harness-integrity verdicts). The old loadgen's own overhead was charged to the server as latency, so every earlier ceiling in this file is understated. One full pass: in-cluster conformance on all 13 servers, then every 1-vCPU and 2-vCPU sweep (`scripts/bench/homelab/campaigns/full-pass.sh`). At every passing point every partial was verified and loadgen send-lag p99 stayed ≤ 5 ms; every sweep was bounded by the server. Single pass, so read each ceiling as ±1 step. Raw logs: `results/homelab/run9-full/` (gitignored).

| Pass | vCPU | Confirmed | First solid fail | Borderline | Fail reason at first solid fail | Server cores at that fail |
|---|---:|---:|---:|---|---|---:|
| run9 | 1 | **4800** | 4900 | — | `err_rate=2.72e-05>1e-5 (6/220534)` | 1.00 |

The 1-vCPU edge fails on the error budget: 6 `inference pool exhausted` error frames (its 1024-slot non-multiplexed HTTP/1.1 inference pool) at 1.00 core. Not re-measured at 2 vCPU in run9 (single event loop; run6 measured 1.00×).

## 2026-11-02/03 homelab runs (co-located, pinned, correctness-verified)

One k3s node (i9-13900F); server pinned to P-cores 0,2 with a 1- or 2-vCPU quota and 4 GiB, loadgen on 4-11 (8 Tokio workers), inference on 12-15. Two independent full passes (run3, run4) after in-cluster conformance on the same images, plus targeted re-runs where listed (run5: C++ 2 vCPU; run6: OCaml 2 vCPU; run7: re-measured with the step-down sweep fix); the README reports the lowest confirmed value. "Confirmed" = every repeat passed (≥2/2) and the next step failed. Raw logs: `results/homelab/` (gitignored).

| Pass | vCPU | Confirmed | First solid fail | Borderline | Fail reason at first solid fail | Server cores at that fail |
|---|---:|---:|---:|---|---|---:|
| run3 | 1 | **3000** | 3100 | — | `newest_p50=201>200` | 0.96 |
| run4 | 1 | **3000** | 3100 | — | `newest_p50=224>200;oldest_p50=1204>1200` | 1.00 |
| run6a | 2 | **3000** | 3100 | — | `newest_p50=226>200;oldest_p50=1207>1200` | 1.00 |
| run6b | 2 | **3000** | 3100 | — | `newest_p50=233>200;oldest_p50=1214>1200` | 1.00 |

Single epoll loop: at 2 vCPU the server uses exactly 1.00 core at its first failing point, so 2 vCPU ≈ 1 vCPU. Pinned vs unpinned at 3000 (1 vCPU): 2/2 pass pinned, 2/2 fail unpinned.

## 2026-10-28 homelab re-run (split nodes, correctness-verified)

Split nodes: server + loadgen on node `cezar-4090`, one 6-CPU inference replica on node `2080` across the LAN; images tagged `gateway-fixes`. Every measured partial was verified client-side (exact stub values + per-session frame continuity) and `correctness_errors` was 0 on every point below. Same harness (`scripts/bench/run_point.sh`: 10 s warmup, 45 s measured, 30 s ramp, 1000 ms spread) and SLO; confirmed = 2/2 passes. Not directly comparable with the earlier single-node sections below, which are kept as history (see the README note).

| Shape | Result | Bottleneck |
|---|---:|---|
| 1 vCPU / 2 GiB | 3050 confirmed (2/2) ↔ 3100 first fail | newest-p50 latency |
| 2 vCPU / 2 GiB | 3000 confirmed (2/2) ↔ 3100 first fail | single-threaded epoll loop (no second-core lift) |

Server fixes on this branch: a pool-exhausted error frame no longer re-sends its frames; non-FIN data frames and RSV bits close 1002; nothing is sent after our Close.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 |
|---:|---|---:|---:|
| 1 vCPU: 3050 | pass, confirmed (2/2) | 113-193 / 228-253 ms | 1102-1170 / 1196-1236 ms |
| 1 vCPU: 3100 | fail, newest p50 | 218 / 262 ms | 1197 / 1246 ms |
| 2 vCPU: 3000 | pass, confirmed (2/2) | 105-107 / 205-212 ms | 1087-1092 / 1164-1170 ms |
| 2 vCPU: 3100 | fail, newest + oldest p50 | 226 / 265 ms | 1206 / 1250 ms |
| 2 vCPU: 3500 | fail, latency + 502 "inference pool exhausted" error frames | 286 / 339 ms | 1265 / 1333 ms |

## Summary (earlier single-node runs)

| Shape | Result | Bottleneck |
|---|---:|---|
| 1 vCPU / 2 GiB | 2900 confirmed | newest-p50 latency around 3000 |
| 2 vCPU / 2 GiB | TBD | not measured |

`oxcaml-epoll` is a separate no-Async OxCaml variant. It keeps the same
WebSocket protocol, flush cadence, inference service, pod shape, and SLO gates
as the Async OxCaml implementation, but replaces Async with one Linux epoll
loop and explicit nonblocking WebSocket and HTTP/1.1 inference state machines.

The measured 1-vCPU bracket is now above Java's confirmed point: 2900 sessions
passed twice, while 3000 is borderline and failed once on newest-frame p50
latency. With the original 512-slot inference pool, the fixed image could still
emit rare server error frames near 2650. The diagnostic loadgen identified
those as local `inference_request` / `connection_reset` frames with message
`inference pool exhausted`. Widening the non-multiplexed HTTP/1.1 inference slot
pool to 1024 removed that error cliff; the remaining edge is latency, not
protocol or inference-status errors.

## Implementation Shape

Like-for-like size: 946 LoC. Raw production size: 2082 LoC across 25 files (`python3 scripts/loc_count.py`).

The server uses Linux epoll through tiny C stubs, nonblocking accept/read/write,
a fixed 640-byte masked WebSocket frame fast path after `start`, a reusable
per-session PCM buffer, reusable outbound WebSocket buffers, reusable inference
request/response buffers, one timer heap for flush deadlines and inference
timeouts, and a fixed-size HTTP/1.1 keep-alive inference slot pool. It preserves
the benchmark invariant of at most one in-flight inference request per
connection.

The README chart uses the like-for-like count. For `oxcaml-epoll`, that leaves out 1136 lines of hand-built infrastructure that other servers get from a library or their runtime: WebSocket (287: `Base64`, `Sha1`, handshake, framing, masking), HTTP/1.1 (322: request and response parsing, inference connection slots), JSON primitives (96) and the event loop (431: epoll bindings, timer heap, buffers, socket I/O). The file list is `INFRA` in `scripts/loc_count.py`. The raw production count still includes that code. Comments and blank lines are not counted.

## Capacity Evidence

All k3s runs use 1000 ms flush cadence, 10 s warmup, 45 s measured, 30 s ramp,
1000 ms session-start spread, one 1-vCPU server pod, four inference pods, and
the official SLO gates.

Server image measured:
`ghcr.io/cezarc1/websocket-stt-bench/ocaml-oxcaml-epoll:sha-f2e04e8`
(`sha256:5f6dcf21a60d1c1d27840714b1a85a458578573557e4c96b0756486dd9b771ea`).
That image includes the post-review correctness fixes: SIGPIPE ignored, invalid
64-bit WebSocket lengths rejected, stale inference-slot events guarded, readable
HUP drained before treating HUP as fatal, missing `Content-Length` responses
closing their inference socket, non-429 HTTP 4xx classified as `http_4xx`, and a
`Content-Length` prefix parser trap fixed.

The 1024-slot edge runs used diagnostic loadgen image
`ghcr.io/cezarc1/websocket-stt-bench/loadgen:sha-5b764c5`
(`sha256:e9d930fd709fa45ce70e26c0b9bfc3afe6eb5311b170858710a3d23a4b4f7dd0`),
which adds error-kind counters to the summary JSON without changing the SLO
gates, timings, pod shape, or protocol traffic.
Those accepted runs set `INFERENCE_HTTP_CLIENTS=1024` in the server
Deployment; the branch defaults now match that setting.

Current-tree local validation:

- `cargo test --locked -p stt-loadgen` passed.
- `just oxcaml-epoll-portable-test` passed.
- `just oxcaml-epoll-test` passed.
- `just oxcaml-epoll-check` passed.
- `just oxcaml-epoll-conformance` passed on 2026-07-05.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 | Flush lateness p50 / p95 | Errors |
|---:|---|---:|---:|---:|---:|
| 2650 | pass, confirmed (2x), 1024 slots | 111-113 / 173-183 ms | 1093-1094 / 1146-1154 ms | 0.59-0.69 / 10.35-11.73 ms | 0 |
| 2700 | pass, 1024 slots | 115 / 186 ms | 1097 / 1157 ms | 0.77 / 12.92 ms | 0 |
| 2750 | pass, 1024 slots | 111 / 174 ms | 1093 / 1146 ms | 0.59 / 9.62 ms | 0 |
| 2800 | pass, 1024 slots | 118 / 209 ms | 1101 / 1179 ms | 1.43 / 16.53 ms | 0 |
| 2850 | pass, 1024 slots | 127 / 220 ms | 1110 / 1191 ms | 1.54 / 18.85 ms | 0 |
| 2900 | pass, confirmed (2x), 1024 slots | 123-140 / 219-237 ms | 1107-1125 / 1189-1207 ms | 1.99-2.88 / 18.25-21.70 ms | 0 |
| 3000 | borderline, 1024 slots | 137 pass, 211 fail / 243-272 ms | 1124-1188 / 1209-1251 ms | 9.64-9.90 / 21.49-27.30 ms | 0 |

Artifacts for the confirmed and failed edge points:

- `results/oxcaml-onechange-20260705T002616Z/epoll-slots1024-r1-2900-2900.summary.json`
- `results/oxcaml-onechange-20260705T002833Z/epoll-slots1024-r2-2900-2900.summary.json`
- `results/oxcaml-onechange-20260705T003045Z/epoll-slots1024-r1-3000-3000.summary.json`
- `results/oxcaml-onechange-20260705T003302Z/epoll-slots1024-r2-3000-3000.summary.json`
- `results/oxcaml-onechange-20260705T000915Z/epoll-f2e04e8-diag-r3-2650-2650.summary.json`

## Notes

The 512-slot fixed-image diagnostic run at 2650 failed with 89 inference error
frames, all `inference_request` / `connection_reset` with message `inference
pool exhausted`. That made the first accepted optimization after the corrected
image an env/config change, not a parser or GC change: raise
`INFERENCE_HTTP_CLIENTS` from 512 to 1024 for the epoll variant.

After the slot-pool change, the 3000-session failure had zero protocol errors,
zero inference errors, and zero loadgen timeouts; it failed only
`newest_p50=211>200`. The next bottleneck to investigate is therefore server
latency under CPU pressure, not inference response parsing or HTTP status
handling.
