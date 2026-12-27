# OCaml / OxCaml Benchmark Notes

> Archived 2026-12-21. These are the run-by-run notes as they stood before the trim; sections headed "current README numbers" are not current. The short, current version is [services/ocaml-oxcaml/BENCHMARK.md](../../../../services/ocaml-oxcaml/BENCHMARK.md).

## 2026-11-04 run9 (fixed loadgen; current README numbers)

Same node, pod shape, pinning, images of the servers under test (`colocated-rerun`) and SLO as the 2026-11-02/03 runs below; the load generator is the fixed one (`loadgen:harness-7cf15e8`: 4 KiB WebSocket read buffer instead of tungstenite's 128 KiB, which it zero-filled on every read attempt; `TCP_NODELAY` on; harness-integrity verdicts). The old loadgen's own overhead was charged to the server as latency, so every earlier ceiling in this file is understated. One full pass: in-cluster conformance on all 13 servers, then every 1-vCPU and 2-vCPU sweep (`scripts/bench/homelab/campaigns/full-pass.sh`). At every passing point every partial was verified and loadgen send-lag p99 stayed ≤ 5 ms; every sweep was bounded by the server. Single pass, so read each ceiling as ±1 step. Raw logs: `results/homelab/run9-full/` (gitignored).

| Pass | vCPU | Confirmed | First solid fail | Borderline | Fail reason at first solid fail | Server cores at that fail |
|---|---:|---:|---:|---|---|---:|
| run9 | 1 | **3200** | 3300 | — | `newest_p50=237>200;oldest_p50=1218>1200` | 1.00 |

Not re-measured at 2 vCPU in run9 (single Async domain; run6 measured 0.96×).

## 2026-11-02/03 homelab runs (co-located, pinned, correctness-verified)

One k3s node (i9-13900F); server pinned to P-cores 0,2 with a 1- or 2-vCPU quota and 4 GiB, loadgen on 4-11 (8 Tokio workers), inference on 12-15. Two independent full passes (run3, run4) after in-cluster conformance on the same images, plus targeted re-runs where listed (run5: C++ 2 vCPU; run6: OCaml 2 vCPU; run7: re-measured with the step-down sweep fix); the README reports the lowest confirmed value. "Confirmed" = every repeat passed (≥2/2) and the next step failed. Raw logs: `results/homelab/` (gitignored).

| Pass | vCPU | Confirmed | First solid fail | Borderline | Fail reason at first solid fail | Server cores at that fail |
|---|---:|---:|---:|---|---|---:|
| run3 | 1 | **2100** | 2200 | — | `newest_p50=225>200;oldest_p50=1206>1200` | 1.00 |
| run4 | 1 | **2100** | 2200 | — | `newest_p50=230>200;oldest_p50=1211>1200` | 1.00 |
| run6a | 2 | **2100** | 2200 | — | `newest_p50=225>200;oldest_p50=1205>1200` | 1.00 |
| run6b | 2 | **2025** | 2100 | — | `newest_p50=219>200;oldest_p50=1200>1200` | 1.00 |

Single Async domain: at 2 vCPU the server uses exactly 1.00 core at its first failing point, so 2 vCPU ≈ 1 vCPU.

## 2026-10-28 homelab re-run (split nodes, correctness-verified)

Split nodes: server + loadgen on node `cezar-4090`, one 6-CPU inference replica on node `2080` across the LAN; images tagged `gateway-fixes`. Every measured partial was verified client-side (exact stub values + per-session frame continuity) and `correctness_errors` was 0 on every point below. Same harness (`scripts/bench/run_point.sh`: 10 s warmup, 45 s measured, 30 s ramp, 1000 ms spread) and SLO; confirmed = 2/2 passes. Not directly comparable with the earlier single-node sections below, which are kept as history (see the README note).

| Shape | Result | Bottleneck |
|---|---:|---|
| 1 vCPU / 2 GiB | 2100 confirmed (2/2) ↔ 2200 first fail | CPU, single Async domain |
| one 2-vCPU pod | 2100 confirmed (2/2) ↔ 2200 first fail | no second-core lift |
| two 1-vCPU replicas | not re-measured | — |

Server fixes on this branch (shared with stock OCaml): fragmented-message reassembly; RSV bits and bad 64-bit lengths close 1002; nothing is sent after our Close; faster teardown; a vanished-peer session leak fixed.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 |
|---:|---|---:|---:|
| 1 vCPU: 2100 | pass, confirmed (2/2) | 189 / 233-234 ms | 1169 / 1214 ms |
| 1 vCPU: 2200 | fail, newest + oldest p50 | 225 / 260 ms | 1206 / 1241 ms |
| 2 vCPU: 2100 | pass, confirmed (2/2) | 186-187 / 220-221 ms | 1167 / 1201-1202 ms |
| 2 vCPU: 2200 | fail, newest p50 | 218 / 252 ms | 1199 / 1233 ms |

## Summary (earlier single-node runs)

| Shape | Result | Bottleneck |
|---|---:|---|
| 1 vCPU / 2 GiB | 2200 confirmed | CPU, single Async domain |
| one 2-vCPU pod | ~2125 | no second-core lift |
| two 1-vCPU replicas | 3350 confirmed | replica fan-out |

OxCaml reached the Go/Bun tier only after raw transport work: fresh inference connect per flush capped at 1050, persistent keep-alive moved it to 1750, and a zero-copy frame path moved it to 2075. A later performance pass that tried `OCAMLRUNPARAM=s=16777216` together with a lighter session buffer moved the 1-vCPU point to 2200; 2250 remained borderline/failing on newest-frame p50. That runtime setting was never added to the chart or the image, so run9 and later runs use the default minor heap.
Release builds now pass `-O3` to `ocamlopt`; a k3s validation run kept the same 2200 confirmed / 2250 fail bracket.

## Implementation Shape

Like-for-like size: 1924 LoC. Raw production size: 2415 LoC across 35 files (`python3 scripts/loc_count.py`).

The server uses raw `Async.Tcp`, hand-rolled RFC 6455 framing plus SHA-1/base64, and HTTP/1.1 keep-alive to inference. The inflight invariant is represented as an opaque mint-once `Inflight_capability.t`, backed at runtime by an `Async.Mvar`.

The README chart uses the like-for-like count. For OxCaml, that leaves out 491 lines of hand-built infrastructure that other servers get from a library: WebSocket (363: `Base64`, `Sha1`, `Websocket_frame`, `Websocket_handshake`) and HTTP/1.1 (128: `Http1`, `Http1_client`). The file list is `INFRA` in `scripts/loc_count.py`. The raw production count still includes that code. Comments and blank lines are not counted.

An attempted `@ unique` compile-time proof did not survive `Async`'s un-mode-annotated `Mvar`/`Deferred` boundary, so the shipped invariant is a type-shaped runtime guard, not a compiler proof. `janestreet/parallel` does not lift server capacity because its `parallel` requires an `@ once portable` closure and Async sockets are domain-pinned.

## Capacity Evidence

All k3s runs use 1000 ms flush cadence, 10 s warmup, 45 s measured, 30 s ramp, and 1000 ms session-start spread.

**2026-07-04 performance push, 1 vCPU / 2 GiB** — kept the same harness and pod shape, accepted only the 16 MiB minor heap runtime setting plus the mutable per-session batch buffer. Diagnostics/tracing were present but default-off. The accepted 2200 run had zero protocol errors, inference errors, or timeouts. At 2250, one probe passed, then two repeats failed the 200 ms newest-frame p50 SLO at 205-206 ms.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 | Flush lateness p50 / p95 |
|---:|---|---:|---:|---:|
| 2200 | pass, current chart point | 194 / 255 ms | 1175 / 1232 ms | 1.90 / 11.65 ms |
| 2250 | borderline/fail, newest p50 | 198-206 / 263-273 ms | 1179-1188 / 1243-1253 ms | 1.89-1.90 / 11.78-12.30 ms |

**2026-07-05 release `-O3` validation, 1 vCPU / 2 GiB** — rebuilt the regular Async OxCaml server with release `ocamlopt` flags `(:standard -O3)` and reports `OCAMLRUNPARAM=s=16777216` as set for that run (it is not set in the chart). This did not move the capacity bracket: 2200 repeated cleanly, and 2250 still failed only newest-frame p50.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 | Flush lateness p50 / p95 |
|---:|---|---:|---:|---:|
| 2200 | pass x2 | 194-195 / 252-254 ms | 1176 / 1232-1236 ms | 1.89-1.90 / 11.62-12.12 ms |
| 2250 | fail, newest p50 | 202 / 261 ms | 1183 / 1242 ms | 1.89 / 11.86 ms |

Artifacts:
`results/oxcaml-onechange-20260705T010122Z/oxcaml-o3-r1-2200-2200.summary.json`,
`results/oxcaml-onechange-20260705T010459Z/oxcaml-o3-r2-2200-2200.summary.json`,
`results/oxcaml-onechange-20260705T010311Z/oxcaml-o3-r1-2250-2250.summary.json`.

**1 vCPU / 2 GiB, tuned keep-alive + zero-copy** — bracketed 2075 confirmed ↔ 2100 borderline ↔ 2125 first solid fail. Artifacts were under `results/ocaml-oxcaml-1vcpu-2gib-20260516-tuned/`. The first solid failure is pure latency with zero protocol/inference/timeout errors.

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 | Flush lateness p50 / p95 |
|---:|---|---:|---:|---:|
| 1750 | pass | 115 / 154 ms | 1097 / 1132 ms | 0.89 / 2.69 ms |
| 2000 | pass | 183 / 211 ms | 1163 / 1192 ms | 1.93 / 3.49 ms |
| 2050 | pass | 183 / 211 ms | 1164 / 1192 ms | 1.89 / 3.45 ms |
| 2075 | pass, confirmed (4x) | 183 / 211 ms | 1163 / 1193 ms | 1.90 / 3.40 ms |
| 2100 | borderline (2 pass / 1 fail) | 189 / 229 ms | 1169 / 1209 ms | 1.89 / 3.41 ms |
| 2125 | fail, newest p50 | 214 / 247 ms | 1194 / 1229 ms | 1.89 / 3.55 ms |
| 2250 | fail, newest p50 + oldest p50 | 233 / 277 ms | 1214 / 1260 ms | 1.95 / 3.57 ms |
| 2500 | fail, latency collapse | 1147 / 1379 ms | 2130 / 2359 ms | 1.92 / 3.78 ms |
| 3000 | fail, collapse + 4% errors | 8618 / 10478 ms | 9478 / 11198 ms | 2.16 / 4.05 ms |

**Post-cleanup re-sweep** — after the epoch-fence, `Error_*` sum types, `Websocket_*`/`Http1` split, and silent-server timeout regression test, the 1-vCPU ladder reproduced the same edge: 2000 pass, 2075 pass, 2100 pass, 2125 first solid fail. Cleanup moved nothing measurable.

**2 vCPU, variant A: one 2-vCPU pod, single Async domain**

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 |
|---:|---|---:|---:|
| 2075 | pass | 183 / 211 ms | 1163 / 1192 ms |
| 2125 | pass | 187 / 223 ms | 1168 / 1206 ms |
| 2500 | fail, latency collapse | 923 / 1081 ms | 1902 / 2061 ms |

Ceiling is roughly 2125, within 1-vCPU node variance. The extra core sits idle because the server is one Async domain.

**2 vCPU, variant B: two 1-vCPU replicas behind the ClusterIP Service**

| Sessions | Result | Newest p50 / p95 | Oldest p50 / p95 |
|---:|---|---:|---:|
| 3000 | pass | 127 / 180 ms | 1108 / 1156 ms |
| 3200 | pass | 179 / 207 ms | 1159 / 1187 ms |
| 3350 | pass, confirmed ceiling | 192 / 239 ms | 1172 / 1220 ms |
| 3450 | fail, newest p50 | 216 / 278 ms | 1197 / 1257 ms |
| 3750 | fail, latency collapse | 644 / 838 ms | 1626 / 1817 ms |

Confirmed 3350 ↔ 3450, a 1.61X lift over the then-current single-pod 2075 with zero errors. This replica fan-out point has not been re-swept after the 2026-07-04 1-vCPU tuning.
