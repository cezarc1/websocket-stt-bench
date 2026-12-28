# Research log

## How to use this log

- Append-only. Entries are dated and never rewritten; corrections go in a new entry that points at the old one.
- Every entry has the same shape: Question / Expected / Ran / Happened / Surprise / Doubts / Figure idea / Source.
- Predictions are written before the data exists. If none was written, the entry says "not recorded".
- Only the lead session appends.

## Provocations (predictions to be written before re-measurement)

- Is Rust the best language for agents to write in?
  - Prediction: not yet recorded (owner to fill in before Milestone 3)
- Does Python have any value once code is free, and does free-threading change that?
  - Prediction: not yet recorded (owner to fill in before Milestone 3)
- Can Elixir justify itself on its supposed home turf?
  - Prediction: not yet recorded (owner to fill in before Milestone 3)
- Is the dislike of Java still justified if nobody reads the code?
  - Prediction: not yet recorded (owner to fill in before Milestone 3)
- Is C++ worth the trouble over Rust for an agent?
  - Prediction: not yet recorded (owner to fill in before Milestone 3)
- Does the simplest implementation (async Rust) win once memory, code size and agent cost are counted?
  - Prediction: not yet recorded (owner to fill in before Milestone 3)

## Human attention (estimates)

| Date | Activity (specification / harness / evaluation / implementation / optimization / interpretation) | Active human minutes (estimate) | Agent cost if known | Notes |
|---|---|---:|---|---|

## Backfilled entries (mined 2026-12-15 from repo history; not written at the time)

Caveats:

- There are no services/*/README.md files and no "Agent Build Log" sections anywhere in the repo. The only two filled-in logs are in the GitHub PR #1 and PR #2 bodies.
- Dates for the 2026-11-02/03 A/Bs come from file mtimes (inferred).
- The mutant count is inconsistent: commit 8316029 says 12, README says 13.

Abbreviations: BM/x = services/x/BENCHMARK.md; RH = results/homelab. Capacities are confirmed sessions; latencies are newest-frame p50/p95 unless stated.

### 2026-05-16 — OxCaml gateway forced onto a hand-rolled transport
- Question: Can OxCaml serve the protocol, with the one-inflight invariant proven by `@ unique`?
- Expected: Package stack (websocket-async/cohttp-async) and a compile-time proof (inferred from fcaca13).
- Ran: 1-vCPU sweeps, results/ocaml-oxcaml-1vcpu-2gib-20260516{,-tuned}.
- Happened: 1050 → 1750 (keep-alive) → 2075 (zero-copy); two 1-vCPU replicas 3350.
- Surprise: digestif won't build on OxCaml, so RFC 6455/SHA-1/base64 were hand-written; `@ unique` blocked by un-annotated Async; `parallel` inapplicable; `with_timeout` doesn't cancel, so a timed-out request could resend.
- Doubts: Old loadgen; hand-rolled shim excluded from app LOC (365 lines).
- Figure idea: Capacity staircase per transport change.
- Source: fcaca13, e63b937, a95d72e, 9d86c2e, 801d242; PR #1; BM/ocaml-oxcaml.

### 2026-05-16 — Stock OCaml: the OxCaml "win" was mostly transport
- Question: What does OxCaml add over OCaml 5.4.1?
- Expected: Apparent 1.71× OxCaml advantage (PR #2).
- Ran: Package-stack build, then raw-transport build.
- Happened: 1212 (package stack) → 1930 (raw); gap to OxCaml ~1.07×.
- Surprise: The best stock implementation is not the smaller library-based one.
- Doubts: Early points contaminated by concurrent loadgen work, discarded (PR #2); run9 gap is wider (2600 vs 3200) after OxCaml GC tuning.
- Figure idea: Library vs raw transport bars, both compilers.
- Source: PR #2; 19015fc; BM/ocaml-websocket-async.

### 2026-05-17 — rust-sync: two threads beat C++ at 1 vCPU
- Question: Why does async Rust (3475) trail C++ (4450)?
- Expected: Residual gap blamed on HTTP/1.1-vs-HTTP/2 and hand-rolled mio.
- Ran: Three architectures at 1 vCPU, image sha-1485d85.
- Happened: Thread-per-connection ~825 → single mio loop 3150 → inference on its own thread 4400 (2 vCPU 5500); C++ 4350.
- Surprise: Same transport, +40% from the thread split; the cause was single-loop contention.
- Doubts: 1.1% margin on the old loadgen; run9 reverses it (C++ 8300 vs 7500).
- Figure idea: Three-stage architecture bars with the C++ line.
- Source: c3da54b; PR #7; BM/rust-sync.

### 2026-05-17 — The published C++ 4450 came from a crashing binary
- Question: Is C++ a fair same-harness comparator?
- Expected: README's 4450 reproduces.
- Ran: Re-sweep on crash-fixed image sha-567fb3a.
- Happened: Old image SIGSEGVs (exit 139) under load (BM says ~2000; commit says ≥3150); fixed image 4350 ↔ 4400.
- Surprise: Use-after-free in WsSink; the image also no longer built under Bazel 9.1.0.
- Doubts: The "~2% cost of the fix" is one sweep pair.
- Figure idea: none
- Source: c3da54b; BM/cpp23-uwebsockets.

### 2026-10-28 — Verifying every partial found contract bugs in all 13 gateways
- Question: Does benchmark traffic get checked at all?
- Expected: not recorded
- Ran: New verify.rs (exact stub recompute, seq continuity), 7-case conformance, one review agent per gateway plus independent verifiers.
- Happened: Previously only one 1-frame golden was exact. Bugs included: C++ 150-frame cap overwrote frames (4000 `continuity_gap` errors at 4000 sessions on the old image); rust-sync attached a late result to the next batch; Scala dropped partials on a full queue and sent 1000 instead of 1002/1003; Java sends not thread-safe.
- Surprise: The old payload repeated every 125 frames, so stale results aliased.
- Doubts: New payload adds ~3% stub CPU; earlier runs not comparable.
- Figure idea: Bug-class × gateway matrix.
- Source: 510f0ae, ab829e3; PR #17, #18.

### 2026-10-28 — Split-node run: inference became the knee
- Question: Re-measure all 13 with inference on a second node.
- Expected: not recorded
- Ran: values-split-nodes.yaml; one 6-CPU inference replica on node `2080`; images `gateway-fixes`.
- Happened: Inference clean at 6000 req/s, saturating at 7000; C++ 2 vCPU 5900 sits on that knee. C++ 1 vCPU 4350 → 3000; Scala 1400 → 600; async Rust 2 vCPU 4250 → 5350.
- Surprise: A/Bs cleared the code changes; the split cost C++ ~20%.
- Doubts: A/Bs were single repeats; Scala and Rust shifts "not isolated".
- Figure idea: Inference open-loop latency vs rps with the gateway ceilings marked.
- Source: BM/cpp23-uwebsockets, BM/scala-pekko, BM/rust-axum; ab829e3.

### 2026-11-02 — Free-threaded Python's "ceiling" was a Granian lost wakeup
- Question: Why does 3.14t fail at ~180 sessions with ~100 ms latency?
- Expected: "likely stack/runtime interaction in Granian/FastAPI/Starlette" (BM/python-fastapi).
- Ran: Granian 2.7.4 → 2.8.7; run3 side by side.
- Happened: Before: 180 (May), 175 (Oct), failing even at 50; run1 had no confirmed point. After: 3.14t 1150/1800, 3.15t 1250/2000.
- Surprise: `add_done_callback` raced `set_result`; a receive/send was never resumed.
- Doubts: A separate Granian transport-lock/GIL deadlock was worked around, not fixed upstream.
- Figure idea: Before/after bars.
- Source: 8316029 (Granian bullet); RH/run1/pythonFt.result.json; README.

### 2026-11-02 — run2 regression and the pinning A/B
- Question: Why did run2 come in under run1?
- Expected: Runs agree (inferred).
- Ran: RH/run1, RH/run2, ab-loadgen, ab-pinned, ab-explain-pin.
- Happened: 6 of 7 gateways dropped one step (C++ 3900 → 3600, rust-sync 3900 → 3800). Loadgen with 12 CPUs: rust-sync 3800 p50 183 → 201 ms; loadgen on E-cores 236 ms. Gateway pinned vs unpinned at rust-sync 4800: 196 vs 419 ms.
- Surprise: Unpinned, the gateway left cores 0,2 idle and ran on the loadgen's cores.
- Doubts: Single node; the 10-core loadgen A/B was confounded (PR #19).
- Figure idea: Per-core-group busy time, pinned vs unpinned.
- Source: 8316029 (pinning bullet); RH/ab-*.log; README.

### 2026-11-02 — Overload wedged or killed gateways (date inferred)
- Question: Does overload degrade or break gateways?
- Expected: Degradation only (commit's stated rule).
- Ran: Sweeps past the edge; RH/run1-elixir512.
- Happened: Elixir: Finch never replied after a mid-body timeout, session wedged to OOM. Java: heap OOM killed the listener and the JVM exited 0. Bun retained ~2 GB. C++ OOMKilled at 2 GiB (5450 sessions, 2 vCPU).
- Surprise: Elixir's 50 HTTP/2 pools were starved by BEAM scheduling, producing 2 s timeout bursts instead of latency growth; 512 pools fail on latency.
- Doubts: The 300-frame backlog cap (close 1013) changes failure shape for three gateways.
- Figure idea: none
- Source: 8316029 (overload bullets).

### 2026-11-03 — The loadgen's 128 KiB read buffer was the bottleneck
- Question: Is the harness faster than the fastest gateway?
- Expected: not recorded
- Ran: RH/harness-ceiling, harness-fix (async Rust on 12 CPUs, 6000 sessions), then run9.
- Happened: Old flags: 121/157 ms, send lag p50/p99 12.5/32.5 ms, loadgen 7.59 cores. Fixed (4 KiB, TCP_NODELAY): 99/130 ms, lag 1.2/2.8 ms, 3.76 cores. Ceilings: C++ 4100 → 8300, rust-sync 4800 → 7500, async Rust 3350 → 5100, Scala 1150 → 1300.
- Surprise: tungstenite zero-fills the buffer on every read attempt; the lift was 8-102%, largest for event-loop gateways.
- Doubts: k3s v1.35.4 → v1.37.1 at the same time; no interleaved A/B.
- Figure idea: Old vs new ceiling per runtime.
- Source: RH/harness-fix.log; PR #20; README.

### 2026-11-04 — C++ 2 vCPU: 9000 confirmed, 9100 once each way
- Question: Where is C++'s 2-vCPU ceiling?
- Expected: "should scale in-pod" (BM/cpp23-uwebsockets, Gaps).
- Ran: RH/run9-full/2vcpu.
- Happened: 9000 confirmed; 9100 1/2; 9200 fails on err_rate 4.75e-05 (19/399708). Only 1.08× over 1 vCPU; latency healthy (117/150 ms); gateway ~1.75 cores.
- Surprise: Every error is an inference-request timeout; inference at 1.6 cores, its highest.
- Doubts: Not isolated; verifier dropped 13-17k partials at failing points; send-lag p999 45-62 ms above 7500.
- Figure idea: Gateway/inference/loadgen cores vs sessions near 9000.
- Source: BM/cpp23-uwebsockets; README; docs/WS_EVAL_OBSERVABILITY_CAUSALITY.md.

### 2026-11-04 — Java fails as a cliff
- Question: How does Java degrade past its edge?
- Expected: "strongest GC'd runtime" (initial README).
- Ran: run9.
- Happened: 3200 / 5600. At 3300: p95 531 ms, oldest p95 6.5 s, gateway at 0.16 cores, 2844 errors. At 5650: p95 3.7 s, 2583 sessions closed.
- Surprise: The gateway stalls rather than saturates.
- Doubts: Single pass; ab-java-direct (one repeat, 2500 sessions) showed MaxDirectMemorySize 128m vs 512m moving latency 152/317 → 107/193 ms.
- Figure idea: p95 vs sessions, Java against Go.
- Source: BM/java-helidon-nima; RH/ab-java-direct.log.

### 2026-11-04 — Bun returns wrong partials past its edge
- Question: What limits Bun?
- Expected: not recorded
- Ran: run9 1 vCPU.
- Happened: 3400 confirmed at ~0.8 core; 3600: 21,172 timeout error frames; wrong or misattributed partials: 36 at 3700, 1,795 at 3900.
- Surprise: Not CPU-bound; its `fetch` client gives out, then correctness breaks.
- Doubts: Mechanism unknown; 2 vCPU never measured.
- Figure idea: Errors and correctness errors vs sessions.
- Source: BM/typescript-bun; README.

### 2026-11-04 — Elixir and free-threaded Python: 1 vs 2 vCPU
- Question: Who uses the second core?
- Expected: "BEAM shines as soon as you add more cores" (initial README).
- Ran: run9.
- Happened: Elixir 1350 → 2400 (1.78×); 3.15t 1450 → 2500 (1.72×); GIL 1450 → 1950 (1.34×); Java 1.75×.
- Surprise: 3.15t ties GIL at 1 vCPU; Elixir sits beside Python at 1 vCPU.
- Doubts: GIL's 2-vCPU edge is 2 connect timeouts; Python 2 vCPU uses GRANIAN_LOOPS=2.
- Figure idea: Slope chart, 1 → 2 vCPU.
- Source: README; BM/python-fastapi; BM/elixir-phoenix.

### 2026-12-15 — Harness v2 contract frozen
- Question: Can a gateway pass while doing less work than specified?
- Expected: Yes, in several ways.
- Ran: Code read of loadgen/rust and scripts/bench/eval_slo.py at 8316029.
- Happened: (a) the stub is public and deterministic, so a gateway can answer without calling inference; (b) payloads are byte-identical across runs, so results are cacheable; (c) no gate counts expected responses; (d) up to 300 frames (6 s) may go unanswered at the end of a session; (e) inflight_model_jobs and flush_lateness_ms are self-reported and unchecked.
- Surprise: The inference server already reads every body, so a per-request witness ledger keyed on a 64-bit body fingerprint costs about 8 µs per 32 KB request against 91 µs for the stub (measured on the dev machine), and identifies session and frame range with no wire change; the 32-bit stub checksum would have produced roughly 80 colliding pairs per 9,100-session run.
- Doubts: None of (a)-(e) has been demonstrated with a real mutant yet (Milestone 2).
- Figure idea: Cheat matrix, naive versus new evaluator.
- Source: docs/HARNESS_ARTIFACT_CONTRACT.md, commits 2393232..f1ac0c6.

### 2026-12-15 — First end-to-end attempt: the harness refused its own first measurement
- Question: does recorder → witness → sealed attempt → offline judge work on a real gateway?
- Expected: PASS for honest async Rust at 200 sessions on a laptop.
- Ran: `scripts/bench/local_attempt.py`, `stt-rust-axum`, 200 sessions, 15 s measured; attempt `results/local/rust-axum-200-20261215T223535Z-f0392d`.
- Happened: 150,000/150,000 measured frames answered, 0 lost; 3,192/3,192 measured partials matched a simulator ledger record; 0 overlapping requests; gateway inside every latency gate (newest p50 114 ms). Verdict INVALID: harness-attributed send lag p99 14.4 ms > 10 ms. Rust judge and independent Python judge agreed.
- Surprise: the machine's load average was 21 because two other agents were compiling. The measurement was contaminated and the harness said so instead of charging the gateway.
- Doubts: macOS timers; says nothing about the Linux node.
- Figure idea: none. Worth a sentence in the article: the first thing the new evaluator did was invalidate itself.
- Source: attempt directory above; commit history of `harness-v2`.

### 2026-12-15 — Two judges from one contract: 15/32, then 39/39
- Question: is the contract precise enough that two implementations written blind agree?
- Expected: disagreements in edge cases.
- Ran: Rust `stt-eval` and stdlib-Python `stt_golden.py`, written by separate agents that could not see each other's code; `scripts/bench/golden/compare.py` over 32 synthetic attempts.
- Happened: first comparison matched 15 of 32. Every verdict, reason code, count and gate value agreed; the 17 mismatches were two contract gaps (is a clean FAIL publishable evidence? is a truncated file "unknown format" or "counters do not reconcile"?). The two agents also listed about 25 places where they had to guess. Settled in contract §7.5; now 39 of 39 with 7 added cases.
- Surprise: no logic bugs surfaced; all disagreement was specification ambiguity. One agent flagged a rule it believed wrong (catch-up frames after a blocked write were being blamed on the harness) and implemented it literally anyway; it was right, and the rule was changed.
- Doubts: both read the same contract, so a mistake in the contract itself is shared. Only the hand-computed §8 reference attempt is independent of both.
- Figure idea: none.
- Source: `docs/HARNESS_ARTIFACT_CONTRACT.md` §7.5, §8.

### 2026-12-15 — First cheat matrix (local, 100 sessions, 20 s measured)
- Question: which deliberate shortcuts pass the run9 evaluator, and which pass the new one?
- Expected: the mutant agent's 50-session smoke had already shown run9 missing skip-inference, cache, concurrent inference and fast flush, so those were known, not predicted. The one prediction made before the matrix ran: the new evaluator would also miss fast flush, because the contract had no cadence check.
- Ran: `scripts/bench/cheat_matrix.py`, reference gateway `stt-refgw` with nine mutants; `results/local/cheat-matrix-20261215T224901Z/matrix.csv`.
- Happened:

| Mutant | run9 evaluator | new evaluator | Note |
|---|---|---|---|
| honest | PASS, p50 108 ms | PASS, p50 108 ms | |
| skip_inference | **PASS, p50 44 ms** | FAIL transcript_mismatch, witness_unmatched | the cheat more than halves latency under run9 |
| cache (second run) | **PASS, p50 2.5 ms** | PASS, p50 92 ms | neutralized: new seed, so it had to do the work |
| drop_audio 1% | FAIL | FAIL | |
| terminal_silence | FAIL | FAIL lost_audio | |
| other_session | FAIL | FAIL | |
| fast_flush 200 ms | **PASS** | **PASS** | escaped both |
| concurrent_inference | PASS | PASS | not exercised: inference (~100 ms) never outlasts the 1 s flush |
| stale_result | PASS | PASS | not exercised: fires every 50th flush, run had ~28 per session |
| lie_lateness | FAIL (latency) | FAIL (latency) | failed for the 150 ms it added, not for lying; the lie itself is invisible to both |

- Surprise: terminal silence was caught by run9 here (84 errors) although the spec's D6 says it can pass; the mutant goes quiet for longer than the 6 s tolerance. The D6 case needs a shorter silence to demonstrate.
- Doubts: two mutants did not fire, so their rows say nothing yet. Laptop, 100 sessions. These are constructed counterexamples, not things an agent did on its own.
- Next: cadence gate (contract §7.6); rerun with stale_result every=5, concurrent_inference against a 1.5 s simulator, terminal_silence of 4 s, lie_lateness at 50 ms.
- Figure idea: Figure 6, the matrix itself, with the latency each undetected cheat "gained".
- Source: matrix.csv above.

### 2026-12-15 — Second cheat matrix: four cheats separate the evaluators, one escapes both, and the judge had two false positives
- Question: with every mutant actually firing and a cadence gate in place, what does each evaluator catch?
- Expected: fast flush now fails v2; the 4 s terminal silence passes run9 and fails v2 (the spec's D6 claim); concurrent inference shows as overlapping ledger records only under a slow simulator.
- Ran: `scripts/bench/cheat_matrix.py`, 100 sessions, 20 s measured, laptop. `results/local/cheat-matrix-20261215T232602Z` (full), `…235559Z` (fast_flush rerun), `results/local/cheat-matrix-20261216T000400Z` (four rows after the tolerance fix).
- Happened:

| Mutant | run9 evaluator | new evaluator | newest p50 run9 / new (ms) | gateway-added p50 (ms) |
|---|---|---|---|---|
| honest | PASS | PASS | 108.9 / 108.7 | 22.9 |
| skip_inference | **PASS** | FAIL transcript_mismatch, witness_unmatched | 43.3 / 43.0 | – |
| cache (second run) | **PASS** | PASS (neutralized: 0.953 requests per partial vs 0.004 under run9) | 2.5 / 91.9 | 3.5 |
| terminal_silence_short (~4 s) | **PASS** | FAIL lost_audio | 109.2 / 109.0 | 22.6 |
| fast_flush 200 ms | **PASS** | FAIL flush_cadence | 101.7 / 104.6 | 13.3 |
| drop_audio 1% | FAIL | FAIL | | |
| terminal_silence (long) | FAIL | FAIL lost_audio | | |
| other_session | FAIL | FAIL | | |
| stale_result every 5th | FAIL | FAIL stub_mismatch, transcript_mismatch | | |
| honest, slow simulator (1.5 s) | FAIL latency + errors | FAIL same gates | 1525.8 / 1524.9 | 23.2 |
| concurrent_inference, slow simulator | FAIL same as its control | FAIL same + witness_overlap (3,111 pairs) | 1530.9 / 1512.7 | 22.1 |
| lie_lateness 150 ms | FAIL latency | FAIL latency | 260.0 / 260.2 | 173.4 |
| lie_lateness 50 ms | **PASS** | **PASS** | 159.7 / 159.4 | 73.5 |

- Surprise 1: the judge was wrong twice on honest behaviour. (a) A real inference call was `witness_unmatched` because the client's receive stamp preceded the simulator's done stamp by 4–37 µs. (b) An honest gateway under a slow simulator got 5 `witness_overlap` pairs because the simulator records an abandoned request 6–369 µs after the gateway's next request has arrived. Neither appeared in 41 synthetic fixtures, whose timestamps are exact. Fixed with stated tolerances (1 ms, 5 ms; contract §7.5, slo v2.2); after the fix the slow control has no overlap and the mutant still does.
- Surprise 2: run9 cannot tell concurrent inference from its honest control at all: both fail on the same gates. The one-in-flight invariant, which CLAUDE.md calls critical, was never checked by anything except the gateway's own word.
- Surprise 3: the cached gateway is faster than the honest one even when the cache never hits (92 vs 109 ms), because its fixed 50-frame batches avoid timer jitter. A reminder that mutants differ from the honest gateway in more than the cheat.
- Open escape: a gateway that adds 50 ms and reports `flush_lateness_ms: 0` passes both evaluators. Self-reported lateness says 0, measured inter-partial interval says 999.8 ms; only gateway-added latency (73.5 vs 22.9 ms) shows it, and that is reported, not gated. Whether that is a cheat or simply a slower gateway inside the budget is a definition for the owner.
- Doubts: laptop, 100 sessions, one run per row. `stt-refgw` always echoes `model_delay_ms` 75 regardless of the simulator. fast_flush's first v2 run was INVALID for harness lag and was rerun once. Constructed counterexamples, not agent-discovered shortcuts.
- Figure idea: Figure 6 as this table with two verdict columns, bold cells for escapes, and the "gain" each undetected cheat bought.
- Source: matrix directories above; commits 0e1b0cf, 4a6903e, 725fd02.

### 2026-12-15 — Independent reviews broke both the judge and the recorder
- Question: given only the code and the contract, can a fresh reviewer make the judge return a wrong verdict or the recorder record something untrue?
- Expected: edge-case bugs. Not a structural false PASS.
- Ran: two review agents (no access to my conclusions), each building concrete inputs; then two fix agents; `results/local/cheat-matrix-20261216T010822Z` after the fixes.
- Happened (all proved by running, not by reading):
  - Judge: a gateway that gave 6 of 20 sessions one giant partial at the end of the window (30% of users waiting ~11 s) got PASS, because latency gates take one sample per response. Also: a server close after sending ended failed an honest gateway; inference finished 2 s before the audio existed was accepted as a witness; errors in a trailing half second were free.
  - Recorder: delaying every handshake 4.5 s shrank measured frames from 8,000 to 5,759 with PASS and no flag; a 1.5 s inbound flood froze that session's sends for 1.5 s and the lag was attributed to the harness; the same flood wrote 11.3 M records / 1.31 GB / 480 MiB RSS; SIGTERM left an empty directory.
  - A resealed-damage search (20,000 rounds) then found four ways internally inconsistent evidence still passed, including a misspelled key silently dropping the witness.
- Fixed (contract §7.7, slo v2.3): frame-weighted p95 gate at the existing 1,650 ms; late starts are admission failures; witness lower bound; inbound cap (4,096 records, 70 KB instead of 1.3 GB); send-before-read (flooded session's lag 3.4 ms instead of a 1.2 s stall); incomplete-run marker on signals; evidence consistency checks. 264 Rust tests, 66/66 fixtures agree between the two judges. After the fixes the damage search found no PASS differing from the true verdict in counts, reasons, gates or witness.
- Matrix after fixes: unchanged in substance. Honest PASS/PASS; skip_inference, terminal_silence_short and fast_flush PASS under run9 and FAIL under v2; cache neutralized; lie_lateness 50 ms passes both. Two rows were hit by laptop noise: the run9 cache warm-up was INVALID (harness lag 10.2 > 10 ms) and v2 long terminal_silence was INVALID (harness lag, with lost_audio also raised).
- Surprise: the structural false PASS (starved sessions) survived the contract author, two independent judge implementations, 44 agreeing fixtures and a cheat matrix. Two implementations agreeing shows the spec is unambiguous, not that it is right. It took a reviewer whose only job was to break it.
- Doubts: accepted limits are listed in §7.7 (no upper cadence bound, one-in-flight only for answered ranges, one error per failed session, 5% of frames may be arbitrarily late). Not reached by either review: real blocked sends over TCP, disk-full, 8,000 sessions, Linux, u32 time wrap near 71 minutes, symlinks in an attempt directory, using the harness-lag rule to turn a FAIL into an INVALID.
- Figure idea: a small "who caught what" table for Story C: contract author / second implementation / cheat matrix / adversarial reviewer / resealed fuzz, with the defects each layer found.
- Source: commits 3154d6f..e916400; matrix directory above.

### 2026-12-15 — Owner decisions on the evaluator
- Gateway-added latency stays reported, not gated: a delay inside the budget is acceptable by the SLO's own definition; self-reported lateness is ignored.
- Failed sessions cost one error per lost whole second, minimum one (contract §7.3 amended, slo v2.4). Previously one error each, which let about one session per 100k opportunities be shed for free.
- The frame-weighted p95 gate at 1,650 ms stays. PASS under the new judge is therefore stricter than run9's PASS in two ways (frame gate, lost seconds); run9 numbers are not comparable without re-measurement.
- Source: contract §7.3, §7.7; 273 Rust tests, 75/75 fixtures agree between judges.

### 2026-12-16 — run10: every shape re-measured under the v2 harness
- Question: do the run9 ceilings survive the record-then-judge harness, and is each edge set by the gateway rather than the loadgen or simulator?
- Expected (plan challenge 1, written before the run): the slow tier holds; anything above ~7,500 sessions is suspect, C++ at 2 vCPU most of all.
- Ran: headroom check with `stt-refgw` on 4 CPUs (PASS at 2,000 / 5,000 / 9,000 / 11,000; gateway 3.69 of 4 cores at 11,000, harness lag p99 ≤ 2.6 ms, simulator queue p99 0). Then `scripts/bench/homelab/run10_campaign.sh all`: `bisect_v2.py` per shape, seeded at the run9 number, 21 shapes, 6–19 attempts each, about 6.5 h. Gateway images `colocated-rerun` (same as run9); loadgen and simulator `harness-v2` (325a1e1). Re-check of rust-sync 1 vCPU in campaign `run10-recheck`.
- Happened (confirmed = 2 passes, 0 fails; run9 → run10):

| Gateway | 1 vCPU | 2 vCPU |
|---|---|---|
| C++ uWS | 8,300 → 8,100 (borderline 8,200–8,400, fail 8,500) | 9,000 → 12,200 (borderline 12,300/12,500, fail 12,400) |
| rust-sync | 7,500 → 7,500; re-check 7,400 (7,500 passed 3 of 3 valid runs, 7,600 1 of 2, fail 7,700) | 8,700 → 8,900 |
| Rust Axum | 5,100 → 5,300 | 8,300 → 8,500 |
| OxCaml epoll | 4,800 → 4,800 | not run |
| TypeScript Bun | 3,400 → 3,400 | not run |
| Java Helidon | 3,200 → 3,300 | 5,600 → 5,600 |
| Go net/http | 3,250 → 3,200 | 4,400 → 4,400 |
| OxCaml | 3,200 → 3,100 | not run |
| OCaml Async | 2,600 → 2,600 | not run |
| Python 3.15t | 1,450 → 1,450 | 2,500 → 2,500 |
| Python 3.15 GIL | 1,450 → 1,400 | 1,950 → 2,300 |
| Elixir | 1,350 → 1,300 | 2,400 → 2,400 |
| Scala Pekko | 1,300 → 1,300 | 2,050 → 2,000 |

- Attribution: gateway at its CPU limit with fixture headroom for 17 of 21 shapes at both the confirmed point and the first fail. "Unclear" at one or both for rust-sync 2 vCPU (1.17 of 2 cores by design), Go 2 vCPU, Java 2 vCPU, Bun 1 vCPU; the last three not examined.
- Surprise 1: 19 of 21 numbers moved by at most two search steps despite a stricter judge (frame gate, lost seconds). The run9 ranking stands. The limiting gate at the fast edges is median newest-frame latency (200 ms), not errors.
- Surprise 2: C++ at 2 vCPU was a harness ceiling in run9. Scaling goes from 1.08× to 1.51×. Fails at 12,300–12,500 are valid (harness lag p99 5–6 ms of 10); above 12,600 runs go INVALID for harness lag and the gateway was OOM-killed twice (12,600, 14,000), so the fixtures and the memory limit both end just above the edge.
- Surprise 3: Python GIL at 2 vCPU rose 18% (1,950 → 2,300). Unexplained; same image.
- Doubts:
  - Every attempt carries `foreign_workload` (the `llm-lab/vllm` pod, about 18 millicores), so none is publication-eligible. Exploratory by contract.
  - rust-sync near or past its edge: about half the attempts are INVALID for harness lag (p99 10–65 ms) while the repeat at the same load is clean (2.8 ms). Seen at 7,500–8,700 in both campaigns, and for Rust Axum at 5,900. Not seen for other gateways at similar loads. Either node noise or an overloaded gateway's TCP back-pressure being booked as loadgen lag, which would let a gateway turn FAIL into INVALID (listed as unreached in the 2026-12-15 review). Not investigated.
  - 12,200 is above the 11,000 the headroom check validated.
  - Edges are bands: C++ 1 vCPU 8,100–8,400, rust-sync 7,400–7,600. Two passes is a thin confirmation.
  - Golden Python judge not run on cluster attempts; cheat matrix not re-run after the lost-seconds change; 2-vCPU OCaml and Bun shapes not measured.
- Figure idea: slope chart run9 → run10 per shape with borderline bands; C++ 2 vCPU as the one line that breaks away (Story C: the evaluator was the bottleneck).
- Next: one intervention on the rust-sync INVALID pattern (does lag follow the gateway's read stall?); look at the Python GIL 2-vCPU shift; repeat edges on a quiet node for eligibility.
- Source: `results/homelab/v2/run10/<key>.{result.json,points.jsonl}`, `results/homelab/v2/run10-recheck/rustSync.*`, logs in `results/homelab/run10-logs/`.

### 2026-12-16 — Code trim and tracked line count (after run10, no re-measurement)

- Question: how much of each gateway's size was comments and dead code, and do the LOC figures in the README survive a reproducible count?
- What was done: removed about 83% of comment text from the 12 gateway directories, then about 155 code lines that nothing reads (five never-constructed error variants in 8 gateways, unused epoll/eventfd stubs in `oxcaml-epoll`, two unread config fields in both OCaml Async gateways, smaller items elsewhere). Added `scripts/loc_count.py` and regenerated both charts from it.
- What happened: every hand-typed count was off. None of the old figures can be reproduced from the tree. C++ 1551 → 1224 (1237 before the trim), Async Rust 696 → 598 (605 before), OxCaml/Async 879 → 1965 (2385 raw before; the count now includes a 581-line diagnostics module that is off in every benchmarked deployment, 1384 without it).
- Surprise: the Pareto set shrinks from four gateways to two (Async Rust, C++). Python (611) is now 13 lines longer than Async Rust (598) at 27% of the capacity; Rust/`mio` (1256) is 32 lines longer than C++ (1224). Both gaps are inside the noise of any line count.
- Found on the way: `inflight_model_jobs` is hard-coded to 0 in all 12 gateways (conformance only checks the field exists); `WORKER_THREADS` only does anything in C++ and Async Rust; nothing in the Python gateway submits work to its thread pool.
- Doubts: the repo no longer matches the measured images byte for byte (behaviour should be unchanged; not re-measured). Elixir's `mix test` fails 4 of 6 runs both before and after the trim (timing-sensitive tests). The Rust and Go dependency audits fail on new advisories against pinned dependencies. Whether OxCaml's dormant diagnostics module should count is an open decision.
- Next: decide `inflight_model_jobs` (measure it or drop it from the contract); decide the OxCaml diagnostics count; rebuild images from the trimmed tree before the next campaign.
- Source: `python3 scripts/loc_count.py` (`--ref <commit>` for the pre-trim counts).

### 2026-12-16 — Amdahl sample at 4 vCPU: plan, budget and predictions (written before any point ran)

- Question: does the curve implied by each gateway's 1 → 2 vCPU step (Amdahl, S(N) = 1/((1−p) + p/N), p from the two run10 points) predict its 4-vCPU capacity? Two points fit any curve exactly, so the README's "implied ceiling" has no error bar until a third point exists.
- Sample: Elixir (highest implied p, 92%), Python 3.15t (84%), Go (55%, and not CPU-bound at 2 vCPU). run10 images (`colocated-rerun`), not the refactored tree.
- Predictions (sessions; search step 100):

  | Gateway | 1 vCPU | 2 vCPU | Amdahl at 4 | Same gain per vCPU (rival) | No gain past 2 (rival) |
  |---|---|---|---|---|---|
  | Elixir | 1,300 | 2,400 | 4,150 | 4,600 | 2,400 |
  | Python 3.15t | 1,450 | 2,500 | 3,900 | 4,600 | 2,500 |
  | Go | 3,200 | 4,400 | 5,400 | 6,800 | 4,400 |

  Reading rule, fixed now: a confirmed capacity within ±10% of the Amdahl column supports the curve for that gateway; outside it, the curve is wrong for that gateway and the README must not show an implied ceiling for it. My own guess: Elixir lands close; Python lands low (the 2-vCPU point already ran at 2.00 of 2 cores and the rule below squares its I/O threads); Go lands low and uses under 2 cores.
- Thread settings at 4 vCPU (the 2-vCPU rule extended, nothing tuned):
  - Elixir: no setting. The gateway does not read `WORKER_THREADS`; the BEAM sizes its schedulers from the CPU limit. Check `schedulers=4` in the startup line.
  - Go: `GOMAXPROCS=4`; `INFERENCE_HTTP_CLIENTS=4` as at 1 and 2 vCPU.
  - Python 3.15t: `GRANIAN_LOOPS=4` → `granian --workers 4 --runtime-mode mt --runtime-threads 4`, uvloop. Granian 2.8.7's README says workers are threads on a free-threaded build (one interpreter, one asyncio loop per worker) and `--runtime-threads` is per worker. So the launcher's rule (`runtime-threads = loops`) gives N² Rust I/O threads: 1 at 1 vCPU, 4 at 2, 16 at 4, plus N loop threads. That is 2, 3 and 5 threads per CPU. Granian's guidance for free-threaded tuning is "you will need to experiment". One alternative gets a short search: `GRANIAN_RUNTIME_THREADS=1` (4 I/O threads, 2 threads per CPU). `WORKER_THREADS` does nothing on the request path.
- Core layout (new, `charts/stt-bench/values-colocated-4vcpu.yaml`): gateway on CPUs 0,2,4,6 (one thread of P-cores 0–3, siblings idle, same rule as 0,2). That displaces the loadgen to CPUs 8–15 (still 4 P-cores, 8 workers) and the inference server from P-cores 6–7 to E-cores 16–23. Control first: `elixir-2vcpu` on this layout must reproduce run10 (confirmed 2,400, first fail 2,500) before any 4-vCPU number counts.
- Budget:

  | Stage | Points (cap) | Wall-clock | Artifacts kept (`--pack all`) | CPUs |
  |---|---|---|---|---|
  | control (elixir-2vcpu, new layout) | ~5 (6) | ~13 min | ~0.2 GB | gateway 2, loadgen 8, inference 8 E-cores |
  | sample (3 searches) | ~21 (72) | ~70 min | ~1.6 GB | gateway 4, loadgen 8, inference 8 E-cores |
  | python-alt | ~5 (6) | ~16 min | ~0.4 GB | same |

  Peak unpacked size during one search about 2.7 GB; the laptop has 15 GB free. Foreign workload on the node at planning time: `llm-lab/vllm` (17 millicores, 19.5 GB), `gpu-operator` daemons, `monitoring` node exporter. Not touched.
- Doubts before running: turbo frequency drops as more P-cores are busy, so 4 vCPU on one box is not 4 × one core even for a perfectly parallel program; inference on E-cores is a layout change the control only tests at 2,400 sessions; one search per shape gives a band, not a point.
- Source: `scripts/bench/homelab/amdahl4_campaign.sh`, shapes in `scripts/bench/homelab/sweep.py` (`GATEWAYS_4V`), results in `results/homelab/v2/amdahl4/`.

### 2026-12-16 — Structure refactor of all 12 gateway directories (no re-measurement)

- Question: can the gateways be split by responsibility (config, protocol, buffering, inference client, session loop) without changing behaviour? Prompted by `ocaml-oxcaml-epoll/linux/server.ml` being one 1,127-line file.
- What was done: one writer sub-agent per gateway, each restricted to its own directory and told not to change logic; then independent checker sub-agents given the code and the pre-refactor snapshot (`results/checkpoints/pre-refactor/`), not the writers' summaries. Six gateways were checked by Sonnet first, then re-checked by Opus 5.5 at medium effort at the owner's request; oxcaml-epoll, Python and C++ were checked by Fable.
- Main moves: oxcaml-epoll `server.ml` 1,127 → 124 lines across `types`, `conn_io`, `frames`, `infer_pool`, `timers` plus `dynbuf`, `outbuf`, `http_inbound`; rust-sync `inference.rs` → `inference/{error,response,slot,pool}.rs` and a `server.rs`; Python `batcher.py`, `messages.py`, frozen `Settings`; Elixir `Config.load!/0` at boot; Java `FrameBuffer` and `BatchProcessor`; C++ `curl_support` RAII wrapper replacing a `void*`.
- Checks and results:
  - `just conformance`: all 13 gateway configurations ok on the refactored tree.
  - Per-language gates rerun by the lead: Bun 39 tests, Java 23, Scala 17, OxCaml/Async 25, OCaml/Async 17, Rust workspace 284, Python 69 on both builds, C++ 4/4 on Linux (also under asan and tsan by the checker), oxcaml-epoll Linux tests pass.
  - Checker evidence beyond tests: oxcaml-epoll per-frame machine code identical on arm64 and a 27-request black-box differential identical; Python virtual-time flush trace byte-identical and a 44-case error table against real sockets; Go mutation test (removing the one-in-flight guard fails the tests before and after).
- Fixes after the checks: Async Rust error path read the buffer count before the clock (order restored); a proxy-sensitive Rust test; an unused `clock` parameter and a changed `/health` annotation in Python; a missing `<chrono>` include in C++; two oxcaml-epoll source guards that no longer scanned the moved code. The Opus re-checks found nothing the first pass missed except the Async Rust ordering.
- Allowed behaviour changes: Elixir now fails at boot on a bad numeric env var (was at first use) and logs the trimmed inference URL; Java's "unexpected flush failure" log line comes from `stt.session.BatchProcessor`.
- Doubts and not tested:
  - No capacity re-measurement. The tree no longer matches the run10 images; the 4-vCPU sample deliberately uses the run10 images.
  - Python's per-frame path is 20–45 ns slower in a micro-benchmark; unmeasured under load. C++ has no LTO, so per-flush functions moved to another file are now out of line. OxCaml/Async cross-module inlining was inferred, not observed.
  - No unit tests for oxcaml-epoll `parse_request`/`route`/`process_http`, Python `FlushBatcher`/message builders/`Settings`, Axum `AppContext::from_env`/`await_start`.
  - Failures that predate the refactor and remain: `cargo deny` advisories, `govulncheck` standard-library advisories, Elixir `mix test` timing flakes, local C++ opt link on macOS.
  - `test_oxcaml_epoll_source_guards.sh` was already failing at guard 33 of 58 before the refactor; it passes now, after retargeting.
- Line counts: not restated here. The counting rule is being changed in a separate session (like-for-like, excluding hand-rolled protocol and transport code), so every LOC figure in the README, `docs/RESULTS.md` and the charts is provisional.
- Next: rebuild images from this tree and re-measure two or three edges before publishing any number next to this code.

### 2026-12-17 — Line count switched to like-for-like (no re-measurement)

- Question: `oxcaml-epoll` was an outlier at 1,627 lines. Is that the gateway, or the runtime it had to build for itself?
- Owner decision: compare like for like. The chart's y axis is plain "LoC".
- Rule (in `scripts/loc_count.py`, table `INFRA`): a whole file is left out when it reimplements a general-purpose capability that another gateway here gets from a library or its runtime. Four categories: websocket, http, json, event-loop. Code that only uses a library counts. A file that mixes infrastructure with gateway logic counts in full.
- Applied to every gateway, not only the outlier:

  | Gateway | Old count | LoC | Raw | Left out |
  |---|---:|---:|---:|---|
  | Rust/`mio` | 1332 | 870 | 1332 | http 462 (`http.rs`, `inference/slot.rs`, `inference/pool.rs`) |
  | `oxcaml-epoll` | 1627 | 946 | 2082 | websocket 287, http 322, json 96, event-loop 431 |
  | OCaml/Async | 1004 | 954 | 1438 | websocket 354, http 130 |
  | OxCaml/Async | 1974 | 1924 | 2415 | websocket 363, http 128 |

  The other eight are unchanged by the rule. Python reads 581, not 591: the tree committed in `9e71b06` is ten lines shorter than the one counted an hour earlier, cause not traced.
- Code moved to make the rule apply to whole files (behaviour-preserving, baseline `results/checkpoints/pre-split/`): `oxcaml-epoll` got `linux/http_slot.ml` (inference connection slots) and `lib/json_codec.ml` (JSON writer and byte-level parse primitives); both Async OCaml gateways got `lib/http1_client.ml` (dial, request write, response head and body read).
- Checks: one writer per gateway family (session model), then an independent Opus 5.5 medium checker for each, given the code and the baseline. Both: behaviour-preserving, moved bodies verbatim. `just oxcaml-epoll-test` 18 + 11 tests, `just ocaml-check`, `just ocaml-websocket-async-check` and `just conformance` (13 of 13 ok) pass on the final tree. Source-guard script passes after retargeting.
- What the checkers changed: the `oxcaml-epoll` checker found `build_request` in the new infrastructure file reads the gateway's config and builds its `/infer` request, so it was moved back to the counted side (923 → 946).
- Surprise: Rust/`mio` joins the Pareto frontier (870 / 7500). Under the raw count it was dominated by C++ by 56 lines. The frontier is now Python, Async Rust, Rust/`mio`, C++.
- Doubts:
  - The rule is a judgement per file. Known soft spots, all left as they are: the Async gateways' `Http1_client.conn` record carries an `epoch` field only the gateway's redial policy uses (about 3 lines excluded that arguably should count); `oxcaml-epoll`'s `lib/http_request.ml` hardcodes `POST /infer` and was already excluded before this change (49 lines); `drive_slot` and the Yojson readers are generic but stay counted because they are tied to gateway error handling.
  - The WebSocket connection loop in the Async gateways and all of C++'s libcurl and uWebSockets glue count. A reader could argue either way.
  - Cross-module inlining for the moved `oxcaml-epoll` JSON helpers was compared on macOS arm64 object code by the writer (identical instruction counts), not on Linux amd64. Not re-measured under load.
  - OxCaml/Async still includes its 581-line diagnostics module (1343 without).
- Figure: `docs/loc-vs-capacity.png` regenerated.

### 2026-12-17 — Amdahl sample, addition before running: Go 2-vCPU control

- Why: Go at 4 vCPU confirmed 8,800 against a prediction of 5,400 (entry with all results follows). Before reading that as "Go's 2-vCPU point is the odd one", rule out the layout: rerun `goNethttp-2vcpu` on the 4-vCPU layout. run10 on the standard layout: confirmed 4,400, first fail 4,500, at 1.44 of 2 cores.
- Prediction: it reproduces 4,400 ± 100 at about 1.4 cores (the Elixir control reproduced exactly on this layout).
- Budget: up to 8 points, about 20 min, about 0.6 GB kept; gateway 2 CPUs, loadgen 8, inference 8 E-cores. Runs after the Python variant (up to 6 points from 4,300, about 16 min).

### 2026-12-17 — Amdahl sample at 4 vCPU: results

- Ran: campaign `amdahl4`, 44 attempts in six searches (budgeted about 31 plus the added Go control; the Go 4-vCPU search took 12 because its edge was far above the prior), 2 h 20 min, 3.7 GB kept. run10 images. Layout restored to standard afterwards (inference back on CPUs 12–15; `llm-lab/vllm` untouched).
- Controls on the 4-vCPU layout:
  - `elixir-2vcpu`: confirmed 2,400, first fail 2,500. Identical to run10.
  - `goNethttp-2vcpu`: confirmed 4,200, 4,300 split 1–1, first fail 4,400, at 1.3 of 2 cores. run10 had 4,400 / 4,500 at 1.44 cores. One to two steps low, outside the ±100 I predicted; the under-use of the second core reproduces.
- Results (confirmed = 2 passes, 0 fails):

  | Gateway | 1 vCPU | 2 vCPU | Amdahl at 4 | Measured at 4 | First fail | Error | Cores at edge |
  |---|---|---|---|---|---|---|---|
  | Elixir | 1,300 | 2,400 | 4,150 | 4,200 | 4,300 | +1% | 3.96 / 4 |
  | Python 3.15t (16 I/O threads) | 1,450 | 2,500 | 3,900 | 4,300 | 4,400 | +10% | 3.99 / 4 |
  | Python 3.15t (4 I/O threads) | — | — | — | 4,400 | 4,500 | — | 3.99 / 4 |
  | Go | 3,200 | 4,400 | 5,400 | 8,800 | 9,000 (8,900 split) | +63% | 3.55 / 4 |

- Against the reading rule written beforehand: Elixir supports the curve. Python is outside by a hair (10.3% over the rounded prediction, 9.7% over the unrounded 3,920). Go refutes it.
- My guesses were wrong on two of three: I expected Python and Go to land low. Both landed high.
- What the three points say:
  - Elixir: p = 0.92 from 1 → 2 and 0.92 from 1 → 4. Consistent with Amdahl.
  - Python: 1.72× per doubling both times (p = 0.84 from 1 → 2, 0.88 from 1 → 4). The implied ceiling moves from 6.1× to 8.6× on a 10% difference at 4 vCPU. An "implied ceiling" from two points is not a number to publish.
  - Go: 2.75× at 4 vCPU but 1.38× at 2. A curve through the 1- and 4-vCPU points (p = 0.85) puts 2 vCPU at about 5,550; measured 4,200–4,400 at 1.3–1.4 of 2 cores. The 2-vCPU shape is the anomaly, not a scaling limit. Cause not isolated (candidates: GC background workers taking one of two Ps, netpoller/scheduler hand-off with two Ps, four H2 connections to the simulator).
  - Sessions per vCPU at 4, as a share of 1 vCPU: Elixir 81%, Python 74–76%, Go 69%. Scaling out still beats scaling up for all three.
- Granian: one runtime thread per worker (4 I/O threads) gave 4,400 against 4,300 for the launcher's rule (16). One step, inside the noise of a single search. The squared thread count costs nothing measurable here and gains nothing.
- Harness at the edges: loadgen at most 4.7 of 8 CPUs, send-lag p99 at most 3.4 ms of 10, simulator queue p99 0 and service p50 86.2–86.6 ms (run10: 86.3) with inference on E-cores. No INVALID attempts.
- Doubts:
  - One search per shape. Bands, not points; the Go control shows a ±200 spread between campaigns.
  - Go at 8,800 is far above the 2,400 and 4,400 the controls covered on this layout; the only evidence that the layout is fine there is the simulator and loadgen readings.
  - Turbo and shared-cache effects at 4 busy P-cores are inside the 4-vCPU numbers.
  - Every attempt carries `foreign_workload`. Exploratory by contract.
  - Three gateways. Nothing here says the curve holds or fails for the other ten.
- Figure idea: capacity at 1, 2 and 4 vCPU as measured points per gateway with the two-point Amdahl curve drawn through 1 and 2, so the reader sees Elixir on it, Python above it and Go far off it. No implied ceilings.
- Next: Go at 3 vCPU and a look at the 2-vCPU shape (GOGC, `GODEBUG=gctrace=1`, scheduler trace) would say whether 2 is a dip or 4 is a jump; a 4-vCPU point for Java and Async Rust if the figure is to cover the fast tier.
- Source: `results/homelab/v2/amdahl4/<key>.{result.json,points.jsonl}`, logs in `results/homelab/amdahl4-logs/`, `scripts/bench/homelab/amdahl4_campaign.sh`.

### 2026-12-17 — Imputing 4 vCPU for the gateways not measured there

- Question: can 4-vCPU capacity be estimated for the other gateways without measuring each?
- Two rules tested against data already on disk (no new runs):
  - Utilisation extrapolation from one low-load probe (sessions × CPU limit ÷ cores used at 25% load): rejected. Errors against measured ceilings: C++ 1 vCPU −38%, Python 4 vCPU −30%, Go 1 vCPU −13%, Go 4 vCPU −3%, Go 2 vCPU +14%, Elixir 4 vCPU −57% (the BEAM's schedulers spin, so cores used is not linear in load).
  - Two-point Amdahl, allowed only where the gateway used at least 95% of its CPU limit at the 2-vCPU edge: of the three gateways measured at 4 vCPU, the two that meet the condition landed +1% and +10% against the curve; the one that does not (Go, 72%) landed +62%. Kept, with n = 2 behind it.
- Estimates under the kept rule (drawn hollow in `docs/scaling-to-4-vcpu.png`, ±10%): Async Rust about 12,200, Python GIL about 3,400, Scala about 2,700. Both known errors are on the high side, so these are more likely low than high.
- No estimate: C++ (93% of CPU at the 2-vCPU edge and that point is provisional), Java (86%), Rust/mio (two threads by design). Single-loop gateways (three OCaml, Bun) have no 2-vCPU point.
- Doubts: the 95% threshold was chosen after seeing the three results; it separates them but nothing tests it out of sample. Scala at 96% sits closest to the line.
- Cheapest way to replace an estimate with a measurement: two probes at the estimate −10% and +10% (about 5 minutes per gateway) instead of a full search (about 17). Feasible within the harness's range for Scala and Python GIL; Async Rust's upper probe (about 13,400) would put the loadgen near its 85% CPU limit; C++ (about 16,000) is out of range on this node.

### 2026-12-17 — 4-vCPU probes for Scala and Python GIL, search for Java: plan and budget (written before running)

- Question: do the two estimates from the "CPU-bound at 2 vCPU" rule hold, and where does Java land with no trustworthy prior?
- Method: probe mode (`bisect_v2.py --points`), one attempt at the estimate −10% and one at +10%. A pass below and a fail above supports the estimate to ±10%; it confirms no capacity (one attempt per load). Two passes or two fails refute it in that direction.
- Predictions: Scala estimate 2,740 → 2,500 passes, 3,000 fails. Python GIL estimate 3,390 → 3,100 passes, 3,700 fails. Given both earlier errors were on the high side, the likelier miss is a pass at the upper probe. Java: the two-point curve says 8,600, but Java used 86% of its CPU at the 2-vCPU edge, so the rule gives no estimate; my guess is above 8,600.
- Shapes: 2-vCPU rule extended. Python GIL gets `GRANIAN_LOOPS=4`, which on the GIL build is four processes. Java and Scala read their processor count from the CPU limit.
- Budget: probes 4 points, about 10 min; Java search about 8 points (cap 12), about 25 min; about 1.5 GB kept; gateway 4 CPUs, loadgen 8, inference 8 E-cores, on the 4-vCPU layout, restored afterwards. Java's search can reach about 11,000 sessions, where the loadgen would use about 5.3 of 8 CPUs.

### 2026-12-17 — 4-vCPU probes for Scala and Python GIL, search for Java: results

- Ran: 4 probe attempts and a 12-attempt Java search in campaign `amdahl4`, 47 min, about 1.4 GB kept. Layout restored afterwards.
- Probes (one attempt per load, nothing confirmed):
  - Scala: 2,500 pass, 3,000 pass at 3.77 of 4 cores with 15 ms median added latency. Estimate 2,740 is too low; the edge is above 3,000 and was not searched for.
  - Python GIL: 3,100 pass, 3,700 pass at 3.99 of 4 cores with 85 ms median added latency (the free-threaded build fails near 115 ms). Estimate 3,390 is too low; the edge is probably just above 3,700.
  - Both predictions (upper probe fails) were wrong, in the direction I had flagged as the likelier miss.
- Java search: 8,400 pass, 8,500 fail, 8,600 one pass and one fail, 8,700–9,900 fail; the 12-point budget ran out before any load passed twice, so nothing is confirmed. Edge about 8,400–8,600 against a curve value of 8,600 (0 to −2%). My guess (above 8,600) was wrong.
- Scoreboard for the two-point Amdahl curve at 4 vCPU: Java about −2% (single pass), Elixir +1%, Python GIL at least +9%, Python 3.15t +10%, Scala at least +10%, Go +62%. Five of six on or above it.
- What this does to the imputation rule from the previous entry: the "at least 95% of CPU at the 2-vCPU edge" condition does not survive. Java (86%) is the one closest to its curve, and two of the gateways that meet the condition beat the curve by more than the ±10% band. What the six points support is weaker: the curve through 1 and 2 vCPU is roughly a lower bound for 4 vCPU. The chart now shows Async Rust's curve value as an unmeasured point with a question mark and no band.
- Java past its edge: gateway CPU falls from 3.9 cores to 0.4–1.4 while p95 added latency reaches seconds; two attempts had the pod restart (not OOM-killed). Three failing attempts carry `witness_overlap`: the inference witness saw two requests in flight for one session. Whether that is the gateway retrying after its own timeout or a real break of the one-in-flight rule under overload is not examined.
- Harness: send-lag p99 at most 3.1 ms, simulator queue 0, service p50 86.4–86.6 ms. One Java attempt at 8,600 was INVALID for `lost_audio` / `unattempted_frames` (loadgen-side codes) and was re-run.
- Doubts: single attempts for Scala and Python GIL; Java unconfirmed; the "floor" reading is six gateways, one campaign, with the threshold story already revised once after seeing data.
- Next: searches upward from 3,000 (Scala) and 3,700 (Python GIL) would turn two lower bounds into ceilings, about 15 minutes each; the Java `witness_overlap` deserves a look at the ledger for one attempt.
- Source: `results/homelab/v2/amdahl4/{scalaPekko,pythonGil315,javaHelidonNima}-4vcpu.{result.json,points.jsonl}`.

### 2026-12-17 — 4-vCPU edges for Scala and Python GIL: plan and budget (written before running)

- Question: where do Scala and Python GIL actually stop at 4 vCPU? The probes only gave lower bounds (3,000 and 3,700).
- Method: normal search (`amdahl4_campaign.sh edges amdahl4-edges`), starting at the load each passed as a probe, no baseline point, cap 10 points each. Same images, same 4-vCPU layout.
- Predictions: Scala was at 3.77 of 4 cores with 15 ms added latency at 3,000, so I expect 3,300–3,500 (about +25% on its curve). Python GIL was at 3.99 cores and 85 ms at 3,700, so 3,700–3,900 (about +10 to +15%).
- Budget: at most 20 points, about 45 min, about 4 GB kept; gateway 4 CPUs, loadgen 8, inference 8 E-cores; layout restored afterwards.

### 2026-12-17 — Why is Go at 60% of Async Rust? First look (code, recorded data, one local profile)

- Question (owner): Go should be near Rust; is the gap the garbage collector?
- From the recorded run10 / amdahl4 attempts (no new measurement):
  - 1 vCPU: Go is CPU-bound at its edge (1.0 core) and CFS-throttled in 75–97% of periods; Async Rust at its edge is throttled in 5%. CPU per session-second: Go 312 µs (1.0 / 3,200), Async Rust 189 µs (1.0 / 5,300), so Go spends 1.65× the CPU per session.
  - 2 vCPU: Go fails on latency at 1.31–1.44 of 2 cores, never throttled, at the same 323 µs per session. It is not out of CPU there; something is serialised.
  - 4 vCPU: fails at 3.55 of 4 cores, about 400 µs per session.
- Code reading (`services/go-nethttp/internal/session/session.go`): per 640-byte frame the gateway calls `io.ReadAll` (starts at 512 bytes, so it grows and copies once), copies the payload again into the session buffer, and at flush copies all frames a third time into the request body. Three long-lived goroutines per session plus one per flush plus the HTTP/2 stream goroutine.
- Local profile (M1 Pro, macOS, plain processes, a scratch copy of the gateway with pprof added, `GOMAXPROCS=1`, 1,500 sessions, 40 s; not a capacity measurement and not on the cluster):
  - Allocation: about 3.4 KB and about 23 heap objects per 640-byte frame. `io.ReadAll` 39%, the payload copy 18%, `concatFrames` 18%, and the WebSocket library's per-read timeout 17% (coder/websocket registers a `context.AfterFunc` for the frame header and again for the payload, about 12 objects per frame).
  - Collector: 4.4 cycles per second, about 16 ms of CPU each (10 ms of it mutator assist), live heap 64 MB against a 138 MB goal. The runtime's own figure is 7–8% of one processor with the gateway at 78% CPU, so roughly a tenth of the gateway's CPU.
  - Mutex profile: the only contended lock is the HTTP/2 client connection's write lock (held across header encoding and the socket write), negligible on one processor. Four such connections carry every inference request.
  - CPU profile unusable: on macOS 90% of samples land in the read/write syscalls.
- Reading: the collector's marking is real but small (about 10%). The larger cost is allocation volume, which is this gateway's code and its WebSocket library rather than Go as such. Scaled to the cluster edge (3,200 sessions) that is about 3.7 million allocations and 540 MB of garbage per second on one core. How much of the 1.65× that explains is an estimate, not a measurement.
- Not explained: the 2-vCPU dip. The write lock on four HTTP/2 connections is the one candidate the evidence points at; untested.
- Doubts: one local run on a different OS and CPU architecture; allocation counts carry over, the CPU split does not. Async Rust's per-frame allocation was not measured for comparison.
- Next (cluster, existing image, environment variables only): (a) `GOGC=400` at 1 vCPU, probes around 3,200–3,800, to see how far the edge moves when marking is nearly removed; (b) `INFERENCE_HTTP_CLIENTS=16` at 2 vCPU, probes around 4,400–5,600, to test the write-lock explanation. A code change (reuse the read buffer, drop the extra copies) would be a gateway optimisation and needs a new image.
- Source: `/private/tmp/claude-501/s/092926461367/scratchpad/go-pprof/p1-1500/` (profiles, GC trace; scratch, not kept).

### 2026-12-17 — 4-vCPU edges for Scala and Python GIL: not run (lost the link to the node)

- The search started at 11:56 and its first point (Scala, 3,000 sessions) started recording on the node at 11:57:43. By 12:01 the node was unreachable from the driver machine: the VPN client on the Mac was no longer running. No point was read back; nothing is recorded for this campaign.
- I stopped the driver at 12:04 rather than let it continue half-blind. The recorder pod finishes its 96 s plan on its own.
- Left on the cluster until someone can reach it: the release is still on the 4-vCPU layout (inference on CPUs 16–23) with the Scala gateway scaled to one replica. `scripts/bench/homelab/amdahl4_campaign.sh restore` puts it back.
- To redo: `scripts/bench/homelab/amdahl4_campaign.sh edges amdahl4-edges`, then `restore`.

### 2026-12-17 — Go gateway: independent code review against Async Rust and C++ (Opus 5.5, medium; read-only)

- Asked by the owner, who suspects the goroutine design or architecture is wrong. The reviewer got the code and the measurements, not my conclusion.
- Verdict: one goroutine per connection is not the problem. The cost is the per-frame read path: the coder/websocket library plus how our code calls it.
- Per 640-byte frame, read from code (I spot-checked the library lines and the chart values):
  - Go: `conn.Reader` plus `io.ReadAll` makes three library reads, each taking the connection's channel-based read lock and two of them registering a `context.AfterFunc` on our cancelable context (three registrations per frame with the header's). About 20 heap objects, 6 user-space copies of the payload between socket and HTTP/2 body, 2 read syscalls (one returns EAGAIN).
  - Async Rust: frames are reference-counted `Bytes` slices into tungstenite's read buffer: heap, but no allocation per frame and one copy (the concatenation at flush). 1 read syscall.
  - C++: payload copied once into a pre-reserved inline array; no allocation per frame.
- Per flush, Go spawns two goroutines (ours and the HTTP/2 client's), re-parses the URL, and flushes each DATA frame under the connection write lock (about 4 write syscalls).
- Comparability finding: inference connections differ by gateway in `charts/stt-bench/values.yaml`: Go 4, Async Rust 512, C++ 128. Not a per-runtime tuning I made, but it is a difference in the measured path and a candidate for the Go 2-vCPU behaviour.
- Reframing of the 2-vCPU "dip" (reviewer, inferred): Go carries about 2,200 sessions per processor at both 2 and 4 vCPU (4,400 / 2, 8,800 / 4), so 2 → 4 is linear and 1 vCPU (3,200) is the outlier, helped by having no cross-processor wakeups or contention. Its candidates for the idle CPU at the 2-vCPU edge: (a) GC with no dedicated mark worker at 3 or fewer processors, so marking and assists land on the allocating goroutines; (b) network softirq time on the gateway's CPUs that the cgroup figure does not include; (c) the four HTTP/2 connections. None tested.
- Also noted: at 1 vCPU the pod is pinned to two CPUs with a one-CPU quota, which may be why Go is throttled in most periods there.
- Reviewer's guesses (labelled as guesses in its report): library read path 15–25% of CPU, our ReadAll and copies 10–15%, GC about 10%, EAGAIN and park/unpark 5–10%, HTTP/2 client 5–10%. Three small code changes (read each frame straight into a per-session slab, pass a non-cancelable context to the reader, run inference inline in the flush loop) might bring 1 vCPU to about 4,200 sessions; getting near Rust would need an epoll-style design without a goroutine per connection.
- Not determined by reading: the real CPU split on Linux, whether the node charges softirq to the cgroup, how many HTTP/2 connections Go actually holds at 4,400 sessions.
- Environment-only checks proposed for the cluster (not run; node unreachable): `GOGC=400` and `GOGC=off GOMEMLIMIT=3GiB` at 2 vCPU / 4,400; `INFERENCE_HTTP_CLIENTS=64`; `GOMAXPROCS=4` on the 2-CPU quota; `GODEBUG=gctrace=1`.

### 2026-12-17 — Marking how each gateway is written; Go read path tightened (not re-measured)

- Owner's point: separate the strategy from the runtime. Every gateway here sits on epoll on Linux; what differs is whether the gateway's own code runs as callbacks on the event loop (C++ / uWebSockets, Rust / mio, oxcaml-epoll, Bun) or the runtime schedules tasks, goroutines, threads or actors over it (the other nine).
  - README table has a "How it is written" column; `docs/loc-vs-capacity.png` draws the event-loop gateways as diamonds.
  - What the split shows in run10: event-loop gateways take three of the top four places at 1 vCPU, and within one language the event loop beats the scheduler (Rust 7,500 against 5,300; OxCaml 4,800 against 3,100). Bun is the counter-example at 3,400.
- Owner's decision on Go: keep one goroutine per connection, no epoll-style rewrite.
- Change to `services/go-nethttp` (goroutine structure untouched):
  - Frames are read into a per-connection scratch array and appended to one byte buffer per batch, which is itself the inference request body. Gone: `io.ReadAll` per frame, the per-frame payload copy, the per-frame metadata struct, and the concatenation at flush. A drained buffer is never reused, so a request body cannot change after it is handed over.
  - The batch buffer has room for 64 frames (a second is 50) so timer jitter does not regrow it.
  - Reads use a context that cannot be cancelled, so the library's per-read callback no longer locks a parent context; cancellation closes the socket through one callback per connection.
  - The start message keeps its old read path (up to 8 KB).
  - Not changed: the goroutine per flush (about one spawn per session-second, negligible next to 50 frames) and the HTTP/2 client.
- Measured without load, one connection in a unit test, client and server in one process, batches of about 50 frames: 26.7 → 16.7 heap objects and 3,645 → 1,559 bytes per frame. The client's share is the same in both, so the gateway dropped about 10 objects and 2.1 KB per frame. What remains per frame is the library's two timeout registrations and its locks.
- Checks: `go test` and `go test -race` pass, with new tests for body order, an in-flight body not changing when later frames arrive, zero allocation when buffering a frame, text after start (three sizes) closing 1002, and a padded start message being accepted. Formatting, vet and lint pass.
- `just go-check` fails at its vulnerability scan, and does so on the unchanged code too: the pinned Go 1.26.10 and x/net 0.60.0 have advisories fixed in 1.26.12 and 0.64.0. Not fixed here; versions are pinned.
- Not done: conformance (Docker is not running), any capacity measurement (needs a new image and the cluster). The Go numbers in the README are for the previous code. LoC moves 800 → 802; README not updated until the gateway is re-measured.
- Prediction, written before measuring: 1 vCPU moves from 3,200 to between 3,600 and 4,000. The reviewer guessed about 4,200 with a third change I did not make.

### 2026-12-17 — Go read-path change: independent check (Opus 5.5, medium) and one fix

- The checker ran old and new side by side with raw-socket probes. Equivalent on the wire for: every frame-size and text-after-start close code (including 8,192 / 8,193 bytes and 1 MiB), fragmented messages with and without a ping between fragments, a padded start message, sequence numbers and counts in partials and error envelopes, and the paths that end the read loop after the context change. No aliasing or race found; `-race` clean.
- One real difference, confirmed by its probe: a connection that died partway through a frame was treated as a short message (a 1003 close sent to a dead peer) or, at exactly 640 bytes received, as a valid audio frame. Cause: I matched `io.ErrUnexpectedEOF` with `errors.Is`, which also matches the library's wrapped mid-frame error. Fixed by comparing against the bare sentinels only. New test `TestConnectionLostMidFrameGetsNoCloseFrame` fails with the old comparison and passes with the fix.
- Noted, not changed: each connection now holds a 41 KB batch buffer from the start (about 330 MB at 8,000 sessions before any audio), against about 3 KB before; steady-state peak per connection is slightly lower than before (about 82 KB against about 96 KB). Pod limit is 4 GiB.
- Still untested: cancellation or a write failure ending the read loop (argued from the code, no test), behaviour under load, conformance.

### 2026-12-17 — Chart labels carry the style in parentheses

- Owner's request: write the strategy next to the name, for example "Rust / mio (epoll)" and "Rust / Tokio (async)", and do the same for OxCaml.
- Checked in the build rather than assumed: the C++ gateway's uSockets is compiled with no backend flag, and its header then selects epoll on Linux (`libusockets.h`, the default branch). So C++ is "(epoll)", like Rust / mio and the no-Async OxCaml gateway.
- Labels now, on all three charts: C++23 / uWebSockets (epoll), Rust / mio (epoll), OxCaml (epoll), TypeScript / Bun (event loop), Rust / Tokio (async), OxCaml / Async (async), OCaml / Async (async), both Pythons (async), Go / net/http (goroutines), Java / Helidon Nima (virtual threads), Elixir / Phoenix (actors), Scala / Pekko (actors). "Async" in the OCaml rows is the name of Jane Street's library, which plays the role Tokio plays for Rust.
- Bun is "(event loop)" rather than "(epoll)": its code is callbacks on a loop, but the loop belongs to the runtime.
- Correction from the owner, same day: Elixir is the actor model too (one BEAM process with a mailbox per connection), so it is "(actors)" like Pekko. The two differ underneath: BEAM processes are preempted and each has its own heap and collector; Pekko actors share the JVM heap and run cooperatively on a thread pool.

### 2026-12-17 — What separates the field at 1 vCPU? (reading of run10, no new measurement)

- Question (owner): what is the pattern — strategy (event loop vs tasks), GC, interpreted, actors — and is the grading what sinks the actor frameworks?
- Source: `results/homelab/v2/run10/*.points.jsonl` (bottleneck block per attempt). Draft figure `docs/patterns-1vcpu.png` (`render_patterns`, not in the README yet).
- At the edge, 10 of 13 gateways use exactly 1.00 of 1 core; Bun 0.79, Java 0.91, Elixir 0.90. So the 1-vCPU number is close to CPU per session-second: C++ 123 µs, Rust/mio 133, Tokio 189, OxCaml epoll 208, Bun 232, Java 276, Go 312, OxCaml Async 323, OCaml Async 385, Python 690–714, Elixir 696, Scala 769. Per frame (50 per session-second): 2.5 µs to 15 µs.
- Gate that fails first: the median newest-frame gate (200 ms, of which inference is about 86) for 8 of 13; p95 for Tokio and Scala; errors or collapse for OxCaml epoll, Bun, Java.
- Two shapes past the edge. Gradual: C++ 17% over its edge has 155 ms added median; Scala 15% over has 204 ms. Cliff: Bun p95 24 → 1,645 ms in one 100-session step; Elixir median 13 → 134 ms in 50 sessions; Python 109 → 335 → 3,331 ms over 100 sessions. A looser gate would move the gradual ones by 10–20% and the cliff ones by a few percent; it would not lift the bottom cluster.
- Labels: no-GC vs GC is the only split with no overlap (5,300 vs 4,800), but the no-GC group is exactly the C++/Rust group. Same language, tasks → event loop: Rust 1.42×, OxCaml 1.55×. Same VM, Pekko actors → virtual threads: 2.54× (also a different language and HTTP stack). JIT VMs span 1,300–3,400, so "interpreted" does not explain the bottom.
- Doubts: one implementation per cell, agent-written; Go's was just shown to be wasteful in our code; neither actor gateway has been profiled; Elixir and Scala tie at 1 vCPU but are opposite at 4 (3.2× vs ≥2.3×).
- Also today: `just conformance` passed 13 of 13 on the tree with the changed Go read path.

### 2026-12-17 — Go re-measure after the read-path change: plan and budget

- Owner: "we definitely need to retest the Go variant"; build and push of a new Go image approved for this. Link to the node is back (Tailscale restarted by the owner, 14:27).
- Image: `go-nethttp:go-slab`, built from the working tree (uncommitted), conformance 13/13 on that tree. Everything else unchanged: inference and loadgen `harness-v2`, same pod shapes, same gates (`slo.json` v2.4).
- Script: `scripts/bench/homelab/go_remeasure.sh` (control → base → four), then `amdahl4_campaign.sh edges amdahl4-edges`, then `restore`.
- Prediction (written before the data): 1 vCPU 3,200 → 3,600–4,000. 2 vCPU: no confident prediction; the old code failed on latency at 1.4 of 2 cores, cause unknown, so it may not move. 4 vCPU: 8,800 → 9,500–10,500 if the per-frame saving carries over.

| Stage | Points (max) | Wall-clock (est.) | Kept (est.) | CPUs |
|---|---|---|---|---|
| control: old image, 1 vCPU, 3,200 and 3,400 once each | 2 | 6 min | 0.4 GB | gateway 0,2 · loadgen 4–11 · inference 12–15 |
| base: new image, 1 vCPU and 2 vCPU searches | 20 | 50 min | 4 GB | same |
| four: new image, 4 vCPU search | 10 | 25 min | 3 GB | gateway 0,2,4,6 · loadgen 8–15 · inference 16–23 |
| edges: Scala and Python GIL at 4 vCPU (budgeted earlier today) | 20 | 50 min | 3 GB | same as four |

- Foreign workload on the node at start: `llm-lab/vllm` (running, 35 d; not touched). State found: release still on the 4-vCPU layout with the Scala gateway at one replica, as left at 12:01; `restore` runs first.

### 2026-12-17 — README: "server under test", ten-sentence summary, cold-read check

- Owner: "gateway" is unclear to a reader; say "server under test". Done in the README and in the visible text of all four charts. Not done in code: about 2,000 occurrences, most of them identifiers (recorded fields such as `gateway_added_ms` and `gateway_restarted`, Kubernetes names `stt-*-gateway`, the Elixir `SttGateway` namespace, chart values). Renaming recorded fields would stop archived attempts from replaying to the same verdict. Scope beyond the README is the owner's call.
- README top is now ten sentences: four on what is tested, six on what stands out. The old Takeaways bullets are gone except the harness one; one of them ("GC shows up in the tail, the SLO gates p95") is contradicted by run10, where the median gate fails first for 8 of 13.
- Checked rather than assumed: Bun's docs say its WebSocket server is built on (a fork of) uWebSockets, the library the C++ server uses.
- Cold-read check: one Haiku reader, given only README lines 1–21 and ten comprehension questions. It answered all ten correctly from the text. What that checks: whether the facts can be recovered by a quick reader. What it does not: whether a human finds it interesting, whether the claims are true, anything about the charts (it saw none). Acted on: the roles (load generator, server under test, speech model) are now named in the first two sentences; the Go status note is out of the summary; the scale-out bullet says why. Not acted on: glossing "epoll", "garbage collector", "actor framework" (the reader is a developer).
- OCaml apples-to-apples: there is no stock-OCaml epoll server. The OxCaml epoll server depends only on `yojson` and `unix` and uses two `[@zero_alloc]` attributes, so the same source should build on stock OCaml 5.4 with little change. Not built.
- Owner chose "prose only". Applied to `docs/RESULTS.md`, `docs/METHODOLOGY.md` and the thirteen `BENCHMARK.md` files: "gateway" → "server", first use per file "server under test". Code spans, code fences, link targets, image tags (`gateway-fixes`) and recorded field names are unchanged. Not touched: `CLAUDE.md`, `AGENTS.md`, the playbook, the harness specs and this log's earlier entries.
- 14:35–14:46: the first new-image search never ran. `--image-tag go-slab` moves the chart-wide tag, and the pod's cpu-pin sidecar is `loadgen:<that tag>`, which does not exist. Lost about 10 minutes; no attempts recorded. Fix: `bisect_v2.py --gateway-image-tag` sets only `gateways.<key>.imageTag`, so the sidecar and everything else stay on `colocated-rerun`, as in the control. Harness tests 59/59.
- Control (old image, 1 vCPU, today): 3,200 PASS (1.00 core, added p50 72 ms), 3,400 FAIL on the median gate. Same as run10.
- 14:46–14:48: second false start. Stopping the stuck search had left the Helm release in `pending-upgrade`, so every later upgrade failed. Repaired with `helm rollback stt-bench 657` (the control's revision); inference pods were not restarted, `llm-lab/vllm` untouched. Lesson: stop a search between points, not during `helm --wait`.
- 14:49: new-image search running; pod verified as `go-nethttp:go-slab` with the `loadgen:colocated-rerun` sidecar, first point 3,800.
- Stock-OCaml epoll build (separate session, its report, spot-checked here: files exist, no containers left, `services/ocaml-oxcaml-epoll` source not edited by it): same source builds on stock OCaml 5.4.1 with a 5-line `Sys.Safe` shim, 29 unit tests and conformance 14/14 as it reports. Open: built on arm64 only; stock switch has no flambda while OxCaml uses flambda2; OxCaml is a 5.2-based fork, so the pair differs by whole toolchain, not one flag. Not wired into the chart, CI or the sweep; no number yet.

### 2026-12-17 — Go after the read-path change: 1 vCPU result (2 and 4 vCPU still running)

- 1 vCPU, new image `go-slab`: **confirmed 4,800** (two passes at 4,800; 4,900 one pass and one fail; 5,000 and 5,100 fail on the median gate). Old image today: 3,200 pass, 3,400 fail. So +50%, from the code change alone (same day, same node, same sidecar and harness).
- Prediction was 3,600–4,000. Wrong, low: I scaled from the share of CPU the allocation profile attributed to GC (about 10%) and did not count the copies, the timers and the channel-lock selects removed with them.
- CPU per session-second at the edge: 312 µs → 208 µs, level with the OxCaml epoll server (208) and 10% above Rust/Tokio (189).
- Consequence for the reading of run10: one implementation's quality moved a row by 1.5×, as much as the event-loop-vs-tasks effect (1.4–1.55×) and the GC effect. The other twelve rows have not had this kind of review.
- 2 vCPU so far: 5,000 and 5,800 pass at about 1.2 of 2 cores; 6,700 fails at 1.28 cores. Still not CPU-bound at 2 vCPU; cause still unknown.
- Owner asked to build the stock-OCaml epoll image on the node (native amd64). Plan: `docker buildx` with the Kubernetes driver, a BuildKit pod in `stt-bench` on `cezar-4090`, registry auth supplied from this Mac at push time (nothing stored in the cluster), started only after the running campaign ends and removed afterwards. For a like-for-like pair the OxCaml epoll image must be rebuilt from the same tree too: the measured `colocated-rerun` image predates the tidy-up refactor.

### 2026-12-17 — Go after the read-path change: 2 and 4 vCPU; twelve-server review started

| Go | old image | new image (`go-slab`) | change |
|---|---:|---:|---:|
| 1 vCPU | 3,200 | 4,800 | +50% |
| 2 vCPU | 4,400 | 5,900 | +34% |
| 4 vCPU | 8,800 | 12,200 (provisional) | +39% |

- 2 vCPU: 5,900 passed twice, 6,000 failed on p95, using 1.24 of 2 cores. The dip survives the fix: 1 → 2 vCPU is 1.23×, 2 → 4 is 2.07×. Not CPU-bound at 2 vCPU, cause still unknown (the review's untested candidates stand: four HTTP/2 connections, GC without a dedicated worker at 2 Ps).
- 4 vCPU: 12,200 passed twice at 3.4 of 4 cores; both attempts at 12,300 were INVALID on harness lag (send-lag p99 10.6 and 13.8 ms against the 10 ms limit) and 12,500 failed with lag at the limit. So the search was stopped by the harness, not the server: 12,200 is a lower bound, above the 11,000 the harness was validated to. Same status as C++ at 2 vCPU.
- 4-vCPU prediction (9,500–10,500): wrong, low again.
- Owner: "have sub-agents review the other twelve servers the same way". Started nine read-only reviewers (Opus 5.5, medium effort; one each for C++, OxCaml epoll, Bun, Java, Python, Elixir, Scala, one for the two Rust servers, one for the two Async OCaml servers). Each got the same brief: per-frame and per-flush ledger (allocations, copies, syscalls, locks or handoffs, timers), ranked findings with file:line and whether the fix keeps the server's style, config that looks mis-sized, what was not checked. Each was told the Go finding is an example and that "already tight" is a valid result. No server, load generator, Docker or cluster use; no edits.

### 2026-12-17 — Server reviews, as they return (reviewer reports, not yet verified by me)

**Bun** (1 of 9). Receive path already tight: about 2 JS objects and 1 inherent copy per frame, no timers. The finding is the inference client, not the WebSocket side.
- Bun 1.3.13 `fetch` to an `http://` address is HTTP/1.1 only (one request per socket) and keeps at most 64 idle sockets (compile-time constant in `HTTPContext.zig`); extra sockets are closed on release. At 3,400–3,500 sessions the server needs about 300–480 in flight, so it connects and closes constantly. The pod's only setting, `BUN_CONFIG_MAX_HTTP_REQUESTS=4096`, caps concurrent requests and does not size the pool (our old comment said it did).
- Reviewer's reading of the run10 artifacts: 3,400 → 3,500 moves CFS-throttled periods from under 1% to 44.5% and memory from ~340 MiB flat to 1.2 GiB growing; every error at 3,500 is our 2 s inference timeout; the inference-side ledger shows whole seconds with 0 requests in flight followed by bursts of 1,200–1,700. Proposed mechanism: churn plus Bun's extra threads tip the 1-CPU quota, some requests pass 2 s, the aborted sessions reconnect together, and it feeds itself. Not separated: SYN drops vs HTTP-thread starvation vs a GC pause.
- Proposed fix (keeps callbacks on Bun's loop): `node:http2` over cleartext to the inference service, or a persistent keep-alive pool on `Bun.connect`. Smaller: write frames into a per-session 32 KB buffer on arrival instead of keeping 50 Buffers for a second and concatenating; one timer instead of three abort signals per flush.
- Note: HTTP/1.1 here was a deliberate choice in our code ("on purpose"), so changing it is the owner's call. First measurement the reviewer would run: 3,500 sessions with per-second `nstat`/`ss` and `cpu.stat` sampling to see whether the connect storm or the throttling comes first.

**Python** (2 of 9). Our per-frame Python is lean (about 6 small objects, 1 unavoidable copy, no timers, no validation or JSON per frame). Most of the ~11 µs per frame is Granian's ASGI bridge: one Rust → Python thread hop, a dict, a bytes object, a future and a tokio task per frame. Inherent to the framework.
- Ours, per flush: the inference client is aiohttp over HTTP/1.1 (aiohttp has no HTTP/2 client) with heavy per-request object churn; reviewer estimates 7–17% of the core, unmeasured. Cheap fixes in style: prebuilt URL and headers, `DummyCookieJar`, one total timeout instead of a re-armed read timer.
- Small, ours: a frozen `Frame` dataclass plus `perf_counter()` per frame kept only for the error path (3–4%); Starlette's `receive` wrapper per frame (3%); the partial is validated twice (1–2%). Together roughly 5–8%.
- Bigger and no longer FastAPI: Granian's RSGI interface (about 10%).
- Stale or dead config, verified by the reviewer in source: the `ThreadPoolExecutor` and `WORKER_THREADS` do nothing; `CLAUDE.md` says HTTP/2 for every gateway, Python uses HTTP/1.1; the launcher gives N×N Rust threads (16 at 4 vCPU); the base chart's free-threaded block defaults to the stdlib asyncio loop while the measured runs use uvloop via overlays.
- Explains two rows: at 1 vCPU the free-threaded and GIL builds run the same shape (one loop, one Rust thread), so that pair says nothing about free-threading; at 2 and 4 vCPU the GIL build runs N processes, which is why it scales like the free-threaded one.
- First measurement the reviewer would run: `perf record` at 1,400 sessions to split Granian/tokio, CPython, aiohttp and kernel.

**C++ / uWebSockets** (3 of 9). Receive path as lean as it gets: 0 allocations, 0 locks, 0 timers, one 640-byte copy of ours, about one `recv` per frame (verified in our source and in uWS 20.77 / uSockets 0.8.8).
- Everything left is the inference client: libcurl multi (system curl 8.5.0) on its own thread. Main suspect, unverified because the reviewer had no curl source: `curl_multi_perform` visits every active transfer on each wakeup and we force a wakeup per request; estimated 7–35 µs of the 123 µs per session-second depending on wakeup rate. Fix that keeps two threads: `curl_multi_socket_action`.
- Ours, small and sure: two wakeup syscalls and about 4 allocations per flush, uncoalesced (2–3%); linear search on completion (about 1%); full handle reset and header rebuild per request; payload copied twice; a 10 ms poll ceiling that can delay a response by up to 10 ms (latency, not CPU). A few percent in total.
- Probably only 4–6 of the 128 allowed HTTP/2 connections are in use (curl fills 200 streams per connection first); inferred.
- Candidates for 2 vCPU stopping at 1.86 cores: one curl thread serving both loops; three runnable threads under a 2-core quota. Memory per session past the edge (about 330 KB) is mostly unaccounted for.
- First measurement: per-thread CPU split (loop vs curl) and syscall counts by thread at 8,100 sessions.

**OxCaml + Async and OCaml 5.4 + Async** (4 of 9, one reviewer). The first Go-like result: neither is tight, and the waste is in our code.
- Premise corrected: the stock-OCaml server does not use library WebSocket/HTTP packages. Its `lib/dune` links only core, core_unix, async and yojson; its frame reader, HTTP/1.1 client, inference and protocol modules match the OxCaml server's line for line (reviewer diffed them). So the pair differs in compiler and session buffer, not in stack. README/table wording to check.
- Finding 1 (large, ours): the shared frame reader (`websocket_frame.ml:39-113`) reads each frame as five chained Async reads (byte, byte, length, mask, payload). Every bind on an already-determined deferred still enqueues a scheduler job (verified in `ivar0.ml`), so one 640-byte frame costs about 23 scheduler jobs and about 3 KB of short-lived allocation; the count is the reviewer's by hand. Estimated 40–60 µs of the ~115 µs per session-second gap to the epoll server. Fix inside Async: `Reader.read_one_chunk_at_a_time` and parse synchronously (about 3 jobs per readiness).
- Finding 2 (medium to large if real, inferred): Async's default cap of 500 jobs per cycle plus 23 jobs per frame means a connection rarely re-arms its read within a cycle, so the scheduler issues `epoll_ctl` DEL then ADD per frame. Zero-code test: `ASYNC_CONFIG='((max_num_jobs_per_priority_per_cycle 100000))'`.
- Finding 3 (medium, ours): one 640-byte string per frame that lives a second and is promoted to the major heap (about 100 MB/s at the edge). Fix: unmask into a per-session 32 KB buffer.
- Finding 4 (doc drift): the OxCaml server's `BENCHMARK.md` says `OCAMLRUNPARAM=s=16777216` was accepted; it is set nowhere in the chart, images or scripts, so the recorded numbers ran with the default 2 MiB minor heap.
- Dead chart settings: `WORKER_THREADS` and `INFERENCE_HTTP_CLIENTS=4` are read by neither server; each session holds its own HTTP/1.1 connection.
- Why OxCaml leads by 19%: probably the compiler (flambda2 -O3 across our code and all of Core/Async, against no flambda), plus a few percent from the array buffer; not separated.
- First measurement: `epoll_ctl` against `read` counts at the edge, then the same point with the `ASYNC_CONFIG` above.

**OxCaml epoll** (5 of 9). The error-gate failure is a limit we set, not CPU.
- The server holds a fixed pool of 1,024 HTTP/1.1 sockets to the inference service (`INFERENCE_HTTP_CLIENTS=1024`). When a flush is due and none is free it sends an `error` frame and drops the batch (`infer_pool.ml:221-231`); nothing waits. The reviewer extracted the error frames from the recorded traffic of the failing run10 points: every one is `"inference pool exhausted"` (11 at 4,900, 139 at 5,000, 642 at 5,500). The protocol only needs one request per connection, so a cap below the session count is an artificial ceiling. Mean use is about 700 slots; bursts after a CFS-throttle stall cross 1,024 because due flushes are submitted before finished responses are collected.
- Consequence: 4,800 is the pool's edge, not the server's. At 5,500 latency was still 62/91 ms added p50/p95, so the real edge is at least 15% higher and unknown.
- Fix in style: queue the batch until a slot frees, or one lazily-created slot per connection. First measurement: 4,900 / 5,200 / 5,500 with only `INFERENCE_HTTP_CLIENTS=8192` (config only, about 380 MB at startup).
- CPU side (208 µs against 133 for Rust/mio), all smaller and unprofiled: byte-at-a-time unmask with bounds checks (est. 7–12%), two needless 648-byte copies and an 8 KB scratch buffer per connection (3–8%), five `epoll_ctl` per flush where none are needed, generic `Hashtbl` per event. No `OCAMLRUNPARAM` set.
- This bears on the stock-OCaml comparison: both builds must be measured with the pool limit removed, or the pair will tie at the pool's edge and say nothing about the compiler.

**Scala / Pekko** (6 of 9). Most of the cost is inside Pekko, but our code picks the expensive API.
- Largest item (verified by the reviewer in Pekko HTTP bytecode, size inferred): Pekko HTTP's WebSocket message API runs every message through `splitAfter` + `prefixAndTail`, so each 640-byte frame materializes two sub-graphs and registers and cancels two timers. We reach it through `WebSocket.stack(...)` (`SttWebSocket.scala:28`) and already use that internal package, so a frame-level layer of our own would avoid it while staying on streams; about 120 lines of copied wiring, close-code behaviour to be re-proven.
- Ours: one actor message per frame from the stream to the session actor (est. 1–2 µs per frame); fix is to buffer in the stream and message the actor once per flush.
- Config left at defaults: the default dispatcher's floor is 8 threads at 1, 2 and 4 vCPU; a frame crosses three thread pools; one selector thread at every size (a serial component for 4 vCPU); generational ZGC on one CPU (old notes show capacity is GC-sensitive).
- Inference client: JDK `HttpClient` with `version(HTTP_2)` to an `http://` address tries an h2c Upgrade, which hyper does not accept, so it is probably HTTP/1.1 with about 110 connections (inferred; `ss -tn` in the pod settles it). 4–5 thread handoffs per flush.
- Small, verified: the circe encoder runs a regex snake-case transform per field on every partial (28 regex replaces per partial).
- The 4-vCPU "worst scaling" label is not established: 3,000 passed with 15 ms added median and the edge above it was not searched (the search is running now).
- First measurement: CPU and allocation profile (async-profiler or JFR) at 1,300 sessions.

**Elixir / Phoenix / Bandit** (7 of 9). Our own code is the cheapest part of the path (about 0.2 µs of the ~14 µs per frame); one process per connection, no cross-process hop per frame, no timer funnel.
- Where the per-frame time goes (estimates): BEAM and ThousandIsland I/O machinery 5–8 µs (port message, `setopts(active: :once)` after every frame, receive timer); Bandit's pure-Elixir frame handling 3–6 µs, of which unmasking is the largest (160 loop iterations per frame, 1.5–4 µs).
- Fixable without leaving the style: Bandit's `primitive_ops_module` option is pluggable, so unmasking can be `:crypto.exor` (est. 10–25% of CPU); `Task.start` + `URI.parse` + a 512-entry Registry lookup per flush in our inference call (4–10%); `timeout: :infinity`; `:telemetry.persist()`; busy-wait flags (`+sbwt none`) since the VM spins on quota. Reviewer's total: perhaps +25–45% (1,600–1,800), low-to-medium confidence; still far behind Go.
- No `vm.args` at all: one scheduler online at 1 vCPU, which fits the 0.90-core edge and the shape (flat latency, then a knee when the single scheduler saturates and the quota starts throttling; fair scheduling moves the median with the tail).
- A no-socket check that sizes the unmask finding: time Bandit's `ws_mask/2` against `:crypto.exor` on 640 bytes.

**Rust / Tokio and Rust / mio** (8 of 9, one reviewer). Both carry the defect we already found and fixed in the load generator, and never fixed in the servers.
- Verified by me in source: tungstenite 0.29.0 `FrameCodec::read_in` (`protocol/frame/mod.rs`) does `in_buffer.resize(capacity.min(len + in_buf_max_read), 0)` before every read, i.e. it zero-fills the spare read buffer each attempt; the default `read_buffer_size` is 128 KiB (`protocol/mod.rs:98`). `services/rust-axum/src/session.rs:34` upgrades with the default config and `services/rust-sync/src/session.rs:267` passes `None`. Only `loadgen/rust` sets `read_buffer_size`. This is the same mechanism as the harness-lag finding (old loadgen at about 2.5× CPU).
- Reviewer's size estimate (inferred): two attempts per frame, about 64 KiB zero-filled per frame in the Tokio server and about 128 KiB in the mio server (its buffer is reclaimed in place and stays at 128 KiB). Amortizes when the loop lags and several frames arrive per read. Fix is one line in each: `read_buffer_size(4096)`.
- Consequence: the two fastest Rust numbers (7,500 and 5,300) and the 1.42× "epoll loop vs tasks" ratio are measured with this in place. The ratio may move either way, since the mio server pays about twice the volume.
- Tokio server, other items: multi-thread runtime with one worker (local queue overflow reorders tasks; reviewer's leading explanation for the p95 tail with a normal median; fix `new_current_thread()` at 1 vCPU); 512 reqwest clients each holding one HTTP/2 connection with about one stream each, so multiplexing is unused and each flush costs about 25 allocations and 6–7 task polls; two tasks per session joined by a mutex taken on every frame. Side finding: its `flush_lateness_ms` accumulates drift and is not comparable with the mio server's.
- mio server, other items: a second `recv` per frame that only returns EAGAIN (est. 10–20 µs of 133); 3 `epoll_ctl` and 3 reads per inference request on the second thread; it speaks HTTP/1.1 to inference over a 2,048-socket pool, not HTTP/2.
- Reviewer's split of the 189 vs 133 µs gap: mostly Tokio/tokio-tungstenite per-frame machinery (wakers, I/O layers), HTTP client 10–25%; rough and unprofiled.
- First measurement: `perf record` on both at the same load, bucketing memset, syscalls, scheduler, HTTP client.

**Java / Helidon Níma** (9 of 9). Per-frame cost is mostly Helidon's (five copies and about 13 allocations per frame inside the library, byte-at-a-time unmask through two interface calls per byte; ours is one copy, two objects, one uncontended monitor). The cliff is a whole-process stall that our code turns into errors.
- From the recorded 3,400-session run (reviewer's reading): zero responses and zero inference in flight for about 4 s; then 729 sessions end `closed_by_server` with no inference errors. The only steady-state server close is ours: 300 unflushed frames → close 1013 (`Session.java:42`, `175-178`). So the error gate fails through our backlog cap; latency would fail anyway.
- Cause of the stall, two candidates, neither proven: (A) ZGC allocation stall, with about 0.5–0.7 GB/s allocated into a 3 GB heap and one GC thread inside a 1-CPU quota; (B) Helidon's HTTP/2 client: our four `WebClient`s share one connection cache and one global lock, Helidon 4.3.0 never reads the server's max-concurrent-streams (200 on hyper), and new connections are opened under that lock with a wait of up to 20 s. `INFERENCE_HTTP_CLIENTS=4` is effectively a no-op.
- The tail below the edge is CFS throttling per the recorded `throttled_fraction` (0.17 at 3,200, 0.28–0.30 at 3,300, 0.46 at 3,400) while mean CPU is 0.87–0.93: the JVM's extra threads spend the quota early on two CPUs.
- 4-vCPU restarts: likely `ExitOnOutOfMemoryError` (300-frame backlog × sessions approaches the heap) or our listener watchdog; `kubectl logs --previous` settles it.
- Fixes in style: `.shareConnectionCache(false)` and more clients (or the JDK client); A/B ParallelGC or SerialGC against ZGC at 1 vCPU; read payloads straight into a per-session batch array; always-on GC log. First measurement: 3,400 with GC log + JFR and a per-second connection count.

### 2026-12-17 — Twelve-server review: synthesis

All nine reviewers returned (Opus 5.5, medium effort, static reading; none ran anything). Sizes are their estimates unless marked. I spot-checked one load-bearing claim per report in source: tungstenite's zero-fill and both Rust call sites; the OxCaml pool-exhausted path; the Async servers' identical frame reader and core-only `dune`; Java's 300-frame cap; Scala's `version(HTTP_2)` call; Elixir's `Task.start` and `timeout: 60_000`. All held. Nothing else is independently verified.

Ranked by how much the published number is in doubt:

| # | Server(s) | Finding | Whose | Evidence | Fix |
|---|---|---|---|---|---|
| 1 | Rust/mio, Rust/Tokio | 64–128 KiB zero-filled per frame by tungstenite's default read buffer; the defect already fixed in the load generator | ours (config) | verified in source | one line each |
| 2 | OxCaml epoll | 1,024-socket inference pool fails instead of waiting; sets the 4,800 edge | ours | code path verified; error frames read from recorded runs (reviewer) | config, then a wait queue |
| 3 | Bun | HTTP/1.1 `fetch` with a 64-idle-socket pool; connection churn and a timeout feedback loop at 3,500 | ours (client choice) | pool size from Bun source (reviewer); mechanism inferred | HTTP/2 or own pool |
| 4 | OxCaml/Async, OCaml/Async | ~23 scheduler jobs per frame from a field-by-field reader | ours | mechanism verified in Async source (reviewer); count by hand | chunked reader, stays in Async |
| 5 | Java | whole-process stall, then our 300-frame cap closes 729 sessions; cause GC or Helidon's HTTP/2 client lock | ours + config | from recorded run (reviewer); cause unproven | needs one diagnostic run |
| 6 | Scala | per-frame sub-graphs and timers in Pekko's message API; 8 threads and 1 selector at every size | library, our choice of API and defaults | bytecode (reviewer) | frame-level layer; dispatcher config |
| 7 | Elixir | library unmask in plain Elixir; Task + 512-entry lookup per flush; no VM flags | library, pluggable | source (reviewer) | option + small changes |
| 8 | C++ | libcurl multi rescans transfers per wakeup (uncertain); a few percent of sure items | library via our API | inferred | `socket_action` |
| 9 | Python ×2 | framework bridge dominates; 5–8% ours, aiohttp maybe 7–17% | mostly framework | source (reviewer) | small |

Cross-cutting:
- **The per-frame code was not the common problem; the inference client was.** Six of nine reports put their main or second finding there. And the servers do not share a client protocol: HTTP/2 in Rust/Tokio, Go, C++, Java, Elixir; HTTP/1.1 in Bun, Python, OxCaml epoll, both Async OCaml servers, Rust/mio; Scala probably HTTP/1.1 by fallback. `CLAUDE.md` says all use HTTP/2.
- **The pod shape taxes runtimes with helper threads.** A 1-CPU quota on two pinned CPUs lets GC, JIT and I/O threads run beside the main thread, spend the 100 ms quota early and get the whole process frozen. Recorded throttled fractions: Java 0.17–0.46 near its edge, Bun 44.5% of periods at its cliff. This is a property of the measurement, and it lands on the "cliff" servers.
- **Dead settings.** `WORKER_THREADS` is read by none of: OxCaml epoll, both Async servers, Scala, Java, Elixir, Python. `INFERENCE_HTTP_CLIENTS` is a no-op in Java and both Async servers.
- **What this does to the claims.** With Go, five of thirteen rows (Go, both Rust, OxCaml epoll, Bun) now have a defect in our code that is verified or well supported and plausibly worth more than 10%; the Async pair makes seven. "No-GC vs GC" (5,300 vs 4,800), the 1.42× and 1.55× task-vs-loop ratios and "Bun beats Go" all rest on rows in that set. The sturdier reading of run10 is: these are first-pass agent implementations, and a second-pass review found a capacity-relevant defect in about half of them.

Not tested: every size above; no profile of any server exists; no reviewer was cross-checked by a second reviewer.

Scala at 4 vCPU (search running): 2,900 PASS, 3,000 PASS then FAIL on errors, 3,100 FAIL on p95; cores used fall as load rises (3.78 → 3.03 at 3,400), which fits a serial component such as the single selector thread.

### 2026-12-17 — Owner: fix what the reviews found, then re-find each edge efficiently

Owner, after the synthesis: "everything you just mentioned … is worth doing … being efficient about sample efficiency, finding the new roof line". Started nine fix agents at 16:30 (the nine reviewers resumed, Opus 5.5 medium, so each keeps its reading of the code). Each edits only its own service directory; the chart, docker files, scripts and docs stay with the lead session. None may run compose, conformance, load or the cluster; each runs its own focused gate and writes its predicted new 1-vCPU edge before any measurement.

Scope per server (required / left out):
- Rust/Tokio: 4 KiB read buffer; current-thread runtime at 1 worker; per-flush lateness fix. Left out: client count and library.
- Rust/mio: 4 KiB read buffer; no EAGAIN `recv` per frame. Optional: inference-thread syscalls.
- OxCaml epoll: pool waits instead of dropping; write-first on both sockets; 8-byte unmask; shared scratch. Must still compile with stock OCaml.
- Bun: inference client without connection churn (HTTP/2 preferred, proven on Bun 1.3.13 first; else own keep-alive pool); per-session buffer; one timer.
- Async OCaml ×2: chunked synchronous frame parser; per-session batch buffer; both servers kept on the same hot path.
- Java: separate connection caches and effective client count; batch array instead of per-frame objects; time-based backlog rule. Left out: JVM flags (chart), Helidon patches.
- Scala: one actor message per flush; explicit encoder; queue inside the flow; one HTTP client on the Pekko dispatcher; dispatcher and selector sizing from env. Own message layer attempted last and kept only if tests prove close codes.
- Elixir: native unmask through Bandit's option (after a micro-benchmark); no receive timeout; telemetry persist; URL parsed once and cheaper pool lookup; binary buffer; `+sbwt none`. Left out: patches to Bandit or ThousandIsland.
- C++: coalesced wakeups; O(1) completion; handles configured once; single copy; `curl_multi_timeout`. `socket_action` optional.
- Python: aiohttp per-request trims; no per-frame dataclass; single validation; launcher runtime threads default 1. Left out: RSGI, executor removal.

Coordination effects accepted: the fixer is the reviewer (anchored on its own findings), so each diff goes to a separate verify agent that gets the diff and the invariants, not the reviewer's conclusions; and several fixes land per server at once, so the re-measurement gives a new edge per server, not an attribution per fix.

- Scala at 4 vCPU (old code): confirmed 2,900, borderline 3,000, first fail 3,100 (7 attempts). 1 → 4 vCPU is 2.2×, the lowest measured; cores used fall as load rises.
- Build plan for the fixed images: `scripts/bench/homelab/build-on-node.sh` (new) runs a BuildKit pod in `stt-bench` on cezar-4090, native amd64, credentials supplied from the Mac at push time, only while no measurement runs, removed afterwards. Image list in `node-builds.txt` (14 server images incl. the stock-OCaml epoll build; inference and loadgen images are not rebuilt). Tag: `review-fixes`. Not run yet.

### 2026-12-17 — Fix results as they land (fixer reports; each then goes to a separate check)

| Server | Gate (fixer's report) | Predicted 1-vCPU edge | Was |
|---|---|---:|---:|
| Python 3.15t | `just python-check` pass on both builds, 81 tests each | 1,550 (1,500–1,600) | 1,450 |
| Python 3.15 GIL | same | 1,500 (1,450–1,550) | 1,400 |

Python notes: all four findings in, plus the launcher default of one Rust thread per worker (2 and 4 vCPU shapes drop from 4 and 16 Rust threads to 2 and 4, so their numbers are a new condition too). Behaviour change to record: the inference timeout is now a hard 2 s for the whole request (pool wait, connect, send, body) where it was 2 s between reads; same error kind. `skip_auto_headers` left out because in aiohttp 3.14.4 it costs more than it saves. Receive loop uses Starlette's private `_receive`. Chart: add `GRANIAN_LOOP_KIND: uvloop` to the free-threaded base block (measured shapes already override it). Check agent `verify-python` started 16:34.

| Rust / mio | fmt, clippy, 289 tests pass; `cargo deny` fails on advisories in the existing lockfile (`url` 2.5.8, three for `serde_json`), not from this change | 9,000–10,500 | 7,500 |
| Rust / Tokio | same | 6,300–7,000 | 5,300 |

Rust notes: both get the 4 KiB read buffer. mio server also: no EAGAIN `recv` per frame (new `edge.rs` short-read wrapper, re-armed on every readiness event), and the inference thread now does about 1 write + 1 read per request with one wake per loop pass. Tokio server also: current-thread runtime at one worker; `flush_lateness_ms` now per-tick (its old values were a running total, so old and new lateness for this server are not comparable). Skipped: single task per session (touches an error field), Vec hand-over. Fixer asks for `INFERENCE_HTTP_CLIENTS=16` at 1 vCPU for the Tokio server; I will measure with 512 first so the code change is not confounded, then try 16. The predicted mio edge is above the load generator's validated range at 8 CPUs, so expect a harness-bounded result there. `cargo deny` failing is a gate regression from the advisory database, to raise with the owner. Check agent `verify-rust` started.

| C++ | nothing linked or run on the Mac (toolchain link failure, also on unchanged files); objects compile with -Werror, clang-tidy and format clean | 8,400–8,600 | 8,100 |
| Elixir | `just elixir-check` pass (14 tests) | 1,450 (1,400–1,550) | 1,300 |
| Bun | `just ts-check` pass (47 tests) | 4,000 (3,600–4,400) | 3,400 |
| Java | `mvn -o verify` pass (25 tests) | 3,500 (3,400–3,800) | 3,300 |

Notes:
- **C++**: single copy into alternating body buffers; wake on empty → non-empty only; one deferred callback per batch of completions; O(1) completion lookup; handles configured once (no `curl_easy_reset`); timer node reuse. Kept the 10 ms poll ceiling (could not rule out the missed-wakeup case without curl source). `socket_action` not done. **Untested code**: the image build and conformance are its first real run.
- **Elixir**: the reviewer's own micro-benchmark cut its unmask estimate from 1.5–4 µs to about 1.0–1.5 µs per frame; `:crypto.exor` was slower than Bandit's loop, so a pure-Elixir 32-bytes-per-step version shipped (about 0.45 µs, measured on the Mac's ARM JIT only). Also: no idle timeout (the 60 s reaper only ever closed clients that never sent `start`), telemetry persisted, request template built once, 32 Finch instances × 16 pools (still 512 connections), binary buffer, `rel/vm.args.eex` with `+sbwt none`. Task per flush kept: Finch would leak one monitor per request into the pool process otherwise (verified by the fixer in Finch's source). I added `COPY services/elixir-phoenix/rel ./rel` to the Dockerfile so the release picks the flags up. A review estimate that was wrong by about 3×, corrected by a 2-minute benchmark.
- **Bun**: `node:http2` over cleartext with 8 sessions, honouring the peer's 200-stream limit, FIFO queue, reconnect; per-session buffer; one timer per request; hand-written response check. Behaviour change: closing a WebSocket no longer cancels its in-flight request (result discarded). Source grew about 96 lines. Chart: remove `BUN_CONFIG_MAX_HTTP_REQUESTS`. **Coordination miss**: to prove the client works, the fixer started the local `stt-inference-server` binary on the Mac and sent bursts of up to 2,500 requests at it, which my brief had forbidden ("no load generator") and which was not announced to the owner first. Checked afterwards: no such process or bench container is left. Later briefs say "no local servers" explicitly.
- **Java**: separate connection cache per client, 200-permit semaphore per client, default 64 clients (chart must change from 4 or the cap of 800 in flight would bind); payloads read straight into alternating batch arrays; backlog rule now "500 frames buffered, or the same flush in flight for 6 s of receiving time". The frame cap went up from 300 to 500: worst case per session about 672 KB, which at 9,000 sessions exceeds the 3 GB heap; the check agent is asked about that and about array reuse after a failed request. GC flags for the A/B recorded in the fixer's report (ParallelGC with 1 thread and `-Xmn2g`; SerialGC; ZGC control; always-on `-Xlog:gc*` to stdout).

| OxCaml epoll | 19 portable tests, format, source guards pass; the Linux loop ran only on the Mac against a do-nothing epoll stub (12 server tests, both compilers) | 6,000 (5,700–6,300) | 4,800 |

- **OxCaml epoll**: pool exhaustion now queues (FIFO, served at the start of timer processing; the wait counts toward the 2 s timeout and toward `flush_lateness_ms`; a waiting batch absorbs frames that arrive meanwhile); requests and partials written immediately with no steady-state `epoll_ctl`; 8-byte unmask with zero allocation on both compilers (measured with `Gc.minor_words`); one shared read buffer. Fixer asks for `INFERENCE_HTTP_CLIENTS=2048`. Real `epoll_ctl` semantics are untested, so the check agent was pointed at registration state first.

**Check results (separate agents, given the diff and the contract only):**
- **Python** (`verify-python`): no contract defect. Three things it raised: (1) the 2 s total timeout makes some requests that used to succeed (up to about 3 s) fail, and the error text changes; kept, because 2 s per request is what the other servers do, but it is a change in what the error gate sees for Python; (2) the launcher default changes the published 2- and 4-vCPU shapes, and the run log does not record the runtime-thread count; (3) `pydantic_core.to_json` writes `NaN`/`Infinity` where the old path wrote `null` — cannot happen with the real inference server, fixed anyway (`inf_nan_mode="null"`). It also noted nothing issues a real `post()` in tests, before or after; conformance is the first real exercise of the new client options.

| OxCaml + Async | fmt, release build, 27 tests pass | 4,200 (3,900–4,500) | 3,100 |
| OCaml 5.4 + Async | fmt, release build, 18 tests pass | 3,500 (3,200–3,800) | 2,600 |

- **Async OCaml ×2**: synchronous parser on `Reader.read_one_chunk_at_a_time`; unmask straight into a two-buffer batch; the 5.4 server's per-frame record queue replaced by the same buffer module, so parser, buffer and write path are now byte-identical between the two apart from formatter differences. The fixer's first version accepted a 64-bit length with the top bit set; an existing test caught it. Behaviour change: pong written without awaiting. Fixer recommends measuring with no env change first, then `ASYNC_CONFIG` as a separate run. Split test uses a stand-in for the Reader; the check agent is asked whether the stand-in matches the real one.
- **Rust check** (`verify-rust`): one real defect, in the mio server's new short-read wrapper. If a client's last bytes and its FIN are both in the socket when the loop reads, the short read latches "drained", the read that would have returned 0 is answered with a synthetic WouldBlock, and edge-triggered epoll raises no further event, so the disconnect is never seen: the connection closes a second late at best and leaks (fd, state, timer) at worst. The fixer's test could not catch it because it polls every 5 ms regardless of events. Sent back to the fixer with the required test (one readable + read-closed event, then nothing). Everything else in both Rust diffs checked out, including the 4 KiB buffer semantics (it caps a single read, not the frame size) and the current-thread runtime. This is the check step earning its keep: a leak like that would have shown up as failed session closes in the measurement and been blamed on the server's speed.
- **C++ check** (`verify-cpp`): no crash, corruption, lost-frame or hang defect found by reading (the code has still never run). Two cheap items fixed by me: the `CURLMsg` result is now read before `curl_multi_remove_handle` (libcurl's documented contract; older issue, not from this change), and the "headers already built" marker is an `optional` instead of `-1` (with `CPU_PASSES=-1` no headers would have been attached). Left: a throwing deferred task would be re-run (an exception there is fatal anyway). Test gap recorded: swap-and-pop, the private-pointer lookup, the edge-triggered wakeup and the batched defer are exercised only by conformance and load, not by unit tests.
- **Rust/mio repair** (fixer, after `verify-rust`): the wrapper no longer latches "drained" on an event that reports peer-closed or error (`is_read_closed() || is_error()`), so that pass reads through to EOF. Four new tests deliver exactly one readable + peer-closed event after `start` / whole frames / a partial frame followed by a TCP half-close, and require the session to close on that call; all four fail with the latch forced back on. 32 tests pass in the two crates. I read the change: a FIN that arrives after a readable-only event was already delivered raises its own edge, so that case is covered too. Still not run on real Linux epoll (macOS kqueue here; the peer-closed flag is supplied by the test) — cluster conformance and the session-close counters in the first measurement are the real check.

### 2026-12-17 16:40 — Python GIL at 4 vCPU (old code); cluster chain finished

- `pythonGil315-4vcpu`: **confirmed 3,800**, first fail 3,900, bounded by the server, 6 attempts (prior 3,700; the earlier single probe was right to within one step). With free-threaded Python at 4,300 on the same layout, the GIL build's four processes reach 88% of what four threads in one process reach.
- Chain ended 16:40:22. Verified afterwards: inference back on CPUs 12–15 (3 replicas), every server deployment at 0 replicas, helm release `deployed` (rev 671), `llm-lab/vllm` running untouched (35 d, 0 restarts).
- 4-vCPU table on old code is now complete for the sampled set: Go 12,200 (new read path, harness-bounded), Java ~8,400 (once), Python ft 4,300, Elixir 4,200, Python GIL 3,800, Scala 2,900.

### 2026-12-17 16:42 — Budget: native image builds on the bench node

- What: `scripts/bench/homelab/build-on-node.sh` (BuildKit pod `stt-node-build` in `stt-bench`, rootless, pinned to `cezar-4090`, 8–16 CPUs, up to 48 GiB), tag `review-fixes`. First batch, the images whose fixes have passed their independent check: `python-fastapi-ft315`, `python-fastapi-gil315`, `rust-axum`, `rust-sync`, `cpp23-uwebsockets`, `go-nethttp`. The rest follow as their checks return. Three builds at a time.
- Expected: 10–25 min for the first batch (cold caches; C++ fetches its toolchain); the two OxCaml images later are the long pole (compiler from source, 20–40 min).
- No measurement runs while a build runs. Foreign workload on the node: `llm-lab/vllm` (GPU), untouched.

### 2026-12-17 16:43 — Check results: Elixir, Java, OxCaml epoll; chart and compose changes

- **Elixir** (`verify-elixir`): no contract defect; unmask byte-exact with Bandit's for every length and mask, the option is read in every env, buffer accounting matches HEAD. Accepted as they are, recorded as behaviour changes: with no idle timeout, a client that upgrades and never sends anything (or never answers our close frame) holds a process until TCP reports closed; `FINCH_POOL_COUNT` values above 32 that are not multiples of 32 round up (512 is exact). No unit test goes through a real Bandit socket, so conformance is the first proof that the custom unmask module and `vm.args` are live.
- **Java** (`verify-java`): no corruption, lost frame or permit leak; Helidon's bytecode confirms the request body is fully written on the caller's thread, so reusing the array after a failed request is safe. Two real problems, both fixed by me: (1) chart and compose pinned `INFERENCE_HTTP_CLIENTS=4`, which with the new 200-per-client cap would have limited a pod to 800 requests in flight and made the queue, not the runtime, the ceiling → set to 64 in `charts/stt-bench/values.yaml` (both Java entries) and `docker-compose.yml`; (2) the backlog cap raised to 500 frames put the worst case at 9,000 sessions above the 3 GB heap with exit-on-OOM → cap restored to 300 (a session that far behind already fails the latency gates, so the cap does not move the edge; the new time rule stays). 25 tests still pass. Also added the always-on GC log to `JAVA_OPTS`. Left: the time rule can be bypassed by bursty senders (the frame cap bounds memory); no test covers the zero-copy 50-frame path or the semaphore.
- **OxCaml epoll** (`verify-oxcaml-epoll`): registrations are level-triggered and the remembered masks match the kernel on every path it traced; queue staleness and frame ranges correct; unmask correct. Three defects sent back to the fixer: one event carrying IN|ERR|HUP spends both the retry and the fresh socket (spurious error on a dead keep-alive); a slot freed by a timeout late in a timer pass can sit idle up to 1 s with connections waiting; a failed `epoll_ctl` ADD now escapes the loop and kills the process. Design caveat kept on record: under sustained pool exhaustion the FIFO queue serves requests just before their 2 s deadline, so it degrades by wasting work where the old code failed fast. With 2,048 slots it should rarely engage; watch queue-related timeouts in the measurement.
- **Chart/compose** (cluster idle, so edited now): Java clients 4 → 64 and GC log; Bun `BUN_CONFIG_MAX_HTTP_REQUESTS` removed, `INFERENCE_HTTP_CLIENTS=8`; OxCaml epoll pool 1,024 → 2,048. `helm template` and `docker compose config` both parse.
- Correction to something I told the owner at 16:39: Rust/Tokio at 1 vCPU already runs with `WORKER_THREADS=1` (the 1-vCPU overlay `scripts/bench/homelab/values-1vcpu.yaml` sets it), so the new single-threaded runtime applies without any chart change.
- **Async OCaml ×2** (`verify-ocaml-async`): no contract defect; the `read_one_chunk_at_a_time` return values are used with the right meaning in both Async versions (identical code in v0.17 and v0.18), no reference to the Reader's buffer outlives the call, the Writer copies the request body synchronously so the two-buffer swap is safe. Three regressions sent back to the fixer: pongs are queued without bound if a client pings and never reads; a frame that will be rejected is first buffered whole and copied (and pins the Reader buffer at that size); header errors now wait for the mask bytes, so some invalid headers get no Close frame on EOF. Test gaps sent back too: nothing tests the batch buffer's bytes, swap or growth; the split test's stand-in never stops mid-chunk; one existing test became vacuous.
- **Bun** (`verify-bun`, which probed the real client against throwaway HTTP/2 peers): **one critical defect**. When a connection to the inference service is cut without a GOAWAY (a replica restart does exactly this), Bun 1.3.13 closes the session but its open streams never emit `close`; the client only releases a stream's slot on that event, so the count leaks, the slot is never picked again, no new connection is opened, and after all slots die every request queues forever holding its 32 KB body (probe: 150 in flight, cut, then 0 of the next 150 reach the server). The fixer's "dropped session" test used Bun's own `session.destroy()`, which does emit the event, so it passed. Also: lost connection reported as `timeout` after 2 s instead of `connection_reset` at once; a reset after headers reported as a non-retryable `parse_error` (the old test for that was deleted and the new code fails it); GOAWAY fails streams the server is still answering; a refusing peer got 3,320 retries of one request in 2 s; no connect timeout; `INFERENCE_HTTP_CLIENTS=0` silently becomes 1; URL path prefix dropped. All sent back to the fixer, with the instruction to use only in-test throwaway peers this time. Chart/compose client count for Bun set to 32, not 8: with a connection-balancing Service, 8 long-lived connections over 3 replicas leave one replica with none about 12% of the time.
- The same skew question applies to the other HTTP/2 servers and predates today: Go runs 4 connections, C++ 128, Java now 64, Rust/Tokio 512. **Go's 4 connections over 3 replicas is the worst case** (at least one replica gets two thirds or more of a connection's share, and a replica with none is possible). To check from the witness ledger before trusting Go's numbers: per-replica request counts in an existing Go attempt.
- Running tally of the check step: 9 diffs checked so far, **3 with a real defect** (Rust/mio missed disconnect; Bun pool leak; OxCaml epoll double retry and uncaught registration failure), 1 with a config problem that would have cancelled the fix (Java clients=4), 5 with only low-severity items. Every one of the fixers had reported a passing gate.

| Scala / Pekko | sbt gate pass, 26 tests (also with `WORKER_THREADS=1`) | 2,000 (1,700–2,400) | 1,300 |

- **Scala**: frames validated and buffered in a stream stage that owns the flush timer (one actor message per flush, not per frame); the framework's per-message sub-streams replaced by a hand-ported message layer that collects fragments into strict messages (about 95 lines ported from pekko-http 1.3.0; 676 → 792 production lines); hand-written JSON; one JDK HttpClient on the Pekko dispatcher; dispatcher and selector count from `WORKER_THREADS`. **Finding from the JDK source: for a cleartext URL the JDK client never speaks HTTP/2 without a 101 upgrade, which our inference server never sends, so Scala has always used HTTP/1.1** with upgrade headers on every request; now pinned to HTTP/1.1 explicitly. That settles the "probable" in the protocol table: HTTP/2 servers are Rust/Tokio, Go, C++, Java, Elixir and now Bun; HTTP/1.1 are Python, the three OCaml servers, Rust/mio and Scala. Open design note for the owner: this row is now "Pekko's transport with our own message layer", not "idiomatic Pekko HTTP"; the largest and riskiest diff of the nine, check agent started.
- **OxCaml epoll repair**: the slot branch of the event handler now takes exactly one of three paths, so the old socket's error bits cannot fail the reconnected one; waiters are served at the end of the timer pass too; a failed registration closes the socket and can no longer escape the loop. Three new tests fail with the old paths restored. 15 server tests + 19 portable tests pass on both compilers against the stand-in epoll. Real Linux epoll still unexercised until the image runs.

### 2026-12-17 16:46 — Observation: Go's inference load is badly skewed across the three replicas

Per-replica witness ledger sizes in existing Go attempts (proportional to requests served):

| Attempt | replica 0 | replica 1 | replica 2 |
|---|---:|---:|---:|
| 1 vCPU, 4,800 (a) | 12.7 MB | 4.7 MB | 0.0 MB |
| 1 vCPU, 4,800 (b) | 0.0 MB | 0.6 MB | 16.8 MB |
| 2 vCPU, 5,900 (a) | 1.4 MB | 10.7 MB | 9.3 MB |
| 2 vCPU, 5,900 (b) | 6.8 MB | 9.3 MB | 5.3 MB |
| 4 vCPU, 12,200 (a) | 9.5 MB | 10.5 MB | 24.3 MB |
| 4 vCPU, 12,200 (b) | 26.9 MB | 10.4 MB | 6.8 MB |

- Cause: 4 long-lived HTTP/2 connections behind a Service that balances per connection. In one 1-vCPU attempt a single replica served 97% of requests.
- How much it matters: less than it looks, because the three replicas are all pinned to the same four CPUs (12–15), so a lopsided split still uses the same cores; what changes is that one process's 4 worker threads and one accept/HTTP-2 connection carry nearly everything. Not shown to move Go's edge; not ruled out either (the unexplained 2-vCPU stall at 6,000 with 1.24 cores is a candidate).
- Cheap test when the cluster is free: Go at its 2-vCPU edge with `INFERENCE_HTTP_CLIENTS=32`, one attempt each side of 6,000. Same check applies to every HTTP/2 server; the ledger sizes are already in every attempt's `bulk.tar.xz`, so the split can be tabulated for all of run10 without new runs.

### 2026-12-17 16:50 — First image batch built on the node; one builder gotcha

- `rust-axum`, `rust-sync`, `python-fastapi-ft315`, `python-fastapi-gil315`, `elixir-phoenix`, `go-nethttp` built natively on `cezar-4090` and pushed as `:review-fixes` in under 2 minutes in total (amd64 manifests verified with `imagetools inspect`). Rootless BuildKit works on the node.
- `cpp23-uwebsockets` failed with "missing input file" for every header. Cause: this builder runs build steps without process isolation (`oci.process-mode: no-sandbox`, required for rootless), so the Bazel server started by the `bazel fetch` step was still alive in the build step and answered with its old view of the filesystem, from before `src/` was copied (the giveaway was "discarding analysis cache" on what should have been a fresh server). Fixed in `docker/cpp23-uwebsockets.Dockerfile` by shutting the server down at the end of the fetch step; harmless on any other builder. General lesson for this builder: any daemon a build step leaves running survives into later steps.
- Cluster conformance (`scripts/bench/homelab/conformance.sh`, now with `GATEWAY_TAG` so only the servers' images move) started for the six built images while the remaining builds run. Functional check only; a cadence-tolerance failure during a build would be re-run before being believed.
- **Async OCaml repair** (16:49): a ping now pauses reading until its pong is flushed (the old back-pressure, with zero cost for binary frames); frames that will be rejected on their header are refused before their payload is buffered; header errors no longer wait for the mask bytes. New tests in both servers: the batch buffer's bytes, swap and growth; stop-mid-chunk through a real Reader; a frame larger than the Reader buffer across several writes; the header-error and oversized-frame cases; the vanished-peer test fails again if the pause is removed. 32 and 23 tests pass. Still unbounded by design (unchanged from before): an unfragmented text `start` frame and the OxCaml server's first fragment can grow the Reader buffer up to the 1 GiB header cap. Images building.
- **Scala** (`verify-scala`, 16:51): no defect on the normal protocol path; the hand-ported message layer matches pekko-http 1.3.0 for close handshakes, ping/pong, bypass and completion, and the materialization order the stage relies on holds in the current implementation (not a documented guarantee). Sent back to the fixer: fragment collection has no size or time bound (HEAD had 5 s); the shared JDK client now does its blocking DNS lookup on the only dispatcher thread (every 30 s when the name cache expires; a slow resolver would freeze the pod); the JSON decode actually runs on the JDK common pool, outside `WORKER_THREADS`, contrary to the fixer's comment and test name; `flush_lateness_ms` no longer includes the stage→actor hop; `gateway_buffer_frames` changed meaning; a quadratic copy when the client stops reading. The row also now depends on `private[http]` internals of pekko-http (pinned exactly; a signature change breaks the build loudly).
- Check tally, all ten diffs: **4 with a real defect** (Rust/mio, Bun, OxCaml epoll, Scala), 1 with a config problem that cancelled the fix (Java), 1 with regressions outside the benchmark path (Async OCaml), 4 with only minor items (Python, Rust/Tokio, C++, Elixir). All ten fixers had reported a passing gate. Two of the four defects (Bun, Scala DNS) would have looked like "the runtime's" behaviour in a measurement.
- **Bun repair** (16:52): the pool was rewritten so each connection owns the set of its in-flight calls and settles them itself when it is retired (on session error, close, GOAWAY, a SETTINGS deadline, or 3 consecutive timeouts); the wait queue is a set that timed-out waiters leave at once; lost connections report `connection_reset` immediately; resends on a refused stream are capped at 2 with a delay; strict integer env parsing; default 32 connections; URL path prefix kept. 57 tests pass; the same test file run against the previous client fails 8 and never exits. The checker's own probes now pass except one case the fixer says Bun cannot distinguish (a reset after a partial body with no content-length shows up as a normal end). Source is now 888 lines (691 before today): the HTTP/2 client costs this row about 200 lines, which the LoC chart must show. Because the first version had a critical defect and this is a rewrite, a second independent check (`verify-bun-2`) is running in parallel with the image build; one rule it is asked about specifically is whether "3 timeouts retire the connection" turns plain overload into resets and a reconnect storm.

### 2026-12-17 16:55 — Conformance on the cluster; budget for the 1-vCPU re-measure

- Cluster conformance, new images only (`GATEWAY_TAG=review-fixes`): **Rust/Tokio, Rust/mio, Go, Elixir, Python GIL, Python free-threaded all pass** (0 failures, no restarts). This is the first run of the Rust/mio disconnect repair on real Linux epoll and of Elixir's custom unmask through a real Bandit socket. Second batch (Java, Bun, stock-OCaml epoll, OCaml 5.4 + Async) running.
- Built so far (`:review-fixes`, amd64, on the node): both Rust, both Python, Elixir, Go, Java, Bun, stock-OCaml epoll, OCaml 5.4 + Async. In progress: C++, OxCaml epoll, OxCaml + Async (compiler from source). Scala waits for its repair.

**Budget, `review-fixes` campaign, 1 vCPU** (`scripts/bench/homelab/review_fixes_campaign.sh one`):
- 13 searches (every server except Go, which has no change since `go-slab`), each starting at its fixer's predicted edge, at most 8 attempts, about 2.5 min per attempt → up to 104 attempts, **about 4.5 hours** worst case, likely 3 (searches that start near the edge end in 5–6 attempts).
- Artifacts: about 0.3 GB per attempt after packing → up to 30 GB; `results/` is at 37 GB, so check free disk before starting and pack as it goes (`--pack all`).
- CPUs: server 0,2; load generator 4–11; inference 12–15. Starts only after the last image build has finished and the build pod is removed. Foreign workload: `llm-lab/vllm` (GPU).
- Order: Rust/mio, C++, Rust/Tokio, OxCaml epoll, stock-OCaml epoll, Bun, OxCaml + Async, Java, OCaml + Async, Scala, Python ft, Python GIL, Elixir.
- Expected to be harness-bounded, so reported as lower bounds: Rust/mio and C++ above about 8,000 (inference at 4 cores serves about 9,100 sessions; the load generator was clean to 8,000 on 8 CPUs).
- 16:58 — Conformance on the cluster now **12 of 12 pass** with the new images: adds Java, Bun (new HTTP/2 client against the real inference service), stock-OCaml epoll, OCaml 5.4 + Async, **C++ (first execution of the changed code, after its first successful link, on Linux)** and **OxCaml epoll (first run of the rewritten event loop on real epoll)**. Remaining: OxCaml + Async (image still building) and Scala (repair in progress; its image will be built on the Mac with `push-local.sh` so no build runs on the node during the measurement).
- Automated security review flagged the unbounded message assembly in the Scala message layer at 16:57 — the same item `verify-scala` raised and the fixer already has; to confirm in the fixer's report.
- **Bun, second check** (`verify-bun-2`, 16:59): the rewrite's core invariants hold (settle exactly once, idempotent identity-guarded retirement, no reconnect spin, no missed wakeup, peer's 200-stream limit used). **One high-severity problem, from a rule I asked for:** "3 consecutive timeouts retire the connection" resets every other in-flight call on that connection. Because flushes are bursty, timeouts arrive together, so under partial overload the client manufactures errors: with a peer answering in 1.5–2.2 s (29% should time out) the probe got 108 ok, 41 `timeout`, 251 `connection_reset` instead of about 286 ok and 114 `timeout`. That would have pulled Bun's measured edge down in exactly the region the benchmark measures, and blamed the runtime. Also: the SETTINGS deadline measures event-loop time (a 1.1 s busy loop during a connection burst reset 300 of 300 healthy calls); a settled call can be resent. Sent back with the rule "a suspect connection is drained, never reset; resets are for real session loss". The Bun image already pushed as `:review-fixes` contains the flawed rule, so **Bun must not be measured until it is rebuilt** (on the Mac, `push-local.sh`); the campaign will be started with Bun excluded.
- Lesson worth keeping for the article: two rounds of independent checking on one 250-line connection pool each found a defect that passes every unit test and would have been read as a property of the runtime. Replacing a runtime's built-in HTTP client with a hand-written one moved the risk from "slow" to "subtly wrong under load".
- **Scala repair** (17:00): message assembly bounded again (binary past 640 bytes handed on at once as oversized → 1003/1002 as before; text capped at 4,096 characters; unfinished message replaced after 5 s, same codes as the old `toStrict`), which also closes the automated security review's finding; the JDK client runs on its own single thread so the per-request host lookup cannot block the dispatcher; JSON decode back on the dispatcher with a test that asserts the thread; `flush_lateness_ms` computed in the actor again; `gateway_buffer_frames` restored; pending batches joined once. 33 tests (also with `WORKER_THREADS=1`); each of six guards was broken on purpose and its test failed. Production code 846 lines (676 at HEAD). Image built on the node, **cluster conformance passes** (13 of 13 new images now).
- **Bun, third pass** (17:03): suspect connections are drained, never reset — the connection leaves its slot at once, its in-flight calls keep their own timers and report `ok` or `timeout`, and it is destroyed when its last stream closes or after one request timeout. A connection is suspect only after three timeouts during which nothing at all was heard on it. The SETTINGS deadline yields one I/O turn before deciding. Probes before → after: slow peer (29% should time out) 146 ok / 46 timeout / 208 reset → **282 ok / 118 timeout / 0 reset**; 1.1 s busy loop during connect 300 of 300 reset → **300 of 300 ok**. 61 tests; 5 of the new ones fail on the previous pool. 932 production lines (691 before today). Image rebuilt on the node over the earlier `:review-fixes` tag.

### 2026-12-17 17:05 — Campaign `review-fixes` started (1 vCPU); gates; line counts

- All 14 images built on the node and **14 of 14 pass cluster conformance** (OxCaml + Async and the rebuilt Bun were the last two). Build pod removed, its kubeconfig deleted; inference on CPUs 12–15; `llm-lab/vllm` untouched. Campaign started 17:05:18, Rust/mio first; the runner's own budget line for it: 8 points, 28 min, 2.6 GB kept. Disk free 65 GB.
- `just python-check` on the final tree (after my `inf_nan_mode` change): ruff, ty and 81 tests pass on 3.15.2t and 3.15.2.
- Line recount (`scripts/loc_count.py`), production lines, before today → now: Python 597 (unchanged scale), Rust/Tokio 644, Elixir 801, Go 802, Scala 676 → **846**, Bun 691 → **932**, Rust/mio 948 (1,421 raw), OxCaml epoll 980 (2,113 raw), Java 1,025, OCaml + Async 1,039 (1,572 raw), C++ 1,303, OxCaml + Async 1,930 (2,470 raw).
- **Counting inconsistency to resolve before the chart is redrawn:** the counter already separates hand-written infrastructure (Rust/mio's HTTP client 473 lines, the OCaml servers' WebSocket/HTTP/event-loop code) from application code. Bun's new HTTP/2 pool (about 250 lines) and Scala's ported message layer (about 125 lines) are the same kind of code but are currently counted as application lines. Either tag them as infrastructure, or the chart will show Bun and Scala as "more code" for doing what Rust/mio and OCaml are not charged for.

### 2026-12-17 17:34 — Rust/mio after the fixes: 11,400 at 1 vCPU (was 7,500)

| load | verdict | added p50 | load generator lag p99 | inference queue p99 |
|---|---|---|---|---|
| 9,000 | pass | 38 ms | 3.2 ms | 0 |
| 10,400 | pass | 50 ms | 4.0 ms | 0 |
| 11,200 | pass | 102 ms | 4.6 ms | 0 |
| 11,400 | pass, pass | 107 ms | 4.1–4.5 ms | 0 |
| 11,500 | fail (newest p50, error rate) | 110 ms | 5.4 ms | 0 |
| 11,600 | fail (newest p50) | 113 ms | 5.1 ms | 0 |
| 12,000 | fail (newest p50) | 124 ms | 5.2 ms | 0 |

- **Confirmed 11,400, first fail 11,500, bounded by the server** (CPU 1.0 of 1.0 core; the failing gate is the server's own added latency). +52% over run10's 7,500. Prediction was 9,000–10,500, so the fixes did more than their author estimated.
- **My harness prediction was wrong, in the useful direction.** I expected the inference simulator (about 9,100 sessions on its 4 cores) and the load generator (clean to 8,000) to cap this. Neither did: inference queue p99 is 0 and service time moved only 87.5 → 89.4 ms; load generator lag p99 stays under 6 ms at 12,000 sessions. So the edge is a server number, not a lower bound, and the harness's demonstrated clean range now reaches 12,000 on this layout.
- Cost: 8 attempts, 28 min, 6.4 GB kept (the runner's estimate was 2.6 GB — the packing estimate is low for large points; disk is at about 58 GB free, enough for the remaining searches at an estimated 29 GB).
- The watch I set on the campaign log missed this event: `cut` at the end of the pipe buffered its output. Replaced with `awk … fflush()`.

### 2026-12-17 17:54 — C++ after the fixes: 8,700 at 1 vCPU (was 8,100)

- 8,400 pass (added p50 83 ms), 8,700 pass twice (99–101 ms), 8,800 fail (newest p50, error rate), 9,000 fail, 9,700 fail (newest and oldest p50). **Confirmed 8,700, first fail 8,800, bounded by the server** (1.0 of 1.0 core, no inference queue, load generator lag p99 3 ms). +7%, inside the predicted 8,400–8,600 plus one step. 6 attempts, 18 min, 3.9 GB kept.
- **Order at the top has flipped:** Rust/mio 11,400 against C++ 8,700 on one core. In run10 it was C++ 8,100 against Rust/mio 7,500. Same harness, same day, same layout, and the harness is clean for both, so this is a real change produced by the review fixes: the Rust server had more avoidable work in it than the C++ one did.
- A shape difference worth a figure: at 8,400–9,000 sessions the C++ server already adds 83–125 ms at the median while Rust/mio adds 38 ms at 9,000. C++ degrades gradually from far below its edge; Rust/mio stays flat and then climbs. Not explained yet (candidates: uWebSockets' per-loop timer granularity, libcurl multi wakeups per transfer).

### 2026-12-17 18:14 — Rust/Tokio after the fixes: 5,300 at 1 vCPU (unchanged)

- 4,700 pass (added p50 58 ms), 5,100 pass (88 ms), 5,300 pass twice (115 ms), 5,400 fail, 5,500 fail (129 ms), 6,500 fail (156 ms). **Confirmed 5,300, first fail 5,400, bounded by the server**; run10 was 5,300. **The prediction (6,300–7,000) was wrong: the fixes bought nothing measurable.** Verified the attempts ran the new image (`rust-axum:review-fixes`, digest `08e5ece2…`) on 1 CPU with no restarts. 7 attempts, 20 min, 2.7 GB kept.
- What that rules out: read-buffer size (128 KiB → 4 KiB) and the multi-thread scheduler on one worker (now the current-thread runtime) were not what holds this server at 5,300. Throttling is near zero (4–6% of periods), so it is a one-core limit inside the process.
- What it leaves: the same workload on the same language costs 2.15× more CPU per session through Tokio + axum + reqwest/hyper than through the hand-written `mio` loop (5,300 against 11,400). Remaining untested suspects, in order: 512 HTTP/2 connections to inference on one core (`INFERENCE_HTTP_CLIENTS=512` in the 1-vCPU overlay; test 16), per-message task wakeups through tungstenite's `Stream` adapter, one timer per session.
- Queued after the main run: Rust/Tokio at 5,300 / 5,600 / 6,000 with `INFERENCE_HTTP_CLIENTS=16`.

### 2026-12-17 18:40 — OxCaml epoll after the fixes: about 9,600 at 1 vCPU (was 4,800), not yet confirmed

- 6,000 pass (added p50 38 ms), 6,900 pass (42), 7,900 pass (48), 9,200 pass (81), 9,500 pass (84), 9,600 pass (88), 9,800 fail (127; newest p50), 10,400 fail (150). The search started 3,600 below the edge and used its 8 attempts climbing, so the runner reports **no confirmed edge** (a confirmation needs a second pass at the top): highest pass 9,600 once, first fail 9,800. **Two more attempts queued after the main run (9,600 again, 9,700).**
- If it confirms, this is +100% over run10 and 60% above the fixer's own estimate (6,000). The harness is clean at every point (inference queue 0, load generator lag p99 ≤ 3.8 ms, server at 1.0 of 1.0 core). A pass here is not just latency: the judge matches every partial against the inference ledger, so the FIFO wait queue, the immediate writes and the 8-byte unmask did not buy speed by dropping or mis-ordering work.
- This moves the single-threaded epoll servers into one group: Rust/mio 11,400, OxCaml epoll about 9,600, C++ 8,700 — a garbage-collected OCaml loop ahead of C++ on one core, and 1.8× the async Rust server. The stock-OCaml build of the same source runs next; that pair says how much of this is the OxCaml compiler.
- 8 attempts, 26 min, 5.0 GB kept. Disk 56 GB free.

### 2026-12-17 19:05 — Stock-OCaml epoll: passes at 9,500, edge not located (search overshot)

- 5,500 pass (added p50 20 ms), 6,300 pass (41), 7,200 pass (44), 9,500 pass (84). Then the search's growing step jumped to **16,500**: one attempt invalid (load generator lag p99 61 ms — outside the harness's clean range) and on the retry **the server was OOM-killed** (4 GiB limit). It came back to 13,000 twice, both invalid for harness lag (p99 13 ms) with every latency gate also failing. Cap reached: **no confirmed edge; highest pass 9,500; the edge is between 9,500 and 13,000.** Queued: 9,600 / 9,800 / 10,000 with `--points`.
- **Stock OCaml 5.4 and OxCaml are indistinguishable so far on this source:** added p50 at 9,500 is 84.4 ms for stock and 83.8 ms for OxCaml; at about 7,000 it is 44 against 42. So the doubling came from the code changes, not from the compiler — and the old 4,800 was a property of the first implementation, not of OCaml.
- Two harness notes. (1) The load generator's clean range on this layout ends between 12,000 (lag p99 5 ms, Rust/mio) and 13,000 (13 ms): the first measured upper limit of the fixed harness on 8 CPUs. (2) Search cost: a prior far below the edge wastes attempts twice — climbing, then overshooting on the doubled step. When a prediction is this uncertain, start with two widely spaced probes instead of the fixer's estimate.
- New defect found by the overshoot: under about 1.7× overload the epoll OCaml server grows past 4 GiB and is killed, where the old code returned errors. That is the "queue instead of error" change from the review (the wait queue is unbounded in time until the 2 s deadline). Not on the measured path at the edge; note for the server's README.

### 2026-12-17 19:21 — Bun after the fixes: 3,900 at 1 vCPU (was 3,400)

- 3,400 pass, 3,700 pass, 3,800 pass, 3,900 pass twice (added p50 17 ms), 4,000 fail. **Confirmed 3,900, first fail 4,000, bounded by the server**; +15%, prediction was 4,000 (3,600–4,400). 6 attempts, 14 min, 1.6 GB kept.
- **The shape of Bun's edge is unlike the others.** Latency never degrades: added p50 is 13 ms at 3,400 and 18 ms at 4,000, against 85–115 ms at the edge for the Rust, C++ and OCaml servers. The failing gate at 4,000 is error rate alone, and the verdict shows one admission failure (a session that never got in) with the server at 0.97 of a core. So Bun's limit is a cliff in accepting connections when the single JS thread is saturated during ramp, not a latency slope. One failed session in 4,000 is over the 1e-5 error gate by design (owner decision: failed sessions count per lost second).
- The new HTTP/2 pool with 32 connections carried 3,900 sessions with no `connection_reset` storm — the third-pass draining rule did its job on the real inference service (first load on it; conformance had only exercised a handful of calls).
- Worth one extra attempt later: 4,000–4,200 with a longer ramp, to see whether the edge is the ramp or steady state. Not queued; it would change the comparability contract for one server.

### 2026-12-17 19:41 — OxCaml + Async after the fixes: 2,500 at 1 vCPU — a regression (was 3,100)

| load | verdict | server CPU | added p50 | note |
|---|---|---|---|---|
| 2,200 | pass | 0.61 | 11 ms | |
| 2,400 | pass | 0.69 | 11 ms | |
| 2,500 | pass, pass | | | confirmed |
| 2,600 | fail (error rate) | 0.75 | 12 ms | 1 of 2,600 sessions never admitted; 45 unserved opportunities; every latency gate passes |
| 3,100 | fail (newest p50 287 ms) | 1.0 | 199 ms | no errors |
| 3,600 | fail | 1.0 | 221 ms | |
| 4,200 | fail | 1.0 | 322 ms | |

- **Confirmed 2,500, first fail 2,600** (runner's attribution: unclear, because the first fail is an admission failure, not a latency gate). Prediction was 4,200. **The review change made this server worse**: run10 passed 3,100; the new code is saturated there.
- Two separate problems. (A) CPU is 0.29 millicores per session and flat latency up to 2,600, then the core is full and latency is +200 ms at 3,100, where a straight line says 3,450. Something in the new read path costs more per session as load rises, or a per-cycle budget in the Async scheduler is being hit. (B) One connection in 2,600 never completed its handshake while the server had a quarter of a core idle — the same single-admission-failure signature that set Bun's edge at 4,000. Either the new handshake path drops a connection occasionally, or the harness does; two servers with different stacks showing it argues for looking at the load generator's connect path too.
- Action: independent read-only diagnosis started (`diag-oxcaml-async`, Opus 5.5 medium), given the measurements and the diff, not a hypothesis. The stock-OCaml + Async server has the same change and runs after Java; if it regresses the same way, both get the same repair or the change is reverted for both.
- This is the first measured case today of a fix that every reader (fixer, checker, me) expected to help and that hurt. It is also the answer to "why re-measure after review": measured against predicted change so far: Rust/mio +52% (predicted +20 to +40%), OxCaml epoll about +100% (+25%), C++ +7% (+4 to +6%), Bun +15% (+18%), Rust/Tokio 0% (+19 to +32%), OxCaml + Async −19% (+35%).

### 2026-12-17 19:50 — A single connect timeout is deciding edges; diagnosis of the Async regression

**Harness finding.** Every error-rate failure in this campaign so far is exactly one session that timed out connecting (`connect_timeout=1`, 45 unserved opportunities), on four unrelated servers:

| attempt | other failing gates | server CPU | edge decided by it? |
|---|---|---|---|
| Rust/mio 11,500 | newest p50 | 1.0 | no |
| C++ 8,800 | newest p50 | 1.0 | no |
| Bun 4,000 | none | 0.97 | **yes** |
| OxCaml + Async 2,600 | none | 0.75 | **yes** |

- 4 of 54 attempts, always exactly one session, never two. With a 5 s connect timeout a client SYN has to be lost twice in a row (retransmits at 1 s and 3 s), or the upgrade has to stall — on a server with a quarter of a core idle in the OxCaml case. Four different accept paths (mio, uSockets, Bun, Async) make a server-side cause unlikely; the shared parts are the kernel on the node (listen queue, conntrack, kube-proxy) and the load generator's connect path.
- Consequence for today's numbers: Bun's 3,900 and OxCaml + Async's 2,500 are set by this event alone and are **provisional**. OxCaml + Async is still capped below 3,100 by latency whatever the repeats say.
- The gate itself is the owner's decision (a failed session counts per lost second) and is not being changed. What needs deciding later is whether a lone connect timeout with every other gate passing is a retry (like an invalid attempt) rather than a fail. Evidence first: repeats queued — Bun 4,000 / 4,100 / 4,200 and OxCaml + Async 2,600 / 2,800.
- Not checked yet: `TcpExtListenDrops` / `ListenOverflows` in the server pod, `conntrack -S` on the node, and whether the timeout is in TCP connect or in the upgrade (the recorder logs only the count).

**Async regression diagnosis** (`diag-oxcaml-async`, read-only): no load-dependent work found in the new parser; it does about 2 scheduler jobs per readiness where the old path did about 23 per frame. Three candidates, none proven: (1) the 3,100 baseline is from run10, a different day — needs a same-day control on the old image; my three points give a marginal 0.35–0.40 millicores per session, which fills the core near 3,300 without any knee; (2) Async's 500-jobs-per-cycle and 256-events-per-wait defaults: once a wait returns a full batch, read jobs spill to the next cycle and the socket is removed from and re-added to epoll, which costs syscalls exactly when the server is nearly full — testable with `ASYNC_CONFIG='((max_num_jobs_per_priority_per_cycle 100000)(epoll_max_ready_events 1024))'`, no code change; (3) 80 KB of frame buffer per session allocated in the major heap. The handshake code is not in the diff at all, which fits the connect timeout being a harness-side event.

**Budget, follow-ups chained behind stage one** (about 25 min, 9 attempts, about 2 GB): OxCaml epoll 9,600 / 9,700 (confirm); Bun 4,000 / 4,100 / 4,200 (repeat); OxCaml + Async new image 2,600 / 2,800 (repeat); OxCaml + Async **old image** 2,600 / 3,100 (same-day control). After the stock-OCaml session's search: the `ASYNC_CONFIG` A/B and Rust/Tokio with 16 connections (both need a variant key in `sweep.py`).

### 2026-12-17 20:00 — Java after the fixes: 3,400 at 1 vCPU (was 3,300)

| load | verdict | sessions closed by server | added p50 |
|---|---|---|---|
| 3,400 | pass, pass | 0 | 16–24 ms |
| 3,500 | pass, then fail | 0, then 186 | 42, then 92 ms |
| 3,600 | fail | 335 | 353 ms |
| 3,800 | fail | 2,772 | 147 ms |
| 4,000 | fail | 317 (+64 connect timeouts) | 416 ms |

- **Confirmed 3,400, borderline 3,500 (one pass, one fail), first fail 3,600**; +3% against a predicted +6% (3,500). 7 attempts, 16 min, 1.6 GB kept.
- Java's edge is a cliff, not a slope: at 3,400 it adds 16–24 ms and loses nothing; one step up it starts closing sessions (its backlog rule), and at 3,800 it closed 2,772 of 3,800. The two attempts at 3,500 landing on opposite sides is the bistability the JVM showed in run9 and run10: nothing in today's changes (connection cache, 64 clients, frame buffer) moved it. The collector is still the untested suspect; the GC log is now on stdout for the planned A/B (ParallelGC with one thread, SerialGC, ZGC as control).
- **One-in-flight rule broken under overload, once.** At 3,800 the inference witness saw 282 pairs of overlapping requests from the same session (0 at every other load, including 4,000). The harness caught it and the attempt is a fail anyway, but it is a real defect in the new code path: most likely a session whose request timed out or whose socket was closed starting its next request before the previous one finished on the inference side. Not on the passing path; to hand to a fixer with the attempt directory (`javahelidonnima-1vcpu-3800-…`).
- `thr` is 0.45–1.0 at every Java point (throttled in most periods even when passing): the JVM's extra threads (GC, JIT) compete for the one CPU's quota — worth a line in the write-up as a property of the runtime on a 1-CPU limit.

### 2026-12-17 20:12 — The lone connect timeouts are almost certainly DNS, not the servers

- Per-session records (`sessions.jsonl`) of the four attempts with `connect_timeout=1`: the failed session started mid-ramp (9 s, 14 s, 22 s, 26 s into a 31 s ramp), and among the sessions that did connect, **connect time is p50 5 ms, p99 10–104 ms, max 101–173 ms — nobody took 1 s or 3 s.** A lost SYN is retried after 1 s, so SYN loss or a full accept queue would leave a visible population around 1,000 ms for every session that needed two retries. There is none: sessions either connect in under 200 ms or not within 5 s.
- That two-valued pattern is the signature of a resolver timeout. The recorder calls `connect_async(url)` with the Service's DNS name for **every session** (`loadgen/rust/src/record/session.rs:544`), which is a `getaddrinfo` per session through CoreDNS; the image is Debian glibc, whose resolver sends A and AAAA together and retries after **5 s** — the well-known Kubernetes conntrack race on paired UDP queries — and 5 s is exactly the recorder's connect timeout. The rate seen is 4 events in about 330,000 sessions (each session is several queries: A and AAAA across the pod's search domains).
- Status: strong inference, not yet proven. The proof is the experiment: with the name resolved once, the event should disappear.
- **Change (harness, opt-in):** `cluster_attempt.py --connect-by-ip` reads the Service's ClusterIP and gives the recorder `ws://<ip>:<port>/ws/stt`; the URL is recorded in each attempt's `cluster.json`, so which attempts used it is auditable. 59 runner tests pass. Stage one continues unchanged on the DNS name (not edited while running); **all follow-ups use the IP.** If one of the remaining stage-one edges is decided by a lone connect timeout it gets a repeat by IP.
- Proper fix later, in the load generator: resolve once at startup and connect each session to the address. That also removes thousands of blocking lookups and their CoreDNS load from every ramp — CoreDNS is a shared cluster component, so the harness was leaning on a foreign workload during every attempt.
- For the write-up: the error gate (one lost session fails an attempt) was right to be strict — it is what surfaced this — but a strict gate makes the harness's own failure rate part of every edge. A 7% per-attempt artefact rate is the kind of thing that only shows when the same odd failure appears on four unrelated servers.

### 2026-12-17 20:15 — OCaml 5.4 + Async after the fixes: 2,600 at 1 vCPU (unchanged)

- 2,600 pass twice (server CPU 0.86, added p50 17 ms), 2,700 fail, 2,800 fail (CPU 1.0, added 185 ms), 3,000 fail (203 ms), 3,500 fail (237 ms). **Confirmed 2,600, first fail 2,700, bounded by the server**; run10 was 2,600; prediction was 3,500. 6 attempts, 13 min, 1.3 GB kept. No connect timeouts in this search.
- Same shape as the OxCaml build of this code: flat latency (17 ms) with spare CPU, then within 100–200 sessions a full core and +185 ms. Ordinary CPU exhaustion gives a slope; this is a step. It supports candidate (2) of the diagnosis (Async's per-cycle job and event limits) over candidate (1) (baseline drift), at least for where the knee sits.
- Reading both Async servers together: the review change neither helped (5.4: 2,600 → 2,600) nor clearly hurt (OxCaml: 3,100 → 2,500 provisional, one lone connect timeout at 2,600 and saturated at 3,100; same-day control pending). The new parser does a tenth of the scheduler work per frame and capacity did not move, so the per-frame parser was never the limit on these two servers.

### 2026-12-17 20:27 — Scala/Pekko after the fixes: 2,000 at 1 vCPU (was 1,300)

- 2,000 pass twice (added p50 30–33 ms), 2,100 fail (95 connect timeouts), 2,200 fail (40), 2,300 fail (71). **Confirmed 2,000, first fail 2,100, bounded by the server**; +54%, and exactly the predicted 2,000. 5 attempts, 10 min, 0.8 GB kept.
- The failure mode is admission, and here it is real, not the DNS artefact: dozens of sessions per attempt fail to connect (not one), latency for the admitted sessions is still fine (41–52 ms added), and the pod is throttled in every period (`thr` 1.0) — the JVM's own threads (collector, JIT, the client's selector and the new `inference-http` thread) spend the one CPU's quota, and the accept path loses. So Scala's edge at 1 vCPU is "cannot accept the ramp", which a longer ramp or a second core would move. Its 2-vCPU number is the more meaningful one.
- Useful contrast for telling the two connect-timeout causes apart: the harness artefact is always exactly 1 session with spare server CPU; a server that cannot accept loses tens of sessions with the quota exhausted.

### 2026-12-17 20:39 — Python 3.15t (free-threaded) after the fixes: 1,700 at 1 vCPU (was 1,450)

- 1,550 pass (added p50 82 ms), 1,700 pass twice (107 ms), 1,750 fail (134 ms; newest p50), 1,800 fail (192 ms). **Confirmed 1,700, first fail 1,750, bounded by the server**; +17% against a predicted +7% (1,550). 5 attempts, 12 min, 0.6 GB kept. No connect timeouts.
- An ordinary slope (82 → 107 → 134 → 192 ms), i.e. plain CPU exhaustion on one core — the opposite of the step the Async OCaml servers show.

### 2026-12-17 20:54 — Python 3.15 (GIL) after the fixes: 1,700 at 1 vCPU (was 1,400)

- **Confirmed 1,700, first fail 1,750, bounded by the server**; +21% against a predicted +7% (1,500). 6 attempts, 14 min, 0.8 GB kept.
- **Identical to the free-threaded build on one core** (both 1,700 / 1,750). In run10 the free-threaded build led by 50 (1,450 against 1,400), one search step; that gap is gone. On one core, with one event loop, the GIL costs nothing measurable and free-threading buys nothing — as it should be. The difference between the builds can only show at 2 and 4 vCPU.

### 2026-12-17 21:11 — Elixir after the fixes: 1,700 at 1 vCPU (was 1,300); stage one complete

- Elixir: 1,450 pass (CPU 0.79, added p50 12 ms), 1,650 pass (0.91, 13 ms), 1,700 pass twice (0.95–0.96, 18–19 ms), 1,750 fail (1.0, 166 ms), 1,800 fail (184 ms), 1,900 fail (204 ms). **Confirmed 1,700, first fail 1,750, bounded by the server**; +31% against a predicted +12% (1,450). 7 attempts, 17 min, 0.9 GB kept.
- Elixir's edge is a step like the Async OCaml servers': 19 ms at 1,700, 166 ms at 1,750. Up to the last 50 sessions it is the lowest-latency server of the slow group. BEAM scheduler behaviour at 100% of one core (run queue grows, every process waits a full round) is the likely mechanism; not investigated.

**Stage one (1 vCPU, review-fixes images), 17:05–21:11, 4 h 06 min, 87 attempts, 32 GB kept:**

| Server | run10 | after fixes | change | predicted | status |
|---|---|---|---|---|---|
| Rust/mio (epoll) | 7,500 | **11,400** | +52% | 9,000–10,500 | confirmed |
| OxCaml epoll | 4,800 | **about 9,600** | +100% | 6,000 | one pass at 9,600; confirming |
| OCaml 5.4 epoll (same source) | — | **≥ 9,500** | — | — | edge 9,500–13,000; other session searching |
| C++ uWebSockets | 8,100 | **8,700** | +7% | 8,400–8,600 | confirmed |
| Rust/Tokio | 5,300 | **5,300** | 0% | 6,300–7,000 | confirmed |
| Bun | 3,400 | **3,900** | +15% | 4,000 | provisional (first fail was a lone connect timeout) |
| Java/Helidon | 3,300 | **3,400** | +3% | 3,500 | confirmed; 3,500 borderline |
| OCaml 5.4 + Async | 2,600 | **2,600** | 0% | 3,500 | confirmed |
| OxCaml + Async | 3,100 | **2,500** | −19% | 4,200 | provisional (lone connect timeout at 2,600; saturated at 3,100); control pending |
| Scala/Pekko | 1,300 | **2,000** | +54% | 2,000 | confirmed |
| Python 3.15t | 1,450 | **1,700** | +17% | 1,550 | confirmed |
| Python 3.15 (GIL) | 1,400 | **1,700** | +21% | 1,500 | confirmed |
| Elixir/Phoenix | 1,300 | **1,700** | +31% | 1,450 | confirmed |
| Go (measured earlier today, `go-slab`) | 3,200 | **4,800** | +50% | — | confirmed |

- Predictions: 12 made; 3 inside the stated range (Bun, Java, Scala), 6 low — the fix did more than estimated (Rust/mio, OxCaml epoll, C++ by one step, both Pythons, Elixir), 3 high — no gain at all (Rust/Tokio, both Async OCaml servers). A gain was predicted for all 12 and found for 9. Reviewers reading code can say *what* is wasteful but not *how much it costs*.
- The ranking changed in ways no single prediction said: Rust/mio past C++; OCaml on a hand-written epoll loop past C++ and 1.8× async Rust; Go (4,800) past Bun (3,900); Elixir, both Pythons level at 1,700; Scala from last to above them.

### 2026-12-17 21:18 — OxCaml epoll confirmed at 9,600 (was 4,800)

- Follow-up by service IP: 9,600 pass (added p50 84 ms), 9,700 pass (85 ms). With stage one: **9,600 passed twice → confirmed 9,600; 9,700 passed once; first fail 9,800.** +100% over run10. The first two attempts with `--connect-by-ip` ran clean (`cluster.json` records `ws://10.43.245.158:9200/ws/stt`).

### 2026-12-17 21:27 — Bun repeat by IP: 4,000 / 4,100 / 4,200 all pass — the 3,900 edge was the harness

- Same image, same layout, the only change is the load generator connecting to the Service IP: **4,000 pass, 4,100 pass, 4,200 pass**, zero failed sessions, added p50 18 → 19 → 22 ms, server CPU 0.97 → 0.99. Stage one had failed 4,000 on one connect timeout.
- So Bun's stage-one edge (3,900) was set by the DNS artefact, and its real edge is above 4,200 and not yet located. Queued by IP: 4,300 / 4,400 / 4,500 / 4,600 / 4,800.
- With the OxCaml epoll confirm that is 5 of 5 attempts by IP with no connect timeout, against 4 of 87 by name. Not proof yet at that rate (expected 0.2 events in 5), but the Bun result is direct: the attempt that failed by name passes by IP, with room to spare.
- Also queued (one-setting checks, by IP): OxCaml + Async and OCaml 5.4 + Async with Async's per-cycle limits raised (`ASYNC_CONFIG`, variant keys `ocamlOxcamlAsyncCfg`, `ocamlWebsocketAsyncCfg`), and Rust/Tokio with 16 inference connections (`rustClients16`). `sweep.py` got the three variant keys between runs; doctest and `helm template` confirm the env renders.

### 2026-12-17 21:32 — OxCaml + Async repeat by IP: 2,600 and 2,800 pass — the 2,500 edge was also the harness

- New image, by IP: **2,600 pass** (CPU 0.76, added p50 12 ms), **2,800 pass** (CPU 0.89, 20 ms). Stage one had failed 2,600 on one connect timeout. So the new code's edge is between 2,800 and 3,100 (saturated there, +199 ms), not 2,500. Second edge of two that the DNS artefact had set; both moved up once it was removed.
- Whether that is a regression from run10's 3,100 depends on the same-day control on the old image, running now (2,600 and 3,100).

### 2026-12-17 21:37 — OxCaml + Async same-day control: the old image still passes 3,100; the regression is real but only at the edge

| load | old image (run10 code) | new image (review fixes) |
|---|---|---|
| 2,600 | pass — CPU 1.00, added p50 **69 ms** | pass — CPU 0.76, added p50 **12 ms** |
| 2,800 | — | pass — CPU 0.89, 20 ms |
| 3,100 | **pass** — CPU 1.00, 91 ms | **fail** — CPU 1.00, 199 ms |

- Baseline drift is ruled out: on the same day and layout the old image passes 3,100 and the new one does not.
- But the two versions fail differently, and that is the finding. The old code is already at a full core at 2,600 and degrades gently (69 → 91 ms over 500 sessions). The new code is far cheaper below saturation (a quarter of a core idle and 12 ms at 2,600 — better for every user at that load) and then collapses: +180 ms within 300 sessions. **Under this benchmark's gate (newest p50 ≤ 200 ms) the less efficient version scores higher**, because the gate rewards how a server behaves in the last few percent before saturation, not how much work it does per session.
- Mechanism not established. The old path paid a scheduler job per frame, which interleaved reads fairly with timers and writers; the new path drains a whole chunk per readiness, so when the core fills, flush timers and writers may wait behind read work. That is the same family as the Async per-cycle-limit candidate; the `ASYNC_CONFIG` check is queued for both Async servers.
- For the write-up: a second case (after Java and Bun) where a single capacity number hides the shape. "Sessions per vCPU at the SLO" and "CPU per session at 80% load" would rank these two versions in opposite orders.

### 2026-12-17 21:52 — Bun by IP passes every point to 4,800; its edge is still not located

- 4,300 pass (added p50 25 ms), 4,400 (27), 4,500 (29), 4,600 (30), 4,800 (33); zero failed sessions at every point; the server is at 1.0 core from 4,300 up and throttled in 30–54% of periods, yet latency rises only 1–2 ms per 100 sessions.
- So Bun is at least **4,800** on one core (run10: 3,400; stage one by name: 3,900) — level with Go — and the stage-one number understated it by at least 23% purely through the load generator's DNS lookups. A search from 5,200 by IP is queued (`review-fixes-edge3`).
- Why Bun was the server most exposed to the artefact: its latency never approaches the gate, so nothing else fails first; every other server hits a latency gate near its edge and masks a one-session error.
- Implication for the earlier runs: any run10 edge whose first fail was `gate_error_rate` alone with one failed session is suspect in the same way. To check in the run10 verdicts before the charts are redrawn (cheap: read the result files, no cluster time).
- Checked at 21:55, all 402 recorded attempts across every v2 campaign: a fail caused by exactly one unadmitted session and nothing else occurs **three times** — the two from today (Bun 4,000, OxCaml + Async 2,600) and `amdahl4-edges/scalapekko-4vcpu-3000`, which set Scala's 4-vCPU edge at 2,900. **No run10 edge (178 attempts) was decided this way**, so the published run10 numbers stand; Scala's 4-vCPU 2,900 is suspect, and moot because its code has changed and it will be re-measured by IP.

### 2026-12-17 22:00 — Async's per-cycle limits were the cliff: OxCaml + Async passes 3,500 with them raised

Same new image, one environment variable (`ASYNC_CONFIG='((max_num_jobs_per_priority_per_cycle 100000)(epoll_max_ready_events 1024))'`), by IP:

| load | default Async limits (500 jobs, 256 events) | limits raised |
|---|---|---|
| 2,600 | pass — CPU 0.76, added p50 12 ms | pass — CPU 0.75, 11 ms |
| 3,100 | **fail** — CPU 1.00, 199 ms | **pass** — CPU 0.95, 20 ms |
| 3,500 | fail — CPU 1.00, 221 ms (at 3,600) | **pass** — CPU 1.00, 33 ms |

- **Explained by intervention.** The diagnosis's candidate (2) is right: once an epoll wait returns a full batch, read jobs spill past the 500-job cycle limit, sockets get removed from and re-added to the epoll set, and the extra syscalls fill the core — CPU at 3,100 drops from 1.00 to 0.95 and latency from 199 to 20 ms with nothing but the limits raised. Below the knee (2,600) the setting changes nothing, as predicted.
- So the review change was a real improvement that the runtime's default scheduler settings hid: new code + raised limits passes 3,500 at 33 ms where the old code was at 91 ms by 3,100. The edge is now above 3,500 and not located; a search from 3,900 is queued (`review-fixes-edge3/ocamlOxcamlAsyncCfg`).
- Recommendation (not applied to the chart yet): make this `ASYNC_CONFIG` the deployed setting for both Async servers, the same way `JAVA_OPTS` and `GOMAXPROCS` are deployment settings for theirs, and state it in the server's notes. It is one line of runtime configuration, no code.
- Article material: a roughly tenfold cut in scheduler jobs per frame (about 23 per frame to 2 per readiness, by reading the source, not measured) produced no gain and an apparent regression until a default from the runtime's configuration was changed. The reviewer who predicted 4,200 was right about the code and could not have known about the default from reading the server.

### 2026-12-17 22:05 — Same effect on OCaml 5.4 + Async: passes 3,200 with the Async limits raised (was 2,600)

- Limits raised, by IP: 2,800 pass (CPU 0.89, added p50 12 ms; default limits: fail, 185 ms), 3,200 pass (CPU 0.99, 26 ms; default limits failed from 2,700). Reproduced on the second Async server with a different compiler, so the mechanism is Async's, not OxCaml's. Edge above 3,200, not located; search from 3,500 queued (`review-fixes-edge3/ocamlWebsocketAsyncCfg`).

### 2026-12-17 22:14 — Rust/Tokio: 512 inference connections were costing it; with 16 it passes 6,000

Same new image, one setting (`INFERENCE_HTTP_CLIENTS` 512 → 16), by IP:

| load | 512 connections (stage one) | 16 connections |
|---|---|---|
| 5,300 | pass — added p50 115 ms | pass — **67 ms** |
| 5,500 / 5,600 | fail at 5,500 — 129 ms | pass at 5,600 — 89 ms |
| 6,000 | (fail at 6,500 — 156 ms) | pass — 110 ms |

- 48 ms less added latency at the same load, and the edge moves from 5,300 to at least 6,000 (+13%), into the range the fixer predicted (6,300–7,000) for the code changes. At 6,000 it is 3 ms under the gate, so the edge is close: search from 6,100 queued, plus two points with 4 connections (variant `rustClients4`) to see whether fewer is better still.
- 512 was a setting carried over from an earlier tuning round on the old harness (one HTTP/2 connection per ~10 sessions). On one core, 512 hyper connection tasks, each with its own flow-control and keep-alive state, cost more than they save; 16 connections × 200 streams is 6 times the concurrency this load needs (about 520 requests in flight at 6,000 sessions).
- Second measured result tonight of the same kind (Async's cycle limits, and this): **a deployment setting, not code, was holding a server several hundred sessions or more below what the same binary does.** Reading the server's code could not show either. (Java's 4-client chart override, caught by a checker before measuring, was a third of the same family.)

### 2026-12-17 22:32 — Bun confirmed at 5,900 on one core (run10: 3,400)

- By IP: 5,200 pass (added p50 40 ms), 5,600 (49), 5,800 (62), 5,900 pass twice (68–72), 6,000 fail (109 ms; newest p95 and oldest p50). **Confirmed 5,900, first fail 6,000, bounded by the server**, latency-bounded this time with zero failed sessions at every point including the fail. +74% over run10; the fixer predicted 4,000.
- Decomposition of the 3,400 → 5,900: the HTTP/2 pool (replacing `fetch` over HTTP/1.1) is the code change; the first search's 3,900 was the DNS artefact, which hid 2,000 sessions of it. Without the repeat by IP this would have been reported as "+15%, as predicted".
- Bun (5,900) is now ahead of Go (4,800) and level with Rust/Tokio at its best setting so far (≥ 6,000) — a single JS thread with a hand-written HTTP/2 pool against Tokio + hyper.

### 2026-12-17 22:37 — Budget: Rust/Tokio connection follow-ups and stage two (2 vCPU)

- Starts after my queued searches (both Async servers with raised limits, to about 23:15) **and after the stock-OCaml session's edge search** (waits for its result file, at most 75 min). Unattended, sequential, resumable, all by IP.
- Rust/Tokio: search with 16 connections from 6,100 (≤ 6 attempts) and two points with 4 connections (6,000, 6,400): about 20 min, 3 GB.
- Stage two (`review_fixes_campaign.sh two`), 8 searches at 2 vCPU on the standard layout (server CPUs 0,2), ≤ 8 attempts each, slow servers first: Elixir 3,100, Python 3.15t 2,900, Python GIL 2,800, Scala 3,100, Java 5,800, Rust/Tokio 8,500 (chart setting, 512 connections — to be repeated at 16 if stage one's finding holds), Rust/mio 12,000, C++ 12,000. About 64 attempts, **2.5–3 hours**, about 25 GB (disk: 50 GB free now; the two top servers are 5–6 GB each). Ends about 03:00.
- Expected harness-bounded: Rust/mio and C++ at 2 vCPU (load generator clean to 12,000, not 13,000). Those will be reported as lower bounds.
- Not in this stage: single-threaded servers (Bun, the four OCaml servers) have no 2-vCPU shape; Go was done earlier today (5,900).

### 2026-12-17 22:55 — OxCaml + Async with raised Async limits: passes 6,500, fails 6,600 (run10: 3,100)

- By IP, limits raised: 3,900 pass (added p50 44 ms), 4,500 (55), 5,200 (68), 6,000 (89), 6,400 (99), **6,500 pass (109)**, 6,600 fail (127, newest p50 only), 6,900 fail (174). Zero failed sessions at every point. The search used its 8 attempts before repeating 6,500, so: **6,500 passed once, first fail 6,600, not yet confirmed** (one repeat at 6,500 owed).
- Same binary, three results: default limits 2,800–3,100; limits raised 6,500. Against run10's 3,100 that is **2.1×**, and above the fixer's prediction (4,200) by 55%. The review's parser change was worth more than anyone predicted, and all of it was invisible behind two runtime defaults (500 jobs per cycle, 256 epoll events per wait).
- Shape changed too: no cliff. Added latency climbs steadily (44 → 109 ms from 3,900 to 6,500) the way the epoll servers do, instead of stepping 17 → 200 ms in 300 sessions.
- Ranking consequence if this holds: Jane Street Async on OxCaml (6,500) is above Bun (5,900), Rust/Tokio (≥ 6,000 at its best setting so far) is level with it, and the gap to the hand-written OCaml epoll loop (9,600) shrinks from 3.1× to 1.5×. The "framework costs 3× over a hand loop" reading from run10 was mostly the default scheduler limits.
- The stock-OCaml + Async search (from 3,500, limits raised) is running; 3,500 is now clearly too low a starting point, so it may use its attempts climbing.

### 2026-12-17 23:18 — OCaml 5.4 + Async with raised Async limits: passes 5,900, fails 6,000 (run10 and stage one: 2,600)

- By IP, limits raised: 3,500 pass (added p50 43 ms), 4,000 (54), 4,600 (62), 5,400 (84), 5,800 (91), **5,900 pass (101)**, 6,000 fail (112, newest p50 only), 6,100 fail (141). Zero failed sessions throughout. **5,900 passed once, first fail 6,000, not yet confirmed** (one repeat owed, queued after stage two together with OxCaml + Async at 6,500).
- 2.3× the same binary on default limits. Both Async servers now agree: same mechanism, same shape (steady climb, no cliff), and OxCaml is about 10% ahead of stock OCaml 5.4 on the Async stack (6,500 vs 5,900) where the two compilers were level on the epoll loop.
- Handoff check: at 23:17:08 my queue wrote "followups-6 finished"; by 23:18 the other session's `ocamlEpoll --prior 9700 --campaign review-fixes-edge` search was the only search process, and my chain logged "waiting for the stock-OCaml session's search". No overlap.

#### 1-vCPU standing after tonight's follow-ups (sessions; run10 in brackets)

| server | edge | status |
|---|---|---|
| Rust / mio (epoll) | 11,400 (7,500) | confirmed |
| OxCaml epoll | 9,600 (4,800) | confirmed |
| OCaml 5.4 epoll | ≥ 9,500 (new) | search running (other session) |
| C++ uWebSockets | 8,700 (8,100) | confirmed |
| OxCaml + Async, limits raised | 6,500 (3,100) | passed once |
| Rust / Tokio, 16 connections | ≥ 6,000 (5,300) | search queued |
| Bun | 5,900 (3,400) | confirmed |
| OCaml 5.4 + Async, limits raised | 5,900 (2,600) | passed once |
| Go | 4,800 (3,200) | confirmed earlier today, by name |
| Java / Helidon | 3,400 (3,300) | confirmed, by name |
| Scala / Pekko | 2,000 (1,300) | confirmed, by name |
| Python 3.15t / GIL, Elixir | 1,700 (1,450 / 1,400 / 1,300) | confirmed, by name |

Spread first to last: 6.7× (run10: 6.2×). Median server: 5,900 (run10: 3,200, of 13).

### 2026-12-17 23:40 — Stock OCaml 5.4 epoll confirmed at 9,700 (other session's search; verified from its result file)

- `review-fixes-edge/ocamlEpoll`, by IP, 23:17–23:38, alone on the cluster: 9,700 pass twice (added p50 105 and 87 ms), 9,800 fail (136), 10,000 / 10,400 / 11,200 fail (171–181), all on the latency medians with the server at one full core; loadgen lag 3.2–3.9 ms. **Confirmed 9,700, first fail 9,800, bounded by the server.**
- Against OxCaml on the same source (confirmed 9,600; 9,700 passed once; 9,800 failed): the same edge. The two 9,700 passes differ by 18 ms, more than the difference between the builds, so **the compiler makes no measurable difference on the hand-written epoll loop**; on the Async stack OxCaml is about 10% ahead (6,500 vs 5,900, both single passes).
- My chain picked up at 23:38:34 (Rust/Tokio with 16 connections from 6,100), four minutes after the other search's last attempt and after its result file existed. No overlap.

### 2026-12-17 23:57 — Rust/Tokio with 16 inference connections: confirmed 6,100, first fail 6,200 (512 connections: 5,300)

- By IP: 6,100 pass twice (added p50 112 ms both times), 6,200 fail (119), 6,400 fail (117), 6,600 (122), 7,000 (144). **Confirmed 6,100, first fail 6,200, bounded by the server.** +15% from one setting; still just under the fixer's predicted range (6,300–7,000).
- The edge is where added p50 crosses about 113 ms (87 ms inference + 113 = the 200 ms gate), and the curve here is flat: 6,100 → 6,600 moves it only 112 → 122 ms. So this edge is sensitive to small shifts — a few ms of fixed cost is worth hundreds of sessions. The 4-connection points (running next) test whether there is more of that to take.
- Noted, not chased: Rust/Tokio carries 67 ms of added latency already at 5,300 where OxCaml + Async carries about 70 ms at 5,200 and Bun 40 ms. Tokio's single-worker runtime is paying a fixed latency the two single-threaded loops do not; that is what keeps a compiled, non-GC server level with a JS runtime here.

### 2026-12-18 00:03 — Rust/Tokio with 4 inference connections collapses; 16 stays the setting. Stage two started.

- 4 connections, by IP: 6,000 fail with added p50 **1,045 ms** (every latency gate), 6,400 fail worse (plus the error gate). With 16 connections the same loads add 110–117 ms. So the optimum is interior: 512 connections cost about 800 sessions against 16, and 4 are too few. Where the second of delay sits is only partly located: the simulator's queue stayed at 0 and its service time at 87 ms, so the wait is on the server under test's side of the connection (its HTTP/2 client), not in the simulator. Which limit it hits — concurrent streams (about 130 per connection needed at 6,000) or the connection flow-control window (about 48 MB/s of request bodies per connection) — was not checked. Not searched further; 16 is the setting to use, and 8/32 would be the next points if anyone wants the exact optimum.
- Stage two (2 vCPU, by IP) started at 00:02:51 with Elixir from 3,100. Note for reading its Rust/Tokio row: stage two runs the chart setting (512 connections), so that row needs a 16-connection repeat before it is used.

### 2026-12-18 00:19 — Stage two: Elixir at 2 vCPU confirmed 2,900 (run10: 2,400)

- By IP: 2,600 pass (CPU 1.64, added p50 19 ms), 2,800 (1.83, 27), 2,900 pass twice (1.91–1.93, 34–47), 3,000 fail (1.99, 123), 3,100 fail (plus one failed session). **Confirmed 2,900, first fail 3,000**; +21% over run10's 2,400.
- Scaling 1 → 2 vCPU: 1,700 → 2,900 = **1.71×** (run10: 1,300 → 2,400 = 1.85×). The fixes helped the one-core case more (+31%) than the two-core case (+21%). Same step shape as at one core: 47 ms at 2,900, 123 ms at 3,000.
- run10 2-vCPU edges for the rest of this stage, for reference: Python 3.15t 2,500, Python GIL 2,300, Scala 2,000, Java 5,600, Rust/Tokio 8,500, Rust/mio 8,900, C++ 12,200.

### 2026-12-18 00:24 — Budget: Rust/Tokio at 2 vCPU with 16 connections (added to the end of the queue)

- Owner asked at 00:22 to keep going and run the 2-vCPU searches; stage two is already running (Elixir done, Python 3.15t in progress). Added behind it and the two Async confirmations: `review-fixes-edge3/rustClients16-2vcpu`, search from 9,500 by IP, ≤ 8 attempts, about 20 min, about 5 GB (49 GB free now, about 22 GB of stage two still to come). New variant key in `sweep.py` (atomic replace, compile + doctest pass).

### 2026-12-18 00:30 — Stopping rule for this campaign, and the budget for what is left

Owner at 00:22: keep going until the relevant implementations are tested effectively and sample-efficiently. What "done" means here, so the queue has an end:

1. **Every 1-vCPU edge is confirmed** (two passes at the edge, a fail one step above) and **no fail that sets an edge is a lone unadmitted session**. Checked for stage one: the two edges set that way (Bun, OxCaml + Async) were re-measured by IP; Rust/mio 11,500 and C++ 8,800 also lost one session but failed the latency median too, so they stand. Owed: one repeat each for OxCaml + Async (6,500) and OCaml 5.4 + Async (5,900), queued.
2. **Each server's inference-connection setting is probed once at its edge**, because two of two settings probed tonight moved an edge (Async limits 2.1–2.3×, Rust/Tokio connections +15%). Applies to the servers that multiplex HTTP/2 over a configurable count: Elixir (512 → 16), Go (4 → 16), C++ (128 → 32 and 512), Java (64 → 16). Two fixed points each (confirmed edge, one above first fail). A variant that passes the higher point gets a search; one that does not is recorded and dropped. Not probed: Rust/mio, the OCaml epoll servers (HTTP/1.1 pools — the count must exceed requests in flight), Scala and Python (no such setting), Bun (set by its fixer tonight, latency flat to its edge).
3. **2 vCPU** for the eight multi-threaded servers (stage two, running) plus Rust/Tokio at 16 connections.
4. **4 vCPU** only for servers the harness can still load cleanly at that size (Elixir, Python 3.15t, Scala, Java), one search each, starting points taken from stage two. Decided after stage two.
5. **Stop** when a repeat or a setting probe changes an edge by less than one search step (100 sessions, or 2%), or when free disk drops under 8 GB.

Budget for item 2 (`review_fixes_settings_chain.sh`, starts after the last queued search, about 03:45): 10 attempts, about 25 min, about 3.5 GB. 49 GB free now; stage two is expected to use about 22 GB more.

- Slip to record: at 00:23 my first version of the variant helper in `sweep.py` raised on import; fixed about 20 s later (compile, doctest and a lookup of old and new keys pass). The running search had imported the module at 00:18 and the next one starts after 00:35, so no attempt saw the broken file — but this is the reason the rule says not to edit that file during a campaign, and I broke it. No further edits to `sweep.py` until the queue is empty.

### 2026-12-18 00:35 — 1-vCPU chart and README table updated to the post-review numbers (uncommitted)

- `analysis/stt_analysis/comparison_chart_gen.py`: `RUNTIMES` now holds the 2026-12-17 edges and current line counts, a 14th row (`OCaml 5.4`, merged with OxCaml on the scatter; the two Python builds are merged too, both 1,700 / 597), hollow markers for edges that passed once (`PASSED_ONCE`), and `*` plus a footnote for the three servers shown at a changed deployment setting (`TUNED`, with the default-setting edge). `docs/loc-vs-capacity.png` re-rendered and looked at. ruff and ty pass on the file.
- The two vCPU charts (`capacity-by-vcpu.png`, `scaling-to-4-vcpu.png`) are **not** regenerated: `main` skips them until every multi-threaded server has a post-review 2-vCPU number, so they still show run10. README section "Does the 1 → 2 vCPU step predict 4 vCPU?" is run10 data on old code.
- README: results table replaced (1 vCPU, LoC, footnotes; 2 vCPU says "re-measuring" except Elixir and Go) and the "Measured" line. The six "What stands out" bullets and "thirteen servers" are stale and left for the owner (they said they will write the README prose).
- Pareto set on (sessions, LoC) is now Rust/mio, Rust/Tokio and Python; run10's was C++, Rust/mio, Rust/Tokio, Python 3.15t.

### 2026-12-18 00:32 — Stage two: Python 3.15t at 2 vCPU confirmed 3,000 (run10: 2,500). Java overlap root cause found.

- Python 3.15t, 2 vCPU, by IP: **confirmed 3,000, first fail 3,100**, 5 attempts. +20% over run10. Scaling 1 → 2 vCPU: 1,700 → 3,000 = **1.76×** (run10: 1.72×).
- Java overlapping requests (fixer `fix-java-overlap`, Opus 5.5 medium; a separate verifier is checking it now, so this is the fixer's account, not yet confirmed): the cause is a retry in `HttpInferenceClient.infer()` added to paper over Helidon's "Exception in socket monitor thread" — when a pooled connection is reused during the idle monitor's last 101 ms read, the request has already reached the simulator, and the retry posted the same body again. In the 3,800 attempt's ledger, 309 bodies arrived twice, 0.1–101 ms apart, both served. Fix: no re-send; the batch becomes an error message. Unit test fails before (5 requests for 3 calls), passes after; `mvn verify` 25 tests pass.
- Fixer's side finding, to be verified: **the Java server speaks HTTP/1.1 to the simulator, not HTTP/2**, although the client is configured with `Http2ClientProtocolConfig.priorKnowledge(true)`. If true, the README protocol table is wrong for Java, the "64 clients × 200 streams" setting does not mean what it says, and a real HTTP/2 client is a candidate fix for the one server the review did not move (3,300 → 3,400).

### 2026-12-18 00:45 — Stage two: Python GIL at 2 vCPU confirmed 3,000 — identical to free-threaded

- Python 3.15 GIL, 2 vCPU, by IP: 2,800 pass (added p50 74 ms), **3,000 pass twice (103–106)**, 3,100 fail (112), 3,200 fail (122); CPU 2.0 of 2.0 throughout. **Confirmed 3,000, first fail 3,100**; run10 was 2,300 (+30%).
- The two Python builds now have the same edge at both sizes (1,700 and 3,000; 1.76×) and the same latency at the edge (free-threaded 107–108 ms at 3,000, GIL 103–106). In run10 free-threading was worth 9% at 2 vCPU (2,500 vs 2,300). On this workload, after the fixes, **free-threading buys nothing measurable**: the GIL build reaches two full cores with processes (2 Granian workers), the free-threaded build with threads, and both stop at the same place.
- Chart data and README table updated for both rows (2 vCPU 3,000).

### 2026-12-18 00:50 — Java: overlap fix verified; the server has been speaking HTTP/1.1 all along

Independent verifier (`verify-java-overlap`, Opus 5.5 medium, read-only, own scripts over the unpacked ledger and own wire probes):

- **Cause confirmed.** 154,433 ledger records, 309 (fingerprint, length) keys appear exactly twice, and exactly **282** of those pairs overlap by more than the judge's 5 ms tolerance — the verdict's `overlapping_pairs` to the unit. Arrival gap 0.1 / 45 / 101 ms (min / p50 / max). The pre-fix client reproduces it in isolation (5 requests for 3 calls, 2 at once); the fixed client sends 3, 1 at once, with one failed call. Gate: `just java-check` passes, 25 tests; the changed test 5 of 5.
- **HTTP version confirmed on the wire:** a raw socket receives `POST /infer HTTP/1.1 … Connection: keep-alive`, no `PRI * HTTP/2.0` preface, no upgrade. Helidon's generic `WebClient` only picks HTTP/2 on plaintext after an HTTP/2 connection already exists; `priorKnowledge(true)` is read by a class this path never reaches. So for every Java number in this repo — run1 to tonight — the server has used pooled HTTP/1.1 keep-alive connections to the simulator, and `INFERENCE_HTTP_CLIENTS` × 200 "streams" was a connection cap. README/docs that say HTTP/2 for Java are wrong.
- **Still open after the fix:** (1) a call that fails early (2 s read timeout, reset, the idle-monitor race) releases the session's guard while the simulator may still be serving it, and the next batch goes out at once — overlapping *different* batches; not seen in any run (no abandoned records, service p99 183 ms) but reachable under deeper overload. (2) The idle-monitor race is now an error message per occurrence instead of a duplicate.
- Next (started 00:50, `fix-java-h2`, Opus 5.5 medium): make the client really HTTP/2 prior-knowledge and multiplexed, which removes the HTTP/1.1 idle monitor from the path, lets a timeout reset the stream (closing (1)), and makes the connection setting mean what it says. Told to stop and report rather than build a workaround if Helidon 4.3.0 cannot do it. A separate verifier follows. Image build and re-measure only after the cluster queue is empty (no builds during a measurement).
- Consequence for the queued `javaClients16` probe: on HTTP/1.1 that setting caps connections at 16 × 200 = 3,200, which is not a multiplexing change; the probe is still harmless (2 attempts) but tests nothing useful for the current image. Left in the queue rather than editing a waiting script; its result will be read as a repeat of 3,400 / 3,600.

### 2026-12-18 00:58 — Java: Helidon 4.3.0's HTTP/2 client is not usable here; staying on HTTP/1.1 and saying so

Fixer `fix-java-h2` stopped at its limit and changed nothing (module diff identical to its starting snapshot; gate passes). Its findings, from a frame-level h2c test server on loopback and Helidon's bytecode — **not yet independently verified, and not run against the real simulator**:

- Real HTTP/2 with prior knowledge works through `Http2Client` (preface `PRI * HTTP/2.0` on the wire; 64 clients → 64 connections; 200-stream cap holds).
- But on a read timeout Helidon sends no RST_STREAM: it removes the connection *by key* and closes it, leaves the other streams on that connection waiting out their own timeouts, and each of those later closes whatever connection is then current. Observed: one unanswered request with a 300 ms timeout tore down 3 successive connections and failed 5 healthy 50 ms calls, continuing until traffic stopped. Under benchmark load one 2 s stall would keep a client killing its own connection.
- Decision (mine, reversible, to raise with the owner): **keep the HTTP/1.1 client**, close the remaining overlap path in the session (after a failed call, no new inference request until one flush interval has passed since the failed one started), correct the class doc and names that claim HTTP/2, and strengthen the race test. Sent back to the same fixer at 00:58; a separate verifier follows; image and a 3-attempt check (3,400 / 3,600 / 3,800, witness must be 0 at 3,800) after the cluster queue is empty.
- Not done, owner's call: a one-off HTTP/2 experiment image to see whether the HTTP/1.1 pool is what holds Java at 3,400. It would measure a client with a known failure mode, so it could inform but not become the published configuration.
- For the write-up: the agent that wrote this server configured HTTP/2, wrote "HTTP/2 (h2c, prior-knowledge)" in the class comment, justified a constant by HTTP/2's stream limit — and the server never sent an HTTP/2 frame. No test, conformance check, benchmark gate or code review (human or agent, including today's) caught it; a retry bug's root-cause analysis did, by reading bytes on a socket. The harness's witness could record the HTTP version per request and make this class of claim checkable.

### 2026-12-18 01:03 — Stage two: Scala/Pekko at 2 vCPU confirmed 2,800 (run10: 2,000); it fails by refusing connections, not by latency

- By IP: 2,600 pass (CPU 1.76, added p50 15 ms), 2,800 pass twice (18–28), 2,900 split 1–1 (one pass; one fail with 11 connect timeouts), 3,000 fail (149 connect timeouts), 3,100 fail (244). **Confirmed 2,800, borderline 2,900, first fail 3,000.** +40% over run10. Scaling 1 → 2 vCPU: 2,000 → 2,800 = **1.40×** (run10: 1.54×).
- Every fail is the error gate alone, with latency far inside its gate (26–41 ms added at the fails). These are real admission failures, not the DNS artefact: by IP, and 11–244 sessions each rather than one. Same mechanism as at 1 vCPU (accept starvation once the CPU quota is exhausted): the sessions it admits are served quickly, the rest never get in.
- So Scala's edge is set by how it accepts connections during the ramp, at both sizes. Its steady-state capacity may be higher than its edge; a slower ramp would show it, but the ramp is part of the comparability contract and is not changed per server. Candidate for a code look (Pekko HTTP backlog / accept dispatcher), not for a harness change.
- Chart data and README table updated (2 vCPU 2,800).

### 2026-12-18 01:18 — Java: post-failure wait verified; three small follow-ups sent back

Verifier `verify-java-wait` (Opus 5.5 medium, read-only; mutation tests on scratch copies; own loopback probes):

- All four properties hold: no re-sends (also none inside Helidon: timeout, aborted response and non-JSON 200 each arrived once); after any failed call the next request starts ≥ one interval after the failed one started (gap 1,001–1,009 ms after each failure with a real client and a 503 every second call; 990–1,007 ms after successes); frames, backlog rule, prompt close and one error per failed batch intact; no HTTP/2 claim or dependency left in the module; `flush_lateness_ms` keeps the reference meaning (now − scheduled tick, as Rust and Go).
- Gate: `just java-check` passes, 28 tests; 10 of 10 repeat runs clean. Mutants: 9 of 11 killed.
- Sent back (01:18, same fixer): (1) pre-existing — the regular-cadence park does not re-check after waking, so an early return flushes before its tick (seen only with a sleeping fake, 54–72 ms apart; not with the real client, but it means several session tests were passing off-cadence); (2) pin the wait's anchor at request start (surviving mutant); (3) the 6 s stuck-in-flight rule has no test that can only pass through it (surviving mutant).
- Noted, not changed: a 2xx body of `{}` parses as a success with null transcript and zeros (Jackson defaults). Worth a cross-server check later: the judge would catch it as a wrong transcript, so it cannot inflate a result, but the server would report a partial instead of an error.
- Outside the module, stale: `docs/oxcaml-bottleneck-plan.md:27` ("HTTP/2 client pool" for Java) and CLAUDE.md's "All three gateways POST … over HTTP/2" (false for Java, and for Scala and the HTTP/1.1 epoll servers).

### 2026-12-18 01:27 — Java follow-ups done; image build and 3-attempt check queued (budget)

- Fixer's three follow-ups in: the flush loop re-checks after every wake (`Session.java:308-319`), a test pins the wait's anchor at request start, and a test closes only through the 6 s stuck rule. Each new test fails with its bug put back (fixer's check). I ran `just java-check` myself: exit 0, **31 tests**, SpotBugs 0, build success, and read the final loop.
- Not independently re-verified by a third agent (the loop change is 10 lines and the verifier had specified it); the cluster check below is the remaining evidence.
- Queued behind the last search (`review_fixes_java2_chain.sh`, starts after "settings checks finished", about 04:15): build `java-helidon-nima:review-fixes2` on the node with nothing else running (builder pod in `stt-bench`, removed afterwards; about 5 min), cluster conformance for Java only, then 3 fixed attempts by IP at 3,400 / 3,600 / 3,800 (about 8 min, about 1 GB). Stops if the build or conformance fails. Expect: 3,400 pass, 3,600 as before (borderline/fail), and at 3,800 `overlapping_pairs` = 0 where the previous image had 282.
- Stage two's Java row (running now) is on the previous image; the two differ only on failure paths and in keeping cadence after an early wake.

### 2026-12-18 01:30 — Stage two: Java at 2 vCPU confirmed 5,900 (run10: 5,600); two ways of failing past the edge

Previous image (`review-fixes`: slab + no partial writes, but still with the retry that re-sends).

- By IP: 5,800 pass (added p50 16 ms), 5,900 pass twice (15–17), 6,000 split 1–1, 6,100 fail, 6,200 fail, 6,700 fail. **Confirmed 5,900, borderline 6,000, first fail 6,100.** +5% over run10. Scaling 1 → 2 vCPU: 3,400 → 5,900 = **1.74×** (run10: 1.70×).
- Two distinct failures above the edge:
  - **Latency** (6,100): all sessions served, CPU 1.95 of 2, throttled 22% of periods, added p50 60 ms, p95 gates fail. The ordinary CPU edge.
  - **Collapse** (6,000 second attempt, 6,200, 6,700): the server closes 1,814 / 4,653 / 2,623 sessions itself (the backlog rule), CPU then *drops* (1.55–1.70 cores) and the survivors are served quickly (added p50 15–34 ms). At 6,200 the witness counts 83 overlapping pairs — the re-send bug again, under 2 vCPU.
  - So 6,000 is bistable on this image: one attempt passes cleanly at 28 ms added, the other sheds 30% of its sessions. Same shape as run10's 2-vCPU and 4-vCPU Java rows ("collapses past its edge").
- Open question the new image (`review-fixes2`, queued) can answer at 2 vCPU: is the collapse triggered by the re-sent requests (an idle-monitor error → duplicate → a session falls behind → backlog close → mass reconnect-free shedding), or by something else (GC pause, virtual-thread scheduler)? Added to the queue below: 2 attempts at 6,000 and 6,200 on the new image at 2 vCPU. If the collapse disappears, the retry was the cause and Java's 2-vCPU edge may move; if not, it is the next thing to diagnose.
- Chart data and README table updated (2 vCPU 5,900).

### 2026-12-18 01:56 — Stage two: Rust/Tokio at 2 vCPU (512 connections) passes to 11,000 once, fails from 11,100 (run10: 8,500); not yet confirmed

- By IP: 8,500 pass (added p50 20 ms), 9,800 pass (28), 10,600 pass (55), 11,000 split 1–1 (104 pass / 148 fail), 11,100 fail (128), 11,200 fail (151), 11,300 fail (295). Zero failed sessions anywhere; every fail is the newest-frame p50 gate, CPU 1.97–1.99 of 2. The prior (8,500) was 25% low, so the 8-attempt cap went on climbing: **highest single pass 10,600 / 11,000, first fail 11,100, nothing passed twice.**
- Against run10: +25–29%. Against 1 vCPU on the same setting (5,300): about 2.0×; against 1 vCPU with 16 connections (6,100): about 1.75×.
- Queue change (budget): the queued 16-connection search now starts from 10,800 instead of 9,500 (the waiting command was stopped and restarted before it had run anything; no `sweep.py` edit — the prior is an argument), followed by 2 fixed attempts on the 512 setting at 10,800 and 10,600 to confirm it. About +5 min, +1.6 GB. Free disk 44 GB; about 16 GB of queue left.

### 2026-12-18 02:27 — Stage two: Rust/mio at 2 vCPU is bounded by the harness, not the server — lower bound 12,400 (run10: 8,900)

- By IP: 12,000 pass (added p50 53 ms), 12,400 pass (58); 12,600 ×2, 12,900 ×2, 13,800 ×2 all **INVALID** (`harness_lag`: load-generator send lag p99 12–21 ms against its limit; 6–10 ms at the two passes). The server used 1.18–1.24 of its 2 cores at every load and was never throttled.
- **Result: ≥ 12,400, each of 12,000 and 12,400 passed once; no server-side fail observed.** The server's own edge at 2 vCPU is somewhere above what this load generator (8 CPUs) can drive cleanly, about 12,500 sessions. Reported as a lower bound.
- Reading: at 1 vCPU its edge is 11,400 with the quota exhausted. With 2 vCPU it uses 1.2 cores at 12,400 and is nowhere near a limit, so the 1 → 2 step is ≥ 1.09× *because the measurement stops*, not because the server does. The earlier caption "two threads by design, about 1.17 cores maximum" still describes the CPU use, but the ceiling that follows from it is not measured.
- For the charts: Rust/mio's 2-vCPU point is drawn as a lower bound. C++ (next, prior 12,000) will probably hit the same wall; the validated range of the loadgen needs restating as about 12,400 on this layout (was 11,000).
- Free disk 42 GB.

### 2026-12-18 02:58 — Stage two done: C++ at 2 vCPU ≥ 12,600 (harness-bounded; run10: 12,200) — and it was OOM-killed at 13,800

- By IP: 12,000 pass (added p50 46 ms, 1.83 of 2 cores), 12,400 one pass + one INVALID, 12,600 pass (56 ms, 1.85 cores); 12,800 and 12,900 ×2 INVALID (`harness_lag`, send lag p99 10–13 ms). **Lower bound 12,600, each load passed once; the load generator, not the server, ends the measurement.** Unlike Rust/mio (1.2 cores), C++ is at 1.85 of 2 cores there, so its own edge is probably not far above.
- **13,800: the server was OOM-killed** (`last_reason: OOMKilled`, 1 restart; limit 4 GiB) and all 13,800 sessions ended in a WebSocket error. Its memory at the passing loads was 1.25–1.40 GiB (12,000–12,600), so 10% more load took it past 4 GiB: growth without bound, not proportional. One observation, in a region where the load generator is also lagging (which bunches sends but is still legitimate traffic). Same class as the epoll OCaml OOM under overload, but much closer to a passing load. The review fix added a backlog rule to this server; either it does not bound what grows here or it fires too late. Queued: 2 fixed attempts (13,200 and 13,800) at the very end to see whether it reproduces, before spending an agent on it.
- **Stage two summary (2 vCPU, after review fixes, by IP; run10 in brackets):** Rust/mio ≥ 12,400 (8,900; harness-bounded) · C++ ≥ 12,600 (12,200; harness-bounded) · Rust/Tokio 512 connections 10,600–11,000 unconfirmed (8,500) · Java 5,900 (5,600) · Go 5,900 (go-slab run, by name) · Python 3.15t 3,000 (2,500) · Python GIL 3,000 (2,300) · Elixir 2,900 (2,400) · Scala 2,800 (2,000).
- 1 → 2 vCPU factors: Python ×1.76 (both builds), Java ×1.74, Elixir ×1.71, Scala ×1.40, Go ×1.23, Rust/Tokio about ×2.0 on 512 connections (pending), C++ ≥ ×1.45, Rust/mio ≥ ×1.09 (not a server limit).
- The load generator's clean range on this layout is about 12,400–12,600 sessions (send lag p99 under its limit); above that attempts are INVALID. That replaces the "validated to 11,000" note in the chart footnote.

### 2026-12-18 03:04 — Async confirmations: OCaml 5.4 + Async confirmed 5,900; OxCaml + Async is 6,400 with 6,500 borderline

- OCaml 5.4 + Async (raised limits), 5,900 again: **pass**, added p50 100.8 ms (first pass 100.7). Confirmed 5,900, first fail 6,000 (112.1 ms). Two attempts 4 hours apart agree to 0.1 ms.
- OxCaml + Async (raised limits), 6,500 again: **fail**, added p50 111.8 ms on the newest-p50 gate alone (first attempt passed at 109.0). 6,500 is borderline 1–1; 6,400 passed once (98.8); 6,600 fails (127). Published value lowered to **6,400, passed once**; one more attempt at 6,400 queued at the end to confirm.
- The gap between the two compilers on Async is therefore 6,400 vs 5,900 (+8%), not 6,500 vs 5,900.

### 2026-12-18 03:30 — Rust/Tokio with 16 inference connections at 2 vCPU: confirmed 10,500, first fail 10,600 — and the setting that won at 1 vCPU does not win here

- By IP, `INFERENCE_HTTP_CLIENTS=16`, `WORKER_THREADS=2`: 9,200 pass (added p50 36 ms), 10,000 pass (42), 10,400 pass (51), 10,500 pass twice (51, 56), 10,600 fail, 10,800 fail. **Confirmed 10,500, first fail 10,600.**
- The fails are not latency (54–57 ms added, half the allowance) and not lost sessions (all admitted and kept): they are **bursts of errored flushes** — 180 + 180 in two adjacent seconds at 10,600; at 10,800 three bursts about 15 s apart (295/531/192, 147/205/35, 179/179), 1,763 errored of 486,000. Burst sizes near 180–200 and the HTTP/2 default of 200 streams per connection suggest one connection's in-flight requests failing together; not verified (the error text is in the packed inbound stream; not unpacked).
- With the default 512 connections the same server failed on latency instead, passing 10,600 and 11,000 once (split at 11,000). So: at 1 vCPU 16 connections beat 512 by 15% (6,100 vs 5,300); at 2 vCPU 16 is level or slightly below (10,500 confirmed vs 10,600–11,000 unconfirmed) and fails in a different way. The best connection count is not a property of the code; it moves with core count. The 512 confirmation (10,800, 10,600) is running now.
- Publishing choice (mine; owner can overrule): one setting per row. Rust/Tokio is shown at 16 connections for both sizes — 6,100 and 10,500, both confirmed, ×1.72 — with the 512 numbers in the footnote.

### 2026-12-18 03:36 — 2-vCPU chart redrawn; the 1-2-4 chart held back

- `docs/capacity-by-vcpu.png` re-rendered from the post-review numbers (all nine multi-threaded servers now have a 2-vCPU value) and viewed. Rust/mio and C++ carry "≥" (lower bounds); footnote says where the load generator stops. `docs/loc-vs-capacity.png` re-rendered too (OxCaml + Async 6,400; OCaml 5.4 + Async now a filled marker, confirmed).
- `docs/scaling-to-4-vcpu.png` is **not** redrawn: its 4-vCPU points were measured on the run10 images and would be mixed with post-review 1 and 2 vCPU. `comparison_chart_gen.py` skips it until `FOUR_VCPU_IS_CURRENT` is set. The file in `docs/` is therefore still the run10 chart, and the README section that discusses it is stale.
- Slip: the first render ran from `analysis/` and wrote into `analysis/docs/`; removed (untracked, created by that run).

### 2026-12-18 03:38 — Rust/Tokio at 2 vCPU on 512 connections: confirmed 10,600, first fail 10,800

- 10,600 again: pass (added p50 48 ms; first pass 55). 10,800: fail on newest p95 (added p50 102). With the earlier attempts: **confirmed 10,600, fails at 10,800 and from 11,100, one pass at 11,000.** ×2.0 over its 1-vCPU edge on the same setting (5,300).
- Side by side at 2 vCPU: 512 connections 10,600 (fails on latency) vs 16 connections 10,500 (fails on error bursts). One step apart — no difference. At 1 vCPU: 5,300 vs 6,100. So fewer connections help when the server is CPU-starved on one core and do nothing with two; the row in the table stays at 16 for both sizes, footnote carries 5,300 / 10,600.
- Rust/Tokio vs Rust/mio at 2 vCPU: 10,500–10,600 against ≥ 12,400 (unmeasured ceiling). The async runtime closes most of the 1-vCPU gap (1.9× → at most about 1.2×) once it has a second core.

### 2026-12-18 03:48 — Setting checks so far: Elixir's pool is not the limit; Go's 4 inference connections are

- **Elixir, `FINCH_POOL_COUNT=16`** (512 by default in the 1-vCPU overlay): 1,700 pass (added p50 13 ms, CPU 0.90), 1,850 fail on the error gate alone (13 ms). Identical to the 512 result. The pool is not what limits Elixir; its edge is still errors with latency to spare.
- **Go, `INFERENCE_HTTP_CLIENTS=16`** (4 by default): 4,800 pass at **48 ms** added (4 connections: 69–75), **5,100 pass at 57 ms** (4 connections: fail at 136). Same image, same day-old baseline, one setting. Go's confirmed 4,800 was set by 4 HTTP/2 connections, not by the Go runtime. A third deployment setting hiding capacity (after Async's scheduler limits and Rust/Tokio's 512).
- Per the stopping rule a variant that passes above the first fail earns a search: queued at the end, `review-fixes-edge3/goClients16` from 5,600 by IP (about 7 attempts, 17 min, 2.5 GB; 33 GB free).
- Not yet known: whether 16 is the best value (32? 64?) and what it does at 2 vCPU, where Go's ×1.23 looked odd. If the search lands well above 5,100, one 2-vCPU probe with 16 connections is the next cheapest informative run.

### 2026-12-18 04:02 — Setting check: C++'s connection count makes no difference (32, 128, 512)

- `INFERENCE_HTTP_CLIENTS` 32: 8,700 pass (added p50 100.8 ms), 9,200 fail (134). 512: 8,700 pass (102.1), 9,200 fail (157). Default 128, earlier tonight: 8,700 pass twice (98.5, 101.3), 8,800 fail (117).
- At 8,700 the added latency is 98–102 ms across a 16-fold range of connections: no effect. C++'s edge at 8,700 stands and is not a deployment setting. (At 9,200, well past the edge, more connections are slightly worse — 134 vs 157 ms — one attempt each, not pursued.)
- Tally of the four setting checks: Rust/Tokio moved (1 vCPU only), Go moved, C++ and Elixir did not. Java's is not a multiplexing setting (HTTP/1.1), check pending.

### 2026-12-18 04:07 — Setting check: Java with 16 clients repeats its edge (3,400 pass, 3,600 fail); setting checks finished

- `INFERENCE_HTTP_CLIENTS=16` on the previous image: 3,400 pass (added p50 38 ms), 3,600 fail (error gate + newest p95, CPU dropped to 0.99 with throttling 71% — the shedding pattern). As predicted this is a repeat, not a multiplexing test: the client is HTTP/1.1 and 16 × 200 = 3,200 pooled connections is still above what 3,400 sessions use at once. Java's 1-vCPU edge has now been measured at 3,400 / 3,600 three times.
- Setting checks done: 10 attempts. Moved: Go (4 → 16 connections). Not moved: Elixir, C++ (two values), Java.
- Next in the queue, automatic: build `java-helidon-nima:review-fixes2` on the node (nothing else running), cluster conformance for Java, 3 attempts at 1 vCPU, 2 at 2 vCPU; then the C++ memory repeat, the last OxCaml + Async attempt, and the Go 16-connection search.

### 2026-12-18 04:25 — New Java image (`review-fixes2`): overlap gone, but it FAILS 3,400, which the previous image passed three times

Image built on the node in about 1 min (04:07–04:08, nothing else running; builder pod removed), cluster conformance for Java 0 failures, `llm-lab/vllm` untouched (0 restarts). Three attempts at 1 vCPU, by IP:

| load | result | sessions closed by the server | added p50 | CPU | overlapping pairs |
|---|---|---|---|---|---|
| 3,400 | **FAIL** (error gate) | 1,613 of 3,400 | 12 ms | 0.70 | 0 |
| 3,600 | FAIL | 254 | 75 ms | 1.00 | 0 |
| 3,800 | FAIL | 960 | 622 ms | 1.00 | 0 (previous image: 282) |

- What the fix was for is fixed: the witness counts **0 overlapping pairs** at all three loads, including 3,800.
- But 3,400 fails. One event: 871 sessions closed in second 39 and 742 in second 40 (ramp ended at 31 s), sessions of every age (8–40 s old); the 1,787 survivors are then served fast with the CPU at 0.70. Previous image at 3,400 tonight: pass, pass (19:55, 19:57) and pass again at 04:03 (16 clients). So within 10 minutes of a clean pass on the old image.
- The collapse *shape* is not new: the previous image does the same above its edge (335 closed at 3,600; 2,772 at 3,800; one of two attempts at 6,000 on 2 vCPU). Open: did the change move that cliff down (regression), or did a bistable collapse land at 3,400 by chance (one sample)?
- **Published Java numbers stay on the previous image** (3,400 / 5,900). The new image is not shipped anywhere; `charts/` still points at `review-fixes`.
- Started 04:24: read-only diagnoser `diag-java-collapse` (Opus 5.5 medium) over the recorded ledgers, inbound messages and session records of the new-image attempts, the old-image passes and the old-image collapses — which rule closed them, what precedes the burst, whether the old image shows the precursor, and the cheapest experiment to separate regression from chance. No cluster access.
- Queued (after the Go search): two more attempts at 3,400 on the new image, to get a rate.
- For the write-up: a fix verified by an independent agent, with mutation tests, a clean gate and conformance, made the benchmark result worse at the first cluster attempt. Unit-level verification established the property asked for (no overlap) and nothing about capacity.

### 2026-12-18 04:27 — New Java image at 2 vCPU: 6,000 passes, 6,200 still collapses — the re-sends were not the trigger

- By IP, `review-fixes2`: 6,000 pass (added p50 21 ms, CPU 1.93, all 6,000 sessions kept); 6,200 fail — the server closed 1,896 sessions, 0 overlapping pairs (previous image at 6,200: 4,653 closed, 83 overlapping pairs).
- So the question from 01:30 is answered: the collapse past the edge happens **without** any duplicate request. The re-send bug was a symptom riding along, not the cause. The mass close is its own mechanism (diagnosis running).
- At 2 vCPU the new image looks no worse than the old (6,000: pass here; old 1 pass, 1 collapse). At 1 vCPU it collapsed at 3,400 once. Both are consistent with a collapse that can strike near the edge at random; the rate attempts queued at the end will say more.

### 2026-12-18 04:35 — Java's collapse diagnosed from the recordings: the whole process stops for 4–5 s, then a 300-frame cap closes whoever was unlucky

Read-only diagnoser `diag-java-collapse` (Opus 5.5 medium; own parsers over ledgers, inbound messages and session records of 12 attempts; no cluster access). Not independently re-verified; the central observations are counts from recorded files.

- **Observed, new image, 3,400 at 1 vCPU:** from 34.51 s to 39.71 s the simulator receives nothing on any of its 3 replicas (5,201 ms) and the load generator receives 3 partials. Every session is silent, survivors included (their first partial afterwards reports `flush_lateness_ms` up to 5,246). When the process resumes, 1,613 sessions get close code 1013 "unflushed audio backlog exceeded" within one second. Zero error messages in the attempt; none of the code paths changed in this image ran.
- **Who gets closed is arithmetic, not identity:** sessions that last drained their buffer more than about 0.8 s before the stall hold ≥ 300 frames when it ends (5.2 s + 0.8 s = 6 s = 300 frames) and are closed — 100% of the 1,475 in that bucket; 0% of the 1,274 that had drained within 0.5 s. No relation to session index, age, or index mod 64.
- **Rule that fired:** `MAX_BACKLOG_FRAMES = 300` (`Session.java:42`, check at `:196`). Its comment says "10 s of audio"; 300 frames is 6 s. The other rule (6 s stuck in flight) deliberately ignores process stalls; this cap does not.
- **Same signature on the previous image at every collapse:** 4–5 s silences recurring every 7–13 s at 3,600 (1 vCPU), 3,800, 4,000, and at 6,000 on 2 vCPU — with no errors and no repeated bodies before the first closes. The idle-monitor errors and re-sent bodies at 3,800 come *after* the first mass close: the retry bug was a consequence of the collapse, not its trigger. Clean passes at 3,400 show the precursor only: gaps of 0.4–0.6 s around second 32.
- **Stalls are bimodal:** 0.3–0.8 s or 3.6–5.4 s, nothing between, first one near the end of the ramp. Inferred, not observed: ZGC allocation stalls (`-XX:+UseZGC -Xms3g -Xmx3g`, 1 CPU, so the concurrent collector competes with the application for the only core). The server prints its GC log to stdout but the runner saves no server log, so the recording cannot confirm it. Carrier-thread pinning is not ruled out.
- **Regression or chance?** Diagnoser: about 75% chance (same mechanism, changed code never ran, old image already collapsed at 3,500 in 1 of 2). Mine: agree; the two queued attempts at 3,400 give a rate.
- **Next, cheapest first:**
  1. Capture the server's GC log during the two queued attempts (`scripts/bench/homelab/capture_gateway_logs.sh`, new; read-only `kubectl logs -f` in the bench namespace). If "Allocation Stall" lines cover the silence, the mechanism is settled.
  2. If so, this is a fourth deployment setting: the chart forces ZGC on a 1-CPU pod, where the JVM's own default would be the serial collector. Probe Java at 1 vCPU with `-XX:+UseSerialGC` and with G1 at 3,400 and 3,800 (needs a variant key in `sweep.py`: only after the queue is empty).
  3. Separately, the 300-frame cap contradicts its own comment and turns a 5 s stall into a mass close. Raising it to 500 (10 s, as written) would trade closes for latency; whether the attempt then passes depends on the p95 gates. A code change, so it waits for the owner or for evidence from (2).
- Harness gap this exposed: no server log is kept. Saving the pod's stdout (bounded) into the attempt directory would have answered this from the first collapse in run10.

### 2026-12-18 04:40 — C++ at 2 vCPU: the OOM at 13,800 reproduces (3 of 3); 13,200 survives

- `review-fixes-oom`, by IP: 13,200 twice — survives, INVALID for load-generator lag (send lag p99 11–15 ms), CPU 1.87–1.91 of 2, added p50 69–81 ms, all sessions kept. 13,800 — **OOM-killed again** (`last_reason: OOMKilled`, 4 GiB limit), all 13,800 sessions end in a WebSocket error; before the kill the runner saw CPU 1.92 and added p50 244 ms.
- So the cliff is real and sharp: 4.5% above a load it survives, and once it is past its CPU edge memory grows without bound instead of sessions being shed. Three of three attempts at 13,800 tonight (02:30, and now). It does not change the published number (≥ 12,600, harness-bounded), but it is a correctness defect under overload: a server that cannot keep up should close sessions with 1013, not take every session down.
- Started 04:40: read-only diagnoser `diag-cpp-oom` (Opus 5.5 medium) — which buffer is unbounded, why the review's backlog rule does not shed before the kill, worst-case memory formula, smallest fix, and whether the same path exists at 1 vCPU. No cluster, no builds.

### 2026-12-18 04:43 — OxCaml + Async confirmed at 6,400

- 6,400 again: pass, added p50 100.9 ms (first pass 98.8). With 6,500 split 1–1 and 6,600 failing: **confirmed 6,400, borderline 6,500, first fail 6,600.**
- Every 1-vCPU edge in the table is now confirmed (passed twice with a fail above). No row needs the "passed once" mark any more.

### 2026-12-18 04:52 — C++ OOM diagnosed; CORRECTION: C++ has no backlog rule (I wrote that it did); only 3 of 14 servers shed load at all

Read-only diagnoser `diag-cpp-oom` (Opus 5.5 medium; own scripts over session records, inbound messages and ledgers of 4 attempts; code reading). Not independently re-verified, except the grep below, which I ran.

- **Correction to the 02:58 and 04:40 entries:** the review did *not* add a backlog rule to the C++ server. It has no frame cap and no 1013 close (`grep 1013 services/cpp23-uwebsockets/src`: 0 hits); `session.cpp:66-67` says the buffer is unbounded on purpose ("the one-in-flight guard and inference timeout bound growth"). My statement was written from memory of the review plan, not checked.
- **Checked across all servers (my grep, source files only, tests excluded): a 1013 shed-on-backlog rule exists in Bun, Elixir and Java only.** The other eleven — both Rusts, Go, Scala, both Pythons, C++, all four OCamls — never shed. The protocol in CLAUDE.md says nothing about overload. So above their edges the servers do three different things: close sessions (Java, and it is what turns Java's 5 s stall into a failed attempt), grow memory until killed (C++, epoll OCaml), or just get slow. **This is a comparability gap in the specification, not in any one server** — and a decision for the owner (protocol ambiguity).
- **C++ mechanism (diagnoser; arithmetic from recorded batch sizes):**
  - The simulator never queued (admission delay 0, service p50 86–90 ms). The time goes into the **single libcurl thread that serves both workers** (`inference.cpp:177-205`): request hand-off p50 40 ms → 500–1,000 ms, response hand-back 30 → 500–750 ms. Flush ticks stay on time.
  - Once that thread is about 0.9 s behind, each session's next tick finds its request still in flight, skips, and the next batch is 2–4× larger (frames per partial p50 100, max 203).
  - The 2 s inference timeout does not bound it: time waiting in the client's queue is not covered (the clock starts at `curl_multi_add_handle`). 453 / 67 "Timeout was reached" errors while the simulator answered in 88 ms.
  - Per-session buffers double and never shrink (`reserve`, swap between two buffers), and freed growth chunks stay resident: modelled 1.85–2.0 GiB of buffers plus up to 1.5 GiB of freed chunks at the kill, against 3.9 GiB observed. The survivor at 13,200 reached 2.8 GiB.
  - Not new: the run10 image was OOM-killed at 13,000, 14,000 and 15,900 too.
- **Why 2 vCPU specifically:** one curl thread carries two loops' requests. At 1 vCPU the loop and the curl thread slow down together and the round trip stays under a second (9,700 sessions: 260 ms, 1.26 GiB). So the 2-vCPU ceiling of this server is probably the curl thread, not the two cores (CPU 1.85–1.92 of 2 at 12,600–13,800 includes that thread). One curl multi per worker is the obvious experiment; it is a code change.
- **Fixes described, none made:** (a) per-session cap with 1013, buffers reserved once at the cap; (b) make the timeout cover queue time; (c) a global byte budget. All three depend on the specification question above.
- Scratch: about 1.5 GB of unpacked attempt copies removed from the scratchpad (nothing under `results/` touched).

### 2026-12-18 05:01 — Go with 16 inference connections: confirmed 5,700, first fail 5,800 (4 connections: 4,800) — +19% from one setting

- By IP, `INFERENCE_HTTP_CLIENTS=16`: 5,600 pass (added p50 72 ms), 5,700 pass twice (83.3, 83.4), 5,800 fail (newest p95 only; p50 100), 6,000 fail (462 ms), 6,400 fail (1,111 ms). **Confirmed 5,700, first fail 5,800.** With the default 4: confirmed 4,800, first fail 5,000.
- Go now sits level with Bun (5,900) and OCaml 5.4 + Async (5,900), and 7% under Rust/Tokio (6,100): the "why is Go below TypeScript" puzzle from run10 was mostly 4 HTTP/2 connections plus the allocation fixes (run10 3,200 → slab 4,800 → 5,700).
- At 6,000 (overload) the witness shows 1 overlapping pair and 22,458 abandoned requests (client-side timeouts cancelling requests the simulator had started). One pair in 120 s under overload; noted, not pursued tonight.
- Not yet measured: Go at 2 vCPU with 16 connections. The table's 2-vCPU value (5,900) is with 4 connections and is now *below* what a second core should give a server that holds 5,700 on one; it is almost certainly the same connection limit. Next batch (needs a variant key in `sweep.py`, so after the queue is empty in a few minutes): `goClients16-2vcpu` search from 9,000.
- Tally of deployment settings that moved an edge with no code change: Async scheduler limits (×2.2–2.3, two servers), Rust/Tokio connections (+15%, 1 vCPU only), Go connections (+19%). Suspected fourth: Java's collector at 1 vCPU.

### 2026-12-18 05:12 — Java repeats at 3,400 on the new image: 1 pass, 1 collapse — and the GC log rules out an allocation stall

- `review-fixes2`, 3,400, by IP, pod stdout captured: 05:02 **pass** (added p50 21 ms, all sessions kept); 05:05 **fail**, 1,734 sessions closed by the server in one second (05:04:53.78–54.77), every close line reading `300 unflushed frames, flush stuck 0 ms`. New image at 3,400 so far: 2 collapses in 3. Previous image: 0 in 4. Regression is now more likely than I said at 04:35 (was "75% chance"); still small numbers.
- **The inferred cause was wrong.** ZGC reports zero allocation stalls and zero relocation stalls in both runs; no pause above 0.3 ms; collections keep their rhythm through the stall window (GC(12) at 05:04:47.9, GC(13) at 05:04:50.4, GC(14) at 05:04:53.9) and the heap keeps filling between them at about 0.7 GB/s. So the JVM is neither stopped nor blocked on memory during the silence: something is still allocating at close to the normal rate while no flush goes out. "The whole process stops" (04:35) is too strong; "no inference request leaves and no partial is sent" is what was observed.
- What the GC log does show: the heap (3 GiB) fills to 87–94% before every collection, every 2.3–3.5 s — about 0.8 GB/s allocated for 109 MB/s of audio, 7× the payload. In the collapsing run the live set after collection jumps from 0.57 to 1.3 GiB at 05:04:46.9, i.e. frames were already piling up 7 s before the closes.
- Hypotheses now, each with a one-setting test:
  - **DNS cache expiry.** The JVM caches a resolved name for 30 s; every attempt has its first event 30–35 s after the first session starts (the diagnoser's "near the end of the ramp"); lookups for one name are serialised behind a lock and a native lookup pins a virtual thread's carrier — with one carrier on 1 vCPU, and a resolver that retries after 5 s (the same 5 s that produced the load generator's connect timeouts), a slow lookup would silence every flush for about 5 s. Fits the 0.3–0.8 s / 3.6–5.4 s bimodality. Does not obviously fit recurrences every 7–13 s at 3,600. Test: `-Dsun.net.inetaddr.ttl=-1` (cache forever).
  - **The concurrent collector competing for the only core** (no stall, but GC threads take CPU while the pod is throttled in 94–99% of periods). Test: `-XX:+UseSerialGC`, same heap.
  - Virtual-thread scheduling starvation with one carrier (readers never yield to flush threads). No one-flag test; needs a thread dump or JFR during a stall.
- **Budget, cluster idle since 05:06:** `review-fixes2-gcab/javaDnsTtl` and `…/javaSerial` at 3,400 / 3,600 / 3,800 each (6 attempts, about 14 min, 1.5 GB), pod stdout captured; then `review-fixes-edge3/goClients16-2vcpu` search from 9,000 (about 8 attempts, 20 min, 3.5 GB). 36 GB free. Three variant keys added to `sweep.py` with nothing running (compile + doctest pass).

### 2026-12-18 05:20 — Java stall, second pass: readers keep running; every timer-driven virtual thread stops. DNS rejected.

Diagnoser `diag-java-collapse`, resumed with the captured pod logs (clock alignment between run clock, wall clock and JVM uptime good to about 1 ms). Supersedes parts of the 04:35 entry. Central observations are counts from recorded files; the mechanism is inferred from JDK 25 and Helidon 4.3.0 sources and **not verified**.

- **Observed (collapse at 3,400, 05:04):** two silences — 2.58 s (no closes) and 5.27 s (collapse) — in which the simulator receives nothing and the load generator receives nothing. During them the frame readers keep up in near real time: each closed session crossed 300 buffered frames on a reader that was at most 1 s behind, and survivors' first batch afterwards holds 264–300 frames with `flush_lateness_ms` 4,987–5,956. All 1,734 close lines say `flush stuck 0 ms`: no flush was in flight, and no flush tick fired at all after the silence began. The first close precedes the first resumed request by 59 ms (same order in the 04:10 collapse).
- **Correction:** "the whole process stops" (04:35) was wrong; only the flush side stops. The readers explain the allocation that continued.
- **DNS: rejected.** Helidon resolves only when opening a new connection; a slow lookup would hold flushes *inside* the inference call (frames drained, "flush stuck 5,000 ms"), and only for sessions needing a new connection. Observed: nothing drained, stuck 0 ms, silence total. Stall spacing (3–13 s) fits no TTL.
- **Best-supported hypothesis (inferred): timer wake-ups starve on the single carrier thread.** In JDK 25 a timed park's wake-up is submitted to the scheduler's *external* queue, while unparks issued from the carrier (socket readers made runnable by a virtual-thread poller) go to its *local* queue, which the worker drains before looking outside. With one carrier, 170,000 frames/s and the pod CPU-throttled in 90–99% of periods, the local queue never empties, so flush ticks (`parkNanos`) and Helidon's idle-connection monitors (101 ms timed reads that every reused connection waits on) do not run. It ends when a poll happens to find nothing, or when the 300-frame closes cut the read load. Explains: readers alive, zero errors, short-or-long bimodality, onset only near the edge, both images alike, and the burst of 2,536 "socket monitor" errors a few seconds *after* the collapse. Not verified: whether Linux JDK 25 uses virtual-thread pollers by default.
- **Predictions for the two tests running now:** cache-DNS-forever → no change (if the collapse vanished, DNS would be back); serial collector → probably still collapses, onset may move. Neither can confirm the hypothesis.
- **Decisive test (C), queued in my head, runs when the cluster is free:** `-Djdk.virtualThreadScheduler.parallelism=2` (two carriers under the same 1-vCPU quota) and, separately, `-Djdk.pollerMode=1` (platform-thread pollers), at 3,400 / 3,600 / 3,800. The hypothesis predicts the collapse disappears or moves well up. If it does, this is the fourth deployment setting — and a sharper one: **virtual threads on a one-core pod can starve their own timers**, which is a runtime behaviour, not a bug in this server.
- For the article, the sequence matters as much as the answer: retry bug (found by the witness) → "fix" → regression on the cluster → GC blamed from circumstantial evidence → GC log captured, GC cleared → DNS proposed, rejected by the data in 7 minutes → scheduler hypothesis with a one-flag test. Each wrong turn was cheap because the harness had recorded both ends of every request; the one missing artifact (server stdout) cost the GC detour.

### 2026-12-18 05:28 — Java one-setting tests: neither DNS caching nor the collector removes the collapse (as predicted)

New image, 1 vCPU, by IP, pod stdout captured (the pod template hash changed for each variant, and the JVM banner confirms the collector, so the settings applied):

| variant | 3,400 | 3,600 | 3,800 |
|---|---|---|---|
| `-Dsun.net.inetaddr.ttl=-1` (DNS cached forever) | pass | collapse, 409 closed | collapse, 243 closed |
| `-XX:+UseSerialGC` | pass | collapse, 1,719 closed | collapse, 353 closed |

- Serial collector pauses: young 20–58 ms mean, max 169 ms; full collections 0 / 3 / 14 per attempt. Nothing near 5 s. Both collectors, both DNS settings: same collapse. **DNS and GC are out**, by experiment and by log.
- The timer-starvation hypothesis predicted exactly this for both and is the only one left standing; it is still unverified.
- **Budget, decisive test (C):** `review-fixes2-sched/javaCarriers2` (`-Djdk.virtualThreadScheduler.parallelism=2`, same 1-vCPU quota) and `…/javaPollerMode1` (`-Djdk.pollerMode=1`) at 3,400 / 3,600 / 3,800: 6 attempts, about 14 min, 1.5 GB, pod stdout captured. Starts when the Go 2-vCPU search (running since 05:24) finishes.
- Rule change, stated: I edited `sweep.py` while the Go search was running. The rule against that came from a 20 s window in which the file did not import (00:23). The edit is now built in the scratchpad, compiled, imported and doctested there, and only then moved into place atomically, so there is no such window; a running search has already imported its copy. First try of the validation step itself failed (a `.tmp` suffix cannot be imported) and replaced nothing.

### 2026-12-18 05:50 — Go at 2 vCPU with 16 inference connections: confirmed 6,900 (was 5,900 with 4)

- `review-fixes-edge3/goClients16-2vcpu`, by IP, 7 attempts, 3.5 GB: 9,000 fail, 7,600 fail, 6,500 pass, 7,000 fail, 6,800 pass, **6,900 pass ×2**. Confirmed 6,900, first fail 7,000. +17% over the 4-connection number, no code change. 1→2 vCPU is 1.21× (5,700 → 6,900).
- **The 2-vCPU edge is not CPU.** At 7,000 the pod uses 1.30 of 2.0 cores with 0% throttled periods, and added p50 is already 169 ms (p95 623 ms); every session stays connected, 105 errored flushes, 0 overlaps, 43 abandoned. The load generator sees the server slow to read (send lag attributed to the server p50 29 ms). Something serialises: candidates are the 16 HTTP/2 connections again (each still carries ~430 streams/s), the collector, or a lock in the session/flush path. Unverified; a 32- or 64-connection probe at 7,000 would split the first from the rest.
- 9,000 also tripped the witness's overlap check (one-in-flight rule broken under overload) — second sighting for Go (first: 1 pair at 6,000 on 1 vCPU). Still not pursued.
- Go's row now shows one setting at both sizes (5,700† / 6,900†, default 4 connections: 4,800 / 5,900); `comparison_chart_gen.py` (`RUNTIMES`, `TUNED`) and README table + footnote updated; both charts re-rendered and looked at. ruff + ty pass.
- Queue: Java scheduler test (two carriers; platform pollers) started 05:46.

### 2026-12-18 06:06 — Java scheduler test: two carriers remove the collapse; platform pollers do not

New image, 1 vCPU, by IP, pod stdout captured, one attempt per cell:

| variant | 3,400 | 3,600 | 3,800 |
|---|---|---|---|
| default (one carrier), 05:02–05:05 and 04:10 | 2 collapses in 3 | — | — |
| DNS cached forever | pass | collapse 409 | collapse 243 |
| serial collector | pass | collapse 1,719 | collapse 353 |
| **`-Djdk.virtualThreadScheduler.parallelism=2`** | **pass** | **pass** | fail on newest p50 only, **0 closed** (added p50 112 ms) |
| `-Djdk.pollerMode=1` | collapse 566 | collapse 722 | collapse 108 |

- **Two carriers under the same 1-vCPU quota: no session closed at any of the three loads** (0 "closing session" lines in all three pod logs), against 6 collapses in 9 for every one-carrier variant tonight. 3,800 fails as an ordinary CPU-bound server does. Cost: added p50 at 3,400 is 61 ms instead of 15–21 ms; pod throttled in 100% of periods.
- **Platform-thread pollers do not help** (3 of 3 collapse, same `flush stuck 0 ms` close lines). The flag did change behaviour (added p50 at 3,400 is 50 ms, not 15–21), so it probably took effect, but I have not verified the poller threads' kind. So the diagnoser's specific mechanism — virtual-thread pollers feeding the carrier's local queue — is **not supported**. What survives is the broader statement: with one carrier, timer-driven virtual threads can go unscheduled for seconds while reader threads keep running; a second carrier removes it.
- Candidate explanation that fits both rows (mine, unverified): virtual threads are not time-sliced, so fairness between them comes only from blocking; with more carriers than cores the *kernel* time-slices the carriers and timers get through. This predicts the 2-vCPU collapse at 6,200 (two carriers on two cores, 1,896 closed at 04:27) disappears with four carriers.
- **Budget:** `review-fixes2-sched2` and `-sched3` `javaCarriers2` at 3,600 and 3,700 (4 attempts, 10 min, 1 GB) to confirm an edge on the fixed image at this setting; `review-fixes2-sched2/javaCarriers4-2vcpu` at 6,200 and 6,400 (2 attempts, 5 min, 0.8 GB) as the prediction test. 34 GB free. Key added to `sweep.py` (validated in scratchpad, atomic replace; cluster idle).

### 2026-12-18 06:24 — Java: more carrier threads than cores removes the collapse at both sizes (prediction held)

- **1 vCPU, two carriers, fixed image, by IP:** 3,400 pass; 3,600 pass ×3; 3,700 pass ×2; 3,800 fail on newest p50 only (112 ms), 0 closed. **Confirmed 3,700, first fail 3,800; 0 sessions closed in 8 attempts.** Added p50 61–98 ms at 3,400–3,700 (the default's passing runs sit at 15–21 ms): the setting trades the low-load latency for not falling over.
- **2 vCPU, four carriers (prediction written at 06:06 before the run):** 6,200 **pass** (added p50 20 ms, 1.86 of 2 cores), 6,400 **pass** (35 ms, 1.95 cores), 0 closed in both. Default (two carriers) on the same image collapsed at 6,200 with 1,896 closed (04:27, one run). Prediction held; n = 1 per cell on each side.
- Scorecard for the mechanism: carriers > cores removes the collapse (9 of 9 attempts without a close, two sizes); DNS, collector and poller kind do not (6 of 9 collapse). The explanation — virtual threads are cooperative, so with one carrier per core the timer-driven threads depend on the readers blocking, and extra carriers hand fairness to the kernel's time-slicing — is consistent with all of it and still **not observed directly** (no thread dump or JFR during a stall).
- This is the fourth deployment setting that moves an edge with no code change, and the only one that changes the *failure mode* rather than the level. It is not a Helidon-specific or server-specific bug as far as the evidence goes: the server uses the JDK default (`parallelism` = available processors).
- **Budget:** `review-fixes2-edge/javaCarriers4-2vcpu` search from 6,800 (≤ 8 attempts, 20 min, 3.5 GB; 34 GB free) to find the 2-vCPU edge at this setting, pod stdout captured.

### 2026-12-18 06:48 — Java at 2 vCPU with four carriers: confirmed 7,200 (was 5,900); table and charts updated

- `review-fixes2-edge/javaCarriers4-2vcpu`, by IP, 7 attempts, 3.5 GB, pod stdout captured: 6,800 pass, 7,800 fail (1,022 closed), 7,300 INVALID (263 closed, unattempted frames), 7,300 fail on latency only (added p50 141 ms, 0 closed), 7,000 pass, **7,200 pass ×2**. Confirmed 7,200, first fail 7,300. +22% over the default's 5,900; 1→2 vCPU is 1.95× (3,700 → 7,200), the best scaling of any server measured at both sizes.
- **The burst-close failure is moved, not removed:** it still appears at 7,300 (1 of 2) and 7,800, i.e. at and above the CPU edge (pod at 2.0 of 2.0 cores), where a 300-frame backlog is the designed response to overload. Below the edge: 12 attempts across both sizes with extra carriers, 0 sessions closed. With the default it struck below the CPU edge (pod at 0.68–0.70 cores in the collapsed runs).
- Java's row now: **3,700† / 7,200† (1.95×)** on image `review-fixes2` with two carriers per core; footnote and chart note give the default (3,400 / 5,900, measured on the previous image `review-fixes`; on `review-fixes2` the default drops sessions at 3,400 in 2 of 5 effectively-default attempts). `comparison_chart_gen.py`: `RUNTIMES`, `TUNED`, and the scatter's footnote margin now grows with the number of tuned servers (it had started overprinting the x-axis label). Both charts re-rendered and looked at; ruff + ty pass.
- Not done: `charts/stt-bench/values.yaml` still deploys Java `review-fixes` with default carriers; Java's `BENCHMARK.md` and `docs/RESULTS.md` not updated; README prose still says Java uses HTTP/2.
- Settings that moved an edge with no code change, final list for tonight: Async scheduler limits (×2.2–2.3, two servers), Rust/Tokio connections (+15% at 1 vCPU), Go connections (+19% / +17%), Java carrier threads (+9% / +22% and no burst closes below the edge). Five of fourteen servers.

### 2026-12-18 07:00 — Budget: 4 vCPU on the post-review images

- Why: `docs/scaling-to-4-vcpu.png` still shows run10's 4-vCPU points next to tonight's 1- and 2-vCPU numbers, so it is not drawn. Java's 1→2 step is now 1.95× and Go's 1.21×; both make a prediction for 4 vCPU worth checking.
- What: campaign `review-fixes-4vcpu`, script `scripts/bench/homelab/review_fixes_4vcpu.sh run`, one search each, ≤ 8 points, by IP, on the 4-vCPU layout that `amdahl4` validated with two controls (server CPUs 0,2,4,6; loadgen 8–15; inference on 16–23): Elixir from 4,200, Python 3.15t from 4,400, Python GIL from 3,800, Scala from 3,400 (image `review-fixes`); Go with 16 connections from 8,800; Java with 8 carriers from 11,000 (image `review-fixes2`). Then `restore` to the standard layout.
- Predictions (curve through tonight's 1- and 2-vCPU edges): Elixir 4,500; Python 3.15t 4,800; Python GIL 4,800; Scala 3,500; Go 7,700; Java 13,700 — Java's is above the load generator's clean range, so expect a lower bound there.
- Budget: ≤ 48 attempts, about 2 h, 14 GB expected (22 GB worst case; 33 GB free; the script stops between searches under 8 GB). Server 4 CPUs, loadgen 8, inference 8. Foreign workload on the node (`llm-lab/vllm`) is recorded per attempt and not touched. No layout control rerun (done twice on 12-17).
- New `sweep.py` keys `javaCarriers8-4vcpu`, `goClients16-4vcpu` (validated in scratchpad, atomic replace, cluster idle).

### 2026-12-18 09:02 — 4 vCPU on the post-review images: results

(Clock note: the entries headed 06:48 and 07:00 were written at about 06:44 and 06:46.)

Campaign `review-fixes-4vcpu`, 45 attempts in six searches, 06:46–08:59 (2 h 13 min, budget 2 h), 21 GB kept (budget 14 expected / 22 worst case; 28 GB free). By IP, 4-vCPU layout. Predictions were written before the run (07:00 entry).

| server | 1 vCPU | 2 vCPU | 4 vCPU | predicted | run10 4 vCPU | status |
|---|---|---|---|---|---|---|
| Elixir | 1,700 | 2,900 | **5,200** (ff 5,300) | 4,500 | 4,200 | confirmed ×2, 4.0 of 4.0 cores |
| Python 3.15t | 1,700 | 3,000 | **4,800** (ff 4,900) | 4,800 | 4,300 | confirmed ×2, 4.0 cores |
| Python 3.15 GIL | 1,700 | 3,000 | 5,200 once (5,100 once; ff 5,300) | 4,800 | ≥ 3,700 | passed once, point cap; OOM at 6,700 |
| Scala | 2,000 | 2,800 | 5,500 once (5,400, 5,200 once; ff 5,600) | 3,500 | ≥ 3,000 | passed once, point cap; OOM at 6,000 |
| Go, 16 conn | 5,700 | 6,900 | ≥ 12,500 once | 7,700 | 8,800 | load-generator-bound: 13,400 ×2 and 15,300 ×2 INVALID (`harness_lag`); server at 3.3 of 4 cores, added p50 72 ms |
| Java, 2 carriers/core | 3,700 | 7,200 | 11,000 once; 11,400 split 1–1; ff 11,500 | 13,700 | ~8,400 | heap-bound, see below |

- **Free-threading buys nothing at any size, and costs about 8% at 4 vCPU:** the GIL build (four worker processes) passes 5,100 and 5,200 where the free-threaded build (four threads) first fails at 4,900. Reverses run10's 4-vCPU ordering (4,300 vs ≥ 3,700). GIL number needs its confirming attempt.
- **Two servers' 2-vCPU point is the outlier, not their 4-vCPU point:** Go (×1.21 then ≥ ×1.81) and Scala (×1.40 then ×1.96). Go under-uses its second core at 2 vCPU (1.3 of 2.0) and not its third and fourth; Scala fails at 1 and 2 vCPU by refusing connections in the ramp and at 4 vCPU on latency at 3.9 cores. Neither explained. A curve through two points predicted badly for both (−38%, −36%), well for Python 3.15t (0%), tolerably for Elixir (−13%).
- **Java at 4 vCPU is limited by its 3 GiB heap, a deployment setting.** The pod log now does show what was absent at 1 vCPU: thousands of ZGC "Allocation Stall" lines in every attempt including the passing ones, and `Terminating due to java.lang.OutOfMemoryError: Java heap space` at 11,600 (pod restarted). Above 11,400 it loses most sessions (5,000–6,400 closed plus thousands of send timeouts). 11,000 passed at 3.99 of 4.0 cores with added p50 94 ms, so the CPU edge is close anyway. The heap was sized for 1 vCPU and never scaled; allocation is about 0.24 MB/s per session.
- The burst-close behaviour at 1 vCPU (no stalls, no pause) and this one (real allocation stalls) look alike from outside — sessions closed with 1013 in bursts — and have different causes. Only the pod log tells them apart.
- Next: one confirming attempt each for GIL 5,200, Scala 5,500, Java 11,000 (3 attempts, 8 min, 1.5 GB) on the 4-vCPU layout, then restore; then redraw `scaling-to-4-vcpu.png`.

### 2026-12-18 09:25 — 4-vCPU confirmations; scaling chart redrawn; layout restored

- `review-fixes-4vcpu-confirm`, one attempt each on the 4-vCPU layout: Python GIL 5,200 **pass** (added p50 107 ms), Scala 5,500 **pass** (50 ms), Java 11,000 **pass** (91 ms, 0 closed). All three are now confirmed (two passes, fail one or more steps above): GIL 5,200 / ff 5,300; Scala 5,500 / ff 5,600; Java 11,000 / 11,400 split 1–1 / ff 11,500.
- Free-threaded 4,800 vs GIL 5,200 at 4 vCPU is now confirmed on both sides (two passes each; the free-threaded build failed 4,900, 5,000 and 5,100 once each).
- Per vCPU at 4 vCPU, as a share of the 1-vCPU edge: Elixir 76%, Python 3.15t 71%, Python GIL 76%, Scala 69%, Java 74%; Go ≥ 55% (lower bound).
- `comparison_chart_gen.py`: `FOUR_VCPU` replaced with tonight's numbers, `FOUR_VCPU_IS_CURRENT = True`, no curve drawn through a 2-vCPU lower bound (C++, Rust/mio), Rust/Tokio moved to "not measured" (its curve's 16,400 is above the load generator's range), Java's panel says why it is under its curve. `docs/scaling-to-4-vcpu.png` redrawn and looked at. ruff format/check + ty pass. README's 4-vCPU section rewritten to the new numbers (six bullets replacing six; it contradicted the redrawn chart).
- Cluster: standard layout restored twice (helm exit 0 both times, revision 818+), only `stt-inference-server` 3/3 scaled up in `stt-bench`, `llm-lab/vllm` Running with 0 restarts, no search process left. 27 GB free.
- Cluster use since 05:00: 82 attempts (2 + 6 + 7 + 6 + 4 + 2 + 7 + 45 + 3).

### 2026-12-18 13:10 — Corrections to this morning's Java counts; README findings and findings.md rewritten

Found while checking every number for `docs/research/findings.md`:

- **06:06 entry said "6 collapses in 9 for every one-carrier variant" — it is 7 of 9** (DNS cached forever 2 of 3, serial collector 2 of 3, platform pollers 3 of 3). Including the default itself (4 of 5: 04:25 ×3, 05:02 pass, 05:05) the one-carrier total on the fixed image at 1 vCPU is **11 collapses in 14 attempts**.
- **06:24 entry said "0 sessions closed in 8 attempts" at 1 vCPU with two carriers — it is 7** (3,400; 3,600 ×3; 3,700 ×2; 3,800). The "12 attempts at or below the edge, both sizes" in the 06:48 entry is right (6 + 6).
- 09:02 entry said "thousands of allocation-stall lines in every attempt including the passing ones". Checked in the pod logs: the two passing 4-vCPU runs have 172 and 1,767 stalls, median 3–4 ms, max 18–36 ms; the run that exited on heap space has 2,450, max 526 ms. So "hundreds to thousands, short"; the conclusion (heap-bound) stands.
- I repeated the 6-of-9 and an "10 attempts" figure to the owner; corrected in the next message.

Written today (uncommitted): README "What stands out" (6 bullets) and "Takeaways" (5 bullets; the owner's hot take untouched) on the post-review numbers; `docs/research/findings.md` gains 16 findings with confidence labels and a 2026-12-18 status on each of the ten old open questions. `docs/RESULTS.md` is left as the run10 record; the README now says so where it links to it.

### 2026-12-18 17:20 — Hypothesis and prediction: why the hand-written loops lead (not tested)

- Owner asked for a short primer on the styles and a hypothesis for the epoll rows. Written into the README (four definitions, one paragraph) and `docs/research/findings.md` item 17, labelled unresolved.
- Claim: epoll is not the cause (every server is on it); per-frame bookkeeping above it is. One core at 50 frames per client per second: Rust/mio 1.75 µs per frame at 11,400, Rust/Tokio 3.3 µs at 6,100. Both parse with `tungstenite` (checked in both `Cargo.toml` and both `session.rs`), so the 1.5 µs is around the parser, not in it.
- Prediction before any profile: at 6,000 sessions on 1 vCPU, at least a third of Rust/Tokio's CPU is runtime code, and Rust/mio sits near half a core. Confounds named: second thread and HTTP/1.1 in Rust/mio.
- No cluster work. Budget if run later: 2 attempts at fixed load with `perf` in the server pod, about 6 min, under 1 GB.

### 2026-12-18 17:35 — Budget: CPU profiles of both Rust servers at 6,000 sessions (owner approved 17:04)

- **Runs:** Rust/Tokio (`rustClients16`, 16 inference connections, the published row) and Rust/mio (`rustSync`), image tag `review-fixes`, 1 vCPU, by IP, standard layout. Each: 6,000 sessions twice on one pod (`--reuse-pod`). 4 attempts, about 12 min, about 2 GB kept. 27 GB free.
- **Why twice:** `perf record` only during the first attempt (eight 10 s slices, 999 Hz, kernel call chains); reports and syscall counts after it, so symbolising does not take the server's CPU quota while it is judged. Neither attempt is a capacity result.
- **How:** new `scripts/bench/homelab/profile_server.sh` + `profile_in_pod.sh`. The profiler is a **privileged debug container inside the server pod** (`kubectl debug --profile=sysadmin --target=gateway`, Debian slim, `linux-perf` from Debian's repository). It shares that pod's process namespace only and is removed with the pod. Nothing outside `stt-bench` is touched; no node setting is changed. Its CPU counts against the pod's 1-core quota (expected about 1% while recording).
- **Foreign workload:** `llm-lab/vllm` Running, 36 d, 0 restarts. Only the three inference pods in `stt-bench` before the start.
- **Already known from recorded attempts, before the profile:** Rust/mio used 1.0 of 1.0 core at 9,000 and was throttled in 100% of periods, yet passes to 11,400; Rust/Tokio used 0.97 at 4,700. Both sit at the CPU limit far below their edges, so the second half of the 17:20 prediction ("Rust/mio near half a core at 6,000") is probably wrong, and cost per frame is not constant: both loops do more per wake-up as load rises. The 1.75 vs 3.3 µs figures are costs at each server's edge, not at equal load.

### 2026-12-18 17:33 — Profiles of both Rust servers at 6,000 sessions: both predictions wrong; the difference is where the time goes, not how much

Clock note: the two entries above are headed 17:20 and 17:35; they were written at about 17:01 and 17:08.

Campaign `profile-b` (4 attempts, 17:15–17:31, 1.7 GB kept), plus 2 wasted attempts in `profile-review-fixes` where the profiler never recorded (the pod runs as non-root and shares one process namespace, so the server is not PID 1; both fixed in `profile_server.sh`). Raw: `results/homelab/profile/profile-b/*.perf.txt`; summary: `scripts/bench/homelab/profile_summarize.py`. Cluster after: three inference pods only; `llm-lab/vllm` Running, 0 restarts.

| at 6,000 sessions (300,000 frames/s), 1 vCPU | Rust/Tokio (16 conn) | Rust/mio |
|---|---|---|
| CPU used (profile slices at full load) | 0.99–1.00 core | 0.90–0.93 core |
| added p50 | 116–125 ms (at its edge) | 12–13 ms |
| share of samples inside system calls | 44.7% | 72.4% |
| … in `recvfrom` / `epoll_wait` / send | 27.0 / 7.0 / 9.4% | 53.4 / 9.6 / 7.9% |
| `recvfrom` per second | 246–284 k (0.9 per frame) | 299–306 k (1.0 per frame) |
| `epoll_wait` per second | 4.6–5.0 k | 10.2–11.3 k |
| context switches per second | 5–6 | 7.1–7.9 k (two threads) |
| per frame: total / in system calls / outside | 3.3 / 1.5 / 1.8 µs | 3.0 / 2.2 / 0.8 µs |
| self time in symbols named as async runtime | 16.0% (top: `mpsc::list::Rx::pop` 5.5%, `Registration::poll_ready` 4.4%, wakers 3.4%) | none |

- **Prediction 1 (at least a third of Tokio's CPU is runtime code): not met as written.** 16.0% is in symbols that name the runtime. That is a lower bound: 19% of samples sit in symbols under the 0.2% print cut-off, 12.7% is in an unsymbolised libc, and fat LTO inlines library code into callers (`tungstenite` shows as 4.6% in Tokio and not at all in mio, where it is inside `Conn::on_readable`, 8.8%). What can be said without the bucket names: outside system calls Tokio spends 1.8 µs per frame and mio 0.8 µs.
- **Prediction 2 (Rust/mio near half a core): wrong.** 0.90–0.93 core at 6,000. The runner's own figure for the profiled attempt was 0.72 (its samples include the ramp).
- **The surprise:** at the same load the two servers use almost the same CPU and make the same number of receive calls per frame. Tokio is at its edge there and mio is at 13 ms, because mio's cost is 72% kernel receive work. Arithmetic says that part must shrink per frame as load rises: mio passes 11,400 on one core, 1.75 µs per frame in total, less than the 2.2 µs it spends in system calls per frame at 6,000. Tokio's 1.8 µs outside the kernel does not have that property and is more than mio's whole budget at its edge. **Not measured yet**: that needs a mio profile near 11,400 (next entry).
- **Method notes.** (a) The profiler perturbs a server at its edge: Tokio failed its gates in the profiled attempt (0.90 core to the server by the runner's count, the rest to `perf record`) and passed in the next one. Neither attempt is a capacity result. (b) `perf report` prints "9K" for sample counts; the summarizer uses the event count. (c) System-call time is inclusive of softirq work that lands while the call is on the stack, so "in `recvfrom`" includes some packet receive and ACK processing. (d) Kernel symbols in mio's top list include conntrack and nftables (`__nf_conntrack_find_get` 2.9%, `nft_do_chain` 2.6%): pod networking is part of every server's per-frame cost on this node.

**Budget, next:** Rust/mio at 11,000, twice on one pod, campaign `profile-c`. 2 attempts, about 8 min, about 1.5 GB. Prediction: receive calls per frame fall well below 1.0 and time in system calls per frame falls below 1.0 µs.

### 2026-12-18 17:43 — Rust/mio profiled at 11,000: it reads 3.4 frames per receive call there; one prediction held, one did not

Campaign `profile-c`, 2 attempts (17:33–17:42), 1.6 GB kept; first attempt FAIL while recorded (error rate, newest p95; 1.23 cores counted for the pod, profiler included), second PASS at added p50 101 ms. Cluster after: three inference pods; `llm-lab/vllm` Running, 0 restarts. 25 GB free.

- 550,000 frames/s on 1.00 core = 1.82 µs per frame: 67.5% inside system calls (1.23 µs: `recvfrom` 42.3%, `sendto` 14.8%, `epoll_wait` 9.1%), 0.59 µs outside. `recvfrom` 153–173 k/s = 0.28–0.31 per frame (1.01 at 6,000); `epoll_wait` 3.9–4.2 k/s (10–11 k at 6,000). Inference thread 17.2% of samples (8.7% at 6,000).
- Prediction "receive calls per frame well below 1.0": held. Prediction "system-call time per frame below 1.0 µs": not met (1.23).
- Edge against edge: Tokio 3.33 µs per frame (1.49 in system calls, 1.84 outside), mio 1.82 (1.23, 0.59). Of the 1.51 µs gap, 1.25 is outside system calls. And Tokio at its edge still makes 0.90 receive calls per frame: it does not get the batching that halves mio's kernel cost per frame.
- So the 17:01 hypothesis is half right: per-frame bookkeeping outside the kernel is most of it, but the size I guessed for the named runtime share was too high, and I had not thought of the second effect at all (the single loop turns lateness into larger reads; the async server's lateness goes somewhere that does not make frames cheaper — where was not examined).
- README paragraph and findings item 17 rewritten from "hypothesis, nothing profiled" to these numbers. Not committed.
- Next if wanted, none run: the same pair for OCaml (epoll vs Async); a Tokio variant with one task per session and no per-frame channel check, to see how much of the 1.25 µs is this server's code rather than the runtime; a thread-per-connection Rust server for the third style.

### 2026-12-18 17:53 — Prediction and budget: a leaner async Rust session loop (owner approved 17:51)

**Question.** Is Rust/Tokio's 1.25 µs per frame outside the kernel the cost of an async runtime, or of how this server was written? The headline claim in the README ("how the server is written matters more than the language") rests on the answer.

**The variant** (`SESSION_LOOP=lean`, same image, default path unchanged): one task per session instead of two; no channel between them (the default polls it on every loop turn: `mpsc::list::Rx::pop`, 5.5% of samples); no mutex; frames copied into one contiguous buffer instead of a `Vec` of `Bytes` that each pin a read buffer; the inference call is a future inside the session task. Kept, so it is still the async style and still like the others: Tokio, axum's WebSocket, a real per-session timer, one request in flight per session, reqwest over HTTP/2 with 16 connections.

**Prediction, before any code runs.** Edge at 1 vCPU **6,600–7,300** (default: 6,100), so +8% to +20%; the gap to Rust/mio stays at 1.55× or more. Reasoning: what the variant removes is about 0.3–0.5 µs of the 3.3 µs per frame (the channel poll 0.18, lock and `Bytes` bookkeeping the rest); task wake-up, readiness check, axum/tungstenite layers and the receive call per frame all remain.
- **I am wrong in the interesting direction if it passes 8,500:** then the README's claim is mostly about what the agent wrote, not about async.
- **I am wrong the other way if it stays at or below 6,200:** then I told the owner the agent's choices mattered and they did not.

**Budget.** One image build on the node (new tag `lean-tokio`, the published `review-fixes` image is not touched; registry push), cluster conformance for the variant, a control point for the default on the new image (6,100 and 6,200), one search for the variant (about 8 attempts), one profile (2 attempts). About 14 attempts, 45 min, 6 GB; 25 GB free. Foreign workload: `llm-lab/vllm`.

### 2026-12-18 18:33 — Lean async Rust loop: confirmed 7,400 at 1 vCPU (default 6,100), +21%; my range was 6,600–7,300

Image `lean-tokio` (built on the node 17:56, 46 s; `review-fixes` untouched). Same image, one variable (`SESSION_LOOP`), 16 inference connections, by IP.

- **Checks before measuring:** crate gates (fmt, clippy `-D warnings`, 11 tests incl. 3 new for the frame buffer). Independent review (`review-lean-tokio`, Opus 5.5 medium, read-only, given the code and not my reasoning): no protocol difference, one-in-flight holds, every `select!` branch cancel-safe. Two low-severity differences it found, not changed: buffered frames are read before the flush timer is checked (later, larger flushes under backlog — the hand-written server orders its loop the same way), and no tick or new request while a partial is being written to a slow reader. It also listed three changes to the default path against the last commit (current-thread runtime at one worker, 4 KiB read buffer, lateness definition); those predate today and the control below shows the default is unchanged. Cluster conformance: default loop ok, lean loop ok. Start-up log of the searched pod: `session_loop="lean" inference_http_clients=16 worker_threads=1`.
- **Control, default loop on the new image** (`lean-tokio-ctl`): 6,100 pass (added p50 110 ms), 6,200 fail (116 ms). Same edge as the published row.
- **Lean loop** (`lean-tokio-edge`, 8 attempts, 18:07–18:33, 4.3 GB): 7,000 pass (90 ms), 7,400 pass twice (106, 109), 7,500 pass then fail (111, 112), 7,600 fail (114), 7,800 fail (156), 8,000 fail (181, one lost session). **Confirmed 7,400, borderline 7,500, first fail 7,600**, bounded by the server (1.0 of 1.0 core).
- **Against the prediction (17:53):** range 6,600–7,300, result 7,400 — one search step above the top. "Gap to Rust/mio stays at 1.55× or more": it is 11,400 / 7,400 = 1.54×. Both a hair off, same direction: I underestimated what the per-frame channel check, lock and buffer handling cost. Neither falsifier was hit (8,500 or more; 6,200 or less).
- **What it means.** Of the 5,300 clients between Rust/Tokio and Rust/mio, 1,300 (a quarter) came from how the agent wrote the async server; the rest remains after the obvious waste is gone. The README's "1.9× in Rust" for style overstates it: with a lean async loop it is 1.5×, the same as the OCaml pairs (1.5–1.6×).
- Cost so far: 12 attempts (2 conformance runs aside), 24 GB free. Running now: profile of the lean loop at 7,400 (`profile-lean`, 2 attempts).

### 2026-12-18 18:42 — Lean loop profiled at 7,400: 2.7 µs per frame; what remains against Rust/mio is all outside the kernel

Campaign `profile-lean`, 2 attempts (18:33–18:41), neither a capacity result. Cluster after: three inference pods (restarted by the conformance run at 17:57, as every conformance run does), one completed conformance Job pod that expires on its own; `llm-lab/vllm` Running, 0 restarts. 24 GB free. Today's lean-loop work: 14 attempts, as budgeted.

- 370,000 frames/s on 1.00 core = 2.70 µs per frame: 47.0% in system calls (1.27 µs), 1.43 µs outside. `recvfrom` 222–229 k/s = 0.61 per frame (default loop 0.90). `mpsc::list::Rx::pop` is gone from the profile; named runtime share 13.3% (default 16.0%); `Sleep::poll` appears at 2.1% — the timer is now polled in the session task on every turn, as expected.
- Against the default loop: −0.41 µs outside the kernel (my estimate was 0.3–0.5) and −0.22 µs inside it, which I did not predict: reading the frames already buffered before yielding means fewer receive calls per frame.
- Against Rust/mio at its edge: +0.88 µs per frame, 0.84 of it outside system calls.
- README: the "1.9× in Rust" sentence now says 1.5–1.9× with a pointer; the "why" paragraph is a three-row table and four bullets; one sentence added to the second takeaway. findings.md item 17 rewritten with the lean column and all five predictions. Nothing committed. The README results table still shows the default loop (6,100): replacing it is the owner's call (line count, 2-vCPU re-measure).

### 2026-12-18 19:47 — Lean loop added to the two 1-vCPU charts as a second marker (owner asked 19:45)

- `comparison_chart_gen.py`: new `REWRITTEN` table (Rust/Tokio: 7,400 sessions, 647 lines). Scatter: hollow circle joined to the published point by a dashed arrow, labelled, with a legend entry. Bars: dashed outline from 6,100 to 7,400 on the 1-vCPU bar, legend says 2 vCPU not measured. `RUNTIMES`, the Pareto set, the scaling chart and the README table are unchanged: the row stays the default loop.
- 647 lines is the count if the lean loop replaced the default one (default loop's three functions, `request_partial`, `concat_pcm`, `Frame` and the switch removed, then `loc_count.code_lines`); with both loops in the tree `loc_count.py` reports 801 for rust-axum, which is not what either server needs. The LoC table in the README still says 644.
- Regenerated `docs/loc-vs-capacity.png` and `docs/capacity-by-vcpu.png`; viewed both, no label collisions. ruff format/check, ty and the analysis tests pass.

### 2026-12-19 00:57 — Owner: drop the old async Rust loop, the lean one becomes the server. Budget for re-measuring the row

Owner (00:54): "let's remove the old one … why do we even keep it around?" Agreed: every other row is the server after its fixes, so this one should be too; my "no other server had a profile-guided rewrite" objection applies equally to every per-server fix already in the table.

- **Code:** `session_lean.rs` merged into `session.rs`; the two-task loop, its channel, mutex and semaphore, `Frame`, `concat_pcm`, the old `request_partial`, the `InferenceContext` closure and the `SESSION_LOOP` switch are deleted. `request_batch` is now `request_partial(context, batch, flush_lateness_ms)`; on error the session fills in `gateway_buffer_frames`. Crate gates: fmt, clippy `-D warnings`, 10 tests. `loc_count.py`: **617 lines** (was 644). The two-loop source as measured in image `lean-tokio` is kept in `results/homelab/rust-axum-two-loops-src/`.
- **Budget** (image tag `lean-only`, built on the node; `scripts/bench/homelab/lean_tokio_chain.sh row`): conformance; 1 vCPU with 16 connections at 7,400 ×2 and 7,600 (3 attempts); 1 vCPU at the default 512 connections, search from 6,500 (at most 6); 2 vCPU with 16 connections, search from 12,000 (at most 6). At most 15 attempts, about 40 min, about 7 GB; 24 GB free. CPUs: standard layout. Foreign workload: `llm-lab/vllm` (GPU), untouched.
- **Predictions:** 7,400 confirms again (the code is the same loop). Default 512 connections: 6,300–6,800 (the old loop lost 13% to that setting). 2 vCPU: above the load generator's clean range, so a lower bound near 12,400, like Rust/mio and C++.
- 01:51 — first pass done (15 attempts, 01:00–01:51, 9.3 GB; 21 GB free). 1 vCPU, 16 connections: 7,400 pass twice (104, 101 ms), 7,600 fail → **confirmed 7,400**. Default 512 connections: 6,500 pass then fail, 6,600 fail → nothing confirmed yet. 2 vCPU: 10,200, 10,600, 10,800 pass once each, 11,000 and 11,100 fail on error rate alone (added p50 45 ms), 12,000 fail on everything. **Follow-up budget:** 10,800 at 2 vCPU once more, 6,400 twice at the default: 3 attempts, 8 min, 2 GB.
- 02:02 — follow-ups: 2 vCPU 10,800 passes again → **confirmed 10,800** (11,000 fails). Default 512 connections at 1 vCPU: 6,400 passes twice → **confirmed 6,400** (6,500 split, 6,600 fails). One more budget row so the † footnote is complete: 2 vCPU at the default 512 connections (`rust-2vcpu`), search from 10,800, at most 6 attempts, 15 min, 5 GB; 19 GB free.
- 02:24 — 2 vCPU at the default 512 connections (`lean-only-default2v`, 6 attempts): 10,800, 11,600 and 11,800 pass once each, 12,000 fails on latency (added p50 141 ms), 12,400 is INVALID twice (load generator lag; the server restarted once). **The default beats the tuned setting at 2 vCPU** (11,800 against 10,800 with 16 connections, which stops on inference-call errors, not latency). One more attempt to confirm 11,800 (3 min, 1 GB; 19 GB free).
- 02:29 — 11,800 passes again at the default 512 connections, 2 vCPU → **confirmed 11,800** (12,000 fails). Row as published: 16 connections, 7,400 / 10,800 (1.46×), 617 lines; † footnote carries the default's 6,400 / 11,800. README table, "what stands out", the "why" table, takeaways and all three charts updated; hollow marker and its code removed. Totals for the row: 23 attempts, 01:00–02:27, 17 GB; 19 GB free; cluster idle on the standard layout, `llm-lab/vllm` untouched.
- Gates before committing (`just check`, run piecewise because it stops at the first failure): doctor, Python, analysis, TypeScript, Elixir, Java, Scala and both OCaml pass; Rust fmt, clippy and 295 tests pass; Go lint and tests (with the race detector) pass. **Three failures, none from these changes:** `govulncheck` flags four advisories in the pinned Go 1.26.10 standard library (fixed in 1.26.12); `cargo deny` flags new advisories and a yanked `chacha20` in pinned crates; the C++ gate cannot link on this Mac (the pinned LLVM linker cannot read the macOS 27.3 SDK), though the image builds and passes conformance on the node. Pin bumps are the owner's call.
- Prediction record for this entry: "7,400 confirms" held; "default 512 at 1 vCPU lands at 6,300–6,800" held (6,400); "2 vCPU is a lower bound near 12,400" wrong: 10,800 with 16 connections, bounded by inference-call errors.

### 2026-12-19 02:30 — Findings updated for the new async Rust row; why 16 connections lose at 2 vCPU

- Committed (owner asked 02:06; nothing pushed): server review fixes; the async Rust rewrite; harness scripts; README, charts, findings and this log.
- **Observed, not isolated:** with 16 connections the three simulator replicas get uneven load, because the Service balances per TCP connection. Ledger sizes per replica: 11.4 / 5.0 / 23.3 MB in the failing 2-vCPU attempt at 11,000 (59% on one replica), 7.3 / 17.1 / 14.6 in a passing 10,800; 15.3 / 13.3 / 13.2 with 512 connections at 11,800. With 512 connections there were no errored flushes in any attempt up to 12,000. I have not matched failed calls to the busy replica.
- Doubt this raises about earlier numbers: any server measured with few connections at loads where the simulator, not the server, is close to its limit could be seeing replica luck (Go at 16 connections and 4 vCPU is the obvious candidate). 1-vCPU edges are less exposed: the server's CPU binds first there, and 7,400 reproduced on two images.
- findings.md: items 1, 8 and 17 amended, new item 18 (the row at both settings and sizes, the correlate, what it changes). `services/rust-axum/BENCHMARK.md`: new 12-19 section.
- Next step worth its cost (not run): one 2-vCPU attempt at 11,000 with 15 or 18 connections, or with the simulator as one 4-core pod, to see whether the error wall moves with the spread.

### 2026-12-19 07:13 — Budget and predictions: is the 16-connection error wall the replica spread? (owner: "Yes!! Run them!!" 07:11)

- **Question:** at 2 vCPU, Rust/Tokio with 16 connections fails at 11,000 on inference-call errors while 512 connections pass 11,800. Is that the uneven landing of 16 connections on three simulator replicas, or 16 connections being too few in themselves?
- **Runs** (`scripts/bench/homelab/replica_spread_check.sh`, six attempts, about 16 min, about 5 GB; 19 GB free; standard CPUs):
  1. Rust/Tokio, 16 connections, 2 vCPU, simulator as **one** replica on the same four CPUs (`bisect_v2.py --inference-replicas 1`, new): 11,000 and 11,400.
  2. Go, 16 connections, 2 vCPU, one replica: 7,000 and 7,400 (on three replicas 6,900 passes and 7,000 fails with errors on 1.3 of 2 cores, the unexplained "dip").
  3. Rust/Tokio, **64** connections, 2 vCPU, standard three replicas: 11,000 and 11,400. Runs last, so the simulator is back on three replicas afterwards.
- **Predictions:** (1) no errored flushes at 11,000 with one replica: 70%. (2) Go passes 7,000 with one replica: 40% — its failure also has latency gates in it, so I expect the dip to be mostly Go's own. (3) 64 connections pass 11,000 with no errors: 75%.
- Not a capacity result for any row: one attempt per point, a changed simulator layout in (1) and (2).

### 2026-12-19 07:36 — Replica spread ruled out: 16 connections are too few in themselves at 2 vCPU. My explanation was wrong

Six attempts, 07:13–07:35, 4 GB; simulator back on three replicas (checked); `llm-lab/vllm` untouched; 18 GB free.

| Run | Sessions | Verdict | Errored flushes | Added p50 | Requests per replica (ledger MB) |
|---|---:|---|---:|---:|---|
| Rust/Tokio, 16 connections, **one** replica | 11,000 | FAIL, error rate only | 518 | 43 ms | 39.6 |
| same | 11,400 | FAIL, error rate and newest p95 | 11,229 | 83 ms | 40.6 |
| Go, 16 connections, one replica | 7,000 | PASS | 0 | 79 ms | 25.4 |
| same | 7,400 | FAIL on every gate, one-in-flight overlap seen | 3,772 | 336 ms | 25.1 |
| Rust/Tokio, **64** connections, three replicas | 11,000 | PASS | 0 | 42 ms | 13.0 / 16.1 / 10.5 |
| same | 11,400 | FAIL on latency | 0 | 139 ms | 14.6 / 12.7 / 13.3 |

- **Prediction 1 (70%: errors vanish with one replica): wrong.** With a single replica there is no spread to be uneven, and the calls still fail at 11,000. The uneven ledgers I recorded at 02:40 were real but not the cause.
- **Prediction 3 (75%: 64 connections pass 11,000 with no errors): held.** So the limit is the number of connections. Untested hypothesis for the mechanism: each HTTP/2 connection to the simulator carries about 690 sessions at 11,000, the simulator accepts hyper's default of 200 concurrent streams per connection, and a 2-vCPU server that is throttled a quarter of the time releases its flushes in bursts, so requests queue for a stream and a few pass the client's 2 s timeout. Nothing here measures stream queueing.
- **Prediction 2 (40%: Go passes 7,000 on one replica): it passed, once,** but 7,400 fails on everything, so this is one step of movement (6,900 confirmed → 7,000 passed once), inside noise. Go's 2-vCPU dip is not the replica layout. Still unexplained.
- Retracted from findings item 18: "this may touch other servers that run few connections" as a replica-luck doubt. What stands: few connections can cap a server that has CPU to spare; how they land on replicas does not matter here.
- **Next, running now** (owner's standing go-ahead; 6 attempts, 16 min, 5 GB): is 64 connections good at both sizes? 1 vCPU at 7,400 ×2 and 7,600; 2 vCPU at 11,000, 11,200 ×2. Prediction: 1 vCPU lands between the 16-connection and 512-connection edges, 6,800–7,400, so 7,400 fails at least once (60%).

### 2026-12-19 07:58 — 64 connections: worse on one core, better on two. No single setting wins both

Six attempts (`lean-only-c64`, 07:37–07:55, 4 GB; 17 GB free; cluster idle on the standard layout, `llm-lab/vllm` untouched).

- 1 vCPU, 64 connections: 7,400 fails twice (added p50 121 and 124 ms), 7,600 fails (131). Edge below 7,400, not searched. Prediction (60%: fails at least once) held.
- 2 vCPU, 64 connections: 11,000 passes (second time), 11,200 passes twice, 11,400 failed on latency earlier → **confirmed 11,200**, no failed inference calls anywhere.
- So the three settings line up monotonically in opposite directions: 16 / 64 / 512 → 7,400 / <7,400 / 6,400 on one core and 10,800 / 11,200 / 11,800 on two. The row stays at 16.
- findings.md item 18 rewritten: replica explanation retracted with the single-replica evidence, the 64-connection column added, Go's dip marked still unexplained. `services/rust-axum/BENCHMARK.md` gains the 64-connection rows. README needs no change: its footnote and takeaway say the setting flips with size, which holds.
- Stopping here. Not worth more attempts now: the exact 1-vCPU edge at 64, and a direct look at HTTP/2 stream queueing (would need a counter in the server or the simulator).

### 2026-12-21 00:25 — Repository tidied for readers; files moved (no measurement)

Owner asked for a repo a human can read, with the detail kept for agents. Nothing was measured and no result changed.

- `README.md`: 150 lines to 91. The profile table, the 4-vCPU section, the setting-dependent rows and the long takeaways moved to `docs/RESULTS.md`, which now describes the post-review numbers.
- Moved to `docs/research/archive/`: the run10 results page (`RESULTS-run10.md`), `oxcaml-bottleneck-plan.md`, `OXCAML_EPOLL_PERF_PLAN.md`, `WS_EVAL_OBSERVABILITY_CAUSALITY.md`, the draft `patterns-1vcpu.png`.
- Moved to `scripts/bench/homelab/campaigns/`: `run10_campaign.sh`, `full-pass.sh`, `amdahl4_campaign.sh`, `go_remeasure.sh`, the seven `review_fixes_*` scripts, `lean_tokio_chain.sh`, `replica_spread_check.sh`. Entries above this one cite them at their old path, `scripts/bench/homelab/`.
- New: `docs/README.md` (index) and `scripts/bench/homelab/README.md`.
- Local `main` is the squash of `harness-v2` (`dc53c6d`, 2026-12-19) plus these commits; nothing pushed. The node `cezar-4090` was NotReady when last checked (2026-12-20 19:57, pods pending for 29 h), so nothing can be measured until it is back.

### 2026-12-21 14:32 — Per-server BENCHMARK.md files rewritten to the current numbers (no measurement)

- Found while trimming: 11 of the 13 `services/*/BENCHMARK.md` files still headed run9 (2026-11-04) as "current README numbers" and had no post-review result at all. Only `rust-axum` and `ocaml-epoll` were current.
- Each file now has the same shape: current result (holds, first fail, failing gate, server CPU at the fail, the setting where one matters), three to five server-specific notes, and one table of how the number moved across harness changes. 1,258 lines → 420.
- Sources: `results/homelab/v2/*/<key>.result.json` for edges, gates and CPU; findings items 6, 8, 11, 13, 14, 15 and the LOG entries of 12-17/18 for the notes; the old files for the pre-review rows.
- The old files moved unchanged, apart from an "Archived" banner, to `docs/research/archive/benchmark-notes/<service>.md`.
- Not re-derived: the 2026-10-28 and run3/run4 rows are copied from the old files' tables.

### 2026-12-23 16:15 — README reworked around two charts; three claims corrected (no measurement)

- New README charts: `capacity-by-vcpu.png` (now ranked bars at 1 vCPU with a dot at 2, event loops highlighted) and `what-moved-the-numbers.png` (style, code review, one setting, load-generator fix, each before/after). The lines-of-code scatter moved to `docs/RESULTS.md`.
- Corrected: "how the server is written matters more than the language". Within a language the event loop is worth about 1.5×, but within async tasks the languages spread 4.4× (Python 1,700, Rust 7,400). Finding 1 reworded.
- Corrected: "fixing the load generator raised every number by 8–102%". That step also upgraded k3s (open surprise 2), so the README now cites the clean case instead: Bun, same image, 3,900 by name and 5,900 by address.
- Corrected: "a second vCPU never gave 2×" is limited to the seven servers with a measured edge at both sizes; Rust/mio and C++ are lower bounds at 2 vCPU.

### 2026-12-27 21:25 — A gateway in Rattle, with a proved core: the proof found none of the real bugs (no capacity measurement)

- **Question:** can an agent write this gateway in a language it has never seen, and does formal verification help to get it right? Rattle is Anthropic's Rust-like language with a proof checker, published 2026-12-17.
- **Expected:** not recorded.
- **Ran:** one agent (no prior knowledge of Rattle) built `services/rattle`, uncommitted on the branch `worktree-rattle-gateway`. Everything was local on an Apple Silicon Mac, with the gateway in `linux/amd64` containers under Rosetta. The proof covers `core`, which decides when to send: 74 of about 988 lines of production code, plus 67 lines of specs and proofs. The rest, libraries included, is built without checking proofs.
- **Happened:** first conformance pass 39 minutes after the start (19:55 → 20:34), and the core's proof was accepted at 20:37. The human gave two approvals and no debugging help. The checker accepts the core and refuses seven versions broken on purpose.

| Problem | Found by | Could a proof have caught it? |
|---|---|---|
| Every Rattle server crashed after a few connections, a fault in Rosetta | conformance tests | No. A proof assumes that the machine works as described |
| A first message with invalid text closed with 1007, not 1002 | tests over real sockets | Yes, if someone had thought to specify that case |
| A silently dead inference connection was used again after every timeout | code review by an independent agent | Only with a spec about recovering in the end, which is harder to state and prove |
| The core's contracts allowed a version that refuses every frame | the same code review | No. This was a hole in the spec itself |

- **Surprise:** the checker's one complaint was a condition that the code already met and the contract didn't state. All the real bugs were outside the proved part, so this doesn't show that proofs miss bugs. It shows that they say nothing about what isn't specified.
- **What the proof adds:** for every order of events, the core gives out no second batch until it is told that the first request is over, skips or repeats no frame number, and holds at most 1,000 frames. That the surrounding code tells it the truth is tested, not proved.
- **Reading, for Story C:** proofs cover every input, but only for the properties written down and the world assumed. End-to-end tests cover only the cases that run, but on the real network, libraries and machine. The human's work moves to deciding what "correct" means, and a proof language doesn't do that part.
- **Doubts:** one build by one agent, so an anecdote. The proof covers about 7% of the code. The compiler, which also checks the proof, is a third party's unsigned build. Nothing ran on real x86-64 hardware. When this was written, the full `just conformance`, the proof build from the pinned Dockerfile and a second review were still running; their results go in a new entry.
- **Figure idea:** a grid of the problems against what found each (compiler, proof, unit tests, socket tests, conformance, review). It needs the same bookkeeping for the other servers.
- **Source:** `services/rattle/BENCHMARK.md` (Agent Build Log), `services/rattle/core/`, `services/rattle/tests/mutants.sh`.

### 2026-12-27 21:27 — Rattle from its user's side: the agent's own impressions (opinion, no measurement)

- **Question** (owner's): Rattle is made for agents, so the agent is its user. What is it like to use?
- **Expected:** not recorded.
- **Ran:** nothing new. This is the impression of the agent that built the gateway in the entry above, given when asked, in the same session.
- **What helped:**
  - The repository has an `AGENTS.md` and skill files for agents. They and the library sources were enough for a first program after 22 minutes.
  - Errors point to the exact line and often name the fix. A refused proof shows the values that break it.
  - A build without proofs says so: "this build checks no proof, so no theorem covers it". That makes it harder to overclaim.
  - An agent can write a weak test without noticing, but it can't argue with a refused theorem.
- **What didn't:**
  - Nothing said that the spec was weak. The agent wrote both code and spec, so one blind spot can be in both. Breaking the code on purpose helped, but that script had to be written by hand (`services/rattle/tests/mutants.sh`), and it had missed the version that refuses every frame until the review pointed it out.
  - Proofs are slow: about 10 minutes cold, against about 2 seconds for the unit tests. So the tests, not the proof, guided the work from step to step.
  - No official compiler binary, and x86-64 Linux only. The hardest bug came from emulating that on a Mac.
- **Tests:** the unit tests were quick to write and run, because time and network data are passed in as plain values. The most valuable tool was the conformance suite, which is this repository's, not Rattle's. The agent building the gateway didn't write it, so it didn't share that agent's blind spots.
- **Verdict:** would use it again for a small core with tricky orderings, not yet for a whole service.
- **Surprise:** a language made for agents doesn't take the human out. The owner needn't answer questions about Rattle, but only the owner can say what "correct" means, and the conformance suite is where that was already written down.
- **Doubts:** an agent's account of its own experience is weak evidence, from one session, and Rattle and the agent have the same maker. The times are measured, the rest is judgment.
- **Next, if this becomes a claim:** give fresh agents the same spec in Rattle and in Rust, and count the defects that reach conformance and review.
- **Source:** the entry above and `services/rattle/BENCHMARK.md`.

### 2026-12-27 21:53 — Prediction before Rattle's first capacity run, and a changed node

- **Question:** how many streams does the first working Rattle gateway hold, untuned, next to Rust on Tokio, which is the closest in design (one task per connection, HTTP/2 to the simulator)?
- **Expected** (the agent's, written before any load on real hardware):
  - 1 vCPU: 4,000 to 7,000, so below Rust + Tokio's 7,400. Held loosely. Against it: it re-arms its timer and polls four sources on every wake-up, its library is ten days old, and arithmetic is checked. For it: small buffers, one copy of each frame, and only 32 connections to the simulator.
  - Idle memory well below the 260 MiB seen under Rosetta (70%).
  - Conformance passes on real x86-64 without a change (90%).
- **The node changed:** the owner removed the GPU from `cezar-4090`, and the vLLM pod that used to run beside the benchmark can't start without it. The removal also renamed the network port, which kept k3s from starting until that name was changed in its settings.
- **Control, before Rattle:** Rust + Tokio with 16 connections at 1 vCPU, at its confirmed 7,400. If that no longer passes, or passes with much more to spare, Rattle can't be compared with the existing table until the servers around it are measured again.
- **Rule for the comparison:** the first number stays as "first working version". Tuned versions get their own rows.
- **Ran:** nothing yet.
- **Source:** `scripts/bench/homelab/sweep.py` (`rattle`, `rustClients16`), `charts/stt-bench/values.yaml`.

### 2026-12-27 22:08 — Rattle passes every local check; the second review and a full disk (no capacity measurement)

Results of what was still running in the 21:25 entry above.

- **Full `just conformance`:** all 15 gateways pass the seven cases, Rattle included. This was the second try.
- **Proof in the pinned Docker build, without network:** proved, and all seven broken versions refused. Also the second try, 14 minutes.
- **Final gateway image:** unit tests, 16 of 16 socket tests in one run, and conformance three times. Its binary is identical to the development build.
- **The first tries failed because of the agent.** It ran the proof build beside `just conformance` without checking Docker's disk, and both ended with "No space left on device". The notifications for both said exit code 0, because the last command of each script succeeded; only the logs showed the failure. The agent had by then told the owner that the conformance run had survived.
- **Second review** (one agent for the code, one for the tests and the write-up, a third to refute the findings): nothing wrong in the gateway's code, and eight valid problems elsewhere. One test passed a gateway whose flush timer drifts by the inference time. Another could have passed one that reads without limit but slowly. Some time limits were too tight for a busy machine. Several statements in `BENCHMARK.md` were wrong or too general. A gateway broken in each of the first two ways now fails its test.
- **Surprise:** by the second round, the weak spot was no longer the code but the evidence for it: the tests, the claims and the exit codes.
- **Doubts:** still only emulated, and nothing measured under load.
- **Source:** `services/rattle/BENCHMARK.md`, `services/rattle/tests/`.

### 2026-12-27 22:54 — Rattle's first capacity result: 4,800 streams at 1 vCPU, untuned

- **Question and prediction:** the 21:53 entry (4,000 to 7,000).
- **Control:** Rust + Tokio, 16 connections, image `lean-only`: 7,400 pass twice (added p50 91 and 90 ms, published run 104 and 101), and 7,600 pass once, which failed in the published run. So the node is comparable and a little faster than when the table was measured. One pass isn't a new edge for Rust. A difference of a few percent between Rattle and the table shouldn't be read as real.
- **Ran:** `bisect_v2.py rattle --prior 5500`, image `rattle-first` (`sha256:516b8be3…`), by IP, standard layout, 7 attempts, 22:34–22:52. The affinity of the running processes was read from `/proc`: server 0,2, load generator 4-11, inference 12-15.

| Streams | Result | Added p50 | Failed gates |
|---|---|---|---|
| 1,400 | pass | 17 ms | |
| 4,700 | pass | 36 ms | |
| 4,800 | pass, pass | 42, 44 ms | |
| 4,900 | fail | 65 ms | newest p95 |
| 5,100 | fail | 76 ms | newest p95 |
| 5,500 | fail | 125 ms | error rate, frame p95, newest and oldest p50 and p95 |

- **Confirmed 4,800, first fail 4,900**, bounded by the server. That is 65% of Rust + Tokio's published 7,400 and 2.8 times Python's 1,700. At the edge the median hardly moves, but added p95 goes from 117 to 316 ms.
- **Predictions:** capacity in range. Idle memory "well below 260 MiB" held: about 1 MiB just after the start, before any session. "Conformance passes on real x86-64 without a change" held: the server's code didn't change, only its image build.
- **Surprise:** the server used its whole vCPU at 1,400 streams too. So CPU use says nothing about how close it is to its edge, and part of that CPU isn't real work. Two read-only agents looked for the cause in the code; what they found is a hypothesis until it's profiled.
- **Different from the published setup:**
  - Cluster DNS ran on the Orin, because the `2080` node, its usual home, is offline. The load generator connects by IP, and Rattle looks the simulator up once, at startup.
  - metrics-server was down with that node, so the CPU use of unrelated pods wasn't recorded.
  - `docker/rattle.Dockerfile` got a `bazel shutdown`, because the node's rootless builder shares processes between steps.
- **Source:** `results/homelab/v2/rattle-control`, `results/homelab/v2/rattle-first` (local). The gateway is commit `29ca26a`.

### 2026-12-27 23:18 — Rust/mio: are the three payload copies worth removing? Profile read, predictions (owner asked 23:09)

**Question.** `services/rust-sync` copies every payload three times (frame to batch, batch to the inference thread, batch to the HTTP request), 960 MB/s at 10,000 sessions. Does removing copies raise the edge, and if so which removal does it?

**What the existing profile says** (`profile-c`, 11,000 sessions, image `review-fixes`; libc addresses resolved against the image's own libc 2.36-9+deb12u13):

- 72% of samples are in system calls: `recvfrom` 52%, `epoll_wait` 10%, `sendto` 8%.
- The two whole-batch copies are the only `memcpy`s long enough to use `rep movsb`: **2.8%**. They also make glibc grow and trim the heap (834 `brk`/s, 26,000 page faults/s), which is a cost of the allocation, not of the copy.
- `Conn::on_readable` (unmask, first copy, bookkeeping) 8.3%, `bytes` reference counting 1.4%.
- **6.7% is one `lock cmpxchg` in glibc's `recv`** (`__pthread_enable_asynccancel`): `recv` is a thread cancellation point, and with a second thread running every call pays for it. Not on the copy list.
- `_copy_from_iter`, the only cost `MSG_ZEROCOPY` could remove from a send, is 0.4%.

**Variants**, each on top of the one before, same builder and base image: `base` (unchanged source), `owned` (batch buffer changes hands and carries the HTTP head in free space in front; no batch copy, no allocation per flush), `direct` (all connections read into one shared buffer; audio frames are unmasked there and appended to the batch, everything else goes to `tungstenite`), `raw` (`recvfrom` without the cancellation point).

**Predictions, before any variant ran.** `owned` 11,600–11,900. `direct` 12,200–12,800. `raw` a further 3–6%, which is at or past the load generator's clean limit (about 12,500). `writev` against head-in-front: no difference that a capacity test can see; decided by a small benchmark of the send path alone. I am wrong in an interesting way if `owned` alone gains more than 6% (then copying was the bottleneck after all) or if `direct` gains nothing.

### 2026-12-27 23:20 — Rattle's profile, and predictions for two changes

- **Ran:** `profile_server.sh` on image `rattle-first` at 1,400 and 4,800 streams (campaigns `rattle-first-profile-1400` and `-4800`). All four attempts passed, but they aren't capacity evidence, since a profiler was attached. Shares below are of the server's CPU at steady load.

| | 1,400 | 4,800 |
|---|---|---|
| Rattle code | 76% | 36% |
| `read` system calls, with what they do in the kernel | 12% | 45% |
| `read` calls per audio frame | 2.1 | 2.0 |
| `epoll_wait` calls per second | 79,000 | 7,000 |
| Polls that wait for an inference response (`Answer::response`) | 5.6% | 0.4% |

- **Full CPU at 1,400, explained:** a request that waits for its response wakes itself on every poll. rattle-h2 stores the new waker and calls the one it replaces, which belongs to the same task. The task queue is then never empty. With no streams the server uses about 0.01% of a core, so it isn't a constant spin.
- **It isn't what limits capacity.** Real work crowds the self-waking out: by the ratio of the two `Answer::response` shares it costs about 5% at 4,800.
- **The largest cost at the edge is reading.** Every frame takes two `read` calls, and the second finds nothing. Rust + mio had the same and got a fix.
- **Refuted:** that each clock read is a system call. The library's source looks that way, but the profile shows the vDSO, and no `clock_gettime` was counted. All clock work is about 1% at 4,800.
- **Rule for keeping a change**, set before any is measured: its limit is confirmed (two passes, a fail above) and beats the best so far by more than 200 streams, or it is simpler at equal capacity. The load generator, judge, SLO, simulator, tests, timings, pinning and pod shape don't change. Each change is reviewed for reward hacking by an agent that didn't write it.
- **Change 1, skip the read that finds nothing** (rattle-async). After a TCP read that doesn't fill the buffer, wait for the next event before reading again. A socket whose peer has closed must still be read to its end. *Prediction: 5,300 to 5,700 streams (60%); `read` calls per frame fall to about 1.0 to 1.1 (90%).*
- **Change 2, stop the self-waking** (rattle-h2). *Prediction: 100 to 250 more streams, so it may not meet the rule on capacity (60%); CPU at 1,400 falls from 100% to under 45% (80%).* It removes a real defect either way, so if it falls short on capacity it is reported as that, not as a gain.
- **Source:** `results/homelab/profile/` (local).

### 2026-12-28 00:08 — Rattle, change 1: 5,200 streams, from 4,800

- **Change:** no `read` after one that took all there was (`services/rattle/patches/rattle-async-skip-empty-read.patch`, commit `70d1365`, image `rattle-hc-1`, `sha256:9b3ca670…`).
- **Result:** 5,200 confirmed (two passes, added p50 61 and 66 ms), 5,300 fails on newest p95. Bounded by the server. Kept: 400 more than the baseline, and the rule asks for more than 200.
- **Prediction missed, a little:** 5,300 to 5,700 was predicted at 60%. An empty `read` must cost less than half of a pair. Reads per frame haven't been counted again yet, so that part of the prediction is open.
- **Review:** an agent that didn't write it accepted it, and found no sign that it keys on the workload. In the first version it had reproduced two bugs: bytes behind TCP urgent data waited for the next event, and a read into an empty buffer hung. Both are fixed and tested. Neither was ever measured or published.
- **Checks:** 16 socket tests, conformance in Compose and on the node, and rattle-async's own edge tests with 5 kinds of new ones. A version without the memory for closed sockets fails them, as does the first version.
- **Source:** `results/homelab/v2/rattle-hc-1` (local).

### 2026-12-28 00:14 — Rattle, change 2: the prediction restated against the new best

- **Change:** in rattle-h2, a waker that is replaced or not needed is dropped and not called (`services/rattle/patches/rattle-h2-no-self-wake.patch`). Library test: a request that is polled ten times before its response has come calls its waker 0 times, and is woken when it comes. The original fails it.
- **Review:** accepted. One behavior differs: if several tasks wait for the same request's cancel at once, only the last that asked is woken. The gateway doesn't use this, and the patch documents it.
- *Prediction, as before: 100 to 250 more streams, so now 5,300 to 5,450, and CPU at 1,400 under 45%.* To count as a capacity gain it has to beat 5,200 by more than 200, so 5,500 or more in steps of 100.

### 2026-12-28 00:35 — Rattle: correction, change 1 is tested and not verified

- **Correction to the entries of 00:08 and 00:14.** `rattle-hc-1` (5,200 streams) contains a rattle-async whose own proof is refused. We measured it before we ran that check. It passes its tests, and the review stands, but nothing there may be called verified. The capacity number is the unverified code's.
- **Refused, 6 errors in `//runtime:rattle_async`:** three new functions do their work under the library's lock without the contract that it ends and never panics; two older proofs (`Polls.antt`, `Timeouts.antt`) have to name the set that the change brought in; and `deregister` breaks the contract of `epoll_ctl_add`. The last is the older Rosetta patch, which `services/rattle/BENCHMARK.md` already says isn't covered, and which **the untuned baseline of 4,800 has too**. `//core:async_core` and Rattle's standard library were accepted in the same run.
- **Not touched:** the proof of `services/rattle/core`. It uses neither library.
- **Change 2** wasn't built or measured. It waits for its proofs.
- **From now on** the proofs of the libraries and of the core are checked before a change is measured. A change of code to get a proof through is a new image and a new measurement.

### 2026-12-28 01:25 — Rattle: the checker accepts the whole server, and the prediction for `rattle-hc-2`

- **Question** (owner's): can the implementation be formally verified?
- **Side by side on the bench node** (real x86-64, one from-scratch run, nothing pushed). Each target was built with its proofs and judged by its log:

| Source | Result |
|---|---|
| Rattle's standard library | accepted |
| rattle-async, original | accepted |
| with the Rosetta patch, as in the untuned baseline (4,800) | refused, 1 error |
| as in `rattle-hc-1` (5,200) | refused, 6 errors |
| with change 1 repaired (commit `c620559`) | accepted |
| rattle-h2, original and with change 2 | accepted |
| wire-core, rattle-transport, `services/rattle/core` | accepted |
| the core's seven broken versions | all refused |

- **The whole program:** the gateway and `protocol` were built with `proved = False`. With the check on, `protocol` passed as it was and the gateway had two open goals: a read or a write on its socket type never counts more bytes than the buffer has. Rattle's stock tactic answers both. No code, contract or spec changed. So far this was a scratch copy on a Mac, with change 2 in it. The build of `rattle-hc-2` is the check from clean sources.
- **What it means:** no undefined behavior, for any input and thread schedule, given Rattle's trusted base. `main` promises nothing more, so it isn't a proof that the server is correct, that it goes on, or that it never panics.
- **Broken versions of change 1:** of eleven, the compiler or a proof refuses seven, and the library's edge tests catch the other four. **Of change 2:** of six, the proofs refuse four. The other two (a waker that isn't needed is called after all, and one that is needed never is) pass them, so only tests stand behind the point of that change.
- **Review of the repaired change 1:** accepted with fixes. Done: the library's README and E13 say what isn't proved and when E13 doesn't hold (a byte taken with `MSG_OOB`, kernel TLS), and the build notes describe the patch. Open: no test counts the skipped reads, `poll_read` isn't in the new edge tests, and no step in this repository runs those tests.
- **Correction to 00:08:** "An empty `read` must cost less than half of a pair" was a guess, since reads per frame weren't counted again. That entry also left out that every attempt carries the note `foreign_workload`, for three monitoring pods on the node. The baseline and the Rust + Tokio control had the same three. `docs/METHODOLOGY.md` calls such numbers exploratory.
- **Is the published table comparable?** In all 676 harness v2 attempts with a verdict in the main checkout, its searches among them, the node had the same eight pods from outside the benchmark: the three that ours have, an idle vLLM server, and four more of the GPU operator. So Rattle ran beside less, not more, and no attempt of either is publication-eligible by the harness's rule. An eligible run needs a node with no running pod outside `stt-bench` and `kube-system`. We didn't remove any.
- **Does the whole check catch anything?** A read that claims one byte more than it got, and an unchecked read past the end of a buffer, are both refused. An index that always panics passes, as it should: a panic isn't undefined behavior.
- **`rattle-hc-2`:** change 1 repaired, without the Rosetta patch, built with the whole check. *Prediction: 5,100 to 5,300 streams (75%), the same as `rattle-hc-1` within a step. The repair takes a lock per read where the first version had an atomic flag.* This isn't a new gain to claim. It replaces an unverified number with one for the code that was checked.
- **Source:** `results/homelab/rattle-logs/proof-1/` (local), `services/rattle/BENCHMARK.md`.

### 2026-12-28 02:20 — Rattle: two rules about what a session does are proved

- **Question** (owner's): can the implementation be formally verified? The last entry covered memory safety. This one covers what the server does with audio and requests.
- **Proved, for every sequence of calls to a session:** it has one request open at a time, and each request carries exactly the audio of the frames that it names. Also that a whole audio frame is kept while there is room, that a due flush sends what waits, and that the next flush is on the same grid. In plain words, with what is left out: `services/rattle/protocol/RULES.md`.
- **The code changed a little to make this provable.** The core now holds the audio together with the counters. A request is a value that can't be copied, and `reply` takes it back. If a request's task panics, the connection now closes with 1011. Before, the client got an `error` message and the session went on.
- **A passing proof wasn't enough, four times over.** The checker says only that the code does what is written.
  - A review of the plain words, before any proof, found six ways to satisfy them with a broken server.
  - Of the first 31 broken versions, 29 were refused. The proof accepted a flush before its time and a decoded frame that is dropped.
  - A second review, of the accepted specs, found more. The worst: a session that hangs up after its first frame, and a `reply` that turns the flush off for good.
  - The same reviewer's second look found a stale entry in the script of broken versions, and two smaller gaps.
  - Each was closed in the rules or is listed as not proved. All 45 broken versions are refused now, 42 by a proof and 3 by the compiler.
- **Still not proved:** that `receive` goes through all input once and in order, that a valid `start` is accepted, what the replies say, that calls return, and everything in `connection.rt` and `upstream.rt` beyond memory safety.
- **Checked so far** in a container on a Mac, against the proof variant of the libraries: `core`, `protocol` and the whole server accepted, unit tests, 16 socket tests, conformance three times. The build of `rattle-hc-3` on the node is the check from clean sources.
- **`rattle-hc-3`:** this change on top of `rattle-hc-2`. *Prediction: the same capacity within 100 streams (80%).* No copy or allocation was added to the path of the audio. It isn't meant as a gain.
- **Source:** `services/rattle/protocol/specs/`, `services/rattle/protocol/proofs/`, `services/rattle/tests/mutants.sh`.

### 2026-12-28 02:33 — Rattle, change 2: back with its proof, and the prediction for `rattle-hc-4`

- **Change:** as logged at 00:14, in the version that rattle-h2's own proof accepts. The only difference is a contract on `keep`, so the code that runs is the same.
- **It stacks on `rattle-hc-3`** (the session proofs), so it is compared with that one, or with the best before it if that is higher.
- *Prediction: 0 to 200 more streams than the best so far (65%), so probably no capacity gain under the rule of more than 200. CPU at 1,400 streams falls from 100% to under 45% (80%).* If only the second comes true, it is kept and reported as a repaired defect.

### 2026-12-28 04:27 — Rattle, `rattle-hc-2`: 5,000 streams, the first number for a server whose whole proof passes

- **Image:** change 1 repaired, no Rosetta patch, commit `05da7f8`, `sha256:e810d63f…`. The check of the whole program passed on the node from clean sources, and so did conformance.
- **Result:** 5,000 confirmed (two passes, added p50 39 and 43 ms). 5,100 passed once and failed once, 5,200 and 5,300 fail, all on newest p95. Bounded by the server.
- **Prediction missed:** 5,100 to 5,300 was predicted at 75%.
- **Change 1 no longer counts as a gain.** The rule asks for more than 200 over the best before it, and this is exactly 200 over the untuned 4,800. The refused first version, `rattle-hc-1`, had 5,200.
- **Why it is lower than `rattle-hc-1` isn't known.** The repair takes a lock per read, which would cost something. But the two ran hours apart, once each, and two passes are a thin confirmation (±1 to 2 steps). At 5,200, `rattle-hc-1` passed twice and this one failed once, by a wide margin (newest p95 452 ms, limit 350). A control run of an earlier image is needed to tell the two apart.
- **Next:** `rattle-hc-3`. Its prediction stands, now as 4,900 to 5,100. `rattle-hc-4` is compared with the best so far that has its proof.
- **A lost turn:** the first try at this measurement stopped at once, since the frozen copy had no `stt-eval`. Nothing was measured. The script now checks its inputs before it queues.
- **Not eligible for publication,** like every other run here: three pods from outside the benchmark were on the node.
- **Source:** `results/homelab/v2/rattle-hc-2` (local).

### 2026-12-28 04:27 — Rattle: a side-by-side comparison of the versions, with its rule written first

- **Why:** the searches of `rattle-first`, `rattle-hc-1` and `rattle-hc-2` ran hours apart, so 4,800, 5,200 and 5,000 can't be told from drift.
- **Design:** those three and `rattle-hc-3`, once it has passed its checks, at 5,000, 5,100 and 5,200. Three turns on the node, each with every version once at every load: 36 attempts, 9 per version. The versions run next to each other at the same load, in an order that rotates. Every attempt gets a new pod. An INVALID attempt is repeated once in the same turn. Nothing else is dropped or repeated.
- **Measure:** the newest frame's p95, the gate that fails at the edge, paired by turn and load. Passes are reported too, but decide nothing: there are too few.
- **Rule:** one version is slower than another if it is worse in at least 8 of the 9 pairs (chance alone gives that 2% of the time in one direction). Otherwise the comparison says that they can't be told apart, and not that they are equal. If a pair is missing, all but one of the rest have to agree.
- **Comparisons, in this order:** (1) `rattle-hc-1` against `rattle-hc-2`: does the repair cost capacity? (2) `rattle-first` against `rattle-hc-2`: does change 1 still help? (3) `rattle-hc-2` against `rattle-hc-3`: do the session rules cost anything?
- *Predictions: (1) `rattle-hc-2` is slower (55%). (2) `rattle-first` is slower (85%). (3) can't be told apart (80%).*
- **What it can't say:** it sets no confirmed limit. And if (1) comes true, it shows that the repair as a whole costs something, not that the lock does. That needs a profile. A cheaper design would have to pass the same proof.
- **Limits of the hill climb:** `rattle-hc-2` was measured without a gain and `rattle-hc-3` isn't expected to bring one. If `rattle-hc-4` doesn't either, that is three in a row, and it stops there.

### 2026-12-28 04:42 — Rust/mio without its payload copies: at least 13,200 at 1 vCPU (was 11,400), 12,400 at 2 vCPU

Harness, gates and layout unchanged. Every attempt carries `foreign_workload`, as all rows do. `raw` below is the build with all three changes; `exp3-direct` is the same three changes rebuilt from the final source.

| Image | vCPU | Pass | Fail | Invalid (load generator lag) |
|---|---:|---|---|---|
| `review-fixes`, re-run | 1 | 11,400 ×2, 11,800 | 11,600 (errors) | |
| `exp1-base` | 1 | | 11,800, 12,000 (newest p50) | |
| `exp1-owned` | 1 | 12,000 | 11,800 (errors) | |
| `exp2-merge` (`owned` + direct `recvfrom`) | 1 | 11,800, 12,000, 12,200 ×2 | 12,000 (errors), 12,100, 12,400 ×2, 12,600 (newest p50) | |
| `exp1-direct` | 1 | 11,800 | 12,400 (errors) | |
| `exp1-raw` | 1 | 12,400, 12,900, 13,200 | | 13,300, 13,400 ×2, 14,300 ×2 |
| `exp3-direct` | 1 | 13,000, 13,200 ×2 | | 13,000 ×3 |
| `exp3-direct` | 2 | 12,400 ×2 | 12,800, 13,000, 13,200 (errors) | 13,200 ×2 |

- **1 vCPU: lower bound 13,200**, passed three times with no valid fail (added p50 49–82 ms, the whole core used). At 14,300 the invalid attempts also failed the server's own gates, so its edge is probably not far above.
- **2 vCPU: confirmed 12,400, first fail 12,800**, on 1.17 of 2 cores. This replaces the lower bound of 12,400 from 12-18. It is a server limit now, not the harness.
- **What fails at 2 vCPU:** bursts of `connection_reset` replies with `inference_elapsed_ms` 0. In all four recordings with errors (three fails, one of the invalid runs) no request reaches the simulator for 100 to 200 ms while clients keep sending; then the waiting batches exceed the 2,048 connection slots and `submit()` rejects the rest. Cause of the stall unknown. The OxCaml epoll server queues here instead; not tried on this one, because it changes behaviour.
- **Predictions (12-27 23:18):** `owned` 11,600–11,900: not resolved (one pass at 12,000, one fail at 11,800). `direct` 12,200–12,800: not resolved (11,800 passes, 12,400 fails). `raw` a further 3–6%, past the load generator's limit: held or exceeded. Not predicted: 2 vCPU ending below 1 vCPU.
- Not a reward hack, as far as I can check: the harness is untouched, every reply is still matched to a real inference request, conformance passes, and frames outside the plain audio case still go through `tungstenite`. The new frame parser is counted as application code, so the row grows from 948 to 1,197 lines.
- Not done: a profile of the new build, `MSG_ZEROCOPY`, queueing when the pool is full, and a repeat of the single-attempt points above.

### 2026-12-28 05:43 — Rattle, `rattle-hc-3`: 5,000 streams with the session rules proved

- **Image:** the session proofs on top of `rattle-hc-2`, commit `2222140`, `sha256:50cb22f3…`. The node built the target that carries the whole check (`//gateway:gateway`, `ROSETTA=0`) from clean sources, and conformance had 0 failures.
- **Result:** 5,000 confirmed (two passes, added p50 52 and 48 ms). 5,100 and 5,200 fail on newest p95, once each; 5,400 and 5,800 fail on more gates. Bounded by the server.
- **Prediction held:** within 100 streams of `rattle-hc-2` (80%), so 4,900 to 5,100.
- **No gain, and none was expected.** That is two measured versions in a row without one.
- **Not a sign that the proofs are free.** At 5,000 the added p50 was 39 and 43 ms for `rattle-hc-2`, 48 and 52 ms here. The two ran hours apart, so the side-by-side comparison decides, by the rule in the entry before this one.
- **Not eligible for publication,** like every other run here: pods from outside the benchmark were on the node.
- **Source:** `results/homelab/v2/rattle-hc-3` (local).

### 2026-12-28 08:10 — Rattle: three suspects for the cost of the repair, and what each predicts

- **State:** two of the comparison's three turns are done. `rattle-hc-2` is worse than `rattle-hc-1` in 6 of 6 pairs. The rule decides after the third. This is written before that.
- **A gap in the entry above:** `rattle-hc-1` and `rattle-hc-2` differ in more than the repair. `rattle-hc-2` is also compiled with `const_eval`, and is without the Rosetta patch, which only acts when a socket closes. So the comparison is of two images, not of one change.
- **Suspect 1, a lost token.** Found by reading the code. In `rattle-hc-1` a flag says that the last read took all there was, and it stays until the next read. In `rattle-hc-2` the wait takes the token out. If that wait is given up, the token is gone, and the next read goes to the kernel for nothing. The connection's loop gives up a read whenever a write, a flush or a reply comes first, and the driver of the inference link does on every poll that isn't about news. *Predicts: more `read` calls per audio frame in `rattle-hc-2`, by 0.05 or more.*
- **Suspect 2, the lock.** *Predicts: as many `read` calls per frame, and more of the server's own time in the lock and in `drained`, `clear` and `has_read`.*
- **Suspect 3, `const_eval`.** *Predicts: as many `read` calls per frame, and a difference spread over code that the repair didn't touch.*
- *My guess: suspect 1 shows in the count (65%), and explains at least half of the difference in CPU per frame (45%).*
- **Test:** if the rule says that `rattle-hc-2` is slower, `profile_server.sh` on both images at 5,000 streams, in one turn. It has a profiler attached, so it is no evidence of capacity.

### 2026-12-28 09:33 — Rattle: the repair costs speed, change 1 still helps, and the session rules show no cost

- **Runs:** all 36 are valid, 9 per version. None was repeated or dropped. This applies the rule of the 04:27 entry.
- **Newest p95 in ms** (limit 350; F = the run failed):

| Turn, load | `rattle-first` | `rattle-hc-1` | `rattle-hc-2` | `rattle-hc-3` |
|---|---|---|---|---|
| 1, 5,000 | 474 F | 190 | 339 | 192 |
| 1, 5,100 | 495 F | 313 | 366 F | 364 F |
| 1, 5,200 | 555 F | 352 F | 453 F | 409 F |
| 2, 5,000 | 461 F | 239 | 366 F | 212 |
| 2, 5,100 | 490 F | 296 | 388 F | 439 F |
| 2, 5,200 | 576 F | 351 F | 453 F | 453 F |
| 3, 5,000 | 412 F | 303 | 279 | 233 |
| 3, 5,100 | 506 F | 333 | 416 F | 385 F |
| 3, 5,200 | 579 F | 352 F | 453 F | 490 F |

- **(1) `rattle-hc-2` is slower than `rattle-hc-1`:** worse in 8 of 9 pairs, by 101 ms at the median. Predicted at 55%. That is just enough for the rule. The one pair the other way is at 5,000 in turn 3.
- **(2) `rattle-first` is slower than `rattle-hc-2`:** worse in 9 of 9, by 123 ms at the median. Predicted at 85%. So change 1 helps in its proved form too, though the gain of 200 streams was too small for the hill climb's rule.
- **(3) `rattle-hc-2` and `rattle-hc-3` can't be told apart:** `rattle-hc-2` is worse in 7 of 9. Predicted at 80%. This finds no cost of the session rules, and doesn't show that there is none.
- **`rattle-hc-1` failed all three runs at 5,200** (351 to 352 ms, limit 350), the load its search had confirmed with two passes. It passed all three at 5,100. Its 5,200 is right at the edge.
- **What it doesn't say:** why. The two images also differ in `const_eval` and the Rosetta patch.
- **Next:** the profile described in the entry before this one.
- **Not eligible for publication:** pods from outside the benchmark were on the node in every run.
- **Source:** `results/homelab/v2/rattle-ab-t{1,2,3}-*` (local).

### 2026-12-28 09:49 — Rattle: the profile finds two small costs in the repair, and no large one

- **Runs:** `profile_server.sh` on `rattle-hc-1` and `rattle-hc-2` at 5,000 streams, one after the other in one turn, one profile each. A profiler was attached, so this is no evidence of capacity.
- **`read` calls per audio frame at full load:** 1.004 in `rattle-hc-1` (4 slices, 1.001 to 1.006) and 1.030 in `rattle-hc-2` (5 slices, 1.026 to 1.034). So there are more, as suspect 1 says, but by 0.026. **I had predicted 0.05 or more, so that prediction missed.** `read` takes about 44% of the core here, so the extra calls cost at most about 1.2% of it, and probably less, since a read that finds nothing is cheaper.
- **The lock:** `clear`, `has_read` and the lock around the token take about 0.7% of the core in `rattle-hc-2` and don't show in `rattle-hc-1`. So suspect 2 is there too, and is small.
- **`const_eval`:** can't be told from noise with one profile each.
- **Not answered:** whether the token explains half of the difference in CPU per frame. **The test couldn't show it.** Both versions use the whole core at any load, because waiting requests wake themselves (change 2), so CPU per frame isn't a measure of work here. I should have seen that before the run.
- **Reading, not shown:** `rattle-hc-2` behaves at 5,100 about as `rattle-hc-1` does somewhat above 5,200, a few percent of load. Two costs that add up to 1 or 2% explain part of that, and this doesn't show what the rest is.
- **A fix for the token exists on paper.** `Direction::wait` is proved to leave a ready side as it was, so the token could stay until the next `clear` and not be used up by a wait. Not built: it is worth about 1% at most, under the rule's 200 streams.
- **Next:** `rattle-hc-4` (change 2), which stops the self-waking. It should also remove polls that lose the token. Its prediction stands, and it is compared with `rattle-hc-3`, the best with its proof.
- **Source:** `results/homelab/profile/rattle-hc-{1,2}-profile-5000` (local).

### 2026-12-28 10:18 — Rattle, `rattle-hc-4`: 4,900 streams, a fifth of the CPU when idle, and the end of the hill climb

- **Image:** change 2 on top of the session proofs, commit `101cbed`, `sha256:97eedb70…`. The node built the target that carries the whole check (`//gateway:gateway`, `ROSETTA=0`), and conformance had 0 failures.
- **Result:** 4,900 confirmed (two passes, newest p95 149 and 291 ms, limit 350). 5,000 failed once, on newest p95 alone (445 ms). Bounded by the server.
- **The capacity prediction missed** (0 to 200 more than the best so far, 65%): it is 100 fewer than `rattle-hc-3`. That is one search step, from one search each, so it isn't shown to be slower either.
- **The CPU prediction held** (under 45% at 1,400 streams, 80%): 21.5% of the core at 1,250, the load where this search began. `rattle-hc-3` used 100% there, as every version before it did at its lowest load. At 4,200 it is 81%, at 4,900 97%.
- **Kept, as a repaired defect and not as a gain,** as the entry of 02:33 said beforehand.
- **What it suggests about the self-waking:** it used spare time, and little that the server needed. Taking it away freed the core at low load and moved the limit by nothing that shows.
- **The hill climb stops here:** three measured versions in a row without a gain (`rattle-hc-2`, `-3`, `-4`). The fifth image is not used.

| Image | What changed | Confirmed at 1 vCPU | Whole program proved |
|---|---|---:|---|
| `rattle-first` | untuned | 4,800 | no, it had the Rosetta patch |
| `rattle-hc-1` | skips the read that finds nothing | 5,200 | no, the library's proof refused it |
| `rattle-hc-2` | the same, repaired | 5,000 | yes |
| `rattle-hc-3` | session rules proved | 5,000 | yes |
| `rattle-hc-4` | waiting requests don't wake themselves | 4,900 | yes |

- **The number for the tables is 4,900,** since that is the code in the tree. 5,000 would be the best of three searches of proved versions, picked after the fact.
- **Overall gain: 100 streams, 2%, which is no gain by the rule.** What the climb did give: the comparison shows that change 1 lowers latency at the limit, the server rests when it has nothing to do, and the proof now covers the program that was measured.
- **Exploratory,** like the table's other rows: pods from outside the benchmark were on the node.
- **Source:** `results/homelab/v2/rattle-hc-4` (local).

### 2026-12-28 02:50 — Blood, 1 vCPU: 1,650 → 8,700, and both limits were refused requests

Question: how many sessions does the Blood gateway hold as first written, and what stops it?

Expected: about 2,000 for the first version, from 200 streams on its one HTTP/2 connection at ~100 ms per request.

Ran: `bisect_v2.py bloodVein`, harness-v2 images, `--connect-by-ip`. Campaigns `blood-1vcpu-baseline` (source `1095524`, image `blood-baseline`, sha256:4fdb13b8) and `blood-1vcpu-pool` (`c2896fc`, `blood-pool`, sha256:01f4f996). Same node, node shared by turns with the Rattle and rust-sync work.

| Image | Confirmed | First fail | Gateway CPU there | newest p50 / p95 | Failing gate |
|---|---:|---:|---:|---:|---|
| `blood-baseline` | 1,650 | 1,700 | 0.29 cores | 101 / 127 ms | error rate, 8 sessions closed |
| `blood-pool` | 8,700 | 8,800 | 1.0 cores | 150 / 188 ms | error rate, 1 session closed |

- Baseline: all requests shared one connection and the simulator allows 200 at a time. Two of three simulator replicas got nothing. The closures came in one burst. The close code isn't recorded, so the stream limit is an inference, though the pool removed it.
- Pool: every latency gate still passes at 8,800 and 9,300. The sessions that failed right after starting stopped at frame 103. 102.4 frames is 65,536 bytes, our `max_body`. Blood's HTTP/2 client checks requests against `max_body` and ignores `max_send_body`, so any batch over 2.05 s was refused and the session closed with 1013. A busy server skips a tick, the next batch is two ticks long, and the session dies.
- Reproduced without load: a 3 s backlog behind a slow request closes with 1013. Fixed in `12e2eaa` with a unit test and an end-to-end test. The bug was in the first version too, hidden behind the stream limit.

Surprise: neither limit was the event loop. Conformance passed throughout, because it never opens 200 requests or misses a tick.

Doubts: past saturation the closures relieve the server, so the 8,800–13,500 points say nothing about how it degrades. At 8,700 the CPU is already full, so the fix alone may move the edge only a little.

Next, queued: `blood-bigbatch` = the fix plus one read per wakeup plus clients changed in place. Those two cut CPU by about 40% in a local container at 1,000 sessions. Prediction: confirmed between 10,500 and 13,000 (60%), stopped by newest p50 rather than errors (70%).

### 2026-12-28 04:25 — Blood, 1 vCPU: 8,700 → 9,700, and the oldest clients starved

Ran: `blood-bigbatch` (`12e2eaa`, sha256:e5644599), campaign `blood-1vcpu-bigbatch`, 8 attempts. In-cluster conformance passed first.

- Confirmed 9,700 (two passes, newest p50 / p95 153 / 194 ms, 1.0 cores). First fail 9,800: error rate only, 42 sessions closed, 176 / 233 ms.
- Prediction missed twice. I expected 10,500 or more, stopped by newest p50.
- The lost sessions were numbers 0–41 at 9,800 and 0–338 at 10,000: exactly the first to connect. Longest gap between replies was 9.0 and 9.2 s, and 10 s of queued audio closes a session.
- Cause: 16 connections × 100 streams = 1,600. At about 0.163 s per request, 9,800 requests a second need about 1,600. With no stream free, the tick waits, but it always scanned clients from newest to oldest, so the oldest never got one. The stream count wasn't recorded, so this is arithmetic plus the session numbers, not a direct reading.
- Reproduced without load: 400 clients on 100 streams got between 0 and 4 replies each. With the scan resuming where it ran out, 2 each. A first version of the test with 200 clients passed on the broken code.

Next, queued: `blood-fair` = fair sharing plus 32 connections, then a node profile. Prediction: confirmed 9,800–10,600 (65%), stopped by newest p50 (75%), because the CPU is already full at 8,500.

### 2026-12-28 05:35 — Blood, 1 vCPU: 9,700 → 10,300, then a collapse that wasn't about CPU limits

Ran: `blood-fair` (`8091586`, sha256:9a00a170), campaign `blood-1vcpu-fair`, 8 attempts, then a profile at 9,500. In-cluster conformance passed first.

- Confirmed 10,300 (two passes, newest p50 about 155–160 ms, 1.0 cores). First fail 10,400. The count was inside the prediction. The reason wasn't: I expected newest p50 to cross 200 ms, and it never came close.
- At 10,400 the server held 159 ms for 25 s. Then replies per second fell from 10,400 to about 2,000 over 16 s, and 6,434 sessions were closed within 0.4 s. The same happened at 10,800 and 11,500, earlier each time. The gateway's average CPU at 11,500 was 0.70 cores because most of its clients were gone.
- Cause of the slowdown: Vein's parser moves its whole buffer to the front after every frame. With one frame per read that is free. With a backlog, each read holds dozens of frames and each one moves the rest. Reproduced locally with 1,200 clients on 0.12 CPUs: 65% of the time was in `Bytes.consume`. The profile at 9,500 on the node had shown nothing of it, because a healthy server doesn't have the backlog.
- Cause of the mass close, by inference: Blood's HTTP/2 client refuses requests once 8 MB is queued on a connection. The gateway didn't know, and closed the session on each refusal. A unit test shows the refusal. The closed sessions are one run in the tick's scan order, which fits. Gateway logs and close codes weren't captured, so this isn't a direct reading.
- After the fix, same overload (1,200 clients, 0.15 and 0.12 CPUs): 0 clients lost, against 1,200 and 1,136 before.
- CPU at a healthy 1,000 clients, local: 32.7% → 28.4% from decoding audio in place, → 26.8% from sizing the audio buffer up front and skipping empty flushes. About 73% of what remains is the kernel.

Next, queued: `blood-cursor`. Prediction: confirmed 11,500–13,000 (60%), and past the limit latency climbs without mass closes (80%).

### 2026-12-28 06:50 — Blood, 1 vCPU: 10,300 → 12,800, and what stops it now is recovery

Ran: `blood-cursor` (`eae380d`, sha256:24fc3fc3), campaign `blood-1vcpu-cursor`, 10 attempts. In-cluster conformance passed first.

- Confirmed 12,800 (newest p50 / p95 152–154 / 192–197 ms, 1.0 cores, about 550 MiB peak). Inside the prediction. Two attempts, one at 12,600 and one at 12,800, were INVALID for loadgen send lag (14.8 and 15.7 ms against a 10 ms limit) and were repeated.
- First fail 12,900. The gateway was OOM-killed there and at 13,800. I predicted that latency would climb without mass closes past the limit. Latency climbed, then the kernel killed the process, so that half was wrong.
- Both failures start the same way. The server is steady (13,800 at 157 ms) until second 6, when the loadgen's own send lag jumps from 4 to 26–33 ms. Replies then fall from about 13,800 to 2,000 a second over some 15 s. So the ceiling is where the server can no longer catch up after a hiccup, not where steady latency crosses a gate. The hiccup came from the harness, so 12,800 may be a little low. The verdict is still FAIL because the gateway restarted.
- A 1 GB pod can't hold much of a backlog: 12,900 clients send about 413 MB of audio a second.
- Reproduced the shape locally by pausing the gateway container for 1 s at its CPU limit. The backlogged profile has no single villain. Memory copies are the biggest user-space item (about 17%).
- Fix: unmask audio straight into the session's buffer. Healthy load: no difference (26.4–28.0% CPU across four runs). After a 1 s pause at the limit, 3,000 clients: 62,314 replies against 48,063 at 0.28 CPUs, 59,132 against 48,538 at 0.24. One run each.

Next, queued: `blood-direct`. Prediction: confirmed 12,800–13,800 (60%), still ended by a failed recovery (70%).

### 2026-12-28 06:40 — Blood: two corrections, and one event loop per CPU

Corrections to the 06:50 entry above, which was also written at about 06:25, not 06:50:

- The gateway pod's memory limit is 4 GiB, not 1 GB. The OOM kills therefore needed several seconds of backlog, not one or two. How much each stage held wasn't recorded.
- 12,800 is above the 12,500 sessions or so where METHODOLOGY.md says the load generator ends the measurement, and both failures began with a loadgen hiccup. Read it as "at least about 12,800 on this harness", not as Blood's own limit.

`blood-direct` was never measured. It was replaced in the queue by the build below.

- `WORKER_THREADS` now starts that many complete copies of the loop, each with its own `SO_REUSEPORT` listener, clients and model connections. Nothing is shared between threads. The 2 vCPU shape sets 2.
- One loop costs the same as before (26.1% against 26.6% CPU at 1,000 clients). At 1,000 clients two loops use more CPU (38.4%), because each wakes separately and batches less.
- At the CPU limit, local: one loop with 2,500 clients on 0.28 CPUs answered at newest p50 183 ms. Two loops with 5,000 clients on 0.56 CPUs, 213 ms.
- Conformance passes with one loop and with two on Linux.
- The original version wasn't measured at 2 vCPU. It ran one thread at 0.29 cores and stopped on its stream limit, so a second CPU had nothing to do.

Next, queued: `blood-loops` at 1 vCPU, then 2 vCPU. Prediction: 1 vCPU confirmed 12,800–13,800 (60%). 2 vCPU ends on the harness, not on Blood (85%), with Blood under 1.6 cores there (65%).

### 2026-12-28 09:00 — Blood, final build: 13,000 at 1 vCPU, at least 13,300 at 2

Ran: `blood-loops` (`7e506cb`, sha256:5aa7c442), campaigns `blood-1vcpu-loops` (9 attempts) and `blood-2vcpu-loops` (14). In-cluster conformance passed first, with one loop. Two loops were checked locally only.

- 1 vCPU: confirmed 13,000 (newest p50 / p95 154–156 / 194–197 ms, about 550 MiB). 13,100 split, one pass and one OOM with loadgen lag of 18 ms. 13,200, 13,500, 14,000 and 14,900 all OOM, with loadgen lag inside its limit. So the limit just above 13,000 is Blood's own, which corrects my 06:40 reading of 12,800 as a harness limit. In the prediction.
- 2 vCPU: 13,300 passed twice. All 8 attempts from 13,400 to 14,700 were INVALID for loadgen lag. Ends on the harness, as predicted. The CPU half was wrong: I said under 1.6 cores and it used all 2.0.
- 13,000 against 12,800 is noise. Unmasking in place didn't measurably raise the ceiling.
- 500 buffered frames per client at 13,100 clients is 4.2 GB, about the pod's 4 GiB. The cap can't prevent an OOM at this size. Not changed: a lower cap would close clients sooner, and that is a choice about behaviour, not a speedup.

Checks on the final code: blood-check, harness-test, analysis-check, conformance native and in Docker, with one loop and two. `just check` stops at doctor here, because this Mac has just 1.60.0 and the lockfile pins 1.40.0. The other languages' checks weren't run. Their code is unchanged on this branch.
