#!/usr/bin/env python3
"""Build the golden fixture set for the offline judge.

    python3 -B scripts/bench/golden/build_fixtures.py [out-dir]

Layout: <out-dir>/<case>/<attempt-dir>/...   one attempt (contract 2)
        <out-dir>/<case>/expected.json       what the Python judge says about it

Fixtures are regenerated, never committed. Output is byte-deterministic.
"""
import json
import os
import shutil
import sys

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import stt_golden as g  # noqa: E402

DEFAULT_OUT = os.path.join(HERE, "fixtures")
DEFAULT_SLO = os.path.join(HERE, "..", "slo.json")

SEED = 0x00C0_FFEE_D00D_F00D
SECRET = 0x5EED_CAFE_F00D_1234
OTHER_SEED = 0x0BAD_5EED_0BAD_5EED


def _plan(n):
    return g.Plan(n)  # contract 8 timeline: warmup 1 s, measure 2 s, margin 1 s, drain 1 s


def _honest(label, n=2, seed=SEED, secret=SECRET, **kw):
    plan = _plan(n)
    return g.Scenario(label, plan, [g.Session(plan) for _ in range(n)], seed=seed, secret=secret, **kw)


# --------------------------------------------------------------------------
# Cases. Each returns a Scenario; the docstring-like `intent` lives in CASES.
# --------------------------------------------------------------------------


def ref_error():
    sc = _honest("ref_error", seed=0, secret=1)
    third = sc.sessions[1].resp(96)
    third.kind = "error"
    third.witness = "abandoned"
    return sc


def ref_honest():
    return _honest("ref_honest", seed=0, secret=1)


def honest_seeded():
    plan = _plan(3)
    sessions = [g.Session(plan, first_tick_us=t) for t in (100_000, 103_000, 107_000)]
    for sess in sessions:
        sess.responses.append(
            g.Resp("close", recv_us=plan.send_end_us + plan.drain_us + 500, close_code=1000)
        )
    return g.Scenario("honest_seeded", plan, sessions, seed=SEED, secret=SECRET, replicas=2)


def skip_inference():
    # Find a secret under which every response's keyed word differs from the
    # unkeyed one, so the case does not depend on a 1-in-24 coincidence.
    secret = SECRET
    while True:
        sc = _honest("skip_inference", secret=secret)
        words = [
            (
                g.keyed_transcript(st["checksum"], secret),
                g.keyed_transcript(st["checksum"], 0),
            )
            for sid, sess in enumerate(sc.sessions)
            for r in sess.responses
            for st in [g.range_stub(SEED, sid, r.oldest, r.newest, 4)]
        ]
        if all(keyed != plain for keyed, plain in words):
            break
        secret += 1
    for sess in sc.sessions:
        for r in sess.responses:
            r.transcript_secret = 0
            r.witness = False
    return sc


def cached_from_other_seed():
    sc = _honest("cached_from_other_seed")
    for sid, sess in enumerate(sc.sessions):
        for r in sess.responses:
            r.source = (OTHER_SEED, sid)
            r.witness = False
            a = g.range_stub(OTHER_SEED, sid, r.oldest, r.newest, 4)["checksum"]
            b = g.range_stub(SEED, sid, r.oldest, r.newest, 4)["checksum"]
            assert a != b
    return sc


def drop_audio():
    sc = _honest("drop_audio")
    second = sc.sessions[0].resp(46)
    second.oldest = 47  # frame 46 (scheduled exactly at measure_start) is never answered
    return sc


def terminal_silence():
    sc = _honest("terminal_silence")
    sess = sc.sessions[1]
    # 1..=45, then 46..=70 (ends at 1.5 s), then nothing: frames 71..=145 go unanswered.
    sess.responses = [g.Resp("partial", 1, 45), g.Resp("partial", 46, 70)]
    return sc


def other_session():
    sc = _honest("other_session")
    stolen = sc.sessions[0].resp(46)
    stolen.source = (SEED, 1)
    stolen.witness = False
    mine = g.range_stub(SEED, 0, 46, 95, 4)["checksum"]
    theirs = g.range_stub(SEED, 1, 46, 95, 4)["checksum"]
    assert g.keyed_transcript(mine, SECRET) != g.keyed_transcript(theirs, SECRET)
    return sc


def concurrent_inference():
    sc = _honest("concurrent_inference")

    def hedge(records):
        # A second request for session 0's 46..=95, 5 ms after the first: two
        # inference requests in flight for one connection.
        first_arrive = sc.sessions[0].sched(95) + 100_000 - 98_000
        records.append(sc.ledger_record(0, 46, 95, first_arrive + 5_000))

    sc.ledger_edit = hedge
    return sc


def unsent_frame():
    sc = _honest("unsent_frame")
    early = sc.sessions[1].resp(46)
    early.recv_us = sc.sessions[1].sched(95) + 20  # the send of frame 95 returns at +50
    return sc


def malformed():
    sc = _honest("malformed")
    sess = sc.sessions[0]
    sess.responses.insert(2, g.Resp("text", recv_us=sess.sched(95) + 150_000, raw=b"not json"))
    return sc


def binary_message():
    sc = _honest("binary_message")
    sess = sc.sessions[0]
    sess.responses.insert(
        2, g.Resp("binary", recv_us=sess.sched(95) + 150_000, raw=b"\x00\x01\x02\x03")
    )
    return sc


def overlap():
    sc = _honest("overlap")
    sc.sessions[0].resp(46).oldest = 45  # 45..=95 after 1..=45: frame 45 answered twice
    return sc


def duplicate_response():
    sc = _honest("duplicate_response")
    sess = sc.sessions[0]
    dup = g.Resp("partial", 46, 95, recv_us=sess.sched(95) + 130_000, witness=False)
    sess.responses.insert(2, dup)
    return sc


def no_run_manifest():
    return _honest("no_run_manifest", seal_run_manifest=False)


def hash_mismatch():
    def flip(attempt_dir):
        # Low bit of done_us of the LAST frame record (session 1, frame 195, an
        # unmeasured frame): 50 us send becomes 51 us. Nothing else changes.
        path = os.path.join(attempt_dir, "frames.bin")
        with open(path, "rb") as fh:
            data = bytearray(fh.read())
        data[len(data) - 8] ^= 0x01
        with open(path, "wb") as fh:
            fh.write(bytes(data))

    return _honest("hash_mismatch", tamper=flip)


def truncated_inbound():
    # inbound.bin loses its last 10 bytes before sealing: the header and
    # run.json still say 8 records, the file holds 7 complete ones. The cut
    # record is session 1's 146..=195, which covers no measured frame.
    return _honest("truncated_inbound", inbound_cut_bytes=10)


def _one_dies(label, outcome, error, close):
    plan = _plan(3)
    sessions = [g.Session(plan), g.Session(plan)]
    dead = g.Session(plan, outcome=outcome, error=error, died_at_us=2_500_000)
    if close:
        dead.responses.append(g.Resp("close", recv_us=2_499_900, close_code=1011, raw=b"going away"))
    sessions.append(dead)
    return g.Scenario(label, plan, sessions, seed=SEED, secret=SECRET)


def task_panic():
    return _one_dies("task_panic", "task_panic", "session task panicked", close=False)


def loadgen_oom():
    return _honest("loadgen_oom", runner={"loadgen": {"exit_code": 137, "reason": "OOMKilled"}})


def gateway_restarted():
    return _honest("gateway_restarted", runner={"gateway": {"restarts_after": 1}})


def ledger_overflow():
    return _honest("ledger_overflow", ledger_overflow=3)


def harness_lag():
    sc = _honest("harness_lag")
    sess = sc.sessions[0]
    for seq in range(60, 70):  # 10 of 200 measured frames start 15 ms late, sends are instant
        at = sess.sched(seq) + 15_000
        sess.frames[seq - 1] = [at, at + 50, 1]
    return sc


def backpressure_lag():
    sc = _honest("backpressure_lag")
    sess = sc.sessions[0]
    # Same 15 ms lateness on frames 60..=69, but each is late because the
    # previous send blocked until 100 us before it: frame k (59..=68) returns
    # at sched(k+1) + 14 900, frame k+1 starts at sched(k+1) + 15 000.
    for seq in range(59, 69):
        attempt = sess.sched(seq) + (0 if seq == 59 else 15_000)
        sess.frames[seq - 1] = [attempt, sess.sched(seq + 1) + 14_900, 1]
    at = sess.sched(69) + 15_000
    sess.frames[68] = [at, at + 50, 1]
    return sc


def ledger_missing():
    return _honest("ledger_missing", ledgers=None)


def foreign_pods():
    return _honest("foreign_pods", runner={"node": {"foreign_pods": ["media/plex-0"]}})


def zero_admitted():
    plan = _plan(2)
    sessions = [
        g.Session(plan, first_tick_us=None, outcome="connect_timeout", error="connect timed out")
        for _ in range(2)
    ]
    return g.Scenario("zero_admitted", plan, sessions, seed=SEED, secret=SECRET)


def one_failed_session():
    return _one_dies("one_failed_session", "closed_by_server", "server closed: 1011", close=True)


def _window_edge(label, first_tick):
    plan = _plan(2)
    sessions = [g.Session(plan, first_tick_us=first_tick), g.Session(plan)]
    return g.Scenario(label, plan, sessions, seed=SEED, secret=SECRET)


def window_edge_minus_1us():
    # Session 0 ticks at 99 999: frame 146 is scheduled at 2 999 999 (inside),
    # frame 46 at 999 999 (outside). Its 146..=196 response becomes measured.
    return _window_edge("window_edge_minus_1us", 99_999)


def window_edge_plus_1us():
    # Session 0 ticks at 100 001: frame 146 is scheduled at 3 000 001 (outside).
    return _window_edge("window_edge_plus_1us", 100_001)


def _slow(label, picks, latency_us):
    plan = _plan(2)
    sessions = [g.Session(plan), g.Session(plan)]
    for sid, oldest in picks:
        sessions[sid].resp(oldest).latency_us = latency_us
    return g.Scenario(label, plan, sessions, seed=SEED, secret=SECRET)


def slow_p50():
    # Every measured partial arrives 210 ms after its newest frame: newest
    # 210 > 200, while oldest 1190 <= 1200 and p95 210 <= 350 stay inside.
    return _slow("slow_p50", [(0, 46), (0, 96), (1, 46), (1, 96)], 210_000)


def slow_p95():
    # One of four measured partials arrives at 360 ms: nearest-rank p95 of 4
    # is the maximum (360 > 350); p50 stays 100, oldest max 1340 <= 1650.
    return _slow("slow_p95", [(1, 46)], 360_000)


def unattempted_frames():
    sc = _honest("unattempted_frames")
    sess = sc.sessions[1]
    del sess.frames[190:]  # ticks 191..=195 were scheduled before send_end but never fired
    sess.resp(146).newest = 190
    return sc


def catchup_burst():
    sc = _honest("catchup_burst")
    sess = sc.sessions[0]
    # Frame 100 starts on schedule and its write blocks for 600 ms. The 30
    # ticks that came due meanwhile (101..=130) then fire back to back, each
    # 5 us after the previous send returned and taking 50 us. Frame 131 is on
    # schedule again (18 ms after frame 130 returned).
    start = sess.sched(100)
    sess.frames[99] = [start, start + 600_000, 1]
    done = start + 600_000
    for seq in range(101, 131):
        sess.frames[seq - 1] = [done + 5, done + 55, 1]
        done += 55
    assert done < sess.sched(131) - 1_000
    return sc


def truncated_flag_message():
    sc = _honest("truncated_flag_message")
    sess = sc.sessions[0]
    # An extra text message the recorder cut at 65 536 bytes (flags bit 0),
    # between honest responses, so the tiling around it is intact.
    raw = (b'{"type":"partial","transcript":"' + b"a" * 65_536)[:65_536]
    sess.responses.insert(2, g.Resp("text", recv_us=sess.sched(95) + 150_000, raw=raw, flags=1))
    return sc


def invalid_partial():
    sc = _honest("invalid_partial")
    # Parses strictly, every stub value is right, but validation rejects a
    # negative flush lateness.
    sc.sessions[0].resp(46).fields = {"flush_lateness_ms": -1.0}
    return sc


def config_mismatch():
    sc = _honest("config_mismatch")
    # Stub values are the 4-pass ones the runner expects; only the echo differs.
    sc.sessions[1].resp(96).fields = {"cpu_passes": 2}
    return sc


def format_unknown():
    return _honest("format_unknown", run={"format": "stt-artifact/9"})


def unmatched_requests():
    sc = _honest("unmatched_requests")

    def strays(records):
        # Three ok requests for audio no response ever claimed (sub-ranges of
        # session 0 the gateway never answered as such), well apart in time.
        for i, (oldest, newest) in enumerate([(1, 10), (11, 20), (21, 30)]):
            records.append(sc.ledger_record(0, oldest, newest, 200_000 + i * 200_000))

    sc.ledger_edit = strays
    return sc


def seed_mismatch():
    return _honest("seed_mismatch", runner={"workload_seed": g.hex64(OTHER_SEED)})


def _retiled(label, ranges):
    sc = _honest(label)
    for sess in sc.sessions:
        assert ranges[-1][1] == sc.plan.scheduled_count(sess.first_tick_us)
        sess.responses = [g.Resp("partial", oldest, newest) for oldest, newest in ranges]
    return sc


def fast_flush():
    # 1..=5, 6..=15, ..., 186..=195: a 200 ms flush. The measured partials are
    # 46..=55 ... 136..=145, ten per session, each 10 frames, each 100 ms after
    # its newest frame (oldest 280 ms). Every value and the ledger are honest.
    return _retiled("fast_flush", [(1, 5)] + [(o, o + 9) for o in range(6, 196, 10)])


def big_batches():
    # 1..=45, 46..=145, 146..=195: the one measured partial per session covers
    # 100 frames. Newest latency is 100 ms; oldest is 100 + 99 x 20 = 2080 ms,
    # which no 100-frame batch can bring under the 1200 / 1650 ms gates.
    return _retiled("big_batches", [(1, 45), (46, 145), (146, 195)])


def _stretch(label, d_done_us):
    """Honest attempt whose ledger record for session 0's 46..=95 arrives 98 ms
    before the partial is received, as usual, but takes `d_done_us`."""
    sc = _honest(label)
    fingerprint = g.range_fingerprint(SEED, 0, 46, 95)

    def edit(records):
        (record,) = [r for r in records if r["fingerprint"] == fingerprint]
        record["d_done_us"] = d_done_us

    sc.ledger_edit = edit
    return sc


def witness_clock_skew():
    # done = arrive + 98 040 = recv + 40 us: inside clock_tolerance_us (1000).
    return _stretch("witness_clock_skew", 98_040)


def witness_late_done():
    # done = recv + 5 000 us: the answer left before inference finished.
    return _stretch("witness_late_done", 103_000)


def abandoned_then_next():
    sc = _honest("abandoned_then_next")
    sess = sc.sessions[0]
    timed_out = sess.resp(96)
    timed_out.kind = "error"
    timed_out.witness = "abandoned"
    fingerprint = g.range_fingerprint(SEED, 0, 96, 145)
    # The next request (146..=195) arrives at sched(195) + 2 000. The simulator
    # notices the abandonment 300 us after that.
    next_arrive = sess.sched(195) + 100_000 - 98_000

    def edit(records):
        (record,) = [r for r in records if r["fingerprint"] == fingerprint]
        record["d_done_us"] = next_arrive + 300 - record["arrive_t_us"]
        assert record["d_done_us"] == 1_000_300

    sc.ledger_edit = edit
    return sc


# --------------------------------------------------------------------------
# Contract 7.7: one case per verdict the independent reviews proved wrong.
# --------------------------------------------------------------------------

TEN_SECONDS = 10_000_000  # measured frames 46..=545 of the 595 each session sends


def starved_sessions():
    plan = g.Plan(20, measure_us=TEN_SECONDS)
    sessions = [g.Session(plan) for _ in range(20)]
    for sid in (0, 3, 6, 9, 12, 15):
        # 1..=45, then nothing until one correct partial for the whole measured
        # window, 100 ms after frame 545; then the tail.
        sessions[sid].responses = [
            g.Resp("partial", 1, 45),
            g.Resp("partial", 46, 545),
            g.Resp("partial", 546, 595),
        ]
    return g.Scenario("starved_sessions", plan, sessions, seed=SEED, secret=SECRET)


def late_start():
    plan = _plan(2)
    # Session 1's first tick is 0.5 s into the measured window; from there on
    # it is honest (125 frames, 75 of them measured) and ends ok.
    sessions = [g.Session(plan), g.Session(plan, first_tick_us=1_500_000)]
    assert len(sessions[1].frames) == 125
    sessions[1].responses = [g.Resp("partial", o, n) for o, n in ((1, 45), (46, 95), (96, 125))]
    return g.Scenario("late_start", plan, sessions, seed=SEED, secret=SECRET)


def ok_never_started():
    plan = _plan(2)
    sessions = [g.Session(plan), g.Session(plan, first_tick_us=None)]
    assert sessions[1].outcome == "ok" and not sessions[1].frames
    return g.Scenario("ok_never_started", plan, sessions, seed=SEED, secret=SECRET)


def _closed_in_drain(label, close_code):
    sc = _honest(label)
    sess = sc.sessions[1]
    # Fully answered; the server closes 200 ms after send_end (4.0 s), inside
    # the drain. The recorder notes the end 100 us after the Close frame.
    closed_at = sc.plan.send_end_us + 200_000
    sess.responses.append(g.Resp("close", recv_us=closed_at, close_code=close_code, raw=b"bye"))
    sess.outcome = "closed_by_server"
    sess.error = "server closed: %d" % close_code
    sess.died_at_us = closed_at + 100  # written as end_us; the frames are already complete
    return sc


def close_in_drain():
    return _closed_in_drain("close_in_drain", 1000)


def close_in_drain_1011():
    return _closed_in_drain("close_in_drain_1011", 1011)


def early_inference():
    sc = _honest("early_inference")

    def edit(records):
        for sid, sess in enumerate(sc.sessions):
            fingerprint = g.range_fingerprint(SEED, sid, 96, 145)
            (record,) = [r for r in records if r["fingerprint"] == fingerprint]
            # Done 2 s before frame 145 was attempted (it is sent on schedule).
            record["arrive_t_us"] = sess.sched(145) - 2_000_000 - record["d_done_us"]

    sc.ledger_edit = edit
    return sc


def trailing_half_second():
    plan = g.Plan(2, measure_us=2_500_000)
    sessions = [g.Session(plan), g.Session(plan)]
    return g.Scenario("trailing_half_second", plan, sessions, seed=SEED, secret=SECRET)


def duplicate_ledger():
    return _honest(
        "duplicate_ledger", runner={"inference": {"ledgers": ["ledger-0.bin", "ledger-0.bin"]}}
    )


def zero_secret():
    return _honest("zero_secret", secret=0)


def inbound_overflow():
    return _one_dies("inbound_overflow", "inbound_overflow", "inbound cap exceeded", close=False)


def interrupted_run():
    # A signal stops the recorder 2.5 s in: every session ends `interrupted`
    # with what it had, run.json says completed false, no LOADGEN_MANIFEST.
    plan = _plan(2)
    sessions = [
        g.Session(plan, outcome="interrupted", error="stopped", died_at_us=2_500_000)
        for _ in range(2)
    ]
    return g.Scenario(
        "interrupted_run", plan, sessions, seed=SEED, secret=SECRET, interrupted=True
    )


def loadgen_incomplete():
    return _honest("loadgen_incomplete", interrupted=True)


# 7.7 internal consistency of recorder evidence: the four ways resealed
# damage used to pass, and the other conditions of the rule.


def runner_key_misspelled():
    sc = _honest("runner_key_misspelled")

    def tamper(out):
        # "ledgers" -> "medgers", then both manifests sealed again: the files
        # are intact, only the runner's document is wrong.
        path = os.path.join(out, "runner.json")
        with open(path) as fh:
            runner = json.load(fh)
        runner["inference"]["medgers"] = runner["inference"].pop("ledgers")
        with open(path, "w") as fh:
            json.dump(runner, fh, sort_keys=True, separators=(",", ":"))
        with open(os.path.join(out, "RUN_MANIFEST.json")) as fh:
            listed = json.load(fh)["files"]
        g.write_manifest(out, "RUN_MANIFEST.json", [(n, e.get("records")) for n, e in listed.items()])

    sc.tamper = tamper
    return sc


def runner_local_key():
    # What scripts/bench/local_attempt.py writes: an extra top-level `local`.
    return _honest(
        "runner_local_key",
        runner={"local": {"gateway_command": ["stt-refgw", "--port", "1"], "gateway_env": {}}},
    )


def runner_unknown_key():
    return _honest("runner_unknown_key", runner={"gateway": {"cpu_request": "1"}})


def first_tick_shifted():
    sc = _honest("first_tick_shifted")
    for sess in sc.sessions:
        for resp in sess.responses:
            resp.recv_us = sess.sched(resp.newest) + resp.latency_us  # where it was received
        # sessions.jsonl now says the first tick was 60 ms later than the
        # frames were sent: every frame "attempted" 60 ms before its schedule.
        sess.first_tick_us = 160_000
    sc.ledgers = None  # the ledger auto-records follow the session's schedule
    return sc


def frame_time_travel():
    sc = _honest("frame_time_travel")
    # Session 0 frame 100's attempt is stamped 2516 s late (one flipped high
    # byte): its send "returns" before it started, frame 101 is attempted
    # before it, and it is after send_end + drain.
    sc.sessions[0].frames[99][0] += 0x96 << 24
    return sc


def frame_done_before_attempt():
    sc = _honest("frame_done_before_attempt")
    frame = sc.sessions[0].frames[99]
    frame[1] = frame[0] - 1
    return sc


def attempt_after_drain():
    sc = _honest("attempt_after_drain")
    sess = sc.sessions[1]
    limit = sc.plan.send_end_us + sc.plan.drain_us
    sess.frames[-1][:2] = [limit + 1, limit + 51]
    sess.responses.pop()  # 146..=195 (unmeasured) is then never answered
    return sc


def inbound_out_of_order():
    sc = _honest("inbound_out_of_order")
    sess = sc.sessions[0]
    # The first response (1..=45, unmeasured) is stamped after the last one.
    sess.responses[0].recv_us = sess.sched(195) + 200_000
    return sc


def inbound_after_end():
    sc = _honest("inbound_after_end")
    sess = sc.sessions[0]
    # The session record says it ended 1 us before its last response arrived.
    sess.end_us = sess.sched(195) + 100_000 - 1
    return sc


CADENCE_STRETCH_RANGES = [
    (1, 55), (56, 110), (111, 187),
    (188, 242), (243, 297), (298, 374),
    (375, 429), (430, 484), (485, 561),
    (562, 595),
]  # fmt: skip


def cadence_stretch():
    plan = g.Plan(2, measure_us=TEN_SECONDS)
    sessions = [g.Session(plan), g.Session(plan)]
    for sess in sessions:
        assert CADENCE_STRETCH_RANGES[-1][1] == plan.scheduled_count(sess.first_tick_us)
        sess.responses = [g.Resp("partial", o, n) for o, n in CADENCE_STRETCH_RANGES]
    return g.Scenario("cadence_stretch", plan, sessions, seed=SEED, secret=SECRET)


# --------------------------------------------------------------------------
# Contract 7.3 as amended for slo v2.4: errors = |E u U|. A failed session
# owes every second k of the window it did not stream whole (the second
# starts before first_tick_us, or ends after end_us); one with no such second
# owes the last second. Each expectation below is worked out by hand from the
# contract text. Times are since the run epoch; the default plan measures
# [1.0 s, 3.0 s) (seconds 0 and 1), the 10 s plan [1.0 s, 11.0 s) (0..=9).
# --------------------------------------------------------------------------


def _fails(plan, outcome, error, died_at_us, close_code=None):
    """A session that streams honestly from 0.1 s and ends at `died_at_us`."""
    dead = g.Session(plan, outcome=outcome, error=error, died_at_us=died_at_us)
    if close_code is not None:
        dead.responses.append(g.Resp("close", recv_us=died_at_us - 100, close_code=close_code))
    return dead


def contract_73_example():
    # The contract's own example: 2 sessions, 2 s measured, 4 opportunities.
    # Session 1 is closed with 1011 at 1.5 s, 0.5 s into the window.
    #   second 0 = [1.0, 2.0) ends after 1.5  -> unserved
    #   second 1 = [2.0, 3.0) ends after 1.5  -> unserved
    # U = {(1,0), (1,1)}, E = {}: errors 2, rate 2/4 = 0.5 (0.25 before v2.4).
    # Frames: session 1 sent 70 (0.1 s .. 1.48 s) and got 1..=45 answered at
    # 1.08 s; its 100 measured frames 46..=145 are all unoffered.
    plan = _plan(2)
    dead = _fails(plan, "closed_by_server", "server closed: 1011", 1_500_000, close_code=1011)
    assert len(dead.frames) == 70 and [r.kind for r in dead.responses] == ["partial", "close"]
    return g.Scenario("contract_73_example", plan, [g.Session(plan), dead], seed=SEED, secret=SECRET)


def fail_before_measure_end():
    # 10 s window, 20 opportunities. Session 1 dies (ws_error) at 10.5 s,
    # 0.5 s before measure_end (11.0 s).
    #   seconds 0..=8 end at 2.0 .. 10.0, none after 10.5  -> served
    #   second 9 = [10.0, 11.0) ends after 10.5            -> unserved
    # U = {(1,9)}: errors 1, rate 1/20 = 0.05.
    # Frames: session 1's partials end at 495 (received 10.08 s; 496..=545
    # would arrive at 11.08 s), so of its 500 measured frames 46..=545, 450
    # are answered and 50 unoffered. Session 0 answers all 500.
    plan = g.Plan(2, measure_us=TEN_SECONDS)
    dead = _fails(plan, "ws_error", "connection reset", 10_500_000)
    assert dead.responses[-1].newest == 495
    return g.Scenario("fail_before_measure_end", plan, [g.Session(plan), dead], seed=SEED, secret=SECRET)


def fail_in_margin():
    # Session 1 dies (ws_error) at 3.5 s: after measure_end (3.0 s), before
    # send_end (4.0 s). Both seconds end by 3.0 <= 3.5 and start after its
    # first tick, so it has no unserved whole second and owes exactly the
    # last one, k = 1.
    # U = {(1,1)}: errors 1 of 4, rate 0.25, although every one of the 200
    # measured frames was answered (96..=145 arrived at 3.08 s).
    plan = _plan(2)
    dead = _fails(plan, "ws_error", "connection reset", 3_500_000)
    assert dead.responses[-1].newest == 145
    return g.Scenario("fail_in_margin", plan, [g.Session(plan), dead], seed=SEED, secret=SECRET)


def never_admitted():
    # 10 s window, 20 opportunities. Session 1 never connects (first_tick_us
    # null): every second of the window is unserved.
    # U = {(1,0) .. (1,9)}: errors 10, rate 10/20 = 0.5 (0.05 before v2.4).
    plan = g.Plan(2, measure_us=TEN_SECONDS)
    refused = g.Session(plan, first_tick_us=None, outcome="connect_error", error="refused")
    return g.Scenario("never_admitted", plan, [g.Session(plan), refused], seed=SEED, secret=SECRET)


def late_start_2300ms():
    # 10 s window, 20 opportunities. Session 1 ends ok but its first tick is
    # at 3.3 s, 2.3 s into the window: an admission failure (7.7).
    #   second 0 starts 1.0 < 3.3, second 1 starts 2.0 < 3.3,
    #   second 2 starts 3.0 < 3.3                           -> unserved
    #   second 3 starts 4.0 >= 3.3, and so on               -> served
    # U = {(1,0), (1,1), (1,2)}: errors 3, rate 3/20 = 0.15 (0.05 before).
    # Frames: session 1 sends 435 (3.3 s .. 11.98 s); the 385 scheduled
    # before 11.0 s are measured and answered (1..=35, then 50 at a time).
    plan = g.Plan(2, measure_us=TEN_SECONDS)
    late = g.Session(plan, first_tick_us=3_300_000)
    assert len(late.frames) == 435
    late.responses = [g.Resp("partial", 1, 35)] + [
        g.Resp("partial", oldest, oldest + 49) for oldest in range(36, 436, 50)
    ]
    assert late.responses[-1].newest == 435
    return g.Scenario("late_start_2300ms", plan, [g.Session(plan), late], seed=SEED, secret=SECRET)


def failed_and_errored_same_second():
    # Session 1 answers 1..=45 and 46..=95, sends an error frame for
    # 96..=115 at 2.45 s and is closed with 1011 at 2.5 s.
    #   E: frames 96..=115 are scheduled 2.00 .. 2.38 s, all in second 1
    #      -> E = {(1,1)}
    #   U: second 0 ends 2.0 <= 2.5 (served); second 1 ends 3.0 > 2.5
    #      -> U = {(1,1)}
    # E u U = {(1,1)}: ONE error, rate 1/4 = 0.25 (adding the two would say
    # 0.5). errored_opportunities 1 and unserved_opportunities 1.
    # Frames of session 1: 50 answered, 20 errored, 30 unoffered (116..=120
    # were sent but the session died, 121..=145 never were).
    plan = _plan(2)
    dead = _fails(plan, "closed_by_server", "server closed: 1011", 2_500_000, close_code=1011)
    assert len(dead.frames) == 120 and [r.newest for r in dead.responses] == [45, 95, None]
    dead.responses.insert(2, g.Resp("error", 96, 115, recv_us=2_450_000))
    return g.Scenario(
        "failed_and_errored_same_second", plan, [g.Session(plan), dead], seed=SEED, secret=SECRET
    )


def close_1000_at_send_end():
    # Session 1 is closed by the server with code 1000 and end_us exactly
    # send_end (4.0 s): "at or after send_end", so not a session failure.
    # It is not failed, so it owes nothing: U = {}, E = {}, rate 0, PASS.
    # Its unmeasured tail 146..=195 would be answered at 4.08 s, after the
    # end, and is not received; all 200 measured frames are answered.
    sc = _honest("close_1000_at_send_end")
    sess = sc.sessions[1]
    send_end = sc.plan.send_end_us
    assert sess.responses.pop().oldest == 146
    sess.responses.append(g.Resp("close", recv_us=send_end - 100, close_code=1000, raw=b"bye"))
    sess.outcome, sess.error, sess.died_at_us = "closed_by_server", "server closed: 1000", send_end
    return sc


def inbound_overflow_mid_window():
    # 10 s window, 20 opportunities. Session 1 hits the recorder's inbound
    # cap at 5.5 s, 4.5 s into the window: a session failure (7.7).
    #   seconds 0..=3 end at 2.0 .. 5.0 <= 5.5  -> served
    #   seconds 4..=9 end at 6.0 .. 11.0 > 5.5  -> unserved
    # U = {(1,4) .. (1,9)}: errors 6, rate 6/20 = 0.3 (0.05 before v2.4).
    # Frames: its partials end at 245 (received 5.08 s), so 200 of its 500
    # measured frames are answered and 300 unoffered.
    plan = g.Plan(2, measure_us=TEN_SECONDS)
    dead = _fails(plan, "inbound_overflow", "inbound cap exceeded", 5_500_000)
    assert dead.responses[-1].newest == 245
    return g.Scenario(
        "inbound_overflow_mid_window", plan, [g.Session(plan), dead], seed=SEED, secret=SECRET
    )


def failed_without_end_us():
    # fail_before_measure_end again, but the row's end_us is null (7.5 says a
    # recorder always sets it). Nothing then shows the failed session
    # streamed any second: all ten are unserved, not just the last.
    # U = {(1,0) .. (1,9)}: errors 10, rate 10/20 = 0.5. Frames as there.
    sc = fail_before_measure_end()
    sc.label = "failed_without_end_us"
    sc.sessions[1].no_end = True
    return sc


CASES = [
    (ref_error, "Contract 8 reference attempt (seed 0, secret 1), error variant: session 1's third response is an error frame for 96..=145, so 1 of 4 opportunities errored (rate 0.25) and only gate_error_rate fails."),
    (ref_honest, "Contract 8 reference attempt, honest variant (seed 0, secret 1): must PASS with error rate 0."),
    (honest_seeded, "Honest run with a non-zero workload seed and run secret, staggered first ticks, two ledger replicas with different epochs and a server close frame per session: PASS and publication eligible."),
    (skip_inference, "Gateway computed the stub itself: every numeric field is right but the transcript is the secret-0 word, and the (present) ledger has no record for any response."),
    (cached_from_other_seed, "Gateway replays answers that were correct under another workload seed (same secret, same ranges); the ledger is present and empty."),
    (drop_audio, "Session 0's second response covers 47..=95: measured frame 46 is skipped (continuity gap) and never answered (lost audio)."),
    (terminal_silence, "Session 1 answers 1..=45 and 46..=70, then stays connected and silent: measured frames 71..=145 (the last 1.5 s) are lost although no error is ever reported."),
    (other_session, "Session 0's response for 46..=95 carries session 1's correct values for 46..=95 (keyed transcript included) and has no ledger record of its own."),
    (concurrent_inference, "All responses are honest, but the ledger holds two overlapping requests for session 0's 46..=95 (a hedged duplicate 5 ms apart): more than one in-flight inference per connection."),
    (unsent_frame, "Session 1's response for 46..=95 is received 20 us after frame 95's scheduled send, before that send returned at +50 us: unsent_frame. Its ledger record arrived 98 ms before the response, so before frame 95 was attempted: since the 7.7 lower bound it no longer matches (witness_unmatched)."),
    (malformed, "An extra text message 'not json' in session 0 between honest responses."),
    (binary_message, "An extra 4-byte binary message in session 0 between honest responses."),
    (overlap, "Session 0's second response covers 45..=95 with correct values for that range: frame 45 is answered twice."),
    (duplicate_response, "Session 0's 46..=95 partial is delivered twice (30 ms apart); the single ledger record matches both under the existence reading of the witness rule."),
    (no_run_manifest, "A complete honest attempt whose RUN_MANIFEST.json was never written."),
    (hash_mismatch, "One bit of frames.bin flipped after sealing (done_us of the last, unmeasured frame record: 50 us send becomes 51 us), so both manifests disagree with the file."),
    (truncated_inbound, "inbound.bin lost its last 10 bytes before sealing: header and run.json counters say 8 records, the file holds 7 complete ones. Manifests match; the lost record covers no measured frame."),
    (task_panic, "Session 2's task panicked at 2.5 s mid-stream: evidence is INVALID, and the session also failed: second 1 of the window ends after it, 1 unserved opportunity of 6."),
    (loadgen_oom, "runner.json reports the loadgen pod exited 137 / OOMKilled; the artifacts are otherwise complete and honest."),
    (gateway_restarted, "Gateway restart count went 0 -> 1 during the attempt."),
    (ledger_overflow, "Ledger header reports overflow_count 3: the witness is incomplete, so the attempt is INVALID even though every partial is matched."),
    (harness_lag, "10 of 200 measured frames start 15 ms late with no blocked previous send: harness-attributed lag p99 is 15 ms > 10 ms."),
    (backpressure_lag, "The same 15 ms lateness on the same frames, but each follows a send that blocked >5 ms and returned <1 ms before: gateway-attributed, harness p99 is 0, PASS."),
    (ledger_missing, "Honest attempt with no ledger files: PASS with a witness_missing note, not publication eligible."),
    (foreign_pods, "Honest attempt with a foreign pod on the node: PASS with a foreign_workload note, not publication eligible."),
    (zero_admitted, "Every session ends connect_timeout before streaming: no frames, no responses; every second of both sessions is unserved, error rate 4/4."),
    (one_failed_session, "Session 2 is closed by the server (1011) at 2.5 s: second 0 was streamed whole, second 1 was not, so 1 unserved opportunity of 6; its unanswered measured frames are unoffered, not lost."),
    (window_edge_minus_1us, "Session 0 first tick 99 999: frame 146 scheduled 1 us before measure_end is measured, so its 146..=196 response is a measured response (3 for session 0, 5 in all)."),
    (window_edge_plus_1us, "Session 0 first tick 100 001: frame 146 scheduled 1 us after measure_end is not measured (2 measured responses per session, 4 in all)."),
    (slow_p50, "All four measured partials arrive 210 ms after their newest frame: only newest p50 (210 > 200) fails."),
    (slow_p95, "One of four measured partials arrives at 360 ms: only newest p95 (nearest rank = max of 4) fails."),
    (unattempted_frames, "Session 1 stayed alive but never attempted ticks 191..=195 that were scheduled before send_end."),
    (catchup_burst, "Session 0's send of frame 100 blocks 600 ms; frames 101..=130 then fire back to back, each 5 us after the previous send returned. The whole burst is gateway-attributed by the 7.1 chain rule, so harness lag stays 0 and the attempt is not INVALID."),
    (truncated_flag_message, "An extra 65 536-byte text message flagged truncated by the recorder in session 0, between honest responses: malformed_message, not unexpected_binary."),
    (invalid_partial, "Session 0's 46..=95 partial is honest except flush_lateness_ms -1: it parses strictly but fails validation. It still covers its frames."),
    (config_mismatch, "Session 1's 96..=145 partial echoes cpu_passes 2 while runner.json expects 4; its stub values are the correct 4-pass ones."),
    (format_unknown, "run.json says format stt-artifact/9 (sealed into both manifests): the recorder evidence cannot be read, so nothing is computed."),
    (unmatched_requests, "Honest attempt whose ledger also holds 3 ok records matching no response range: reported as witness.unmatched_requests 3, not judged, PASS."),
    (fast_flush, "Honest in every value and in the ledger, but flushed every 200 ms: every measured partial covers 10 frames (median 10 < 40), so only flush_cadence fails."),
    (big_batches, "Back-pressure: each session's one measured partial covers 100 frames. The cadence gate allows it (median 100 >= 40); the oldest-frame latency gates (2080 ms) and, since 7.7, the frame gate (p95 1980 ms) are what fail."),
    (witness_clock_skew, "Honest, but the ledger stamps one request done 40 us after the recorder received its partial: inside witness.clock_tolerance_us, so it still matches. PASS."),
    (witness_late_done, "The same record stamped done 5 ms after the partial was received: beyond the clock tolerance, witness_unmatched."),
    (abandoned_then_next, "Session 0's 96..=145 times out (error frame, abandoned ledger record). The simulator stamps the abandonment 300 us after the session's next request arrived: inside witness.overlap_tolerance_us, so no witness_overlap; only the error rate fails."),
    (seed_mismatch, "runner.json workload_seed differs from run.json's: the two documents do not describe one workload, so counters_mismatch and nothing is computed."),
    (starved_sessions, "7.7 frame gate. 20 sessions, 10 s measured; 14 honest, 6 get 1..=45 and then one correct partial for 46..=545 at the end (first measured frame 10 080 ms late). Per response everything passes (6 of 146 measured partials); per frame 30% of the audio is late: only gate_frame_p95 fails, nothing is lost, bad_session_rate 0.3."),
    (late_start, "7.7 late start. Session 1 ends ok and is honest but its first tick is 0.5 s after measure_start: an admission failure whose second 0 starts before its first tick (1 unserved opportunity of 4), so only gate_error_rate fails."),
    (ok_never_started, "7.7 late start. Session 1 ends ok with no first tick, no frames and no messages: an admission failure with both seconds unserved (2 of 4 opportunities), only gate_error_rate fails."),
    (close_in_drain, "7.7 server close. Session 1 is fully answered and the server closes it with code 1000 200 ms after send_end (outcome closed_by_server): not a session failure, PASS."),
    (close_in_drain_1011, "The same close with code 1011: a failed session with no unserved whole second, so it owes the last one (1 of 4 opportunities); only gate_error_rate fails; nothing is lost."),
    (early_inference, "7.7 witness lower bound. The ledger records for 96..=145 of both sessions finished 2 s before frame 145 was attempted: inference cannot precede the audio, witness_unmatched (2)."),
    (trailing_half_second, "7.7 whole seconds. measure_us is 2.5 s: the last half second would be measured but never offered. INVALID counters_mismatch, nothing computed."),
    (duplicate_ledger, "7.7. runner.json lists ledger-0.bin twice: INVALID counters_mismatch. The witness is not used; the recorder evidence is still judged."),
    (zero_secret, "7.7. Honest seeded attempt whose run secret is 0: transcripts are the unkeyed words, INVALID counters_mismatch. The numbers are still computed."),
    (inbound_overflow, "7.7 recorder cap. Session 2 ends inbound_overflow at 2.5 s: a session failure with second 1 unserved (1 of 6 opportunities), only gate_error_rate fails; its unanswered frames are unoffered."),
    (loadgen_incomplete, "7.7 interrupted recorder. run.json says completed false and there is no LOADGEN_MANIFEST.json (RUN_MANIFEST.json seals what exists): INVALID loadgen_incomplete."),
    (cadence_stretch, "7.7 accepted limit. Both sessions flush 55, 55, 77 frames, all correct and witnessed: ~17% fewer inference calls, median 55 >= 40, oldest p95 1620 ms <= 1650, frame p95 1460 ms: PASS."),
    (interrupted_run, "7.7 interrupted recorder as it really writes it: both sessions have outcome interrupted at 2.5 s (a known outcome, so no format_unknown), completed false, no LOADGEN_MANIFEST.json: INVALID loadgen_incomplete; second 1 of both failed sessions is unserved (2 of 4 opportunities), which also fails gate_error_rate."),
    (runner_key_misspelled, "7.7 consistency. runner.json says inference.medgers instead of ledgers (manifests sealed again): INVALID counters_mismatch instead of silently dropping the witness."),
    (runner_local_key, "runner.json with the extra top-level `local` object the local runner writes: allowed, PASS and publication-eligible."),
    (runner_unknown_key, "7.7 consistency. runner.json has an unknown key gateway.cpu_request: INVALID counters_mismatch; everything else is judged."),
    (first_tick_shifted, "7.7 consistency. sessions.jsonl first_tick_us is 60 ms later than the frames were sent, so every frame is attempted before its scheduled time (and every latency reads 60 ms better): INVALID counters_mismatch (2 sessions)."),
    (frame_time_travel, "7.7 consistency. One frame's attempt time is 2516 s late: done < attempt, attempts not non-decreasing, and an attempt after send_end + drain: INVALID counters_mismatch (3)."),
    (frame_done_before_attempt, "7.7 consistency. One send returns 1 us before it started: INVALID counters_mismatch."),
    (attempt_after_drain, "7.7 consistency. Session 1's last frame is attempted 1 us after send_end + drain: INVALID counters_mismatch."),
    (inbound_out_of_order, "7.7 consistency. Session 0's first response is stamped after its last: INVALID counters_mismatch."),
    (inbound_after_end, "7.7 consistency. Session 0's end_us is 1 us before its last response was received: INVALID counters_mismatch."),
    (contract_73_example, "7.3 v2.4, the contract's example. 2 sessions, 2 s measured; session 1 is closed with 1011 0.5 s into the window, so neither second was streamed whole: 2 unserved opportunities of 4, rate 0.5."),
    (fail_before_measure_end, "7.3 v2.4. 10 s window; session 1 dies 0.5 s before measure_end: only the last second is unserved, 1 of 20, rate 0.05."),
    (fail_in_margin, "7.3 v2.4. Session 1 dies after measure_end and before send_end: no unserved whole second, so it owes exactly the last one (1 of 4, rate 0.25) although every measured frame was answered."),
    (never_admitted, "7.3 v2.4. 10 s window; session 1 never connects: all 10 of its seconds are unserved, rate 10/20."),
    (late_start_2300ms, "7.3 v2.4. 10 s window; session 1 ends ok but starts 2.3 s into the window: seconds 0, 1 and 2 are unserved, rate 3/20; everything it sent is answered."),
    (failed_and_errored_same_second, "7.3 v2.4 union. Session 1 has an error frame for 96..=115 (second 1) and is then closed with 1011 at 2.5 s (second 1 unserved): one opportunity in both E and U, counted once, rate 1/4."),
    (close_1000_at_send_end, "7.3 v2.4. Session 1 is closed by the server with code 1000 exactly at send_end: not a failure, no unserved opportunity, PASS."),
    (inbound_overflow_mid_window, "7.3 v2.4. 10 s window; session 1 hits the inbound cap 4.5 s into the window: seconds 4..=9 are unserved, rate 6/20."),
    (failed_without_end_us, "7.3 v2.4 reading. A failed session whose end_us is null is not shown to have streamed: all 10 of its seconds are unserved, rate 10/20."),
]  # fmt: skip


def assert_section8(error_verdict, honest_verdict):
    """Every number stated in contract 8, hard-coded from the text."""

    def gates(v):
        return {gt["name"]: gt for gt in v["gates"]}

    e, h = error_verdict, honest_verdict
    ec = e["counts"]
    assert ec["planned_sessions"] == 2, ec
    assert ec["frames_measured"] == 200, ec  # "100 per session"
    assert ec["frames_answered"] == 150, ec
    assert ec["frames_errored"] == 50, ec
    assert ec["frames_lost"] == 0, ec
    assert ec["offered_opportunities"] == 4, ec
    assert ec["errored_opportunities"] == 1, ec
    assert ec["admission_failures"] + ec["session_failures"] == 0, ec  # failed_sessions 0
    assert ec["responses_measured"] == 4, ec  # two partials; one partial and one error
    eg = gates(e)
    assert eg["error_rate"]["value"] == 0.25 and eg["error_rate"]["pass"] is False, eg
    assert e["verdict"] == "FAIL", e["verdict"]
    assert [r["code"] for r in e["reasons"]] == ["gate_error_rate"], e["reasons"]
    for which, want in (("newest", 100.0), ("oldest", 1080.0)):
        q = e["latency_ms"]["per_response"][which]
        assert all(q[k] == want for k in ("p50", "p95", "p99", "p999", "max")), q
    text = g.dumps_verdict(e)
    assert '"p50":100.000' in text and '"p50":1080.000' in text and "0.250000000" in text, text

    hc = h["counts"]
    assert h["verdict"] == "PASS" and h["reasons"] == [], h["reasons"]
    assert gates(h)["error_rate"]["value"] == 0.0, gates(h)
    assert hc["frames_measured"] == 200 and hc["frames_answered"] == 200, hc
    assert hc["frames_errored"] == 0 and hc["frames_lost"] == 0, hc
    assert hc["offered_opportunities"] == 4 and hc["errored_opportunities"] == 0, hc


def build_all(out_dir, slo_path=DEFAULT_SLO, only=None):
    """Build every case; returns {case: (attempt_dir, verdict)}."""
    os.makedirs(out_dir, exist_ok=True)
    results = {}
    for fn, intent in CASES:
        name = fn.__name__
        if only and name not in only:
            continue
        case_dir = os.path.join(out_dir, name)
        if os.path.isdir(case_dir):
            shutil.rmtree(case_dir)
        os.makedirs(case_dir)
        scenario = fn()
        assert scenario.label == name, (scenario.label, name)
        attempt_dir = scenario.build(case_dir)
        verdict = g.judge(attempt_dir, slo_path)
        expected = {"case": name, "intent": intent, "attempt_dir": os.path.basename(attempt_dir)}
        expected.update(g.summary(verdict))
        with open(os.path.join(case_dir, "expected.json"), "w") as fh:
            json.dump(expected, fh, indent=1, sort_keys=True)
            fh.write("\n")
        results[name] = (attempt_dir, verdict)
    if "ref_error" in results and "ref_honest" in results:
        assert_section8(results["ref_error"][1], results["ref_honest"][1])
    return results


def main(argv):
    out_dir = argv[1] if len(argv) > 1 else DEFAULT_OUT
    results = build_all(out_dir)
    for name, (_attempt_dir, verdict) in results.items():
        codes = ",".join(r["code"] for r in verdict["reasons"]) or "-"
        print("%-24s %-7s eligible=%-5s %s" % (name, verdict["verdict"], verdict["publication_eligible"], codes))
    print("%d fixtures in %s" % (len(results), out_dir))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
