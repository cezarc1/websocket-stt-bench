# Scala 3 + Apache Pekko: benchmark notes

Actors, with Pekko streams. The numbers for every server are in [docs/RESULTS.md](../../docs/RESULTS.md), and how they are measured is in [docs/METHODOLOGY.md](../../docs/METHODOLOGY.md).

## Current result

Measured 2026-12-17 and 18 on one pinned k3s node (i9-13900F) with harness v2. "Holds" is the highest load that passed twice with a fail above it; read it as ±1–2 search steps.

| vCPU | Setting | Holds | First fail | Fails on | Server CPU at the fail |
|---:|---|---:|---:|---|---:|
| 1 | default | **2,000** | 2,100 | error rate | 1.00 of 1 |
| 2 | default | **2,800** | 3,000 | error rate | 1.98 of 2 |

- The code review took it from 1,300 to 2,000 at 1 vCPU and from 2,000 to 2,800 at 2.
- The 2-vCPU step (1.40×) is low next to 4 vCPU, where it holds 5,500. That dip is not explained.
- It never sheds load: its per-session buffer has no cap, and at 6,000 sessions on 4 vCPU it was killed for memory.

Result files: `results/homelab/v2/` under `review-fixes` (not tracked).

## How the number moved

| When | What changed | 1 vCPU | 2 vCPU |
|---|---|---:|---:|
| 2026-10-28 | two nodes, model simulator across the LAN | 600 | 1,150 |
| 2026-11-02/03 (run3, run4) | one pinned node | 1,150 | 1,850 |
| 2026-11-04 (run9) | load generator fixed (it had been adding latency) | 1,300 | 2,050 |
| 2026-12-16 (run10) | harness v2: record, then judge offline | 1,300 | 2,000 |
| 2026-12-17/18 | after the code review | **2,000** | **2,800** |

Each harness change moved every server, so compare rows only within one harness. The run-by-run tables and latencies behind the rows before the code review are in the [archived notes](../../docs/research/archive/benchmark-notes/scala-pekko.md).
