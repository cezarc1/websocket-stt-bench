# Methodology

How the numbers in the [README](../README.md) were measured, what was validated, and what was not.
The detailed results are in [RESULTS.md](RESULTS.md); run history from before the code review is in [research/archive/RESULTS-run10.md](research/archive/RESULTS-run10.md).

## How the current numbers were measured (2026-12-17 to 28)

Same node, placement, harness and gates as run10 below. What changed:

- The servers' images were rebuilt after a code review of every server.
- The server pod is restarted before every attempt, so no attempt inherits state from an overloaded one.
- The load generator connects by address. Looking the server up by name for every session was failing runs on its own ([findings](research/findings.md), item 10).
- Each search starts at the previous edge instead of from scratch.

A number is still the highest load with two passes and a fail above it. Rust on `mio` was measured again on 2026-12-28 with the same harness, after a second round of tuning. Blood was measured with it the same day. Above about 12,500 to 13,200 sessions the load generator ends the measurement, so rows marked "≥" are lower bounds. The limits listed for run10 apply here too, except the reused pod.

## How the run10 numbers were measured (2026-12-16)

Same node, pod shape, pinning and images of the servers under test as run9; the load generator, the inference simulator and the evaluator are new ("harness v2", [contract](HARNESS_ARTIFACT_CONTRACT.md)). Everything ran on one k3s node (i9-13900F), each pod pinned to fixed P-cores: the server on 0,2 (one hyperthread on each of two P-cores, with a 1- or 2-vCPU CFS quota and 4 GiB), the Rust load generator on 4-11 (8 CPUs), and the shared inference simulator on 12-15 (3 replicas).

The load generator only records: every frame sent and every partial received goes into a sealed attempt directory, and a separate offline judge (`stt-eval`) reads it and returns PASS, FAIL or INVALID with reason codes. The simulator keeps its own ledger of every inference request, and the judge matches each partial to a real request, so a server cannot pass by answering without calling inference, and overlapping requests for one session are visible. Payloads and transcripts depend on a per-run seed and secret, so answers cannot be cached across runs or computed locally.

INVALID means the measurement failed, not the server (for example loadgen send lag p99 > 10 ms); such a point is re-run and never counted as a pass or a fail.

Each shape was searched by bisection starting at its run9 number (6-19 attempts per shape). "Confirmed" means two passes and no fail at that load, with a fail above it.

Before the campaign, a reference server on 4 CPUs passed at 2,000, 5,000, 9,000 and 11,000 sessions with loadgen send lag p99 ≤ 2.6 ms and no simulator queueing, so the fixtures are validated to 11,000 sessions.

At 17 of 21 edges the server was at its CPU limit while the loadgen and simulator had headroom; the other four (rust-sync, Go and Java at 2 vCPU, Bun at 1 vCPU) hit their edge below their CPU limit and the cause is not attributed.

### Limits of this run

1. Conformance was not re-run; the images are the ones that passed the 7-case in-cluster suite for run9.
2. A GPU workload was idling on the node (about 18 millicores), which the harness flags on every attempt, so by its own contract these numbers are exploratory.
3. Within one search the server pod was reused between attempts, so an attempt could inherit state from an overloaded one before it (the C++ 1-vCPU note in [the run10 results](research/archive/RESULTS-run10.md#notes-on-individual-rows)).
4. Two passes is a thin confirmation: read every ceiling as ±1-2 steps.
5. For rust-sync near its edge about half the attempts were INVALID for loadgen send lag while the repeat at the same load was clean; whether that is node noise or the server's back-pressure is open.

## Validation

Harness v2 was checked with a cheat matrix: a reference server with deliberate shortcuts, judged by both the run9 evaluator and the new one (laptop, 100 sessions). Skipping inference, going silent for the last ~4 s of a session, and flushing every 200 ms all passed the run9 evaluator and fail the new one; caching results across runs passed run9 and now gains nothing because each run has a new seed; running concurrent inference for one session is now visible as overlapping ledger records. One shortcut passes both: a server that adds 50 ms and reports `flush_lateness_ms: 0`. Self-reported lateness is ignored and server-added latency is reported but not gated, so this is treated as a slower server inside the budget, not a violation. The judge exists twice, in Rust and in Python, written independently from the contract; they agree on 75 of 75 fixture attempts. Not yet done: the cheat matrix has not been re-run since the last change to the error definition, the Python judge has not been run on the cluster attempts, and nothing above was repeated at the run10 loads. The run9 harness had its own validation (13 mutant builds of the Rust server, and latency calibration against injected delays of 0-300 ms tracking to within 3 ms); see the [harness spec](HARNESS_RECORDING_SPEC.md).

## The SLO: what "passing" means

"Passing" means every gate below holds when the offline judge (`stt-eval`) replays the recorded attempt (thresholds in `scripts/bench/slo.json`, v2.4; the latency thresholds are run9's):

| Gate | Threshold | What it bounds |
|---|---:|---|
| **Newest-frame p50** | **≤ 200 ms** | Responsiveness to freshest audio in a flushed batch |
| Newest-frame p95 | ≤ 350 ms | Tail on fresh audio |
| **Oldest-frame p50** | **≤ 1200 ms** | Worst per-frame wait after the 1000 ms flush interval |
| Oldest-frame p95 | ≤ 1650 ms | Tail on oldest buffered audio |
| Frame-weighted p95 | ≤ 1650 ms | The same oldest-frame bound taken per audio frame, so a few sessions answered in one late batch cannot hide |
| **Errors** | **≤ 1 / 100k session-seconds** | Errored responses (including timeouts and inference error frames) and seconds a failed session went unserved |
| **Correctness** | **0 errors** | Every partial verified: wrong stub values or transcript, dropped or misattributed frames, no matching inference request, wrong flush cadence |

The error rate is counted in session-seconds: each (session, second of the measured window) is one opportunity, and it is an error if any response in it errored or if the session had failed and was not streaming for that whole second. A failed session therefore costs one error per lost second, at least one (run9 charged one error per failed session). A point also fails on any correctness error regardless of latency: a partial whose stub values or transcript don't match what the judge recomputes from the frames that session actually sent (so misattributed frames fail too), a gap or overlap in the session's frame sequence, a partial with no matching request in the simulator's ledger, audio that is never answered, or partials arriving faster than the 1000 ms flush. A PASS under this judge is stricter than a run9 PASS in two ways: the frame-weighted gate and the per-second cost of failed sessions.

The error budget tolerates kernel/TCP stall noise while staying far tighter than typical production STT targets.

## What this experiment measures

The servers share the same black-box WebSocket contract:

- `GET /ws/stt` upgrades to WebSocket; `GET /health` returns 200.
- Client sends `{"type":"start"}` as text, then 640-byte binary PCM frames at 50 fps.
- Server flushes every 1000 ms to a shared Rust inference simulator.
- Server holds at most one in-flight inference request per connection.
- Server returns strict `partial` JSON with `oldest_frame_seq`, `newest_frame_seq`, `flush_lateness_ms`, and `inflight_model_jobs`.
- Invalid first message closes with `1002`; invalid binary frame size closes with `1003`.

The shared inference server is deterministic and simulates GPU-style latency with log-normal jitter, batch wait, and long-tail spikes. It is not a real ASR model. Real ASR weights, authentication, multi-tenancy, segmentation, retry/reconnect logic, and VAD are intentionally out of scope.

## Environment

- **Load generator:** `loadgen/rust/`, `tokio-tungstenite`. run10 uses the record-only `stt-record` and the offline judge `stt-eval`; the run9 loadgen (HDR histograms, in-line `partial` validation) is kept for comparison.
- **k3s node:** Intel Core i9-13900F, 32 logical CPUs, 64 GiB RAM, Ubuntu 24.04.3, kernel 7.0.0-38, k3s v1.37.1 (v1.35.4 before run9).
- **2026-11 runs:** server, loadgen and inference all on that node, each pinned to fixed P-cores (server 0,2; loadgen 4-11; inference 12-15) by `taskset` (a `cpu-pin` sidecar for servers); placement in `charts/stt-bench/values-colocated.yaml`, sweeps via `scripts/bench/homelab/campaigns/full-pass.sh`. The 2026-12 run10 uses the same placement, driven by `scripts/bench/homelab/campaigns/run10_campaign.sh`.
- **Scheduling caveat:** Kubernetes CPU limits are CFS quota, not affinity. On this hybrid CPU an unpinned server competes with the loadgen and inference for their P-cores; the unpinned co-located pass (run2) came in up to 21% lower, and the pinned-vs-unpinned A/B ([run history](research/archive/RESULTS-run10.md#run-history)) flips ceilings from pass to fail, so the pinning is part of the setup, not an optimization. Repeats and raw sample CSVs are the evidence.
- **Pinned versions:** `versions.lock.toml`.
- **Hardware:** Intel Core i9-13900F (8 P-cores with hyperthreading + 16 E-cores), 64 GiB, Ubuntu 24.04.3, k3s v1.37.1 (run9 and run10; v1.35.4 for earlier runs).

## Reproducing notes

The commands are in the [README](../README.md#running-it).

The Python server's interpreters (CPython 3.15.2t / 3.15.2) are container-only, so `just python-check` (part of `just check`) runs in Docker.

Local Compose runs the `single` or `multi` profile one at a time because profiles share host ports. Multi-vCPU capacity claims should be verified in-cluster; Compose under-reports once the server outpaces the in-VM inference simulator.

For reproducible Kubernetes runs, use `charts/stt-bench/` and `charts/stt-bench/README.md`. The chart renders the inference server, the Deployments of the servers under test, suspended loadgen/inferbench Jobs, and results PVC. Analysis uses paired `*.summary.json` / `*.samples.csv` artifacts:

```sh
just analyze-results <input-dir> <output-dir>
```

## Known gaps

The current setup models compute saturation but not every backpressure path. Open: bounded per-connection input buffers with overflow policy, client-side send-wait time as a KPI, per-connection queue/drop metrics, a cross-connection job-queue limit, and overload conformance/stress checks.

**Inference-server placement:** local Compose under-reports fast server capacity once the server can outpace the in-VM simulator. Use the in-cluster path for capacity claims.
