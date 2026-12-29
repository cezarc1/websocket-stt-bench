# Rattle: build notes

One task per session on [rattle-async](https://github.com/by77er/rattle-async), HTTP/2 to the inference server. It passes conformance on an Apple Silicon Mac under emulation and on the x86-64 bench node. **4,900 streams at 1 vCPU** (two passes; 5,000 fails), bounded by the server, and the whole program passes Rattle's proof. It ran under the same harness and limits as the other servers, with three monitoring pods on the node, so it is exploratory.

| Version | What changed | 1 vCPU | Whole program proved |
|---|---|---:|---|
| First, untuned | | 4,800 | no |
| `rattle-hc-1` | Skips the read that finds nothing | 5,200 | no, the library's proof refused it |
| `rattle-hc-2` | The same, repaired | 5,000 | yes |
| `rattle-hc-3` | Two rules for each session proved | 5,000 | yes |
| **`rattle-hc-4`, the code here** | Waiting requests don't wake themselves | **4,900** | yes |

- **Tuning gained nothing that counts:** 100 streams, one search step. Each number comes from one search, so 4,900, 5,000 and 5,200 are too close to rank by.
- **Side by side** (36 runs, the rule written first), the untuned version has the higher p95 latency in 9 of 9 pairs against `rattle-hc-2`, so skipping the read helps. The repair that its proof asked for costs some of that: worse than `rattle-hc-1` in 8 of 9. No cost of the session rules showed.
- **At low load it now rests:** 21% of the core at 1,250 streams, where every version before used all of it.

Details: `docs/research/LOG.md`, from 2026-12-27 22:54 to 2026-12-28 10:18.

| Directory | Lines | What it does | No undefined behavior | Does what it should |
|---|---|---|---|---|
| `core/` | 115 | Keeps the audio, and decides when a request starts and which frames it takes | proved | proved |
| `protocol/` | 659 | Handshake, WebSocket messages, JSON, timer and replies, without IO | proved | two rules proved, the rest unit tests |
| `gateway/` | 307 | Sockets, clock and HTTP/2 | proved | tests over real sockets |

## It passes again above its limit

On 1 vCPU this server fails at about 5,000 to 6,000 streams, then passes at some higher loads. These runs from the evening of 2026-12-28 use the same image as the 4,900 result. The number is the p95 latency from the newest audio frame, whose limit is 350 ms.

| Streams | Run 1 | Run 2 |
|---:|---|---|
| 5,000 | pass (314 ms) | fail (510 ms) |
| 5,200 | fail (497 ms) | fail (432 ms) |
| 5,600 | fail (965 ms) | fail (956 ms) |
| 6,000 | fail (1,861 ms) | fail (1,873 ms) |
| 6,500 | pass (179 ms) | pass (180 ms) |
| 7,000 | pass (201 ms) | fail (1,990 ms) |
| 7,500 | pass (230 ms) | pass (240 ms) |
| 7,600 | fail (1,983 ms) | |
| 7,800 | fail (1,983 ms) | |
| 8,000 | fail (1,986 ms) | |
| 9,000 | fail (2,054 ms) | fail (2,075 ms) |

- **Two passes and a fail above would give 7,500.** We list 4,900, because it is the highest load with no failure at or below it. That is stricter than the rule for the other servers, whose limits may hide the same pattern: most were never tried well above their first failure.
- **The cause isn't known.** It isn't the build: optimizing the program as a whole saved about 0.5% of the CPU.
- **2 vCPU: 11,300,** which passed twice. 11,400 and 11,800 failed once each. Nothing between 1,800 and 7,200 was tried there, so a failing range could have been missed.
- **Async Rust got the same second look** at 8,400 and 9,200, and failed all four runs.

## What is proved

**The whole program has no undefined behavior,** such as memory corruption, for any input and any schedule of its threads. Rattle checks this of our code and the libraries together, down to the executable. The image's build runs the check and fails if it doesn't pass. The check needed no change to our code: it had been switched off, and Rattle's stock tactic answers the two goals that were left ([gateway/proofs/Lib.antt](gateway/proofs/Lib.antt)). It says nothing about what the program does. `main` promises nothing more, so a server that panics, hangs or sends nonsense would pass too.

**Two rules for each session,** for every sequence of calls to `Session` in [protocol/src/session.rt](protocol/src/session.rt). [protocol/RULES.md](protocol/RULES.md) has them in full, with what they leave out:

1. **One request at a time.** After it gives out a request, a session gives out no other until `reply` is called with that one. Calling it over twice doesn't compile.
2. **Exactly the frames it names.** A request that names frames `a` to `b` carries the audio of just those, in order. Each request begins right after the last frame that was sent. While the session streams, has room and isn't inside a split message, a whole 640-byte frame at the front of its input is kept, with the bytes that the client masked. A flush that is due sends what waits unless a request is open, and the next one is on the same grid.

`core` proves the same of its own part, and that no arithmetic there overflows and no call panics or runs forever. The statements are in [core/specs/Flights.antt](core/specs/Flights.antt), [protocol/specs/Rules.antt](protocol/specs/Rules.antt) and [protocol/specs/Sessions.antt](protocol/specs/Sessions.antt).

**Broken versions.** `tests/mutants.sh` breaks the code in 45 ways. A proof refuses 42, and the compiler the 3 that misuse a request. The first version of the rules let several through, such as a session that hangs up after one frame, so the rules were made stricter. Two reviews by agents that didn't write them, and these versions, found the holes. The checker didn't, since it only says that the code does what is written.

## What is only tested

- **That a request is over when `connection.rt` says so,** and that the inference server has stopped working on it by then.
- **The way between the socket and a session:** that all bytes are passed on once and in order, that `receive` skips no message and makes none up, and that `elapse` is called on time.
- That every session goes on: that it takes a valid upgrade and `start`, answers, never hangs and never panics.
- What WebSocket, JSON, HTTP and the replies say. The libraries prove more of their own parts than we rely on in any statement of ours.

## What is trusted

- **The compiler binary, which is also what checks the proofs.** Rattle publishes none, and says that a bootstrap takes four to six hours. This one is a third party's build of the pinned commit, from [rattle-bench](https://github.com/CS21B043/rattle-bench). It isn't signed. The archive's checksum is pinned. At least five other people report the same `rattle` executable (`f33002fb…`) from their own bootstraps, but we didn't bootstrap it ourselves.
- **Rattle's own trusted base:** its proof checker, the step from source to its intermediate code, its standard library's contracts, and its models of x86-64 and Linux. Its [threat model](https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/rattle/docs/THREAT_MODEL.md) lists known holes, and says to expect more bugs.
- **What the libraries assume,** which matters for losing no event, and not for memory safety: rattle-async's list about `epoll`, threads and how its pieces are put together (its `SPEC.md`), and that nobody forgets to wake a waiting HTTP/2 request.

## Patches to the libraries

- **[Skip the read that finds nothing](patches/rattle-async-skip-empty-read.patch),** in every image since `rattle-hc-1`. After a TCP read that doesn't fill its buffer, rattle-async waits for the next event before it reads again. It rests on one more assumption about Linux (E13 in the library's `SPEC.md`). That a read is skipped only when it may be is tested in the library's `tests/edges`, and not proved. The first version, in `rattle-hc-1`, was refused by the library's proof. This one is accepted.
- **[Stop waiting requests from waking themselves](patches/rattle-h2-no-self-wake.patch).** rattle-h2 called each waker that it replaced. For a request that waits, that was its own task's, so the server never rested. Now a replaced waker is only dropped. rattle-h2's proof accepts the patch, but it doesn't say that the right waker is called: of six broken versions it refuses four, and only tests cover the other two. If several tasks wait for the cancel of one request, only the last that asked is woken. The gateway doesn't do that.
- **[Rosetta](patches/rosetta-epoll-delete.patch),** on a Mac only. To stop watching a socket, Linux ignores the last argument of `epoll_ctl`, so Rattle leaves it unset, but Rosetta reads it as a pointer and crashes. The patch breaks the contract of the wrapper it calls, so rattle-async's proof refuses it. The `justfile` applies it on a Mac, and **what runs on a Mac is the same code built with no proof**. The untuned baseline and `rattle-hc-1` had it too.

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
| `just rattle-build` | Unit tests and the image. On x86-64 Linux, also the check of the whole program |
| `just rattle-test` | Edge cases over sockets, then conformance three times, with the real simulator |
| `just rattle-proof` | The proofs of each library, of `core` and of `protocol`, and the 45 broken versions |
| `just conformance rattle` | Conformance in Compose |

`just rattle-proof` takes about 25 minutes the first time. Keep about 15 GB of Docker's disk free for it, and don't build the OxCaml images at the same time on a small disk. `just check` doesn't include these.

## Agent Build Log

2026-12-27, times in EST. Built by Claude, which knew nothing of Rattle before: the language was published after its training data ends.

| | |
|---|---|
| Runtime | Rattle at `3237c149`, with the libraries pinned in [versions.lock.toml](../../versions.lock.toml) |
| Production code | 1,081 lines by `scripts/loc_count.py`: 115 core, 659 protocol, 307 gateway. 939 of them count in the comparison with the other servers, which leaves out the JSON reader. Plus 386 lines of specs and proofs in their own files. The first version had 988 and 67 |
| Tests | 476 lines of unit tests, 483 lines of tests over sockets, 111 lines that break the code on purpose |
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

- No test counts system calls, so nothing would notice if the skipped read came back. The library's own edge tests were run by hand, and no step here runs them.
- The repaired read costs a lock, and a wait that is given up forgets that the socket was empty. A profile puts these at about 0.7% and at most 1.2% of the core. Keeping that knowledge until the next `clear` should pass the proof, but wasn't tried.
- No measurement of memory under load. Idle memory is about 260 MiB under Rosetta and about 1 MiB on the node.
- Nobody here has bootstrapped the compiler.
- Not in `just check`, `scripts/doctor.sh` or CI.
