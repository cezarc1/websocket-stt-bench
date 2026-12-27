# ocaml-epoll Benchmark Notes

> Archived 2026-12-21. These are the run-by-run notes as they stood before the trim; sections headed "current README numbers" are not current. The short, current version is [services/ocaml-epoll/BENCHMARK.md](../../../../services/ocaml-epoll/BENCHMARK.md).

The OxCaml epoll server's source, built with the stock OCaml compiler. This directory holds no server code: `docker/ocaml-epoll.Dockerfile` builds `services/ocaml-oxcaml-epoll` unchanged and adds `compat/sys.ml`, a 5-line stand-in for `Sys.Safe`, the one OxCaml-only standard-library call the source uses. The two entries differ only in the compiler.

| | ocaml-epoll | ocaml-oxcaml-epoll |
|---|---|---|
| Compiler | OCaml 5.4.1 (`ocaml-base-compiler`, no flambda) | OxCaml 5.2.0+ox (flambda2) |
| Source | shared, plus `compat/sys.ml` | shared |
| Build | `dune build --profile release`, same `dune` files and flags | same |
| `[@zero_alloc]` (two uses, `lib/mask.ml`) | ignored | checked |
| `-O3` in the `dune` flags | accepted, does nothing without flambda | applied |

## 2026-12-17 review-fixes run (current README number)

One k3s node (i9-13900F), server pinned to P-cores with a 1-vCPU quota and 4 GiB, harness v2, image `ocaml-epoll:review-fixes` built on the node from the same source tree as the OxCaml image. In-cluster conformance passed on this image before the first attempt (the campaign's record: `docs/research/LOG.md`, 2026-12-17 16:58; no log file was kept).

| vCPU | Confirmed | First fail | Fail reason | Server cores at that fail | Bounded by |
|---:|---:|---:|---|---:|---|
| 1 | **9700** | 9800 | `gate_newest_p50`, `gate_oldest_p50` | 1.00 | the server |

Edge search (`review-fixes-edge`, 23:17–23:38 EST, alone on the cluster, load generator connecting by Service IP):

| Sessions | Verdict | Added latency p50 / p95 | Load generator send lag p99 |
|---:|---|---:|---:|
| 9700 | pass | 104.8 / 208.9 ms | 3.3 ms |
| 11200 | fail, newest and oldest p50 | 181.2 / 235.4 ms | 3.9 ms |
| 10400 | fail, newest and oldest p50 | 173.9 / 228.5 ms | 3.5 ms |
| 10000 | fail, newest and oldest p50 | 171.3 / 226.3 ms | 3.4 ms |
| 9800 | fail, newest and oldest p50 | 136.0 / 213.6 ms | 3.2 ms |
| 9700 | pass (repeat) | 86.8 / 168.8 ms | 3.3 ms |

Every attempt ran the server at 1.00 of 1.00 cores with no inference queue; send lag stayed under the 10 ms limit, so every verdict is the server's.

First ladder (`review-fixes`, 18:40–18:58 EST, by DNS name, one attempt per point):

| Sessions | Verdict | Added latency p50 |
|---:|---|---:|
| 5500 | pass | 19.6 ms |
| 6300 | pass | 41.3 ms |
| 7200 | pass | 44.1 ms |
| 9500 | pass | 84.4 ms |
| 13000 | invalid twice: every latency gate failed and send lag was 13 ms | 225 ms |
| 16500 | invalid (send lag 61 ms), then fail: the server was OOM-killed at 4 GiB | 240 ms |

Notes:

- **Same edge as OxCaml.** The OxCaml build is confirmed at 9600, passed 9700 once and failed 9800. Both builds fail at 9800, and OxCaml's 9700 was run once, so the 100-session gap in the table is the search, not the compiler.
- **Same latency below the edge.** Added p50 at 9500: 84.4 ms here, 83.8 ms for OxCaml. At about 7000: 44 against 42.
- **Noise at the edge is larger than any compiler effect.** The two passes at 9700 differ by 18 ms in added p50.
- **No load shedding.** Far above the edge (16500) memory grows until the pod is killed. The OxCaml build shares the code; it was not run that high.
- Single event loop, so a 2-vCPU pod cannot use the second core. Not measured at 2 vCPU.
- Another workload was idling on the node (about 60 millicores across GPU-operator, monitoring and one idle model server), so by the harness's own rules the run is exploratory.

Result files: `results/homelab/v2/review-fixes-edge/ocamlEpoll.{result.json,points.jsonl}` and `results/homelab/v2/review-fixes/ocamlEpoll.{result.json,points.jsonl}` (not tracked).

## Running it

- Unit tests on the stock compiler, in Docker: `just ocaml-epoll-test`
- Protocol conformance: `just conformance` (service `ocaml-epoll-single`, port 9300)
