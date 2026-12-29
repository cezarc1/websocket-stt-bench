# websocket-stt-bench

**If I'm going to have a coding agent write my WebSocket server anyway, what language should I ask it to use?**

I used Claude, Codex and Gemini to write the same Speech to Text WebSocket server in various languages and runtimes.

I did read the code (mostly), but I tried to stay out of the way and let the agents run amok.  It comes out of the intuition that even if I read every line of code, would I know what to change? Perhaps letting these agents run amok can teach us something? I personally don't expect perfect code and this is not the goal of this exercise.

## How it works

We swap out the **WebSocket server** in the middle for each implementation below. After each run, [`stt-eval`](loadgen/rust/src/bin/stt-eval.rs) checks for lost audio, incorrect transcripts and [SLO violations](docs/METHODOLOGY.md#the-slo-what-passing-means) and validates the run.

```mermaid
flowchart LR
    clients[Simulated clients] -->|Binary audio every 20 ms| server["`WebSocket server
    (under test)`"]
    server -->|One batch per second| inference[Simulated speech-to-text inference server]
    inference -->|JSON response| server
    server -->|Partial transcript as JSON| clients
    style server fill:#dbeafe,stroke:#2563eb,stroke-width:3px,color:#0f172a
```

For some sense of scale, @ 10K concurrent WebSocket connections we're receiving 500K audio frames per second. At 640 bytes per frame, that's **320 MB/s** in and **320 MB/s** out to the inference server.

Every second we also have ~10K JSON responses to parse and ~10K partial transcripts to serialize.

On one vCPU that leaves us just **2 microseconds of CPU time per frame** on average.

So, how many concurrent clients can we serve before we violate our SLO?

![Bars show concurrent streams on 1 vCPU, colored by how each server handles a session. Dots show totals on 2 vCPUs. Rust 1.95.0 with mio handled at least 13,200 streams on 1 vCPU and 12,400 on 2. Blood 0.0.25 with Vein handled 13,000 on 1 vCPU and at least 13,300 on 2. OCaml 5.4.1 and OxCaml 5.2.0+ox shared a custom epoll loop and handled 9,700 and 9,600 streams respectively. C++23 with uWebSockets handled 8,700.](docs/capacity-by-vcpu.png)

![Same measurements. Rust, Blood, C++ and Rattle compile ahead of time without a garbage collector. OCaml, OxCaml and Go compile ahead of time with one. Bun, Java, Scala and Elixir run on VMs with a JIT and garbage collection. Both Python builds use an interpreter and garbage collection.](docs/capacity-by-runtime.png)

![Lines of code vs. concurrent streams on 1 vCPU. Both Python 3.15.2 builds handled 1,700 streams in 597 lines. Rust 1.95.0 handled 7,400 in 617 lines with Tokio and at least 13,200 in 1,197 lines with mio. Blood 0.0.25 handled 13,000 in 575 lines. Rattle handled 4,900 in 939 lines.](docs/loc-vs-capacity.png)

## How I'd read these charts

No surprise here that the concurrency model matters. And at least for this workload, it seems to matter *a lot*.

This is what I got out of the agents in late 2026 anyway. Now, how much of that is the language, the runtime, the choice of libraries or the agents' ability to use them? Well, I'll leave it up to the reader to tease that apart ;-)

FYI, I'm suspicious of that C++ number. I suspect a strong, human, C++ engineer could probably squeeze more out of it, at least for now.

## What's an agent-written event loop?

Just as a quick refresher, an event loop waits for something to happen, handles it and repeats. For our workload, this might mean accepting a new WebSocket connection, reading an incoming audio frame or sending a batch of audio off for inference when a timer fires.

Python's `asyncio` and Rust's Tokio already provide event loops. So why bother writing our own?

Well, a general-purpose runtime like Tokio keeps track of what each task is waiting for (a DB query, a WebSocket message, etc.) and wakes it up when the data arrives.

But what if we had the agents [write that part too](docs/RESULTS.md#the-styles-and-why-the-agent-written-loop-wins)?

Turns out we can eke out a bit of performance ;-)

For our fastest OCaml and Rust servers, the agents wrote an event loop specifically for this STT workload. When Linux (`epoll`) tells us a client socket is readable, we already know what to do. Just call the WebSocket reader directly. No need to wake up a task first.

Why might this matter? @ 500K audio frames per second, even a little bookkeeping adds up.

Of course, now we also have our own timer queue for the agents to test and maintain. [No such thing as a free lunch](https://cezarcocu.com/blog/will-abstractions-survive/) :-)

![Agent-written event loops handled 64% more streams in OCaml 5.4.1, at least 78% more in Rust 1.95.0 and 50% more in OxCaml 5.2.0+ox than the corresponding async implementations.](docs/async-vs-event-loop.png)

## Rust vs. Python

The agents wrote just **[20 more lines of Rust than Python](docs/RESULTS.md#lines-of-code)** (617 vs 597). On one vCPU, [our tuned Rust + Tokio server](services/rust-axum/BENCHMARK.md) handled **4.35× as many streams** as Python + FastAPI (7,400 vs 1,700).

Ok, but which session loop would you rather read, [the Rust one](services/rust-axum/src/session.rs) or [the Python one](services/python-fastapi/app/session.py)?

Even if nobody reads the code, the agents still have to iterate. [FastAPI can reload on save](https://fastapi.tiangolo.com/fastapi-cli/). Rust has incremental compilation. How much time and CPU did the agents spend getting the tests to pass?

We didn't measure that. Tokens might become too cheap to meter, but CPU time and opportunity cost might not!

## Can we predict what happens at 4 vCPUs?

**I'd still benchmark the size I plan to run.** We fit a curve based on Amdahl's law to the 1 and 2 vCPU results. At 4 vCPUs, two of the six servers handled over 50% more streams than we predicted.

![Predicted and measured capacity on 4 vCPUs. Scala 3.3.7 beat the prediction by 57% and Go 1.26.10 by at least 62%. Java 25.0.3+9 fell 19% short.](docs/scaling-to-4-vcpu.png)

We assume we can scale horizontally without limit by adding replicas. Here we measured vertical scaling by giving one server more vCPUs.

## Results

These are exploratory results from one machine (Intel i9-13900F). I'd treat differences under **10%** as ties.

### Concurrent streams across all 16 servers

Ranked by capacity on 1 vCPU. The top two are too close to call. Unless marked **≥**, each count is the highest load that passed twice.

| Server                                                             | Concurrency model          |     1 vCPU |      2 vCPUs | Lines of code |
|--------------------------------------------------------------------|----------------------------|-----------:|-------------:|--------------:|
| [Rust 1.95.0 / `mio` (two threads)](services/rust-sync)            | agent-written event loop   | **≥ 13,200** |  12,400§ |         1,197 |
| [Blood 0.0.25 / Vein](services/blood-vein)¶                         | agent-written event loop   | **13,000** |     ≥ 13,300 |           575 |
| [OCaml 5.4.1 / custom epoll loop](services/ocaml-epoll)            | agent-written event loop   |      9,700 |            — |           985 |
| [OxCaml 5.2.0+ox / custom epoll loop](services/ocaml-oxcaml-epoll) | agent-written event loop   |      9,600 |            — |           980 |
| [C++23 / uWebSockets](services/cpp23-uwebsockets)                  | event loop callbacks       |      8,700 |     ≥ 12,600 |         1,303 |
| [Rust 1.95.0 / Axum + Tokio](services/rust-axum)                   | async tasks                |     7,400† |      10,800† |           617 |
| [OxCaml 5.2.0+ox / Async](services/ocaml-oxcaml)                   | async tasks                |     6,400† |            — |         1,930 |
| [TypeScript 6.0.3 / Bun 1.3.13](services/typescript-bun)           | event loop callbacks       |      5,900 | not measured |           932 |
| [OCaml 5.4.1 / Async](services/ocaml-websocket-async)              | async tasks                |     5,900† |            — |         1,039 |
| [Go 1.26.10 / `net/http`](services/go-nethttp)                     | goroutines                 |     5,700† |       6,900† |           802 |
| [Rattle / rattle-async](services/rattle)‡                          | async tasks                |      4,900 |       11,300 |           939 |
| [Java 25.0.3+9 / Helidon Níma](services/java-helidon-nima)         | virtual threads            |     3,700† |       7,200† |         1,013 |
| [Scala 3.3.7 / Pekko](services/scala-pekko)                        | actors                     |      2,000 |        2,800 |           846 |
| [Python 3.15.2t free-threaded / FastAPI](services/python-fastapi)  | async tasks                |      1,700 |        3,000 |           597 |
| [Python 3.15.2 with the GIL / FastAPI](services/python-fastapi)    | async tasks                |      1,700 |        3,000 |           597 |
| [Elixir 1.19.5 / Phoenix](services/elixir-phoenix)                 | actors                     |      1,700 |        2,900 |           801 |

- **≥** The server passed at this load before the load generator hit its limit.
- **—** The event loop or scheduler runs on a single thread.
- **§** On 2 vCPUs this server fails on [short bursts of errors](services/rust-sync/BENCHMARK.md#why-2-vcpus-hold-less-than-1), not on CPU. It also had a second round of tuning on December 28 that most of the others didn't get.
- **†** The server ran with a [tuned deployment setting](docs/RESULTS.md#the-rows-that-depend-on-a-setting).
- **¶** Added on December 28 and tuned from a profile. Past its 1 vCPU limit it runs out of memory and dies. Long runs, clients that stop reading and losing the model server under load are [untested](docs/RESULTS.md#blood-a-new-language-and-what-its-compiler-didnt-catch).
- **‡** Added on December 28. On 1 vCPU it also passed twice at 7,500, but it failed every run from 5,200 to 6,000, so [we list 4,900](services/rattle/BENCHMARK.md#it-passes-again-above-its-limit). [What its proofs cover, and what they don't](docs/RESULTS.md#rattle-the-one-with-proofs).

### What counts as a pass?

| Check | Limit |
|-------|-------|
| Reply latency from the newest audio frame | p50 ≤ 200 ms, p95 ≤ 350 ms |
| Reply latency from the oldest audio frame | p50 ≤ 1,200 ms, p95 ≤ 1,650 ms |
| Oldest-frame latency weighted by frame count | p95 ≤ 1,650 ms |
| Errors | At most 1 per 100,000 session-seconds |
| Incorrect replies or lost audio | None |

[Full rules and how we verify each reply](docs/METHODOLOGY.md#the-slo-what-passing-means)

Got a faster implementation? Send a PR with before and after numbers on the same machine.

## Running it

Here's a local smoke test with 50 clients. The [benchmarks above ran on Kubernetes](docs/METHODOLOGY.md#how-the-current-numbers-were-measured-2026-12-17-to-19).

```sh
just check        # checks the toolchains and runs the test suites
just conformance rust-axum  # builds that server, tests it and shuts it down
docker compose --profile single up -d --wait rust-axum-single
docker compose --profile loadgen run --rm loadgen \
  --url ws://rust-axum-single:3000/ws/stt --sessions 50 --warmup-secs 5 --measure-secs 15
docker compose --profile single --profile loadgen down
```

## To do

- [ ] Give the agents the same small change in each language. Measure elapsed time, CPU time and attempts until tests pass. Track initial builds separately from incremental edits.
- [ ] Find out why [Rattle](services/rattle) fails from 5,200 to 6,000 streams on 1 vCPU and then passes at 6,500.
- [ ] Test [Blood](services/blood-vein) with long runs, clients that stop reading and a model server that goes away. I'm also curious how much time its incremental checks and selective test runs would save here.

## What did the agents think of Blood and Rattle?

[Blood](https://github.com/anomalyco/blood) and [Rattle](https://github.com/anthropics/rattle) are both built with coding agents in mind. So I asked the agents that wrote these two servers how it went.

### Blood

Astra 6.3 wrote the first version and Opus 5.6 tuned it.

- **Liked:** Astra 6.3 was "pleasantly surprised". Conformance passed about eight minutes after its initial research. Compiler errors were precise, and after an edit Blood reran only the tests that the change affected.
- **Struggled with:** socket ownership. Blood wouldn't let it keep an owned socket in a regular map, so it fell back to raw file descriptors and gave up some of that safety.
- **What the compiler missed:** every big capacity bug compiled and passed conformance. The hardest was a collapse at 10,400 streams. Opus 5.6 had to overload the server on purpose to find one library call using 65% of the CPU.

[Blood's full build log](services/blood-vein/README.md#agent-build-log)

### Rattle

Opus 5.6 wrote it, proofs included, and tuned it. Anthropic makes both Opus and Rattle.

- **Liked:** "A proof is feedback I can't talk my way past." Errors often named the fix, and a failed proof showed the values that broke it. Conformance passed 39 minutes after the start.
- **Struggled with:** knowing whether it was proving the right thing. Its first spec accepted a server that refuses every audio frame. A code review caught that, not the proof.
- **What the proofs missed:** all of the real bugs in the first version. They covered just 74 of its 988 lines, and the bugs were elsewhere. Tests and code review found those. The proofs cover much more now, but [they still don't show that the server answers, or how fast](docs/RESULTS.md#rattle-the-one-with-proofs).

[Rattle's full build log](services/rattle/BENCHMARK.md#agent-build-log)

Both ended up in roughly the same place. The language helped with local mistakes, but it took tests, load and code review to find the rest.

---

[Detailed results](docs/RESULTS.md) · [Methodology](docs/METHODOLOGY.md) · [Research log and other docs](docs/README.md)

Inspired by the [Benchmarks Game](https://benchmarksgame-team.pages.debian.net/benchmarksgame/index.html) and Karpathy's [autoresearch](https://github.com/karpathy/autoresearch).
