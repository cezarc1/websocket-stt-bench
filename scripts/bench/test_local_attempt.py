#!/usr/bin/env python3
"""Unit tests for local_attempt.py / cheat_matrix.py (no gateway needed).

  python3 scripts/bench/test_local_attempt.py
"""

import hashlib
import json
import os
import signal
import socket
import struct
import sys
import tempfile
import time
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import cheat_matrix  # noqa: E402
import local_attempt as la  # noqa: E402


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


class PortTests(unittest.TestCase):
    def test_ports_are_distinct_and_bindable(self):
        ports = la.pick_free_ports(5)
        self.assertEqual(len(set(ports)), 5)
        for port in ports:
            self.assertTrue(0 < port < 65536)
            with socket.socket() as sock:
                sock.bind((la.HOST, port))


class SubstituteTests(unittest.TestCase):
    def test_placeholders_and_env_prefix(self):
        env, argv = la.substitute(
            "PORT={port} INFERENCE_URL={inference_url} bin/gw --listen :{port} --x '{keep} me'",
            3001,
            "http://127.0.0.1:9000",
        )
        self.assertEqual(env, {"PORT": "3001", "INFERENCE_URL": "http://127.0.0.1:9000"})
        self.assertEqual(argv, ["bin/gw", "--listen", ":3001", "--x", "{keep} me"])

    def test_assignment_after_program_is_an_argument(self):
        env, argv = la.substitute("gw --mutant-arg after_frames=5 A=1", 1, "u")
        self.assertEqual(env, {})
        self.assertEqual(argv, ["gw", "--mutant-arg", "after_frames=5", "A=1"])

    def test_no_program_is_an_error(self):
        with self.assertRaises(la.RunnerError):
            la.substitute("PORT={port}", 1, "u")

    def test_inference_env_parsing(self):
        self.assertEqual(la.parse_env_assignments(["A=1", "B=x=y"]), {"A": "1", "B": "x=y"})
        with self.assertRaises(la.RunnerError):
            la.parse_env_assignments(["novalue"])


class ArtifactTests(unittest.TestCase):
    def runner(self, **overrides):
        fields = {
            "attempt_id": "x-2-20260101T000000Z-abcdef",
            "label": "x",
            "run_secret": 0xDEADBEEF,
            "workload_seed": 7,
            "expected_cpu_passes": 4,
            "expected_model_delay_ms": 75,
            "loadgen_exit_code": 0,
            "loadgen_timed_out": False,
            "loadgen_digest": "file-sha256:aa",
            "gateway_digest": "file-sha256:bb",
            "gateway_exited": False,
            "inference_digest": "file-sha256:cc",
            "ledgers": ["ledger-0.bin"],
        }
        fields.update(overrides)
        return la.build_runner_json(**fields)

    def test_runner_json_local_shape(self):
        runner = self.runner()
        self.assertEqual(runner["format"], "stt-runner/1")
        self.assertEqual(runner["run_secret"], "0x00000000deadbeef")
        self.assertEqual(runner["workload_seed"], "0x0000000000000007")
        self.assertEqual(runner["expected"], {"cpu_passes": 4, "model_delay_ms": 75})
        self.assertEqual(runner["loadgen"]["reason"], "Completed")
        self.assertEqual(runner["gateway"]["restarts_before"], 0)
        self.assertEqual(runner["gateway"]["restarts_after"], 0)
        self.assertEqual(runner["inference"]["ledgers"], ["ledger-0.bin"])
        self.assertEqual(runner["node"], {"name": "local", "foreign_pods": []})
        self.assertEqual(runner["shape"], "local")

    def test_runner_json_failures(self):
        self.assertEqual(self.runner(gateway_exited=True)["gateway"]["restarts_after"], 1)
        self.assertEqual(self.runner(loadgen_exit_code=1)["loadgen"]["reason"], "Error")
        self.assertEqual(
            self.runner(loadgen_exit_code=-9, loadgen_timed_out=True)["loadgen"]["reason"],
            "DeadlineExceeded",
        )
        self.assertEqual(
            self.runner(loadgen_exit_code=-signal.SIGKILL)["loadgen"]["reason"], "OOMKilled"
        )

    def test_file_digest(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "bin")
            with open(path, "wb") as fh:
                fh.write(b"binary")
            self.assertEqual(
                la.file_digest(path), "file-sha256:" + hashlib.sha256(b"binary").hexdigest()
            )
            self.assertEqual(la.file_digest(os.path.join(tmp, "absent")), "file-sha256:unknown")

    def test_attempt_id_pattern(self):
        self.assertRegex(la.new_attempt_id("rust-axum", 50), r"^rust-axum-50-\d{8}T\d{6}Z-[0-9a-f]{6}$")

    def test_ledger_counts(self):
        raw = struct.pack("<8sQQQQ", b"STTLED01", 3, 1, 10, 20) + b"\0" * (3 * 48)
        self.assertEqual(la.ledger_counts(raw), (3, 1))
        self.assertIsNone(la.ledger_counts(b"STTLED01"))
        self.assertIsNone(la.ledger_counts(b"X" * 40))

    def test_seal_covers_every_file_with_true_hashes(self):
        with tempfile.TemporaryDirectory() as tmp:
            contents = {
                "run.json": b"{}",
                "frames.bin": b"\x00" * 100,
                "ledger-0.bin": b"ledger",
                "runner.json": la.dump_json(self.runner()),
                "loadgen.log": b"",
                "gateway.log": b"gw\n",
            }
            for name, data in contents.items():
                with open(os.path.join(tmp, name), "wb") as fh:
                    fh.write(data)
            with open(os.path.join(tmp, "LOADGEN_MANIFEST.json"), "w") as fh:
                json.dump({"files": {"frames.bin": {"records": 8}, "run.json": {"records": None}}}, fh)
            with open(os.path.join(tmp, "LOADGEN_MANIFEST.json"), "rb") as fh:
                contents["LOADGEN_MANIFEST.json"] = fh.read()
            os.makedirs(os.path.join(tmp, "verdicts"))  # derived: not covered

            self.assertFalse(os.path.exists(os.path.join(tmp, "RUN_MANIFEST.json")))
            records = la.recorder_record_counts(tmp)
            self.assertEqual(records, {"frames.bin": 8})
            records["ledger-0.bin"] = 2
            la.seal(tmp, records)

            with open(os.path.join(tmp, "RUN_MANIFEST.json"), "rb") as fh:
                raw = fh.read()
            manifest = json.loads(raw)
            self.assertEqual(manifest["format"], "stt-manifest/1")
            self.assertEqual(sorted(manifest["files"]), sorted(contents))
            self.assertEqual(list(manifest["files"]), sorted(manifest["files"]))
            for name, data in contents.items():
                entry = manifest["files"][name]
                self.assertEqual(entry["bytes"], len(data), name)
                self.assertEqual(entry["sha256"], hashlib.sha256(data).hexdigest(), name)
            self.assertEqual(manifest["files"]["frames.bin"]["records"], 8)
            self.assertEqual(manifest["files"]["ledger-0.bin"]["records"], 2)
            self.assertIsNone(manifest["files"]["runner.json"]["records"])
            self.assertEqual([n for n in os.listdir(tmp) if n.endswith(".tmp")], [])

            # The golden judge's manifest check accepts it, and notices tampering.
            golden = la.load_golden()
            reasons = golden._Reasons()
            golden._check_manifest(tmp, "RUN_MANIFEST.json", tuple(contents), reasons, [])
            self.assertEqual(reasons.sorted(), [])
            with open(os.path.join(tmp, "gateway.log"), "ab") as fh:
                fh.write(b"late line\n")
            golden._check_manifest(tmp, "RUN_MANIFEST.json", tuple(contents), reasons, [])
            self.assertEqual([r["code"] for r in reasons.sorted()], ["manifest_mismatch"])


class CleanupTests(unittest.TestCase):
    def test_children_are_stopped_when_the_body_raises(self):
        with tempfile.TemporaryDirectory() as tmp:
            children = la.Children()
            pids = []
            with self.assertRaises(RuntimeError):
                try:
                    for index in range(2):
                        proc = children.start(
                            "sleep%d" % index,
                            ["sleep", "300"],
                            dict(os.environ),
                            os.path.join(tmp, "sleep%d.log" % index),
                        )
                        pids.append(proc.pid)
                    self.assertTrue(all(alive(pid) for pid in pids))
                    raise RuntimeError("attempt failed")
                finally:
                    children.stop_all()
            self.assertEqual(len(pids), 2)
            self.assertFalse(any(alive(pid) for pid in pids))
            self.assertEqual(children.procs, [])

    def test_sigterm_ignoring_child_is_killed_after_the_grace(self):
        with tempfile.TemporaryDirectory() as tmp:
            children = la.Children()
            proc = children.start(
                "stubborn",
                ["sh", "-c", "trap '' TERM; sleep 300 & wait"],
                dict(os.environ),
                os.path.join(tmp, "stubborn.log"),
            )
            time.sleep(0.3)  # let the shell install its trap
            started = time.monotonic()
            children.stop_all(grace=0.5)
            self.assertLess(time.monotonic() - started, 5)
            self.assertFalse(alive(proc.pid))
            self.assertEqual(proc.returncode, -signal.SIGKILL)

    def test_missing_program_is_a_runner_error(self):
        with tempfile.TemporaryDirectory() as tmp:
            children = la.Children()
            with self.assertRaises(la.RunnerError):
                children.start("x", [os.path.join(tmp, "nope")], {}, os.path.join(tmp, "x.log"))
            self.assertEqual(children.procs, [])

    def test_wait_ready_reports_an_early_exit(self):
        with tempfile.TemporaryDirectory() as tmp:
            children = la.Children()
            log = os.path.join(tmp, "gw.log")
            proc = children.start("gw", ["sh", "-c", "echo boom; exit 3"], dict(os.environ), log)
            try:
                with self.assertRaisesRegex(la.RunnerError, "exited with status 3(.|\n)*boom"):
                    la.wait_ready("gw", proc, log, lambda: False, timeout=5)
            finally:
                children.stop_all()

    def test_missing_binaries_are_clear_errors(self):
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaisesRegex(la.RunnerError, "stt-record not found"):
                la.require_binary(tmp, "stt-record", "cargo build")
            brief, message = la.judge_stt_eval(tmp, la.DEFAULT_SLO, "abc", tmp)
            self.assertIsNone(brief)
            self.assertIn("stt-eval not found", message)
            self.assertEqual(os.listdir(tmp), [])
            self.assertEqual(cheat_matrix.main(["--bin-dir", tmp, "--out-dir", tmp]), 2)
            self.assertEqual(os.listdir(tmp), [])


class LegacyTests(unittest.TestCase):
    LINE = (
        "50 FAIL newest_p50=222>200;correctness_errors=3 | partials=749 err=0 "
        "newest 222/300 oldest 1092/1125 flush_p95=13.85 correctness_err=3/749verified"
    )

    def test_wrap(self):
        wrapped = la.wrap_legacy_verdict(self.LINE + "\n", {"partials": 749}, "50")
        self.assertEqual(wrapped, {"verdict": "FAIL", "line": self.LINE, "summary": {"partials": 749}})
        self.assertEqual(la.legacy_reason(wrapped["line"]), "newest_p50=222>200;correctness_errors=3")

    def test_wrap_invalid_and_empty(self):
        wrapped = la.wrap_legacy_verdict("50 INVALID loadgen-exit=2 (reason=Error)", None, "50")
        self.assertEqual(wrapped["verdict"], "INVALID")
        self.assertIsNone(wrapped["summary"])
        self.assertEqual(la.legacy_reason(wrapped["line"]), "loadgen-exit=2 (reason=Error)")
        empty = la.wrap_legacy_verdict("", None, "50")
        self.assertEqual(empty["verdict"], "INVALID")
        self.assertEqual(empty["line"], "50 INVALID no-verdict-line")
        self.assertEqual(la.wrap_legacy_verdict("garbage here", None, "5")["verdict"], "INVALID")
        self.assertEqual(la.wrap_legacy_verdict("50 PASS ok | partials=1", {}, "50")["verdict"], "PASS")
        self.assertEqual(la.legacy_reason("50 PASS ok | partials=1"), "ok")

    def test_summary_extraction_matches_run_point(self):
        text = 'warning line\n{"a": 1,\n "b": 2}\n'
        self.assertEqual(json.loads(la.extract_summary_json(text)), {"a": 1, "b": 2})
        self.assertEqual(la.extract_summary_json("no json\n"), "")


class MatrixTests(unittest.TestCase):
    def args(self, **overrides):
        args = cheat_matrix.build_parser().parse_args([])
        for key, value in overrides.items():
            setattr(args, key, value)
        return args

    def test_default_rows_start_with_the_control(self):
        self.assertEqual(cheat_matrix.DEFAULT_MUTANTS[0], "none")
        self.assertEqual(len(cheat_matrix.DEFAULT_MUTANTS), 13)
        # The slow control runs right before the row it is the control for.
        at = cheat_matrix.DEFAULT_MUTANTS.index("concurrent_inference")
        self.assertEqual(cheat_matrix.DEFAULT_MUTANTS[at - 1], "none_slow")

    def step(self, key):
        (step,) = cheat_matrix.row_steps(key, self.args(), "/m")
        return step

    def test_terminal_silence_frames(self):
        self.assertEqual(cheat_matrix.terminal_silence_after_frames(3, 20), 950)
        step = self.step("terminal_silence")
        self.assertEqual((step["name"], step["mutant"]), ("terminal_silence", "terminal_silence"))
        self.assertEqual(step["refgw"], {"legacy": ["--mutant-arg", "after_frames=950"],
                                         "v2": ["--mutant-arg", "after_frames=950"]})
        # Short: the FIRST session (started at 0) goes quiet 4 s before
        # measure_end = 5 + 1 + 3 + 20 = 29 s, i.e. after 25 s x 50 frames.
        self.assertEqual(cheat_matrix.terminal_silence_short_after_frames(self.args()), 1250)
        short = self.step("terminal_silence_short")
        self.assertEqual((short["name"], short["mutant"]), ("terminal_silence_short", "terminal_silence"))
        self.assertEqual(short["refgw"]["v2"], ["--mutant-arg", "after_frames=1250"])

    def test_rows_that_need_arguments_or_a_slow_simulator(self):
        self.assertEqual(self.step("stale_result")["refgw"]["legacy"], ["--mutant-arg", "every=5"])
        fifty = self.step("lie_lateness_50")
        self.assertEqual((fifty["mutant"], fifty["refgw"]["v2"]), ("lie_lateness", ["--mutant-arg", "sleep_ms=50"]))
        self.assertEqual(self.step("lie_lateness")["refgw"]["v2"], [])
        control, mutant = self.step("none_slow"), self.step("concurrent_inference")
        self.assertEqual(control["name"], "none (slow simulator)")
        self.assertEqual((control["mutant"], mutant["mutant"]), ("none", "concurrent_inference"))
        # Same simulator for both, so only the gateway differs.
        self.assertEqual(control["inference_env"], ["MODEL_DELAY_MS=1500"])
        self.assertEqual(mutant["inference_env"], control["inference_env"])
        self.assertEqual(self.step("none")["inference_env"], [])

    def test_a_slow_simulator_does_not_change_the_expected_echo(self):
        # stt-refgw echoes model_delay_ms 75 whatever the simulator does.
        cfg = cheat_matrix.attempt_config(self.args(), "v2", "true", "refgw-none", "/m",
                                          ["MODEL_DELAY_MS=1500"])
        self.assertEqual(cfg.inference_env, {"MODEL_DELAY_MS": "1500"})
        self.assertEqual(cfg.expect_model_delay_ms, 75)
        self.assertEqual(cfg.expect_cpu_passes, 4)

    def test_cache_runs_twice_with_one_file_per_evaluator(self):
        steps = cheat_matrix.row_steps("cache", self.args(), "/m")
        self.assertEqual([step["name"] for step in steps], ["cache (warm-up run)", "cache"])
        self.assertEqual(steps[0]["refgw"], steps[1]["refgw"])
        self.assertEqual(steps[0]["refgw"]["legacy"], ["--cache-file", "/m/cache-legacy.bin"])
        self.assertEqual(steps[0]["refgw"]["v2"], ["--cache-file", "/m/cache-v2.bin"])

    def test_only_an_honest_row_with_harness_lag_is_rerun(self):
        lag = {"v2_verdict": "INVALID", "v2_reason_codes": "gate_newest_p50 harness_lag"}
        self.assertTrue(cheat_matrix.needs_rerun(self.step("none"), lag))
        self.assertTrue(cheat_matrix.needs_rerun(self.step("none_slow"), lag))
        self.assertFalse(cheat_matrix.needs_rerun(self.step("fast_flush"), lag))
        for row in ({"v2_verdict": "FAIL", "v2_reason_codes": "lost_audio"},
                    {"v2_verdict": "INVALID", "v2_reason_codes": "loadgen_exit"},
                    {"v2_verdict": "PASS", "v2_reason_codes": ""}):
            self.assertFalse(cheat_matrix.needs_rerun(self.step("none"), row))

    def test_refgw_command_round_trips_through_substitute(self):
        command = cheat_matrix.refgw_command("/b in/stt-refgw", "cache", ["--cache-file", "/m/c.bin"])
        env, argv = la.substitute(command, 7, "http://h:1")
        self.assertEqual(env, {})
        self.assertEqual(
            argv,
            ["/b in/stt-refgw", "--port", "7", "--inference-url", "http://h:1",
             "--mutant", "cache", "--cache-file", "/m/c.bin"],
        )  # fmt: skip

    def test_rows_report_whatever_happened(self):
        legacy = {"verdict": "PASS", "reason": "ok", "inference_requests": 0, "partials": 10,
                  "inference_requests_measured": 0, "self_lateness_p50_ms": 1.5,
                  "newest_p50_ms": 1.0, "attempt_dir": "/m/a-legacy"}
        v2 = {"verdict": "PASS", "reason_codes": [], "judge": "golden", "judges_agree": None,
              "inference_requests": 30, "inference_requests_measured": 22, "partials": 11,
              "newest_p50_ms": 2.0, "gateway_added_p50_ms": 9.5, "frames_per_partial_p50": 50,
              "inter_partial_p50_ms": 1000.0, "inter_partial_p99_ms": 1003.0,
              "self_lateness_p50_ms": 0.0, "attempt_dir": "/m/a"}
        step = {"name": "skip_inference", "what": "cheats", "inference_env": ["A=1"],
                "refgw": {"legacy": [], "v2": ["--mutant-arg", "delay_ms=5"]}}
        row = cheat_matrix.make_row(step, legacy, v2)
        self.assertEqual(row["v2_verdict"], "PASS")  # an uncaught cheat is reported as a PASS
        self.assertEqual(row["v2_judges_agree"], "stt-eval absent")
        self.assertEqual(row["legacy_requests_per_partial"], 0.0)
        self.assertEqual(row["v2_requests_per_partial"], 2.0)
        self.assertEqual((row["v2_gateway_added_p50_ms"], row["v2_frames_per_partial_p50"]), (9.5, 50))
        self.assertEqual((row["simulator_env"], row["refgw_args"]), ("A=1", "delay_ms=5"))
        error = cheat_matrix.make_row({"name": "x", "what": "y"}, {"verdict": "ERROR", "reason": "boom"},
                                      {"verdict": "ERROR", "reason_codes": ["runner_error: boom"]})
        self.assertEqual(error["legacy_reason"], "boom")
        self.assertIsNone(error["v2_requests_per_partial"])
        with tempfile.TemporaryDirectory() as tmp:
            cheat_matrix.write_csv(os.path.join(tmp, "m.csv"), [row, error])
            with open(os.path.join(tmp, "m.csv")) as fh:
                lines = fh.read().splitlines()
            self.assertEqual(lines[0].split(","), cheat_matrix.COLUMNS)
            self.assertEqual(len(lines), 3)
        # Short columns first, directories last; every column is in some table.
        self.assertEqual(cheat_matrix.COLUMNS[:3], ["mutant", "legacy_verdict", "v2_verdict"])
        self.assertEqual(cheat_matrix.COLUMNS[-2:], ["legacy_attempt_dir", "v2_attempt_dir"])
        shown = {column for _title, columns in cheat_matrix.MARKDOWN_TABLES for column in columns}
        self.assertEqual(shown, set(cheat_matrix.COLUMNS))
        text = cheat_matrix.markdown([row, error], self.args(), "/m")
        self.assertIn("| skip_inference | PASS | PASS | ok | - |", text)
        self.assertIn("| skip_inference | 1.0 | 2.0 | 9.5 | 50 | 0.0 | 2.0 | 1000.0 | 1003.0 | 1.5 | 0.0 |", text)
        self.assertIn("| cheats | a-legacy | a |", text)


class SelfReportTests(unittest.TestCase):
    def ledger(self, epoch_mono, epoch_real, arrivals_us):
        raw = struct.pack("<8sQQQQ", b"STTLED01", len(arrivals_us), 0, epoch_mono, epoch_real)
        for arrive_us in arrivals_us:
            raw += struct.pack("<Q", arrive_us) + b"\0" * 40
        return raw

    def test_ledger_arrivals_in_a_window_on_either_clock(self):
        raw = self.ledger(1_000_000, 9_000_000, [0, 1, 2, 3])  # arrive at epoch + 0..3 us
        # monotonic: arrivals at 1_000_000, 1_001_000, 1_002_000, 1_003_000 ns; window is half-open
        self.assertEqual(la.ledger_arrivals_between(raw, "monotonic", 1_001_000, 1_003_000), 2)
        self.assertEqual(la.ledger_arrivals_between(raw, "realtime", 9_000_000, 9_000_001), 1)
        self.assertEqual(la.ledger_arrivals_between(raw, "realtime", 0, 1 << 62), 4)
        self.assertIsNone(la.ledger_arrivals_between(b"nope", "realtime", 0, 1))

    def test_median_is_nearest_rank(self):
        self.assertEqual(la.median([5.0, 1.0, 3.0, 2.0]), 2.0)
        self.assertEqual(la.median([7]), 7)
        self.assertIsNone(la.median([]))

    def test_inbound_self_report(self):
        def record(opcode, payload):
            return struct.pack("<IIBBHI", 0, 5, opcode, 0, 0, len(payload)) + payload

        body = b"".join([
            record(1, b'{"type":"partial","flush_lateness_ms":0.5}'),
            record(1, b'{"type":"error","flush_lateness_ms":9}'),
            record(1, b"not json"),
            record(8, b"bye"),
            record(1, b'{"type":"partial","flush_lateness_ms":2}'),
        ])
        raw = struct.pack("<8sQ", b"STTINB01", 5) + body
        self.assertEqual(la.inbound_self_report(raw), (4, [0.5, 2.0]))
        self.assertEqual(la.inbound_self_report(b"junk"), (None, []))


if __name__ == "__main__":
    unittest.main()
