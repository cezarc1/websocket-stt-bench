# OxCaml + Async: benchmark notes

Async tasks on one thread. The numbers for every server are in [docs/RESULTS.md](../../docs/RESULTS.md), and how they are measured is in [docs/METHODOLOGY.md](../../docs/METHODOLOGY.md).

## Current result

Measured 2026-12-17 and 18 on one pinned k3s node (i9-13900F) with harness v2. "Holds" is the highest load that passed twice with a fail above it; read it as ±1–2 search steps.

| vCPU | Setting | Holds | First fail | Fails on | Server CPU at the fail |
|---:|---|---:|---:|---|---:|
| 1 | Async's per-cycle limits raised, the published row | **6,400** | 6,600 | newest-frame p50 | 1.00 of 1 |
| 1 | default limits | 2,800 (passed once) | 3,100 | latency (saturated: about 200 ms added at the median) | — |

- The published row uses a changed setting, not changed code: `ASYNC_CONFIG=((max_num_jobs_per_priority_per_cycle 100000)(epoll_max_ready_events 1024))`. The default limits cap how much work Async does per scheduler cycle, and that cap, not the CPU, set the old edge.
- 6,500 passed once and failed once, so the edge is 6,400 to 6,500.
- The code review alone did not help: on default limits 2,800 passed once and 3,100 failed, where the old image still passed 3,100 the same day.
- One Async thread, so a second core adds nothing (measured in November: 2,025–2,100 at 2 vCPU against 2,100 at 1).
- It never sheds load when it falls behind.

Result files: `results/homelab/v2/` under `review-fixes-edge3`, `review-fixes-confirm2` and `review-fixes-confirm3` (not tracked).

## How the number moved

| When | What changed | 1 vCPU |
|---|---|---:|
| 2026-10-28 | two nodes, model simulator across the LAN | 2,100 |
| 2026-11-02/03 (run3, run4) | one pinned node | 2,100 |
| 2026-11-04 (run9) | load generator fixed (it had been adding latency) | 3,200 |
| 2026-12-16 (run10) | harness v2: record, then judge offline | 3,100 |
| 2026-12-17 | after the code review, default limits | 2,800 |
| 2026-12-18 | Async's limits raised | **6,400** |

Each harness change moved every server, so compare rows only within one harness. The run-by-run tables and latencies behind the rows before the code review are in the [archived notes](../../docs/research/archive/benchmark-notes/ocaml-oxcaml.md).
