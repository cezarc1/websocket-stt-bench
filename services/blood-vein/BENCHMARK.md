# Blood + Vein: benchmark notes

An agent-written poll loop in Blood 0.0.25, with Vein for WebSockets. How servers are measured is in [docs/METHODOLOGY.md](../../docs/METHODOLOGY.md). Every server's numbers are in [docs/RESULTS.md](../../docs/RESULTS.md).

## Current result

Measured 2026-12-28 on one pinned k3s node (i9-13900F) with harness v2, image `blood-loops` (`7e506cb`). "Holds" is the highest load that passed twice, with a fail above it at 1 vCPU.

| vCPU | Setting | Holds | First fail | Fails on | Newest p50 / p95 | Memory |
|---:|---|---:|---:|---|---:|---:|
| 1 | default | **13,000** | 13,200 | out of memory after falling behind | 154–156 / 194–197 ms | about 550 MiB |
| 2 | `WORKER_THREADS=2` | **≥ 13,300** | none seen | the load generator, not the server | 126–127 / 156–157 ms | about 550 MiB |

- 13,100 at 1 vCPU passed once and failed once. The load generator was late in the failed run.
- METHODOLOGY.md trusts the load generator to about 12,500 sessions. Both results are past that. The passing runs met its 10 ms send-lag limit.
- At 2 vCPU every attempt from 13,400 up was invalid for send lag. The 14,700 attempts were inside every latency gate (newest p50 / p95 about 140 / 178 ms), but they don't count. This says nothing about how well Blood scales to a second CPU.
- Both CPUs were fully used at 12,800 and above. Two loops wake more often and handle less each time, so a full CPU isn't the same as a server at its limit.
- Past its limit on 1 vCPU the server doesn't degrade, it dies. Each client may buffer 500 frames. At 13,100 clients that adds up to 4.2 GB, about the pod's whole 4 GiB, so the per-client cap can't prevent running out of memory.

## What isn't tested

- Runs longer than the usual attempt, which measures for 45 seconds after a ramp. A slow leak wouldn't show.
- Clients that stop reading their replies.
- Losing the model server under load. We only checked it with a single session.
- `WORKER_THREADS` above 1 in the in-cluster conformance run. Two loops passed conformance locally on Linux.

Result files: `results/homelab/v2/blood-*` (not tracked).

## How the number moved

All at 1 vCPU, on 2026-12-28, with the same harness.

| Image | What changed | Holds | First fail | Newest p50 / p95 | What stopped it |
|---|---|---:|---:|---:|---|
| `blood-baseline` | first version | 1,650 | 1,700 | 101 / 127 ms | one HTTP/2 connection, 200 streams, at 0.29 cores |
| `blood-pool` | pool of model connections | 8,700 | 8,800 | 150 / 187 ms | CPU, and batches over 64 KB refused |
| `blood-bigbatch` | fewer copies and reads, large batches allowed | 9,700 | 9,800 | 153 / 193 ms | oldest clients starved when the pool was full |
| `blood-fair` | waits shared, 32 connections | 10,300 | 10,400 | 157 / 201 ms | quadratic frame parsing once behind, then a mass close |
| `blood-cursor` | audio frames decoded in place | 12,800 | 12,900 | 153 / 193 ms | out of memory after a hiccup |
| `blood-loops` | audio unmasked into the session buffer, one loop per thread | 13,000 | 13,200 | 155 / 196 ms | out of memory after falling behind |

The last step is within noise. The original wasn't measured at 2 vCPU: it had one thread, using 0.29 cores.
