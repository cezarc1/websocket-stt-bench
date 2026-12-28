# Blood + Vein

Can an agent build the same gateway in Blood and get the protocol right? It passes conformance on macOS and in Linux containers. It held 13,000 streams on 1 vCPU, up from 1,650 for the first version. [Benchmark notes](BENCHMARK.md) have the details and [the research log](../../docs/research/LOG.md) has every run.

From the repo root on Apple Silicon with Clang 16+, Rust, Git and just installed, run

```sh
just blood-check
just blood-conformance
```

`blood-check` installs the pinned compiler under `.tools/`, fetches dependencies, then checks, lints and tests the code. Set `BLOOD_NO_VERDICT_CACHE=1` to rerun unchanged tests. Blood needs its package cache outside the checkout.

`blood-conformance` builds the gateway, Rust simulator and conformance runner. It uses temporary ports and shuts down its own processes. The native tests use fixed delays. Compose uses the simulator's usual jitter.

**Can the server pass while two requests overlap?** Ordered replies alone wouldn't tell us. [The extra Bun test](tests/slow-model.mjs) makes inference take 1.5 seconds, sends more audio during the first request and checks the simulator's own timestamps. It also closes the socket during a third request. [The adversarial test](tests/adversarial.mjs) opens 600 requests at once, drops 180 clients during inference, checks that the close code survives a client that keeps sending, and sends a three-second backlog as one request. [The overload test](tests/overload.mjs) gives 400 clients a sixth of the model capacity they need and checks that everyone gets a similar share.

For the local Linux container use `docker compose --profile single up --build blood-vein-single`. The gateway serves `/health` and `/ws/stt` on host port 9401. Stop it with `docker compose --profile single down` in the same project. `just conformance blood-vein` runs the shared conformance suite against it.

## How it works

A [poll loop](main.blood) handles the WebSockets and a pool of cleartext HTTP/2 connections to the simulator, 32 unless `INFERENCE_HTTP_CLIENTS` says otherwise. Vein handles the upgrade and every WebSocket frame that isn't plain audio. Whole audio frames are decoded in place with Blood's HTTP package, because Vein moves its whole buffer after each frame and that gets slower as a backlog grows. Blood's HTTP package handles HTTP/2. The [session](session.blood) swaps out its audio buffer on a nonempty tick. While inference is pending it skips ticks and keeps appending to a fresh buffer, up to 500 frames.

Each upstream connection carries at most 100 requests. If all of them are full, a flush waits for a free stream and reports the wait as lateness. The next tick starts with the first client that went without, so the wait is shared. Losing a connection affects only the requests on it, and it's redialed after a second. The simulator's IPv4 address is resolved once at startup.

Clients live in a `SlotMap` and are changed in place. Its keys are generational and double as poll tokens, so a late reply can't go to a client that reused a slot. Deadlines are still scanned every 10 ms. `WORKER_THREADS` starts that many copies of the whole loop, one per thread, each with its own listener, clients and model connections (default 1). The kernel splits new clients between them with `SO_REUSEPORT`.

## Agent Build Log

- Blood 0.0.25 and Vein 0.1.100 at `12c8f658`. [Package lock](package.lock) pins the full revisions. `scripts/loc_count.py --files blood-vein` gives the current line count. The first version had 549 lines, 78 of them socket glue.
- About eight minutes to the first native conformance pass after the research spike. Two type-check fixes covered a `try` expression and an optional string. The first native end-to-end run passed all seven cases. No human debugging was needed.
- One local Docker run saw 701 ms between replies, below the 750 ms minimum. The unchanged image passed the next two runs. The simulator's configured delays can't produce a gap below about 774 ms in that test. A packet trace on Linux showed the simulator's replies held for 40 ms until our delayed ACK arrived. That and the 10 ms deadline scan would explain most of the difference, but we haven't reproduced the 701 ms. In a separate native check, losing the simulator mid-request closed the socket with `1011`. A fresh session succeeded after restart.
- A clean Docker build needed one retry. Blood's frozen mode requires cached packages, so we fetch the locked dependencies first. Blood 0.0.25 has no formatter.
- Agent debuggability **2/5** on the playbook's scale. The compiler identified the type errors precisely. The trickier part was socket ownership. Blood's map requires discardable values, which rules out storing a linear file descriptor directly. [socket.blood](socket.blood) keeps the raw descriptor conversions in one place.
- The first version dropped clients under load. It put every request on one HTTP/2 connection, the simulator allows 200 at a time, and a refused request closed the client with `1013`. Conformance never opens that many, and nothing in the types hints at a peer's limit. The pool that replaced it type-checked the first time.
- The first capacity run with the pool found another. Blood's HTTP/2 client checks request bodies against `max_body`, not `max_send_body`, so a batch over two seconds was refused and the session closed. The setting's name and its doc comment both suggest otherwise. Neither the compiler nor conformance could see it.
- The third limit was the pool itself. At 9,800 clients all 1,600 streams were busy, and because the tick always scanned clients in the same order, the first ones to connect got no replies for nine seconds and were closed. My first test for it passed on the broken code, because 200 clients weren't enough to starve anyone.
- The fourth was a collapse. At 10,400 clients the server ran normally for 25 seconds, fell behind, and then closed 6,434 clients at once. A profile at a healthy load showed neither cause. I had to overload it on purpose, and then one library call was 65% of the CPU. The mass close came from the HTTP/2 client refusing requests past 8 MB queued. The limit is documented and the error has its own code, but the gateway discarded the error and treated every refusal as fatal.
- Taking a client out of the map, changing it and putting it back was the natural way to satisfy ownership. It also copied the whole WebSocket state twice per audio frame. The compiler and lint said nothing. `perf` with a `--symbols` build found it.
- `blood show`, `blood map --sig` and `blood guide` made it quick to read library source without leaving the shell. The compiler also refused a mutation through a call result because the write could be lost on a copy.
- After that fix, 12,900 clients still ran the pod out of memory once the server fell behind. No single function was to blame. I unmasked audio straight into the session buffer, which recovers faster locally but moved the ceiling only within noise.
- One loop per thread took about ten lines. The compiler wouldn't let a worker drop an I/O error, so each loop's failure had to be handled. No loop shares state, so there were no locks to get wrong.
- The type system caught local mistakes: moved values, ignored errors, writes to copies. All of the big capacity bugs were about behaviour under load: a peer's stream limit, a misleading setting, scan order, quadratic parsing and memory. None was a type error, and conformance passed with every one of them.
- Human involvement: the assignment and one approval to push test images and scale the test deployment. No human wrote or debugged code.
