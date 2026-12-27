#!/usr/bin/env python3
"""Independent Python reference for the harness-v2 offline judge.

Written from docs/HARNESS_ARTIFACT_CONTRACT.md only (plus the payload / stub /
ledger byte layouts it points at). It deliberately shares no code with the
Rust judge (`stt-eval`): the two are compared fixture by fixture with
`compare.py`, and a disagreement means the contract is ambiguous or one side
is wrong.

Three parts, stdlib only:

1. Ports: `mix64`, `frame_payload_seeded`, `compute_stub`, `keyed_transcript`,
   `fingerprint64`.
2. Builder: `Scenario` -> a complete attempt directory (contract 2-6).
3. Judge: `judge(attempt_dir, slo_path) -> dict` (contract 7.4) and
   `dumps_verdict`.

The contested readings are settled by contract 7.5 ("Clarifications") and the
send-lag chain rule of 7.1; the judge below cites the bullet it implements
where it matters. Choices 7.5 still leaves open, taken here:

 J1  "cannot be parsed completely" (7.5) makes the top-level `counts`,
     `latency_ms`, `harness` and `per_second` keys JSON null. The same applies
     when the files parse but cannot say what was planned: an unknown
     `format`, an unusable runner.json, run.json / runner.json disagreeing on
     attempt_id or workload_seed, or a plan timeline that does not follow.
 J2  A partial that parses but fails validation is `invalid_partial` and, by
     7.1 ("parses strictly"), still a response when its range is well formed.
 J3  Per-frame latency has one value per answered frame: its first answer.
 J4  Without a usable ledger the witness counters are null, not zero.
 J5  Echoed cpu_passes / model_delay_ms are part of the stub check, so they
     are skipped too for a response reaching past the last attempted frame.

Contract 7.7 (fixes from the independent reviews) is implemented below; the
readings it leaves open, taken here:

 K1  The new `frame_p95_ms` gate is appended after `error_rate` in `gates`.
 K2  A plan whose warmup or measure is not whole seconds is an inconsistent
     timeline (J1: nothing is computed). A zero run_secret and a ledger listed
     twice are `counters_mismatch` too, but the recorder evidence is intact,
     so the numbers are still computed; a duplicated ledger list is not used
     as a witness at all.
 K3  A session counts as ok when its outcome is `ok`, or `closed_by_server`
     with `end_us >= send_end` and its last inbound Close record carrying
     code 1000. A session that counts as ok but has no first tick, or one
     later than measure_start, is an admission failure. Admission and session
     failures are both "failed" for `bad_session_rate`.
 K4  The witness lower bound uses the send attempt time of the range's
     newest frame, converted with the run epoch like `recv`.
 K5  A missing LOADGEN_MANIFEST.json is `loadgen_incomplete` instead of
     `manifest_missing`, and RUN_MANIFEST.json is then not required to list
     it (listing a file that is absent is still `manifest_mismatch`).
     `"completed"` absent from run.json means complete.
 K7  Internal consistency of recorder evidence (7.7). Each kind of violation
     is counted once per session. "first_tick_us differing from the schedule
     anchor implied by its frame records" is read as the one thing frame
     records do imply exactly: no frame is attempted before its scheduled
     time `first_tick + (k-1) x 20 ms`. Equality with frame 1's attempt is
     NOT required: real recorder timers fire late (frame 1 is attempted
     9..7657 us after first_tick in the 2026-12-16 local attempts).
     runner.json keys are checked at the top level and inside the five
     objects of contract 6; `local` (an opaque value written by
     scripts/bench/local_attempt.py) is the one extra top-level key allowed.
     The evidence is still judged after any of these.
 K6  `_comment` is a known top-level SLO key (the shipped file has one); any
     other unknown key, at any level, raises `SloError` (CLI exit 2).

Contract 7.3 as amended for slo v2.4 (a failed session costs one error per
lost second) is implemented below; the readings it leaves open, taken here:

 L1  "Failed" is exactly the sessions counted in `admission_failures` or
     `session_failures` (K3), so an `ok` late start is failed and a code-1000
     server close at or after send_end is not.
 L2  Second k is unserved when `measure_start + k s < first_tick_us` (strict:
     a first tick exactly on the second's start serves it) or
     `measure_start + (k+1) s > end_us` (strict: ending exactly on the
     second's end serves it). Both tests apply to every failed session,
     whatever its outcome. A failed session whose `end_us` is null (7.5 says
     it is always set) is not shown to have streamed: all its seconds.
 L3  With no whole second in the window there is no "last second", so U is
     empty; the 7.5 zero-offered rule ("0 when there are no errors, otherwise
     1") then counts a failed session as an error, as it did before v2.4.
"""
import hashlib
import json
import math
import os
import struct
import sys
from functools import cache

U64 = (1 << 64) - 1
SPLITMIX_GAMMA = 0x9E37_79B9_7F4A_7C15
FNV_OFFSET = 2_166_136_261
FNV_PRIME = 16_777_619
FRAME_BYTES = 640
SAMPLES_PER_FRAME = 320
SAW_PERIOD = 20_000
SAW_STEP = 17
NOISE_HALF = 256

TRANSCRIPT_POOL = (
    "the", "quick", "brown", "fox", "jumps", "over", "lazy", "dog", "hello", "world",
    "yes", "no", "okay", "right", "left", "stop", "go", "wait", "ready", "done",
    "again", "now", "later", "never",
)  # fmt: skip

EVALUATOR_VERSION = "stt-golden-py/6"

# --------------------------------------------------------------------------
# 1. Ports
# --------------------------------------------------------------------------


def mix64(z: int) -> int:
    """splitmix64 finalizer; mix64(0) == 0."""
    z &= U64
    z = ((z ^ (z >> 30)) * 0xBF58_476D_1CE4_E5B9) & U64
    z = ((z ^ (z >> 27)) * 0x94D0_49BB_1331_11EB) & U64
    return z ^ (z >> 31)


def frame_payload_seeded(seed: int, session: int, seq: int) -> bytes:
    """640 bytes of PCM for frame `seq` (1-based) of `session` under `seed`."""
    state = mix64(mix64((session ^ mix64(seed)) & U64) ^ seq)
    carrier = state % SAW_PERIOD
    samples = []
    for _ in range(FRAME_BYTES // 8):
        state = (state + SPLITMIX_GAMMA) & U64
        noise = mix64(state)
        for lane in range(4):
            jitter = ((noise >> (16 * lane)) & 0x1FF) - NOISE_HALF
            samples.append(carrier - SAW_PERIOD // 2 + jitter)
            carrier += SAW_STEP
            if carrier >= SAW_PERIOD:
                carrier -= SAW_PERIOD
    return struct.pack("<%dh" % len(samples), *samples)


def compute_stub(payload: bytes, passes: int) -> dict:
    """FNV-1a checksum / RMS / zero crossings; transcript is the unkeyed word."""
    count_in = len(payload) // 2
    samples = struct.unpack("<%dh" % count_in, payload[: 2 * count_in])
    checksum = FNV_OFFSET
    zero_crossings = 0
    sum_squares = 0
    sample_count = 0
    previous = 0
    for pass_index in range(passes):
        bias = 32_768 + pass_index
        for sample in samples:
            if sample_count > 0 and ((sample < 0) != (previous < 0)):
                zero_crossings += 1
            checksum ^= (sample + bias) & 0xFFFF
            checksum = (checksum * FNV_PRIME) & 0xFFFF_FFFF
            sum_squares += sample * sample
            sample_count += 1
            previous = sample
    rms = 0.0 if sample_count == 0 else math.sqrt(float(sum_squares) / float(sample_count))
    return {
        "rms": rms,
        "zero_crossings": zero_crossings,
        "checksum": checksum,
        "samples": sample_count,
        "transcript": TRANSCRIPT_POOL[checksum % len(TRANSCRIPT_POOL)],
        "audio_bytes": len(payload),
    }


def keyed_transcript(checksum: int, secret: int) -> str:
    key = checksum if secret == 0 else mix64(secret ^ checksum)
    return TRANSCRIPT_POOL[key % len(TRANSCRIPT_POOL)]


def fingerprint64(data: bytes) -> int:
    h = SPLITMIX_GAMMA ^ len(data)
    whole = len(data) - len(data) % 8
    if len(data) != whole:
        data = data + b"\x00" * (8 - len(data) % 8)
        whole = len(data)
    for (word,) in struct.iter_unpack("<Q", data[:whole]):
        h = ((h ^ word) * SPLITMIX_GAMMA) & U64
        h ^= h >> 32
    return mix64(h)


@cache
def range_audio(seed: int, session: int, oldest: int, newest: int) -> bytes:
    return b"".join(frame_payload_seeded(seed, session, q) for q in range(oldest, newest + 1))


@cache
def _range_stub(seed: int, session: int, oldest: int, newest: int, passes: int) -> tuple:
    st = compute_stub(range_audio(seed, session, oldest, newest), passes)
    return tuple(sorted(st.items()))


def range_stub(seed: int, session: int, oldest: int, newest: int, passes: int) -> dict:
    return dict(_range_stub(seed, session, oldest, newest, passes))


@cache
def range_fingerprint(seed: int, session: int, oldest: int, newest: int) -> int:
    return fingerprint64(range_audio(seed, session, oldest, newest))


def hex64(value: int) -> str:
    return "0x%016x" % value


# --------------------------------------------------------------------------
# 2. Builder
# --------------------------------------------------------------------------

RUN_EPOCH_MONOTONIC_NS = 5_000_000_000_000
RUN_EPOCH_REALTIME_NS = 1_767_225_600_000_000_000  # 2026-01-01T00:00:00Z
LEDGER_EPOCH_LEAD_NS = 2_500_000_123  # ledger epoch is this long before the run epoch
LEDGER_REPLICA_STEP_NS = 1_000_000_777
LOADGEN_FILES = ("run.json", "sessions.jsonl", "frames.bin", "inbound.bin")


class Plan:
    def __init__(
        self,
        sessions,
        ramp_us=0,
        spread_us=0,
        warmup_us=1_000_000,
        measure_us=2_000_000,
        margin_us=1_000_000,
        drain_us=1_000_000,
        frame_interval_us=20_000,
    ):
        self.sessions = sessions
        self.ramp_us = ramp_us
        self.spread_us = spread_us
        self.warmup_us = warmup_us
        self.measure_us = measure_us
        self.margin_us = margin_us
        self.drain_us = drain_us
        self.frame_interval_us = frame_interval_us

    @property
    def measure_start_us(self):
        return self.ramp_us + self.spread_us + self.warmup_us

    @property
    def measure_end_us(self):
        return self.measure_start_us + self.measure_us

    @property
    def send_end_us(self):
        return self.measure_end_us + self.margin_us

    def sched(self, first_tick_us, seq):
        return first_tick_us + (seq - 1) * self.frame_interval_us

    def scheduled_count(self, first_tick_us, before_us=None):
        """Number of ticks scheduled strictly before `before_us` (default send_end)."""
        limit = self.send_end_us if before_us is None else before_us
        if first_tick_us >= limit:
            return 0
        return -(-(limit - first_tick_us) // self.frame_interval_us)

    def to_json(self):
        return {
            "sessions": self.sessions,
            "ramp_us": self.ramp_us,
            "spread_us": self.spread_us,
            "warmup_us": self.warmup_us,
            "measure_us": self.measure_us,
            "margin_us": self.margin_us,
            "drain_us": self.drain_us,
            "measure_start_us": self.measure_start_us,
            "measure_end_us": self.measure_end_us,
            "send_end_us": self.send_end_us,
            "frame_interval_us": self.frame_interval_us,
            "frame_bytes": FRAME_BYTES,
        }


class Resp:
    """One inbound WebSocket message of a session.

    kind: "partial" | "error" (built from the range), or "text" | "binary" |
    "close" | "ping" | "pong" (raw payload).
    recv_us: explicit, or `latency_us` after the newest frame's scheduled time.
    source: (seed, session) the stub values are computed FROM (default: the
    run's seed and this session), to model answers taken from elsewhere.
    transcript_secret: secret used for the transcript (default: the run secret).
    fields: overrides merged into the JSON object (value `...` deletes a key).
    witness: True -> an ok ledger record; "abandoned" -> an abandoned record;
    False -> none.
    """

    def __init__(
        self,
        kind,
        oldest=None,
        newest=None,
        recv_us=None,
        latency_us=100_000,
        source=None,
        transcript_secret=None,
        fields=None,
        witness=None,
        raw=b"",
        close_code=0,
        flags=0,
    ):
        self.kind = kind
        self.oldest = oldest
        self.newest = newest
        self.recv_us = recv_us
        self.latency_us = latency_us
        self.source = source
        self.transcript_secret = transcript_secret
        self.fields = fields or {}
        self.witness = (kind == "partial") if witness is None else witness
        self.raw = raw
        self.close_code = close_code
        self.flags = flags


def tile_ranges(frame_count, first=45, step=50):
    """[(1,45),(46,95),...] covering 1..=frame_count; the last range absorbs the rest."""
    ranges = []
    oldest, newest = 1, min(first, frame_count)
    while oldest <= frame_count:
        if frame_count - newest < step:
            newest = frame_count
        ranges.append((oldest, newest))
        oldest, newest = newest + 1, newest + step
    return ranges


class Session:
    """A planned session. `first_tick_us=None` means it never started streaming.

    frames: list of [attempt_us, done_us, status]; default is every scheduled
    tick (before `died_at_us` if set), sent on schedule in `send_us`.
    responses: list of Resp; default is an honest tiling (see `tile_ranges`),
    limited to responses received before `died_at_us`.
    """

    def __init__(
        self,
        plan,
        first_tick_us=100_000,
        outcome="ok",
        error=None,
        died_at_us=None,
        send_us=50,
        latency_us=100_000,
    ):
        self.plan = plan
        self.first_tick_us = first_tick_us
        self.outcome = outcome
        self.error = error
        self.died_at_us = died_at_us
        self.end_us = None  # set to override the `end_us` the row would get
        self.no_end = False  # True writes `"end_us": null` (a recorder never does)
        self.frames = []
        self.responses = []
        if first_tick_us is None:
            return
        count = plan.scheduled_count(first_tick_us, died_at_us)
        for seq in range(1, count + 1):
            at = plan.sched(first_tick_us, seq)
            self.frames.append([at, at + send_us, 1])
        full = plan.scheduled_count(first_tick_us)
        for oldest, newest in tile_ranges(full):
            recv = plan.sched(first_tick_us, newest) + latency_us
            if died_at_us is not None and recv >= died_at_us:
                break
            self.responses.append(Resp("partial", oldest, newest, latency_us=latency_us))

    def sched(self, seq):
        return self.plan.sched(self.first_tick_us, seq)

    def resp(self, oldest):
        """The response whose range starts at `oldest`."""
        for r in self.responses:
            if r.oldest == oldest:
                return r
        raise KeyError(oldest)


def partial_fields(seed, secret, session, oldest, newest, passes=4, model_delay_ms=75):
    st = range_stub(seed, session, oldest, newest, passes)
    return {
        "type": "partial",
        "oldest_frame_seq": oldest,
        "newest_frame_seq": newest,
        "frames": newest - oldest + 1,
        "rms": st["rms"],
        "zero_crossings": st["zero_crossings"],
        "checksum": st["checksum"],
        "samples": st["samples"],
        "transcript": keyed_transcript(st["checksum"], secret),
        "audio_bytes": st["audio_bytes"],
        "cpu_passes": passes,
        "model_delay_ms": model_delay_ms,
        "flush_lateness_ms": 0.25,
        "inflight_model_jobs": 1,
    }


def error_fields(oldest, newest):
    frames = newest - oldest + 1
    return {
        "type": "error",
        "stage": "inference_request",
        "kind": "timeout",
        "message": "inference request timed out",
        "oldest_frame_seq": oldest,
        "newest_frame_seq": newest,
        "frames": frames,
        "audio_bytes": frames * FRAME_BYTES,
        "oldest_age_ms": 1080.0,
        "newest_age_ms": 100.0,
        "flush_lateness_ms": 0.25,
        "inference_elapsed_ms": 95.5,
        "inflight_gateway_batches": 1,
        "gateway_buffer_frames": 0,
        "inference_status": None,
        "retryable": True,
    }


OPCODES = {"partial": 1, "error": 1, "text": 1, "binary": 2, "close": 8, "ping": 9, "pong": 10}


def _deep_merge(base, extra):
    for key, value in extra.items():
        if isinstance(value, dict) and isinstance(base.get(key), dict):
            _deep_merge(base[key], value)
        else:
            base[key] = value
    return base


def _jdump(obj):
    return (json.dumps(obj, sort_keys=True, separators=(",", ":")) + "\n").encode()


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def write_manifest(attempt_dir, manifest_name, entries):
    """entries: [(file name, records or None)]. Hashes what is on disk now."""
    files = {}
    for name, records in entries:
        with open(os.path.join(attempt_dir, name), "rb") as fh:
            data = fh.read()
        files[name] = {"bytes": len(data), "sha256": sha256_hex(data), "records": records}
    with open(os.path.join(attempt_dir, manifest_name), "wb") as fh:
        fh.write(_jdump({"format": "stt-manifest/1", "files": files}))


class Scenario:
    """Compact description of one attempt; `build(parent_dir)` writes it.

    ledgers: "auto" (records derived from the responses' `witness`), or None
    (no ledger files, `inference.ledgers` empty).
    ledger_edit(records): optional hook to mutate the auto record list. Each
    record is a dict with recorder-time `arrive_t_us` and the ledger fields.
    runner: overrides deep-merged into runner.json.
    counters / run: overrides merged into run.json `counters` / top level.
    inbound_cut_bytes: bytes chopped off the end of inbound.bin BEFORE sealing.
    seal_run_manifest: False leaves RUN_MANIFEST.json out.
    interrupted: True models a recorder stopped by a signal (7.7): run.json
    says "completed": false and LOADGEN_MANIFEST.json is never written.
    tamper(attempt_dir): hook run AFTER both manifests are written.
    """

    def __init__(
        self,
        label,
        plan,
        sessions,
        seed=0,
        secret=0,
        ledgers="auto",
        replicas=1,
        ledger_overflow=0,
        ledger_edit=None,
        runner=None,
        counters=None,
        run=None,
        inbound_cut_bytes=0,
        seal_run_manifest=True,
        tamper=None,
        cpu_passes=4,
        model_delay_ms=75,
        interrupted=False,
    ):
        assert len(sessions) == plan.sessions
        self.label = label
        self.plan = plan
        self.sessions = sessions
        self.seed = seed
        self.secret = secret
        self.ledgers = ledgers
        self.replicas = replicas
        self.ledger_overflow = ledger_overflow
        self.ledger_edit = ledger_edit
        self.runner = runner or {}
        self.counters = counters or {}
        self.run = run or {}
        self.inbound_cut_bytes = inbound_cut_bytes
        self.seal_run_manifest = seal_run_manifest
        self.tamper = tamper
        self.cpu_passes = cpu_passes
        self.model_delay_ms = model_delay_ms
        self.interrupted = interrupted

    # -- helpers ------------------------------------------------------------

    def attempt_id(self):
        tag = sha256_hex(self.label.encode())[:6]
        return "%s-%d-20260101T000000Z-%s" % (self.label, self.plan.sessions, tag)

    def recv_us(self, sid, resp):
        if resp.recv_us is not None:
            return resp.recv_us
        return self.sessions[sid].sched(resp.newest) + resp.latency_us

    def message_bytes(self, sid, resp):
        if resp.kind == "partial":
            seed, src = resp.source if resp.source is not None else (self.seed, sid)
            secret = self.secret if resp.transcript_secret is None else resp.transcript_secret
            obj = partial_fields(
                seed, secret, src, resp.oldest, resp.newest, self.cpu_passes, self.model_delay_ms
            )
        elif resp.kind == "error":
            obj = error_fields(resp.oldest, resp.newest)
        else:
            return resp.raw
        for key, value in resp.fields.items():
            if value is ...:
                obj.pop(key, None)
            else:
                obj[key] = value
        return json.dumps(obj, separators=(",", ":")).encode()

    def ledger_record(self, sid, oldest, newest, arrive_t_us, status=1, d_done_us=80_000):
        """A ledger record for the audio the gateway really sent: (seed, sid, range)."""
        st = range_stub(self.seed, sid, oldest, newest, self.cpu_passes)
        return {
            "arrive_t_us": arrive_t_us,
            "d_admit_us": 10,
            "d_compute_start_us": 25,
            "d_compute_end_us": 1_500,
            "d_done_us": d_done_us,
            "requested_delay_us": 78_000,
            "fingerprint": range_fingerprint(self.seed, sid, oldest, newest),
            "checksum": st["checksum"],
            "audio_bytes": st["audio_bytes"],
            "cpu_passes": self.cpu_passes,
            "status": status,
        }

    def auto_ledger_records(self):
        records = []
        for sid, sess in enumerate(self.sessions):
            for resp in sess.responses:
                if not resp.witness or resp.kind not in ("partial", "error"):
                    continue
                # Response ready 18 ms before the client saw it; 80 ms in inference.
                arrive = self.recv_us(sid, resp) - 98_000
                status = 2 if resp.witness == "abandoned" else 1
                records.append(self.ledger_record(sid, resp.oldest, resp.newest, arrive, status))
        return records

    # -- writer -------------------------------------------------------------

    def build(self, parent_dir):
        plan = self.plan
        attempt_id = self.attempt_id()
        out = os.path.join(parent_dir, attempt_id)
        os.makedirs(out)

        def put(name, data):
            with open(os.path.join(out, name), "wb") as fh:
                fh.write(data)

        # frames.bin
        frames = bytearray(struct.pack("<8sII", b"STTFRM01", plan.sessions, 0))
        frames_recorded = 0
        for sid, sess in enumerate(self.sessions):
            frames += struct.pack("<II", sid, len(sess.frames))
            for attempt_us, done_us, status in sess.frames:
                frames += struct.pack("<IIB3x", attempt_us, done_us, status)
            frames_recorded += len(sess.frames)
        put("frames.bin", bytes(frames))

        # inbound.bin
        body = bytearray()
        inbound_records = 0
        inbound_bytes = 0
        truncated = 0
        for sid, sess in enumerate(self.sessions):
            for resp in sess.responses:
                payload = self.message_bytes(sid, resp)
                body += struct.pack(
                    "<IIBBHI",
                    sid,
                    self.recv_us(sid, resp),
                    OPCODES[resp.kind],
                    resp.flags,
                    resp.close_code,
                    len(payload),
                )
                body += payload
                inbound_records += 1
                inbound_bytes += len(payload)
                truncated += resp.flags & 1
        inbound = struct.pack("<8sQ", b"STTINB01", inbound_records) + bytes(body)
        if self.inbound_cut_bytes:
            inbound = inbound[: -self.inbound_cut_bytes]
        put("inbound.bin", inbound)

        # sessions.jsonl
        end_of_run = plan.send_end_us + plan.drain_us
        lines = []
        for sid, sess in enumerate(self.sessions):
            started = sess.first_tick_us is not None
            ok = sess.outcome == "ok"
            row = {
                "session": sid,
                "planned_start_us": 0,
                "connect_start_us": 100 + sid,
                "connect_end_us": 5_000 + sid if started else None,
                "start_sent_us": 5_100 + sid if started else None,
                "first_tick_us": sess.first_tick_us,
                "frames_attempted": len(sess.frames),
                "frames_completed": sum(1 for f in sess.frames if f[2] == 1),
                "close_sent_us": end_of_run if ok else None,
                "end_us": (
                    None
                    if sess.no_end
                    else sess.end_us
                    if sess.end_us is not None
                    else end_of_run + 1_000
                    if ok
                    else (sess.died_at_us if sess.died_at_us is not None else 5_000_100 + sid)
                ),
                "outcome": sess.outcome,
                "error": sess.error,
            }
            lines.append(json.dumps(row, separators=(",", ":")))
        put("sessions.jsonl", ("\n".join(lines) + "\n").encode())

        # run.json
        counters = {
            "frames_recorded": frames_recorded,
            "inbound_records": inbound_records,
            "inbound_bytes": inbound_bytes,
            "buffer_regrowths": 0,
            "truncated_messages": truncated,
        }
        counters.update(self.counters)
        seconds = end_of_run // 1_000_000 + 1
        run = {
            "format": "stt-artifact/1",
            "attempt_id": attempt_id,
            "recorder": {"git_sha": "0" * 40, "version": "golden-fixture", "tokio_workers": 8},
            "args": {
                "url": "ws://gateway:3000/ws/stt",
                "sessions": plan.sessions,
                "ramp_secs": plan.ramp_us / 1e6,
                "spread_secs": plan.spread_us / 1e6,
                "warmup_secs": plan.warmup_us / 1e6,
                "measure_secs": plan.measure_us / 1e6,
                "margin_secs": plan.margin_us / 1e6,
                "drain_secs": plan.drain_us / 1e6,
                "workload_seed": hex64(self.seed),
            },
            "url": "ws://gateway:3000/ws/stt",
            "workload_seed": hex64(self.seed),
            "plan": plan.to_json(),
            "epoch": {
                "monotonic_ns": RUN_EPOCH_MONOTONIC_NS,
                "realtime_ns": RUN_EPOCH_REALTIME_NS,
            },
            "clock_pairs": [
                {
                    "t_us": i * 1_000_000,
                    "monotonic_ns": RUN_EPOCH_MONOTONIC_NS + i * 1_000_000_000,
                    "realtime_ns": RUN_EPOCH_REALTIME_NS + i * 1_000_000_000,
                    "read_uncertainty_ns": 40,
                }
                for i in range(seconds)
            ],
            "process": {"cpu_user_us": 120_000, "cpu_system_us": 80_000, "peak_rss_bytes": 50_000_000},
            "counters": counters,
            "completed": not self.interrupted,
        }
        _deep_merge(run, self.run)
        put("run.json", _jdump(run))

        if not self.interrupted:
            write_manifest(
                out,
                "LOADGEN_MANIFEST.json",
                [
                    ("run.json", None),
                    ("sessions.jsonl", plan.sessions),
                    ("frames.bin", frames_recorded),
                    ("inbound.bin", inbound_records),
                ],
            )

        # ledgers
        ledger_names = []
        ledger_counts = {}
        if self.ledgers is not None:
            records = self.auto_ledger_records()
            if self.ledger_edit is not None:
                self.ledger_edit(records)
            records.sort(key=lambda r: r["arrive_t_us"])
            for replica in range(self.replicas):
                lead_ns = LEDGER_EPOCH_LEAD_NS + replica * LEDGER_REPLICA_STEP_NS
                mine = records[replica :: self.replicas]
                blob = bytearray(
                    struct.pack(
                        "<8sQQQQ",
                        b"STTLED01",
                        len(mine),
                        self.ledger_overflow if replica == 0 else 0,
                        RUN_EPOCH_MONOTONIC_NS - lead_ns,
                        RUN_EPOCH_REALTIME_NS - lead_ns,
                    )
                )
                for r in mine:
                    blob += struct.pack(
                        "<QIIIIIQIIHBB",
                        (r["arrive_t_us"] * 1_000 + lead_ns) // 1_000,
                        r["d_admit_us"],
                        r["d_compute_start_us"],
                        r["d_compute_end_us"],
                        r["d_done_us"],
                        r["requested_delay_us"],
                        r["fingerprint"],
                        r["checksum"],
                        r["audio_bytes"],
                        r["cpu_passes"],
                        r["status"],
                        0,
                    )
                name = "ledger-%d.bin" % replica
                put(name, bytes(blob))
                ledger_names.append(name)
                ledger_counts[name] = len(mine)

        # runner.json
        runner = {
            "format": "stt-runner/1",
            "attempt_id": attempt_id,
            "label": self.label,
            "run_secret": hex64(self.secret),
            "workload_seed": hex64(self.seed),
            "expected": {"cpu_passes": self.cpu_passes, "model_delay_ms": self.model_delay_ms},
            "loadgen": {"exit_code": 0, "reason": "Completed", "image_digest": "sha256:" + "a" * 64},
            "gateway": {
                "image_digest": "sha256:" + "b" * 64,
                "restarts_before": 0,
                "restarts_after": 0,
                "cpu_limit": "1",
                "affinity": "0,2",
            },
            "inference": {
                "image_digest": "sha256:" + "c" * 64,
                "replicas": max(1, len(ledger_names)),
                "affinity": "12-15",
                "ledgers": ledger_names,
            },
            "node": {"name": "bench-node", "foreign_pods": []},
            "shape": "1vcpu",
        }
        _deep_merge(runner, self.runner)
        put("runner.json", _jdump(runner))
        put("loadgen.log", ("golden fixture %s\n" % self.label).encode())

        if self.seal_run_manifest:
            entries = [
                ("run.json", None),
                ("sessions.jsonl", plan.sessions),
                ("frames.bin", frames_recorded),
                ("inbound.bin", inbound_records),
            ]
            if not self.interrupted:
                entries.append(("LOADGEN_MANIFEST.json", None))
            entries += [(name, ledger_counts[name]) for name in ledger_names]
            entries += [("runner.json", None), ("loadgen.log", None)]
            write_manifest(out, "RUN_MANIFEST.json", entries)

        if self.tamper is not None:
            self.tamper(out)
        return out


# --------------------------------------------------------------------------
# 3. Judge
# --------------------------------------------------------------------------

REASON_CLASS = {
    "manifest_missing": "invalid",
    "manifest_mismatch": "invalid",
    "format_unknown": "invalid",
    "counters_mismatch": "invalid",
    "task_panic": "invalid",
    "loadgen_exit": "invalid",
    "gateway_restarted": "invalid",
    "harness_lag": "invalid",
    "unattempted_frames": "invalid",
    "ledger_overflow": "invalid",
    "loadgen_incomplete": "invalid",
    "malformed_message": "fail",
    "invalid_partial": "fail",
    "continuity_gap": "fail",
    "continuity_overlap": "fail",
    "unsent_frame": "fail",
    "stub_mismatch": "fail",
    "transcript_mismatch": "fail",
    "config_mismatch": "fail",
    "lost_audio": "fail",
    "unexpected_binary": "fail",
    "witness_unmatched": "fail",
    "witness_overlap": "fail",
    "gate_newest_p50": "fail",
    "gate_newest_p95": "fail",
    "gate_oldest_p50": "fail",
    "gate_oldest_p95": "fail",
    "gate_error_rate": "fail",
    "gate_frame_p95": "fail",
    "zero_responses": "fail",
    "flush_cadence": "fail",
    "witness_missing": "note",
    "foreign_workload": "note",
}

OUTCOMES = (
    "ok",
    "connect_timeout",
    "connect_error",
    "send_timeout",
    "close_grace_timeout",
    "session_timeout",
    "closed_by_server",
    "ws_error",
    "task_panic",
    "inbound_overflow",  # 7.7: the recorder's per-session inbound cap
    "interrupted",  # 7.7: stopped by a signal; the attempt is loadgen_incomplete
)

COUNT_KEYS = (
    "planned_sessions",
    "ok_sessions",
    "admission_failures",
    "session_failures",
    "frames_measured",
    "frames_answered",
    "frames_errored",
    "frames_lost",
    "frames_unoffered",
    "responses_measured",
    "offered_opportunities",
    "errored_opportunities",
    "unserved_opportunities",
)

_U16, _U32, _U64T, _F64, _STR, _BOOL = "u16", "u32", "u64", "f64", "str", "bool"
PARTIAL_SCHEMA = {
    "oldest_frame_seq": _U64T,
    "newest_frame_seq": _U64T,
    "frames": _U64T,
    "rms": _F64,
    "zero_crossings": _U64T,
    "checksum": _U32,
    "samples": _U64T,
    "transcript": _STR,
    "audio_bytes": _U64T,
    "cpu_passes": _U32,
    "model_delay_ms": _U64T,
    "flush_lateness_ms": _F64,
    "inflight_model_jobs": _U64T,
}
ERROR_SCHEMA = {
    "stage": _STR,
    "kind": _STR,
    "message": _STR,
    "oldest_frame_seq": _U64T,
    "newest_frame_seq": _U64T,
    "frames": _U64T,
    "audio_bytes": _U64T,
    "oldest_age_ms": _F64,
    "newest_age_ms": _F64,
    "flush_lateness_ms": _F64,
    "inference_elapsed_ms": "opt_f64",
    "inflight_gateway_batches": _U64T,
    "gateway_buffer_frames": _U64T,
    "inference_status": "opt_u16",
    "retryable": _BOOL,
}
_INT_BITS = {_U16: 16, _U32: 32, _U64T: 64}


def _type_ok(kind, value):
    if kind.startswith("opt_"):
        return value is None or _type_ok(kind[4:], value)
    if kind in _INT_BITS:
        return type(value) is int and 0 <= value < (1 << _INT_BITS[kind])
    if kind == _F64:
        return type(value) in (int, float) and math.isfinite(value)
    if kind == _STR:
        return type(value) is str
    return type(value) is bool


def _strict_object(raw: bytes):
    def pairs(items):
        out = {}
        for key, value in items:
            if key in out:
                raise ValueError("duplicate key")
            out[key] = value
        return out

    def no_constant(name):
        raise ValueError(name)

    obj = json.loads(raw.decode("utf-8"), object_pairs_hook=pairs, parse_constant=no_constant)
    if type(obj) is not dict:
        raise ValueError("not an object")
    return obj


def parse_server_message(raw: bytes):
    """-> ("partial"|"error", fields) | ("invalid_partial", (why, fields)) | ("malformed", why).

    Strict like the serde schema: tagged by "type", unknown and duplicate keys
    rejected, integers must be JSON integers in range, optional fields may be
    null or absent.
    """
    try:
        obj = _strict_object(raw)
    except (ValueError, UnicodeDecodeError, RecursionError) as exc:
        return "malformed", "not a JSON object (%s)" % type(exc).__name__
    kind = obj.pop("type", None)
    schema = {"partial": PARTIAL_SCHEMA, "error": ERROR_SCHEMA}.get(
        kind if type(kind) is str else None
    )
    if schema is None:
        return "malformed", "unknown type"
    for key in obj:
        if key not in schema:
            return "malformed", "unknown field %s" % key
    for key, want in schema.items():
        if key not in obj:
            if want.startswith("opt_"):
                obj[key] = None
                continue
            return "malformed", "missing field %s" % key
        if not _type_ok(want, obj[key]):
            return "malformed", "bad type for %s" % key
    if kind == "partial":
        why = None
        if obj["oldest_frame_seq"] < 1:
            why = "oldest_frame_seq must be positive"
        elif obj["newest_frame_seq"] < obj["oldest_frame_seq"]:
            why = "newest_frame_seq < oldest_frame_seq"
        elif obj["frames"] < 1 or obj["samples"] < 1 or obj["audio_bytes"] < 1:
            why = "frames, samples and audio_bytes must be positive"
        elif obj["transcript"] == "":
            why = "empty transcript"
        elif obj["flush_lateness_ms"] < 0:
            why = "negative flush_lateness_ms"
        if why is not None:
            return "invalid_partial", (why, obj)
    elif obj["oldest_frame_seq"] < 1 or obj["newest_frame_seq"] < obj["oldest_frame_seq"]:
        # 7.5: an error frame with an impossible range is malformed
        return "malformed", "error frame with an impossible range"
    return kind, obj


class _Reasons:
    def __init__(self):
        self.by_code = {}

    def add(self, code, detail, count=1):
        entry = self.by_code.get(code)
        if entry is None:
            self.by_code[code] = {
                "class": REASON_CLASS[code],
                "code": code,
                "count": count,
                "detail": detail,
            }
        else:
            entry["count"] += count

    def sorted(self):
        return sorted(self.by_code.values(), key=lambda r: (r["class"], r["code"]))

    def has_class(self, cls):
        return any(r["class"] == cls for r in self.by_code.values())


def nearest_rank(sorted_values, num, den):
    """Exact nearest-rank quantile num/den: the ceil(q*n)-th smallest; None if empty."""
    n = len(sorted_values)
    if n == 0:
        return None
    rank = max(1, (num * n + den - 1) // den)
    return sorted_values[rank - 1]


def _ms(us):
    return None if us is None else us / 1000.0


def _quantiles_ms(values_us, names):
    ordered = sorted(values_us)
    table = {"p50": (50, 100), "p95": (95, 100), "p99": (99, 100), "p999": (999, 1000)}
    out = {}
    for name in names:
        if name == "max":
            out[name] = _ms(ordered[-1]) if ordered else None
        else:
            out[name] = _ms(nearest_rank(ordered, *table[name]))
    return out


def _read(path):
    with open(path, "rb") as fh:
        return fh.read()


def _check_manifest(attempt_dir, manifest_name, required, reasons, claims):
    path = os.path.join(attempt_dir, manifest_name)
    if not os.path.isfile(path):
        reasons.add("manifest_missing", "%s is absent" % manifest_name)
        return None
    raw = _read(path)
    try:
        manifest = json.loads(raw)
        files = manifest["files"]
        if type(files) is not dict:
            raise ValueError
    except (ValueError, KeyError, TypeError):
        reasons.add("manifest_mismatch", "%s is not a manifest" % manifest_name)
        return raw
    if manifest.get("format") != "stt-manifest/1":
        reasons.add("format_unknown", "%s format %r" % (manifest_name, manifest.get("format")))
        return raw
    for name in required:
        if name not in files:
            reasons.add("manifest_mismatch", "%s does not list %s" % (manifest_name, name))
    for name in sorted(files):
        entry = files[name]
        target = os.path.join(attempt_dir, name)
        if not os.path.isfile(target):
            reasons.add("manifest_mismatch", "%s lists %s, which is absent" % (manifest_name, name))
            continue
        data = _read(target)
        if (
            type(entry) is not dict
            or entry.get("bytes") != len(data)
            or entry.get("sha256") != sha256_hex(data)
        ):
            reasons.add("manifest_mismatch", "%s: %s differs" % (manifest_name, name))
        if type(entry) is dict and entry.get("records") is not None:
            claims.append((manifest_name, name, entry["records"]))
    return raw


def _parse_frames(raw):
    """-> (session_count, {session: [(attempt, done, status)]}, complete?)."""
    if len(raw) < 16 or raw[:8] != b"STTFRM01":
        return None
    session_count = struct.unpack_from("<I", raw, 8)[0]
    at = 16
    by_session = {}
    complete = True
    for _ in range(session_count):
        if at + 8 > len(raw):
            complete = False
            break
        sid, count = struct.unpack_from("<II", raw, at)
        at += 8
        have = min(count, (len(raw) - at) // 12)
        by_session[sid] = [struct.unpack_from("<IIB", raw, at + 12 * i) for i in range(have)]
        at += 12 * have
        if have != count:
            complete = False
            break
    if at != len(raw):
        complete = False
    return session_count, by_session, complete


def _parse_inbound(raw):
    """-> (header record_count, [(session, recv, opcode, flags, close_code, payload)], complete?)."""
    if len(raw) < 16 or raw[:8] != b"STTINB01":
        return None
    declared = struct.unpack_from("<Q", raw, 8)[0]
    at = 16
    records = []
    complete = True
    while at < len(raw):
        if at + 16 > len(raw):
            complete = False
            break
        sid, recv, opcode, flags, close_code, length = struct.unpack_from("<IIBBHI", raw, at)
        if at + 16 + length > len(raw):
            complete = False
            break
        records.append((sid, recv, opcode, flags, close_code, raw[at + 16 : at + 16 + length]))
        at += 16 + length
    return declared, records, complete


def _parse_ledger(raw):
    if len(raw) < 40 or raw[:8] != b"STTLED01":
        return None
    count, overflow, epoch_mono, epoch_real = struct.unpack_from("<QQQQ", raw, 8)
    records = []
    have = (len(raw) - 40) // 48
    for i in range(have):
        f = struct.unpack_from("<QIIIIIQIIHBB", raw, 40 + 48 * i)
        records.append(
            {
                "arrive_us": f[0],
                "d_admit_us": f[1],
                "d_compute_start_us": f[2],
                "d_compute_end_us": f[3],
                "d_done_us": f[4],
                "requested_delay_us": f[5],
                "fingerprint": f[6],
                "checksum": f[7],
                "audio_bytes": f[8],
                "cpu_passes": f[9],
                "status": f[10],
            }
        )
    return {
        "record_count": count,
        "overflow_count": overflow,
        "epoch_monotonic_ns": epoch_mono,
        "records": records,
        "complete": have == count and 40 + 48 * have == len(raw),
    }


NOT_REACHED = 0xFFFF_FFFF
MAX_RESPONSE_FRAMES = 30_000  # 7.5: a response claiming more frames is malformed
RMS_TOLERANCE = 1e-6
GATE_NAMES = (
    ("newest_p50_ms", "gate_newest_p50"),
    ("newest_p95_ms", "gate_newest_p95"),
    ("oldest_p50_ms", "gate_oldest_p50"),
    ("oldest_p95_ms", "gate_oldest_p95"),
    ("error_rate", "gate_error_rate"),
    ("frame_p95_ms", "gate_frame_p95"),  # 7.7, frame-weighted
)
DEFAULT_FRAME_P95_MS = 1650.0

# 7.7: every key of slo.json the judge knows; anything else is an error.
SLO_KEYS = {
    "": ("version", "_comment", "gates", "harness", "expected", "cadence", "experience", "witness"),
    "gates": (
        "newest_p50_ms",
        "newest_p95_ms",
        "oldest_p50_ms",
        "oldest_p95_ms",
        "error_rate",
        "frame_p95_ms",
    ),
    "harness": ("harness_lag_p99_ms", "blocked_send_us", "wake_after_block_us"),
    "expected": ("flush_interval_ms",),
    "cadence": ("min_median_frames",),
    "experience": ("bad_latency_ms",),
    "witness": ("clock_tolerance_us", "overlap_tolerance_us"),
}


class SloError(ValueError):
    """The SLO file cannot be used. The CLI exits 2."""


def load_slo(raw: bytes) -> dict:
    """Parse slo.json strictly (7.7): unknown or duplicate keys are rejected."""
    try:
        slo = _strict_object(raw)
    except (ValueError, UnicodeDecodeError, RecursionError) as exc:
        raise SloError("slo.json is not a JSON object: %s" % exc) from None
    for key in slo:
        if key not in SLO_KEYS[""]:
            raise SloError("slo.json: unknown key %r" % key)
    for section in ("gates", "harness", "expected", "cadence", "experience", "witness"):
        block = slo.get(section, {})
        if type(block) is not dict:
            raise SloError("slo.json: %s is not an object" % section)
        for key in block:
            if key not in SLO_KEYS[section]:
                raise SloError("slo.json: unknown key %r in %s" % (key, section))
            if type(block[key]) not in (int, float):
                raise SloError("slo.json: %s.%s is not a number" % (section, key))
    if type(slo.get("version")) is not str or type(slo.get("_comment", "")) is not str:
        raise SloError("slo.json: version (and _comment) must be strings")
    for name, _code in GATE_NAMES:
        if name not in slo.get("gates", {}) and name != "frame_p95_ms":
            raise SloError("slo.json: gates.%s is missing" % name)
    return slo


def rms_matches(actual, expected):
    """7.5: absolute-or-relative 1e-6."""
    diff = abs(actual - expected)
    return diff <= RMS_TOLERANCE or diff <= RMS_TOLERANCE * abs(expected)


def _hex_u64(text):
    if type(text) is not str or not text.startswith("0x") or not 1 <= len(text) - 2 <= 16:
        raise ValueError("not 0x-prefixed hex")
    return int(text[2:], 16)


def _uint(value):
    if type(value) is not int or value < 0:
        raise ValueError("not a non-negative integer")
    return value


def _load_run(raw, reasons):
    """run.json -> dict of what the judge needs, or None (a reason was added)."""
    try:
        run = json.loads(raw)
        if type(run) is not dict:
            raise ValueError
    except ValueError:
        reasons.add("format_unknown", "run.json is not a JSON object")
        return None
    if run.get("format") != "stt-artifact/1":
        reasons.add("format_unknown", "run.json format %r" % (run.get("format"),))
        return None
    try:
        plan = run["plan"]
        out = {
            "attempt_id": run["attempt_id"],
            "seed": _hex_u64(run["workload_seed"]),
            "planned": _uint(plan["sessions"]),
            "interval": _uint(plan["frame_interval_us"]),
            "measure_us": _uint(plan["measure_us"]),
            "measure_start": _uint(plan["ramp_us"])
            + _uint(plan["spread_us"])
            + _uint(plan["warmup_us"]),
            "margin_us": _uint(plan["margin_us"]),
            "drain_us": _uint(plan["drain_us"]),
            "stated": tuple(
                _uint(plan[k]) for k in ("measure_start_us", "measure_end_us", "send_end_us")
            ),
            "epoch_ns": _uint(run["epoch"]["monotonic_ns"]),
            "frames_recorded": run["counters"]["frames_recorded"],
            "inbound_records": run["counters"]["inbound_records"],
            "warmup_us": _uint(plan["warmup_us"]),
            # 7.7: false when the recorder was interrupted; absent means complete.
            "completed": run.get("completed", True),
        }
        if type(out["completed"]) is not bool:
            raise ValueError
        if out["interval"] != 20_000 or plan["frame_bytes"] != FRAME_BYTES:
            raise ValueError
    except (KeyError, ValueError, TypeError):
        reasons.add("format_unknown", "run.json lacks fields of stt-artifact/1")
        return None
    out["measure_end"] = out["measure_start"] + out["measure_us"]
    out["send_end"] = out["measure_end"] + out["margin_us"]
    return out


# Contract 6: the keys of runner.json, all required (7.7).
RUNNER_KEYS = {
    "": (
        "format",
        "attempt_id",
        "label",
        "run_secret",
        "workload_seed",
        "expected",
        "loadgen",
        "gateway",
        "inference",
        "node",
        "shape",
    ),
    "expected": ("cpu_passes", "model_delay_ms"),
    "loadgen": ("exit_code", "reason", "image_digest"),
    "gateway": ("image_digest", "restarts_before", "restarts_after", "cpu_limit", "affinity"),
    "inference": ("image_digest", "replicas", "affinity", "ledgers"),
    "node": ("name", "foreign_pods"),
}
RUNNER_EXTRA_KEYS = ("local",)  # top level only; written by local_attempt.py


def _runner_key_defects(runner):
    """7.7: keys of contract 6 that are missing, and keys it does not have."""
    defects = []
    for section, known in RUNNER_KEYS.items():
        obj = runner if section == "" else runner.get(section)
        if type(obj) is not dict:
            continue  # absent: reported as a missing top-level key; not an object: the loader's
        prefix = section + "." if section else ""
        defects += ["missing " + prefix + key for key in known if key not in obj]
        allowed = known + (RUNNER_EXTRA_KEYS if section == "" else ())
        defects += ["unknown " + prefix + key for key in obj if key not in allowed]
    return sorted(defects)


def _load_runner(raw, reasons):
    try:
        runner = json.loads(raw)
        if type(runner) is not dict:
            raise ValueError
    except ValueError:
        reasons.add("format_unknown", "runner.json is not a JSON object")
        return None
    if runner.get("format") != "stt-runner/1":
        reasons.add("format_unknown", "runner.json format %r" % (runner.get("format"),))
        return None
    defects = _runner_key_defects(runner)
    if defects:
        # 7.7: e.g. a misspelled `ledgers` must not silently drop the witness.
        reasons.add(
            "counters_mismatch", "runner.json keys differ from stt-runner/1: " + ", ".join(defects)
        )
    try:
        ledgers = runner.get("inference", {}).get("ledgers", [])
        out = {
            "attempt_id": runner["attempt_id"],
            "seed": _hex_u64(runner["workload_seed"]),
            "secret": _hex_u64(runner["run_secret"]),
            "cpu_passes": _uint(runner["expected"]["cpu_passes"]),
            "model_delay_ms": _uint(runner["expected"]["model_delay_ms"]),
            "exit_code": runner["loadgen"]["exit_code"],
            "reason": runner["loadgen"]["reason"],
            "restarts": (
                runner["gateway"]["restarts_before"],
                runner["gateway"]["restarts_after"],
            ),
            "foreign": list(runner.get("node", {}).get("foreign_pods") or []),
            "ledgers": [n for n in ledgers if type(n) is str and "/" not in n and n not in ("", ".", "..")],
        }
        # 7.7: one ledger file listed twice.
        out["ledger_listed_twice"] = len(set(out["ledgers"])) != len(out["ledgers"])
    except (KeyError, ValueError, TypeError, AttributeError):
        reasons.add("format_unknown", "runner.json lacks fields of stt-runner/1")
        return None
    return out


def _load_sessions(raw, reasons):
    """sessions.jsonl -> list of rows in id order, or None."""
    rows = []
    try:
        for index, line in enumerate(raw.decode("utf-8").splitlines()):
            row = json.loads(line)
            first_tick = row["first_tick_us"]
            end_us = row["end_us"]
            if (
                row["session"] != index
                or row["outcome"] not in OUTCOMES
                or not (
                    first_tick is None or (type(first_tick) is int and 0 <= first_tick < 1 << 32)
                )
                or not (end_us is None or (type(end_us) is int and end_us >= 0))
            ):
                raise ValueError
            for key in ("connect_start_us", "connect_end_us"):  # 7.6 connect_ms
                at = row.get(key)
                if not (at is None or (type(at) is int and 0 <= at < 1 << 64)):
                    raise ValueError
            rows.append(row)
    except (KeyError, ValueError, TypeError):
        reasons.add("format_unknown", "sessions.jsonl line %d is not a session record" % (len(rows) + 1))
        return None
    return rows


def _load_ledgers(attempt_dir, names, reasons, actual_records):
    """-> list of parsed ledgers, or None when there is no usable witness."""
    ledgers = []
    usable = True
    for name in names:
        path = os.path.join(attempt_dir, name)
        if not os.path.isfile(path):
            usable = False  # the manifest check reports the missing file
            continue
        parsed = _parse_ledger(_read(path))
        if parsed is None:
            reasons.add("format_unknown", "%s: bad magic or no header" % name)
            usable = False
            continue
        actual_records[name] = len(parsed["records"])
        if not parsed["complete"]:
            reasons.add(
                "counters_mismatch",
                "%s header says %d records, file holds %d"
                % (name, parsed["record_count"], len(parsed["records"])),
            )
            usable = False
            continue
        ledgers.append(parsed)
    overflow = sum(led["overflow_count"] for led in ledgers)
    if overflow:
        reasons.add("ledger_overflow", "ledger dropped %d records" % overflow, overflow)
    return ledgers if usable and names else None


def judge(attempt_dir, slo_path) -> dict:
    slo_raw = _read(slo_path)
    slo = load_slo(slo_raw)
    reasons = _Reasons()

    verdict = {
        "format": "stt-verdict/1",
        "attempt_id": os.path.basename(os.path.normpath(attempt_dir)),
        "evaluator": {"version": EVALUATOR_VERSION},
        "slo": {"version": slo.get("version"), "sha256": sha256_hex(slo_raw)},
        "inputs": {"run_manifest_sha256": None},
        "verdict": "INVALID",
        "publication_eligible": False,
        "reasons": [],
        "gates": [],
        # 7.5: these five stay null unless every recorder file parsed completely
        # and the metadata describes one attempt.
        "counts": None,
        "latency_ms": None,
        "harness": None,
        "witness": None,
        "per_second": None,
        "experience": None,
    }
    gates_slo = slo["gates"]

    def gate(name, value, code):
        threshold = float(gates_slo.get(name, DEFAULT_FRAME_P95_MS))
        passed = value is not None and value <= threshold
        verdict["gates"].append(
            {
                "name": name,
                "value": value,
                "threshold": threshold,
                "margin": None if value is None else threshold - value,
                "pass": passed,
            }
        )
        if value is not None and not passed:
            reasons.add(code, "%s %s > %s" % (name, _fmt(value, name == "error_rate"), threshold))

    def finish():
        if reasons.has_class("invalid"):
            verdict["verdict"] = "INVALID"
        elif reasons.has_class("fail"):
            verdict["verdict"] = "FAIL"
        else:
            verdict["verdict"] = "PASS"
        # 7.5: a clean FAIL is publishable evidence; only INVALID and notes block it.
        verdict["publication_eligible"] = verdict["verdict"] != "INVALID" and not reasons.has_class(
            "note"
        )
        verdict["reasons"] = reasons.sorted()
        return verdict

    # ---- files ------------------------------------------------------------
    core = {}
    for name in LOADGEN_FILES + ("runner.json",):
        path = os.path.join(attempt_dir, name)
        if os.path.isfile(path):
            core[name] = _read(path)
    runner = _load_runner(core["runner.json"], reasons) if "runner.json" in core else None
    run = _load_run(core["run.json"], reasons) if "run.json" in core else None
    ledger_names = runner["ledgers"] if runner else []
    if run is not None:
        verdict["attempt_id"] = run["attempt_id"]
    elif runner is not None:
        verdict["attempt_id"] = runner["attempt_id"]

    # ---- evidence: manifests ---------------------------------------------
    claims = []  # (manifest, file, records the manifest declares)
    # 7.7: an interrupted recorder says so in run.json and writes no manifest.
    if run is not None and not run["completed"]:
        reasons.add("loadgen_incomplete", 'run.json says "completed": false')
    loadgen_sealed = os.path.isfile(os.path.join(attempt_dir, "LOADGEN_MANIFEST.json"))
    if not loadgen_sealed:
        reasons.add("loadgen_incomplete", "LOADGEN_MANIFEST.json is absent")
    run_manifest_raw = _check_manifest(
        attempt_dir,
        "RUN_MANIFEST.json",
        # 7.5: loadgen.log is verified when listed, but not required.
        LOADGEN_FILES
        + (("LOADGEN_MANIFEST.json",) if loadgen_sealed else ())
        + ("runner.json",)
        + tuple(ledger_names),
        reasons,
        claims,
    )
    if loadgen_sealed:
        _check_manifest(attempt_dir, "LOADGEN_MANIFEST.json", LOADGEN_FILES, reasons, claims)
    if run_manifest_raw is not None:
        verdict["inputs"]["run_manifest_sha256"] = sha256_hex(run_manifest_raw)

    # ---- evidence: runner facts ------------------------------------------
    if runner is not None:
        if runner["exit_code"] != 0 or runner["reason"] != "Completed":
            reasons.add(
                "loadgen_exit", "exit_code %r reason %r" % (runner["exit_code"], runner["reason"])
            )
        if runner["restarts"][0] != runner["restarts"][1]:
            reasons.add("gateway_restarted", "restarts %r -> %r" % runner["restarts"])
        if runner["foreign"]:
            reasons.add(
                "foreign_workload",
                "foreign pods: " + ", ".join(sorted(map(str, runner["foreign"]))),
                len(runner["foreign"]),
            )
        if runner["secret"] == 0:
            # 7.7: with secret 0 the transcript is the unkeyed word of the
            # checksum, which a gateway can compute without calling inference.
            reasons.add("counters_mismatch", "runner.json run_secret is 0")

    # ---- recorder files ---------------------------------------------------
    # `parsed` turns false when a recorder file cannot be parsed completely;
    # `consistent` when the metadata cannot say what was planned.
    parsed = run is not None
    consistent = runner is not None
    actual_records = {}
    if run is not None and runner is not None:
        # 7.5: the two documents must describe the same attempt and workload.
        if run["attempt_id"] != runner["attempt_id"] or run["seed"] != runner["seed"]:
            reasons.add(
                "counters_mismatch", "run.json and runner.json disagree on attempt_id or workload_seed"
            )
            consistent = False
    if run is not None and run["stated"] != (run["measure_start"], run["measure_end"], run["send_end"]):
        reasons.add(
            "counters_mismatch",
            "plan timeline %r does not follow from its durations (%d, %d, %d)"
            % (run["stated"], run["measure_start"], run["measure_end"], run["send_end"]),
        )
        consistent = False
    elif run is not None and (run["measure_us"] % 1_000_000 or run["warmup_us"] % 1_000_000):
        # 7.7: opportunities are whole seconds; a trailing fraction of the
        # window would be measured but never offered.
        reasons.add(
            "counters_mismatch",
            "plan warmup_us %d and measure_us %d must be whole seconds"
            % (run["warmup_us"], run["measure_us"]),
        )
        consistent = False

    rows = _load_sessions(core["sessions.jsonl"], reasons) if "sessions.jsonl" in core else None
    if rows is None:
        parsed = False
    else:
        actual_records["sessions.jsonl"] = len(rows)

    frames_by_session = inbound_records = None
    if "frames.bin" in core:
        got = _parse_frames(core["frames.bin"])
        if got is None:
            reasons.add("format_unknown", "frames.bin: bad magic or no header")
        else:
            frame_session_count, frames_by_session, frames_complete = got
            total_frames = sum(len(v) for v in frames_by_session.values())
            actual_records["frames.bin"] = total_frames
            if not frames_complete:
                # 7.5: contents short of (or past) the header's own count.
                reasons.add(
                    "counters_mismatch",
                    "frames.bin does not hold exactly the %d sessions its header declares"
                    % frame_session_count,
                )
                frames_by_session = None
    if "inbound.bin" in core:
        got = _parse_inbound(core["inbound.bin"])
        if got is None:
            reasons.add("format_unknown", "inbound.bin: bad magic or no header")
        else:
            inbound_declared, inbound_records, inbound_complete = got
            actual_records["inbound.bin"] = len(inbound_records)
            if not inbound_complete:
                reasons.add(
                    "counters_mismatch",
                    "inbound.bin ends inside a record: header declares %d, %d are complete"
                    % (inbound_declared, len(inbound_records)),
                )
                inbound_records = None
            elif inbound_declared != len(inbound_records):
                reasons.add(
                    "counters_mismatch",
                    "inbound.bin header declares %d records, the file holds %d"
                    % (inbound_declared, len(inbound_records)),
                )
    if frames_by_session is None or inbound_records is None:
        parsed = False

    # ---- evidence: counters ----------------------------------------------
    if run is not None:
        if frames_by_session is not None:
            if run["frames_recorded"] != total_frames:
                reasons.add(
                    "counters_mismatch",
                    "frames_recorded %r, frames.bin holds %d" % (run["frames_recorded"], total_frames),
                )
            if frame_session_count != run["planned"]:
                reasons.add(
                    "counters_mismatch",
                    "plan has %d sessions, frames.bin %d" % (run["planned"], frame_session_count),
                )
        if inbound_records is not None and run["inbound_records"] != len(inbound_records):
            reasons.add(
                "counters_mismatch",
                "inbound_records %r, inbound.bin holds %d"
                % (run["inbound_records"], len(inbound_records)),
            )
        if rows is not None and len(rows) != run["planned"]:
            reasons.add(
                "counters_mismatch",
                "plan has %d sessions, sessions.jsonl %d lines" % (run["planned"], len(rows)),
            )
            consistent = False

    # ---- witness files ----------------------------------------------------
    ledgers = None
    if runner is not None:
        if not ledger_names:
            reasons.add("witness_missing", "runner.json lists no inference ledger")
        elif runner["ledger_listed_twice"]:
            # 7.7: its requests would all be counted twice.
            reasons.add("counters_mismatch", "runner.json lists a ledger file more than once")
        else:
            ledgers = _load_ledgers(attempt_dir, ledger_names, reasons, actual_records)
    witness = {
        "present": ledgers is not None,
        "requests": None,
        "abandoned": None,
        "matched_partials": None,
        "unmatched_partials": None,
        "unmatched_requests": None,
        "overlapping_pairs": None,
        "overflow": None,
        "queue_ms": {"p50": None, "p99": None},
        "service_ms": {"p50": None, "p99": None},
    }
    verdict["witness"] = witness
    if ledgers is not None:
        all_records = [rec for led in ledgers for rec in led["records"]]
        witness["requests"] = len(all_records)
        witness["abandoned"] = sum(1 for rec in all_records if rec["status"] == 2)
        witness["overflow"] = sum(led["overflow_count"] for led in ledgers)

    # 7.5: a non-null manifest `records` that disagrees with the file.
    for manifest_name, name, claimed in claims:
        actual = actual_records.get(name)
        if actual is not None and actual != claimed:
            reasons.add(
                "counters_mismatch",
                "%s: %s has %d records, manifest says %r" % (manifest_name, name, actual, claimed),
            )

    if not (parsed and consistent):
        # Nothing is computed from damaged evidence: gates carry no value and
        # raise no gate_* reason.
        for name, code in GATE_NAMES:
            gate(name, None, code)
        return finish()

    seed, secret = run["seed"], runner["secret"]
    want_passes, want_delay = runner["cpu_passes"], runner["model_delay_ms"]
    interval = run["interval"]
    measure_start, measure_end, send_end = run["measure_start"], run["measure_end"], run["send_end"]
    run_epoch_ns = run["epoch_ns"]
    planned = run["planned"]
    whole_seconds = run["measure_us"] // 1_000_000

    def sched_of(first_tick, seq):
        return first_tick + (seq - 1) * interval

    def ticks_before(first_tick, limit):
        return 0 if first_tick >= limit else -(-(limit - first_tick) // interval)

    # ---- sessions ---------------------------------------------------------
    sessions = []
    for sid, row in enumerate(rows):
        outcome = row["outcome"]
        first_tick = row["first_tick_us"]
        frames = frames_by_session.get(sid, [])
        completed = sum(1 for f in frames if f[2] == 1)
        if row.get("frames_attempted") not in (None, len(frames)) or row.get(
            "frames_completed"
        ) not in (None, completed):
            reasons.add("counters_mismatch", "session %d frame counts differ from frames.bin" % sid)
        if outcome == "task_panic":
            reasons.add("task_panic", "session %d" % sid)
        # 7.7 internal consistency of the frame records, each kind once a session.
        attempt_limit = send_end + run["drain_us"]
        impossible = set()
        for k, (attempt, done, _status) in enumerate(frames, start=1):
            if done < attempt:
                impossible.add("a send that returned before it started")
            if k > 1 and attempt < frames[k - 2][0]:
                impossible.add("attempts out of order")
            if attempt > attempt_limit:
                impossible.add("an attempt after send_end + drain")
            if first_tick is not None and attempt < sched_of(first_tick, k):
                impossible.add("a frame attempted before its scheduled time")
        for what in sorted(impossible):
            reasons.add("counters_mismatch", "session %d frames.bin has %s" % (sid, what))
        # 7.5: alive = ended ok, or outlived send_end.
        end_us = row["end_us"]
        alive = outcome == "ok" or (end_us is not None and end_us >= send_end)
        if first_tick is None:
            scheduled, k_lo, k_hi = 0, 1, 0
        else:
            scheduled = ticks_before(first_tick, send_end)
            k_lo = ticks_before(first_tick, measure_start) + 1
            k_hi = min(scheduled, ticks_before(first_tick, measure_end))
        # 7.5: every tick scheduled before send_end counts, measured or not.
        if alive and scheduled > len(frames):
            reasons.add(
                "unattempted_frames",
                "session %d attempted %d of %d scheduled frames" % (sid, len(frames), scheduled),
                scheduled - len(frames),
            )
        sessions.append(
            {
                "first_tick": first_tick,
                "frames": frames,
                "alive": alive,
                "k_lo": k_lo,
                "k_hi": k_hi,
                "cover": bytearray(max(0, k_hi - k_lo + 1)),  # bit 0 partial, bit 1 error
                "next": 1,
                "outcome": outcome,
                "outlived_send_end": end_us is not None and end_us >= send_end,
                "end_us": end_us,
                "last_recv": 0,
                "recv_defects": set(),
                "close_code": None,  # of the last inbound Close record
                # 7.6 experience
                "bad": False,
                "failed": False,  # an admission failure or a session failure
                "first_recv": None,  # recv of the first response
                "measured_recv": [],  # recv of every measured response
            }
        )

    # ---- correctness: messages -------------------------------------------
    newest_lat, oldest_lat, frame_lat = [], [], []
    responses_measured = 0
    measured_partials = []  # (sid, key or None, oldest, newest, recv, newest latency)
    partial_frames = []  # 7.6: frames covered by each measured partial
    bad_latency_us = int(round(float(slo.get("experience", {}).get("bad_latency_ms", 350.0)) * 1000))
    # 7.7: a measured frame answered later than the frame gate makes its session bad.
    bad_frame_us = int(round(float(gates_slo.get("frame_p95_ms", DEFAULT_FRAME_P95_MS)) * 1000))
    range_owner = {}  # (fingerprint, audio_bytes) -> session
    seconds = [
        {"responses": 0, "newest": [], "errors": 0, "lag": []} for _ in range(whole_seconds)
    ]

    def second_of(t_us):
        return (t_us - measure_start) // 1_000_000

    for sid, recv, opcode, flags, close_code, payload in inbound_records:
        if sid < len(sessions):
            # 7.7 internal consistency of receive times, each kind once a session.
            sess = sessions[sid]
            found = set()
            if recv < sess["last_recv"]:
                found.add("a message received before the previous one")
            sess["last_recv"] = max(sess["last_recv"], recv)
            if sess["end_us"] is not None and recv > sess["end_us"]:
                found.add("a message received after the session's end_us")
            for what in sorted(found - sess["recv_defects"]):
                reasons.add("counters_mismatch", "session %d inbound.bin has %s" % (sid, what))
            sess["recv_defects"] |= found
        if opcode == 2:
            reasons.add("unexpected_binary", "session %d at %d us" % (sid, recv))
            continue
        if opcode == 8 and sid < len(sessions):
            sessions[sid]["close_code"] = close_code
        if opcode != 1:
            continue
        if sid >= len(sessions):
            reasons.add("malformed_message", "message for unplanned session %d" % sid)
            continue
        sess = sessions[sid]
        if flags & 1:
            # 7.5: a truncated (flagged) message is malformed whatever its bytes say.
            reasons.add("malformed_message", "session %d: truncated text message" % sid)
            continue
        kind, msg = parse_server_message(payload)
        if kind == "malformed":
            reasons.add("malformed_message", "session %d: %s" % (sid, msg))
            continue
        if kind == "invalid_partial":
            why, msg = msg
            reasons.add("invalid_partial", "session %d: %s" % (sid, why))
            if msg["oldest_frame_seq"] < 1 or msg["newest_frame_seq"] < msg["oldest_frame_seq"]:
                continue  # no range, so nothing it could cover
            kind = "partial"  # 7.1: it parsed strictly, so it is still a response
        oldest, newest = msg["oldest_frame_seq"], msg["newest_frame_seq"]
        where = "session %d range %d..=%d" % (sid, oldest, newest)
        if newest - oldest + 1 > MAX_RESPONSE_FRAMES:
            # 7.5: not a response; it tiles and covers nothing.
            reasons.add("malformed_message", "%s claims more than %d frames" % (where, MAX_RESPONSE_FRAMES))
            continue
        if sess["first_recv"] is None:
            sess["first_recv"] = recv

        # 7.5 tiling: above the next expected seq is a gap, below it an overlap.
        if oldest > sess["next"]:
            reasons.add("continuity_gap", "%s, expected oldest %d" % (where, sess["next"]))
        elif oldest < sess["next"]:
            reasons.add("continuity_overlap", "%s, expected oldest %d" % (where, sess["next"]))
        sess["next"] = max(sess["next"], newest + 1)

        frames = sess["frames"]
        past_last_attempt = newest > len(frames)
        if past_last_attempt or any(
            frames[seq - 1][2] != 1 or frames[seq - 1][1] > recv for seq in range(oldest, newest + 1)
        ):
            reasons.add("unsent_frame", "%s received at %d us" % (where, recv))

        # 7.5: a response reaching past the last attempted frame is not stub-checked.
        key = None
        if not past_last_attempt:
            key = (range_fingerprint(seed, sid, oldest, newest), (newest - oldest + 1) * FRAME_BYTES)
            range_owner.setdefault(key, sid)
            if kind == "partial":
                want = range_stub(seed, sid, oldest, newest, want_passes)
                if not (
                    msg["checksum"] == want["checksum"]
                    and msg["zero_crossings"] == want["zero_crossings"]
                    and msg["samples"] == want["samples"]
                    and msg["audio_bytes"] == want["audio_bytes"]
                    and msg["frames"] == newest - oldest + 1
                    and rms_matches(msg["rms"], want["rms"])
                ):
                    reasons.add(
                        "stub_mismatch",
                        "%s: checksum %d, expected %d" % (where, msg["checksum"], want["checksum"]),
                    )
                # 7.5: judged independently, against the word of the EXPECTED checksum.
                if msg["transcript"] != keyed_transcript(want["checksum"], secret):
                    reasons.add("transcript_mismatch", "%s: transcript is not the keyed word" % where)
                if msg["cpu_passes"] != want_passes or msg["model_delay_ms"] != want_delay:
                    reasons.add(
                        "config_mismatch",
                        "%s: cpu_passes %d model_delay_ms %d"
                        % (where, msg["cpu_passes"], msg["model_delay_ms"]),
                    )

        lo, hi = max(oldest, sess["k_lo"]), min(newest, sess["k_hi"])
        if lo > hi:
            continue
        # 7.5: responses_measured counts measured partials and measured error frames.
        responses_measured += 1
        sess["measured_recv"].append(recv)
        first_tick = sess["first_tick"]
        cover = sess["cover"]
        # 7.5: a response belongs to the second of its newest MEASURED frame.
        slot = second_of(sched_of(first_tick, hi))
        if 0 <= slot < whole_seconds:
            seconds[slot]["responses"] += 1
        if kind == "error":
            for seq in range(lo, hi + 1):
                cover[seq - sess["k_lo"]] |= 2
            continue
        for seq in range(lo, hi + 1):
            if not cover[seq - sess["k_lo"]] & 1:
                # one per-frame latency per answered frame: its first answer
                frame_us = recv - sched_of(first_tick, seq)
                frame_lat.append(frame_us)
                if frame_us > bad_frame_us:
                    sess["bad"] = True
            cover[seq - sess["k_lo"]] |= 1
        # 7.5: latency quantiles use measured partials only.
        newest_us = recv - sched_of(first_tick, newest)
        newest_lat.append(newest_us)
        oldest_lat.append(recv - sched_of(first_tick, oldest))
        # 7.7: when the newest frame's send was attempted (None past the last frame).
        attempted = None if past_last_attempt else frames[newest - 1][0]
        measured_partials.append((sid, key, oldest, newest, recv, newest_us, attempted))
        partial_frames.append(newest - oldest + 1)
        if newest_us > bad_latency_us:
            sess["bad"] = True
        if 0 <= slot < whole_seconds:
            seconds[slot]["newest"].append(newest_us)

    # ---- session classes (7.5, 7.7) ---------------------------------------
    ok_sessions = admission_failures = session_failures = 0
    for sess in sessions:
        # 7.7: a normal server close once sending is over is not a failure.
        finished = sess["outcome"] == "ok" or (
            sess["outcome"] == "closed_by_server"
            and sess["outlived_send_end"]
            and sess["close_code"] == 1000
        )
        first_tick = sess["first_tick"]
        if finished and first_tick is not None and first_tick <= measure_start:
            ok_sessions += 1
            continue
        sess["bad"] = True
        sess["failed"] = True  # 7.3: it owes its unserved seconds
        if first_tick is None or finished:
            # 7.5 never reached first_tick; 7.7 ended fine but never streamed
            # or began after measure_start, shrinking the measured load.
            admission_failures += 1
        else:
            session_failures += 1

    # ---- frame outcomes, error opportunities, send lag -------------------
    blocked_us = slo.get("harness", {}).get("blocked_send_us", 5_000)
    wake_us = slo.get("harness", {}).get("wake_after_block_us", 1_000)
    answered = errored = lost = unoffered = frames_measured = 0
    errored_slots = set()
    lag_harness, lag_gateway, send_block = [], [], []
    late_over_1ms = 0
    for sid, sess in enumerate(sessions):
        frames = sess["frames"]
        first_tick = sess["first_tick"]
        for seq in range(sess["k_lo"], sess["k_hi"] + 1):
            frames_measured += 1
            flag = sess["cover"][seq - sess["k_lo"]]
            if flag & 1:
                answered += 1
            elif flag & 2:
                errored += 1
                sess["bad"] = True
                slot = second_of(sched_of(first_tick, seq))
                if 0 <= slot < whole_seconds:  # 7.3: whole seconds of the window only
                    errored_slots.add((sid, slot))
            elif seq <= len(frames) and frames[seq - 1][2] == 1 and sess["alive"]:
                lost += 1
                sess["bad"] = True
                reasons.add("lost_audio", "session %d frame %d was sent and never answered" % (sid, seq))
            else:
                # includes a sent frame never covered in a session that died (7.5)
                unoffered += 1
        # 7.1 send lag. The chain is followed from the session's first frame so
        # a catch-up burst that began before the window is still recognised.
        chained = False
        for seq in range(1, min(len(frames), sess["k_hi"]) + 1):
            attempt, done, _status = frames[seq - 1]
            if seq == 1:
                chained = False
            else:
                p_attempt, p_done, _ = frames[seq - 2]
                right_after = attempt - p_done < wake_us
                chained = right_after and (p_done - p_attempt > blocked_us or chained)
            if seq < sess["k_lo"]:
                continue
            sched = sched_of(first_tick, seq)
            lag = attempt - sched
            send_block.append(done - attempt)
            if chained:
                lag_gateway.append(lag)  # excluded from the harness quantile, not zeroed
                continue
            lag_harness.append(lag)
            slot = second_of(sched)
            if 0 <= slot < whole_seconds:
                seconds[slot]["lag"].append(lag)
            if lag > 1_000:  # 7.5: harness-attributed frames only
                late_over_1ms += 1
    # 7.3 (slo v2.4): U, the seconds a failed session did not stream whole.
    unserved_slots = set()
    for sid, sess in enumerate(sessions):
        if not sess["failed"]:
            continue
        first_tick, end_us = sess["first_tick"], sess["end_us"]
        mine = [
            k
            for k in range(whole_seconds)
            if first_tick is None
            or end_us is None
            or measure_start + k * 1_000_000 < first_tick  # starts before first_tick
            or measure_start + (k + 1) * 1_000_000 > end_us  # ends after end_us
        ]
        if not mine and whole_seconds > 0:
            mine = [whole_seconds - 1]  # every failure costs at least one error
        unserved_slots.update((sid, k) for k in mine)
    error_slots = errored_slots | unserved_slots  # E u U, each opportunity once
    for _sid, slot in error_slots:
        seconds[slot]["errors"] += 1

    harness_names = ("p50", "p99", "p999", "max")
    harness_block = {
        "send_lag_harness_ms": _quantiles_ms(lag_harness, harness_names),
        "send_lag_gateway_ms": _quantiles_ms(lag_gateway, harness_names),
        "send_block_ms": _quantiles_ms(send_block, harness_names),
        "late_frames_over_1ms": late_over_1ms,
    }
    verdict["harness"] = harness_block
    lag_limit_ms = float(slo.get("harness", {}).get("harness_lag_p99_ms", 10.0))
    lag_p99 = harness_block["send_lag_harness_ms"]["p99"]
    if lag_p99 is not None and lag_p99 > lag_limit_ms:
        reasons.add(
            "harness_lag", "harness-attributed send lag p99 %.3f ms > %.3f ms" % (lag_p99, lag_limit_ms)
        )

    # ---- witness ----------------------------------------------------------
    inflight_max = [None] * whole_seconds
    gateway_added = None  # 7.6: stays None without a ledger
    # 7.5 witness tolerances: two processes read the clock at different points.
    clock_tolerance_ns = int(slo.get("witness", {}).get("clock_tolerance_us", 1_000)) * 1_000
    overlap_tolerance_ns = int(slo.get("witness", {}).get("overlap_tolerance_us", 5_000)) * 1_000
    if ledgers is not None:
        gateway_added = []
        ok_done = {}  # key -> [(arrive_ns, d_done_us)] of ok records that reached done
        by_session = {}
        queue, service = [], []
        intervals = []
        unmatched_requests = 0
        for led in ledgers:
            for rec in led["records"]:
                arrive_ns = led["epoch_monotonic_ns"] + rec["arrive_us"] * 1_000
                reached = rec["d_done_us"] != NOT_REACHED
                done_ns = arrive_ns + (rec["d_done_us"] * 1_000 if reached else 0)
                intervals.append((arrive_ns, done_ns))
                key = (rec["fingerprint"], rec["audio_bytes"])
                owner = range_owner.get(key)
                if rec["status"] == 1:
                    if owner is None:
                        unmatched_requests += 1  # 7.5: reported, not judged
                    if reached:
                        ok_done.setdefault(key, []).append((arrive_ns, rec["d_done_us"]))
                        if rec["d_admit_us"] != NOT_REACHED:
                            # 7.5: queue = d_admit, service = d_done - d_admit
                            queue.append(rec["d_admit_us"])
                            service.append(rec["d_done_us"] - rec["d_admit_us"])
                # 7.5: a record belongs to the session whose response range has its fingerprint.
                if owner is not None:
                    by_session.setdefault(owner, []).append((arrive_ns, done_ns))
        matched_count = 0
        for sid, key, oldest, newest, recv, newest_us, attempted in measured_partials:
            recv_ns = run_epoch_ns + recv * 1_000
            # 7.5: existence, not one-to-one. 7.7: and inference cannot
            # precede the audio: it arrived no earlier than the newest
            # frame's send attempt (minus the clock tolerance).
            matching = [
                (arrive_ns, d_done_us)
                for arrive_ns, d_done_us in (ok_done.get(key, ()) if key is not None else ())
                if arrive_ns + d_done_us * 1_000 <= recv_ns + clock_tolerance_ns
                and arrive_ns >= run_epoch_ns + attempted * 1_000 - clock_tolerance_ns
            ]
            if matching:
                matched_count += 1
                # 7.6: the earliest-arriving matching record (ties: the shorter
                # request); newest latency minus its whole time in the simulator.
                gateway_added.append(newest_us - min(matching)[1])
            else:
                reasons.add(
                    "witness_unmatched",
                    "session %d range %d..=%d has no ok ledger record that arrived after its"
                    " audio was sent and was done before %d us" % (sid, oldest, newest, recv),
                )
        overlapping = 0
        for sid in sorted(by_session):
            # 7.5: a pair counts only when it overlaps by MORE than the tolerance.
            spans = sorted(by_session[sid])
            pairs = 0
            for i, (_first_arrive, first_done) in enumerate(spans):
                for later_arrive, later_done in spans[i + 1 :]:
                    if first_done - later_arrive <= overlap_tolerance_ns:
                        break  # sorted by arrival: no later record reaches further in
                    if min(first_done, later_done) - later_arrive > overlap_tolerance_ns:
                        pairs += 1
            if pairs:
                overlapping += pairs
                reasons.add("witness_overlap", "session %d has overlapping inference requests" % sid, pairs)
        witness["matched_partials"] = matched_count
        witness["unmatched_partials"] = len(measured_partials) - matched_count
        witness["unmatched_requests"] = unmatched_requests
        witness["overlapping_pairs"] = overlapping
        witness["queue_ms"] = _quantiles_ms(queue, ("p50", "p99"))
        witness["service_ms"] = _quantiles_ms(service, ("p50", "p99"))
        # Highest number of requests in flight at any instant of each second,
        # requests carried in from earlier seconds included.
        window_ns = run_epoch_ns + measure_start * 1_000
        for t in range(whole_seconds):
            start = window_ns + t * 1_000_000_000
            end = start + 1_000_000_000
            inside = [(a, d) for a, d in intervals if d > a and a < end and d > start]
            marks = sorted([(max(a, start), 1) for a, _d in inside] + [(d, -1) for _a, d in inside])
            level = peak = 0
            for _at, step in marks:
                level += step
                peak = max(peak, level)
            inflight_max[t] = peak

    # ---- counts and gates -------------------------------------------------
    offered = planned * whole_seconds
    errors = len(error_slots)
    verdict["counts"] = {
        "planned_sessions": planned,
        "ok_sessions": ok_sessions,
        "admission_failures": admission_failures,
        "session_failures": session_failures,
        "frames_measured": frames_measured,
        "frames_answered": answered,
        "frames_errored": errored,
        "frames_lost": lost,
        "frames_unoffered": unoffered,
        "responses_measured": responses_measured,
        "offered_opportunities": offered,
        "errored_opportunities": len(errored_slots),
        "unserved_opportunities": len(unserved_slots),
    }
    names5 = ("p50", "p95", "p99", "p999", "max")
    newest_q = _quantiles_ms(newest_lat, names5)
    oldest_q = _quantiles_ms(oldest_lat, names5)
    verdict["latency_ms"] = {
        "per_response": {"newest": newest_q, "oldest": oldest_q},
        "per_frame": _quantiles_ms(frame_lat, names5),
    }
    if not newest_lat:
        # 7.5: class fail; the latency gates then carry no value and no gate_* reason.
        reasons.add("zero_responses", "no partial covers a measured frame")
    if offered > 0:
        error_rate = errors / offered
    else:
        # 7.5; with no whole second a failed session has no second to owe (L3).
        failed = admission_failures + session_failures
        error_rate = 0.0 if errors + failed == 0 else 1.0
    values = (
        newest_q["p50"],
        newest_q["p95"],
        oldest_q["p50"],
        oldest_q["p95"],
        error_rate,
        # 7.7: p95 over all measured answered frames
        verdict["latency_ms"]["per_frame"]["p95"],
    )
    for (name, code), value in zip(GATE_NAMES, values):
        gate(name, value, code)

    # ---- 7.6 cadence gate and experience ---------------------------------
    partial_frames.sort()
    frames_p50 = nearest_rank(partial_frames, 50, 100)
    min_median = slo.get("cadence", {}).get("min_median_frames", 40)
    if frames_p50 is not None and frames_p50 < min_median:
        reasons.add(
            "flush_cadence",
            "median measured partial covers %d frames, fewer than %s" % (frames_p50, min_median),
        )
    gaps, longest_gaps, first_partial = [], [], []
    for sess in sessions:
        by_recv = sorted(sess["measured_recv"])
        mine = [later - earlier for earlier, later in zip(by_recv, by_recv[1:])]
        gaps.extend(mine)
        if mine:
            longest_gaps.append(max(mine))
        if sess["first_recv"] is not None and sess["first_tick"] is not None:
            first_partial.append(sess["first_recv"] - sess["first_tick"])
    connect = [
        row["connect_end_us"] - row["connect_start_us"]
        for row in rows
        if row.get("connect_start_us") is not None and row.get("connect_end_us") is not None
    ]
    names3 = ("p50", "p99", "max")
    verdict["experience"] = {
        "gateway_added_ms": None if gateway_added is None else _quantiles_ms(gateway_added, names5),
        "inter_partial_ms": _quantiles_ms(gaps, names3),
        "max_gap_ms_per_session": _quantiles_ms(longest_gaps, names3),
        "bad_session_rate": (sum(1 for sess in sessions if sess["bad"]) / planned) if planned else 0.0,
        "first_partial_ms": _quantiles_ms(first_partial, names3),
        "connect_ms": _quantiles_ms(connect, names3),
        "frames_per_partial": {
            "p50": frames_p50,
            "p10": nearest_rank(partial_frames, 10, 100),
            "min": partial_frames[0] if partial_frames else None,
        },
    }

    # ---- per second -------------------------------------------------------
    verdict["per_second"] = [
        {
            "t": t,
            "responses": slot["responses"],
            "newest_p50_ms": _ms(nearest_rank(sorted(slot["newest"]), 50, 100)),
            "errors": slot["errors"],
            "send_lag_harness_p99_ms": _ms(nearest_rank(sorted(slot["lag"]), 99, 100)),
            "inference_inflight_max": inflight_max[t],
        }
        for t, slot in enumerate(seconds)
    ]
    return finish()


def _fmt(value, rate=False):
    text = ("%.9f" if rate else "%.3f") % value
    return text[1:] if text.startswith("-") and float(text) == 0 else text


def dumps_verdict(verdict: dict) -> str:
    """Deterministic text: sorted keys, 3 decimals for ms, 9 for rates, one trailing newline."""

    def enc(value, rate):
        if value is None:
            return "null"
        if value is True:
            return "true"
        if value is False:
            return "false"
        if isinstance(value, int):
            return str(value)
        if isinstance(value, float):
            return _fmt(value, rate)
        if isinstance(value, str):
            return json.dumps(value)
        if isinstance(value, (list, tuple)):
            return "[" + ",".join(enc(v, rate) for v in value) + "]"
        if isinstance(value, dict):
            is_rate = rate or value.get("name") == "error_rate"
            return (
                "{"
                + ",".join(
                    json.dumps(k) + ":" + enc(value[k], is_rate or k.endswith("_rate"))
                    for k in sorted(value)
                )
                + "}"
            )
        raise TypeError(type(value))

    return enc(verdict, False) + "\n"


def summary(verdict: dict) -> dict:
    """The part of a verdict the two judges are compared on."""
    latency = verdict["latency_ms"]
    harness = verdict["harness"]
    witness = verdict["witness"] or {}
    return {
        "verdict": verdict["verdict"],
        "publication_eligible": verdict["publication_eligible"],
        "reason_codes": sorted(r["code"] for r in verdict["reasons"]),
        "reasons": [{k: r[k] for k in ("class", "code", "count")} for r in verdict["reasons"]],
        "gates": {
            g["name"]: {"value": g["value"], "threshold": g["threshold"], "pass": g["pass"]}
            for g in verdict["gates"]
        },
        "nothing_computed": verdict["counts"] is None,
        "counts": None if verdict["counts"] is None else dict(verdict["counts"]),
        "per_second_errors": (
            None if verdict["per_second"] is None else [row["errors"] for row in verdict["per_second"]]
        ),
        "per_frame_ms": None if latency is None else dict(latency["per_frame"]),
        "experience": verdict["experience"],
        "send_lag_harness_p99_ms": None if harness is None else harness["send_lag_harness_ms"]["p99"],
        "witness": {
            key: witness.get(key)
            for key in ("unmatched_requests", "matched_partials", "overlapping_pairs")
        },
    }


def main(argv=None):
    import argparse

    here = os.path.dirname(os.path.abspath(__file__))
    parser = argparse.ArgumentParser(description="Python reference judge for an attempt directory")
    parser.add_argument("attempt_dir")
    parser.add_argument("--slo", default=os.path.join(here, "..", "slo.json"))
    parser.add_argument("--out")
    args = parser.parse_args(argv)
    try:
        text = dumps_verdict(judge(args.attempt_dir, args.slo))
    except SloError as exc:
        print("error: %s" % exc, file=sys.stderr)
        return 2
    if args.out:
        with open(args.out, "w") as fh:
            fh.write(text)
    else:
        print(text, end="")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
