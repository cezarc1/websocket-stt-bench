# OCaml 5.4, no Async: benchmark notes

Agent-written `epoll` event loop. The numbers for every server are in [docs/RESULTS.md](../../docs/RESULTS.md), and how they are measured is in [docs/METHODOLOGY.md](../../docs/METHODOLOGY.md).

This directory holds no server code. `docker/ocaml-epoll.Dockerfile` builds [`services/ocaml-oxcaml-epoll`](../ocaml-oxcaml-epoll) unchanged with the stock compiler and adds `compat/sys.ml`, a 5-line stand-in for `Sys.Safe`, the one OxCaml-only standard-library call the source uses. The two rows differ only in the compiler.

| | ocaml-epoll | ocaml-oxcaml-epoll |
|---|---|---|
| Compiler | OCaml 5.4.1 (`ocaml-base-compiler`, no flambda) | OxCaml 5.2.0+ox (flambda2) |
| Build | `dune build --profile release`, same `dune` files and flags | same |
| `[@zero_alloc]` (two uses, `lib/mask.ml`) | ignored | checked |
| `-O3` in the `dune` flags | accepted, does nothing without flambda | applied |

## Current result

Measured 2026-12-17 on one pinned k3s node (i9-13900F) with harness v2, image `ocaml-epoll:review-fixes`. "Holds" is the highest load that passed twice with a fail above it; read it as ±1–2 search steps.

| vCPU | Setting | Holds | First fail | Fails on | Server CPU at the fail |
|---:|---|---:|---:|---|---:|
| 1 | default | **9,700** | 9,800 | newest- and oldest-frame p50 | 1.00 of 1 |

- Same edge as OxCaml: that build is confirmed at 9,600, passed 9,700 once and also fails at 9,800. The 100-session gap is the search, not the compiler.
- Same latency below the edge: added p50 at 9,500 sessions is 84.4 ms here and 83.8 ms for OxCaml.
- Noise at the edge is larger than any compiler effect: the two passes at 9,700 differ by 18 ms in added p50.
- It never sheds load: at 16,500 sessions memory grew until the pod was killed at 4 GiB.
- One event loop, so not measured at 2 vCPU.

Result files: `results/homelab/v2/` under `review-fixes-edge` and `review-fixes` (not tracked). The attempt-by-attempt tables are in the [archived notes](../../docs/research/archive/benchmark-notes/ocaml-epoll.md).

## Running it

- Unit tests on the stock compiler, in Docker: `just ocaml-epoll-test`
- Protocol conformance: `just conformance ocaml-epoll` (service `ocaml-epoll-single`, port 9300)
