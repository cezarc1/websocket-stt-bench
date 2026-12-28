# Rust, two `mio` threads, no async runtime: benchmark notes

Agent-written event loops using `mio` and Linux `epoll`. The numbers for every server are in [docs/RESULTS.md](../../docs/RESULTS.md), and how they are measured is in [docs/METHODOLOGY.md](../../docs/METHODOLOGY.md).

## Current result

Measured 2026-12-17 and 18 on one pinned k3s node (i9-13900F) with harness v2. "Holds" is the highest load that passed twice with a fail above it; read it as ±1–2 search steps.

| vCPU | Setting | Holds | First fail | Fails on | Server CPU at the fail |
|---:|---|---:|---:|---|---:|
| 1 | default | **11,400** | 11,500 | error rate, newest-frame p50 | 1.00 of 1 |
| 2 | default | **≥ 12,400** | none seen | the load generator, not the server | 1.2 of 2 |

- The code review took it from 7,500 to 11,400 at 1 vCPU.
- At 2 vCPU the measurement stops before the server does: 12,000 and 12,400 each passed once, and every attempt from 12,600 up was invalid because the load generator fell behind its own schedule. Read 12,400 as a lower bound.
- Two threads by design: one event loop for WebSockets and one for calls to the model.
- It never sheds load when it falls behind.
- Why it holds more than async Rust: [findings](../../docs/research/findings.md), item 17.

Result files: `results/homelab/v2/` under `review-fixes` (not tracked).

## How the number moved

| When | What changed | 1 vCPU | 2 vCPU |
|---|---|---:|---:|
| 2026-10-28 | two nodes, model simulator across the LAN | 3,900 | 4,400 |
| 2026-11-02/03 (run3, run4) | one pinned node | 4,800 | 5,100–5,200 |
| 2026-11-04 (run9) | load generator fixed (it had been adding latency) | 7,500 | 8,700 |
| 2026-12-16 (run10) | harness v2: record, then judge offline | 7,500 | 8,900 |
| 2026-12-17/18 | after the code review | **11,400** | **≥ 12,400** |

Each harness change moved every server, so compare rows only within one harness. The run-by-run tables and latencies behind the rows before the code review are in the [archived notes](../../docs/research/archive/benchmark-notes/rust-sync.md).
