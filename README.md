# websocket-stt-bench

**If I'm going to have a coding agent write my WebSocket server anyway, what language should I ask it to use?**

I used Claude, Codex and Gemini to write the same Speech to Text WebSocket server in various languages and runtimes. Each server forwards audio to a simulated speech model once a second and returns the transcript.

I did read the code (mostly). But if we're headed for a world where nobody reads it, I figured I'd try to stay out of the way and let the agents run amok.

![Bars show concurrent streams on 1 vCPU and dots show totals on 2 vCPUs. Rust with mio handled 11,400 streams on 1 vCPU, OCaml 9,700, OxCaml 9,600 and C++ 8,700.](docs/capacity-by-vcpu.png)

## How I'd read this chart

This is roughly the relative perf I got out of the agents in December 2026, after [code review and tuning](docs/RESULTS.md#takeaways). How much of that is the language/runtime and how much is the agents' ability to use it? I can't tease the two apart.

I'm particularly suspicious of that C++ number. Rust is fast, but **31% more streams than C++** on one vCPU?!

A good C++ engineer could probably squeeze more perf out of that implementation. But even if I read every line of code, *would I know what to change?*

## Should we rewrite our OCaml server in Rust?

Going from OCaml + Async to Rust + Tokio buys us ~25% more capacity. Pretty good!

But what if we stayed in OCaml and had the agent write the event loop too?

![Agent-written event loops handled 64% more streams in OCaml, 54% more in Rust and 50% more in OxCaml than the corresponding async implementations.](docs/async-vs-event-loop.png)

**~64% more capacity and we still have a garbage collector!**

Incidentally, the async implementations use `epoll` too. [So where's the time going?](docs/RESULTS.md#the-styles-and-why-the-agent-written-loop-wins)

## Could we pass the benchmark without ever calling the model?

Turns out we could!

I spent a decent chunk of time trying to figure out how the agents might game the benchmark. Here's what happened when we [deliberately taught a test server to cheat](loadgen/rust/src/refgw/mod.rs).

| Test server | Replies | Model calls | Median latency | Old verdict |
|---|---:|---:|---:|---|
| Original | 2,000 | 2,000 | 109 ms | Pass |
| Skipped the model | 2,000 | **0** | **43 ms** | **Pass** |

The [new harness](docs/METHODOLOGY.md#validation) caught it. The simulator had no record of ever receiving the audio.

I wonder if this is where I'll end up spending most of my time as a software engineer, figuring out how to verify that the agents actually did what I asked. And of course I had the agents help me with that too :-)

## Results

These are exploratory results from one machine (i9-13900F). I'd treat differences under 10% as ties.

<details>
<summary>All 14 servers, lines of code and pass criteria</summary>

| Server | Style | 1 vCPU | 2 vCPU | Lines of code |
|---|---|---:|---:|---:|
| [Rust, two `mio` threads](services/rust-sync) | agent-written event loop | **11,400** | ≥ 12,400 | 948 |
| [OCaml 5.4](services/ocaml-epoll) | agent-written event loop | 9,700 | — | 985 |
| [OxCaml](services/ocaml-oxcaml-epoll) | agent-written event loop | 9,600 | — | 980 |
| [C++23 + uWebSockets](services/cpp23-uwebsockets) | event loop (the library's) | 8,700 | ≥ 12,600 | 1,303 |
| [Rust + Axum / Tokio](services/rust-axum) | async tasks | 7,400† | 10,800† | 617 |
| [OxCaml + Async](services/ocaml-oxcaml) | async tasks | 6,400† | — | 1,930 |
| [TypeScript on Bun](services/typescript-bun) | event loop (the runtime's) | 5,900 | not measured | 932 |
| [OCaml 5.4 + Async](services/ocaml-websocket-async) | async tasks | 5,900† | — | 1,039 |
| [Go + `net/http`](services/go-nethttp) | goroutines | 5,700† | 6,900† | 802 |
| [Java 25 + Helidon Níma](services/java-helidon-nima) | virtual threads | 3,700† | 7,200† | 1,013 |
| [Scala 3 + Pekko](services/scala-pekko) | actors | 2,000 | 2,800 | 846 |
| [Python 3.15 free-threaded + FastAPI](services/python-fastapi) | async tasks | 1,700 | 3,000 | 597 |
| [Python 3.15 with the GIL + FastAPI](services/python-fastapi) | async tasks | 1,700 | 3,000 | 597 |
| [Elixir + Phoenix](services/elixir-phoenix) | actors | 1,700 | 2,900 | 801 |

- Each number is the highest load that passed twice, except **≥** which passed once before the load generator hit its limit. **—** means a single-threaded event loop or scheduler. **†** marks a [tuned setting](docs/RESULTS.md#the-rows-that-depend-on-a-setting).
- Measured from the newest audio frame, replies must arrive within 200 ms at p50 and 350 ms at p95. The benchmark allows at most one error per 100,000 session-seconds and zero incorrect replies. [Full rules](docs/METHODOLOGY.md#the-slo-what-passing-means)

</details>

Got a faster implementation? Send a PR with before and after numbers on the same machine.

## How it works

```mermaid
flowchart LR
    loadgen["Load generator (Rust)<br/>N WebSocket sessions<br/>20 ms / 640 B PCM frames"]
    gw["Server under test<br/>buffers per connection<br/>flushes every 1000 ms"]
    infer["Inference simulator (Rust)<br/>deterministic, simulated ASR latency"]
    loadgen -- "WS: PCM frames" --> gw
    gw -- "HTTP: batched PCM" --> infer
    infer -- "JSON stats + transcript" --> gw
    gw -- "WS: partial JSON" --> loadgen
```

## Running it

Here's a local smoke test with 50 clients. The [benchmarks above ran on Kubernetes](docs/METHODOLOGY.md#how-the-current-numbers-were-measured-2026-12-17-to-19).

```sh
just check        # checks the toolchains and runs the test suites
just conformance  # builds the images, tests the servers and shuts them down
docker compose --profile single up -d --wait rust-axum-single
docker compose --profile loadgen run --rm loadgen \
  --url ws://rust-axum-single:3000/ws/stt --sessions 50 --warmup-secs 5 --measure-secs 15
docker compose --profile single --profile loadgen down
```

[Detailed results](docs/RESULTS.md) · [Methodology](docs/METHODOLOGY.md) · [Research log and other docs](docs/README.md)

Inspired by the [Benchmarks Game](https://benchmarksgame-team.pages.debian.net/benchmarksgame/index.html) and Karpathy's [autoresearch](https://github.com/karpathy/autoresearch).
