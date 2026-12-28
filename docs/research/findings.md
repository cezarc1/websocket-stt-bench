# Findings (curated)

Each finding carries one confidence label:

- **observed**: seen once in a run or log.
- **reproduced**: seen again in an independent run.
- **explained by intervention**: a controlled change (A/B) moved the result as the explanation predicts.
- **unresolved**: no explanation has been tested.

## Findings from the post-review re-measurement (2026-12-17 and 18)

Numbers are confirmed edges (two passes, a fail above) on the post-review images unless marked. Log entries are in `docs/research/LOG.md` under the dates given. One implementation per runtime, one node, one workload: every finding is about these servers, not about the languages in general.

### What the table says

1. **Within one language, a server's own event loop holds 1.5× to at least 1.8× more than an async runtime; garbage collection does not separate the field.** (observed; reworded 2026-12-23: the earlier heading said style separates the field more than language, but inside one style the languages spread further, async tasks from 1,700 in Python to 7,400 in Rust) The four fastest at 1 vCPU all run callbacks on their own event loop: Rust/mio ≥ 13,200 (11,400 until its copies were removed on 12-28, finding 19), OCaml 5.4 epoll 9,700, OxCaml epoll 9,600, C++ 8,700. The same language through an async runtime: Rust/Tokio 7,400 (at least 1.8× less, 1.5× before 12-28; it was 6,100 and 1.9× until its session loop was rewritten on 12-19, findings 17 and 18), OxCaml + Async 6,400 (1.5×), OCaml 5.4 + Async 5,900 (1.6×). Confounds: Rust/mio also uses two threads and HTTP/1.1; the OCaml pairs differ in libraries, not only in style. (12-17 17:34, 18:40, 21:18, 23:40)
2. **The compiler made no difference for the OCaml epoll source.** (observed) Same source, OxCaml 9,600 and stock OCaml 5.4 9,700. (12-17 23:40)
3. **Free-threaded Python buys nothing on this workload.** (reproduced at three sizes) 1,700 / 3,000 for both builds at 1 and 2 vCPU; at 4 vCPU the GIL build (four worker processes) holds 5,200 and the free-threaded build (four threads) 4,800. run10 had free-threading ahead at 2 and 4 vCPU; that is gone. (12-17 20:39, 20:54; 12-18 00:45, 09:02, 09:25)
4. **Capacity per vCPU fell as we scaled up one gateway.** (observed) 1 → 2 vCPU gives 1.21× (Go) to 1.95× (Java). At 4 vCPUs, the five servers with confirmed limits handled 69–76% as many streams per vCPU as at 1. We didn't compare multiple gateway replicas. Scala handled 57% more streams than the Amdahl curve predicted and Go handled at least 62% more. (12-18 09:02, 09:25)
5. **Go's and Scala's 2-vCPU edges are dips.** (reproduced for Go: run10 and now; cause unresolved) Go 5,700 → 6,900 → ≥ 12,500, failing at 2 vCPU on 1.3 of 2 cores with no throttling. Scala 2,000 → 2,800 → 5,500, failing at 1 and 2 vCPU by refusing connections during the ramp and at 4 vCPU on latency. (12-18 01:03, 05:50, 09:02)

### What moved the numbers

6. **A code review of every server raised most edges and reordered the top.** (observed; one before/after per server) run10 → after: Rust/mio 7,500 → 11,400, OxCaml epoll 4,800 → 9,600, Scala 1,300 → 2,000, Elixir 1,300 → 1,700, Pythons 1,400–1,450 → 1,700, C++ 8,100 → 8,700; no gain for Rust/Tokio and OCaml 5.4 + Async; OxCaml + Async regressed at its edge. Bun's change (3,400 → 5,900) is mixed with the lookup artefact below. (12-17 21:11)
7. **Reviewers could not predict the size of a fix's effect.** (observed) 12 predictions with ranges: 3 inside, 6 too low, 3 predicted a gain where there was none. (12-17 21:11)
8. **Five servers' edges are set by one deployment setting, with no code change.** (explained by intervention: same image, one setting changed, edge searched or probed on both sides)
   - Async's per-cycle scheduler limits: OxCaml + Async 2,800 → 6,400, OCaml 5.4 + Async 2,600 → 5,900. (12-17 22:00, 22:55, 23:18; 12-18 03:04, 04:43)
   - Connections to the inference simulator: Rust/Tokio 512 → 16 gave 5,300 → 6,100 at 1 vCPU and nothing at 2 vCPU (10,600 vs 10,500) on the old session loop; on the rewritten one 6,400 → 7,400 at 1 vCPU and 11,800 → 10,800 at 2 vCPU, so the setting flips sign with size (finding 18); 4 connections collapse. Go 4 → 16 gives 4,800 → 5,700 and 5,900 → 6,900. (12-17 22:14, 23:57; 12-18 00:03, 03:30, 03:38, 05:01, 05:50)
   - Java carrier threads, see 11.
   - Probed and found not to matter: Elixir's pool (512 vs 16), C++'s connections (32 / 128 / 512), Java's client count (64 vs 16). (12-18 03:48, 04:02, 04:07)
9. **Java at 4 vCPU is limited by a heap sized for 1 vCPU.** (observed) 3 GiB heap; 172–1,767 ZGC allocation stalls (median 3–4 ms) in the two passing runs, a heap-space exit at 11,600. Confirmed 11,000, 19% under its curve. Not tested with a larger heap. (12-18 09:02)

### What the harness taught

10. **Per-session name lookups in the load generator were deciding edges.** (explained by intervention) 4 of 87 attempts by name failed on a single session that timed out connecting; none of the first 5 by address did (not counted since). Bun on the same image: 3,900 by name, 5,900 by address. All published numbers are by address. The load generator still resolves per session when given a name. (12-17 19:50, 20:12, 21:27, 22:32)
11. **Java with virtual threads drops sessions in bursts below its CPU edge unless it has more carrier threads than cores.** (effect explained by intervention; mechanism unresolved) One carrier per core (the JDK default): 11 collapses in 14 attempts at 3,400–3,800 on 1 vCPU across four variants, and a collapse at 6,200 on 2 vCPU (one attempt), with the frame readers still running, no flush timer firing for 2.6–5.3 s, and no GC stall or pause in the log. Unchanged by caching DNS forever, by the serial collector, or by platform-thread pollers. Two carriers per core: 0 sessions closed in 12 attempts at or below the edge across both sizes; confirmed 3,700 and 7,200 (default: 3,400 and 5,900 on the previous image). The explanation that fits (virtual threads are not time-sliced, so timer-driven threads wait on readers that never block; extra carriers hand fairness to the kernel) was not observed directly. Open: on the default, the fixed image collapsed at 3,400 in 2 of 5 attempts and the previous image in 0 of 4. (12-18 04:25 to 06:48)
12. **Unit-level verification did not predict capacity.** (observed, one case) The Java change passed 31 tests, mutation testing (9 of 11 killed, then the rest), the full gate and cluster conformance, and failed its first cluster attempt. (12-18 01:18, 04:25)
13. **An agent documented a protocol the server never used.** (observed) Java's code, comments and docs said HTTP/2 to the simulator; on the wire it was HTTP/1.1 keep-alive. Helidon 4.3.0's HTTP/2 client was then tried and is unusable here (a timeout closes the shared connection). (12-18 00:50, 00:58)
14. **Overload behaviour is unspecified and the servers disagree.** (observed) Only Bun, Elixir and Java close sessions with 1013 when they fall behind; the other eleven never shed. Past their edges C++ (13,800 at 2 vCPU, 3 of 3), stock OCaml epoll (16,500), Python GIL (6,700 at 4 vCPU) and Scala (6,000 at 4 vCPU) were killed for memory. (12-18 02:58, 04:40, 04:52, 09:02)
15. **The load generator is the limit above about 12,500 sessions.** (reproduced) Rust/mio at 1 vCPU, C++ at 2 vCPU and Go at 4 vCPU end in INVALID attempts (send lag), so those three rows are lower bounds. On 12-28 it drove 13,200 cleanly three times and lagged at 13,000 three times, so the limit is a band, not a line. (12-18 02:27, 02:58, 09:02; 12-28 04:42)
16. **The harness did not save the server's own output.** (observed) The one missing artefact cost a wrong diagnosis: Java's stall was attributed to the collector until the pod log was captured by hand. Burst closes at 1 vCPU (no stall) and at 4 vCPU (real allocation stalls) look identical from outside. (12-18 04:35, 05:12, 09:02)

### Why the hand-written loop holds more (profiled 2026-12-18)

17. **The gap between async and hand-written Rust is a quarter the agent's code and three quarters the layers above epoll; almost none of it is kernel work.** (profiles: observed, one per point; the lean loop's gain: explained by intervention, same image and one switch; LOG 12-18 17:01 to 18:42)

    | 1 vCPU | Rust/Tokio default at 6,000 | Rust/Tokio lean at 7,400 | Rust/mio at 6,000 | Rust/mio at 11,000 |
    |---|---|---|---|---|
    | confirmed edge | 6,100 | **7,400** (7,500 split 1–1, 7,600 fail) | 11,400 | 11,400 |
    | CPU | 1.00 core | 1.00 | 0.90–0.93 | 1.00 |
    | added p50 | 116–125 ms | 106–112 ms | 12–13 ms | 84–101 ms |
    | per frame: total / in system calls / outside | 3.3 / 1.5 / 1.8 µs | 2.7 / 1.3 / 1.4 µs | 3.0 / 2.2 / 0.8 µs | 1.8 / 1.2 / 0.6 µs |
    | `recvfrom` per frame | 0.90 | 0.61 | 1.01 | 0.29 |
    | `epoll_wait` per second | 4.6–5.0 k | 3.8–4.1 k | 10.2–11.3 k | 3.9–4.2 k |
    | samples in symbols naming the async runtime | 16.0% | 13.3% | none | none |

    - All three servers parse frames with `tungstenite`, so parsing is common.
    - **The lean loop** (measured as `SESSION_LOOP=lean` in image `lean-tokio`; since 12-19 the server's only loop, `services/rust-axum/src/session.rs`): one task per session instead of two, no channel, no mutex, frames copied into one buffer, the inference call polled in the session task; Tokio, axum, reqwest over HTTP/2, 16 connections and a per-session timer all kept. Same image as its control: default loop 6,100 pass and 6,200 fail (the published edge); lean loop 7,400 pass twice. +21%. It saved 0.4 µs per frame outside the kernel and 0.2 µs inside it (fewer receive calls per frame).
    - **What remains, lean against hand-written, edge against edge:** 0.9 µs per frame, of which 0.84 is outside system calls and 0.04 inside. Top named items in the lean profile: axum's `WebSocket::poll_next` 6.0%, Tokio's `Registration::poll_ready` 4.1%, `Sleep::poll` 2.1%, `BytesMut::split_to` 2.1%, `wake_by_val` 1.6%. Named-runtime share is a lower bound (19% of samples are under the report's 0.2% cut-off, libc is unsymbolised, fat LTO inlines library code into callers).
    - **Batching:** the hand-written loop's receive calls per frame fall from 1.01 to 0.29 between 6,000 and 11,000 and its system-call time per frame from 2.2 to 1.2 µs. The lean loop gets some of this (0.61), the default loop little (0.90).
    - At equal load (6,000) the default async server and the hand-written one use almost the same CPU, so "CPU per frame at the edge" is not a constant of a server.
    - **Predictions, each written before its data:** "a third of Tokio's CPU is runtime code": not met as written (16% named). "Rust/mio near half a core at 6,000": wrong (0.90). "Receive calls per frame well below 1.0 at 11,000": held (0.29). "System-call time per frame below 1.0 µs there": not met (1.2). "Lean loop lands at 6,600–7,300, gap to Rust/mio stays 1.55× or more": 7,400 and 1.54×, both one step outside, in the direction of the agent's code mattering more than I estimated.
    - **Consequence for finding 1:** "1.9× in Rust" mixes style with this server's code. Like for like it is 1.5×, the same as the OCaml pairs.
    - Not separated: Rust/mio's second thread (17% of its samples at 11,000) and HTTP/1.1 to the simulator. Not generalised: the OCaml pairs, Go and Java were not profiled, and no other server has had a profile-guided rewrite, so other rows may hide the same kind of 20%. The profile of the lean loop is at 1 vCPU only. The profiler takes CPU from the pod's quota, so a server at its edge fails its gates while recorded; none of the eight profiled attempts is a capacity result.
    - Independent review of the lean loop (Opus 5.5, medium): no protocol difference; two low-severity behaviours under backlog or a slow reader, not changed (LOG 18:42).
    - Tools: `scripts/bench/homelab/profile_server.sh`, `profile_in_pod.sh`, `profile_summarize.py`, `campaigns/lean_tokio_chain.sh`; raw output in `results/homelab/profile/` and `results/homelab/v2/lean-tokio-*`.

18. **The rewritten loop became the async Rust row, and at 2 vCPU the number of inference connections, not the loop, sets its edge.** (edges: confirmed, passed twice with a fail above, except where marked; the connection count as the cause: explained by intervention; the mechanism behind it: hypothesis; LOG 12-19 01:00 to 07:58)

    | Rust/Tokio, one task per session (image `lean-only`) | 16 connections (the row) | 64 | default 512 |
    |---|---|---|---|
    | 1 vCPU | **7,400** (7,600 fails on latency) | below 7,400 (fails twice there; edge not searched) | 6,400 (6,500 split, 6,600 fails) |
    | 2 vCPU | **10,800** (11,000 fails on errors only) | 11,200 (11,400 fails on latency) | 11,800 (12,000 fails on latency) |
    | old two-task loop, 1 / 2 vCPU | 6,100 / 10,500 | not measured | 5,300 / 10,600 |

    - The old loop was deleted, not kept behind a switch: every other row is the server after its fixes. 617 lines (was 644). The single-loop image reproduced the switch-selected result (7,400 pass twice, 7,600 fail).
    - **No connection count wins at both sizes.** More connections cost capacity on one core (7,400 → under 7,400 → 6,400) and buy it on two (10,800 → 11,200 → 11,800). The row stays at 16, the setting it was tuned at on one core; the README footnote carries the default's numbers.
    - **At 2 vCPU with 16 connections both loops stop in the same place for the same reason:** a small share of inference calls fail (at 11,000: 1,751 of 495,000 flushes, 0.35%, with 121 requests abandoned at the simulator) while every latency gate still has margin (added p50 45 ms). The old loop failed the same gate at 10,600 and 10,800. So the rewrite bought 3% at 2 vCPU against 21% at 1 vCPU.
    - **Cause, by intervention:** with 64 connections on the same image and layout, 11,000 and 11,200 pass with no failed calls at all, and the edge becomes a latency edge; with 512, the same up to 12,000.
    - **Ruled out: uneven load on the simulator's replicas.** I first blamed it (ledger sizes per replica in the failing attempt were 11.4 / 5.0 / 23.3 MB, one replica taking 59%). With the simulator as a single replica on the same four CPUs, 16 connections still fail at 11,000 on errors alone (518 errored flushes) and at 11,400. The imbalance is real and harmless here.
    - **Mechanism, not measured:** at 11,000 each HTTP/2 connection carries about 690 sessions; the simulator accepts hyper's default of 200 concurrent streams per connection; a 2-vCPU server throttled a quarter of the time releases flushes in bursts, so requests may queue for a stream until a few pass the client's 2 s timeout. Nothing recorded shows the queueing itself.
    - **Go's 2-vCPU dip is not this.** On a single replica Go passed 7,000 once (6,900 is its confirmed edge) and failed 7,400 on every gate. One step of movement, inside noise; still unexplained.
    - Scaling factor for the row: 1.46× at 16 connections, 1.84× at the default (6,400 → 11,800); best against best 7,400 → 11,800 is 1.59×.
    - Prediction record: "the rewritten loop will clear 12,400 at 2 vCPU": wrong (10,800 at 16 connections). "6,300–6,800 at the default on one core": held (6,400). "Errors vanish with one replica" (70%): wrong. "64 connections pass 11,000 with no errors" (75%): held. "64 connections fail 7,400 at least once on one core" (60%): held, twice.

19. **Removing Rust/mio's payload copies, with a cheaper receive call, raised it from 11,400 to at least 13,200 on one core; the batch copies alone were not the bottleneck.** (three passes at 13,200, no valid fail; which change does how much: not resolved; LOG 12-27 23:18, 12-28 04:42)
    - The two batch copies were 2.8% of samples. Removing them alone gave one pass at 12,000 and one fail at 11,800, inside noise. Adding the direct `recvfrom` landed around 12,000 with mixed results. The step past 12,400 needed the shared read buffer as well.
    - **At 2 vCPU it is confirmed at 12,400, below its 1-vCPU number, on 1.17 of 2 cores.** All four runs with errors there (three fails, one invalid) show one or two bursts: no request leaves the server for 100 to 200 ms, then more batches are waiting than the 2,048 inference connections can take and the extra ones are rejected at once. Why the inference thread stalls is unknown. Older builds show the same errors at 1 vCPU.
    - This server has now had a profile-guided pass that only Rust/Tokio also had, so its lead over the other rows is partly extra attention.

## Story B evidence (retrospective)

Mined 2026-12-15 from the README, services/*/BENCHMARK.md, git history, results/homelab and the PR #1 / PR #2 bodies. Capacities are confirmed sessions.

| Gateway | First measured (when) | run9 1 / 2 vCPU | App LOC | Debug iterations | Human interventions | Debuggability | Notable correctness failures |
|---|---|---|---|---|---|---|---|
| C++ | 4450 (≤2026-05-15; irreproducible) | 8300 / 9000 | 1551 | not recorded | "take over and repeatedly steer" (README) | not recorded | SIGSEGV use-after-free; 150-frame cap |
| rust-sync | ~825 → 4400 (2026-05-17) | 7500 / 8700 | 1221 | not recorded | not recorded | not recorded | late result on next batch; missed Close |
| rust-axum | 3475 (dir 2026-05-10) | 5100 / 8300 | 696 | not recorded | "one or two prompts" (README) | not recorded | ping before start closed 1002 |
| oxcaml-epoll | 2900 (2026-07-05) | 4800 / — | 1680 | not recorded | not recorded | not recorded | pool-exhausted frame re-sent frames |
| Bun | 2550 (2026-05-11) | 3400 / — | 734 | not recorded | not recorded | not recorded | silent stop on dropped send; wrong partials in overload |
| Go | 2500 (2026-05-11) | 3250 / 4400 | 893 | not recorded | not recorded | not recorded | >8 KiB closed 1009 |
| Java | 2625 (2026-05-11) | 3200 / 5600 | 917 | not recorded | not recorded | not recorded | unsynchronised sends; no fragment reassembly; OOM exit 0 |
| OxCaml/Async | 1050 (2026-05-16) | 3200 / — | 879 | not recorded | plan, push/CI/cluster/PR approvals, direction calls (PR #1) | 3/5 (PR #1) | timeout resend race; fragmentation |
| OCaml/Async | 1212 (2026-05-16) | 2600 / — | 850 | 2 (PR #2) | 3 listed (PR #2) | 3/5 (PR #2) | fragmentation; session leak |
| Python GIL | 1100 (≤2026-05-15) | 1450 / 1950 | 678 | not recorded | "one or two prompts" (README) | not recorded | binary-first closed with no code |
| Python FT | 180 (≤2026-05-15) | 1450 / 2500 | 678 | not recorded | same | not recorded | Granian lost wakeup |
| Elixir | 1250 (≤2026-05-15) | 1350 / 2400 | 784 | not recorded | not recorded | not recorded | crashed task wedged session |
| Scala | 1400 (≤2026-05-15) | 1300 / 2050 | 726 | not recorded | not recorded | not recorded | wrong close codes; dropped partials; TCP-split frames closed 1003 |

Essentially unrecoverable from the repo: debug iterations, human interventions and debuggability scores for 11 of 13 gateways. Only the two OCaml PR bodies have them, and PR #1 gives no iteration count. The README's prompting remarks are unquantified anecdotes. Exact first-measurement dates before the initial commit (2026-05-15) are inferred from result directory names.

## Open surprises, ranked

*Written 2026-12-15 against run9. Status on 2026-12-18 follows each item in italics.*

1. **Is C++'s 9000 the gateway or the shared inference path?** (unresolved) Rerun 9100 with inference on more cores or replicas; if the timeouts vanish, it was inference. *Superseded: after the review C++ holds ≥ 12,600 at 2 vCPU with the inference queue at 0; the load generator is the limit (finding 15), and its own single curl thread is the suspected ceiling.*
2. **How much of the 8-102% lift is loadgen vs the k3s upgrade?** (unresolved) Interleave old flags (`--read-buffer-bytes 131072 --tcp-nodelay false`) and new at fixed points on today's node. *Still open.*
3. **Why does Bun return wrong values under overload?** (unresolved) Locally stall inference past the 2 s timeout with two sessions and check whether a late response lands on the next batch (as rust-sync's did). *Not re-tested on the post-review image.*
4. **Java's cliff at 0.16 cores.** (unresolved) Run 3300 with `-Xlog:gc` and JFR `jdk.VirtualThreadPinned`; repeat the 128m vs 512m direct-memory A/B. *Largely answered: finding 11.*
5. **Go fails p95 at 1.4 of 2 cores.** (unresolved) Run 4500 with `gctrace=1`, then with GC off, plus a mutex profile. *Partly answered: 16 connections add 17% (finding 8); it still fails at 1.3 of 2 cores (finding 5).*
6. **rust-sync beat C++ in May and trails in run9.** (unresolved) Run the pre-#16 C++ image (sha-567fb3a) on the run9 harness. *Overtaken: Rust/mio 11,400 against C++ 8,700 after the review.*
7. **Elixir and Scala at 1 vCPU: actor model or these implementations?** (unresolved) Scheduler/msacc profile at Elixir 1300 to split framing, Finch and GC. *Still open; both rose after the review (1,700 and 2,000) and Elixir's pool size is not the limit.*
8. **GIL Python's 2-vCPU edge is 2 connect timeouts.** (unresolved) Five repeats at 2000 with a deeper listen backlog. *Explained: lone connect timeouts were the load generator's name lookups (finding 10).*
9. **oxcaml-epoll is capped by its 1024-slot pool at 4900.** (unresolved) Rerun with 2048 slots to find the CPU edge. *Answered by the review fixes: 9,600 at 1.0 of 1.0 core.*
10. **Is the harness valid above 7500?** (unresolved) Rerun the injected-delay calibration at 8000-9000 sessions; harness-ceiling2 passed 10000 with 127,933 verifications dropped. *Answered for today's layout: clean to about 12,500 (finding 15).*
