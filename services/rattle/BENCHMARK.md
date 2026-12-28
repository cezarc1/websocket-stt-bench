# Rattle: build notes

One task per session on [rattle-async](https://github.com/by77er/rattle-async), HTTP/2 to the inference server. It passes conformance on an Apple Silicon Mac under emulation and on the x86-64 bench node. **First working version, untuned: 4,800 streams at 1 vCPU** (two passes; 4,900 fails), bounded by the server. Details: `docs/research/LOG.md`, 2026-12-27 22:54.

| Directory | What it does | Proved |
|---|---|---|
| `core/` | Decides when a request starts and which frames it takes | yes |
| `protocol/` | Handshake, WebSocket messages, JSON, timer and replies, without IO | no, unit tests |
| `gateway/` | Sockets, clock and HTTP/2 | no, tests over real sockets |

## What is proved

For every sequence of calls to `Flight` in [core/src/lib.rt](core/src/lib.rt):

- After it gives out a batch, it gives out no other until `finish` is called (`NeverTwo`).
- Each batch begins right after the last frame that was sent, so no frame is skipped or sent twice (`NoGaps`).
- It refuses a frame only when 1,000 already wait (or after 2⁶⁴ frames), no arithmetic overflows, and no call panics or runs forever.

The statements are in [core/specs/Flights.antt](core/specs/Flights.antt). `tests/mutants.sh` breaks the code in seven ways, and the proof refuses each.

**It doesn't prove that the gateway never overlaps requests.** `finish` takes its caller's word that the request is over. That `session.rt` calls it only then, sends the frames that the batch names, and keeps the 1,000 ms grid is tested, not proved. So are WebSocket, JSON and HTTP/2. The executable is built with `proved = False`, and its build checks no proof.

## What is trusted

- **The compiler binary, which is also what checks the proof.** Rattle publishes none, and says that a bootstrap takes four to six hours. This one is a third party's build of the pinned commit, from [rattle-bench](https://github.com/CS21B043/rattle-bench). It isn't signed. The archive's checksum is pinned. At least five other people report the same `rattle` executable (`f33002fb…`) from their own bootstraps, but we didn't bootstrap it ourselves.
- **For the proof:** also twelve modules of Rattle's standard library that upstream hasn't proved. Rattle makes some checks only for a whole proved program, and this is a library, so those don't run.
- **For the gateway:** also rattle-async, rattle-h2, rattle-transport and RattleWire's `wire-core`, whose own proofs we didn't check.
- **On a Mac only, one more patched line** in rattle-async, for a bug in Rosetta. To stop watching a socket, Linux ignores the last argument of `epoll_ctl`, so Rattle leaves it unset, but Rosetta reads it as a pointer and crashes. [The patch](patches/rosetta-epoll-delete.patch) breaks the contract of the wrapper it calls, so rattle-async's own proof refuses it. The `justfile` applies it on a Mac. Images for real x86-64 don't have it. The untuned baseline and `rattle-hc-1` still did.

## Behavior that the contract leaves open

- With 1,000 frames waiting, it stops reading, so TCP holds the client back and nothing is dropped. A ping or close waits too, until the next flush.
- `start` with any other or repeated field closes with 1002. A single frame over 65,536 bytes closes with 1009. A message in fragments closes earlier, with 1003 or 1002, since none that long is valid.
- A request gets 2,000 ms in all and is never retried. A failure becomes an `error` message, as in `rust-axum`. After a timeout, the next request opens a new connection.
- The inference host is looked up once, at startup. If its address changes, the gateway has to be restarted, unlike `rust-axum`.
- A client that takes no bytes for 5 s is dropped.

## Running it

The gateway is built and run in `linux/amd64` containers and needs AVX2, which Docker Desktop's Rosetta emulates. `just rattle-test` also needs cargo and Python 3.10 or later on the host, for the simulator and the test client.

| Command | What it does |
|---|---|
| `just rattle-build` | Unit tests and the image |
| `just rattle-test` | Edge cases over sockets, then conformance three times, with the real simulator |
| `just rattle-proof` | The proof, and the seven broken versions |
| `just conformance rattle` | Conformance in Compose |

`just rattle-proof` takes 10 to 15 minutes the first time. Keep about 15 GB of Docker's disk free for it, and don't build the OxCaml images at the same time on a small disk. `just check` doesn't include these.

## Agent Build Log

2026-12-27, times in EST. Built by Claude (Opus 5.6), which knew nothing of Rattle before: the language was published after its training data ends.

| | |
|---|---|
| Runtime | Rattle at `3237c149`, with the libraries pinned in [versions.lock.toml](../../versions.lock.toml) |
| Production code | 988 lines without comments and blanks: 74 core, 606 protocol, 308 gateway. Plus 67 lines of specs and proofs |
| Tests | 426 lines of unit tests, 483 lines of tests over sockets, 31 lines that break the core on purpose |
| Start → first program → first green conformance | 19:55 → 20:17 → 20:34 (39 minutes) |
| Core proof accepted | 20:37 |
| Failed conformance runs before the first green | 3, all from the same crash |
| Human input | 2: permission to run the downloaded compiler, and approval of the plan |
| Agent-debuggability (1 trivial, 5 heavy human help) | 2 |

**Why 2.** Compiler errors were precise and often named the fix, and failed proofs showed the values that break the goal. No human helped with debugging. The one hard bug sat below the language and needed a core dump. Reading the language guide and the libraries' sources took most of the time before the first program.

**Failures and how they were found**

1. *The gateway died with a segmentation fault after a few connections.* Upstream's echo example died too, but only under Rosetta, not under QEMU. A core dump put the fault at `epoll_ctl`, and a 12-line C program reproduced it. Fixed by the patch above.
2. *The proof refused the core.* The code already stopped before the frame counter overflows, but `has_room`'s contract didn't say so. Fixed in the contract.
3. *A first message that isn't UTF-8 closed with 1007, not 1002.* Found by the tests over sockets.
4. *A silently dead inference connection was used again after every timeout.* Found by an independent review, and now tested.
5. *The core's contracts allowed a version that refuses every frame.* Found by the same review. The contract is stronger now, and one of the broken versions covers it.
6. Smaller: two wrong API names on the first compile, a missing `patch` program in the build container, and several tests that were too weak or assumed too much, found by two reviews.
7. *Docker's disk filled up.* The proof build ran beside `just conformance`, and both failed with "No space left on device". Each was then started again with enough space.

**Remaining gaps**

- It hasn't run without the rattle-async patch on real x86-64, where the patch shouldn't be needed.
- It uses its whole vCPU even at 1,400 streams, because in rattle-h2 a request that waits for its response keeps waking itself. At the edge that costs only about 5%.
- No measurement at 2 vCPU, and none of memory under load. Idle memory is about 260 MiB under Rosetta and about 1 MiB on the node.
- Nobody here has bootstrapped the compiler.
- Not in `just check`, `scripts/doctor.sh`, CI or the top-level README.
