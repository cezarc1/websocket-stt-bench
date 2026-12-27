# Go / net-http Benchmark Notes

> Archived 2026-12-21. These are the run-by-run notes as they stood before the trim; sections headed "current README numbers" are not current. The short, current version is [services/go-nethttp/BENCHMARK.md](../../../../services/go-nethttp/BENCHMARK.md).

## 2026-11-04 run9 (fixed loadgen; current README numbers)

Same node, pod shape, pinning, images of the servers under test (`colocated-rerun`) and SLO as the 2026-11-02/03 runs below; the load generator is the fixed one (`loadgen:harness-7cf15e8`: 4 KiB WebSocket read buffer instead of tungstenite's 128 KiB, which it zero-filled on every read attempt; `TCP_NODELAY` on; harness-integrity verdicts). The old loadgen's own overhead was charged to the server as latency, so every earlier ceiling in this file is understated. One full pass: in-cluster conformance on all 13 servers, then every 1-vCPU and 2-vCPU sweep (`scripts/bench/homelab/campaigns/full-pass.sh`). At every passing point every partial was verified and loadgen send-lag p99 stayed ≤ 5 ms; every sweep was bounded by the server. Single pass, so read each ceiling as ±1 step. Raw logs: `results/homelab/run9-full/` (gitignored).

| Pass | vCPU | Confirmed | First solid fail | Borderline | Fail reason at first solid fail | Server cores at that fail |
|---|---:|---:|---:|---|---|---:|
| run9 | 1 | **3250** | 3400 | 3350 (1/2 pass) | `newest_p50=216>200;newest_p95=358>350;oldest_p50=1208>1200` | 1.00 |
| run9 | 2 | **4400** | 4500 | — | `newest_p95=379>350` | 1.42 |

At 2 vCPU the server again fails newest p95 at about 1.42 of 2 cores with no throttling (same shape as run3/run4; cause not isolated).

## 2026-11-02/03 homelab runs (co-located, pinned, correctness-verified)

One k3s node (i9-13900F); server pinned to P-cores 0,2 with a 1- or 2-vCPU quota and 4 GiB, loadgen on 4-11 (8 Tokio workers), inference on 12-15. Two independent full passes (run3, run4) after in-cluster conformance on the same images, plus targeted re-runs where listed (run5: C++ 2 vCPU; run6: OCaml 2 vCPU; run7: re-measured with the step-down sweep fix); the README reports the lowest confirmed value. "Confirmed" = every repeat passed (≥2/2) and the next step failed. Raw logs: `results/homelab/` (gitignored).

| Pass | vCPU | Confirmed | First solid fail | Borderline | Fail reason at first solid fail | Server cores at that fail |
|---|---:|---:|---:|---|---|---:|
| run3 | 1 | **2500** | 2600 | — | `newest_p50=275>200;newest_p95=477>350;oldest_p50=1260>1200` | 1.00 |
| run4 | 1 | **2500** | 2600 | — | `newest_p50=276>200;newest_p95=503>350;oldest_p50=1260>1200` | 1.00 |
| run3 | 2 | **3100** | 3200 | — | `newest_p50=203>200;newest_p95=409>350` | 1.41 |
| run4 | 2 | **3050** | 3100 | — | `newest_p95=360>350` | 1.39 |

At 2 vCPU (`GOMAXPROCS=2`) the server fails the newest-p95 gate while using about 1.4 of its 2 cores with no CFS throttling; host `/proc/stat` on cores 0,2 confirms they are not saturated. The cause (scheduler, GC or lock contention) was not isolated.

## 2026-10-28 homelab re-run (split nodes, correctness-verified)

Split nodes: server + loadgen on node `cezar-4090`, one 6-CPU inference replica on node `2080` across the LAN; images tagged `gateway-fixes`. Every measured partial was verified client-side (exact stub values + per-session frame continuity) and `correctness_errors` was 0 on every point below. Same harness (`scripts/bench/run_point.sh`: 10 s warmup, 45 s measured, 30 s ramp, 1000 ms spread) and SLO; confirmed = 2/2 passes. Not directly comparable with the earlier single-node sections below, which are kept as history (see the README note).

| Shape | Result | Bottleneck |
|---|---:|---|
| 1 vCPU / 2 GiB | 2500 confirmed (2/2) ↔ 2600 first fail | latency |
| 2 vCPU / 2 GiB | 3900 confirmed (2/2) ↔ 4000 first fail | newest-p50 latency |

Server fix on this branch: messages larger than 8 KiB were closed with 1009; they now get 1003 (binary) / 1002 (text). Built with Go 1.26.10.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 |
|---:|---|---:|---:|
| 1 vCPU: 2500 | pass, confirmed (2/2) | 180-190 / 308-341 ms | 1163-1177 / 1268-1306 ms |
| 1 vCPU: 2600 | fail, newest + oldest p50/p95 | 362 / 726 ms | 1341 / 1737 ms |
| 2 vCPU: 3900 | pass, confirmed (2/2) | 154-157 / 260 ms | 1137-1140 / 1228 ms |
| 2 vCPU: 4000 | fail, newest p50 | 202 / 342 ms | 1186 / 1318 ms |

## Summary (earlier single-node runs)

| Shape | Result | Bottleneck |
|---|---:|---|
| 1 vCPU / 2 GiB | 2500 upper bound | CPU/latency |
| 2 vCPU / 2 GiB | 4000 upper bound | CPU/latency |

Go lands in the Rust-adjacent operational tier: mature standard server stack, explicit h2c inference transport, and simple horizontal deployment.

## Implementation Shape

Raw production size: 800 LOC across 7 files (`python3 scripts/loc_count.py`).

The server uses `net/http`, `coder/websocket`, a one-token channel for the inflight invariant, `goccy/go-json` with strict decoding at WebSocket and inference boundaries, and an explicit h2c inference client built on `golang.org/x/net/http2`. The implementation is a little larger because the session core is split for unit testing instead of hiding protocol behavior inside the HTTP handler.

## Capacity Evidence

All k3s runs use 1000 ms flush cadence, 10 s warmup, 45 s measured, 30 s ramp, and 1000 ms session-start spread.

**1 vCPU / 2 GiB** — bracketed 2500 pass ↔ 2600 first fail. Artifacts were under `results/go-nethttp-1vcpu-2gib-20260511/`.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 | Flush lateness p50 / p95 |
|---:|---|---:|---:|---:|
| 2000 | pass | 119 / 160 ms | 1099 / 1141 ms | 0.008 / 0.723 ms |
| 2500 | pass | 161 / 240 ms | 1143 / 1215 ms | 0.010 / 3.959 ms |
| 2600 | fail, newest + oldest p50 | 262 / 443 ms | 1246 / 1439 ms | 0.011 / 5.467 ms |
| 2650 | fail, latency | 344 / 721 ms | 1324 / 1730 ms | 0.012 / 7.499 ms |
| 2700 | fail, latency | 350 / 811 ms | 1335 / 1877 ms | 0.012 / 8.719 ms |
| 2750 | fail, 20 inference errors | 348 / 846 ms | 1337 / 1927 ms | 0.012 / 8.887 ms |
| 3000 | fail, 703 inference errors | 538 / 1254 ms | 1554 / 2601 ms | 0.012 / 6.395 ms |

The 2750 and 3000 points later fail on inference timeouts, but the balanced realtime SLO first fails at 2600 on newest p50/p95 and oldest p50.

**2 vCPU / 2 GiB** — bracketed 4000 pass ↔ 4050 first fail. Artifacts were under `results/go-nethttp-2vcpu-2gib-20260511/`.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 | Flush lateness p50 / p95 |
|---:|---|---:|---:|---:|
| 3500 | pass | 120 / 160 ms | 1099 / 1145 ms | 0.009 / 0.684 ms |
| 4000 | pass | 190 / 317 ms | 1176 / 1275 ms | 0.012 / 3.151 ms |
| 4050 | fail, newest p50 | 203 / 342 ms | 1190 / 1307 ms | 0.012 / 3.897 ms |
| 4100 | fail, newest + oldest p50 | 222 / 376 ms | 1209 / 1355 ms | 0.013 / 4.603 ms |
| 4250 | fail, latency | 333 / 571 ms | 1305 / 1561 ms | 0.014 / 5.775 ms |
