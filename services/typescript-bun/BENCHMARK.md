# TypeScript on Bun: benchmark notes

The runtime's event loop, callbacks. The numbers for every server are in [docs/RESULTS.md](../../docs/RESULTS.md), and how they are measured is in [docs/METHODOLOGY.md](../../docs/METHODOLOGY.md).

## Current result

Measured 2026-12-17 on one pinned k3s node (i9-13900F) with harness v2. "Holds" is the highest load that passed twice with a fail above it; read it as ±1–2 search steps.

| vCPU | Setting | Holds | First fail | Fails on | Server CPU at the fail |
|---:|---|---:|---:|---|---:|
| 1 | default | **5,900** | 6,000 | newest-frame p95, oldest-frame p50 | 1.00 of 1 |

- Up from 3,400 in run10. Two things changed at once: the review replaced `fetch` with a fixed set of HTTP/2 sessions to the model, and the load generator stopped looking the server up by name for every session, which had been failing attempts on its own. The split between the two is not measured.
- Before the review the server stopped at about 0.9 of its core on failed calls to the model. It now uses the whole core and fails on latency.
- One event loop, so not measured at 2 vCPU.
- It closes sessions with code 1013 when it falls behind, one of three servers that shed load.
- Open: in run9, past its edge, it returned results with wrong values (36 at 3,700 sessions, 1,795 at 3,900). Not retested on the current code.

Result files: `results/homelab/v2/` under `review-fixes-edge3` (not tracked).

## How the number moved

| When | What changed | 1 vCPU |
|---|---|---:|
| 2026-10-28 | two nodes, model simulator across the LAN | 2,400 |
| 2026-11-02/03 (run3, run4) | one pinned node | 2,750 |
| 2026-11-04 (run9) | load generator fixed (it had been adding latency) | 3,400 |
| 2026-12-16 (run10) | harness v2: record, then judge offline | 3,400 |
| 2026-12-17/18 | after the code review | **5,900** |

Each harness change moved every server, so compare rows only within one harness. The run-by-run tables and latencies behind the rows before the code review are in the [archived notes](../../docs/research/archive/benchmark-notes/typescript-bun.md).
