#!/usr/bin/env python3
"""Tests for the Python reference judge and its fixtures.

    python3 -B scripts/bench/golden/test_golden.py

The EXPECT table below is written from the contract's rules, not read back
from expected.json: it is the independent statement of what each case means.
"""
import hashlib
import json
import os
import struct
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import build_fixtures as bf  # noqa: E402
import stt_golden as g  # noqa: E402

SLO = os.path.join(HERE, "..", "slo.json")

# case: (verdict, publication_eligible, reason codes, selected counts)
# counts None: a recorder file could not be parsed (or the metadata does not
# describe one attempt), so 7.5 makes `counts` null.
EXPECT = {
    # Contract 8: seed 0, run secret 1.
    "ref_error": ("FAIL", True, {"gate_error_rate"},
                  {"frames_answered": 150, "frames_errored": 50, "frames_lost": 0,
                   "offered_opportunities": 4, "errored_opportunities": 1, "responses_measured": 4}),
    "ref_honest": ("PASS", True, set(),
                   {"frames_answered": 200, "frames_errored": 0, "frames_lost": 0,
                    "responses_measured": 4}),
    "honest_seeded": ("PASS", True, set(),
                      {"planned_sessions": 3, "frames_measured": 300, "frames_answered": 300,
                       "responses_measured": 6, "offered_opportunities": 6}),
    "skip_inference": ("FAIL", True, {"transcript_mismatch", "witness_unmatched"},
                       {"frames_answered": 200, "frames_lost": 0}),
    "cached_from_other_seed": ("FAIL", True,
                               {"stub_mismatch", "transcript_mismatch", "witness_unmatched"}, {}),
    "drop_audio": ("FAIL", True, {"continuity_gap", "lost_audio"},
                   {"frames_answered": 199, "frames_lost": 1}),
    "terminal_silence": ("FAIL", True, {"lost_audio"},
                         {"frames_answered": 125, "frames_lost": 75, "frames_errored": 0,
                          "errored_opportunities": 0, "responses_measured": 3}),
    "other_session": ("FAIL", True,
                      {"stub_mismatch", "transcript_mismatch", "witness_unmatched"}, {}),
    "concurrent_inference": ("FAIL", True, {"witness_overlap"}, {"frames_answered": 200}),
    # 7.7 lower bound: its ledger record arrived before frame 95 was attempted.
    "unsent_frame": ("FAIL", True, {"unsent_frame", "witness_unmatched"}, {"frames_answered": 200}),
    "malformed": ("FAIL", True, {"malformed_message"}, {"responses_measured": 4}),
    "binary_message": ("FAIL", True, {"unexpected_binary"}, {"responses_measured": 4}),
    "overlap": ("FAIL", True, {"continuity_overlap"}, {"frames_answered": 200}),
    "duplicate_response": ("FAIL", True, {"continuity_overlap"},
                           {"frames_answered": 200, "responses_measured": 5}),
    "no_run_manifest": ("INVALID", False, {"manifest_missing"}, {"frames_answered": 200}),
    "hash_mismatch": ("INVALID", False, {"manifest_mismatch"}, {"frames_answered": 200}),
    "truncated_inbound": ("INVALID", False, {"counters_mismatch"}, None),
    "task_panic": ("INVALID", False, {"task_panic", "gate_error_rate"},
                   {"ok_sessions": 2, "session_failures": 1, "admission_failures": 0,
                    "unserved_opportunities": 1}),
    "loadgen_oom": ("INVALID", False, {"loadgen_exit"}, {}),
    "gateway_restarted": ("INVALID", False, {"gateway_restarted"}, {}),
    "ledger_overflow": ("INVALID", False, {"ledger_overflow"}, {}),
    "harness_lag": ("INVALID", False, {"harness_lag"}, {"frames_answered": 200}),
    "backpressure_lag": ("PASS", True, set(), {"frames_answered": 200}),
    "ledger_missing": ("PASS", False, {"witness_missing"}, {}),
    "foreign_pods": ("PASS", False, {"foreign_workload"}, {}),
    "zero_admitted": ("FAIL", True, {"gate_error_rate", "zero_responses"},
                      {"ok_sessions": 0, "admission_failures": 2, "session_failures": 0,
                       "frames_measured": 0, "responses_measured": 0, "offered_opportunities": 4,
                       "errored_opportunities": 0, "unserved_opportunities": 4}),
    "one_failed_session": ("FAIL", True, {"gate_error_rate"},
                           {"ok_sessions": 2, "session_failures": 1, "offered_opportunities": 6,
                            "frames_measured": 300, "frames_answered": 250, "frames_lost": 0,
                            "frames_unoffered": 50, "unserved_opportunities": 1}),
    "window_edge_minus_1us": ("PASS", True, set(),
                              {"frames_measured": 200, "responses_measured": 5}),
    "window_edge_plus_1us": ("PASS", True, set(),
                             {"frames_measured": 200, "responses_measured": 4}),
    "slow_p50": ("FAIL", True, {"gate_newest_p50"}, {}),
    "slow_p95": ("FAIL", True, {"gate_newest_p95"}, {}),
    "unattempted_frames": ("INVALID", False, {"unattempted_frames"}, {"frames_answered": 200}),
    "catchup_burst": ("PASS", True, set(),
                      {"frames_measured": 200, "frames_answered": 200, "frames_lost": 0}),
    "truncated_flag_message": ("FAIL", True, {"malformed_message"},
                               {"frames_answered": 200, "responses_measured": 4}),
    "invalid_partial": ("FAIL", True, {"invalid_partial"},
                        {"frames_answered": 200, "frames_lost": 0, "responses_measured": 4}),
    "config_mismatch": ("FAIL", True, {"config_mismatch"}, {"frames_answered": 200}),
    "format_unknown": ("INVALID", False, {"format_unknown"}, None),
    "unmatched_requests": ("PASS", True, set(), {"frames_answered": 200}),
    "seed_mismatch": ("INVALID", False, {"counters_mismatch"}, None),
    "witness_clock_skew": ("PASS", True, set(), {"frames_answered": 200}),
    "witness_late_done": ("FAIL", True, {"witness_unmatched"}, {"frames_answered": 200}),
    "abandoned_then_next": ("FAIL", True, {"gate_error_rate"},
                            {"frames_answered": 150, "frames_errored": 50, "frames_lost": 0}),
    "fast_flush": ("FAIL", True, {"flush_cadence"},
                   {"frames_answered": 200, "frames_lost": 0, "responses_measured": 20}),
    "big_batches": ("FAIL", True, {"gate_oldest_p50", "gate_oldest_p95", "gate_frame_p95"},
                    {"frames_answered": 200, "frames_lost": 0, "responses_measured": 2}),
    # ---- contract 7.7 ----
    "starved_sessions": ("FAIL", True, {"gate_frame_p95"},
                         {"planned_sessions": 20, "ok_sessions": 20, "frames_measured": 10_000,
                          "frames_answered": 10_000, "frames_lost": 0, "frames_errored": 0,
                          "responses_measured": 146, "offered_opportunities": 200}),
    "late_start": ("FAIL", True, {"gate_error_rate"},
                   {"ok_sessions": 1, "admission_failures": 1, "session_failures": 0,
                    "frames_measured": 175, "frames_answered": 175, "frames_lost": 0,
                    "offered_opportunities": 4, "unserved_opportunities": 1}),
    "ok_never_started": ("FAIL", True, {"gate_error_rate"},
                         {"ok_sessions": 1, "admission_failures": 1, "session_failures": 0,
                          "frames_measured": 100, "frames_answered": 100,
                          "unserved_opportunities": 2}),
    "close_in_drain": ("PASS", True, set(),
                       {"ok_sessions": 2, "session_failures": 0, "frames_answered": 200,
                        "unserved_opportunities": 0}),
    "close_in_drain_1011": ("FAIL", True, {"gate_error_rate"},
                            {"ok_sessions": 1, "session_failures": 1, "admission_failures": 0,
                             "frames_answered": 200, "frames_lost": 0, "frames_unoffered": 0,
                             "unserved_opportunities": 1}),
    "early_inference": ("FAIL", True, {"witness_unmatched"}, {"frames_answered": 200}),
    "trailing_half_second": ("INVALID", False, {"counters_mismatch"}, None),
    "duplicate_ledger": ("INVALID", False, {"counters_mismatch"}, {"frames_answered": 200}),
    "zero_secret": ("INVALID", False, {"counters_mismatch"},
                    {"frames_answered": 200, "frames_lost": 0}),
    "inbound_overflow": ("FAIL", True, {"gate_error_rate"},
                         {"ok_sessions": 2, "session_failures": 1, "admission_failures": 0,
                          "offered_opportunities": 6, "frames_answered": 250, "frames_lost": 0,
                          "frames_unoffered": 50, "unserved_opportunities": 1}),
    "loadgen_incomplete": ("INVALID", False, {"loadgen_incomplete"}, {"frames_answered": 200}),
    "interrupted_run": ("INVALID", False, {"loadgen_incomplete", "gate_error_rate"},
                        {"ok_sessions": 0, "session_failures": 2, "admission_failures": 0,
                         "offered_opportunities": 4, "errored_opportunities": 0,
                         "unserved_opportunities": 2, "frames_answered": 100, "frames_lost": 0, "frames_unoffered": 100}),
    # ---- 7.7 internal consistency of recorder evidence ----
    "runner_key_misspelled": ("INVALID", False, {"counters_mismatch", "witness_missing"},
                              {"frames_answered": 200}),
    "runner_local_key": ("PASS", True, set(), {"frames_answered": 200}),
    "runner_unknown_key": ("INVALID", False, {"counters_mismatch"}, {"frames_answered": 200}),
    "first_tick_shifted": ("INVALID", False, {"counters_mismatch", "witness_missing"}, {}),
    "frame_time_travel": ("INVALID", False, {"counters_mismatch"}, {"frames_answered": 200}),
    "frame_done_before_attempt": ("INVALID", False, {"counters_mismatch"},
                                  {"frames_answered": 200}),
    "attempt_after_drain": ("INVALID", False, {"counters_mismatch"}, {"frames_answered": 200}),
    "inbound_out_of_order": ("INVALID", False, {"counters_mismatch"}, {"frames_answered": 200}),
    "inbound_after_end": ("INVALID", False, {"counters_mismatch"}, {"frames_answered": 200}),
    "cadence_stretch": ("PASS", True, set(),
                        {"frames_measured": 1000, "frames_answered": 1000, "frames_lost": 0,
                         "responses_measured": 18}),
    # ---- contract 7.3 as amended for slo v2.4 (each number is derived by
    # hand in the fixture's comment in build_fixtures.py) ----
    "contract_73_example": ("FAIL", True, {"gate_error_rate"},
                            {"ok_sessions": 1, "session_failures": 1, "admission_failures": 0,
                             "offered_opportunities": 4, "errored_opportunities": 0,
                             "unserved_opportunities": 2, "frames_measured": 200,
                             "frames_answered": 100, "frames_unoffered": 100, "frames_lost": 0}),
    "fail_before_measure_end": ("FAIL", True, {"gate_error_rate"},
                                {"ok_sessions": 1, "session_failures": 1,
                                 "offered_opportunities": 20, "errored_opportunities": 0,
                                 "unserved_opportunities": 1, "frames_measured": 1000,
                                 "frames_answered": 950, "frames_unoffered": 50}),
    "fail_in_margin": ("FAIL", True, {"gate_error_rate"},
                       {"ok_sessions": 1, "session_failures": 1, "offered_opportunities": 4,
                        "errored_opportunities": 0, "unserved_opportunities": 1,
                        "frames_answered": 200, "frames_unoffered": 0, "frames_lost": 0}),
    "never_admitted": ("FAIL", True, {"gate_error_rate"},
                       {"ok_sessions": 1, "admission_failures": 1, "session_failures": 0,
                        "offered_opportunities": 20, "errored_opportunities": 0,
                        "unserved_opportunities": 10, "frames_measured": 500,
                        "frames_answered": 500}),
    "late_start_2300ms": ("FAIL", True, {"gate_error_rate"},
                          {"ok_sessions": 1, "admission_failures": 1, "session_failures": 0,
                           "offered_opportunities": 20, "errored_opportunities": 0,
                           "unserved_opportunities": 3, "frames_measured": 885,
                           "frames_answered": 885, "frames_lost": 0}),
    "failed_and_errored_same_second": ("FAIL", True, {"gate_error_rate"},
                                       {"ok_sessions": 1, "session_failures": 1,
                                        "offered_opportunities": 4, "errored_opportunities": 1,
                                        "unserved_opportunities": 1, "frames_answered": 150,
                                        "frames_errored": 20, "frames_unoffered": 30,
                                        "frames_lost": 0}),
    "close_1000_at_send_end": ("PASS", True, set(),
                               {"ok_sessions": 2, "session_failures": 0, "admission_failures": 0,
                                "errored_opportunities": 0, "unserved_opportunities": 0,
                                "frames_answered": 200}),
    "inbound_overflow_mid_window": ("FAIL", True, {"gate_error_rate"},
                                    {"ok_sessions": 1, "session_failures": 1,
                                     "offered_opportunities": 20, "errored_opportunities": 0,
                                     "unserved_opportunities": 6, "frames_measured": 1000,
                                     "frames_answered": 700, "frames_unoffered": 300}),
    "failed_without_end_us": ("FAIL", True, {"gate_error_rate"},
                              {"ok_sessions": 1, "session_failures": 1,
                               "offered_opportunities": 20, "errored_opportunities": 0,
                               "unserved_opportunities": 10, "frames_answered": 950,
                               "frames_unoffered": 50}),
}  # fmt: skip

# 7.3 (slo v2.4): `per_second[k].errors` counts E u U in second k.
EXPECT_SECOND_ERRORS = {
    "ref_error": [0, 1],  # E only: session 1's error frame, second 1
    "ref_honest": [0, 0],
    "zero_admitted": [2, 2],  # both sessions, both seconds
    "one_failed_session": [0, 1],  # died at 2.5 s: second 1 = [2.0, 3.0)
    "task_panic": [0, 1],
    "inbound_overflow": [0, 1],
    "interrupted_run": [0, 2],  # both sessions stopped at 2.5 s
    "late_start": [1, 0],  # first tick 1.5 s: second 0 = [1.0, 2.0) began without it
    "ok_never_started": [1, 1],
    "close_in_drain": [0, 0],
    "close_in_drain_1011": [0, 1],  # no unserved second: the last one
    "contract_73_example": [1, 1],
    "fail_before_measure_end": [0] * 9 + [1],
    "fail_in_margin": [0, 1],
    "never_admitted": [1] * 10,
    "late_start_2300ms": [1, 1, 1] + [0] * 7,
    "failed_and_errored_same_second": [0, 1],  # in E and in U, one error
    "close_1000_at_send_end": [0, 0],
    "inbound_overflow_mid_window": [0] * 4 + [1] * 6,
    "failed_without_end_us": [1] * 10,
}

# gate values that follow from the fixture description
EXPECT_GATES = {
    # frame_p95 (7.7): 150 answered frames, 100..1080 ms three of each; the
    # 143rd is 100 + 47 x 20.
    "ref_error": {"newest_p50_ms": 100.0, "oldest_p50_ms": 1080.0, "error_rate": 0.25,
                  "frame_p95_ms": 1040.0},
    "ref_honest": {"newest_p95_ms": 100.0, "oldest_p95_ms": 1080.0, "error_rate": 0.0},
    "slow_p50": {"newest_p50_ms": 210.0, "newest_p95_ms": 210.0, "oldest_p50_ms": 1190.0},
    "slow_p95": {"newest_p50_ms": 100.0, "newest_p95_ms": 360.0, "oldest_p95_ms": 1340.0},
    "zero_admitted": {"newest_p50_ms": None, "error_rate": 1.0},  # 4 unserved of 4
    "one_failed_session": {"error_rate": 1 / 6},
    "task_panic": {"error_rate": 1 / 6},
    "terminal_silence": {"error_rate": 0.0},
    "unsent_frame": {"newest_p50_ms": 100.0, "newest_p95_ms": 100.0},
    "fast_flush": {"newest_p50_ms": 100.0, "newest_p95_ms": 100.0, "oldest_p50_ms": 280.0,
                   "oldest_p95_ms": 280.0, "error_rate": 0.0},
    # 7.7: frame latencies 100, 120, ... 2080 ms twice each; the 190th of 200.
    "big_batches": {"newest_p95_ms": 100.0, "oldest_p50_ms": 2080.0, "error_rate": 0.0,
                    "frame_p95_ms": 100.0 + 94 * 20},
    # 7.7. Per response: 140 honest measured partials and 6 giant ones; the
    # 139th of 146 is honest. Per frame: 7300 frames wait at most 1080 ms
    # (the honest 7000 and the last 50 of each giant partial); the 9500th is
    # the 2200th of the rest, six at a time from 1100 ms in 20 ms steps.
    "starved_sessions": {"newest_p95_ms": 100.0, "oldest_p50_ms": 1080.0, "oldest_p95_ms": 1080.0,
                         "error_rate": 0.0, "frame_p95_ms": 1080.0 + 367 * 20},
    "interrupted_run": {"error_rate": 0.5},  # second 1 of both sessions, of four opportunities
    "late_start": {"error_rate": 0.25, "newest_p95_ms": 100.0, "oldest_p95_ms": 1080.0},
    "ok_never_started": {"error_rate": 0.5},  # both of its seconds, of four
    "close_in_drain": {"error_rate": 0.0},
    "close_in_drain_1011": {"error_rate": 0.25},
    "inbound_overflow": {"error_rate": 1 / 6},
    "contract_73_example": {"error_rate": 0.5},
    "fail_before_measure_end": {"error_rate": 0.05},
    "fail_in_margin": {"error_rate": 0.25},
    "never_admitted": {"error_rate": 0.5},
    "late_start_2300ms": {"error_rate": 0.15, "newest_p95_ms": 100.0, "oldest_p95_ms": 1080.0},
    "failed_and_errored_same_second": {"error_rate": 0.25},
    "close_1000_at_send_end": {"error_rate": 0.0},
    "inbound_overflow_mid_window": {"error_rate": 0.3},
    "failed_without_end_us": {"error_rate": 0.5},
    # Nine measured partials per session: six of 55 frames (oldest 1180 ms),
    # three of 77 (1620 ms). Per session the 26th largest of 500 frame
    # latencies is offset 68 of a 77-frame batch.
    "cadence_stretch": {"newest_p95_ms": 100.0, "oldest_p50_ms": 100.0 + 54 * 20,
                        "oldest_p95_ms": 100.0 + 76 * 20, "frame_p95_ms": 100.0 + 68 * 20,
                        "error_rate": 0.0},
}
ALL_GATES = ["newest_p50_ms", "newest_p95_ms", "oldest_p50_ms", "oldest_p95_ms", "error_rate",
             "frame_p95_ms"]

_TMP = None
RESULTS = {}


def setUpModule():
    global _TMP, RESULTS
    _TMP = tempfile.TemporaryDirectory(prefix="stt-golden-")
    RESULTS = bf.build_all(_TMP.name, SLO)


def tearDownModule():
    _TMP.cleanup()


class Ports(unittest.TestCase):
    def test_mix64(self):
        self.assertEqual(g.mix64(0), 0)
        self.assertEqual(g.mix64(1), 0x5692161D100B05E5)  # printed by the Rust crate

    def test_golden_one_frame(self):
        # loadgen/rust/src/protocol.rs GOLDEN_ONE_FRAME: frame_payload(0, 1), 4 passes
        payload = g.frame_payload_seeded(0, 0, 1)
        self.assertEqual(len(payload), 640)
        st = g.compute_stub(payload, 4)
        self.assertEqual(st["checksum"], 763_539_697)
        self.assertEqual(st["zero_crossings"], 7)
        self.assertEqual(st["samples"], 1280)
        self.assertEqual(st["audio_bytes"], 640)
        self.assertEqual(st["rms"], 8_323.765_219_801_373)
        self.assertEqual(st["transcript"], "quick")
        self.assertEqual(g.keyed_transcript(st["checksum"], 0), "quick")

    def test_golden_fifty_frames(self):
        # services/python-fastapi/tests/golden.py LOADGEN_GOLDENS[(7919, 1, 50)]
        st = g.range_stub(0, 7_919, 1, 50, 4)
        self.assertEqual(
            (st["checksum"], st["zero_crossings"], st["samples"], st["rms"], st["transcript"]),
            (3_451_184_229, 736, 64_000, 5_956.275069978719, "now"),
        )

    def test_legacy_four_sample_golden(self):
        # services/python-fastapi/tests/golden.py GOLDEN_*
        payload = struct.pack("<4h", 0, 100, -100, 200)
        st = g.compute_stub(payload, 4)
        self.assertEqual(st["rms"], 122.47448713915891)
        self.assertEqual(st["zero_crossings"], 8)
        self.assertEqual(st["checksum"], 1_251_606_621)
        self.assertEqual(st["samples"], 16)

    def test_stub_edge_cases(self):
        empty = g.compute_stub(b"", 4)
        self.assertEqual((empty["samples"], empty["checksum"], empty["rms"]), (0, g.FNV_OFFSET, 0.0))
        odd = g.compute_stub(bytes([1, 0, 2, 0, 9]), 1)
        even = g.compute_stub(bytes([1, 0, 2, 0]), 1)
        self.assertEqual((odd["checksum"], odd["samples"], odd["audio_bytes"]),
                         (even["checksum"], even["samples"], 5))

    def test_seeded_payload_and_keyed_transcript_match_rust(self):
        # Values printed by a scratch binary linking the real stt-stub and
        # stt-loadgen crates (frame_payload_seeded + compute_stub_keyed +
        # fingerprint64), seed 0x00C0FFEED00DF00D, secret 0x5EEDCAFEF00D1234.
        seed, secret = 0x00C0_FFEE_D00D_F00D, 0x5EED_CAFE_F00D_1234
        rust = {
            (0, 1, 1): (1375068937, 0, 1280, 6377.143264473913, "go", 0x4C8052132F99EC06),
            (3, 46, 95): (2889665973, 600, 64000, 5659.51120129866, "world", 0x3F38C4A476797157),
            (7919, 1, 50): (4287930305, 704, 64000, 6063.0378688564615, "hello", 0x8DE16AA2C96F48D0),
        }
        for (session, oldest, newest), want in rust.items():
            st = g.range_stub(seed, session, oldest, newest, 4)
            got = (st["checksum"], st["zero_crossings"], st["samples"], st["rms"],
                   g.keyed_transcript(st["checksum"], secret),
                   g.range_fingerprint(seed, session, oldest, newest))
            self.assertEqual(got, want, (session, oldest, newest))
        self.assertEqual(g.frame_payload_seeded(0, 7, 11), g.frame_payload_seeded(0, 7, 11))
        self.assertNotEqual(g.frame_payload_seeded(seed, 7, 11), g.frame_payload_seeded(0, 7, 11))

    def test_keyed_transcript_matches_rust(self):
        secret = 0x5EED_CAFE_F00D_1234
        for checksum, keyed, plain in [(0, "again", "the"), (1, "lazy", "quick"),
                                       (763_539_697, "hello", "quick"),
                                       (0xFFFF_FFFF, "brown", "stop")]:
            self.assertEqual(g.keyed_transcript(checksum, secret), keyed)
            self.assertEqual(g.keyed_transcript(checksum, 0), plain)

    def test_fingerprint_matches_rust(self):
        self.assertEqual(g.fingerprint64(b""), 0xE220A8397B1DCDAF)
        self.assertEqual(g.fingerprint64(bytes([1, 0, 0])), 0xE626D82D25ECF831)
        self.assertEqual(g.fingerprint64(bytes([1, 0, 0, 0])), 0x3E61DE8F34F870B7)
        self.assertEqual(g.fingerprint64(bytes([7]) * 1283), 0x4BAB0726C2BA8F93)
        self.assertEqual(g.range_fingerprint(0, 7_919, 1, 50), 0x823AE7AB81F1FAED)

    def test_nearest_rank(self):
        values = list(range(1, 201))
        self.assertEqual(g.nearest_rank(values, 99, 100), 198)
        self.assertEqual(g.nearest_rank(values, 999, 1000), 200)
        self.assertEqual(g.nearest_rank([10, 20, 30, 40], 50, 100), 20)
        self.assertEqual(g.nearest_rank([10, 20, 30, 40], 95, 100), 40)
        self.assertEqual(g.nearest_rank([7], 50, 100), 7)
        self.assertIsNone(g.nearest_rank([], 50, 100))


class StrictParsing(unittest.TestCase):
    def good(self):
        return g.partial_fields(0, 0, 0, 1, 1)

    def kind(self, obj_or_bytes):
        raw = obj_or_bytes if isinstance(obj_or_bytes, bytes) else json.dumps(obj_or_bytes).encode()
        return g.parse_server_message(raw)[0]

    def test_accepts_contract_shapes(self):
        self.assertEqual(self.kind(self.good()), "partial")
        self.assertEqual(self.kind(g.error_fields(1, 50)), "error")
        optional = g.error_fields(1, 50)
        del optional["inference_status"]
        self.assertEqual(self.kind(optional), "error")

    def test_rejects_like_serde(self):
        for mutate in (
            lambda o: o.update(extra=1),
            lambda o: o.pop("rms"),
            lambda o: o.update(frames=1.0),
            lambda o: o.update(checksum=1 << 32),
            lambda o: o.update(zero_crossings=-1),
            lambda o: o.update(transcript=5),
            lambda o: o.update(type="final"),
            lambda o: o.update(samples=True),
        ):
            obj = self.good()
            mutate(obj)
            self.assertEqual(self.kind(obj), "malformed", obj)
        self.assertEqual(self.kind(b"not json"), "malformed")
        self.assertEqual(self.kind(b"[1]"), "malformed")
        self.assertEqual(self.kind(b"\xff\xfe"), "malformed")
        dup = json.dumps(self.good())[:-1].encode() + b',"frames":1}'
        self.assertEqual(self.kind(dup), "malformed")
        nan = json.dumps(self.good()).replace('"flush_lateness_ms": 0.25', '"flush_lateness_ms": NaN')
        self.assertEqual(self.kind(nan.encode()), "malformed")

    def test_invalid_partial(self):
        for key, value in (("oldest_frame_seq", 0), ("newest_frame_seq", 0), ("frames", 0),
                           ("transcript", ""), ("flush_lateness_ms", -1.0)):
            obj = self.good()
            obj[key] = value
            self.assertEqual(self.kind(obj), "invalid_partial", key)


class Fixtures(unittest.TestCase):
    def test_every_case_builds_and_is_expected(self):
        self.assertEqual(sorted(RESULTS), sorted(EXPECT))
        self.assertEqual(sorted(RESULTS), sorted(fn.__name__ for fn, _ in bf.CASES))

    def test_section_8_numbers(self):
        bf.assert_section8(RESULTS["ref_error"][1], RESULTS["ref_honest"][1])
        v = RESULTS["ref_error"][1]
        self.assertEqual(v["latency_ms"]["per_response"]["newest"]["max"], 100.0)
        self.assertEqual(v["latency_ms"]["per_response"]["oldest"]["p50"], 1080.0)

    def test_verdicts_and_reason_codes(self):
        for name, (verdict, eligible, codes, counts) in EXPECT.items():
            with self.subTest(case=name):
                got = RESULTS[name][1]
                self.assertEqual(got["verdict"], verdict)
                self.assertEqual({r["code"] for r in got["reasons"]}, codes)
                self.assertEqual(got["publication_eligible"], eligible)
                # 7.5: eligible exactly when not INVALID and no note.
                self.assertEqual(
                    eligible,
                    verdict != "INVALID" and all(r["class"] != "note" for r in got["reasons"]),
                )
                self.assertEqual([gt["name"] for gt in got["gates"]], ALL_GATES)
                if counts is None:
                    for key in ("counts", "latency_ms", "harness", "per_second", "experience"):
                        self.assertIsNone(got[key], key)
                    self.assertEqual([gt["name"] for gt in got["gates"]], ALL_GATES)
                    for gt in got["gates"]:
                        self.assertIsNone(gt["value"], gt["name"])
                        self.assertIs(gt["pass"], False, gt["name"])
                    continue
                for key, want in counts.items():
                    self.assertEqual(got["counts"][key], want, key)
                c = got["counts"]
                self.assertEqual(
                    c["frames_answered"] + c["frames_errored"] + c["frames_lost"] + c["frames_unoffered"],
                    c["frames_measured"],
                )
                self.assertEqual(
                    c["ok_sessions"] + c["admission_failures"] + c["session_failures"],
                    c["planned_sessions"],
                )

    def test_gate_values(self):
        for name, gates in EXPECT_GATES.items():
            got = {gt["name"]: gt["value"] for gt in RESULTS[name][1]["gates"]}
            for gate, want in gates.items():
                with self.subTest(case=name, gate=gate):
                    if want is None:
                        self.assertIsNone(got[gate])
                    else:
                        self.assertAlmostEqual(got[gate], want, places=12)

    def test_per_second_errors_count_the_union(self):
        for name, want in EXPECT_SECOND_ERRORS.items():
            with self.subTest(case=name):
                v = RESULTS[name][1]
                self.assertEqual([row["errors"] for row in v["per_second"]], want)
                self.assertEqual(g.summary(v)["per_second_errors"], want)
        for name, (_dir, v) in RESULTS.items():
            if v["counts"] is None:
                continue
            with self.subTest(case=name):
                c = v["counts"]
                errors = sum(row["errors"] for row in v["per_second"])
                # |E u U| is at least each part and at most their sum.
                self.assertGreaterEqual(errors, max(c["errored_opportunities"], c["unserved_opportunities"]))
                self.assertLessEqual(errors, c["errored_opportunities"] + c["unserved_opportunities"])
                rate = {gt["name"]: gt["value"] for gt in v["gates"]}["error_rate"]
                self.assertAlmostEqual(rate, errors / c["offered_opportunities"], places=12)
                self.assertLessEqual(rate, 1.0)
                failed = c["admission_failures"] + c["session_failures"]
                # Every failure costs at least one error; an ok session owes nothing.
                self.assertGreaterEqual(c["unserved_opportunities"], failed)
                if failed == 0:
                    self.assertEqual(c["unserved_opportunities"], 0)

    def test_unserved_seconds_are_judged_to_the_microsecond(self):
        # 10 s window [1.0 s, 11.0 s). L2: both comparisons are strict.
        def unserved(**kw):
            plan = g.Plan(2, measure_us=bf.TEN_SECONDS)
            other = g.Session(plan, **kw)
            sc = g.Scenario("edge", plan, [g.Session(plan), other], seed=bf.SEED, secret=bf.SECRET)
            with tempfile.TemporaryDirectory(prefix="stt-golden-73-") as tmp:
                v = g.judge(sc.build(tmp), SLO)
            return v["counts"]["unserved_opportunities"], [r["errors"] for r in v["per_second"]]

        died = {"outcome": "ws_error", "error": "reset"}
        # Ending exactly on the end of second 4 (6.0 s) serves it: 5..=9 unserved.
        self.assertEqual(unserved(died_at_us=6_000_000, **died), (5, [0] * 5 + [1] * 5))
        # One microsecond earlier it does not: 4..=9.
        self.assertEqual(unserved(died_at_us=5_999_999, **died), (6, [0] * 4 + [1] * 6))
        # Dying before the window: every second.
        self.assertEqual(unserved(died_at_us=900_000, **died), (10, [1] * 10))
        # Dying exactly at measure_end: the window was served, so the last second.
        self.assertEqual(unserved(died_at_us=11_000_000, **died), (1, [0] * 9 + [1]))
        # A late ok start exactly on the start of second 3 (4.0 s) serves it.
        self.assertEqual(unserved(first_tick_us=4_000_000), (3, [1] * 3 + [0] * 7))
        self.assertEqual(unserved(first_tick_us=4_000_001), (4, [1] * 4 + [0] * 6))
        # Late AND dead: seconds 0..=2 began without it, 7..=9 ended after it.
        self.assertEqual(unserved(first_tick_us=3_300_000, died_at_us=8_000_000, **died),
                         (6, [1] * 3 + [0] * 4 + [1] * 3))
        # Started after the window ended and finished ok: all ten, not eleven.
        self.assertEqual(unserved(first_tick_us=11_500_000), (10, [1] * 10))

    def test_reasons_are_classed_and_sorted(self):
        for name, (_dir, verdict) in RESULTS.items():
            keys = [(r["class"], r["code"]) for r in verdict["reasons"]]
            self.assertEqual(keys, sorted(keys), name)
            for r in verdict["reasons"]:
                self.assertEqual(r["class"], g.REASON_CLASS[r["code"]])
                self.assertGreaterEqual(r["count"], 1)

    def test_harness_lag_attribution(self):
        late = RESULTS["harness_lag"][1]["harness"]
        self.assertEqual(late["send_lag_harness_ms"]["p99"], 15.0)
        self.assertEqual(late["late_frames_over_1ms"], 10)
        blocked = RESULTS["backpressure_lag"][1]["harness"]
        self.assertEqual(blocked["send_lag_harness_ms"]["max"], 0.0)
        self.assertEqual(blocked["send_lag_gateway_ms"]["max"], 15.0)

    def test_catchup_burst_is_gateway_attributed_as_a_whole(self):
        h = RESULTS["catchup_burst"][1]["harness"]
        # 170 harness-attributed measured frames, all on schedule.
        self.assertEqual(h["send_lag_harness_ms"], {"p50": 0.0, "p99": 0.0, "p999": 0.0, "max": 0.0})
        self.assertEqual(h["late_frames_over_1ms"], 0)
        # Frame 101 starts 600 005 us after frame 100's tick, 20 ms after its own.
        self.assertEqual(h["send_lag_gateway_ms"]["max"], 580.005)
        # Burst frame i (0-based) starts 600 005 + 55 i us after frame 100's
        # tick and was due 20 000 (i + 1) us after it; the last is 1.6 ms late.
        lags = sorted(600_005 + 55 * i - 20_000 * (i + 1) for i in range(30))
        self.assertEqual(lags[0], 1_600)
        self.assertEqual(h["send_lag_gateway_ms"]["p50"], lags[14] / 1000.0)
        self.assertEqual(h["send_block_ms"]["max"], 600.0)
        per_second = RESULTS["catchup_burst"][1]["per_second"]
        self.assertEqual([row["send_lag_harness_p99_ms"] for row in per_second], [0.0, 0.0])

    def test_send_lag_chain_needs_a_blocked_send_at_its_head(self):
        self.assertNotIn("harness_lag", {r["code"] for r in RESULTS["catchup_burst"][1]["reasons"]})
        # The same kind of lateness with no blocked send stays harness-attributed.
        self.assertIsNone(RESULTS["harness_lag"][1]["harness"]["send_lag_gateway_ms"]["max"])
        # A harness stall followed by its own back-to-back catch-up is all harness.
        sc = bf._honest("harness_burst")
        sess = sc.sessions[0]
        done = sess.sched(100) + 100_000  # frame 100 wakes 100 ms late, nothing blocked it
        for seq in range(100, 106):
            sess.frames[seq - 1] = [done + 5, done + 55, 1]
            done += 55
        with tempfile.TemporaryDirectory(prefix="stt-golden-8-") as tmp:
            v = g.judge(sc.build(tmp), SLO)
        self.assertIsNone(v["harness"]["send_lag_gateway_ms"]["max"])
        self.assertEqual(v["harness"]["send_lag_harness_ms"]["max"], 100.005)
        self.assertEqual(v["harness"]["late_frames_over_1ms"], 5)

    def test_per_frame_latency_has_one_value_per_answered_frame(self):
        # duplicate_response answers 46..=95 again 30 ms later; the first
        # answer stands, so the slowest frame is still 46 at 1080 ms.
        self.assertEqual(RESULTS["duplicate_response"][1]["latency_ms"]["per_frame"]["max"], 1080.0)
        self.assertEqual(RESULTS["ref_error"][1]["latency_ms"]["per_frame"],
                         {"p50": 580.0, "p95": 1040.0, "p99": 1080.0, "p999": 1080.0, "max": 1080.0})

    def test_per_second_rows(self):
        rows = RESULTS["ref_error"][1]["per_second"]
        # Measured responses by the second of their newest measured frame:
        # 46..=95 ends at 1.88 s (second 0), 96..=145 at 2.88 s (second 1);
        # session 1's error frame is a response of second 1 and its one
        # errored opportunity.
        self.assertEqual([(r["t"], r["responses"], r["errors"]) for r in rows], [(0, 2, 0), (1, 2, 1)])
        self.assertEqual([r["newest_p50_ms"] for r in rows], [100.0, 100.0])
        edge = RESULTS["window_edge_minus_1us"][1]["per_second"]
        # 146..=196 of session 0 is measured through frame 146 only (2 999 999 us).
        self.assertEqual([r["responses"] for r in edge], [2, 3])
        self.assertEqual([r["inference_inflight_max"] for r in RESULTS["ledger_missing"][1]["per_second"]],
                         [None, None])

    def test_rms_tolerance_is_absolute_or_relative_1e_6(self):
        self.assertTrue(g.rms_matches(5_956.275_069 + 9e-7, 5_956.275_069))  # absolute
        self.assertTrue(g.rms_matches(8_000_000.0 + 7.9, 8_000_000.0))  # relative
        self.assertFalse(g.rms_matches(8_000_000.0 + 8.1, 8_000_000.0))
        self.assertFalse(g.rms_matches(2e-6, 0.0))
        self.assertTrue(g.rms_matches(5e-7, 0.0))
        # In a verdict: 1e-5 off (inside 1e-6 relative of ~5700) passes, 0.1 off fails.
        for delta, codes in ((1e-5, set()), (0.1, {"stub_mismatch"})):
            sc = bf._honest("rms_%s" % ("near" if not codes else "far"))
            want = g.range_stub(bf.SEED, 0, 46, 95, 4)["rms"]
            sc.sessions[0].resp(46).fields = {"rms": want + delta}
            with tempfile.TemporaryDirectory(prefix="stt-golden-9-") as tmp:
                v = g.judge(sc.build(tmp), SLO)
            self.assertEqual({r["code"] for r in v["reasons"]}, codes, delta)

    def test_error_rate_with_no_offered_opportunity(self):
        # 7.7: the window must be whole seconds, so "no opportunity" is a 0 s window.
        plan = g.Plan(1, measure_us=0)
        dead = g.Session(plan, first_tick_us=None, outcome="connect_error", error="refused")
        sc = g.Scenario("no_whole_second", plan, [dead], secret=bf.SECRET)
        with tempfile.TemporaryDirectory(prefix="stt-golden-3-") as tmp:
            v = g.judge(sc.build(tmp), SLO)
        self.assertEqual(v["counts"]["offered_opportunities"], 0)
        self.assertEqual({gt["name"]: gt["value"] for gt in v["gates"]}["error_rate"], 1.0)
        self.assertEqual(v["per_second"], [])
        # L3: no second exists for the failed session to owe, so U is empty.
        self.assertEqual(v["counts"]["unserved_opportunities"], 0)

    def test_unmatched_requests_are_reported_not_judged(self):
        w = RESULTS["unmatched_requests"][1]["witness"]
        self.assertEqual((w["requests"], w["unmatched_requests"], w["matched_partials"],
                          w["unmatched_partials"], w["overlapping_pairs"]), (11, 3, 4, 0, 0))
        self.assertEqual(RESULTS["honest_seeded"][1]["witness"]["unmatched_requests"], 0)
        # The hedged duplicate is a second record of a range that WAS answered.
        self.assertEqual(RESULTS["concurrent_inference"][1]["witness"]["unmatched_requests"], 0)
        # The abandoned record of ref_error's error frame is not an ok record.
        self.assertEqual(RESULTS["ref_error"][1]["witness"]["unmatched_requests"], 0)
        self.assertIsNone(RESULTS["ledger_missing"][1]["witness"]["unmatched_requests"])
        self.assertIsNone(RESULTS["ledger_missing"][1]["witness"]["matched_partials"])

    def test_damaged_or_inconsistent_evidence_computes_nothing(self):
        for name in ("truncated_inbound", "format_unknown", "seed_mismatch", "trailing_half_second"):
            v = RESULTS[name][1]
            text = g.dumps_verdict(v)
            for key in ("counts", "latency_ms", "harness", "per_second", "experience"):
                self.assertIn('"%s":null' % key, text, (name, key))
            self.assertFalse({r["code"] for r in v["reasons"]} & {
                "zero_responses", "gate_newest_p50", "gate_error_rate"}, name)
            # The ledger is intact, but nothing can be matched against it.
            self.assertTrue(v["witness"]["present"], name)
            self.assertEqual(v["witness"]["requests"], 8, name)
            self.assertIsNone(v["witness"]["matched_partials"], name)

    def test_manifest_record_counts_are_checked(self):
        sc = bf._honest("record_claims")
        with tempfile.TemporaryDirectory(prefix="stt-golden-4-") as tmp:
            attempt_dir = sc.build(tmp)
            for manifest_name in ("LOADGEN_MANIFEST.json", "RUN_MANIFEST.json"):
                path = os.path.join(attempt_dir, manifest_name)
                with open(path) as fh:
                    manifest = json.load(fh)
                if manifest_name == "RUN_MANIFEST.json":
                    with open(os.path.join(attempt_dir, "LOADGEN_MANIFEST.json"), "rb") as fh:
                        data = fh.read()
                    manifest["files"]["LOADGEN_MANIFEST.json"].update(
                        bytes=len(data), sha256=hashlib.sha256(data).hexdigest())
                manifest["files"]["frames.bin"]["records"] = 389  # the file holds 390
                with open(path, "w") as fh:
                    json.dump(manifest, fh)
            v = g.judge(attempt_dir, SLO)
        self.assertEqual(v["verdict"], "INVALID")
        self.assertEqual([(r["code"], r["count"]) for r in v["reasons"]], [("counters_mismatch", 2)])
        # Every file parsed completely, so the numbers are still reported.
        self.assertEqual(v["counts"]["frames_answered"], 200)

    def test_run_and_runner_must_describe_one_attempt(self):
        sc = bf._honest("other_attempt", runner={"attempt_id": "someone-else-2-20260101T000000Z-ffffff"})
        with tempfile.TemporaryDirectory(prefix="stt-golden-5-") as tmp:
            v = g.judge(sc.build(tmp), SLO)
        self.assertEqual((v["verdict"], [r["code"] for r in v["reasons"]]), ("INVALID", ["counters_mismatch"]))
        sc = bf._honest("bad_timeline", run={"plan": {"send_end_us": 4_000_001}})
        with tempfile.TemporaryDirectory(prefix="stt-golden-6-") as tmp:
            v = g.judge(sc.build(tmp), SLO)
        self.assertEqual((v["verdict"], [r["code"] for r in v["reasons"]]), ("INVALID", ["counters_mismatch"]))

    def test_a_response_past_the_last_attempted_frame_is_not_stub_checked(self):
        # unattempted_frames: session 1 attempted 190 frames. Make its last
        # response claim 146..=195 with deliberately wrong values.
        sc = bf.unattempted_frames()
        sc.label = "past_last_attempt"
        last = sc.sessions[1].resp(146)
        last.newest = 195
        last.fields = {"checksum": 1, "transcript": "nope", "cpu_passes": 9}
        with tempfile.TemporaryDirectory(prefix="stt-golden-7-") as tmp:
            v = g.judge(sc.build(tmp), SLO)
        self.assertEqual({r["code"] for r in v["reasons"]}, {"unattempted_frames", "unsent_frame"})

    def test_witness_block(self):
        w = RESULTS["honest_seeded"][1]["witness"]
        self.assertEqual((w["present"], w["requests"], w["matched_partials"], w["unmatched_partials"],
                          w["overlapping_pairs"], w["overflow"]), (True, 12, 6, 0, 0, 0))
        self.assertEqual(RESULTS["concurrent_inference"][1]["witness"]["overlapping_pairs"], 1)
        self.assertEqual(RESULTS["skip_inference"][1]["witness"]["unmatched_partials"], 4)
        self.assertEqual(RESULTS["ledger_overflow"][1]["witness"]["overflow"], 3)
        self.assertFalse(RESULTS["ledger_missing"][1]["witness"]["present"])
        self.assertEqual(RESULTS["ref_error"][1]["witness"]["abandoned"], 1)

    def test_expected_json_matches_and_manifests_are_sealed(self):
        for name, (attempt_dir, verdict) in RESULTS.items():
            with open(os.path.join(os.path.dirname(attempt_dir), "expected.json")) as fh:
                expected = json.load(fh)
            self.assertEqual(expected["verdict"], verdict["verdict"])
            self.assertEqual(expected["reason_codes"], sorted(r["code"] for r in verdict["reasons"]))
            self.assertEqual(expected["attempt_dir"], os.path.basename(attempt_dir))
            self.assertTrue(expected["intent"])
            manifest_path = os.path.join(attempt_dir, "RUN_MANIFEST.json")
            if name in ("no_run_manifest", "hash_mismatch"):
                continue
            with open(manifest_path) as fh:
                files = json.load(fh)["files"]
            self.assertEqual(sorted(files), sorted(set(os.listdir(attempt_dir)) - {"RUN_MANIFEST.json"}))
            for fname, entry in files.items():
                with open(os.path.join(attempt_dir, fname), "rb") as fh:
                    data = fh.read()
                self.assertEqual(entry["sha256"], hashlib.sha256(data).hexdigest())
                self.assertEqual(entry["bytes"], len(data))

    def test_section_8_experience(self):
        # Contract 8, both variants. Each session's responses cover 1..=45,
        # 46..=95, 96..=145, 146..=195; each is received 100 000 us after its
        # newest frame's tick; first_tick is 100 000.
        #
        # frames_per_partial: the measured partials are 46..=95 and 96..=145,
        #   50 frames each -> p50 = p10 = min = 50.
        # inter_partial_ms: the two measured responses of a session are
        #   received (145 - 95) x 20 000 us apart = 1000.000 ms; one gap per
        #   session, which is also that session's longest.
        # first_partial_ms: the first response (1..=45) is received at
        #   sched(45) + 100 000 = 100 000 + 44 x 20 000 + 100 000 = 1 080 000;
        #   minus first_tick 100 000 = 980 000 us = 980.000 ms, both sessions.
        # connect_ms: the builder writes connect_start 100 + sid and
        #   connect_end 5 000 + sid -> 4.900 ms.
        # gateway_added_ms: the builder's ledger record arrives 98 ms before
        #   the receive time and takes 80 ms (d_done_us), so newest latency
        #   100 ms - 80 ms = 20.000 ms for every matched measured partial.
        # bad_session_rate: honest variant, no failed session, no partial
        #   above 350 ms, nothing errored or lost -> 0 / 2 = 0. Error variant:
        #   session 1's measured frames 96..=145 are errored -> 1 / 2 = 0.5.
        three = {"p50": 1000.0, "p99": 1000.0, "max": 1000.0}
        for name, bad in (("ref_honest", 0.0), ("ref_error", 0.5)):
            x = RESULTS[name][1]["experience"]
            self.assertEqual(x["frames_per_partial"], {"p50": 50, "p10": 50, "min": 50}, name)
            self.assertEqual(x["inter_partial_ms"], three, name)
            self.assertEqual(x["max_gap_ms_per_session"], three, name)
            self.assertEqual(x["first_partial_ms"], {"p50": 980.0, "p99": 980.0, "max": 980.0}, name)
            self.assertEqual(x["connect_ms"], {"p50": 4.9, "p99": 4.9, "max": 4.9}, name)
            self.assertEqual(x["gateway_added_ms"],
                             {"p50": 20.0, "p95": 20.0, "p99": 20.0, "p999": 20.0, "max": 20.0}, name)
            self.assertEqual(x["bad_session_rate"], bad, name)
            self.assertEqual(sorted(x), ["bad_session_rate", "connect_ms", "first_partial_ms",
                                         "frames_per_partial", "gateway_added_ms",
                                         "inter_partial_ms", "max_gap_ms_per_session"])
        text = g.dumps_verdict(RESULTS["ref_error"][1])
        self.assertIn('"bad_session_rate":0.500000000', text)
        self.assertIn('"frames_per_partial":{"min":50,"p10":50,"p50":50}', text)
        self.assertIn('"inter_partial_ms":{"max":1000.000,"p50":1000.000,"p99":1000.000}', text)
        # Without a ledger there is nothing to subtract.
        self.assertIsNone(RESULTS["ledger_missing"][1]["experience"]["gateway_added_ms"])
        self.assertEqual(RESULTS["ledger_missing"][1]["experience"]["frames_per_partial"]["p50"], 50)

    def test_bad_sessions(self):
        rate = lambda name: RESULTS[name][1]["experience"]["bad_session_rate"]  # noqa: E731
        self.assertEqual(rate("slow_p95"), 0.5)  # session 1 has one partial at 360 ms > 350
        self.assertEqual(rate("slow_p50"), 0.0)  # 210 ms fails the p50 gate but is not "bad"
        self.assertEqual(rate("terminal_silence"), 0.5)  # session 1 lost frames 71..=145
        self.assertAlmostEqual(rate("one_failed_session"), 1 / 3, places=12)  # the failed one
        self.assertEqual(rate("zero_admitted"), 1.0)
        self.assertEqual(rate("skip_inference"), 0.0)  # wrong answers are not this metric
        # 7.7: any measured frame answered later than gates.frame_p95_ms.
        self.assertEqual(rate("big_batches"), 1.0)  # frame 46 of both sessions waits 2080 ms
        self.assertEqual(rate("starved_sessions"), 0.3)  # the 6 starved of 20
        self.assertEqual(rate("cadence_stretch"), 0.0)  # worst frame 1620 ms <= 1650
        # 7.7: admission failures (late or never started) are failed sessions.
        self.assertEqual(rate("late_start"), 0.5)
        self.assertEqual(rate("ok_never_started"), 0.5)
        self.assertEqual(rate("close_in_drain"), 0.0)
        self.assertEqual(rate("close_in_drain_1011"), 0.5)
        self.assertAlmostEqual(rate("inbound_overflow"), 1 / 3, places=12)

    def test_cadence_gate(self):
        fast = RESULTS["fast_flush"][1]
        self.assertEqual(fast["experience"]["frames_per_partial"], {"p50": 10, "p10": 10, "min": 10})
        # ten measured responses per session, 200 ms apart
        self.assertEqual(fast["experience"]["inter_partial_ms"], {"p50": 200.0, "p99": 200.0, "max": 200.0})
        self.assertTrue(all(gt["pass"] for gt in fast["gates"]))
        self.assertEqual([(r["class"], r["code"], r["count"]) for r in fast["reasons"]],
                         [("fail", "flush_cadence", 1)])
        self.assertEqual(fast["witness"]["matched_partials"], 20)
        big = RESULTS["big_batches"][1]
        self.assertEqual(big["experience"]["frames_per_partial"], {"p50": 100, "p10": 100, "min": 100})
        # With the oldest-frame and frame gates out of the way nothing else objects to 100-frame batches.
        with open(SLO) as fh:
            slo = json.load(fh)
        slo["gates"].update(oldest_p50_ms=2500.0, oldest_p95_ms=2500.0, frame_p95_ms=2500.0)
        with tempfile.TemporaryDirectory(prefix="stt-golden-10-") as tmp:
            loose = os.path.join(tmp, "slo.json")
            with open(loose, "w") as fh:
                json.dump(slo, fh)
            v = g.judge(RESULTS["big_batches"][0], loose)
            self.assertEqual((v["verdict"], v["reasons"]), ("PASS", []))
            # The threshold is the SLO's: at 11 the 200 ms flush passes, at 51 the honest one fails.
            slo["cadence"]["min_median_frames"] = 10
            with open(loose, "w") as fh:
                json.dump(slo, fh)
            self.assertEqual(g.judge(RESULTS["fast_flush"][0], loose)["verdict"], "PASS")
            slo["cadence"]["min_median_frames"] = 51
            with open(loose, "w") as fh:
                json.dump(slo, fh)
            v = g.judge(RESULTS["backpressure_lag"][0], loose)
            self.assertEqual([r["code"] for r in v["reasons"]], ["flush_cadence"])
        # The median, not the minimum: terminal_silence has measured partials of 50, 50 and 25.
        quiet = RESULTS["terminal_silence"][1]["experience"]["frames_per_partial"]
        self.assertEqual(quiet, {"p50": 50, "p10": 25, "min": 25})

    def test_a_response_claiming_more_than_30000_frames_is_malformed(self):
        for kind in ("partial", "error"):
            sc = bf._honest("huge_%s" % kind)
            sess = sc.sessions[0]
            if kind == "partial":
                obj = g.partial_fields(bf.SEED, bf.SECRET, 0, 46, 95)
            else:
                obj = g.error_fields(46, 95)
            obj["newest_frame_seq"] = 46 + 30_000  # 30 001 frames
            raw = json.dumps(obj).encode()
            sess.responses.insert(2, g.Resp("text", recv_us=sess.sched(95) + 150_000, raw=raw))
            with tempfile.TemporaryDirectory(prefix="stt-golden-11-") as tmp:
                v = g.judge(sc.build(tmp), SLO)
            # Not a response: it breaks no tiling, covers nothing, counts nowhere.
            self.assertEqual([(r["code"], r["count"]) for r in v["reasons"]], [("malformed_message", 1)], kind)
            self.assertEqual(v["counts"]["responses_measured"], 4, kind)
            self.assertEqual(v["counts"]["frames_errored"], 0, kind)

    def test_loadgen_log_is_verified_when_listed_but_not_required(self):
        sc = bf._honest("listed_log")
        with tempfile.TemporaryDirectory(prefix="stt-golden-12-") as tmp:
            attempt_dir = sc.build(tmp)
            self.assertEqual(g.judge(attempt_dir, SLO)["verdict"], "PASS")
            with open(os.path.join(attempt_dir, "loadgen.log"), "ab") as fh:
                fh.write(b"edited after sealing\n")
            v = g.judge(attempt_dir, SLO)
            self.assertEqual([r["code"] for r in v["reasons"]], ["manifest_mismatch"])
            os.remove(os.path.join(attempt_dir, "loadgen.log"))
            path = os.path.join(attempt_dir, "RUN_MANIFEST.json")
            with open(path) as fh:
                manifest = json.load(fh)
            del manifest["files"]["loadgen.log"]
            with open(path, "w") as fh:
                json.dump(manifest, fh)
            v = g.judge(attempt_dir, SLO)
            self.assertEqual((v["verdict"], v["reasons"]), ("PASS", []))

    def test_witness_tolerances(self):
        def codes(scenario, slo=SLO):
            with tempfile.TemporaryDirectory(prefix="stt-golden-13-") as tmp:
                return [r["code"] for r in g.judge(scenario.build(tmp), slo)["reasons"]]

        self.assertEqual(RESULTS["witness_clock_skew"][1]["witness"]["matched_partials"], 4)
        self.assertEqual(RESULTS["witness_late_done"][1]["witness"]["unmatched_partials"], 1)
        self.assertEqual(RESULTS["abandoned_then_next"][1]["witness"]["overlapping_pairs"], 0)
        self.assertEqual(RESULTS["abandoned_then_next"][1]["witness"]["abandoned"], 1)
        # The hedged duplicate overlaps its twin by 75 ms: still caught.
        self.assertEqual(RESULTS["concurrent_inference"][1]["witness"]["overlapping_pairs"], 1)
        # Clock: done = recv + 1000 us matches, + 1001 does not (arrive is recv - 98 000).
        for d_done, want in ((99_000, []), (99_001, ["witness_unmatched"])):
            sc = bf._stretch("clock_edge", d_done)
            self.assertEqual(codes(sc), want, d_done)
        # Overlap: session 0's request for 146..=195 arriving 5 000 us before the
        # one for 96..=145 is done is tolerated, 5 001 is not.
        for into, want in ((5_000, []), (5_001, ["witness_overlap"])):
            sc = bf._honest("overlap_edge")
            fingerprint = g.range_fingerprint(bf.SEED, 0, 146, 195)

            def edit(records, into=into, fingerprint=fingerprint):
                (record,) = [r for r in records if r["fingerprint"] == fingerprint]
                record["arrive_t_us"] -= 1_000_000 - 80_000 + into

            sc.ledger_edit = edit
            self.assertEqual(codes(sc), want, into)
        # An SLO file without the block uses the defaults (1000, 5000); zeros restore the strict rule.
        with open(SLO) as fh:
            slo = json.load(fh)
        with tempfile.TemporaryDirectory(prefix="stt-golden-14-") as tmp:
            path = os.path.join(tmp, "slo.json")
            del slo["witness"]
            with open(path, "w") as fh:
                json.dump(slo, fh)
            self.assertEqual(codes(bf.witness_clock_skew(), path), [])
            self.assertEqual(codes(bf.abandoned_then_next(), path), ["gate_error_rate"])
            slo["witness"] = {"clock_tolerance_us": 0, "overlap_tolerance_us": 0}
            with open(path, "w") as fh:
                json.dump(slo, fh)
            self.assertEqual(codes(bf.witness_clock_skew(), path), ["witness_unmatched"])
            self.assertEqual(codes(bf.abandoned_then_next(), path), ["gate_error_rate", "witness_overlap"])

    # ---- contract 7.7 ----------------------------------------------------

    def judged(self, scenario, slo=SLO):
        with tempfile.TemporaryDirectory(prefix="stt-golden-77-") as tmp:
            return g.judge(scenario.build(tmp), slo)

    def codes(self, scenario, slo=SLO):
        return [r["code"] for r in self.judged(scenario, slo)["reasons"]]

    def test_starved_sessions_fail_only_the_frame_gate(self):
        v = RESULTS["starved_sessions"][1]
        self.assertEqual([(r["class"], r["code"], r["count"]) for r in v["reasons"]],
                         [("fail", "gate_frame_p95", 1)])
        gates = {gt["name"]: gt for gt in v["gates"]}
        self.assertEqual([name for name, gt in gates.items() if not gt["pass"]], ["frame_p95_ms"])
        self.assertEqual(gates["frame_p95_ms"]["threshold"], 1650.0)
        # The giant partial's first measured frame (46) waited 100 + 499 x 20 ms.
        self.assertEqual(v["latency_ms"]["per_frame"]["max"], 10_080.0)
        self.assertEqual(v["latency_ms"]["per_response"]["oldest"]["max"], 10_080.0)
        self.assertEqual(v["latency_ms"]["per_response"]["oldest"]["p95"], 1080.0)
        self.assertEqual(v["witness"]["matched_partials"], 146)
        self.assertEqual(v["witness"]["unmatched_partials"], 0)
        self.assertIn('"name":"frame_p95_ms","pass":false,"threshold":1650.000,"value":8420.000',
                      g.dumps_verdict(v))
        # An SLO file without the key uses the contract's default, 1650.
        with open(SLO) as fh:
            slo = json.load(fh)
        del slo["gates"]["frame_p95_ms"]
        with tempfile.TemporaryDirectory(prefix="stt-golden-15-") as tmp:
            path = os.path.join(tmp, "slo.json")
            with open(path, "w") as fh:
                json.dump(slo, fh)
            again = g.judge(RESULTS["starved_sessions"][0], path)
            self.assertEqual([r["code"] for r in again["reasons"]], ["gate_frame_p95"])
            self.assertEqual(again["experience"]["bad_session_rate"], 0.3)
            # The threshold is the SLO's: at 8420 the gate passes, and nothing else objects.
            slo["gates"]["frame_p95_ms"] = 8420
            with open(path, "w") as fh:
                json.dump(slo, fh)
            again = g.judge(RESULTS["starved_sessions"][0], path)
            self.assertEqual((again["verdict"], again["reasons"]), ("PASS", []))
            self.assertEqual(again["experience"]["bad_session_rate"], 0.3)  # 10 080 > 8420

    def test_late_start_is_judged_to_the_microsecond(self):
        def late(first_tick):
            plan = bf._plan(2)
            sessions = [g.Session(plan), g.Session(plan, first_tick_us=first_tick)]
            return g.Scenario("late_edge", plan, sessions, seed=bf.SEED, secret=bf.SECRET)

        # measure_start is 1 000 000: a first tick exactly there is in time.
        v = self.judged(late(1_000_000))
        self.assertEqual((v["verdict"], v["counts"]["ok_sessions"]), ("PASS", 2))
        v = self.judged(late(1_000_001))
        self.assertEqual([r["code"] for r in v["reasons"]], ["gate_error_rate"])
        self.assertEqual((v["counts"]["ok_sessions"], v["counts"]["admission_failures"]), (1, 1))
        # A late session that also failed is a session failure. First tick
        # 1.5 s: second 0 began without it; dead at 2.5 s: second 1 ended
        # after it. Two unserved opportunities of four (7.3, slo v2.4).
        plan = bf._plan(2)
        dead = g.Session(plan, first_tick_us=1_500_000, outcome="ws_error", error="reset",
                         died_at_us=2_500_000)
        v = self.judged(g.Scenario("late_dead", plan, [g.Session(plan), dead], seed=bf.SEED,
                                   secret=bf.SECRET))
        self.assertEqual((v["counts"]["admission_failures"], v["counts"]["session_failures"]), (0, 1))
        self.assertEqual(v["counts"]["unserved_opportunities"], 2)
        self.assertEqual({gt["name"]: gt["value"] for gt in v["gates"]}["error_rate"], 0.5)

    def test_server_close_is_benign_only_with_1000_after_send_end(self):
        def closed(code, at_us, outcome="closed_by_server"):
            sc = bf._honest("close_edge")
            sess = sc.sessions[1]
            if at_us < sess.sched(195) + 100_000:
                # The unmeasured tail 146..=195 would be answered at 4.08 s,
                # after this end: nothing is received after end_us (7.7).
                sess.responses.pop()
            if code is not None:
                sess.responses.append(g.Resp("close", recv_us=at_us - 100, close_code=code))
            sess.outcome, sess.error, sess.died_at_us = outcome, "closed", at_us
            return sc

        send_end = bf._plan(2).send_end_us
        self.assertEqual(self.codes(closed(1000, send_end)), [])  # end_us == send_end
        for code, at_us in ((1000, send_end - 1), (1005, send_end + 5), (1001, send_end + 5),
                            (None, send_end + 5)):
            v = self.judged(closed(code, at_us))
            self.assertEqual([r["code"] for r in v["reasons"]], ["gate_error_rate"], (code, at_us))
            self.assertEqual(v["counts"]["session_failures"], 1, (code, at_us))
            # Fully answered: nothing lost or unoffered either way.
            self.assertEqual(v["counts"]["frames_answered"], 200, (code, at_us))
        # Only a server close: any other outcome with the same evidence failed.
        self.assertEqual(self.codes(closed(1000, send_end + 5, "close_grace_timeout")), ["gate_error_rate"])

    def test_a_failed_session_that_outlived_send_end_loses_its_unanswered_frames(self):
        # 7.5 "alive" through end_us >= send_end.
        def silent(end_us):
            sc = bf._honest("outlived")
            sess = sc.sessions[0]
            sess.responses = sess.responses[:2]  # 1..=45, 46..=95, then nothing
            sess.outcome, sess.error, sess.died_at_us = "close_grace_timeout", "no close", end_us
            return sc

        send_end = bf._plan(2).send_end_us
        v = self.judged(silent(send_end))
        self.assertEqual({r["code"]: r["count"] for r in v["reasons"]},
                         {"gate_error_rate": 1, "lost_audio": 50})
        self.assertEqual((v["counts"]["frames_lost"], v["counts"]["frames_unoffered"]), (50, 0))
        v = self.judged(silent(send_end - 1))
        self.assertEqual([r["code"] for r in v["reasons"]], ["gate_error_rate"])
        self.assertEqual((v["counts"]["frames_lost"], v["counts"]["frames_unoffered"]), (0, 50))

    def test_witness_lower_bound(self):
        early = RESULTS["early_inference"][1]
        self.assertEqual([(r["code"], r["count"]) for r in early["reasons"]], [("witness_unmatched", 2)])
        self.assertEqual((early["witness"]["matched_partials"], early["witness"]["unmatched_partials"],
                          early["witness"]["overlapping_pairs"]), (2, 2, 0))

        # arrive >= attempt(newest) - clock_tolerance_us (1000), to the microsecond.
        def arriving(before_attempt_us):
            sc = bf._honest("arrive_edge")
            fingerprint = g.range_fingerprint(bf.SEED, 0, 46, 95)

            def edit(records):
                (record,) = [r for r in records if r["fingerprint"] == fingerprint]
                record["arrive_t_us"] = sc.sessions[0].frames[94][0] - before_attempt_us

            sc.ledger_edit = edit
            return sc

        # (The ledger stores whole microseconds on its own epoch, which rounds
        # the arrival down by under 1 us, so the last value inside is 999.)
        self.assertEqual(self.codes(arriving(0)), [])
        self.assertEqual(self.codes(arriving(999)), [])
        self.assertEqual(self.codes(arriving(1_001)), ["witness_unmatched"])
        # It is the ATTEMPT time, not the schedule: frame 95 sent 3 ms late,
        # with a request that arrived 1 ms after its tick.
        sc = arriving(2_000)
        at = sc.sessions[0].sched(95) + 3_000
        sc.sessions[0].frames[94] = [at, at + 50, 1]
        self.assertEqual(self.codes(sc), ["witness_unmatched"])

    def test_plan_must_be_whole_seconds(self):
        for kw in ({"measure_us": 2_500_000}, {"warmup_us": 1_500_000}, {"measure_us": 1}):
            plan = g.Plan(2, **kw)
            sc = g.Scenario("fraction", plan, [g.Session(plan), g.Session(plan)], seed=bf.SEED,
                            secret=bf.SECRET)
            v = self.judged(sc)
            self.assertEqual((v["verdict"], [r["code"] for r in v["reasons"]], v["counts"]),
                             ("INVALID", ["counters_mismatch"], None), kw)
        # ramp, spread, margin and drain are free.
        plan = g.Plan(2, margin_us=1_300_000, drain_us=700_000)
        sc = g.Scenario("free", plan, [g.Session(plan), g.Session(plan)], seed=bf.SEED, secret=bf.SECRET)
        self.assertEqual(self.judged(sc)["verdict"], "PASS")

    def test_zero_secret_and_duplicate_ledger_keep_their_numbers(self):
        zero = RESULTS["zero_secret"][1]
        self.assertEqual([(r["class"], r["code"], r["count"]) for r in zero["reasons"]],
                         [("invalid", "counters_mismatch", 1)])
        self.assertEqual(zero["witness"]["matched_partials"], 4)
        self.assertTrue(all(gt["pass"] for gt in zero["gates"]))
        self.assertEqual(self.codes(bf._honest("secret_one", secret=1)), [])
        dup = RESULTS["duplicate_ledger"][1]
        self.assertEqual([(r["code"], r["count"]) for r in dup["reasons"]], [("counters_mismatch", 1)])
        self.assertFalse(dup["witness"]["present"])
        self.assertIsNone(dup["witness"]["requests"])
        self.assertIsNone(dup["experience"]["gateway_added_ms"])
        # Two different ledgers are fine (honest_seeded has two replicas).
        self.assertEqual(RESULTS["honest_seeded"][1]["witness"]["requests"], 12)

    def test_loadgen_incomplete(self):
        v = RESULTS["loadgen_incomplete"][1]
        # Both signs: "completed": false and no LOADGEN_MANIFEST.json.
        self.assertEqual([(r["class"], r["code"], r["count"]) for r in v["reasons"]],
                         [("invalid", "loadgen_incomplete", 2)])
        self.assertFalse(os.path.exists(os.path.join(RESULTS["loadgen_incomplete"][0],
                                                     "LOADGEN_MANIFEST.json")))
        # Either sign alone.
        self.assertEqual(self.codes(bf._honest("flag_only", run={"completed": False})),
                         ["loadgen_incomplete"])
        sc = bf._honest("manifest_only", interrupted=True, run={"completed": True})
        self.assertEqual(self.codes(sc), ["loadgen_incomplete"])
        # A manifest the runner sealed and that then went missing is also a mismatch.
        sc = bf._honest("manifest_removed",
                        tamper=lambda d: os.remove(os.path.join(d, "LOADGEN_MANIFEST.json")))
        self.assertEqual(self.codes(sc), ["loadgen_incomplete", "manifest_mismatch"])
        # A run.json without the key is complete: removing it after sealing is
        # a manifest mismatch and nothing more.
        def drop_key(attempt_dir):
            path = os.path.join(attempt_dir, "run.json")
            with open(path) as fh:
                run = json.load(fh)
            del run["completed"]
            with open(path, "w") as fh:
                json.dump(run, fh)

        self.assertEqual(self.codes(bf._honest("no_key", tamper=drop_key)), ["manifest_mismatch"])
        # A value that is not a boolean is not a run.json this judge knows.
        self.assertEqual(self.codes(bf._honest("not_bool", run={"completed": "no"})),
                         ["format_unknown"])

    def test_internal_consistency_counts_each_kind_once_per_session(self):
        def count(name):
            (r,) = [r for r in RESULTS[name][1]["reasons"] if r["code"] == "counters_mismatch"]
            return (r["class"], r["count"])

        self.assertEqual(count("runner_key_misspelled"), ("invalid", 1))
        self.assertEqual(count("runner_unknown_key"), ("invalid", 1))
        self.assertEqual(count("first_tick_shifted"), ("invalid", 2))  # both sessions
        # done < attempt, frame 101 before frame 100, after send_end + drain
        self.assertEqual(count("frame_time_travel"), ("invalid", 3))
        self.assertEqual(count("frame_done_before_attempt"), ("invalid", 1))
        self.assertEqual(count("attempt_after_drain"), ("invalid", 1))
        self.assertEqual(count("inbound_out_of_order"), ("invalid", 1))
        self.assertEqual(count("inbound_after_end"), ("invalid", 1))
        # What the shifted first tick used to buy: every latency 60 ms better.
        gates = {gt["name"]: gt["value"] for gt in RESULTS["first_tick_shifted"][1]["gates"]}
        self.assertEqual(gates["newest_p50_ms"], 40.0)

    def test_internal_consistency_boundaries(self):
        def frames(edit, drop_tail=False):
            sc = bf._honest("consistency_edge")
            if drop_tail:
                sc.sessions[0].responses.pop()
            edit(sc.sessions[0])
            return self.codes(sc)

        def set_frame(index, attempt, done):
            def edit(sess):
                sess.frames[index][:2] = [attempt, done]
            return edit

        at = bf._plan(2).sched(100_000, 100)  # frame 100 of session 0
        self.assertEqual(frames(set_frame(99, at, at)), [])  # done == attempt
        self.assertEqual(frames(set_frame(99, at, at - 1)), ["counters_mismatch"])
        self.assertEqual(frames(set_frame(99, at - 1, at + 50)), ["counters_mismatch"])  # early
        # Late is what real timers do; equal attempts are a catch-up burst.
        self.assertEqual(frames(set_frame(99, at + 20_000, at + 20_050)), [])
        self.assertEqual(frames(set_frame(99, at + 20_001, at + 20_051)), ["counters_mismatch"])
        self.assertEqual(frames(set_frame(194, 5_000_000, 5_000_050), drop_tail=True), [])
        self.assertEqual(frames(set_frame(194, 5_000_001, 5_000_051), drop_tail=True),
                         ["counters_mismatch"])

        def ends(end_us):
            def edit(sess):
                sess.end_us = end_us
            return edit

        self.assertEqual(frames(ends(4_080_000)), [])  # the last response arrives at 4.08 s
        self.assertEqual(frames(ends(4_079_999)), ["counters_mismatch"])

        def same_recv(sess):
            sess.responses[2].recv_us = sess.sched(195) + 100_000  # equal to the next one

        self.assertNotIn("counters_mismatch", frames(same_recv))

    def test_runner_keys(self):
        for extra, want in (
            ({"local": {"anything": [1, {"at": "all"}]}}, []),
            ({"local": "opaque"}, []),
            ({"extra": 1}, ["counters_mismatch"]),
            ({"node": {"local": {}}}, ["counters_mismatch"]),
            ({"loadgen": {"signal": 9}}, ["counters_mismatch"]),
        ):
            self.assertEqual(self.codes(bf._honest("runner_keys", runner=extra)), want, extra)
        self.assertEqual(
            g._runner_key_defects({"format": "stt-runner/1", "node": {"nome": 1, "foreign_pods": []},
                                   "inference": 5}),
            ["missing attempt_id", "missing expected", "missing gateway", "missing label",
             "missing loadgen", "missing node.name", "missing run_secret", "missing shape",
             "missing workload_seed", "unknown node.nome"],
        )

    def test_slo_with_unknown_keys_is_rejected(self):
        with open(SLO) as fh:
            good = json.load(fh)
        cases = [
            ("top", lambda s: s.update(gate={})),
            ("gates", lambda s: s["gates"].update(newest_p59_ms=1.0)),
            ("harness", lambda s: s["harness"].update(lag_p99_ms=1.0)),
            ("expected", lambda s: s["expected"].update(flush_ms=1)),
            ("cadence", lambda s: s["cadence"].update(max_median_frames=60)),
            ("experience", lambda s: s["experience"].update(bad_ms=1.0)),
            ("witness", lambda s: s["witness"].update(tolerance_us=1)),
            ("comment in a section", lambda s: s["gates"].update(_comment="x")),
        ]
        with tempfile.TemporaryDirectory(prefix="stt-golden-16-") as tmp:
            path = os.path.join(tmp, "slo.json")
            for label, mutate in cases:
                slo = json.loads(json.dumps(good))
                mutate(slo)
                with open(path, "w") as fh:
                    json.dump(slo, fh)
                with self.assertRaises(g.SloError, msg=label):
                    g.judge(RESULTS["honest_seeded"][0], path)
                # The CLI exits 2 and writes no verdict.
                out = os.path.join(tmp, "verdict.json")
                self.assertEqual(g.main([RESULTS["honest_seeded"][0], "--slo", path, "--out", out]), 2)
                self.assertFalse(os.path.exists(out), label)
            with open(path, "w") as fh:
                fh.write('{"version":"v","version":"w","gates":{}}')
            with self.assertRaises(g.SloError):
                g.judge(RESULTS["honest_seeded"][0], path)
        # The shipped file is accepted as it is, `_comment` included.
        with open(SLO, "rb") as fh:
            self.assertEqual(g.load_slo(fh.read())["version"], "v2.4")

    def test_judging_twice_is_byte_identical(self):
        for name, (attempt_dir, verdict) in RESULTS.items():
            first = g.dumps_verdict(verdict)
            second = g.dumps_verdict(g.judge(attempt_dir, SLO))
            self.assertEqual(first, second, name)
            json.loads(first)

    def test_rebuild_is_byte_identical(self):
        with tempfile.TemporaryDirectory(prefix="stt-golden-2-") as other:
            again = bf.build_all(other, SLO, only={"honest_seeded", "ref_error"})
            for name, (attempt_dir, _verdict) in again.items():
                for fname in sorted(os.listdir(attempt_dir)):
                    with open(os.path.join(attempt_dir, fname), "rb") as a, open(
                        os.path.join(RESULTS[name][0], fname), "rb"
                    ) as b:
                        self.assertEqual(a.read(), b.read(), (name, fname))

    def test_verdict_formatting(self):
        text = g.dumps_verdict(RESULTS["one_failed_session"][1])
        self.assertIn('"name":"error_rate","pass":false,"threshold":0.000010000,"value":0.166666667', text)
        self.assertIn('"threshold":200.000,"value":100.000', text)
        self.assertTrue(text.endswith("}\n"))
        self.assertEqual(list(json.loads(text)), sorted(json.loads(text)))


if __name__ == "__main__":
    unittest.main(verbosity=1)
