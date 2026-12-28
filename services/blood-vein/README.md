# Blood + Vein

Can an agent build the same gateway in Blood and get the protocol right? This is the local correctness pass. We haven't measured capacity.

From the repo root on Apple Silicon with Clang 16+, Rust, Git and just installed, run

```sh
just blood-check
just blood-conformance
```

`blood-check` installs the pinned compiler under `.tools/`, fetches dependencies, then checks, lints and tests the code. Set `BLOOD_NO_VERDICT_CACHE=1` to rerun unchanged tests. Blood needs its package cache outside the checkout.

`blood-conformance` builds the gateway, Rust simulator and conformance runner. It uses temporary ports and shuts down its own processes. The native tests use fixed delays. Compose uses the simulator's usual jitter.

**Can the server pass while two requests overlap?** Ordered replies alone wouldn't tell us. [The extra Bun test](tests/slow-model.mjs) makes inference take 1.5 seconds, sends more audio during the first request and checks the simulator's own timestamps. It also closes the socket during a third request.

For the local Linux container use `docker compose --profile single up --build blood-vein-single`. The gateway serves `/health` and `/ws/stt` on host port 9401. Stop it with `docker compose --profile single down` in the same project. The full `just conformance` suite includes Blood.

## How it works

One [poll loop](main.blood) handles WebSockets and a shared cleartext HTTP/2 connection to the simulator. Vein handles the upgrade and WebSocket frames. Blood's HTTP package handles HTTP/2. The [session](session.blood) swaps out its audio buffer on a nonempty tick. While inference is pending it skips ticks and keeps appending to a fresh buffer, up to 500 frames. A new client always gets a new ID so a late reply can't go to a reused socket.

This first version scans deadlines every 10 ms. All clients share one upstream connection, so a disconnect affects all its pending requests. It resolves the simulator's IPv4 address at startup. The two Compose profiles run the same single loop.

## Agent Build Log

- Blood 0.0.25 and Vein 0.1.100 at `12c8f658`. [Package lock](package.lock) pins the full revisions. The seven production files contain 549 nonblank, noncomment lines including socket glue. This raw count excludes tests and package metadata.
- About eight minutes to the first native conformance pass after the research spike. Two type-check fixes covered a `try` expression and an optional string. The first native end-to-end run passed all seven cases. No human debugging was needed.
- One local Docker run saw 701 ms between replies, below the 750 ms minimum. The unchanged image passed the next two runs. We haven't isolated the cause. In a separate native check, losing the simulator mid-request closed the socket with `1011`. A fresh session succeeded after restart.
- A clean Docker build needed one retry. Blood's frozen mode requires cached packages, so we fetch the locked dependencies first. Blood 0.0.25 has no formatter.
- Agent debuggability **2/5** on the playbook's scale. The compiler identified the type errors precisely. The trickier part was socket ownership. Blood's map requires discardable values, which rules out storing a linear file descriptor directly. [socket.blood](socket.blood) keeps the raw descriptor conversions in one place.
