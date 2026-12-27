# Java 25 + Helidon Níma: benchmark notes

Virtual threads. The numbers for every server are in [docs/RESULTS.md](../../docs/RESULTS.md), and how they are measured is in [docs/METHODOLOGY.md](../../docs/METHODOLOGY.md).

## Current result

Measured 2026-12-18 on one pinned k3s node (i9-13900F) with harness v2. "Holds" is the highest load that passed twice with a fail above it; read it as ±1–2 search steps.

| vCPU | Setting | Holds | First fail | Fails on | Server CPU at the fail |
|---:|---|---:|---:|---|---:|
| 1 | two carrier threads per core (`-Djdk.virtualThreadScheduler.parallelism=2`), the published row | **3,700** | 3,800 | newest-frame p50 | 1.00 of 1 |
| 2 | two carrier threads per core (`parallelism=4`) | **7,200** | 7,300 | newest-frame p50 and p95, oldest-frame p50 | 2.00 of 2 |
| 1 | default, one carrier per core | 3,400 | 3,600 | error rate and every latency gate | 1.00 of 1 |
| 2 | default, one carrier per core | 5,900 | 6,100 | newest- and oldest-frame p95 | 1.95 of 2 |

- The published row uses a changed setting, not changed code. On the JDK default the server drops sessions in bursts just above its edge (11 collapses in 14 attempts at 3,400–3,800 on 1 vCPU). With two carriers per core there were none in 12 attempts. Why is still a hypothesis: [findings](../../docs/research/findings.md), item 11.
- At 4 vCPU it holds 11,000 and is limited by a 3 GiB heap that was sized for one core.
- It closes sessions with code 1013 when it falls behind, one of three servers that shed load.
- It talks HTTP/1.1 keep-alive to the model. The code and its comments used to say HTTP/2: findings, item 13.

Result files: `results/homelab/v2/` under `review-fixes2-sched*`, `review-fixes2-edge` (two carriers per core) and `review-fixes` (default)` (not tracked).

## How the number moved

| When | What changed | 1 vCPU | 2 vCPU |
|---|---|---:|---:|
| 2026-10-28 | two nodes, model simulator across the LAN | 2,300 | 3,600 |
| 2026-11-02/03 (run3, run4) | one pinned node | 2,500–2,600 | 3,900–4,000 |
| 2026-11-04 (run9) | load generator fixed (it had been adding latency) | 3,200 | 5,600 |
| 2026-12-16 (run10) | harness v2: record, then judge offline | 3,300 | 5,600 |
| 2026-12-17 | after the code review, default | 3,400 | 5,900 |
| 2026-12-18 | two carrier threads per core | **3,700** | **7,200** |

Each harness change moved every server, so compare rows only within one harness. The run-by-run tables and latencies behind the rows before the code review are in the [archived notes](../../docs/research/archive/benchmark-notes/java-helidon-nima.md).
