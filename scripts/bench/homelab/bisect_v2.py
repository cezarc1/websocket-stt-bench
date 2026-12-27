#!/usr/bin/env python3
"""Capacity bisect for ONE gateway shape with the record-then-judge harness.

Deploys the gateway (sweep.py's helm logic, imported), finds the highest
session count that passes with as few points as possible, says what bounded
it, and scales the gateway back to 0 in `finally`. Every point is one sealed
attempt made by cluster_attempt.py and judged by the local stt-eval.

  scripts/bench/homelab/bisect_v2.py --campaign run10 --image-tag colocated-rerun \
      --inference-tag harness-v2 \
      --loadgen-image ghcr.io/cezarc1/websocket-stt-bench/loadgen:harness-v2 rust

Search (class `Search`; step sizes are sweep.py's 25 / 50 / 100):
  1. baseline: one point at 25 % of the prior. It is the "lowest-load point"
     every bottleneck block is compared with, and a known pass below the edge.
  2. probe the prior. PASS -> walk up x1.15; otherwise walk down x0.85. After
     two moves in one direction the prior was badly off, so the walk stops
     being polite: upwards the factor is squared on each further move
     (capped at 3x the prior), downwards the search bisects between the
     baseline pass and the lowest non-pass instead of walking on.
  3. bisect the bracket until it is one step wide.
  4. confirm: repeat the highest passing point once. The reported capacity is
     the highest session count with 2 passes and 0 fails; a point with both
     is "borderline" and the search steps down one step and tries again.
An INVALID point (the measurement failed, not the gateway) is re-run once.
If it is INVALID again it is recorded as harness-capped: it steers the search
downwards like a fail but is never counted as a pass or a fail, and if it lies
below every real fail the result says `bounded_by: "harness"` (sweep.py's
`summarize_runs`, imported). One exception, as in sweep.py: a gateway that was
OOM-killed during the point failed at that load; that is a FAIL, not a retry.

Outputs in results/homelab/v2/<campaign>/: `<key>.points.jsonl` (one line per
attempt), `<key>.result.json`, `<key>.log`, and the attempt directories.

Bottleneck block (for the confirmed point and the first failing point; built
from the verdict, cluster.json and the baseline point by `bottleneck`), and a
one-word attribution by this rule, first match wins (`attribute`):

  harness    the point is INVALID, or harness-attributed send lag p99 is at or
             above HARNESS_LAG_NEAR (80 %) of the SLO's harness_lag_p99_ms,
             or the loadgen pod itself was CPU-bound (throttled in more than
             LOADGEN_THROTTLED of periods, or using more than LOADGEN_CPU_NEAR
             of its CPUs; sweep.py's `loadgen_bound`).
  simulator  simulator queue p99, service p50 or service p99 is more than
             SIM_GROWTH (1.5x) its value at the baseline point (queue times
             under SIM_QUEUE_FLOOR_MS count as that floor, so noise around
             zero is not "growth"). Needs a baseline; without one this branch
             cannot match.
  gateway    gateway CPU at or above GATEWAY_CPU_NEAR (90 %) of its limit, or
             CFS-throttled in at least GATEWAY_THROTTLED (5 %) of periods.
             Reaching this branch already means harness lag and simulator
             times were within the bounds above.
  unclear    none of the above (for example a latency gate failed while the
             gateway had CPU to spare).

Artifact size: an attempt is ~72 KB per session raw (648 MB at 9,000). After
the search, attempts that are not evidence for the result (not the confirmed
point, the first fail, borderline or INVALID) have their bulk files packed
losslessly into `bulk.tar.xz` inside the attempt directory (~4x smaller;
`PACKED.json` says how to restore them for a replay). `--pack none` keeps
everything raw, `--pack all` packs every attempt.

`--dry-run` prints the budget, the helm commands and one point's kubectl
commands, and executes nothing. Standard library only.
"""

import argparse
import copy
import hashlib
import json
import math
import os
import shlex
import shutil
import signal
import subprocess
import sys
import tarfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import cluster_attempt as ca  # noqa: E402
import sweep  # noqa: E402

la = ca.la

# ── attribution rule (see the module docstring) ─────────────────────────────
HARNESS_LAG_NEAR = 0.8
LOADGEN_THROTTLED = 0.02
LOADGEN_CPU_NEAR = 0.85
SIM_GROWTH = 1.5
SIM_QUEUE_FLOOR_MS = 2.0
GATEWAY_CPU_NEAR = 0.9
GATEWAY_THROTTLED = 0.05

UP, DOWN, UP_CAP = 1.15, 0.85, 3.0
POLITE_MOVES = 2
BASELINE_FRACTION = 0.25
BULK_FILES = ("frames.bin", "inbound.bin", "sessions.jsonl")
# Per point, on top of the plan: Job start, collection, ledgers, judge.
POINT_OVERHEAD_SECS = 40
FRESH_POD_SECS = 25  # budget: delete, reschedule, readiness
FRESH_POD_SETTLE_SECS = 10  # same pause the first point gets after scale-up


# ── search ──────────────────────────────────────────────────────────────────


class BudgetExhausted(Exception):
    pass


def rnd(n, step):
    return max(step, int(round(n / step) * step))


class Search:
    """The bracket / bisect / confirm search over a point function.

    `point_fn(sessions)` runs one attempt and returns "PASS", "FAIL" or
    "INVALID". `runs[n]` holds one outcome per (retried) point: True, False,
    or None for a point that was INVALID twice.
    """

    def __init__(self, point_fn, step_for=sweep.Sweep.step_for, max_points=30, log=None):
        self.point_fn = point_fn
        self.step_for = step_for
        self.max_points = max_points
        self.log = log or (lambda message: None)
        self.runs = {}
        self.calls = []  # every raw call: (sessions, verdict)
        self.exhausted = False

    def _call(self, n):
        if len(self.calls) >= self.max_points:
            raise BudgetExhausted
        verdict = self.point_fn(n)
        self.calls.append((n, verdict))
        return verdict

    def outcome(self, n):
        """One more outcome for `n`; an INVALID point is re-run once."""
        verdict = self._call(n)
        if verdict == "INVALID":
            verdict = self._call(n)
        result = {"PASS": True, "FAIL": False}.get(verdict)
        self.runs.setdefault(n, []).append(result)
        return result

    def probe(self, n):
        """The first outcome for `n`, running it only if it has none yet."""
        return self.runs[n][0] if self.runs.get(n) else self.outcome(n)

    def run(self, prior, baseline=True):
        """Returns `(confirmed, runs)`; `confirmed` is None if nothing has
        2 passes and 0 fails."""
        confirmed = None
        try:
            lo, hi = self._bracket(prior, baseline)
            lo, hi = self._bisect(lo, hi)
            confirmed = self._confirm(lo)
        except BudgetExhausted:
            self.exhausted = True
            self.log("point budget (%d) exhausted; reporting what was measured" % self.max_points)
        return confirmed, self.runs

    def _bracket(self, prior, baseline):
        step = self.step_for(prior)
        floor = None
        if baseline:
            low = rnd(prior * BASELINE_FRACTION, self.step_for(prior * BASELINE_FRACTION))
            if self.probe(low):
                floor = low
        n = rnd(prior, step)
        lo = hi = None
        moves = 0
        if self.probe(n):
            lo, factor = n, UP
            while hi is None and n < prior * UP_CAP:
                # Rounding to the step can return n itself; always move a full step.
                n = max(rnd(min(n * factor, prior * UP_CAP), step), n + step)
                moves += 1
                if moves >= POLITE_MOVES:
                    factor *= factor
                if self.probe(n):
                    lo = n
                else:
                    hi = n
        else:
            hi = n
            while lo is None and n > step:
                if moves >= POLITE_MOVES and floor is not None and floor < hi:
                    lo = floor  # bisect between the baseline pass and hi
                    break
                n = min(rnd(n * DOWN, step), n - step)
                if n < step:
                    break
                moves += 1
                if self.probe(n):
                    lo = n
                else:
                    hi = n
            if lo is None and floor is not None and floor < hi:
                lo = floor
        return lo, hi

    def _bisect(self, lo, hi):
        while lo is not None and hi is not None and hi - lo > self.step_for(lo):
            mid = rnd((lo + hi) / 2, self.step_for(lo))
            if mid <= lo or mid >= hi:
                break
            if self.probe(mid):
                lo = mid
            else:
                hi = mid
        return lo, hi

    def _confirm(self, lo):
        """Walk down from the highest pass, one step at a time, until a point
        has 2 passes and 0 fails (so the confirmed capacity always sits one
        step below an unconfirmed point)."""
        candidate = lo
        while candidate is not None and candidate > 0:
            while True:
                outcomes = self.runs.get(candidate, [])
                if False in outcomes or None in outcomes or outcomes.count(True) >= 2:
                    break
                self.outcome(candidate)
            if all(outcome is True for outcome in outcomes):
                return candidate
            kind = "borderline" if True in outcomes and False in outcomes else "not confirmed"
            self.log("%d %s %s" % (candidate, kind, outcomes))
            candidate -= self.step_for(candidate - 1)
        return None


def expected_points(prior, step_for=sweep.Sweep.step_for):
    """Points a search takes when the prior is within 15 % of the edge:
    baseline, the prior, one bracket move, the bisect, one confirm.

    >>> expected_points(3250), expected_points(1000), expected_points(200)
    (7, 6, 4)
    """
    step = step_for(prior)
    width = max(step, rnd(prior * (UP - 1), step))
    return 4 + max(0, math.ceil(math.log2(width / step)))


# ── bottleneck block and attribution ────────────────────────────────────────


def _get(obj, *path):
    for key in path:
        obj = obj.get(key) if isinstance(obj, dict) else None
    return obj


def bottleneck(verdict, cluster, slo, baseline=None, gateway_oom=False):
    """Where the limit was at one point. `verdict` is the stt-eval verdict,
    `cluster` the attempt's cluster.json, `baseline` the block of the
    lowest-load point of the same sweep (or None)."""
    counts = verdict.get("counts") or {}
    late = _get(verdict, "harness", "late_frames_over_1ms")
    measured = counts.get("frames_measured")
    gateway_cpu = _get(cluster, "cpu", "gateway") or {}
    loadgen_cpu = _get(cluster, "cpu", "loadgen") or {}
    simulator = {
        "queue_p99_ms": _get(verdict, "witness", "queue_ms", "p99"),
        "service_p50_ms": _get(verdict, "witness", "service_ms", "p50"),
        "service_p99_ms": _get(verdict, "witness", "service_ms", "p99"),
    }
    block = {
        "attempt_id": verdict.get("attempt_id"),
        "verdict": verdict.get("verdict"),
        "runner_invalid": list(cluster.get("runner_invalid") or []),
        "failed_gates": sorted(g["name"] for g in verdict.get("gates") or [] if not g.get("pass")),
        "reason_codes": sorted(
            r["code"] for r in verdict.get("reasons") or [] if r.get("class") != "note"
        ),
        "gateway": {
            "cores_mean": gateway_cpu.get("cores_mean"),
            "cpu_limit_cores": gateway_cpu.get("cpu_limit_cores"),
            "cores_over_limit": gateway_cpu.get("cores_over_limit"),
            "throttled_fraction": gateway_cpu.get("throttled_fraction"),
            "oom_killed": bool(gateway_oom),
        },
        "harness": {
            "send_lag_p99_ms": _get(verdict, "harness", "send_lag_harness_ms", "p99"),
            "send_lag_limit_ms": _get(slo, "harness", "harness_lag_p99_ms"),
            "late_frames_over_1ms": late,
            "late_frame_share": round(late / measured, 9) if late is not None and measured else None,
            "loadgen_cores_mean": loadgen_cpu.get("cores_mean"),
            "loadgen_cpu": _get(cluster, "loadgen", "cpu"),
            "loadgen_throttled_fraction": loadgen_cpu.get("throttled_fraction"),
        },
        "simulator": dict(simulator, baseline=None, growth=None),
        "gateway_added_ms": {
            "p50": _get(verdict, "experience", "gateway_added_ms", "p50"),
            "p95": _get(verdict, "experience", "gateway_added_ms", "p95"),
        },
    }
    if baseline is not None:
        base = {key: baseline["simulator"].get(key) for key in simulator}
        block["simulator"]["baseline"] = dict(base, attempt_id=baseline.get("attempt_id"))
        block["simulator"]["growth"] = {key: _growth(key, simulator[key], base[key]) for key in simulator}
    block["attribution"], block["attribution_why"] = attribute(block)
    return block


def _growth(key, value, base):
    """`value / base`, with queue times floored at SIM_QUEUE_FLOOR_MS."""
    if value is None or base is None:
        return None
    if key == "queue_p99_ms":
        value, base = max(value, SIM_QUEUE_FLOOR_MS), max(base, SIM_QUEUE_FLOOR_MS)
    return round(value / base, 3) if base > 0 else None


def attribute(block):
    """One word for what bounded the point, and why (module docstring)."""
    harness, gateway = block["harness"], block["gateway"]
    if gateway.get("oom_killed"):
        # The judge calls a restarted gateway INVALID; running out of memory
        # at this load is the gateway's own limit (classify()).
        return "gateway", ["gateway was OOM-killed during the point"]
    why = []
    if block["verdict"] == "INVALID" or block.get("runner_invalid"):
        why.append("the attempt is INVALID")
    lag, limit = harness["send_lag_p99_ms"], harness["send_lag_limit_ms"]
    if lag is not None and limit and lag >= HARNESS_LAG_NEAR * limit:
        why.append("harness send lag p99 %.3f ms >= %.0f%% of %.1f ms" % (lag, HARNESS_LAG_NEAR * 100, limit))
    throttled = harness["loadgen_throttled_fraction"]
    if throttled is not None and throttled > LOADGEN_THROTTLED:
        why.append("loadgen throttled in %.1f%% of periods" % (throttled * 100))
    cores, cpus = harness["loadgen_cores_mean"], harness["loadgen_cpu"]
    if cores is not None and cpus and cores > LOADGEN_CPU_NEAR * cpus:
        why.append("loadgen used %.2f of %s CPUs" % (cores, cpus))
    if why:
        return "harness", why
    for key, growth in sorted((block["simulator"].get("growth") or {}).items()):
        if growth is not None and growth > SIM_GROWTH:
            why.append("simulator %s is %.2fx the baseline point" % (key, growth))
    if why:
        return "simulator", why
    ratio, gw_throttled = gateway["cores_over_limit"], gateway["throttled_fraction"]
    if ratio is not None and ratio >= GATEWAY_CPU_NEAR:
        why.append("gateway used %.0f%% of its CPU limit" % (ratio * 100))
    if gw_throttled is not None and gw_throttled >= GATEWAY_THROTTLED:
        why.append("gateway throttled in %.1f%% of periods" % (gw_throttled * 100))
    if why:
        return "gateway", why
    return "unclear", ["no rule matched (gateway CPU %s of limit, throttled %s)" % (ratio, gw_throttled)]


# ── artifact size ───────────────────────────────────────────────────────────


def pack_attempt(attempt_dir):
    """Losslessly pack an attempt's bulk files into `bulk.tar.xz` and remove
    the originals once the archive is verified against RUN_MANIFEST.json.
    Returns bytes saved (0 if there was nothing to pack)."""
    manifest_path = os.path.join(attempt_dir, "RUN_MANIFEST.json")
    archive = os.path.join(attempt_dir, "bulk.tar.xz")
    if os.path.exists(archive) or not os.path.isfile(manifest_path):
        return 0
    with open(manifest_path, "rb") as fh:
        sealed = json.load(fh)["files"]
    names = sorted(
        name for name in sealed
        if (name in BULK_FILES or (name.startswith("ledger-") and name.endswith(".bin")))
        and os.path.isfile(os.path.join(attempt_dir, name))
    )  # fmt: skip
    if not names:
        return 0
    before = sum(os.path.getsize(os.path.join(attempt_dir, name)) for name in names)
    with tarfile.open(archive + ".tmp", "w:xz", preset=1) as tar:
        for name in names:
            tar.add(os.path.join(attempt_dir, name), arcname=name)
    # Verify by reading the archive back: only then are the originals removed.
    with tarfile.open(archive + ".tmp", "r:xz") as tar:
        for name in names:
            digest = hashlib.sha256()
            member = tar.extractfile(name)
            for chunk in iter(lambda member=member: member.read(1 << 20), b""):
                digest.update(chunk)
            if digest.hexdigest() != sealed[name]["sha256"]:
                os.remove(archive + ".tmp")
                return 0  # the file on disk is not what was sealed: leave it alone
    os.replace(archive + ".tmp", archive)
    for name in names:
        os.remove(os.path.join(attempt_dir, name))
    la.write_atomic(
        os.path.join(attempt_dir, "PACKED.json"),
        la.dump_json({"files": names, "restore": "tar -xJf bulk.tar.xz   # in this directory, before stt-eval"}),
    )
    return before - os.path.getsize(archive)


def unpack_attempt(attempt_dir):
    """Restore what `pack_attempt` packed (the directory then replays)."""
    archive = os.path.join(attempt_dir, "bulk.tar.xz")
    with open(os.path.join(attempt_dir, "PACKED.json"), "rb") as fh:
        names = set(json.load(fh)["files"])
    with tarfile.open(archive, "r:xz") as tar:
        for member in tar:
            if member.name in names and member.isfile():
                with open(os.path.join(attempt_dir, member.name), "wb") as out:
                    shutil.copyfileobj(tar.extractfile(member), out, 1 << 20)
    os.remove(archive)
    os.remove(os.path.join(attempt_dir, "PACKED.json"))


def budget(prior, cfg, max_points):
    """Expected cost of one search, printed before it starts."""
    points = expected_points(prior)
    timing = {name: getattr(cfg, name) for name in
              ("ramp_secs", "spread_ms", "warmup_secs", "measure_secs", "margin_secs")}  # fmt: skip
    at_prior = ca.estimate_attempt_bytes(prior, **timing)
    low = ca.estimate_attempt_bytes(int(prior * BASELINE_FRACTION), **timing)
    per_point = 5 + la.plan_secs(cfg) + POINT_OVERHEAD_SECS + at_prior["stream"] / 20e6 + cfg.settle_secs
    if not getattr(cfg, "reuse_pod", False):
        per_point += FRESH_POD_SECS + FRESH_POD_SETTLE_SECS
    raw = low["raw"] + (points - 1) * at_prior["raw"]
    # Kept raw: two confirming attempts and the first fail; the rest packed.
    kept = 3 * at_prior["raw"] + (points - 4) * at_prior["packed"] + low["packed"]
    return {
        "expected_points": points,
        "max_points": max_points,
        "secs_per_point": round(per_point),
        "expected_wall_secs": round(points * per_point + 120),
        "max_wall_secs": round(max_points * per_point + 120),
        "expected_artifact_bytes_raw": raw,
        "expected_artifact_bytes_after_packing": kept,
        "bytes_per_point_at_prior": at_prior["raw"],
    }


def budget_line(key, prior, b):
    return (
        "BUDGET %s: prior %d, ~%d points (cap %d), ~%.0f min wall-clock (cap %.0f min, %d s/point), "
        "artifacts ~%.2f GB raw, ~%.2f GB kept after packing (%.0f MB per point at the prior)"
        % (key, prior, b["expected_points"], b["max_points"], b["expected_wall_secs"] / 60,
           b["max_wall_secs"] / 60, b["secs_per_point"], b["expected_artifact_bytes_raw"] / 1e9,
           b["expected_artifact_bytes_after_packing"] / 1e9, b["bytes_per_point_at_prior"] / 1e6)
    )  # fmt: skip


# ── the driver ──────────────────────────────────────────────────────────────


def classify(result):
    """Search verdict for one attempt result, and whether the gateway was
    OOM-killed. A gateway that ran out of memory at this load failed; any
    other INVALID is the measurement failing."""
    restarted = "gateway_restarted" in result["reason_codes"]
    if result["verdict"] == "INVALID" and restarted and result.get("gateway_last_reason") == "OOMKilled":
        return "FAIL", True
    return result["verdict"], False


class Driver:
    def __init__(self, args, out=sys.stdout):
        self.a = args
        self.out_stream = out
        self.dir = os.path.abspath(os.path.join(args.out_root, args.campaign))
        spec = sweep.ALL[args.key]
        self.svc, self.port = spec[0], spec[1]
        self.prior = args.prior or spec[2]
        self.chart_key, self.extra = (spec[3], spec[4]) if len(spec) > 3 else (args.key, [])
        if args.gateway_image_tag:
            # Only the server under test moves; the cpu-pin sidecar stays on --image-tag.
            self.extra = [*self.extra, f"imageTag={args.gateway_image_tag}"]
        self.points = []  # one record per attempt
        self.points_started = 0
        self.log_fh = None

    def log(self, message):
        line = "[%s] %s" % (time.strftime("%H:%M:%S"), message)
        print(line, file=self.out_stream, flush=True)
        if self.log_fh:
            self.log_fh.write(line + "\n")
            self.log_fh.flush()

    # -- deploy (sweep.py's helm logic) --------------------------------------
    def make_sweep(self):
        a = self.a
        values = os.path.join(self.dir, "%s.inference-values.json" % a.key)
        overlay = {"inference": {"imageTag": a.inference_tag, "adminPort": a.admin_port}}
        if a.inference_replicas:
            overlay["inference"]["replicas"] = a.inference_replicas
        if a.dry_run:
            print("+ write %s: %s" % (values, json.dumps(overlay)), file=self.out_stream)

            def show(argv, **_kw):
                print("+ " + shlex.join(argv), file=self.out_stream, flush=True)
                return subprocess.CompletedProcess(argv, 0, "", "")

            sweep.sh = show  # helm and kubectl calls inside sweep.py are printed, not run
            sw = object.__new__(sweep.Sweep)
            sw.a = argparse.Namespace(image_tag=a.image_tag, placement=a.placement)
            sw.values = [os.path.join(str(sweep.REPO), "charts/stt-bench", a.placement),
                         os.path.join(str(sweep.REPO), "scripts/bench/homelab/values-1vcpu.yaml")]  # fmt: skip
        else:
            sw = sweep.Sweep(argparse.Namespace(out=self.dir, image_tag=a.image_tag, placement=a.placement))
            # JSON is YAML. Keeps the inference server on the harness-v2 image
            # (and its admin port declared) on every helm upgrade of this run.
            la.write_atomic(values, la.dump_json(overlay))
        sw.values.append(values)
        return sw

    # -- one point -----------------------------------------------------------
    def point_config(self, sessions):
        cfg = copy.copy(self.a)
        cfg.key, cfg.sessions = self.a.key, sessions
        cfg.svc = cfg.port = cfg.label = cfg.attempt_id = None
        cfg.workload_seed = cfg.run_secret = None
        return ca.finalize_config(cfg)

    def fresh_gateway(self):
        """Replace the gateway pod so every attempt starts from the same state.

        A gateway that was overloaded by one probe can carry that into the
        next (C++ kept 3.9 GiB after one 8,600-session attempt in run10). The
        first point already has a new pod from the scale-up. Returns whether
        this point runs on a pod no earlier attempt has touched.
        """
        first, self.points_started = self.points_started == 0, self.points_started + 1
        if self.a.reuse_pod:
            return first
        if first or self.a.dry_run:
            return True
        r = sweep.kubectl("delete", "pod", "-l", "app=%s" % self.svc, "--wait=true", "--timeout=120s")
        if r.returncode != 0:
            raise ca.RunnerError("could not replace the %s pod: %s" % (self.svc, r.stderr.strip()[:200]))
        health = self.sw.wait_ready(self.svc)
        if not health or health[3] != self.a.node or health[1] != 0:
            raise ca.RunnerError("%s not ready on %s after pod replacement: %s" % (self.svc, self.a.node, health))
        time.sleep(FRESH_POD_SETTLE_SECS)
        return True

    def point(self, sessions):
        """Run one attempt; returns "PASS" / "FAIL" / "INVALID"."""
        fresh = self.fresh_gateway()
        if not self.a.dry_run:
            self.sw.wait_ready(self.svc)
            time.sleep(self.a.settle_secs)
        result = ca.run_attempt(self.point_config(sessions), log=self.log_fh or sys.stderr)
        verdict, oom = classify(result)
        with open(result["verdict_file"]) as fh:
            full = json.load(fh)
        with open(os.path.join(result["attempt_dir"], "cluster.json")) as fh:
            cluster = json.load(fh)
        record = {
            "key": self.a.key,
            "sessions": sessions,
            "verdict": verdict,
            "judge_verdict": result["judge_verdict"],
            "oom": oom,
            "reason_codes": result["reason_codes"],
            "attempt_id": result["attempt_id"],
            "attempt_dir": os.path.relpath(result["attempt_dir"], self.dir),
            "publication_eligible": result["publication_eligible"],
            "gateway_restarts": result["gateway_restarts"],
            "fresh_pod": fresh,
            "loadgen": result["loadgen"],
            "foreign_pods": result["foreign_pods"],
            "run_secs": result["run_secs"],
            "judge_secs": result["judge_secs"],
            "dir_bytes": result["dir_bytes"],
            "ts": time.time(),
            # No baseline yet: growth is filled in for the result's blocks.
            "bottleneck": bottleneck(full, cluster, self.slo, gateway_oom=oom),
        }
        self.points.append(record)
        self.points_fh.write(json.dumps(record, sort_keys=True) + "\n")
        self.points_fh.flush()
        b = record["bottleneck"]
        self.log(
            "%s %d %s %s | gw %s/%s cores thr %s | lag p99 %s ms | sim q99 %s svc50 %s ms | added p50 %s ms | %.0f s, %.0f MB"
            % (self.a.key, sessions, verdict + (" (gateway OOM)" if oom else ""),
               ",".join(result["reason_codes"]) or "-", b["gateway"]["cores_mean"],
               b["gateway"]["cpu_limit_cores"], b["gateway"]["throttled_fraction"],
               b["harness"]["send_lag_p99_ms"], b["simulator"]["queue_p99_ms"],
               b["simulator"]["service_p50_ms"], b["gateway_added_ms"]["p50"],
               result["run_secs"] + result["judge_secs"], result["dir_bytes"] / 1e6)
        )  # fmt: skip
        return verdict

    # -- result --------------------------------------------------------------
    def block_for(self, sessions, verdict, baseline):
        """The bottleneck block of the last attempt at `sessions` with
        `verdict`, recomputed against the baseline point."""
        match = [p for p in self.points if p["sessions"] == sessions and p["verdict"] == verdict]
        if not match:
            return None
        attempt_dir = os.path.join(self.dir, match[-1]["attempt_dir"])
        full, cluster = load_attempt(attempt_dir)
        block = bottleneck(full, cluster, self.slo, baseline, gateway_oom=match[-1]["oom"])
        block["sessions"] = sessions
        return block

    def result(self, confirmed, runs, search, aborted):
        summary = sweep.summarize_runs(runs, confirmed)
        valid = [p for p in self.points if p["verdict"] != "INVALID"]
        lowest = min(valid, key=lambda p: (p["sessions"], p["ts"])) if valid else None
        baseline = dict(lowest["bottleneck"], sessions=lowest["sessions"]) if lowest else None
        capped = summary["harness_capped"]
        return {
            "key": self.a.key,
            "prior": self.prior,
            "campaign": self.a.campaign,
            **summary,
            "first_fail": summary["first_solid_fail"],
            "runs": {str(n): outcomes for n, outcomes in sorted(runs.items())},
            "attempts": len(self.points),
            "budget_exhausted": search.exhausted,
            "aborted": aborted,
            "baseline_point": {"sessions": lowest["sessions"], "attempt_id": lowest["attempt_id"]}
            if lowest
            else None,
            "bottleneck": {
                "confirmed": self.block_for(confirmed, "PASS", baseline) if confirmed else None,
                "first_fail": self.block_for(summary["first_solid_fail"], "FAIL", baseline)
                if summary["first_solid_fail"]
                else None,
                "first_harness_capped": self.block_for(capped[0], "INVALID", baseline) if capped else None,
            },
            "attribution_rule": {
                "order": ["harness", "simulator", "gateway", "unclear"],
                "HARNESS_LAG_NEAR": HARNESS_LAG_NEAR,
                "LOADGEN_THROTTLED": LOADGEN_THROTTLED,
                "LOADGEN_CPU_NEAR": LOADGEN_CPU_NEAR,
                "SIM_GROWTH": SIM_GROWTH,
                "SIM_QUEUE_FLOOR_MS": SIM_QUEUE_FLOOR_MS,
                "GATEWAY_CPU_NEAR": GATEWAY_CPU_NEAR,
                "GATEWAY_THROTTLED": GATEWAY_THROTTLED,
            },
            "image_tag": self.a.image_tag,
            "inference_tag": self.a.inference_tag,
            "loadgen_image": self.a.loadgen_image,
            "placement": self.a.placement,
            "slo": self.slo.get("version"),
            "artifact_bytes": sum(p["dir_bytes"] for p in self.points),
        }

    def pack(self, result):
        if self.a.pack == "none":
            return 0
        keep = set()
        if self.a.pack == "other":
            evidence = {result["confirmed"], result["first_fail"], *(int(n) for n in result["borderline"])}
            keep = {
                p["attempt_dir"] for p in self.points
                if p["sessions"] in evidence or p["verdict"] == "INVALID"
            }  # fmt: skip
        saved = 0
        for point in self.points:
            if point["attempt_dir"] not in keep:
                saved += pack_attempt(os.path.join(self.dir, point["attempt_dir"]))
        return saved

    # -- everything ----------------------------------------------------------
    def run(self):
        a = self.a
        with open(a.slo) as fh:
            self.slo = json.load(fh)
        probe_cfg = self.point_config(self.prior)
        plan = budget(self.prior, probe_cfg, a.max_points)
        print(budget_line(a.key, self.prior, plan), file=self.out_stream, flush=True)
        if a.dry_run:
            self.sw = self.make_sweep()
            self.sw.helm(self.chart_key, 1, self.extra)
            print("# one point (every point runs these, with its own session count):", file=self.out_stream)
            ca.run_attempt(self.point_config(self.prior))
            self.sw.helm(self.chart_key, 0)
            return 0

        la.require_binary(a.bin_dir, "stt-eval", "cargo build --release --locked -p stt-loadgen")
        os.makedirs(self.dir, exist_ok=True)
        with open(os.path.join(self.dir, a.key + ".log"), "a") as self.log_fh, \
                open(os.path.join(self.dir, a.key + ".points.jsonl"), "a") as self.points_fh:  # fmt: skip
            try:
                return self.search_and_report(plan)
            finally:
                self.log_fh.flush()
                self.log_fh = None

    def search_and_report(self, plan):
        a = self.a
        self.log(budget_line(a.key, self.prior, plan))
        self.sw = self.make_sweep()
        search = Search(self.point, max_points=a.max_points, log=lambda m: self.log("%s %s" % (a.key, m)))
        confirmed, aborted = None, None
        try:
            self.log("=== %s: scale up (prior %d) tag=%s inference=%s ===" % (a.key, self.prior, a.image_tag, a.inference_tag))
            self.sw.helm(self.chart_key, 1, self.extra)
            health = self.sw.wait_ready(self.svc)
            if not health or health[3] != a.node:
                raise ca.RunnerError("%s not ready on %s: %s" % (self.svc, a.node, health))
            time.sleep(10)
            if a.points:
                # Probe mode: these loads once each, no search. Nothing is confirmed.
                for n in a.points:
                    search.outcome(n)
            else:
                confirmed, _runs = search.run(self.prior, baseline=not a.no_baseline)
        except ca.RunnerError as error:
            # No attempt could be started (image, epoch, placement): stop,
            # keep what was measured.
            aborted = str(error)
            self.log("%s ABORT: %s" % (a.key, error))
        finally:
            try:
                self.sw.helm(self.chart_key, 0)
                self.log("%s scaled to 0" % a.key)
            except Exception as error:  # noqa: BLE001
                self.log("%s SCALE-DOWN FAILED: %s" % (a.key, error))
        if aborted and confirmed is None and search.runs:
            # A pass measured twice before the abort is still a confirmed point.
            passed = [n for n, o in search.runs.items() if o.count(True) >= 2 and all(v is True for v in o)]
            confirmed = max(passed) if passed else None
        result = self.result(confirmed, search.runs, search, aborted)
        result["budget"] = plan
        result["packed_bytes_saved"] = self.pack(result)
        la.write_atomic(os.path.join(self.dir, a.key + ".result.json"), la.dump_json(result))
        blocks = result["bottleneck"]
        self.log(
            "=== %s RESULT confirmed=%s first_fail=%s borderline=%s harness_capped=%s bounded_by=%s | "
            "attribution: confirmed=%s first_fail=%s | %d attempts, %.2f GB (%.2f GB saved by packing) ==="
            % (a.key, result["confirmed"], result["first_fail"], sorted(result["borderline"]),
               result["harness_capped"], result["bounded_by"],
               (blocks["confirmed"] or {}).get("attribution"), (blocks["first_fail"] or {}).get("attribution"),
               result["attempts"], result["artifact_bytes"] / 1e9, result["packed_bytes_saved"] / 1e9)
        )  # fmt: skip
        return 2 if aborted else 0


def load_attempt(attempt_dir):
    """`(verdict, cluster.json)` of a judged attempt (the stt-eval verdict)."""
    verdicts = os.path.join(attempt_dir, "verdicts")
    name = sorted(n for n in os.listdir(verdicts) if n.startswith("stt-eval-"))[-1]
    with open(os.path.join(verdicts, name)) as fh:
        verdict = json.load(fh)
    with open(os.path.join(attempt_dir, "cluster.json")) as fh:
        return verdict, json.load(fh)


def build_parser():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("key", help="gateway key from sweep.py, e.g. rust or rust-2vcpu (1 or 2 vCPU)")
    parser.add_argument("--prior", type=int, default=None, help="starting point; default: sweep.py's prior")
    parser.add_argument("--image-tag", required=True, help="gateway image tag (chart images.tag)")
    parser.add_argument("--gateway-image-tag", default=None,
                        help="tag for the server under test only (chart gateways.<key>.imageTag); "
                             "everything else in its pod stays on --image-tag")
    parser.add_argument("--placement", default="values-colocated.yaml")
    parser.add_argument("--inference-replicas", type=int, default=None,
                        help="override the placement's inference replica count (same CPUs); "
                             "the next run without it restores the placement's value")
    parser.add_argument("--max-points", type=int, default=24, help="hard cap on attempts in one search")
    parser.add_argument("--no-baseline", action="store_true", help="skip the 25 %% baseline point")
    parser.add_argument("--points", type=lambda s: [int(n) for n in s.split(",")], default=None,
                        help="run exactly these session counts once each instead of searching "
                             "(e.g. a prediction -10%% and +10%%); no capacity is confirmed")  # fmt: skip
    parser.add_argument("--settle-secs", type=int, default=5, help="pause before each point")
    parser.add_argument("--reuse-pod", action="store_true",
                        help="keep one gateway pod for the whole search (run10 behaviour); "
                             "default: a new pod before every point after the first")  # fmt: skip
    parser.add_argument("--pack", choices=("other", "all", "none"), default="other",
                        help="which attempts get their bulk files packed after the search")  # fmt: skip
    ca.add_common_arguments(parser)
    return parser


def main(argv=None):
    signal.signal(signal.SIGTERM, ca._terminate)  # so `finally` scales the gateway down
    args = build_parser().parse_args(argv)
    if args.key not in sweep.ALL:
        sys.exit("unknown key %s (known: %s)" % (args.key, ", ".join(sweep.ALL)))
    if not args.inference_tag:
        # Every helm upgrade of this run sets the inference tag; without it
        # helm would move the inference server to --image-tag.
        sys.exit("--inference-tag is required (the harness-v2 inference image tag)")
    try:
        return Driver(args).run()
    except ca.RunnerError as error:
        print("bisect_v2: %s" % error, file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
