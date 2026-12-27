# C++23 + uWebSockets: benchmark notes

epoll event loop, the library's. The numbers for every server are in [docs/RESULTS.md](../../docs/RESULTS.md), and how they are measured is in [docs/METHODOLOGY.md](../../docs/METHODOLOGY.md).

## Current result

Measured 2026-12-17 and 18 on one pinned k3s node (i9-13900F) with harness v2. "Holds" is the highest load that passed twice with a fail above it; read it as ±1–2 search steps.

| vCPU | Setting | Holds | First fail | Fails on | Server CPU at the fail |
|---:|---|---:|---:|---|---:|
| 1 | default | **8,700** | 8,800 | error rate, newest-frame p50 | 1.00 of 1 |
| 2 | default | **≥ 12,600** | none seen | the load generator, not the server | 1.85 of 2 |

- The code review took it from 8,100 to 8,700 at 1 vCPU.
- At 2 vCPU the measurement stops before the server does: 12,000 and 12,600 each passed once, and attempts from 12,800 up were invalid because the load generator fell behind its own schedule. Read 12,600 as a lower bound.
- It never sheds load: at 13,800 sessions on 2 vCPU it was killed for memory (4 GiB limit) in three attempts out of three.
- The number of connections to the model (32, 128 or 512) made no measurable difference at 1 vCPU.

Result files: `results/homelab/v2/` under `review-fixes` (not tracked).

## How the number moved

| When | What changed | 1 vCPU | 2 vCPU |
|---|---|---:|---:|
| 2026-10-28 | two nodes, model simulator across the LAN | 3,000 | 5,900 |
| 2026-11-02/03 (run3, run4) | one pinned node | 3,800–4,100 | 5,700–6,300 |
| 2026-11-04 (run9) | load generator fixed (it had been adding latency) | 8,300 | 9,000 |
| 2026-12-16 (run10) | harness v2: record, then judge offline | 8,100 | 12,200 |
| 2026-12-17/18 | after the code review | **8,700** | **≥ 12,600** |

Each harness change moved every server, so compare rows only within one harness. In run9 the 2-vCPU number was the old harness's limit, not the server's. The run-by-run tables and latencies behind the rows before the code review are in the [archived notes](../../docs/research/archive/benchmark-notes/cpp23-uwebsockets.md).
