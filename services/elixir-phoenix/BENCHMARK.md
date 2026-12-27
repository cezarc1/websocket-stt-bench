# Elixir + Phoenix / Bandit: benchmark notes

Actors (BEAM processes). The numbers for every server are in [docs/RESULTS.md](../../docs/RESULTS.md), and how they are measured is in [docs/METHODOLOGY.md](../../docs/METHODOLOGY.md).

## Current result

Measured 2026-12-17 and 18 on one pinned k3s node (i9-13900F) with harness v2. "Holds" is the highest load that passed twice with a fail above it; read it as ±1–2 search steps.

| vCPU | Setting | Holds | First fail | Fails on | Server CPU at the fail |
|---:|---|---:|---:|---|---:|
| 1 | default | **1,700** | 1,750 | newest- and oldest-frame p50 | 1.00 of 1 |
| 2 | default | **2,900** | 3,000 | newest-frame p50 | 1.99 of 2 |

- The code review took it from 1,300 to 1,700 at 1 vCPU and from 2,400 to 2,900 at 2.
- At 4 vCPU it holds 5,200.
- It closes sessions with code 1013 when it falls behind, one of three servers that shed load.
- The size of its connection pool to the model (`FINCH_POOL_COUNT=16` against the default) made no measurable difference.

Result files: `results/homelab/v2/` under `review-fixes` (not tracked).

## How the number moved

| When | What changed | 1 vCPU | 2 vCPU |
|---|---|---:|---:|
| 2026-10-28 | two nodes, model simulator across the LAN | 1,250 | 2,100 |
| 2026-11-02/03 (run3, run4) | one pinned node | 1,250 | 2,100–2,200 |
| 2026-11-04 (run9) | load generator fixed (it had been adding latency) | 1,350 | 2,400 |
| 2026-12-16 (run10) | harness v2: record, then judge offline | 1,300 | 2,400 |
| 2026-12-17/18 | after the code review | **1,700** | **2,900** |

Each harness change moved every server, so compare rows only within one harness. The run-by-run tables and latencies behind the rows before the code review are in the [archived notes](../../docs/research/archive/benchmark-notes/elixir-phoenix.md).
