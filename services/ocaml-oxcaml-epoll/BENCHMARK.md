# OxCaml, no Async: benchmark notes

Agent-written `epoll` event loop. The numbers for every server are in [docs/RESULTS.md](../../docs/RESULTS.md), and how they are measured is in [docs/METHODOLOGY.md](../../docs/METHODOLOGY.md).

## Current result

Measured 2026-12-17 on one pinned k3s node (i9-13900F) with harness v2. "Holds" is the highest load that passed twice with a fail above it; read it as ±1–2 search steps.

| vCPU | Setting | Holds | First fail | Fails on | Server CPU at the fail |
|---:|---|---:|---:|---|---:|
| 1 | default | **9,600** | 9,800 | newest-frame p50 | 1.00 of 1 |

- The code review took it from 4,800 to 9,600. Before it, the edge was a fixed pool of 1,024 connections to the model running out, not the CPU.
- 9,700 passed once. The same source built with stock OCaml 5.4 ([ocaml-epoll](../ocaml-epoll/BENCHMARK.md)) is confirmed at 9,700 and also fails at 9,800, so the compiler made no measurable difference.
- One event loop, so a second core adds nothing (measured in November: 3,000 at both sizes).
- It never sheds load when it falls behind.

Result files: `results/homelab/v2/` under `review-fixes` and `review-fixes-confirm` (not tracked).

## How the number moved

| When | What changed | 1 vCPU |
|---|---|---:|
| 2026-10-28 | two nodes, model simulator across the LAN | 3,050 |
| 2026-11-02/03 (run3, run4) | one pinned node | 3,000 |
| 2026-11-04 (run9) | load generator fixed (it had been adding latency) | 4,800 |
| 2026-12-16 (run10) | harness v2: record, then judge offline | 4,800 |
| 2026-12-17/18 | after the code review | **9,600** |

Each harness change moved every server, so compare rows only within one harness. The run-by-run tables and latencies behind the rows before the code review are in the [archived notes](../../docs/research/archive/benchmark-notes/ocaml-oxcaml-epoll.md).
