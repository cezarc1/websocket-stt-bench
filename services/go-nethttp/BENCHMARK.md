# Go + `net/http`: benchmark notes

Goroutines. The numbers for every server are in [docs/RESULTS.md](../../docs/RESULTS.md), and how they are measured is in [docs/METHODOLOGY.md](../../docs/METHODOLOGY.md).

## Current result

Measured 2026-12-17 and 18 on one pinned k3s node (i9-13900F) with harness v2. "Holds" is the highest load that passed twice with a fail above it; read it as ±1–2 search steps.

| vCPU | Setting | Holds | First fail | Fails on | Server CPU at the fail |
|---:|---|---:|---:|---|---:|
| 1 | 16 connections to the model (`INFERENCE_HTTP_CLIENTS=16`), the published row | **5,700** | 5,800 | newest-frame p95 | 1.00 of 1 |
| 2 | 16 connections | **6,900** | 7,000 | error rate and latency | 1.30 of 2 |
| 1 | default, 4 connections | 4,800 | 5,000 | newest-frame p50 and p95 | 1.00 of 1 |
| 2 | default, 4 connections | 5,900 | 6,000 | newest-frame p95 | 1.25 of 2 |

- The published row uses a changed setting, not changed code: 16 connections to the model instead of the default 4 adds about 17%.
- The 2-vCPU number is a dip, not a limit. The server fails there while using 1.3 of its 2 cores, and at 4 vCPU it holds at least 12,500, where the load generator gives out. The cause is not isolated; running the simulator as a single replica did not explain it.
- It never sheds load when it falls behind.

Result files: `results/homelab/v2/` under `review-fixes-edge3` (16 connections) and `go-go-slab` (default)` (not tracked).

## How the number moved

| When | What changed | 1 vCPU | 2 vCPU |
|---|---|---:|---:|
| 2026-10-28 | two nodes, model simulator across the LAN | 2,500 | 3,900 |
| 2026-11-02/03 (run3, run4) | one pinned node | 2,500 | 3,050–3,100 |
| 2026-11-04 (run9) | load generator fixed (it had been adding latency) | 3,250 | 4,400 |
| 2026-12-16 (run10) | harness v2: record, then judge offline | 3,200 | 4,400 |
| 2026-12-17 | after its review fixes, default 4 connections | 4,800 | 5,900 |
| 2026-12-18 | 16 connections | **5,700** | **6,900** |

Each harness change moved every server, so compare rows only within one harness. The run-by-run tables and latencies behind the rows before the code review are in the [archived notes](../../docs/research/archive/benchmark-notes/go-nethttp.md).
