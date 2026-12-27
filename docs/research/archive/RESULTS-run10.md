# Results: full table, per-runtime notes and run history

**Archived.** This is the results page as it stood for run10 (2026-12-16), before the code review of every server. The current numbers are in [RESULTS.md](../../RESULTS.md).

## Full table (run10, 2026-12-16)

*Concurrent WebSocket sessions sustained inside the [SLO](../../METHODOLOGY.md#the-slo-what-passing-means):*

| Runtime | 1 vCPU | 2 vCPU | What fails first | LoC | Details |
|---|---:|---:|---|---:|---|
| **[C++23](https://en.cppreference.com/w/cpp/23) + [uWebSockets 20.77](https://github.com/uNetworking/uWebSockets) (epoll event loop)** | **8100**◇ | **12200**◆ (1.51X) | newest-p50 latency (2 vCPU: newest p95) | 1276 | [runs](../../../services/cpp23-uwebsockets/BENCHMARK.md) |
| **[Rust 1.95](https://github.com/rust-lang/rust) — two `mio`/epoll threads, **no async runtime**** | 7500 | 8900 (1.19X)¶ | newest-p50 latency | 870 | [runs](../../../services/rust-sync/BENCHMARK.md) |
| **[Rust 1.95](https://github.com/rust-lang/rust) + async [Axum](https://github.com/tokio-rs/axum) / [Tokio](https://github.com/tokio-rs/tokio)** | 5300 | 8500 (1.60X) | newest-p95 latency (2 vCPU: newest p50) | 635 | [runs](../../../services/rust-axum/BENCHMARK.md) |
| **`oxcaml-epoll` — [OxCaml 5.2.0+ox](https://oxcaml.org/), Linux epoll, no Async** | 4800 | —§ | error rate (run9: inference slot pool exhausted) | 946 | [runs](../../../services/ocaml-oxcaml-epoll/BENCHMARK.md) |
| **[TypeScript](https://www.typescriptlang.org/) on [Bun 1.3.13](https://bun.sh/)** | 3400 | not measured | error rate and tail latency at ~0.9 cores (run9: inference `fetch` timeouts) | 691 | [runs](../../../services/typescript-bun/BENCHMARK.md) |
| **[Java 25 LTS](https://openjdk.org/projects/jdk/25/) + [Helidon Níma 4.3](https://helidon.io/)** | 3300 | 5600 (1.70X) | cliff: error rate and p95 gates fail together one step past the edge | 998 | [runs](../../../services/java-helidon-nima/BENCHMARK.md) |
| **[Go 1.26.10](https://go.dev/) + `net/http` / [`coder/websocket`](https://github.com/coder/websocket)** | 3200 | 4400 (1.38X)‡ | newest-p50 latency (2 vCPU: newest p95 at ~1.4 cores) | 800 | [runs](../../../services/go-nethttp/BENCHMARK.md) |
| **[OxCaml 5.2.0+ox](https://oxcaml.org/) + Async** | 3100 | —§ | newest-p50 latency, single Async domain | 1924 | [runs](../../../services/ocaml-oxcaml/BENCHMARK.md) |
| **OCaml 5.4.1 + Async** | 2600 | —§ | newest-p50 latency, single Async domain | 954 | [runs](../../../services/ocaml-websocket-async/BENCHMARK.md) |
| **[CPython 3.15.2t](https://github.com/python/cpython) free-threaded + uvloop + FastAPI / Granian** | 1450 | 2500 (1.72X)† | newest-p50 latency | 581 | [runs](../../../services/python-fastapi/BENCHMARK.md) |
| **[CPython 3.15.2](https://github.com/python/cpython) (GIL) + uvloop + FastAPI / Granian** | 1400 | 2300 (1.64X)† | newest-p50 latency | 581 | [runs](../../../services/python-fastapi/BENCHMARK.md) |
| **[Elixir 1.19.5](https://github.com/elixir-lang/elixir) + [Phoenix](https://github.com/phoenixframework/phoenix) / [Bandit](https://github.com/mtrudel/bandit)** | 1300 | 2400 (1.85X) | newest-p50 latency | 747 | [runs](../../../services/elixir-phoenix/BENCHMARK.md) |
| **[Scala 3.3 LTS](https://www.scala-lang.org/) + [Apache Pekko 1.6](https://pekko.apache.org/)** | 1300 | 2000 (1.54X) | newest-p95 latency | 676 | [runs](../../../services/scala-pekko/BENCHMARK.md) |

## Notes on individual rows

- ¶ No async runtime, zero new dependencies, plain HTTP/1.1. Two OS threads — a `mio`/epoll WebSocket loop + a dedicated inference loop (`std::sync::mpsc` + `mio::Waker`). The design cannot use more than about 1.17 cores, so 2 vCPU adds little (7500 → 8900). A second 1-vCPU search confirmed 7400 (7600 passed once and failed once, 7700 failed).
- ◇ C++ at 1 vCPU: 8200, 8300 and 8400 each passed once and failed once, and 8500 failed. The server under test's buffers grow under overload and are not released, so attempts after an overloaded one start with a larger process. Repeating the search with a fresh pod before every attempt confirmed 8400 (8500 passed once and failed once, 8600 failed). The table keeps 8100 so that every row comes from the same procedure.
- ◆ C++ at 2 vCPU fails on newest-p95 latency at 12300-12500 (12300 and 12500 each passed once and failed once, 12400 failed) with the server at about 1.87 of its 2 cores. Treat 12200 as provisional: it is above the 11,000 sessions the fixtures were validated to, loadgen send lag p99 was 7-8 ms of the 10 ms limit at the confirmed point, attempts at 12,600 and above went INVALID for send lag, the server was OOM-killed at 12,600 and 15,900 (4 GiB limit), and the search reused one pod.
- ‡ Go at 2 vCPU fails the newest-p95 gate while using about 1.4 of its 2 cores, with no CPU throttling. The cause (scheduler, GC or lock contention) was not isolated.
- § A single event loop / Async domain: a 2-vCPU pod can't use the second core. Not re-measured in run9 or run10; on the old loadgen (run6a/b) 2 vCPU was 1.00×, 0.96× and 1.03× of 1 vCPU for `oxcaml-epoll`, OxCaml/Async and OCaml/Async.
- † Python 2 vCPU runs `GRANIAN_LOOPS=2` / `WORKER_THREADS=2`.
- Bun at 1 vCPU uses about 0.8 of its core at the ceiling and fails one step above it on the error-rate and p95 gates together, at about 0.9 cores. In run9 the cause was its `fetch` client timing out on inference requests (21,172 timeout error frames at 3600), and under that overload it also returned partials with wrong or misattributed values (36 at 3700, 1,795 at 3900); the run10 failures were not broken down the same way.
- Java fails as a cliff rather than gradually: one step past each ceiling the error-rate and p95 gates fail together (in run9, newest p95 there was 0.5 s at 1 vCPU and 3.7 s at 2 vCPU). At 2 vCPU, one of three attempts at 5600 was INVALID (frames the loadgen never sent) and the other two passed.

LoC note: every LoC figure here is the like-for-like "LoC" column of `python3 scripts/loc_count.py`, run on the current tree. It counts production code only: no tests, comments, docstrings or blank lines; interface files (`.mli`, `.hpp`) count. To compare like with like it leaves out whole files that reimplement something other servers get from a library or their runtime: WebSocket protocol, HTTP/1.1 parsing and client transport, JSON encoding, event-loop primitives. That applies to the three OCaml raw-transport servers and to Rust/`mio`; the file list is in the script and the raw counts are in [Code Shape](#code-shape). The code was changed after run10 without changing behaviour: trimmed (about 83% of comment text and about 150 lines of dead code removed), then split into smaller modules, which added lines in most servers. The repo is therefore not byte-for-byte what was measured, and the refactored code has not been re-measured.

Detailed brackets, tables, and run notes in the linked service benchmark docs still describe run9 and earlier. Raw run10 attempts and logs are under `results/homelab/v2/run10/` and `results/homelab/run10-logs/` (gitignored; run9 is `results/homelab/run9-full/`); the tracked harness is `scripts/bench/homelab/` (`run10_campaign.sh`, `bisect_v2.py`), and the research log is `docs/research/LOG.md`.

## Takeaways

*Figures are the run10 (2026-12-16) numbers from the TL;DR table unless a bullet labels them as earlier runs.*

- The harness mattered more than any server tweak. Fixing the load generator's own overhead for run9 raised every ceiling by 8-102%, and it helped the event-loop servers (C++, OCaml, Rust) most, so part of the earlier ranking was a harness artifact. The run10 harness moved one more number the same way: C++ at 2 vCPU went from 9000 to 12200 on an unchanged server image. A benchmark's harness has to be faster than its fastest system under test.
- At the top, C++ (uWebSockets) leads at both shapes: 8100 sessions/vCPU and 12200 at 2 vCPU (provisional, ◆), ahead of the two-thread `mio`/epoll Rust build (one WebSocket loop, one inference loop, plain HTTP/1.1, zero extra deps) at 7500 / 8900 and async Rust at 5300 / 8500. At 1 vCPU, C++ and the two-thread Rust build are within 8%; at 2 vCPU C++ is 37% ahead, because the two-thread Rust design can't use more than about 1.17 cores.
- Async Rust is still the best *balance*: @ 635 LOC and 5300 sessions/vCPU (8500 at 2 vCPU, within 5% of the two-thread Rust build in about three quarters of the code). Only Python is smaller (581 LoC), at about a quarter of the capacity. Both Claude Opus (max) and GPT 4.5 (xhigh) had no issue writing Rust.
- Tail-latency SLOs expose GC jitter. Passing requires p95 frame latency, not just average throughput, so allocation pressure, safepoints, and collection pauses can turn otherwise healthy throughput into latency cliffs (Java's is the sharpest: in run9, one step past each ceiling its newest p95 jumped to 0.5-3.7 s). The size of that penalty is stack- and tuning-dependent, not a blanket verdict on every GC runtime.
- Two managed-runtime clusters show up. `oxcaml-epoll`, Bun, Java, Go and OxCaml/Async form the fast GC/managed tier at 3100-4800 sessions/vCPU, with the no-Async OxCaml epoll variant (4800) well ahead of Bun (3400) and Java/Go/OxCaml (3100-3300) at 1 vCPU. Actor-style runtimes cluster lower at 1 vCPU: Elixir/BEAM and Scala/Pekko both at 1300, landing at 2400 and 2000 at 2 vCPU.
- BEAM scales vertically really well but dissapoints overall: Elixir trails at 1 vCPU but has the cleanest 1→2 vCPU lift (1.85×, with free-threaded Python 1.72× and Java 1.70× behind). Similar story with Scala + actor framework. Perhaps this is a actor concurency model issue overall? A first code read (2026-12-16, no experiment yet) points at per-message overhead instead of scheduling: in Elixir, Bandit/ThousandIsland re-arm the socket per packet, copy each frame three times and unmask in pure Elixir; in Scala, each frame crosses three actor hops on three thread pools. TODO: test that with an intervention.
- Bun is surprisingly competitive for a native WebSocket server path. It simply has no right beating Java and Go at 1 vCPU (3400 vs 3300 / 3200), and it isn't even CPU-bound at its ceiling (about 0.8 of its core). Great job Bun! 👏 (In run9, pushed past that edge its `fetch` client to inference timed out and it started returning wrong or misattributed partials, which the verifier catches.)
- OxCaml splits into two useful data points. The Async implementation got close-ish only after raw transport work: persistent keep-alive + zero-copy framing moved the confirmed ceiling from 1050 to 2075 (earlier runs), then GC/runtime tuning plus a lighter session buffer lifted it further; it confirms 3100 on run10. The separate `oxcaml-epoll` variant removes Async entirely and confirms 4800; its edge is its non-multiplexed HTTP/1.1 inference slot pool (1024 slots) running out, which shows up as error frames (4900 passed once and failed once on the error rate, 5000 failed). Both are single-loop designs, so 2 vCPU adds nothing (0.96× and 1.00× on the earlier runs). Jane Street looks to have made some noticeable improvements over OCaml with their fork. There are downsides as I couldn't use the standard async ocaml websockets framework with their fork, alas Claude had no problem writing a simple one from scratch. For a GC'ed non JVM language the perf seems impressive enough to me, it also reads extremely elegantly, only Elixir comes close.
- The stock OCaml gap was mostly transport: replacing `cohttp-async` + `websocket-async` with the same raw Async TCP shape moved stock OCaml to 1930 in the earlier runs, within about 7% of OxCaml's raw-transport baseline before its later GC/buffer tuning. On run10 stock OCaml/Async confirms 2600 against OxCaml/Async's 3100.
- Free-threaded Python with this FastAPI/Granian stack had issues, traced to a Granian lost-wakeup bug (fixed in Granian 2.8.7); on CPython 3.15.2t it is now one step ahead of the GIL build at 1 vCPU (1450 vs 1400) and leads at 2 vCPU (2500 vs 2300). The GIL build's 2-vCPU number rose from 1950 in run9 for no known reason, so that gap is less certain than it was.
- Some languages/runtimes were easier to prompt for than others. Rust and Python took me one or two prompts. C++ needed me to take over and repeatedly steer towards C++ concepts I have long forgotten (RAII, move semantics, etc); OxCaml was easy but building was downright painful (30m or so to build, OxCaml desperately needs better tooling like pre-built docker images).

**Pareto frontier (1 vCPU, run10 numbers):** free-threaded Python (581 LoC / 1450 sessions, fewest lines) · Async Rust/Tokio (635 / 5300) · Rust/`mio` (870 / 7500) · C++23 (1276 / 8100, most capacity). Rust/`mio` is on the frontier only under the like-for-like count: its hand-written HTTP/1.1 server parsing and client (462 lines) are left out, and with them it is 1332 lines, 56 more than C++. `oxcaml-epoll` (946 / 4800) is just off it, behind Rust/`mio` on both axes. Python and Async Rust are 54 lines apart, so read the low end as "Async Rust, with Python within the noise of a line count".

## Which runtime?

| If you optimize for | Pick | Why |
|---|---|---|
| Most sessions per vCPU | C++23/uWebSockets | 8100 at 1 vCPU and 12200 at 2 vCPU (provisional), the highest at both |
| Memory-safe capacity, no async runtime | Rust/`mio` (no runtime) | 7500 sessions/vCPU, within 8% of C++; 8900 at 2 vCPU |
| Leanest of the high-capacity tier | Async Rust/Axum | 5300 sessions/vCPU in 635 LOC; 8500 at 2 vCPU |
| Rust-adjacent JVM capacity | Java/Helidon Níma | 3300 sessions/vCPU, 5600 at 2 vCPU; past the edge, tail latency collapses |
| Above-Java OxCaml capacity | `oxcaml-epoll` | 4800 sessions/vCPU; separate no-Async variant, fails on error rate from 4900 (its inference slot pool, per run9) |
| JS ecosystem with strong capacity | TypeScript on Bun | 3400 sessions/vCPU on native Bun primitives; not CPU-bound at its ceiling |
| Go operational simplicity | Go/net-http | 3200 sessions/vCPU, 4400 at 2 vCPU, and explicit h2c transport |
| Vertical multi-core scale-up | Elixir / Python 3.15t / Java | 1.85X / 1.72X / 1.70X lift 1→2 vCPU (Python GIL 1.64X, async Rust 1.60X, Scala 1.54X, C++ 1.51X; Go 1.38X, two-thread Rust 1.19X) |
| Modeling invariants as types | OxCaml | opaque inflight capability, still runtime-enforced |
| Upstream OCaml without OxCaml | Stock OCaml/Async raw transport | 2600 sessions/vCPU vs OxCaml/Async's 3100 with the same raw transport shape |
| Free-threaded Python | CPython 3.15.2t | one step ahead of the 3.15.2 GIL build at 1 vCPU (1450 vs 1400) and ahead at 2 vCPU (2500 vs 2300) |

My hot-take? If you're at a startup, start with async Python, iterate and once you need to do some cost savings, either commit to a full, coding agent driven, Rust rewrite, or swap out the bottlenck components via Rust-based cPython extension modules (serialization, websockets, etc). Else, just start in Rust. Yes, the hype is real!

## Code Shape

| Runtime | LoC | Raw production LoC | Files | Implementation shape |
|---|---:|---:|---:|---|
| Python | 581 | 581 | 11 | Pydantic boundaries, uvloop/FastAPI, dual GIL/free-threaded runtime path |
| Async Rust/Axum | 635 | 635 | 6 | Tokio tasks, `Arc<Semaphore>::new(1)`, zero-copy `BytesMut` batching |
| Scala/Pekko | 676 | 676 | 9 | Pekko Streams WebSocket flow, one typed actor per session, JDK HTTP client |
| TypeScript/Bun | 691 | 691 | 7 | `Bun.serve`, Valibot boundaries, bounded outbox |
| Elixir | 747 | 747 | 17 | Phoenix/Bandit raw `WebSock`, process-per-connection |
| Go | 800 | 800 | 7 | `net/http`, `coder/websocket`, h2c inference client |
| Rust/sync (`mio`) | 870 | 1332 | 11 | two `mio` epoll loops on two OS threads (no async runtime), `mpsc`+`Waker` handoff, bounded shared inference pool; hand-written HTTP/1.1 server parsing and client not counted |
| `oxcaml-epoll` | 946 | 2082 | 25 | single Linux epoll loop, tiny C epoll stubs, fixed-frame WebSocket path, HTTP/1.1 inference slot pool; hand-written WebSocket, HTTP, JSON primitives and event loop not counted |
| Stock OCaml/Async | 954 | 1438 | 27 | raw `Async.Tcp`, hand-rolled RFC 6455, structural one-inflight flush loop; hand-written WebSocket and HTTP not counted |
| Java | 998 | 998 | 18 | Helidon Níma virtual threads, sealed outbound messages |
| C++23 | 1276 | 1276 | 14 | uWebSockets loop-per-thread, libcurl HTTP/2, Glaze JSON |
| OxCaml/Async | 1924 | 2415 | 35 | raw `Async.Tcp`, hand-rolled RFC 6455, opaque inflight capability; hand-written WebSocket and HTTP not counted; includes a 581-line diagnostics module that is off in every benchmarked deployment (1343 without it) |

Both columns come from `python3 scripts/loc_count.py` (`--files SERVICE` lists per-file counts; `--ref HEAD` counts a commit). Raw production LOC is every production line that is not blank, a comment or a docstring, with tests excluded, including Rust `#[cfg(test)]` modules. LoC is the chart count: raw minus infrastructure, meaning whole files that reimplement a general-purpose capability another server here gets from a library or its runtime (WebSocket 287–363 lines in the three OCaml servers; HTTP/1.1 128–462 lines in those and Rust/`mio`; JSON primitives 96 and event loop 431 in `oxcaml-epoll`). Code that only uses a library, such as the C++ libcurl glue, counts, and so does a file that mixes infrastructure with server logic. The per-file list with its category is `INFRA` in the script. To make the rule apply cleanly, the three OCaml servers had their HTTP client transport and JSON primitives moved into their own files after run10, which is why their raw counts rose slightly. Earlier versions of this table were typed in by hand, cannot be reproduced from the tree and are not comparable. Two moved a lot: C++ was listed as 1551 and this script gives 1237 for the same code before the trim (1224 after it, 1276 after the module split), and OxCaml/Async was listed as 879 across 21 files while the tree at the run10 commit has 29 production files and 2385 raw lines (2415 across 35 files now).

The load-bearing invariant is one in-flight inference request per connection. Every implementation enforces it, but the expression differs: semaphore, atomic flag, token channel, process state, task guard, sequential flush loop, `Mvar`-backed capability, or — in the no-runtime Rust server — the single shared-pool inference slot a connection holds while its request is in flight.

## Run history

### What moved since run9 (2026-11-04)

19 of 21 numbers moved by at most two search steps (within 4%), in both directions, although the new judge is stricter (see the SLO section); the ranking is unchanged. Two moved more. C++ at 2 vCPU went from 9000 to 12200: with the same server image, the 9000 in run9 was not the server's limit (◆). Python 3.15 GIL at 2 vCPU went from 1950 to 2300 with the same image; this is unexplained and has not been repeated.

### What moved between run3/run4 (2026-11-02/03) and run9

Same node, pod shape, pinning, server images and SLO; what changed is the load generator, plus a k3s upgrade on the node. The old loadgen gave each session tungstenite's default 128 KiB read buffer, which tungstenite zero-fills before every read attempt; with every session polling its reader on each 20 ms send tick, that memset dominated the loadgen's CPU and its lateness was charged to the server as latency (latency is measured from scheduled send times). It also left Nagle on (`TCP_NODELAY` off) for 640-byte frames. The fixed loadgen (4 KiB buffer, `TCP_NODELAY`) uses about 2.5× less CPU at the same load, and every ceiling rose: by 44-102% for the event-loop servers (C++, OCaml variants, both Rust builds), 24-30% for Bun, Go and Java at 1 vCPU, and 8-16% for runtimes that top out below 1500 sessions. The k3s upgrade (v1.35.4 → v1.37.1) is a confound: an interleaved old-vs-new loadgen A/B on the current node, which would split the two effects, has not been run, so the size of each runtime's change is not fully attributed. Comparisons within the table are like-for-like either way.

### What moved since the 2026-10-28 split-node numbers

Those ran inference on a second node over the LAN with an unpinned server; they remain as history in each service's BENCHMARK.md. Two causes: (1) **pinning**, isolated by A/B at the new ceilings: allowed on all CPUs, the server mostly ran on the loadgen's and inference's P-cores (host `/proc/stat`: cores 0,2 went idle, the loadgen's cores 4-11 or inference's 12-15 got busier, the E-cores stayed idle except for Scala), so server and loadgen competed for the same cores; pinned to 0,2 vs. allowed on all CPUs, rust-sync 4800, Bun 2750, oxcaml-epoll 3000 and Python 3.15 GIL 1250 each passed 2/2 pinned and failed 2/2 unpinned (rust-sync newest p50 196 → 419-469 ms), and Scala 1150, at its own edge, passed 1 of 2 pinned and failed 2/2 unpinned (error frames); (2) **co-locating inference** (no LAN hop), not re-tested at the new ceilings; an earlier single-repeat A/B put the split's cost to C++ at about 20%. Scala's 600 → 1150 is pinning plus its 3 GiB heap: at 1150, pinned, the old 1536 MiB heap / 2 GiB pod failed 2/2 (newest p95 579-601 ms) against 292-475 ms with 3 GiB (which itself passed 1 of 2 there — 1150 is Scala's edge). Python is now CPython 3.15.2/3.15.2t (was 3.14.4/3.14.4t): the free-threaded build's 175 was a Granian lost-wakeup bug fixed in Granian 2.8.7; in run3, measured side by side, 3.14 and 3.15 were within one step of each other with the GIL (1250/1900 both) and 3.15t led 3.14t (1250 vs 1150, 2000 vs 1800).
