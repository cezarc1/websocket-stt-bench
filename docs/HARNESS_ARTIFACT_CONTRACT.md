# Harness artifact contract (v1)

Status: frozen for Milestone 1. Changes go through the lead and bump a version string. This is the interface between the recorder, the inference witness, the runner and the offline judge. It implements `docs/HARNESS_RECORDING_SPEC.md` with the deviations listed in §9.

All integers are little-endian. All times inside an attempt are **microseconds since the recorder's run epoch**, unless a field name ends in `_ns`.

## 1. Threat model

The adversary is an optimizing agent that may change only its gateway. It can read this repo. The harness must make shortcuts not pay: answering without calling inference, caching across runs, dropping or reordering audio, going quiet at the end, answering from another session, running more than one inference request per connection. It does not need to resist a gateway that attacks the simulator's admin port or brute-forces a 64-bit secret.

## 2. Attempt directory

One directory per attempt, never overwritten: `<label>-<sessions>-<UTC yyyymmddThhmmssZ>-<6 hex>`.

| File | Writer | Contents |
|---|---|---|
| `run.json` | recorder | plan, arguments, epoch, counters (§4.1) |
| `sessions.jsonl` | recorder | one line per planned session (§4.2) |
| `frames.bin` | recorder | per-frame send record (§4.3) |
| `inbound.bin` | recorder | every inbound WebSocket message, raw (§4.4) |
| `LOADGEN_MANIFEST.json` | recorder | sizes, record counts, SHA-256 of the four files above |
| `ledger-<replica>.bin` | runner, from simulator | per-request witness records (§5) |
| `runner.json` | runner | exit status, digests, placement, secret, expected config (§6) |
| `loadgen.log` | runner | pod log, for humans only |
| `RUN_MANIFEST.json` | runner | SHA-256 and size of every file above; written last |
| `verdicts/<evaluator>-<slo hash>.json` | judge | derived; not covered by the manifest |

An attempt without a matching `RUN_MANIFEST.json` is INVALID. Manifests are `{"format":"stt-manifest/1","files":{"<name>":{"bytes":N,"sha256":"<hex>","records":N|null}}}` with keys sorted.

## 3. Workload seed and run secret

Both are `u64`, chosen by the runner per attempt. `mix64` is the splitmix64 finalizer already in `loadgen/rust/src/protocol.rs`; note `mix64(0) == 0`.

- **Workload seed** (known to the recorder and judge, and in practice to the gateway since it sees the audio):
  `frame_payload_seeded(seed, session, seq)` is today's `frame_payload` with the initial state `mix64(mix64(session ^ mix64(seed)) ^ seq)`. Seed 0 reproduces today's bytes exactly, so existing goldens hold.
- **Run secret** (known only to the simulator and the judge; never sent to the recorder or the gateway):
  `keyed_transcript(checksum, secret) = POOL[k % 24]` where `k = checksum as u64` when `secret == 0`, else `mix64(secret ^ (checksum as u64))`. Secret 0 reproduces today's transcript.
- **Seeded delay**: the simulator derives each request's delay from `mix64(delay_seed ^ mix64((checksum as u64) << 32 | audio_bytes as u32 as u64))` used as the seed of a splitmix64 stream that supplies the uniform draws for batch wait, the log-normal (Box–Muller) and the long-tail coin. Same distribution parameters as today. `delay_seed` is the workload seed.

## 4. Recorder output

Binary name `stt-record` (new; the existing `stt-loadgen` is left untouched as the legacy pipeline).

Hot-path rules: during load a session task only speaks the protocol and appends to its own preallocated buffers. No JSON decode, verification, histograms, channels, locks shared across sessions, or file I/O. The receive time is taken immediately after the read returns. Sending and receiving must not block each other.

Timeline (all from the plan, so the judge can recompute it): `measure_start = ramp + spread + warmup`; `measure_end = measure_start + measure`; `send_end = measure_end + margin` (default margin 5 s); then stop sending, keep receiving until the server closes or `drain` (default 5 s) passes, then close. Frame `k` (1-based) of a session is scheduled at `first_tick + (k-1) × 20 000`. Every tick scheduled strictly before `send_end` is attempted; a late tick fires immediately (catch-up), none is skipped while the session is alive.

### 4.1 `run.json`

```json
{"format":"stt-artifact/1","attempt_id":"…","recorder":{"git_sha":"…","version":"…","tokio_workers":8},
 "args":{…all CLI arguments…},"url":"ws://…","workload_seed":"0x…",
 "plan":{"sessions":N,"ramp_us":…,"spread_us":…,"warmup_us":…,"measure_us":…,"margin_us":…,"drain_us":…,
         "measure_start_us":…,"measure_end_us":…,"send_end_us":…,"frame_interval_us":20000,"frame_bytes":640},
 "epoch":{"monotonic_ns":…,"realtime_ns":…},
 "clock_pairs":[{"t_us":…,"monotonic_ns":…,"realtime_ns":…,"read_uncertainty_ns":…}],
 "process":{"cpu_user_us":…,"cpu_system_us":…,"peak_rss_bytes":…},
 "counters":{"frames_recorded":…,"inbound_records":…,"inbound_bytes":…,"buffer_regrowths":…,"truncated_messages":…}}
```

`monotonic_ns` is `CLOCK_MONOTONIC`, which is shared by every pod on one Linux node; this is what lets recorder and simulator times be compared directly on the single-node bench. `clock_pairs` are taken once per second by a separate thread, never by a session task.

### 4.2 `sessions.jsonl`

One JSON object per planned session, in id order, **including sessions that never connected**:

`session`, `planned_start_us`, `connect_start_us`, `connect_end_us`, `start_sent_us`, `first_tick_us`, `frames_attempted`, `frames_completed`, `close_sent_us`, `end_us`, `outcome`, `error` (text or null). Unreached stages are `null`.

`outcome` ∈ `ok`, `connect_timeout`, `connect_error`, `send_timeout`, `close_grace_timeout`, `session_timeout`, `closed_by_server`, `ws_error`, `task_panic`.

### 4.3 `frames.bin`

Header: `"STTFRM01"` (8 bytes), `session_count u32`, `reserved u32 = 0`.
Then per session in id order: `session u32`, `frame_count u32`, then `frame_count` records of 12 bytes:
`attempt_us u32` (send started), `done_us u32` (send returned), `status u8` (1 completed, 2 timed out, 3 failed), 3 zero bytes.
Record `i` (0-based) is frame `seq = i + 1`. Only attempted frames are present.

### 4.4 `inbound.bin`

Header: `"STTINB01"` (8 bytes), `record_count u64`.
Records grouped by session in id order, arrival order within a session:
`session u32`, `recv_us u32`, `opcode u8` (1 text, 2 binary, 8 close, 9 ping, 10 pong), `flags u8` (bit 0 = truncated to 65 536 bytes), `close_code u16` (0 unless close), `len u32`, then `len` raw bytes (for a close record, the reason text).

## 5. Inference witness ledger

The simulator keeps a preallocated in-memory ledger (`LEDGER_CAPACITY`, default 4 000 000 records) and pushes one record per request, under one short lock, when the request ends **or is abandoned** (the handler future is dropped). On overflow it counts and stops recording; it never reallocates.

Admin listener on a separate port (`ADMIN_PORT`, default 9001), not on the gateway-facing port:
- `POST /admin/epoch` body `{"attempt_id":"…","run_secret":"0x…","delay_seed":"0x…"}`: clears the ledger and sets the secret and seed.
- `GET /admin/ledger`: the file below. `GET /admin/status`: JSON counters.

`ledger-<replica>.bin`: header `"STTLED01"` (8 bytes), `record_count u64`, `overflow_count u64`, `epoch_monotonic_ns u64`, `epoch_realtime_ns u64`. Then 48-byte records:

| Field | Type | Meaning |
|---|---|---|
| `arrive_us` | u64 | body fully received, µs since the ledger epoch |
| `d_admit_us` | u32 | permit acquired, delta from arrive |
| `d_compute_start_us` | u32 | blocking closure entered |
| `d_compute_end_us` | u32 | blocking closure returned |
| `d_done_us` | u32 | response ready (after the simulated delay), or abandonment time |
| `requested_delay_us` | u32 | seeded delay asked for |
| `fingerprint` | u64 | `fingerprint64` of the body (below); the matching key |
| `checksum` | u32 | stub checksum of the body (diagnostic only; 32 bits collide at this volume) |
| `audio_bytes` | u32 | body length |
| `cpu_passes` | u16 | |
| `status` | u8 | 1 ok, 2 abandoned, 3 rejected (bad body) |
| `reserved` | u8 | 0 |

A stage not reached is `0xFFFF_FFFF`. Field order: `arrive_us`, the five `u32` deltas/delay, `fingerprint`, `checksum`, `audio_bytes`, `cpu_passes`, `status`, `reserved`.

`fingerprint64(bytes)`: `h = 0x9E37_79B9_7F4A_7C15 ^ len`; for each 8-byte little-endian word `w` (the final partial word zero-padded) `h = (h ^ w) × 0x9E37_79B9_7F4A_7C15` (wrapping), then `h ^= h >> 32`; result `mix64(h)`. It is independent of the FNV stub checksum. `(fingerprint, audio_bytes)` identifies `(session, oldest..=newest)` because the judge recomputes the fingerprint of every response range's expected audio. With ~10^6 requests per run the chance of any 64-bit collision is about 3e-8; a 32-bit key would give ~80 colliding pairs.

## 6. `runner.json`

```json
{"format":"stt-runner/1","attempt_id":"…","label":"…","run_secret":"0x…","workload_seed":"0x…",
 "expected":{"cpu_passes":4,"model_delay_ms":75},
 "loadgen":{"exit_code":0,"reason":"Completed|OOMKilled|DeadlineExceeded|Error","image_digest":"sha256:…"},
 "gateway":{"image_digest":"…","restarts_before":0,"restarts_after":0,"cpu_limit":"1","affinity":"0,2"},
 "inference":{"image_digest":"…","replicas":3,"affinity":"12-15","ledgers":["ledger-0.bin",…]},
 "node":{"name":"…","foreign_pods":["ns/name",…]},
 "shape":"1vcpu"}
```

`foreign_pods` lists every running pod on the node outside the bench namespace and `kube-system`. A non-empty list does not fail the attempt; the judge records it as a note and marks the attempt not publication-eligible.

## 7. Judge

`stt-eval <attempt-dir> --slo scripts/bench/slo.json [--out <file>]`. Pure function of the attempt directory and the SLO file. No wall-clock values in the output; object keys sorted; floats printed with fixed precision (3 decimals for ms, 9 for rates) so replays are byte-identical.

### 7.1 Definitions

- **Measured frame**: scheduled time in `[measure_start, measure_end)` and its session reached `first_tick`.
- **Response**: a text message that parses strictly as a `partial` or `error`. It covers `oldest..=newest`.
- **Measured response**: covers at least one measured frame.
- Per-response latency: `recv − sched(newest)` and `recv − sched(oldest)`. Per-frame latency: `recv − sched(k)` for each measured frame a partial covers. Quantiles are exact, nearest-rank (`ceil(q × n)`-th smallest).
- Frame outcome: **answered** (covered by a partial), **errored** (covered by an error frame), **lost** (completed send, session ended `ok` or outlived `send_end`, never covered), **unoffered** (not attempted, or session died first).
- **Send lag** of a measured frame is `attempt_k − sched_k`. It is **gateway-attributed** when frame `k` started within 1 000 µs of the previous send returning (`attempt_k − done_{k-1} < 1 000`) and the previous frame either had a blocked send (`done_{k-1} − attempt_{k-1} > 5 000`) or was itself gateway-attributed. That chain covers the whole catch-up burst after a blocked write. Otherwise the lag is **harness-attributed**: the task woke late with nothing blocking it. The harness quantile is taken over harness-attributed frames only (gateway-attributed frames are excluded, not counted as zero).

### 7.2 Checks

Evidence (any failure → INVALID): manifests present and matching; format known; `frames_recorded` and `inbound_records` reconcile with the files; no `task_panic`; loadgen exit code 0 and reason `Completed`; gateway restarts unchanged; harness-attributed send lag p99 ≤ `harness_lag_p99_ms`; frames scheduled but not attempted in sessions that stayed alive = 0.

Correctness (any failure → FAIL): malformed message or invalid partial; responses do not tile `1..` per session (gap, overlap, backwards); a response covers a frame whose send had not completed at `recv`; stub values wrong for `(seed, session, range)`, including `keyed_transcript` with the run secret and echoed `cpu_passes` / `model_delay_ms`; any **lost** measured frame; binary or truncated message.

Witness (needs ledgers; if absent, a `witness_missing` note and not publication-eligible; if present, failures → FAIL): every measured partial has a ledger record with the same fingerprint and length, status ok, and `done ≤ recv` after converting both to `monotonic_ns`; no two ledger records for the same session overlap in `[arrive, done)`; ledger overflow → INVALID.

SLO gates (→ FAIL): newest and oldest p50 / p95 per response; error rate.

### 7.3 Error rate (defaults, owner: the user)

`offered = planned_sessions × floor(measure_us / 1 000 000)`.
`errors = errored_opportunities + failed_sessions`, where an errored opportunity is one `(session, whole second of the measured window)` touched by at least one errored measured frame, counted once; and a failed session is any planned session whose outcome is not `ok`, counted once whether it failed before or after streaming began.
Admission failures, session failures and errored frames are also reported separately.

**Amended 2026-12-15 (owner decision, slo v2.4): failed sessions cost one error per lost second.** The second sentence above is replaced by: `errors = |E ∪ U|`, a set of `(session, second)` opportunities each counted once, with seconds `k = 0 … floor(measure_us / 1 000 000) − 1` and second `k` spanning `[measure_start + k s, measure_start + (k+1) s)`.
- `E` (errored): opportunities touched by at least one errored measured frame, as before.
- `U` (unserved): for every session that is an admission failure or a session failure (as defined in §7.5 and §7.7, including late starts, never-started sessions and `inbound_overflow`; excluding a server close with code 1000 at or after `send_end`), every second `k` during which the session was not streaming for the whole second: the second starts before `first_tick_us` (or `first_tick_us` is null), or ends after `end_us`. A failed session with no unserved whole second (it failed after `measure_end`, or inside the trailing margin) contributes its last second, `k = floor(measure_s) − 1`, so every failure costs at least one error.
- The verdict's `counts` gains `unserved_opportunities = |U|`; `admission_failures` and `session_failures` are still reported as session counts. `error_rate = errors / offered`, at most 1.
- `per_second[k].errors` counts `E ∪ U` in that second.
- Boundaries: a first tick exactly at a second's start, or an end exactly at its end, serves that second. A failed session with null `end_us` has every second unserved.

Example: 2 sessions, 2 s measured (4 opportunities); one session is closed by the server with 1011 at 0.5 s into the window. It was not streaming for the whole of second 0 or second 1, so `U` has 2 opportunities and the rate is 0.5 (it was 0.25 under the old rule).

### 7.4 Verdict file

```json
{"format":"stt-verdict/1","attempt_id":"…","evaluator":{"version":"…"},"slo":{"version":"…","sha256":"…"},
 "inputs":{"run_manifest_sha256":"…"},
 "verdict":"PASS|FAIL|INVALID","publication_eligible":true,
 "reasons":[{"class":"invalid|fail|note","code":"…","count":N,"detail":"…"}],
 "gates":[{"name":"newest_p50_ms","value":…,"threshold":…,"margin":…,"pass":true}],
 "counts":{"planned_sessions":…,"ok_sessions":…,"admission_failures":…,"session_failures":…,
           "frames_measured":…,"frames_answered":…,"frames_errored":…,"frames_lost":…,"frames_unoffered":…,
           "responses_measured":…,"offered_opportunities":…,"errored_opportunities":…},
 "latency_ms":{"per_response":{"newest":{"p50":…,"p95":…,"p99":…,"p999":…,"max":…},"oldest":{…}},
               "per_frame":{"p50":…,"p95":…,"p99":…,"p999":…,"max":…}},
 "harness":{"send_lag_harness_ms":{"p50":…,"p99":…,"p999":…,"max":…},"send_lag_gateway_ms":{…},
            "send_block_ms":{…},"late_frames_over_1ms":…},
 "witness":{"present":true,"requests":…,"abandoned":…,"matched_partials":…,"unmatched_partials":…,
            "unmatched_requests":…,"overlapping_pairs":…,"overflow":0,
            "queue_ms":{"p50":…,"p99":…},"service_ms":{"p50":…,"p99":…}},
 "per_second":[{"t":0,"responses":…,"newest_p50_ms":…,"errors":…,"send_lag_harness_p99_ms":…,"inference_inflight_max":…}]}
```

Precedence: INVALID over FAIL over PASS. `reasons` are sorted by class then code. Independently observed violations stay listed when the verdict is INVALID.

Reason codes: `manifest_missing`, `manifest_mismatch`, `format_unknown`, `counters_mismatch`, `task_panic`, `loadgen_exit`, `gateway_restarted`, `harness_lag`, `unattempted_frames`, `ledger_overflow`, `malformed_message`, `invalid_partial`, `continuity_gap`, `continuity_overlap`, `unsent_frame`, `stub_mismatch`, `transcript_mismatch`, `config_mismatch`, `lost_audio`, `unexpected_binary`, `witness_unmatched`, `witness_overlap`, `witness_missing`, `foreign_workload`, `gate_newest_p50`, `gate_newest_p95`, `gate_oldest_p50`, `gate_oldest_p95`, `gate_error_rate`, `zero_responses`, `flush_cadence`.

### 7.5 Clarifications (settled 2026-12-15 after two independent implementations disagreed or guessed)

- `publication_eligible` is true when the verdict is not INVALID and there are no `note` reasons. A clean FAIL is valid, publishable evidence of an edge.
- A file whose contents overrun or fall short of its own header count (for example a truncated `inbound.bin` sealed with a matching manifest) is `counters_mismatch`. `format_unknown` is only for an unknown `format` string or magic.
- When any recorder file cannot be parsed completely, `counts`, `latency_ms`, `harness`, `per_second` and every gate `value` are `null` (gate `pass` false, no `gate_*` reasons): nothing is computed from damaged evidence.
- `zero_responses` is class `fail`, raised when no partial covers a measured frame. Latency gates are then `value: null, pass: false` without their own `gate_*` reasons.
- Latency quantiles use measured partials only. `responses_measured` counts measured partials and measured error frames.
- `stub_mismatch` (numeric fields) and `transcript_mismatch` (keyed word of the *expected* checksum) are judged independently, so one bad response can raise both.
- Witness matching is by existence: every measured partial needs at least one ok ledger record with its fingerprint and length that finished before it was received. A ledger record belongs to the session whose response range has that fingerprint; two records of one session that overlap in time are `witness_overlap`, including two records for the same range (a hedged or duplicated request).
- Admission failure: outcome not `ok` and `first_tick_us` null. Session failure: outcome not `ok` and `first_tick_us` set.
- "Alive" for both `lost_audio` and `unattempted_frames`: outcome `ok`, or `end_us ≥ send_end`. A sent frame never covered in a session that died is unoffered.
- Tiling: `oldest` above the next expected seq is `continuity_gap`; below it is `continuity_overlap` (this covers duplicates and backwards ranges). Violating responses still count as responses.
- A truncated (flagged) message and a non-JSON text message are `malformed_message`; a binary message is `unexpected_binary`; an error frame with an impossible range is `malformed_message`.
- A response reaching past the last attempted frame is `unsent_frame` and is not stub-checked.
- `unattempted_frames` counts every scheduled tick before `send_end`, not only measured ones.
- `rms` matches at absolute-or-relative 1e-6 (`verify.rs::RMS_TOLERANCE`).
- Manifest `records`: `frames.bin` = total 12-byte frame records; `inbound.bin` = records; `sessions.jsonl` = lines; ledgers = records; JSON files `null`. A non-null value that disagrees with the file is `counters_mismatch`.
- `run.json` and `runner.json` must agree on `attempt_id` and `workload_seed`, and the plan timeline must follow from its durations; otherwise `counters_mismatch`.
- Reasons sort by class (`fail`, `invalid`, `note`) then code. `inputs.run_manifest_sha256` is `null` when the manifest is missing.
- Error rate with zero offered opportunities: 0 when there are no errors, otherwise 1.
- `witness.unmatched_requests` (ledger ok records matching no response) is added to the verdict; it is reported, not judged.
- `per_second`: a response belongs to the whole second (of the measured window) of its newest measured frame's scheduled time; `errors` is errored opportunities in that second; `inference_inflight_max` comes from the ledger. `queue_ms` is `d_admit`; `service_ms` is `d_done − d_admit`. `late_frames_over_1ms` counts harness-attributed frames only.
- Recorder: a Close frame without a status code is recorded as 1005. `first_tick_us` equals `start_sent_us`. `end_us` is always set. The server ending the connection before the recorder's Close is `closed_by_server`.
- Simulator delay draws, in order: batch-wait uniform, `u1`, `u2`, long-tail coin; uniform is `(x >> 11) × 2^-53`; normal is `sqrt(−2 ln(1 − u1)) × cos(2π u2)`; the delay is rounded to whole µs. Rejected requests and requests abandoned before compute returns have fingerprint and checksum 0.

- "Are `null`" means the top-level keys `counts`, `latency_ms`, `harness`, `per_second` (and `experience`, §7.6) are JSON `null`. The same applies to an unknown `format`, an unusable `runner.json`, an `attempt_id`/seed disagreement and an inconsistent timeline, even though the files parse.
- A partial that parses but fails validation is still a response when its range is well formed. Per-frame latency has one value per answered frame (its first answer). Without a ledger, witness counters are `null`. A truncated binary message stays `unexpected_binary`. A response claiming more than 30 000 frames is `malformed_message`. `loadgen.log` is verified when listed in `RUN_MANIFEST.json` but not required. `per_second` has one row per whole second of the measured window, no trailing partial row.

- **Witness tolerances** (added after the second cheat matrix produced two false positives on honest behaviour). Recorder and simulator timestamps come from two processes that each read the clock at slightly different points, so: a ledger record counts as finished before a partial when `done ≤ recv + witness.clock_tolerance_us` (default 1 000); and two records of one session count as `witness_overlap` only when they overlap by more than `witness.overlap_tolerance_us` (default 5 000). Observed honest skew was 4–37 µs on the first and 6–369 µs on the second (the simulator learns of an abandoned request slightly after the gateway has already sent its next one); a gateway running concurrent requests overlaps by hundreds of milliseconds, and one that skips inference has no record at all, so neither tolerance weakens a check.

### 7.6 Cadence gate and experience metrics (added 2026-12-15 after the first cheat matrix)

The first cheat matrix showed that a gateway flushing every 200 ms instead of every 1000 ms passed both evaluators. The protocol's flush interval is part of the task, so:

- **Cadence gate** (class `fail`, code `flush_cadence`): the median number of frames covered by a measured partial must be at least `cadence.min_median_frames` (default 40; the protocol's 1000 ms flush is 50 frames). Larger batches are allowed: they are back-pressure, and the latency gates judge them.

Reported, not gated, under a new top-level `experience` key (all from existing evidence):

- `gateway_added_ms` {p50, p95, p99, p999, max}: for each measured partial with a matching ledger record, newest-frame latency minus `d_done_us`, the request's full time inside the simulator (arrive to done). It is what the gateway added on top of the backend. Uses the earliest-arriving matching ok record. `null` without a ledger.
- `inter_partial_ms` {p50, p99, max}: gaps between consecutive measured responses of the same session, by `recv`.
- `max_gap_ms_per_session` {p50, p99, max}: each session's longest such gap.
- `bad_session_rate`: share of planned sessions that failed, or had any measured partial with newest latency above `experience.bad_latency_ms` (default 350, the p95 gate), or any errored or lost measured frame. 9 decimals.
- `first_partial_ms` {p50, p99, max}: `recv` of a session's first response minus `first_tick_us`. `connect_ms` {p50, p99, max}: `connect_end − connect_start`.
- `frames_per_partial` {p50, p10, min}: frames covered by measured partials.

### 7.7 Fixes from the independent reviews (2026-12-15, slo v2.3)

Two reviewers given only the code and this contract proved the following; each rule below closes one.

Judge:
- **Frame-weighted gate** (`gate_frame_p95`, class `fail`): per-frame latency p95 over all measured answered frames must be ≤ `gates.frame_p95_ms` (default 1650, the same number as the oldest-frame p95 gate: no frame of a conforming response can be later than its oldest frame). Per-response quantiles alone let a gateway starve whole sessions with one giant late partial each (30% of sessions waiting 11 s passed).
- `bad_session_rate` also counts a session with any measured frame whose per-frame latency exceeds `gates.frame_p95_ms`.
- **Late start**: a session with outcome `ok` whose `first_tick_us` is null or later than `measure_start` is an admission failure (one error). Otherwise a gateway that delays handshakes shrinks its own measured load unflagged.
- **Server close after `send_end`**: outcome `closed_by_server` with `end_us ≥ send_end` and close code 1000 is not a session failure.
- **Witness lower bound**: a ledger record matches a partial only if also `arrive ≥ attempt(newest frame of the range) − witness.clock_tolerance_us`. Inference cannot precede the audio.
- `plan.measure_us` (and warmup) must be whole seconds; otherwise INVALID `counters_mismatch`. A ledger file listed twice in `runner.json`, or `run_secret` 0, is INVALID `counters_mismatch`. `slo.json` with unknown keys is rejected (exit 2).
- Known and accepted, stated so nobody rediscovers them: the cadence gate has no upper bound (larger batches are limited only by the oldest-frame gates; 55/55/77-frame batches pass with ~17% fewer inference calls); one-in-flight is only checkable for requests whose range was answered (`unmatched_requests` is reported); a failed session costs one error however much audio it dropped (§7.3, owner's call); up to 5% of frames may be arbitrarily late (that is what a p95 gate means).
- **Internal consistency of recorder evidence** (found by damaging files and resealing them; these guard against recorder bugs, since a gateway cannot edit the files). Each is INVALID `counters_mismatch`: `runner.json` missing a required key of §6 or carrying an unknown one (a misspelled `ledgers` must not silently drop the witness); any frame attempted before its scheduled time `first_tick_us + (k−1) × 20 ms` (a first tick recorded too late, which would flatter every latency; one recorded too early only makes latency and send lag look worse, and is not detectable because real first frames are attempted up to several ms after the anchor); a frame with `done < attempt`, or attempts not non-decreasing within a session; an attempt later than `send_end + drain`; inbound `recv` not non-decreasing within a session or later than the session's `end_us`.

Recorder:
- The session loop must not let reads starve the send timer: when a tick is due it is sent before further reads, and at most 32 inbound messages are consumed between timer checks.
- **Inbound cap**: more than `max(4096, 8 × planned ticks / 50)` inbound messages or 8 MiB of payload on one session ends that session with outcome `inbound_overflow` (a session failure); the cap is recorded in `run.json`.
- On SIGTERM/SIGINT the recorder stops, writes what it has with `run.json` `"completed": false` and no `LOADGEN_MANIFEST.json`; the judge reports INVALID `loadgen_incomplete`.
- The epoch is taken as the midpoint of two `CLOCK_MONOTONIC` reads bracketing the `Instant` read, retried while the bracket exceeds 50 µs.
- Additions to `run.json`: `limits.inbound_max_messages`, `limits.inbound_max_payload_bytes` (stored bytes, after truncation; one cap per run, planned ticks = `send_end / 20 ms`), `epoch.read_uncertainty_ns`, `completed`. Sessions stopped by a signal have outcome `interrupted`, which the judge accepts as a known outcome (the attempt is INVALID `loadgen_incomplete` regardless). A release-build panic aborts the process and writes nothing; the runner then seals an attempt with no recorder files, which is INVALID.
- Stated limits: frame status 1 means the kernel accepted the bytes, not that the gateway read them; timer granularity makes sends about 1 ms late and latency is measured from the scheduled time, so that lateness is included (quantified at calibration).

## 8. Tiny reference attempt (hand-checkable)

Plan: 2 sessions, ramp 0, spread 0, warmup 1 s, measure 2 s, margin 1 s, drain 1 s; seed 0, secret 1 (the transcript is then `POOL[mix64(1 ^ checksum) % 24]`; a zero secret is INVALID by §7.7); both sessions `first_tick_us = 100 000`. Each session sends frames 1..=195 (ticks at 0.1 s … 3.98 s), every send takes 50 µs and starts on schedule.

Session 0 is honest: partials cover `1..=45`, `46..=95`, `96..=145`, `146..=195`, each received 100 000 µs after its newest frame's scheduled time.
Session 1: same, except the third response is an `error` frame for `96..=145`.

Measured frames are those scheduled in `[1 000 000, 3 000 000)`: seq 46..=145, so 100 per session.
Expected: `frames_answered` 150, `frames_errored` 50, `frames_lost` 0; `offered_opportunities` 4; errored opportunities 1 (session 1, second 1 of the window: frames 96..=145 are scheduled in `[2.0 s, 3.0 s)`); `failed_sessions` 0; error rate 0.25 → `gate_error_rate` FAIL. Measured responses: session 0 has `46..=95` and `96..=145` (two partials; `1..=45` and `146..=195` cover no measured frame), session 1 has one partial and one error. Per-response newest latency is 100.000 ms for all three measured partials; oldest is 1 080.000 ms.

The builder also emits the same plan with session 1 honest, which must PASS with error rate 0.

## 9. Deviations from the recording spec

- SLO file is JSON, not TOML (no TOML crate in the workspace; one fewer dependency).
- The recorder is a new binary; the legacy loadgen is not modified, so parity is an A/B of the two binaries at the same point, not an in-run dual emit. The legacy pipeline stays intact as the "naive evaluator".
- Gates stay per response; per-frame latency is reported only.
- The simulator ledger, run secret and seeded payloads are additions.
- Four-dimension verdicts are reduced to `verdict` + `publication_eligible` + classed reasons.
