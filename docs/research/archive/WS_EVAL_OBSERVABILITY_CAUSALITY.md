# WebSocket STT benchmark · evaluation, observability and causal diagnosis

Implementation handoff · baseline harness-lag at c495fab · December 15, 2026

## Mandate

Make the harness trustworthy enough that an agent can optimize an unfamiliar gateway without getting credit for sending less work, losing responses, exploiting the evaluator, or saturating the measurement system. Then make failures diagnosable by controlled experiments. The first publishable result should explain the C++ boundary around 9,100 sessions or establish precisely why it remains unresolved.

Read AGENTS.md and [HARNESS_RECORDING_SPEC.md](../../HARNESS_RECORDING_SPEC.md) first. Recheck HEAD, dirty files and actual execution paths before implementation. Treat the recording document as a design draft. This plan extends its §§4–9. Preserve existing work. Use small reviewable changes and record deviations. No new languages, leaderboard refresh or generalized agent platform until measurement is credible.

## Current evidence and first question

- [Rust loadgen](../../../loadgen/rust/src/main.rs) spawns stt-verify before sessions. Session tasks decode, check continuity and submit samples through an awaited channel. Expected stub recomputation runs concurrently via a bounded 16,384-job queue. try_send can drop verification jobs. finish drains and joins after the session tasks finish. The sample consumer also writes CSV during execution.
- [run_point.sh](../../../scripts/bench/run_point.sh) requests verification every partial by default. [eval_slo.py](../../../scripts/bench/eval_slo.py) gates the resulting summary after execution. The gate cannot reconstruct unverified values from the current CSV. Disabling verification is a diagnostic control only.
- [sweep.py](../../../scripts/bench/homelab/sweep.py) takes two cAdvisor snapshots about 35 seconds apart in the nominal 45-second measured window. Repeats reuse label/session filenames. Read the JSONL point ledger to find repeats that individual files no longer represent.
- [Run9 C++ notes](../../../services/cpp23-uwebsockets/BENCHMARK.md) and local results/homelab/run9-full/2vcpu/cpp23UWebsockets-2vcpu.points.jsonl lines 12–13 show the 9,100-session pair below. Logs are local and gitignored. The notes identify inference request timeouts. Their origin remains open.

| Signal | Passing point | Failing point |
|---|---:|---:|
| Gateway cores | 1.741 | 1.749 |
| Inference cores | 1.603 | 1.617 |
| Loadgen cores | 5.503 | 5.308 |
| Send lag p99 / p99.9, ms | 4.9 / 59.6 | 4.8 / 53.0 |
| Newest p50 / p95, ms | 119 / 154 | 119 / 176 |
| Partials | 409,380 | 398,362 |
| Errors / verifier drops | 0 / 0 | 31 / 12,976 |

A dropped verification job means loss of evidence. It does not imply the gateway dropped that response. A timeout is an observed error even if verification is incomplete. Distinguish the verdict on the run from attribution to the implementation.

## PR 1 · Freeze the experiment contract and make the judge replayable

1. Add a versioned artifact schema, Rust stt-eval binary in the loadgen workspace and synthetic fixture builder. Agree on the recorded fields from §§4–5. Include workload seed, exact generator algorithm/version, expected model settings from trusted config, executed digests, effective affinity/quota, SLO hash, clock metadata, attempt ID and experiment block. Do not trust echoed gateway configuration to define expected values.
2. First fixture must be tiny enough to inspect manually. Include a boundary batch, an errored range, connection failure and late arrival in separate cases. Use independent Python goldens so a shared Rust bug cannot silently validate itself.
3. Stream checked artifacts into a deterministic judge. Strict parse, schema and sequence validation, session attribution, response timing relative to successful sends, recomputed stub values, coverage, session outcomes and reconciliation. Distinguish scheduled, attempted, completed, unattempted, errored and unanswered audio. A locally completed write is not proof of peer receipt. Preserve raw failure evidence. Never count duplicate responses as extra successful work.
4. Print verdict, reason codes, gate margins, input hashes and evaluator version. Store derived verdicts separately keyed by evaluator and SLO hash. Never overwrite historical results. Keep wall-clock metadata outside deterministic payloads.
5. Implement separate dimensions for evidence validity, observed SLO violations, diagnostic coverage and publication eligibility. Only complete, valid runs may PASS. Missing/corrupt raw data, recorder loss, task panic or bad placement invalidate evidence. Keep independently observed violations visible when evidence is incomplete. Missing optional telemetry means attribution unavailable. An application timeout is not by itself a harness fault. Follow §5.5 for lag/backpressure and expose ambiguous cases explicitly.
6. Freeze legacy thresholds for parity. For v2, use scheduled-frame cohorts, full-load margin, explicit admission gates and a fixed offered denominator. Keep units consistent. Define one failed flush opportunity as a planned session/time bucket touched by errored measured audio, count it once, and report errored frames separately. Any lost measured audio fails correctness on valid evidence. Specify how pre-window failure, never-admitted sessions and partial buckets are handled. Freeze this definition before collecting results.
7. Preserve newest/oldest per-response latency gates initially. Report the full frame-weighted distribution alongside. A 1-second flush puts typical frame age near half a second even with zero processing time. Applying the 200 ms newest-frame p50 threshold to all frames would change the task. Introduce a separate versioned frame SLO only after calibration. Make it impossible to pool different semantics.

**Acceptance** — Replay identical inputs twice with byte-identical judgments. Tests cover terminal silence, missing/duplicated responses, wrong session/checksum, response for unsent audio, malformed bytes, crossed window edges ±1 µs, premature close, overload, corrupted manifests, truncated recordings and zero admitted sessions. A clean seed passes and each negative control has its expected reason. No hardware needed for this PR.

## PR 2 · Remove verification from the load path

- Implement session-owned, preallocated buffers for timing, send status, raw inbound messages and all planned session outcomes. Capture receive time immediately on read completion before parsing. Preserve necessary WebSocket transport handling, timers and close behavior. No application decode, stub verification, histogram calculation, CSV writing, blocking shared recorder queue or disk flush during load. Capture a monotonic epoch and periodic realtime alignment pairs with uncertainty away from session tasks.
- Size for ramp, warmup, measurement, margin and bounded drain. At 9,100 × 50 × 45, the measured window alone contains 20,475,000 scheduled frames, about 246 MB at 12 bytes each before inbound data or allocator overhead. Cap message size and total recording bytes, exercise worst-case plans, measure peak RSS and fail closed on exhaustion. Distinguish malformed oversized gateway messages from internal recording loss. Guard timestamp overflow.
- Continue full load for the observation margin, then drain with a deadline. Join all sessions, persist and seal artifacts per §§4.4 and 6. A runner external to the pod records process/Job outcome even on death. Each attempt gets its own directory on the PVC. Verify export and hashes before cleanup. Keep all retries. Never parse pod logs for a verdict.
- Run stt-eval only after the recording is sealed. Keep replay, Parquet conversion and compression outside subsequent measurement windows on the same host. Preserve an explicit migration-only dual path for parity. Record legacy timestamps only in that mode. The canonical recorder must have no live verifier.
- Derive simulator delay deterministically from workload seed and stable request identity per §9. Record requested versus realized delay. Vary seeds across blocks, hold fixed within a pair. When requests differ due to gateway batching, report the difference rather than claiming identical backend load.

**Acceptance** — Six real parity points minimum across three runtimes on both sides of their edge. Legacy counts agree exactly and quantiles within HDR resolution. Explain separately the effects of timestamp placement, observation margin, exposure and weighting. Repeated attempts survive export independently. Forced recorder failures never PASS. Show process/thread evidence that stt-verify and replay are absent from measured canonical runs.

## PR 3 · Calibrate and challenge the evaluator

- Reuse the reference gateway, independent goldens and mutation protocol in §8. Track deliberately defective versions with expected reasons. Cover dropped, duplicated, misrouted and late frames, corrupted stub output, a terminal blackout, early session rejection, illegal concurrent inference per connection and a harness crash. Include correct controls. Run conformance for each published CPU shape and under representative load.
- At 1k, 4k, 8k and 10k sessions, measure timing residuals with a reference gateway that has independently demonstrated headroom. Add points around the intended 9k edge. Test known delays 0/50/150/300 ms and a seeded heavy tail. Compare expected and actual distributions, including absolute baseline. Separate transmit scheduling, blocked writes and receive observation. Use sampled kernel timestamps with clock uncertainty and capture-loss accounting per §8.4. Reject ambiguous calibration.
- Publish the contiguous validated load range per configuration. Retain the draft p99 ≤2 ms targets for analytical residual and receive observation. Inspect p99.9 bursts and burst lengths separately. Do not extrapolate past a failing or unmeasured calibration point. Change placement or loadgen resources to test robustness. Recalibrate after material recorder, placement or telemetry changes.

**Acceptance** — Mutation detection matrix with escaped defects and false rejections, valid load range, noise floor and raw repeat links. Mark points outside the range ineligible for publication. If the range stops below 9,100, fix the harness or report a lower bound before making any gateway claim.

## PR 4 · Continuous diagnostics with a measured cost

Deploy a benchmark-scoped Prometheus server with local retention, node_exporter and existing kubelet/cAdvisor data. Prefer an independent collector host or reserved CPUs. Inspect existing cluster services first. Pin versions and digests in a separate optional Helm values profile. No global scrape changes. Start with 1 s application scrapes during trials and verify the source update frequency for host and container counters. Scraping stale samples faster adds no resolution. Keep collectors alive across ramp and drain and capture short-lived Job metrics before exit. Monitor scrape gaps, restarts, scrape duration, sample age and exporter CPU. Keep GC event logs and sampled profiles for short stalls.

| Source | Minimum diagnostic signals | Interpretation |
|---|---|---|
| Controller | actual phase boundaries, seed, placement, image, resets, restart reasons | Join all evidence to the right attempt |
| Loadgen | planned and completed sends, blocked writes, task wake lag, session starts/ends, receive timing, buffer pressure, lost records | Derive exact distributions offline. Live counters are optional |
| Gateway | active sessions, frames in, flush lateness, pending batches, HTTP pool wait, in-flight requests, timeouts by phase, response write wait, event-loop lag | Locate the first queue and measure unfinished work |
| Simulator per replica | arrivals, active permits, semaphore wait, blocking-pool queue wait, stub CPU time, requested delay, actual sleep overshoot, completions and cancellations | Separate intended model delay from simulator contention |
| Host / cgroup | CPU per core, throttled time and periods, run queues, PSI, RSS/peak, faults, network retransmits, socket queues, softIRQ, frequency | Detect co-location, quota and transport pressure |
| Java pilot | JFR pause events, safepoints, allocation rate, runnable threads, carrier contention | Match individual pauses to affected intervals |
| C++ pilot | event-loop delay, HTTP connection reuse, pending requests, timeout phase, sampled stacks | Separate upstream service time from local callback delays |

Instrument [the inference server](../../../services/inference-server/src/main.rs) first. Timestamp immediately before permit acquisition, after admission, inside the blocking closure on entry/exit, on resumption, and around simulated sleep. Count abandoned work. For pilot gateways, keep the wire contract unchanged. Correlate sampled requests by existing identifiers or a diagnostic-only side record. Verify correlation does not change payloads, routing or cache behavior. Record durations with local monotonic clocks. Never subtract unsynchronized host timestamps or add marginal p99s to explain an end-to-end p99.

Use counters with _total, gauges for occupancy, seconds for durations and histograms around relevant thresholds. Use bounded component, runtime, phase-of-error and replica labels. Keep attempt IDs, request IDs, session IDs and commits in manifests or offline event tables. Map pod UIDs and exact time windows to attempts. Avoid a per-frame metric update if the signal is already available from the recorder. Use local counters and snapshots, avoid locks/allocations in tight loops, and expose collectors outside critical workers. Test slow scrapers and scrape failure.

**Observer effect experiment** — Compare minimal (raw recorder), observed (metrics enabled and scraped) and profiled (targeted diagnosis). Include enabled-but-unscraped to isolate collection costs. Randomize paired order at safe load and near saturation. Hold images, process placement, offered schedule and seeds constant where possible. Measure collector CPU, recording RSS, achieved throughput, tail latency and pass probability. Predeclare tolerances, e.g. ±1% capacity only if resolution permits. Require a confidence interval entirely within the equivalence bounds to claim negligible impact. Otherwise keep official capacity in minimal mode and use observed runs for diagnosis only. Report inconclusive overhead honestly.

## PR 5 · Make evidence easy to query

- Use Prometheus HTTP range queries for live inspection. After each attempt archive timestamped samples, source labels, scrape health, phase markers, query definitions, units and missingness. Preserve histogram bucket counters and resets. A range query can reuse the latest sample at evaluation time. Retain actual sample timestamps via raw range vectors or equivalent export and label resampled series. Never fill missing telemetry with zero.
- Leave sealed evidence unchanged. Write derived Parquet under a separate analysis version. Keep frame/session evidence partitioned by attempt and large tables out of the default query path. Add DuckDB views in analysis/stt_analysis. One controller-generated attempt_id joins all views. Distinguish experiment_id, block_id, treatment and repeat.
- Required views: attempts (config, provenance, verdict, coverage, phase bounds), stage_series (elapsed time, component, signal, unit, value, valid), failures (time, stage, category, evidence pointer), gate_margins, paired_effects and calibration. Store sampled events with correlation keys separately. Ensure queries work after Prometheus expires.
- Give agents read-only commands or saved SQL for listing comparable attempts, explaining failed gates, comparing two attempts, locating first backlog, and checking evidence quality. Each answer returns sample counts, units, uncertainty and source files. No model-generated verdicts. Grafana is optional for synchronized panels with phase overlays. The dashboard should open directly on a selected attempt's time range.
- Before blaming an implementation, reconcile scheduled versus attempted versus completed frames, outputs versus input coverage, requests versus simulator arrivals/completions, and queue change versus arrivals minus departures. Include cancellations and outstanding work at boundaries. At 9,100 steady sessions expect 455,000 frames/s, 291.2 MB/s of payload one way, approximately 9,100 inference requests/s at one flush/s. Measure each independently.

**Acceptance** — Given only two archived attempt directories and no live cluster, reproduce both verdicts, gate margins and telemetry comparison. Missing samples and clock uncertainty stay visible. The agent can cite the first affected stage or explicitly say evidence is inadequate.

## PR 6 · Establish causality with interventions

Start with an A/A noise study and carryover check. Use a fresh gateway per point with identical warmup. Study post-overload recovery separately. Fix CPU topology, quotas, Pod placement, image digests, workload, connection phasing and timeouts. Log deviations. Reuse [ab_loadgen.py](../../../scripts/bench/homelab/ab_loadgen.py) and [split_loadgen.py](../../../scripts/bench/homelab/split_loadgen.py) where appropriate, adding randomized order and immutable attempt directories.

Pre-register each experiment with a hypothesis, competing explanation, one manipulated variable, expected intermediate signal, outcome, falsifier, validity conditions and stop rule. Use a pilot of five randomized paired blocks to estimate variance, then fix a confirmation budget using the smallest practically relevant effect. Use independent runs or blocks as statistical units. Report every attempted point, invalid reasons, k/n pass rates with binomial intervals, paired effect sizes with block-level uncertainty and held-out confirmation. Do not count hundreds of thousands of correlated frames as independent experiments. Do not repeatedly sample until a preferred result appears.

### Pilot A · C++ 2 vCPU

Re-establish the boundary with v2. Begin near 9,000, 9,100 and 9,200 only inside the calibrated range. If the edge moved, select a stable passing point and a mixed point near the new edge. Reproduce before explaining.

| Hypothesis | Change one factor per pair | Expected mechanism and outcome | Weakens the explanation |
|---|---|---|---|
| Generator saturation | Split one process into two on the same aggregate CPU set with disjoint session IDs, same offered schedule | Lower scheduling/observation lag, fewer timeouts | Lag falls but timeout rate persists |
| Simulator compute contention | Increase only simulator CPU allocation on reserved cores, keep replicas and artificial delays fixed | Blocking-pool wait or wakeup overshoot and errors fall | Server delays already small and unchanged |
| Permit saturation | Increase only permit limit when wait is measurable | Semaphore wait and subsequent timeouts fall | No permit wait or effects shift entirely upstream |
| Gateway HTTP pool | Raise only the pool limit within a controlled diagnostic build | Acquisition delay and timeouts fall while server service distribution stays stable | Delay begins after dispatch |
| Gateway CPU/event loop | Raise quota on same affinity, then separately vary affinity | Loop delay and callback stalls shrink alongside client tail | No change in local queue or error rate |
| Shared hardware | Remove competing work or move one component, then use a transport-matched control | Host pressure and stalls move together | Network change alone explains effect |

Use the inference-only benchmark with matched request sizes, arrival bursts and service delay distribution as an independent capacity check. Compare timeouts with the server's receipt and completion timeline. If server work finished before client timeout, inspect return transport and callback scheduling. Increasing a timeout can hide failures and is unsuitable as proof of additional capacity. If two factors interact, use a randomized 2×2 design and report interaction. Confirm by reversing the intervention and reproducing on independent seeds.

### Pilot B · Java 2 vCPU

Re-find the edge near the historical 5,600-session point. Align queued work, JFR pauses, safepoints, per-core pressure, quota periods and inference latencies. Compare stall windows against matched healthy windows at the same offered load. Change heap size with collector, CPU and memory limit fixed and sufficient headroom. Separately vary CPU quota. If pauses shrink without a tail improvement, downgrade GC as the explanation. Measure JFR overhead separately. Extend the test long enough to include multiple GC cycles. A 45-second run may miss them.

### Validate the diagnosis itself

Blind the investigating agent to randomized injected causes. Include clean controls, constrained generator, delayed simulator, gateway stalls, permit pressure, recorder loss, missing telemetry and mixed faults. Separate protocol faults from measurement faults. Score component localization, false blame on healthy controls, correct abstention, useful next intervention and recovery after reversal. Keep challenge seeds separate from development. Rotate withheld burst, jitter, churn and overload-recovery workloads. Never let a candidate alter the scorer, contract or hidden challenge selection.

Each finding must include attempt IDs, evidence validity, earliest observed anomaly, plausible alternatives, intervention, predicted mediator, actual mediator and outcome deltas, uncertainty, reversal, and limits. Label it observed, supported, reproduced by intervention or unresolved. A failure can be real while the responsible component remains unknown.

## Review and exit criteria

Start with PR 1 and a minimal end-to-end replay fixture. Keep existing runs available for comparison. Run just harness-test, relevant Rust workspace checks, just analysis-check and service-specific checks from AGENTS.md as applicable. Validate Helm rendering and dry-run before any authorized cluster experiment. Report hardware checks separately from local tests. Limit early experiments to the benchmark namespace and a bounded run budget.

Deliver a versioned harness, two replayable example attempts, calibration report, mutation matrix, observer-effect report, query examples, one completed intervention study and one unresolved or falsified hypothesis if observed. Gate expansion to all 13 implementations on evidence that the pilot can discriminate measurement faults from system faults. Only then re-sweep and publish. Keep historical capacity tables labeled by measurement version.
