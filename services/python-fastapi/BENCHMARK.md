# Python + FastAPI / Granian: benchmark notes

Async tasks. One codebase, two rows in the results: CPython 3.15.2t (free-threaded) and CPython 3.15.2 (GIL). The numbers for every server are in [docs/RESULTS.md](../../docs/RESULTS.md), and how they are measured is in [docs/METHODOLOGY.md](../../docs/METHODOLOGY.md).

## Current result

Measured 2026-12-17 and 18 on one pinned k3s node (i9-13900F) with harness v2. "Holds" is the highest load that passed twice with a fail above it; read it as ±1–2 search steps.

| vCPU | Setting | Holds | First fail | Fails on | Server CPU at the fail |
|---:|---|---:|---:|---|---:|
| 1 | free-threaded | **1,700** | 1,750 | newest- and oldest-frame p50 | 1.00 of 1 |
| 1 | GIL | **1,700** | 1,750 | newest- and oldest-frame p50 | 1.00 of 1 |
| 2 | free-threaded, `GRANIAN_LOOPS=2`, `WORKER_THREADS=2` | **3,000** | 3,100 | newest-frame p50 | 2.00 of 2 |
| 2 | GIL, same settings (Granian's workers are processes) | **3,000** | 3,100 | newest-frame p50 | 2.00 of 2 |

- The two builds tie at 1 and 2 vCPU. At 4 vCPU the GIL build (four worker processes) holds 5,200 against 4,800 for the free-threaded build (four threads), so free-threading buys nothing on this workload.
- The code review took both from 1,400–1,450 to 1,700 at 1 vCPU.
- It never sheds load: at 6,700 sessions on 4 vCPU the GIL build was killed for memory.

Result files: `results/homelab/v2/` under `review-fixes` (not tracked).

## How the number moved

| When | What changed | 1 vCPU, free-threaded / GIL | 2 vCPU, free-threaded / GIL |
|---|---|---:|---:|
| 2026-10-28 | two nodes, model simulator across the LAN; CPython 3.14 | 175 / 1,150 | 200 / 1,500 |
| 2026-11-02/03 (run3, run4) | one pinned node | 1,250 / 1,250 | 2,000 / 1,900–1,950 |
| 2026-11-04 (run9) | load generator fixed (it had been adding latency) | 1,450 / 1,450 | 2,500 / 1,950 |
| 2026-12-16 (run10) | harness v2: record, then judge offline | 1,450 / 1,400 | 2,500 / 2,300 |
| 2026-12-17/18 | after the code review | **1,700 / 1,700** | **3,000 / 3,000** |

Each harness change moved every server, so compare rows only within one harness. The run-by-run tables and latencies behind the rows before the code review are in the [archived notes](../../docs/research/archive/benchmark-notes/python-fastapi.md).
