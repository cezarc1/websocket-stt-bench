# Rust, two `mio` threads, no async runtime: benchmark notes

Agent-written event loops using `mio` and Linux `epoll`. The numbers for every server are in [docs/RESULTS.md](../../docs/RESULTS.md), and how they are measured is in [docs/METHODOLOGY.md](../../docs/METHODOLOGY.md).

## Current result

Measured 2026-12-28 on one pinned k3s node (i9-13900F) with harness v2, image `exp3-direct`. Read each number as ±1–2 search steps.

| vCPU | Setting | Holds | First fail | Fails on | Server CPU |
|---:|---|---:|---:|---|---:|
| 1 | default | **≥ 13,200** | none seen | the load generator, not the server | at its limit |
| 2 | default | **12,400** | 12,800 | error rate | 1.17 of 2 |

- At 1 vCPU, 13,200 passed twice on this image and once on an earlier build with the same three changes. 13,000 passed once and was invalid three times because the load generator fell behind its own schedule. Those three had no server failure. Everything from 13,300 up was invalid, so read 13,200 as a lower bound.
- At 2 vCPU, 12,400 passed twice. 12,800 and 13,000 failed once each, and 13,200 failed once and was invalid twice.
- Two threads by design: one event loop for WebSockets and one for calls to the model.
- It never sheds load when it falls behind.
- Other pods were present on the node, so like every row these are exploratory results.
- Why it holds more than async Rust: [findings](../../docs/research/findings.md), items 17 and 19.

Result files: `results/homelab/v2/` under `rs-*` (not tracked).

## Removing the payload copies

The server used to copy each payload three times. We removed them one change at a time and measured each build at 1 vCPU.

| Build | What changed | Passed | Failed |
|---|---|---|---|
| `review-fixes` (published 12-17), re-run | nothing | 11,400 twice, 11,800 | 11,600 |
| `exp1-base` | same code, rebuilt | – | 11,800, 12,000 |
| `exp1-owned` | the batch buffer changes hands; no batch copies, no allocation per batch | 12,000 | 11,800 |
| `exp2-merge` | plus `recvfrom` called directly | 11,800, 12,000, 12,200 twice | 12,000, 12,100, 12,400 twice, 12,600 |
| `exp1-direct` | `owned` plus one shared read buffer, audio unmasked there | 11,800 | 12,400 |
| `exp1-raw`, `exp3-direct` | all three changes | 12,400, 12,900, 13,000, 13,200 three times | none |

- The two batch copies weren't the bottleneck. They were 2.8% of CPU samples, and removing them alone moved the limit by less than the noise.
- The gain shows up with all three changes together. Most points ran once, so we can't say how much each one is worth.
- One payload copy is left, from the shared read buffer into the client's batch.

## Why 2 vCPUs hold less than 1

Every 2 vCPU run that had errors looks the same. For 100 to 200 ms, clients keep sending and the simulator keeps finishing requests, but no new request leaves the server. When it catches up, more batches are waiting than there are free inference connections (2,048), and the extra ones fail right away with an error. The error budget is small, so one or two bursts fail the run.

We don't know why the inference thread stalls. It isn't new: older builds fail with the same error at 1 vCPU. Queueing those batches instead of failing them, as the OxCaml epoll server does, might raise the limit. We haven't tried it.

## How the number moved

| When | What changed | 1 vCPU | 2 vCPU |
|---|---|---:|---:|
| 2026-10-28 | two nodes, model simulator across the LAN | 3,900 | 4,400 |
| 2026-11-02/03 (run3, run4) | one pinned node | 4,800 | 5,100–5,200 |
| 2026-11-04 (run9) | load generator fixed (it had been adding latency) | 7,500 | 8,700 |
| 2026-12-16 (run10) | harness v2: record, then judge offline | 7,500 | 8,900 |
| 2026-12-17/18 | after the code review | 11,400 | ≥ 12,400 |
| 2026-12-28 | payload copies removed, cheaper receive call | **≥ 13,200** | **12,400** |

Each harness change moved every server, so compare rows only within one harness. The run-by-run tables and latencies behind the rows before the code review are in the [archived notes](../../docs/research/archive/benchmark-notes/rust-sync.md).
