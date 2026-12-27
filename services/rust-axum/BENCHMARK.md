# Rust + Axum / Tokio: benchmark notes

Async tasks. The numbers for every server are in [docs/RESULTS.md](../../docs/RESULTS.md), and how they are measured is in [docs/METHODOLOGY.md](../../docs/METHODOLOGY.md).

## Current result

Measured 2026-12-19 on one pinned k3s node (i9-13900F) with harness v2, image `lean-only`. "Holds" is the highest load that passed twice with a fail above it; read it as ±1–2 search steps.

| vCPU | Connections to the model (`INFERENCE_HTTP_CLIENTS`) | Holds | First fail | Fails on | Server CPU at the fail |
|---:|---|---:|---:|---|---:|
| 1 | 16, the published row | **7,400** | 7,600 | newest-frame p50 | 1.00 of 1 |
| 2 | 16, the published row | **10,800** | 11,000 | error rate only (0.35% of flushes); latency gates pass | 1.99 of 2 |
| 1 | 64 | below 7,400 | 7,400 (twice) | newest-frame p50; edge not searched | 1.00 of 1 |
| 2 | 64 | 11,200 | 11,400 | newest-frame p50; no failed calls | 1.99 of 2 |
| 1 | 512, the default | 6,400 | 6,600 (6,500: one pass, one fail) | newest-frame p50 | 1.00 of 1 |
| 2 | 512, the default | 11,800 | 12,000 | newest-frame p50 | 1.99 of 2 |

- The published row uses a changed setting, not changed code, and the better value flips with size: 16 connections win on one core and lose on two.
- The session loop was rewritten on 2026-12-18 after a CPU profile: one task per session, with no flusher task, channel or lock. The loop it replaced held 6,100 and 10,500 at 16 connections.
- At 2 vCPU with 16 connections it fails on errors, not latency. Running the simulator as a single replica did not remove them, so the three-replica layout is not the cause. Too many requests queued on each connection is an untested hypothesis.
- It never sheds load when it falls behind.
- Evidence and limits: [findings](../../docs/research/findings.md), items 17 and 18.

Result files: `results/homelab/v2/` under `lean-tokio-edge`, `lean-only-*` and `replica-spread-*` (not tracked).

## How the number moved

| When | What changed | 1 vCPU | 2 vCPU |
|---|---|---:|---:|
| 2026-10-28 | two nodes, model simulator across the LAN | 3,300 | 5,350 |
| 2026-11-02/03 (run3, run4) | one pinned node | 3,350–3,400 | 5,000 |
| 2026-11-04 (run9) | load generator fixed (it had been adding latency) | 5,100 | 8,300 |
| 2026-12-16 (run10) | harness v2: record, then judge offline | 5,300 | 8,500 |
| 2026-12-17/18 | after the code review, default 512 connections | 5,300 | 10,600 |
| 2026-12-18 | 16 connections | 6,100 | 10,500 |
| 2026-12-19 | session loop rewritten, 16 connections | **7,400** | **10,800** |

Each harness change moved every server, so compare rows only within one harness. The run-by-run tables and latencies behind the rows before the code review are in the [archived notes](../../docs/research/archive/benchmark-notes/rust-axum.md).
