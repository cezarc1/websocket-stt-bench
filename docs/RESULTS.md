# Results in detail

The short version is in the [README](../README.md). How it was measured is in [METHODOLOGY.md](METHODOLOGY.md). The evidence behind each claim, with how sure it is, is in [research/findings.md](research/findings.md).

## Full table

Concurrent WebSocket sessions held inside the [SLO](METHODOLOGY.md#the-slo-what-passing-means). The multiplier is 2 vCPU over 1 vCPU.

| Runtime | How it is written | 1 vCPU | 2 vCPU | LoC | Runs |
|---|---|---:|---:|---:|---|
| Rust 1.95.0 / `mio` (two threads), no async runtime | epoll event loops, agent-written | **≥ 13200** (harness limit) | 12400 | 1197 | [runs](../services/rust-sync/BENCHMARK.md) |
| [Blood 0.0.25](https://github.com/anomalyco/blood) / Vein | poll event loop, agent-written | **13000** | ≥ 13300 (harness limit) | 575 | [runs](../services/blood-vein/BENCHMARK.md) |
| OCaml 5.4.1, no Async (the OxCaml row's source, stock compiler) | epoll event loop, agent-written | 9700 | — | 985 | [runs](../services/ocaml-epoll/BENCHMARK.md) |
| [OxCaml 5.2.0+ox](https://oxcaml.org/), no Async | epoll event loop, agent-written | 9600 | — | 980 | [runs](../services/ocaml-oxcaml-epoll/BENCHMARK.md) |
| C++23 / [uWebSockets](https://github.com/uNetworking/uWebSockets) | epoll event loop (the library's) | 8700 | ≥ 12600 (harness limit) | 1303 | [runs](../services/cpp23-uwebsockets/BENCHMARK.md) |
| Rust 1.95.0 / [Axum](https://github.com/tokio-rs/axum) + Tokio | async tasks | 7400† | 10800† (1.46×) | 617 | [runs](../services/rust-axum/BENCHMARK.md) |
| OxCaml 5.2.0+ox / Async | async tasks, one thread | 6400† | — | 1930 | [runs](../services/ocaml-oxcaml/BENCHMARK.md) |
| TypeScript 6.0.3 / [Bun 1.3.13](https://bun.sh/) | event loop (the runtime's), callbacks | 5900 | not measured | 932 | [runs](../services/typescript-bun/BENCHMARK.md) |
| OCaml 5.4.1 / Async | async tasks, one thread | 5900† | — | 1039 | [runs](../services/ocaml-websocket-async/BENCHMARK.md) |
| Go 1.26.10 / `net/http` | goroutines | 5700† | 6900† (1.21×) | 802 | [runs](../services/go-nethttp/BENCHMARK.md) |
| [Rattle](https://github.com/anthropics/rattle) `3237c149` / [rattle-async](https://github.com/by77er/rattle-async) | async tasks | 4900 | 11300 | 939 | [runs](../services/rattle/BENCHMARK.md) |
| Java 25.0.3+9 / [Helidon Níma](https://helidon.io/) | virtual threads | 3700† | 7200† (1.95×) | 1013 | [runs](../services/java-helidon-nima/BENCHMARK.md) |
| Scala 3.3.7 / [Apache Pekko](https://pekko.apache.org/) | actors (Pekko, with streams) | 2000 | 2800 (1.40×) | 846 | [runs](../services/scala-pekko/BENCHMARK.md) |
| CPython 3.15.2t free-threaded / FastAPI + Granian | async tasks | 1700 | 3000 (1.76×) | 597 | [runs](../services/python-fastapi/BENCHMARK.md) |
| CPython 3.15.2 (GIL) / FastAPI + Granian | async tasks | 1700 | 3000 (1.76×) | 597 | [runs](../services/python-fastapi/BENCHMARK.md) |
| Elixir 1.19.5 / Phoenix + [Bandit](https://github.com/mtrudel/bandit) | actors (BEAM processes) | 1700 | 2900 (1.71×) | 801 | [runs](../services/elixir-phoenix/BENCHMARK.md) |

The [build pins](../versions.lock.toml) include Clang 21.1.8 for C++23 and Erlang/OTP 28.5 for Elixir. Java and Scala ran on Temurin 25.0.3+9. TypeScript 6.0.3 checked the code and Bun 1.3.13 ran it.

How to read it:

- "How it is written" is the strategy, not the runtime. On Linux every server here ends up on epoll. What differs is whether the server's own code runs as callbacks on the event loop, or a runtime such as Tokio, OCaml's Async or Go's scheduler runs tasks, goroutines, threads or actors on top of it.
- Measured 2026-12-17 and 18 (async Rust on 12-19, after its session loop was rewritten; Rust on `mio` on 12-28, after its [payload copies were removed](../services/rust-sync/BENCHMARK.md#removing-the-payload-copies); Blood on 12-28; Rattle on 12-28), after a code review of every server, on one pinned k3s node (i9-13900F), every server with the same pod shape and the same harness.
- Unless marked "≥", each number is the highest load that passed twice with a fail above it. Read it as ±1–2 search steps.
- "≥" rows are lower bounds: above about 12,500 sessions the load generator, not the server, ends the measurement.
- Rust on `mio` holds less on 2 vCPU than on 1. At 2 vCPU it fails on [short bursts of errors](../services/rust-sync/BENCHMARK.md#why-2-vcpus-hold-less-than-1) with CPU to spare.
- That server has now been tuned from a profile, like async Rust, Rattle and Blood. The others only had the code review, so part of its lead is extra attention.
- Rust on `mio` and Blood are too close to rank at 1 vCPU. Blood's limit is its own: [past it, it runs out of memory and dies](#blood-a-new-language-and-what-its-compiler-didnt-catch).
- "—" means a single event loop that can't use a second core.
- Another workload was idling on the node during the run, so by the harness's own rules these are exploratory, not final.

## The rows that depend on a setting

Five rows (†) use the same code at a changed deployment setting. Each was found by changing that one setting on the same image.

| Server | Setting | With the default | In the table |
|---|---|---|---|
| Rust 1.95.0 / Axum + Tokio | connections to the model: default 512, table 16 | 6,400 at 1 vCPU, 11,800 at 2 | 7,400 and 10,800 |
| Go 1.26.10 / `net/http` | connections to the model: default 4, table 16 | 4,800 and 5,900 | 5,700 and 6,900 |
| Java 25.0.3+9 / Helidon Níma | carrier threads for virtual threads: default one per core, table two per core | 3,400 and 5,900 | 3,700 and 7,200 |
| OxCaml 5.2.0+ox / Async | Async's per-cycle scheduler limits, raised | 2,800 | 6,400 |
| OCaml 5.4.1 / Async | Async's per-cycle scheduler limits, raised | 2,600 | 5,900 |

- For async Rust the better value flips with size: 16 connections win on one core and lose on two. A third value, 64, sits between them at 2 vCPU (11,200) and below 7,400 at 1 vCPU.
- Java on the default drops sessions in bursts above its edge. More carrier threads than cores removes that; why is still a hypothesis.
- Tried and found not to matter: Elixir's connection pool (512 against 16), C++'s connections (32, 128, 512), Java's HTTP client count (64 against 16).

## The styles, and why the agent-written loop wins

- **epoll** is the Linux call that tells a program which of its thousands of sockets have data waiting. Every server here uses it, directly or through its runtime.
- **Event loop (run loop):** one thread asks epoll what is ready, runs a short callback for each ready socket, and asks again. Nothing may block, and a connection's state is a plain struct the callback updates.
- **Async tasks:** each connection is written as straight-line code with `await` points, which the compiler turns into a state machine. A runtime (Tokio, OCaml's Async, asyncio) owns the event loop and resumes the right task when its socket or timer is ready.
- **User-space threads** (goroutines, Java virtual threads, BEAM processes): each connection looks like its own blocking thread with its own stack, and the runtime parks it when it would block and runs thousands of them on a few kernel threads. Actors add a mailbox to each.

Why do the agent-written loops hold more? epoll itself adds nothing, since every server is on it: the difference is what sits between epoll and the server's code. Each client sends 50 frames a second, so 13,200 clients is 660,000 frames a second on one core, about 1.5 µs per frame for everything. We profiled three Rust servers that share a WebSocket parsing library, each within 400 clients of its edge; the first is the async server as it stood until 2026-12-19, kept here because the rewrite is the experiment. The last is the `mio` server before its copies were removed on 2026-12-28; the new version has not been profiled:

| Rust 1.95.0 server, 1 vCPU | Edge | Per frame | In system calls | Outside them | Receive calls per frame |
|---|---:|---:|---:|---:|---:|
| Async (Tokio), two tasks per session (replaced) | 6100 | 3.3 µs | 1.5 | 1.8 | 0.90 |
| Async (Tokio), one task per session (the row above) | 7400 | 2.7 µs | 1.3 | 1.4 | 0.61 |
| Agent-written loop (`mio`), before 2026-12-28 | 11400 | 1.8 µs | 1.2 | 0.6 | 0.29 |

- A quarter of the original gap was the agent's code, not async: the rewrite keeps Tokio, axum and the same settings but runs one task per session, with no per-frame channel check or lock, and holds 21% more.
- What remained at that point was 1.5×, and nearly all of it is outside the kernel: 0.8 µs more work per frame, the largest named parts being Tokio's readiness checks, timer polls and wake-ups and axum's WebSocket layer.
- The agent-written loop also batches best: pushed to its edge it reads 3.4 frames per receive call.
- At the same 6,000 clients the first and last rows use nearly the same CPU (1.0 and 0.9 core), so the difference is in how each behaves when pushed.

We collected one profile per row. The Rust server using `mio` also uses a second thread and HTTP/1.1 to the model, so we can’t isolate those effects.

## Rattle: the one with proofs

Rattle is a language close to Rust whose compiler checks proofs about the program. This server holds 4,900 streams on 1 vCPU: less than async Rust (7,400), more than Python (1,700). It fails from 5,200 to 6,000 and then [passes again at 6,500 and 7,500](../services/rattle/BENCHMARK.md#it-passes-again-above-its-limit), so 4,900 is the highest load with no failure at or below it. By the rule used for the other servers it would be 7,500.

- **Proved, for every input and every schedule of its threads:** the whole program, libraries included, has no undefined behavior such as memory corruption. For each session, at most one request is open at a time, and a request carries exactly the audio frames that it names.
- **Not proved:** that the server answers, that it never hangs or panics, or what its replies say. The harness checks replies, audio and latency, as for every server here, but only in the runs that we did.
- **Trusted:** the compiler, which also checks the proofs, and Rattle's models of the CPU and of Linux. The compiler is a third party's build that we didn't bootstrap ourselves.
- **Untuned it held 4,800,** in a build whose proof hadn't passed. Four rounds of tuning gave no gain that counts. A faster version, at 5,200, was refused by the proof, and the repaired one held 5,000. In a side-by-side comparison the repaired one was slower in 8 of 9 pairs.
- **What it cost to write:** 386 lines of specs and proofs beside 1,081 of code.

[What each proof says and leaves out](../services/rattle/BENCHMARK.md#what-is-proved)

## Blood: a new language, and what its compiler didn't catch

[Blood](../services/blood-vein) is a young compiled language with ownership and declared effects. Its first server passed conformance and held 1,650 streams on 1 vCPU. The tuned one holds 13,000.

- **Past its limit it runs out of memory and dies.** At 13,200 clients and above, every 1 vCPU attempt ended that way. Each client may buffer ten seconds of audio, and at 13,100 clients that adds up to the pod's whole 4 GiB.
- **It isn't meaningfully ahead of or behind Rust on `mio`.** The two are within a few percent, and both are near the load generator's limit.
- **It got more tuning than most.** Like both Rust servers, it was profiled and reworked. Most of the others only had the code review.
- **The compiler caught local mistakes, not capacity bugs.** It stopped ignored errors and writes to copies. It couldn't see a peer's stream limit, an unfair scan order or parsing that slows down as a backlog grows. Conformance passed with all of them.
- **Not tested:** long runs, clients that stop reading, and losing the model server under load.

[The runs, and how the number moved](../services/blood-vein/BENCHMARK.md)

## Does the 1 → 2 vCPU step predict 4 vCPU?

![Sessions at 1, 2 and 4 vCPU against the Amdahl curve through the first two points](scaling-to-4-vcpu.png)

We tested six implementations at 4 vCPUs on December 18, 2026. For each one, we fit an Amdahl curve to its capacity at 1 and 2 vCPUs and compared the prediction with the measured result. We used the same server image at all three sizes.

- **The curve is a rough guide at best.** It was within 16% for Elixir (+16%) and both Pythons (−1%, +7%), and far under for Scala (+57%) and Go (at least +62%), whose 2-vCPU point is the low one.
- **Go's 2-vCPU number is a dip, not a limit:** 5700 → 6900 → at least 12500. It fails at 2 vCPU using about 1.3 of 2 cores; at 4 vCPU the load generator gives out first. Cause not isolated.
- **Free-threading doesn't pay at any size here:** the GIL build (four worker processes) holds 5200 at 4 vCPU against 4800 for the free-threaded build (four threads); they tie at 1 and 2 vCPU.
- **Java lands 19% under its curve** (11000) because its 3 GiB heap, sized for one core, runs out; past that it sheds most sessions.
- Rust on `mio` isn't in the chart. It held more on 1 vCPU than on 2, so there is no step to fit. Blood isn't either: its 2-vCPU number is a lower bound, and it wasn't run at 4.
- The five servers with confirmed limits handled 69–76% as many streams per vCPU at 4 vCPUs as they did at 1. We assume horizontal scaling has no upper limit. We measured vertical scaling with [one gateway pod](../scripts/bench/homelab/cluster_attempt.py) at a time.
- Not run at 4 vCPU: Async Rust and C++ (beyond what the harness can drive) and the two-thread Rust build.

## Takeaways

![Code review doubled capacity for OxCaml 5.2.0+ox. Raising scheduler limits more than doubled both Async results, and fixing DNS lookups raised Bun 1.3.13 from 3,900 to 5,900 streams.](what-moved-the-numbers.png)

- **The harness mattered more than any server tweak, three times over.** After the load generator's own overhead was fixed, every ceiling rose by 8–102%; the node's k3s was upgraded in the same step, so how much of that is the fix is not known. The load generator was also looking up the server's name for every session, and the occasional slow lookup failed runs: on the same image Bun went from 3,900 to 5,900 once it connected by address. And above about 12,500 clients the load generator, not the server, still ends the measurement. A benchmark's harness has to be faster than its fastest system under test.
- **An agent's first working server is a floor, not a measurement of the language.** A code review of every server (agents reviewing, other agents checking the fixes) doubled OxCaml on epoll (4,800 → 9,600), took the two-thread Rust build from 7,500 to 11,400, and reordered the top of the table. The reviewers' estimates of the gain were inside their own range for 3 of 12 servers: reading code finds what is wasteful, not what it costs. And the review did not find everything: a profile later pointed at the async Rust server's session loop, and rewriting it was worth another 21% (6,100 → 7,400).
- **Settings are part of the implementation.** Five servers moved on one deployment setting with no code change: the two OCaml + Async builds 2.3× on Async's scheduler limits, Go +19% and async Rust +16% on the number of connections to the model, Java +9% on carrier threads. The best value can flip with size: async Rust's 16 connections beat its default 512 on one core and lose to it on two (10,800 against 11,800). The table ranks implementation plus deployment, not languages.
- **Passing tests said nothing about capacity.** A Java fix passed its unit tests, mutation tests and the protocol conformance suite, then dropped clients in bursts on the cluster. Three plausible explanations (the garbage collector, DNS, the socket poller) were each ruled out by one cheap run, because the harness records both ends of every request; what removed the bursts was a JDK setting, more carrier threads than cores for virtual threads. Why that works is still a hypothesis.
- **Overload is unspecified, and it shows.** The protocol says nothing about falling behind, so only 3 of 14 servers shed load; four of the others were killed for memory past their edge.

## Lines of code

![Sessions at 1 vCPU against lines of code](loc-vs-capacity.png)

Counted by [`scripts/loc_count.py`](../scripts/loc_count.py), run on the current tree.

| Server | Lines counted | All production lines | Files |
|---|---:|---:|---:|
| Blood 0.0.25 / Vein | 575 | 660 | 7 |
| Python 3.15.2 / FastAPI | 597 | 597 | 11 |
| Rust 1.95.0 / Axum + Tokio | 617 | 617 | 6 |
| Elixir 1.19.5 / Phoenix | 801 | 801 | 18 |
| Go 1.26.10 / `net/http` | 802 | 802 | 7 |
| Scala 3.3.7 / Pekko | 846 | 846 | 10 |
| TypeScript 6.0.3 / Bun 1.3.13 | 932 | 932 | 7 |
| Rattle | 939 | 1,081 | 9 |
| OxCaml 5.2.0+ox, epoll | 980 | 2,113 | 25 |
| OCaml 5.4.1, epoll | 985 | 2,118 | 26 |
| Java 25.0.3+9 / Helidon Níma | 1,013 | 1,013 | 17 |
| OCaml 5.4.1 / Async | 1,039 | 1,572 | 29 |
| Rust 1.95.0 / `mio` (two threads) | 1,197 | 1,697 | 15 |
| C++23 / uWebSockets | 1,303 | 1,303 | 14 |
| OxCaml 5.2.0+ox / Async | 1,930 | 2,470 | 35 |

- Production code only: no tests, comments, docstrings or blank lines.
- To compare like with like, the count leaves out whole files that rebuild something other servers get from a library or their runtime: the WebSocket protocol, HTTP/1.1, JSON primitives, the event loop. That applies to the four OCaml servers, to Rust on `mio` and to Rattle's JSON reader; the file list is `INFRA` in the script.
- Rattle also has 386 lines of specs and proofs in files of their own, which aren't counted. Contracts inside its source files are.
- Rust on `mio` grew from 948 lines when its copies were removed. Its new audio-frame parser is counted here, although it is WebSocket protocol code.
- OxCaml + Async includes a 581-line diagnostics module that is off in every measured deployment.
- The code was tidied after the measurement without changing behaviour, so it is not byte-for-byte what was measured.

## Earlier runs

- Per-server notes: the `BENCHMARK.md` in each directory under [`services/`](../services) has the current result, what it fails on, and how the number moved. The run-by-run tables they were cut from are in [research/archive/benchmark-notes/](research/archive/benchmark-notes).
- The table, takeaways and run history from before the code review ("run10", 2026-12-16, and earlier): [research/archive/RESULTS-run10.md](research/archive/RESULTS-run10.md).
- The research log, with every measurement in order: [research/LOG.md](research/LOG.md).
