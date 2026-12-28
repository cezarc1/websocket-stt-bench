#!/usr/bin/env python3
"""Unit tests for cluster_attempt.py and bisect_v2.py (no cluster needed).

  python3 -B scripts/bench/homelab/test_cluster_v2.py

The end-to-end tests put a fake `kubectl` first on PATH (a script that plays
the API server: pod lists, logs, `apply`, `exec … tar`, and a `proxy` that
serves each inference pod's admin endpoints) and run the real runner against
it. They need `target/release/stt-eval` and are skipped without it.
"""

import contextlib
import io
import json
import os
import subprocess
import sys
import tarfile
import tempfile
import textwrap
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(os.path.dirname(HERE)))
sys.path.insert(0, HERE)
import bisect_v2 as bv  # noqa: E402
import cluster_attempt as ca  # noqa: E402
import sweep  # noqa: E402

la = ca.la
BIN_DIR = os.path.join(REPO, "target", "release")
HAVE_STT_EVAL = os.access(os.path.join(BIN_DIR, "stt-eval"), os.X_OK)
IMAGE = "ghcr.io/cezarc1/websocket-stt-bench/loadgen:harness-v2"


def config(*extra):
    argv = ["--campaign", "unit", "--key", "rust", "--sessions", "200", "--loadgen-image", IMAGE, *extra]
    return ca.finalize_config(ca.build_parser().parse_args(argv))


# ── search ──────────────────────────────────────────────────────────────────


def threshold(capacity):
    return lambda n: "PASS" if n <= capacity else "FAIL"


def searched(point_fn, prior, **kw):
    search = bv.Search(point_fn, **kw)
    confirmed, runs = search.run(prior)
    return search, confirmed, sweep.summarize_runs(runs, confirmed)


class SearchTests(unittest.TestCase):
    def test_monotone_edge_near_the_prior(self):
        search, confirmed, summary = searched(threshold(3275), 3250)
        self.assertEqual(confirmed, 3200)
        self.assertEqual(summary["first_solid_fail"], 3300)
        self.assertEqual(summary["bounded_by"], "gateway")
        self.assertEqual(summary["borderline"], {})
        self.assertEqual(search.runs[3200], [True, True])
        # baseline, prior, one move up, two bisects, one confirm.
        self.assertEqual(len(search.calls), 6)
        self.assertLessEqual(len(search.calls), bv.expected_points(3250))

    def test_edge_is_found_at_every_capacity_and_step(self):
        for prior in (200, 650, 1000, 2400, 3250):
            for capacity in range(max(30, prior // 3), prior * 2, max(7, prior // 23)):
                search, confirmed, summary = searched(threshold(capacity), prior)
                first_fail = summary["first_solid_fail"]
                self.assertLessEqual(confirmed, capacity, (prior, capacity))
                self.assertGreater(first_fail, capacity, (prior, capacity))
                self.assertLessEqual(first_fail - confirmed, sweep.Sweep.step_for(confirmed), (prior, capacity))
                self.assertEqual(search.runs[confirmed], [True, True], (prior, capacity))
                self.assertLessEqual(len(search.calls), 13, (prior, capacity, search.calls))

    def test_prior_far_too_high_bisects_from_the_baseline(self):
        search, confirmed, summary = searched(threshold(900), 3250)
        self.assertEqual(confirmed, 900)
        self.assertEqual(summary["first_solid_fail"], 950)
        # Two polite moves down (2700, 2300), then a bisect of 800..2300
        # rather than five more x0.85 steps.
        self.assertEqual([n for n, _ in search.calls[:4]], [800, 3200, 2700, 2300])
        self.assertLessEqual(len(search.calls), 11)

    def test_prior_far_too_high_without_a_baseline_still_terminates(self):
        search = bv.Search(threshold(900))
        confirmed, _runs = search.run(3250, baseline=False)
        self.assertEqual(confirmed, 900)

    def test_prior_far_too_low_accelerates_upwards(self):
        search, confirmed, summary = searched(threshold(2260), 1000)
        self.assertEqual(confirmed, 2200)
        self.assertEqual(summary["first_solid_fail"], 2300)
        self.assertLessEqual(len(search.calls), 11)

    def test_no_fail_below_three_times_the_prior(self):
        search, confirmed, summary = searched(threshold(10**6), 1000)
        self.assertEqual(confirmed, 3000)
        self.assertIsNone(summary["first_solid_fail"])
        self.assertIsNone(summary["bounded_by"])
        # baseline, 1000, x1.15, x1.15, x1.32, x1.75, the 3x cap, confirm.
        self.assertEqual(len(search.calls), 8)

    def test_nothing_passes(self):
        search, confirmed, summary = searched(lambda n: "FAIL", 200)
        self.assertIsNone(confirmed)
        self.assertEqual(summary["bounded_by"], "gateway")
        self.assertFalse(search.exhausted)

    def test_borderline_point_is_never_the_capacity(self):
        seen = {}

        def noisy(n):
            if n < 3100:
                return "PASS"
            if n > 3100:
                return "FAIL"
            seen[n] = seen.get(n, 0) + 1
            return "PASS" if seen[n] % 2 else "FAIL"  # pass, fail, pass, …

        search, confirmed, summary = searched(noisy, 3000)
        self.assertEqual(confirmed, 3000)
        self.assertEqual(summary["borderline"], {"3100": [True, False]})
        self.assertEqual(summary["first_solid_fail"], 3200)
        self.assertEqual(search.runs[3000], [True, True])

    def test_invalid_is_retried_once_and_a_pass_on_retry_counts(self):
        calls = []

        def flaky(n):
            calls.append(n)
            if n == 3200 and calls.count(3200) == 1:
                return "INVALID"
            return "PASS" if n <= 3275 else "FAIL"

        search, confirmed, summary = searched(flaky, 3250)
        self.assertEqual(confirmed, 3200)
        self.assertEqual(calls.count(3200), 3)  # INVALID, retry PASS, confirm PASS
        self.assertEqual(summary["harness_capped"], [])

    def test_invalid_in_the_bracket_is_harness_capped_not_pass_or_fail(self):
        def capped(n):
            return "PASS" if n <= 3275 else "INVALID"  # the harness gives out first

        search, confirmed, summary = searched(capped, 3250)
        self.assertEqual(confirmed, 3200)
        self.assertIsNone(summary["first_solid_fail"])
        self.assertEqual(summary["bounded_by"], "harness")
        self.assertEqual(summary["harness_capped"], [3300, 3400, 3700])
        for n in summary["harness_capped"]:
            self.assertEqual(search.runs[n], [None])
            self.assertEqual([v for m, v in search.calls if m == n], ["INVALID", "INVALID"])

    def test_invalid_below_a_real_fail_makes_the_capacity_a_lower_bound(self):
        def fn(n):
            return "PASS" if n <= 3200 else "INVALID" if n < 3400 else "FAIL"

        _search, confirmed, summary = searched(fn, 3250)
        self.assertEqual(confirmed, 3200)
        self.assertEqual(summary["bounded_by"], "harness")
        self.assertEqual(summary["first_solid_fail"], 3400)

    def test_invalid_candidate_is_not_confirmed(self):
        calls = []

        def fn(n):
            calls.append(n)
            if n == 3200:
                return "PASS" if calls.count(3200) == 1 else "INVALID"
            return "PASS" if n < 3200 else "FAIL"

        _search, confirmed, summary = searched(fn, 3250)
        self.assertEqual(confirmed, 3100)
        self.assertNotIn(3200, summary["harness_capped"])  # it has a pass too

    def test_point_budget_stops_the_search(self):
        search, confirmed, _summary = searched(threshold(3275), 3250, max_points=3)
        self.assertTrue(search.exhausted)
        self.assertIsNone(confirmed)
        self.assertEqual(len(search.calls), 3)

    def test_expected_points_matches_a_real_search(self):
        for prior in (650, 1000, 2400, 3250, 5200):
            search, _confirmed, _summary = searched(threshold(int(prior * 1.07)), prior)
            self.assertLessEqual(len(search.calls), bv.expected_points(prior), prior)


# ── Job rendering ───────────────────────────────────────────────────────────


class JobTests(unittest.TestCase):
    def setUp(self):
        self.cfg = config()
        self.attempt_id = "rust-1vcpu-200-20261215T000000Z-ABC123"
        self.job = ca.build_job(self.cfg, self.attempt_id, 0x1234)
        self.container = self.job["spec"]["template"]["spec"]["containers"][0]
        self.script = self.container["args"][0]

    def test_name_is_a_dns_label_under_the_loadgen_prefix(self):
        name = self.job["metadata"]["name"]
        self.assertEqual(name, "stt-loadgen-v2-rust-1vcpu-200-abc123")
        long = ca.job_name("Some_Very.Long-Label" * 5, 12345, self.attempt_id)
        self.assertLessEqual(len(long), 63)
        self.assertRegex(long, r"^[a-z0-9]([a-z0-9-]*[a-z0-9])?$")

    def test_pinned_and_sized_like_run_point(self):
        pod = self.job["spec"]["template"]["spec"]
        self.assertEqual(self.job["metadata"]["namespace"], "stt-bench")
        self.assertEqual(pod["nodeSelector"], {"kubernetes.io/hostname": "cezar-4090"})
        self.assertEqual(pod["restartPolicy"], "Never")
        self.assertEqual(self.job["spec"]["backoffLimit"], 0)
        self.assertEqual(self.container["image"], IMAGE)
        self.assertEqual(self.container["resources"]["limits"], {"cpu": "8", "memory": "8Gi"})
        self.assertEqual(self.container["resources"]["requests"], {"cpu": "8", "memory": "8Gi"})
        self.assertIn("TOKIO_WORKER_THREADS=8 taskset -c 4-11 stt-record ", self.script)
        self.assertEqual(self.job["metadata"]["labels"]["component"], "loadgen")

    def test_fixed_timing_contract_is_the_default(self):
        for flag in ("--ramp-secs 30", "--spread-ms 1000", "--warmup-secs 10", "--measure-secs 45",
                     "--margin-secs 5", "--drain-secs 5", "--sessions 200"):  # fmt: skip
            self.assertIn(flag + " ", self.script)
        self.assertIn("--url ws://stt-rust-axum-gateway.stt-bench.svc.cluster.local:3000/ws/stt", self.script)
        self.assertIn("--workload-seed 0x0000000000001234", self.script)
        self.assertIn("--attempt-id %s --label rust-1vcpu" % self.attempt_id, self.script)
        self.assertIn("--out-dir /out", self.script)

    def test_wrapper_reports_exit_and_oom_then_holds(self):
        lines = self.script.splitlines()
        self.assertEqual(lines[0], "set -u")  # not -e: a failed recorder must not end the pod
        recorder = next(i for i, line in enumerate(lines) if "stt-record" in line)
        self.assertTrue(lines[recorder].endswith("|| rc=$?"))
        self.assertLess(lines.index("echo '::recorder-start::'"), recorder)
        self.assertLess(recorder, lines.index('echo "::loadgen-exit::$rc"'))
        self.assertIn("memory.events", self.script)
        self.assertIn("while [ $i -lt 900 ]", self.script)
        self.assertEqual(lines[-1], "exit $rc")
        self.assertGreater(self.job["spec"]["activeDeadlineSeconds"], 96 + 900)

    def test_run_secret_is_nowhere_in_the_job(self):
        text = json.dumps(self.job).replace("ghcr-pull-secret", "").replace("imagePullSecrets", "")
        self.assertNotIn("secret", text.lower())

    def test_unpinned_and_custom_shape(self):
        cfg = config("--loadgen-cpuset", "", "--loadgen-cpu", "4", "--loadgen-threads", "2", "--measure-secs", "90")
        script = ca.container_script(cfg, "a-1-x-abcdef", 0)
        self.assertNotIn("taskset", script)
        self.assertIn("TOKIO_WORKER_THREADS=2 stt-record", script)
        self.assertIn("--measure-secs 90 ", script)
        self.assertEqual(cfg.loadgen_mem, "4Gi")

    def test_config_from_service_flags(self):
        argv = ["--campaign", "c", "--svc", "gw", "--port", "1234", "--label", "x-1vcpu", "--sessions", "5",
                "--loadgen-image", IMAGE]  # fmt: skip
        cfg = ca.finalize_config(ca.build_parser().parse_args(argv))
        self.assertEqual(cfg.url, "ws://gw.stt-bench.svc.cluster.local:1234/ws/stt")
        bad = ca.build_parser().parse_args(["--campaign", "../x", *argv[2:]])
        with self.assertRaises(ca.RunnerError):
            ca.finalize_config(bad)
        with self.assertRaises(ca.RunnerError):
            ca.finalize_config(ca.build_parser().parse_args([*argv, "--run-secret", "0"]))


# ── runner helpers ──────────────────────────────────────────────────────────


def gateway_pod(restarts=0, name="gw-abc"):
    containers = [
        {"name": "gateway", "image": "ghcr.io/x/rust-axum:t", "resources": {"limits": {"cpu": "1"}}},
        {"name": "cpu-pin", "args": ["while :; do taskset -a -pc 0,2 \"$p\"; done"]},
    ]
    return ca.fake_pod(name, "stt-bench", containers, "cezar-4090", restarts=restarts)


class HelperTests(unittest.TestCase):
    def test_markers(self):
        log = "x\n::recorder-start::\n::oom-kill::0\n::loadgen-exit::0\n"
        self.assertEqual(ca.parse_markers(log), {"started": True, "exit_code": 0, "oom_kill": 0})
        self.assertEqual(ca.parse_markers("::oom-kill::unknown\n::loadgen-exit::137\n"),
                         {"started": False, "exit_code": 137, "oom_kill": None})  # fmt: skip
        self.assertIsNone(ca.parse_markers("note ::loadgen-exit::0 inline")["exit_code"])

    def test_loadgen_outcome(self):
        def outcome(exit_code, oom, timed_out=False, pod=None):
            return ca.loadgen_outcome({"started": True, "exit_code": exit_code, "oom_kill": oom}, timed_out, pod)

        self.assertEqual(outcome(0, 0), (0, "Completed"))
        self.assertEqual(outcome(137, 1), (137, "OOMKilled"))
        self.assertEqual(outcome(137, None), (137, "OOMKilled"))  # no memory.events: SIGKILL
        self.assertEqual(outcome(137, 0), (137, "Error"))
        self.assertEqual(outcome(1, 0), (1, "Error"))
        self.assertEqual(outcome(None, None, timed_out=True), (-1, "DeadlineExceeded"))
        self.assertEqual(outcome(None, None), (-1, "Error"))  # pod gone
        dead = ca.fake_pod("p", "stt-bench", [{"name": "loadgen"}], "n")
        dead["status"]["containerStatuses"][0]["state"] = {"terminated": {"exitCode": 137, "reason": "OOMKilled"}}
        self.assertEqual(outcome(None, None, pod=dead), (137, "OOMKilled"))

    def test_gateway_and_inference_facts(self):
        facts = ca.gateway_facts(gateway_pod(restarts=2))
        self.assertEqual((facts["cpu_limit"], facts["affinity"], facts["restarts"]), ("1", "0,2", 2))
        self.assertEqual(facts["image_digest"], "sha256:" + "0" * 64)
        self.assertIsNone(ca.gateway_facts(None))
        bare = ca.fake_pod("g", "stt-bench", [{"name": "gateway"}], "n")
        self.assertEqual((ca.gateway_facts(bare)["cpu_limit"], ca.gateway_facts(bare)["affinity"]),
                         ("unlimited", "none"))  # fmt: skip
        container = {"name": "inference-server", "command": ["taskset", "-c", "12-15", "stt-inference-server"],
                     "env": [{"name": "CPU_PASSES", "value": "4"}]}  # fmt: skip
        inference = ca.inference_facts(ca.fake_pod("i", "stt-bench", [container], "n"))
        self.assertEqual((inference["affinity"], inference["env"]), ("12-15", {"CPU_PASSES": "4"}))

    def test_foreign_and_other_pods(self):
        def pod(ns, name, phase="Running", terminating=False):
            p = ca.fake_pod(name, ns, [{"name": "c"}], "cezar-4090", phase=phase)
            if terminating:
                p["metadata"]["deletionTimestamp"] = "2026-12-15T00:00:00Z"
            return p

        pods = [pod("llm-lab", "vllm"), pod("kube-system", "coredns"), pod("stt-bench", "gw"),
                pod("stt-bench", "stray"), pod("stt-bench", "old-job", terminating=True),
                pod("gpu-operator", "validator", phase="Succeeded"), pod("monitoring", "node-exporter")]  # fmt: skip
        foreign, other = ca.split_node_pods(pods, "stt-bench", {"gw"})
        self.assertEqual(foreign, ["llm-lab/vllm", "monitoring/node-exporter"])
        self.assertEqual(other, ["stt-bench/stray"])

    def test_top(self):
        text = "llm-lab   vllm-7f   1362m   19101Mi\nmonitoring  x  2  1Mi\nbroken line\n"
        self.assertEqual(ca.parse_top(text), {"llm-lab/vllm-7f": 1362, "monitoring/x": 2000})

    def test_cpu_summary(self):
        def sample(ts, usage, throttled, periods):
            return {"ts": ts, "container_cpu_usage_seconds_total": usage,
                    "container_cpu_cfs_throttled_periods_total": throttled,
                    "container_cpu_cfs_periods_total": periods}  # fmt: skip

        s0 = {"gw": sample(100.0, 10.0, 0, 0), "lg": sample(100.0, 5.0, 0, 0), "i0": sample(100.0, 1.0, 0, 0)}
        s1 = {"gw": sample(140.0, 48.0, 100, 400), "lg": sample(140.0, 85.0, 0, 400), "i0": sample(140.0, 9.0, 0, 400)}
        cpu = ca.cpu_summary(s0, s1, "gw", "lg", ["i0", "i1"], 1.0)
        self.assertEqual(cpu["gateway"]["cores_mean"], 0.95)
        self.assertEqual(cpu["gateway"]["cores_over_limit"], 0.95)
        self.assertEqual(cpu["gateway"]["throttled_fraction"], 0.25)
        self.assertEqual(cpu["gateway"]["window_secs"], 40.0)
        self.assertEqual(cpu["loadgen"]["cores_mean"], 2.0)
        self.assertEqual(cpu["inference"]["cores_total"], 0.2)
        self.assertIsNone(ca.cpu_summary(s0, s1, "absent", "lg", [], 1.0)["gateway"])

    def test_runner_json_has_exactly_the_contract_keys(self):
        runner = ca.build_runner_json(
            attempt_id="a", label="l", run_secret=1, workload_seed=2,
            expected={"cpu_passes": 4, "model_delay_ms": 75},
            loadgen={"exit_code": 0, "reason": "Completed", "image_digest": "sha256:x", "extra": 1},
            gateway={**ca.gateway_facts(gateway_pod()), "restarts_before": 0, "restarts_after": 0},
            inference={"image_digest": "sha256:y", "replicas": 3, "affinity": "12-15",
                       "ledgers": ["ledger-0.bin", "ledger-1.bin", "ledger-2.bin"]},
            node="cezar-4090", foreign_pods=["llm-lab/vllm"], shape="1vcpu",
        )  # fmt: skip
        golden = la.load_golden()
        self.assertEqual(golden._runner_key_defects(runner), [])
        self.assertEqual(runner["run_secret"], "0x0000000000000001")
        self.assertEqual(runner["node"], {"name": "cezar-4090", "foreign_pods": ["llm-lab/vllm"]})

    def test_extract_stream_writes_only_expected_files(self):
        raw = io.BytesIO()
        with tarfile.open(fileobj=raw, mode="w:gz") as tar:
            def add(name, data=b"x", kind=tarfile.REGTYPE, link=""):
                info = tarfile.TarInfo(name)
                info.size, info.type, info.linkname = (len(data) if kind == tarfile.REGTYPE else 0), kind, link
                tar.addfile(info, io.BytesIO(data) if kind == tarfile.REGTYPE else None)

            add(".", kind=tarfile.DIRTYPE)
            add("./loadgen.stderr", b"warn")
            add("./att-1/run.json", b"{}")
            add("./att-1/frames.bin", b"\0" * 100)
            add("./att-1/../../escape", b"no")
            add("./att-1/sub/deep.bin", b"no")
            add("./other-attempt/run.json", b"no")
            add("/etc/passwd", b"no")
            add("./att-1/link", kind=tarfile.SYMTYPE, link="/etc/passwd")
        raw.seek(0)
        with tempfile.TemporaryDirectory() as tmp:
            attempt, scratch = os.path.join(tmp, "a"), os.path.join(tmp, "s")
            os.makedirs(attempt)
            os.makedirs(scratch)
            stats = ca.extract_stream(raw, "att-1", attempt, scratch)
            self.assertEqual(sorted(os.listdir(attempt)), ["frames.bin", "run.json"])
            self.assertEqual(os.listdir(scratch), ["loadgen.stderr"])
            self.assertEqual(sorted(os.listdir(tmp)), ["a", "s"])
            self.assertEqual((stats["files"], stats["bytes"]), (3, 106))
            self.assertEqual(len(stats["ignored"]), 5)

    def test_extract_stream_rejects_a_truncated_or_oversized_stream(self):
        raw = io.BytesIO()
        with tarfile.open(fileobj=raw, mode="w:gz") as tar:
            info = tarfile.TarInfo("./att-1/frames.bin")
            info.size = 1 << 16
            tar.addfile(info, io.BytesIO(os.urandom(1 << 16)))
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises((tarfile.TarError, EOFError, OSError)):
                ca.extract_stream(io.BytesIO(raw.getvalue()[:2000]), "att-1", tmp, tmp)
            with self.assertRaises(ca.RunnerError):
                ca.extract_stream(io.BytesIO(raw.getvalue()), "att-1", tmp, tmp, max_bytes=100)

    def test_recorder_mismatches(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.assertIsNone(ca.recorder_mismatches(tmp))
            for name, data in (("run.json", b"{}"), ("frames.bin", b"abc")):
                with open(os.path.join(tmp, name), "wb") as fh:
                    fh.write(data)
            manifest = {"format": "stt-manifest/1", "files": {
                name: {"bytes": 1, "sha256": la.sha256_file(os.path.join(tmp, name))}
                for name in ("run.json", "frames.bin")}}  # fmt: skip
            manifest["files"]["inbound.bin"] = {"bytes": 1, "sha256": "00"}
            with open(os.path.join(tmp, "LOADGEN_MANIFEST.json"), "w") as fh:
                json.dump(manifest, fh)
            self.assertEqual(ca.recorder_mismatches(tmp), ["inbound.bin"])
            with open(os.path.join(tmp, "frames.bin"), "wb") as fh:
                fh.write(b"abd")
            self.assertEqual(ca.recorder_mismatches(tmp), ["frames.bin", "inbound.bin"])

    def test_ledger_file_records(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "l.bin")
            for body, expected in ((ledger_bytes(2), 2), (ledger_bytes(2)[:-1], None), (b"nope", None)):
                with open(path, "wb") as fh:
                    fh.write(body)
                self.assertEqual(ca.ledger_file_records(path), expected)

    def test_estimate_sizes(self):
        sizes = {n: ca.estimate_attempt_bytes(n) for n in (2000, 5000, 9000)}
        self.assertEqual([round(sizes[n]["raw"] / 1e6) for n in sizes], [144, 360, 648])
        for size in sizes.values():
            self.assertLess(size["packed"], size["stream"])
            self.assertLess(size["stream"], size["raw"] / 2)
        # frames.bin is exact: the 200-session local attempt of 2026-12-15
        # (ramp 5, warmup 3, measure 15) recorded 3 123 380 bytes.
        local = ca.estimate_attempt_bytes(200, ramp_secs=5, warmup_secs=3, measure_secs=15)
        self.assertAlmostEqual(local["frames"] / 3_123_380, 1.0, delta=0.01)


def ledger_bytes(records):
    return la.LEDGER_HEADER.pack(la.LEDGER_MAGIC, records, 0, 1, 2) + b"\0" * (la.LEDGER_RECORD_BYTES * records)


# ── attribution ─────────────────────────────────────────────────────────────

SLO = {"version": "t", "harness": {"harness_lag_p99_ms": 10.0}}


def verdict_doc(verdict="FAIL", lag_p99=0.4, queue_p99=0.1, service_p50=80.0, service_p99=300.0, gates=()):
    return {
        "attempt_id": "a",
        "verdict": verdict,
        "reasons": [{"class": "fail", "code": "gate_" + g.split("_ms")[0]} for g in gates]
        + [{"class": "note", "code": "foreign_workload"}],
        "gates": [{"name": g, "pass": False} for g in gates] + [{"name": "error_rate", "pass": True}],
        "counts": {"frames_measured": 1000},
        "harness": {"send_lag_harness_ms": {"p99": lag_p99}, "late_frames_over_1ms": 10},
        "witness": {"queue_ms": {"p99": queue_p99}, "service_ms": {"p50": service_p50, "p99": service_p99}},
        "experience": {"gateway_added_ms": {"p50": 12.5, "p95": 40.0}},
    }


def cluster_doc(cores=0.5, throttled=0.0, loadgen_cores=2.0, loadgen_throttled=0.0, invalid=()):
    return {
        "cpu": {
            "gateway": {"cores_mean": cores, "cpu_limit_cores": 1.0, "cores_over_limit": cores,
                        "throttled_fraction": throttled},
            "loadgen": {"cores_mean": loadgen_cores, "throttled_fraction": loadgen_throttled},
        },
        "loadgen": {"cpu": 8},
        "runner_invalid": list(invalid),
    }  # fmt: skip


class AttributionTests(unittest.TestCase):
    def setUp(self):
        self.baseline = bv.bottleneck(verdict_doc("PASS"), cluster_doc(cores=0.2), SLO)

    def word(self, verdict=None, cluster=None, baseline=True, **kw):
        block = bv.bottleneck(verdict or verdict_doc(), cluster or cluster_doc(), SLO,
                              self.baseline if baseline else None, **kw)  # fmt: skip
        return block["attribution"], block

    def test_block_contents(self):
        _word, block = self.word(verdict_doc(gates=("newest_p95_ms",), queue_p99=0.3), cluster_doc(cores=0.97))
        self.assertEqual(block["failed_gates"], ["newest_p95_ms"])
        self.assertEqual(block["reason_codes"], ["gate_newest_p95"])  # notes left out
        self.assertEqual(block["gateway"]["cores_over_limit"], 0.97)
        self.assertEqual(block["harness"]["late_frame_share"], 0.01)
        self.assertEqual(block["harness"]["send_lag_limit_ms"], 10.0)
        self.assertEqual(block["gateway_added_ms"], {"p50": 12.5, "p95": 40.0})
        self.assertEqual(block["simulator"]["baseline"]["service_p50_ms"], 80.0)
        # Queue times under the floor are not growth: 0.1 -> 0.3 ms is 1.0x.
        self.assertEqual(block["simulator"]["growth"],
                         {"queue_p99_ms": 1.0, "service_p50_ms": 1.0, "service_p99_ms": 1.0})  # fmt: skip

    def test_gateway_cpu_or_throttling(self):
        self.assertEqual(self.word(cluster=cluster_doc(cores=0.9))[0], "gateway")
        self.assertEqual(self.word(cluster=cluster_doc(cores=0.6, throttled=0.05))[0], "gateway")
        self.assertEqual(self.word(cluster=cluster_doc(cores=0.89, throttled=0.049))[0], "unclear")

    def test_simulator_growth_wins_over_gateway(self):
        busy = cluster_doc(cores=0.99)
        self.assertEqual(self.word(verdict_doc(service_p50=121.0), busy)[0], "simulator")
        self.assertEqual(self.word(verdict_doc(service_p50=119.0), busy)[0], "gateway")
        self.assertEqual(self.word(verdict_doc(queue_p99=3.1), busy)[0], "simulator")  # > 1.5 x 2 ms floor
        self.assertEqual(self.word(verdict_doc(queue_p99=2.9), busy)[0], "gateway")
        self.assertEqual(self.word(verdict_doc(service_p99=451.0), busy)[0], "simulator")
        # Without a baseline the simulator branch cannot match.
        self.assertEqual(self.word(verdict_doc(service_p50=500.0), busy, baseline=False)[0], "gateway")

    def test_harness_wins_over_everything(self):
        busy = cluster_doc(cores=0.99, throttled=0.5)
        slow_sim = verdict_doc(service_p50=500.0, lag_p99=8.0)
        self.assertEqual(self.word(slow_sim, busy)[0], "harness")
        self.assertEqual(self.word(verdict_doc(lag_p99=7.9), busy)[0], "gateway")
        self.assertEqual(self.word(verdict_doc("INVALID"), busy)[0], "harness")
        self.assertEqual(self.word(cluster=cluster_doc(cores=0.99, invalid=["ledger_fetch_failed"]))[0], "harness")
        self.assertEqual(self.word(cluster=cluster_doc(cores=0.99, loadgen_throttled=0.03))[0], "harness")
        self.assertEqual(self.word(cluster=cluster_doc(cores=0.99, loadgen_cores=7.0))[0], "harness")

    def test_gateway_oom_is_the_gateway(self):
        word, block = self.word(verdict_doc("INVALID"), cluster_doc(cores=0.3), gateway_oom=True)
        self.assertEqual(word, "gateway")
        self.assertTrue(block["gateway"]["oom_killed"])

    def test_missing_measurements_are_unclear_not_a_crash(self):
        word, block = self.word({"verdict": "FAIL"}, {"cpu": {"gateway": None, "loadgen": None}}, baseline=False)
        self.assertEqual(word, "unclear")
        self.assertIsNone(block["harness"]["late_frame_share"])

    def test_classify(self):
        def result(verdict, codes, last=None):
            return {"verdict": verdict, "reason_codes": codes, "gateway_last_reason": last}

        self.assertEqual(bv.classify(result("PASS", [])), ("PASS", False))
        self.assertEqual(bv.classify(result("INVALID", ["gateway_restarted"], "OOMKilled")), ("FAIL", True))
        self.assertEqual(bv.classify(result("INVALID", ["gateway_restarted"], "Error")), ("INVALID", False))
        self.assertEqual(bv.classify(result("INVALID", ["harness_lag"], "OOMKilled")), ("INVALID", False))


# ── packing ─────────────────────────────────────────────────────────────────


class PackTests(unittest.TestCase):
    def test_pack_and_unpack_round_trip(self):
        with tempfile.TemporaryDirectory() as tmp:
            files = {"frames.bin": os.urandom(100) + b"\0" * 50_000, "inbound.bin": b"{}" * 5000,
                     "ledger-0.bin": ledger_bytes(10), "sessions.jsonl": b"{}\n", "run.json": b"{}",
                     "runner.json": b"{}", "cluster.json": b"{}"}  # fmt: skip
            for name, data in files.items():
                with open(os.path.join(tmp, name), "wb") as fh:
                    fh.write(data)
            sealed = la.seal(tmp)
            saved = bv.pack_attempt(tmp)
            self.assertGreater(saved, 40_000)
            self.assertEqual(sorted(os.listdir(tmp)), ["PACKED.json", "RUN_MANIFEST.json", "bulk.tar.xz",
                                                       "cluster.json", "run.json", "runner.json"])  # fmt: skip
            self.assertEqual(bv.pack_attempt(tmp), 0)  # already packed
            bv.unpack_attempt(tmp)
            self.assertEqual(la.build_manifest(tmp), sealed)

    def test_a_file_that_is_not_what_was_sealed_is_left_alone(self):
        with tempfile.TemporaryDirectory() as tmp:
            with open(os.path.join(tmp, "frames.bin"), "wb") as fh:
                fh.write(b"sealed")
            la.seal(tmp)
            with open(os.path.join(tmp, "frames.bin"), "wb") as fh:
                fh.write(b"edited")
            self.assertEqual(bv.pack_attempt(tmp), 0)
            self.assertEqual(sorted(os.listdir(tmp)), ["RUN_MANIFEST.json", "frames.bin"])


# ── end to end against a fake kubectl ───────────────────────────────────────

FAKE_KUBECTL = textwrap.dedent(
    r'''
    import http.server, json, os, re, subprocess, sys
    D = os.environ["FAKE_KUBE_DIR"]
    args = sys.argv[1:]
    with open(os.path.join(D, "calls.log"), "a") as fh:
        fh.write(json.dumps(args) + "\n")
    def load(name, default=None):
        try:
            with open(os.path.join(D, name)) as fh:
                return fh.read()
        except OSError:
            return default
    def strip(args):
        out, i = [], 0
        while i < len(args):
            if args[i] in ("--context", "-n"):
                i += 2
            elif args[i].startswith("--request-timeout"):
                i += 1
            else:
                out.append(args[i]); i += 1
        return out
    a = strip(args)
    pods = json.loads(load("pods.json"))
    if a[0] == "proxy":
        class H(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_): pass
            def reply(self, code, body, kind="application/json"):
                self.send_response(code); self.send_header("content-type", kind)
                self.send_header("content-length", str(len(body))); self.end_headers(); self.wfile.write(body)
            def route(self):
                m = re.fullmatch(r"/api/v1/namespaces/stt-bench/pods/([^/:]+):9001/proxy(/admin/\w+)", self.path)
                return m.groups() if m else (None, None)
            def do_POST(self):
                pod, path = self.route()
                body = self.rfile.read(int(self.headers["content-length"]))
                if path != "/admin/epoch" or self.headers["content-type"] != "application/json":
                    return self.reply(404, b"")
                with open(os.path.join(D, "epoch-%s.json" % pod), "wb") as fh:
                    fh.write(body)
                self.reply(200, b"{}")
            def do_GET(self):
                pod, path = self.route()
                epoch = json.loads(load("epoch-%s.json" % pod, '{"attempt_id": ""}'))
                if os.path.exists(os.path.join(D, "forget-" + str(pod))):
                    epoch = {"attempt_id": ""}
                if path == "/admin/status":
                    return self.reply(200, json.dumps({"attempt_id": epoch["attempt_id"], "records": 0}).encode())
                if path == "/admin/ledger":
                    with open(os.path.join(D, "ledger-%s.bin" % pod), "rb") as fh:
                        return self.reply(200, fh.read(), "application/octet-stream")
                self.reply(404, b"")
        server = http.server.HTTPServer(("127.0.0.1", 0), H)
        print("Starting to serve on 127.0.0.1:%d" % server.server_address[1], flush=True)
        server.serve_forever()
    elif a[0] == "get" and "--raw" in a:
        sys.stdout.write(load("cadvisor.txt", ""))
    elif a[0] == "get":
        if "-A" in a:
            items = pods["node"]
        elif "-l" in a:
            selector = a[a.index("-l") + 1]
            items = pods.get(selector, pods.get(selector.split("=")[0], []))
        else:
            found = [p for group in pods.values() for p in group if p["metadata"]["name"] == a[2]]
            sys.stdout.write(json.dumps(found[0]) if found else "")
            sys.exit(0)
        sys.stdout.write(json.dumps({"items": items}))
    elif a[0] == "top":
        sys.stdout.write(load("top.txt", ""))
    elif a[0] == "logs":
        sys.stdout.write(load("logs.txt", ""))
    elif a[0] == "apply":
        with open(os.path.join(D, "job.json"), "w") as fh:
            fh.write(sys.stdin.read())
    elif a[0] == "exec":
        sys.exit(subprocess.call(["sh", "-c", "cd '%s/out' && tar -cf - . | gzip -1" % D]))
    elif a[0] in ("delete", "wait"):
        pass
    else:
        sys.exit("fake kubectl: unexpected %r" % (a,))
    '''
)


class FakeCluster:
    """A directory the fake kubectl reads, and PATH pointing at it."""

    def __init__(self, tmp):
        self.dir = os.path.join(tmp, "kube")
        os.makedirs(os.path.join(self.dir, "out"))
        os.makedirs(os.path.join(self.dir, "bin"))
        shim = os.path.join(self.dir, "bin", "kubectl")
        with open(shim, "w") as fh:
            fh.write("#!%s\n%s" % (sys.executable, FAKE_KUBECTL))
        os.chmod(shim, 0o755)
        container = {"name": "inference-server", "image": "ghcr.io/x/inference-server:harness-v2",
                     "command": ["taskset", "-c", "12-15", "stt-inference-server"],
                     "env": [{"name": "CPU_PASSES", "value": "4"}, {"name": "MODEL_DELAY_MS", "value": "75"}]}  # fmt: skip
        self.inference = [ca.fake_pod("inf-%d" % i, "stt-bench", [container], "cezar-4090") for i in range(3)]
        self.gateway = gateway_pod()
        self.loadgen = ca.fake_pod("job-pod", "stt-bench", [{"name": "loadgen"}], "cezar-4090")
        self.foreign = ca.fake_pod("vllm-1", "llm-lab", [{"name": "c"}], "cezar-4090")
        self.write("logs.txt", "::recorder-start::\n::oom-kill::0\n::loadgen-exit::0\n")
        self.write("top.txt", "llm-lab vllm-1 1362m 19101Mi\n")
        for pod in self.inference:
            self.write("ledger-%s.bin" % pod["metadata"]["name"], ledger_bytes(0), binary=True)
        self.write("out/loadgen.stderr", "recorder said hello\n")

    def write(self, name, data, binary=False):
        with open(os.path.join(self.dir, name), "wb" if binary else "w") as fh:
            fh.write(data)

    def calls(self):
        with open(os.path.join(self.dir, "calls.log")) as fh:
            return [json.loads(line) for line in fh]


@unittest.skipUnless(HAVE_STT_EVAL, "target/release/stt-eval not built")
class EndToEndTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.cluster = FakeCluster(self.tmp.name)
        self.publish()
        self.old_path = os.environ["PATH"]
        os.environ["PATH"] = os.path.join(self.cluster.dir, "bin") + os.pathsep + self.old_path
        os.environ["FAKE_KUBE_DIR"] = self.cluster.dir
        self.addCleanup(self.restore)
        self.attempt_id = "rust-1vcpu-3-20261215T000000Z-abc123"

    def publish(self):
        c = self.cluster
        c.write("pods.json", json.dumps({
            "app=stt-rust-axum-gateway": [c.gateway],
            "app=stt-inference-server": c.inference,
            "job-name": [c.loadgen],
            # The Job's pod is not on the node until the Job is applied.
            "node": [c.gateway, *c.inference, c.foreign],
        }))  # fmt: skip

    def restore(self):
        os.environ["PATH"] = self.old_path
        os.environ.pop("FAKE_KUBE_DIR", None)

    def run_attempt(self, *extra):
        argv = ["--campaign", "e2e", "--out-root", os.path.join(self.tmp.name, "results"), "--key", "rust",
                "--sessions", "3", "--loadgen-image", IMAGE, "--inference-tag", "harness-v2",
                "--ramp-secs", "0", "--spread-ms", "0", "--warmup-secs", "0", "--measure-secs", "1",
                "--margin-secs", "0", "--drain-secs", "0", "--attempt-id", self.attempt_id,
                "--bin-dir", BIN_DIR, *extra]  # fmt: skip
        cfg = ca.finalize_config(ca.build_parser().parse_args(argv))
        return ca.run_attempt(cfg, log=io.StringIO())

    def read(self, result, name):
        with open(os.path.join(result["attempt_dir"], name)) as fh:
            return json.load(fh)

    def test_recorder_that_wrote_nothing_is_sealed_and_invalid(self):
        result = self.run_attempt()
        self.assertEqual(result["verdict"], "INVALID")
        self.assertFalse(any(code.startswith("runner:") for code in result["reason_codes"]))
        runner = self.read(result, "runner.json")
        self.assertEqual(la.load_golden()._runner_key_defects(runner), [])
        self.assertEqual(runner["inference"]["ledgers"], ["ledger-0.bin", "ledger-1.bin", "ledger-2.bin"])
        self.assertEqual(runner["inference"]["replicas"], 3)
        self.assertEqual(runner["inference"]["affinity"], "12-15")
        self.assertEqual(runner["gateway"]["cpu_limit"], "1")
        self.assertEqual(runner["gateway"]["affinity"], "0,2")
        self.assertEqual(runner["loadgen"], {"exit_code": 0, "reason": "Completed",
                                             "image_digest": "sha256:" + "0" * 64})  # fmt: skip
        self.assertEqual(runner["node"]["foreign_pods"], ["llm-lab/vllm-1"])
        self.assertEqual(runner["expected"], {"cpu_passes": 4, "model_delay_ms": 75})
        self.assertEqual(runner["shape"], "1vcpu")
        cluster = self.read(result, "cluster.json")
        self.assertEqual(cluster["foreign_pods"], [{"pod": "llm-lab/vllm-1", "cpu_millicores": 1362}])
        self.assertEqual(cluster["runner_invalid"], [])
        self.assertNotIn(runner["run_secret"], json.dumps(cluster))
        # Sealed: the manifest covers every file, and the judge's complaint is
        # about the missing recorder evidence, not about the runner's files.
        manifest = self.read(result, "RUN_MANIFEST.json")
        self.assertEqual(manifest, la.build_manifest(result["attempt_dir"], {
            "ledger-0.bin": 0, "ledger-1.bin": 0, "ledger-2.bin": 0}))  # fmt: skip
        self.assertIn("cluster.json", manifest["files"])
        self.assertIn("loadgen.log", manifest["files"])
        with open(os.path.join(result["attempt_dir"], "loadgen.log")) as fh:
            log = fh.read()
        self.assertIn("recorder said hello", log)
        self.assertIn("::loadgen-exit::0", log)
        with open(result["verdict_file"]) as fh:
            details = " ".join(r.get("detail", "") for r in json.load(fh)["reasons"])
        self.assertNotIn("runner.json keys", details)
        self.assertNotIn("cluster.json", details)
        # Every replica got the epoch, with the secret; the Job did not.
        for pod in self.cluster.inference:
            with open(os.path.join(self.cluster.dir, "epoch-%s.json" % pod["metadata"]["name"])) as fh:
                epoch = json.load(fh)
            self.assertEqual(epoch["attempt_id"], self.attempt_id)
            self.assertEqual(epoch["run_secret"], runner["run_secret"])
            self.assertEqual(epoch["delay_seed"], runner["workload_seed"])
        with open(os.path.join(self.cluster.dir, "job.json")) as fh:
            self.assertNotIn(runner["run_secret"], fh.read())
        self.assertFalse(os.path.exists(os.path.join(os.path.dirname(result["attempt_dir"]),
                                                     ".scratch-" + self.attempt_id)))  # fmt: skip

    def test_every_mutation_stays_in_the_namespace(self):
        self.run_attempt()
        verbs = set()
        for call in self.cluster.calls():
            rest = [word for word in call if not word.startswith("--request-timeout")]
            verb = next(w for i, w in enumerate(rest) if w not in ("--context", "-n")
                        and (i == 0 or rest[i - 1] not in ("--context", "-n")))  # fmt: skip
            verbs.add(verb)
            if verb in ("apply", "delete", "exec"):
                self.assertEqual(call[call.index("-n") + 1], "stt-bench", call)
        self.assertEqual(verbs, {"get", "top", "proxy", "apply", "logs", "exec", "delete", "wait"})
        # An attempt directory is never overwritten.
        with self.assertRaises(ca.RunnerError):
            self.run_attempt()

    def test_failed_recorder_is_collected_and_invalid(self):
        self.cluster.write("logs.txt", "::recorder-start::\n::oom-kill::1\n::loadgen-exit::137\n")
        os.makedirs(os.path.join(self.cluster.dir, "out", self.attempt_id))
        self.cluster.write("out/%s/run.json" % self.attempt_id, '{"completed": false}')
        result = self.run_attempt()
        self.assertEqual(result["verdict"], "INVALID")
        self.assertEqual(result["loadgen"], {"exit_code": 137, "reason": "OOMKilled"})
        self.assertIn("loadgen_exit", result["reason_codes"])
        self.assertTrue(os.path.isfile(os.path.join(result["attempt_dir"], "run.json")))
        self.assertIn("run.json", self.read(result, "RUN_MANIFEST.json")["files"])

    def test_pod_gone_before_collection_is_sealed_and_invalid(self):
        self.cluster.write("logs.txt", "::recorder-start::\n")
        self.cluster.loadgen["status"]["phase"] = "Failed"
        self.cluster.loadgen["status"]["containerStatuses"][0]["state"] = {
            "terminated": {"exitCode": 137, "reason": "OOMKilled"}}  # fmt: skip
        self.publish()
        result = self.run_attempt()
        self.assertEqual(result["verdict"], "INVALID")
        self.assertEqual(result["loadgen"], {"exit_code": 137, "reason": "OOMKilled"})
        self.assertNotIn(["exec"], [[w for w in call if w == "exec"] for call in self.cluster.calls()])

    def test_damaged_transfer_is_retried_then_sealed_as_received(self):
        os.makedirs(os.path.join(self.cluster.dir, "out", self.attempt_id))
        self.cluster.write("out/%s/frames.bin" % self.attempt_id, "abc")
        self.cluster.write("out/%s/LOADGEN_MANIFEST.json" % self.attempt_id, json.dumps(
            {"format": "stt-manifest/1", "files": {"frames.bin": {"bytes": 3, "sha256": "00", "records": 0}}}))  # fmt: skip
        real_sleep, ca.time.sleep = ca.time.sleep, lambda _secs: None
        try:
            result = self.run_attempt()
        finally:
            ca.time.sleep = real_sleep
        transfer = self.read(result, "cluster.json")["loadgen"]["transfer"]
        self.assertEqual(transfer["tries"], ca.STREAM_TRIES)
        self.assertIn("frames.bin", transfer["error"])
        self.assertEqual(result["verdict"], "INVALID")
        self.assertTrue(os.path.isfile(os.path.join(result["attempt_dir"], "frames.bin")))

    def test_replica_that_does_not_take_the_epoch_stops_the_attempt(self):
        self.cluster.write("forget-inf-1", "")  # that replica never echoes the attempt id
        with self.assertRaisesRegex(ca.RunnerError, "inf-1 did not take the epoch"):
            self.run_attempt()
        self.assertFalse(os.path.exists(os.path.join(self.cluster.dir, "job.json")))

    def test_restarted_inference_replica_invalidates_at_runner_level(self):
        real = ca.Attempt.watch

        def restart_during_run(attempt, pod_name, started):
            self.cluster.inference[2]["status"]["containerStatuses"][0]["restartCount"] = 1
            self.publish()
            return real(attempt, pod_name, started)

        ca.Attempt.watch = restart_during_run
        try:
            result = self.run_attempt()
        finally:
            ca.Attempt.watch = real
        self.assertEqual(result["verdict"], "INVALID")
        self.assertIn("runner:inference_pod_restarted", result["reason_codes"])
        self.assertFalse(result["publication_eligible"])
        self.assertEqual(self.read(result, "runner.json")["inference"]["ledgers"], [])
        self.assertEqual(self.read(result, "cluster.json")["runner_invalid"], ["inference_pod_restarted"])

    def test_gateway_restart_is_recorded(self):
        real = ca.Attempt.watch

        def restart_during_run(attempt, pod_name, started):
            self.cluster.gateway["status"]["containerStatuses"][0]["restartCount"] = 1
            self.publish()
            return real(attempt, pod_name, started)

        ca.Attempt.watch = restart_during_run
        try:
            result = self.run_attempt()
        finally:
            ca.Attempt.watch = real
        self.assertEqual(result["gateway_restarts"], [0, 1])
        self.assertIn("gateway_restarted", result["reason_codes"])

    def test_refusals_before_anything_is_created(self):
        stray = ca.fake_pod("stt-loadgen-old", "stt-bench", [{"name": "loadgen"}], "cezar-4090")
        self.cluster.write("pods.json", json.dumps({
            "app=stt-rust-axum-gateway": [self.cluster.gateway],
            "app=stt-inference-server": self.cluster.inference,
            "node": [self.cluster.gateway, *self.cluster.inference, stray],
        }))  # fmt: skip
        with self.assertRaisesRegex(ca.RunnerError, "other bench pods"):
            self.run_attempt()
        self.publish()
        with self.assertRaisesRegex(ca.RunnerError, "do not run tag"):
            self.run_attempt("--inference-tag", "something-else")
        self.assertFalse(os.path.exists(os.path.join(self.cluster.dir, "job.json")))
        self.assertFalse(os.path.exists(os.path.join(self.tmp.name, "results", "e2e", self.attempt_id)))


class DryRunTests(unittest.TestCase):
    def test_dry_run_prints_and_executes_nothing(self):
        real_run, real_popen = ca.subprocess.run, ca.subprocess.Popen

        def forbidden(*_args, **_kw):
            raise AssertionError("dry-run executed a command")

        out = io.StringIO()
        ca.subprocess.run = ca.subprocess.Popen = forbidden
        try:
            with tempfile.TemporaryDirectory() as tmp, contextlib.redirect_stdout(out):
                cfg = config("--dry-run", "--out-root", tmp)
                attempt = ca.Attempt(cfg, log=io.StringIO())
                attempt.kube.out = out
                self.assertIsNone(attempt.run())
                self.assertEqual(os.listdir(tmp), [])
        finally:
            ca.subprocess.run, ca.subprocess.Popen = real_run, real_popen
        text = out.getvalue()
        for needle in ("apply -f -", '"kind": "Job"', "/proxy/admin/epoch", "/proxy/admin/ledger",
                       "<inference-pod-2>:9001", "exec '<loadgen-pod>' -c loadgen -- sh -c",
                       "delete job stt-loadgen-v2-rust-1vcpu-200-", "metrics/cadvisor", "top pod -A"):  # fmt: skip
            self.assertIn(needle, text)
        self.assertIn('"run_secret": "<redacted>"', text)
        self.assertNotRegex(text, r'"run_secret": "0x')


# ── the bisect driver's glue ────────────────────────────────────────────────


class DriverTests(unittest.TestCase):
    """Driver.run with the cluster faked out at three seams: sweep.Sweep's
    helm / wait_ready, sweep.kubectl, and cluster_attempt.run_attempt. Without
    the kubectl one, fresh_gateway deletes the gateway pod in the live cluster."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.helm_calls = []
        self.kubectl_calls = []
        self.saved = (sweep.Sweep.helm, sweep.Sweep.wait_ready, ca.run_attempt, bv.time.sleep,
                      la.require_binary, sweep.kubectl)  # fmt: skip
        sweep.Sweep.helm = lambda sw, key, replicas, extra=(): self.helm_calls.append(
            (key, replicas, tuple(extra), tuple(sw.values)))
        sweep.Sweep.wait_ready = lambda sw, svc, timeout=300: (True, 0, None, "cezar-4090")
        bv.time.sleep = lambda _secs: None
        la.require_binary = lambda *a, **k: "stt-eval"

        def fake_kubectl(*args):
            self.kubectl_calls.append(args)
            return subprocess.CompletedProcess(args, 0, stdout="", stderr="")

        sweep.kubectl = fake_kubectl
        self.addCleanup(self.restore)

    def restore(self):
        (sweep.Sweep.helm, sweep.Sweep.wait_ready, ca.run_attempt, bv.time.sleep,
         la.require_binary, sweep.kubectl) = self.saved  # fmt: skip

    def fake_attempts(self, behave):
        """`behave(sessions, nth call at that count)` -> (verdict, cores,
        service_p50, codes, last_reason)."""
        seen = {}

        def run_attempt(cfg, log=None):
            n = cfg.sessions
            seen[n] = seen.get(n, 0) + 1
            verdict, cores, service, codes, last = behave(n, seen[n])
            attempt_id = "%s-%d-x-%06x" % (cfg.label, n, len(self.points()) + 1)
            attempt_dir = os.path.join(cfg.out_root, cfg.campaign, attempt_id)
            os.makedirs(os.path.join(attempt_dir, "verdicts"))
            doc = verdict_doc(verdict, service_p50=service, gates=("newest_p95_ms",) if verdict == "FAIL" else ())
            doc["attempt_id"] = attempt_id
            verdict_file = os.path.join(attempt_dir, "verdicts", "stt-eval-abc.json")
            for path, obj in ((verdict_file, doc), (os.path.join(attempt_dir, "cluster.json"), cluster_doc(cores))):
                with open(path, "w") as fh:
                    json.dump(obj, fh)
            with open(os.path.join(attempt_dir, "frames.bin"), "wb") as fh:
                fh.write(b"\0" * 20_000)
            la.seal(attempt_dir)
            self.made.append(attempt_dir)
            return {"attempt_id": attempt_id, "attempt_dir": attempt_dir, "sessions": n, "verdict": verdict,
                    "judge_verdict": verdict, "reason_codes": list(codes), "publication_eligible": False,
                    "verdict_file": verdict_file, "loadgen": {"exit_code": 0, "reason": "Completed"},
                    "gateway_restarts": [0, 0], "gateway_last_reason": last, "cpu": {}, "foreign_pods": [],
                    "newest_p50_ms": 100.0, "run_secs": 100.0, "judge_secs": 1.0, "dir_bytes": 20_000}  # fmt: skip

        self.made = []
        ca.run_attempt = run_attempt

    def points(self):
        path = os.path.join(self.tmp.name, "c", "rust.points.jsonl")
        if not os.path.exists(path):
            return []
        with open(path) as fh:
            return [json.loads(line) for line in fh]

    def drive(self, *extra):
        argv = ["rust", "--campaign", "c", "--out-root", self.tmp.name, "--image-tag", "colocated-rerun",
                "--inference-tag", "harness-v2", "--loadgen-image", IMAGE, *extra]  # fmt: skip
        out = io.StringIO()
        code = bv.Driver(bv.build_parser().parse_args(argv), out=out).run()
        with open(os.path.join(self.tmp.name, "c", "rust.result.json")) as fh:
            return code, json.load(fh), out.getvalue()

    def test_full_run_writes_result_and_scales_down(self):
        def behave(n, _nth):
            cores = min(1.0, n / 3300)
            return ("PASS" if n <= 3275 else "FAIL", cores, 80.0, [] if n <= 3275 else ["gate_newest_p95"], None)

        self.fake_attempts(behave)
        code, result, out = self.drive()
        self.assertEqual(code, 0)
        self.assertEqual((result["confirmed"], result["first_fail"], result["bounded_by"]), (3200, 3300, "gateway"))
        # Every point after the first starts on a fresh pod.
        deletes = [call for call in self.kubectl_calls if call[:2] == ("delete", "pod")]
        self.assertEqual(len(deletes), len(self.points()) - 1)
        self.assertEqual(result["baseline_point"]["sessions"], 800)
        self.assertEqual(result["bottleneck"]["confirmed"]["attribution"], "gateway")  # 97 % of the limit
        fail = result["bottleneck"]["first_fail"]
        self.assertEqual((fail["attribution"], fail["failed_gates"], fail["sessions"]),
                         ("gateway", ["newest_p95_ms"], 3300))  # fmt: skip
        self.assertEqual(fail["simulator"]["growth"]["service_p50_ms"], 1.0)
        self.assertEqual(result["attempts"], len(self.points()))
        self.assertEqual(result["attempts"], 6)
        self.assertTrue(out.startswith("BUDGET rust: prior 3250, ~7 points"))
        # Deployed with the 1-vCPU value files plus the inference overlay, and
        # scaled to 0 at the end.
        self.assertEqual([(key, replicas) for key, replicas, _e, _v in self.helm_calls], [("rust", 1), ("rust", 0)])
        values = self.helm_calls[0][3]
        self.assertTrue(values[0].endswith("charts/stt-bench/values-colocated.yaml"))
        self.assertTrue(values[1].endswith("scripts/bench/homelab/values-1vcpu.yaml"))
        with open(values[2]) as fh:
            self.assertEqual(json.load(fh), {"inference": {"imageTag": "harness-v2", "adminPort": 9001}})
        # Evidence (3200 x2, 3300) stays raw; the other points are packed.
        packed = sorted(p["sessions"] for p in self.points()
                        if os.path.exists(os.path.join(self.tmp.name, "c", p["attempt_dir"], "bulk.tar.xz")))  # fmt: skip
        self.assertEqual(packed, [800, 3400, 3700])
        self.assertGreater(result["packed_bytes_saved"], 0)

    def test_two_vcpu_key_passes_its_helm_extras(self):
        self.fake_attempts(lambda n, _nth: ("PASS", 0.5, 80.0, [], None))
        argv = ["rust-2vcpu", "--campaign", "c", "--out-root", self.tmp.name, "--image-tag", "t",
                "--inference-tag", "harness-v2", "--loadgen-image", IMAGE, "--max-points", "2"]  # fmt: skip
        bv.Driver(bv.build_parser().parse_args(argv), out=io.StringIO()).run()
        key, replicas, extra, _values = self.helm_calls[0]
        self.assertEqual((key, replicas), ("rust", 1))
        self.assertEqual(extra, ("resources.requests.cpu=2", "resources.limits.cpu=2", "env.WORKER_THREADS=2"))
        self.assertEqual(self.helm_calls[-1][:2], ("rust", 0))

    def test_simulator_and_oom_attribution_and_harness_cap(self):
        def behave(n, _nth):
            if n <= 3200:
                return ("PASS", 0.5, 80.0, [], None)
            if n == 3300:
                return ("FAIL", 0.99, 200.0, ["gate_newest_p95"], None)  # simulator 2.5x slower
            return ("INVALID", 0.3, 80.0, ["gateway_restarted"], "OOMKilled")

        self.fake_attempts(behave)
        _code, result, _out = self.drive()
        self.assertEqual(result["confirmed"], 3200)
        self.assertEqual(result["bottleneck"]["first_fail"]["attribution"], "simulator")
        oom = [p for p in self.points() if p["oom"]]
        self.assertTrue(oom)
        self.assertEqual({p["verdict"] for p in oom}, {"FAIL"})
        self.assertEqual({p["bottleneck"]["attribution"] for p in oom}, {"gateway"})
        self.assertEqual(result["harness_capped"], [])

    def test_invalid_points_are_harness_capped_and_kept_raw(self):
        def behave(n, _nth):
            return ("PASS", 0.5, 80.0, [], None) if n <= 3200 else ("INVALID", 0.5, 80.0, ["harness_lag"], None)

        self.fake_attempts(behave)
        _code, result, _out = self.drive()
        self.assertEqual((result["confirmed"], result["first_fail"], result["bounded_by"]), (3200, None, "harness"))
        self.assertEqual(result["bottleneck"]["first_harness_capped"]["attribution"], "harness")
        self.assertIsNone(result["bottleneck"]["first_fail"])
        for point in self.points():
            packed = os.path.exists(os.path.join(self.tmp.name, "c", point["attempt_dir"], "bulk.tar.xz"))
            self.assertEqual(packed, point["sessions"] == 800, point["sessions"])

    def test_runner_error_aborts_but_still_scales_down_and_reports(self):
        def behave(n, _nth):
            if n > 3200:
                raise ca.RunnerError("loadgen image cannot be pulled")
            return ("PASS", 0.5, 80.0, [], None)

        self.fake_attempts(behave)
        code, result, out = self.drive()
        self.assertEqual(code, 2)
        self.assertEqual(result["aborted"], "loadgen image cannot be pulled")
        self.assertIsNone(result["confirmed"])  # 3200 passed once only
        self.assertEqual(self.helm_calls[-1][:2], ("rust", 0))
        self.assertIn("ABORT", out)

    def test_scale_down_happens_when_the_search_crashes(self):
        def behave(_n, _nth):
            raise KeyError("bug")

        self.fake_attempts(behave)
        with self.assertRaises(KeyError):
            self.drive()
        self.assertEqual(self.helm_calls[-1][:2], ("rust", 0))

    def test_dry_run_prints_budget_helm_and_one_point(self):
        real_sh = sweep.sh
        self.restore()  # the real Sweep.helm, printing through the patched sweep.sh
        out = io.StringIO()
        argv = ["rust", "--campaign", "c", "--out-root", self.tmp.name, "--image-tag", "colocated-rerun",
                "--inference-tag", "harness-v2", "--loadgen-image", IMAGE, "--dry-run"]  # fmt: skip
        try:
            with contextlib.redirect_stdout(out):
                code = bv.Driver(bv.build_parser().parse_args(argv), out=out).run()
        finally:
            sweep.sh = real_sh
        text = out.getvalue()
        self.assertEqual(code, 0)
        self.assertEqual(os.listdir(self.tmp.name), [])
        self.assertTrue(text.startswith("BUDGET rust: prior 3250"))
        helm = [line for line in text.splitlines() if line.startswith("+ helm ")]
        self.assertEqual(len(helm), 2)
        self.assertIn("--set gateways.rust.replicas=1", helm[0])
        self.assertIn("--set images.tag=colocated-rerun", helm[0])
        self.assertIn("rust.inference-values.json", helm[0])
        self.assertIn("--set gateways.rust.replicas=0", helm[1])
        self.assertIn("--sessions 3250", text)


if __name__ == "__main__":
    unittest.main()
