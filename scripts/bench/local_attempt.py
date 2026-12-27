#!/usr/bin/env python3
"""Run ONE benchmark attempt on localhost (no Kubernetes, no Docker).

This is the RUNNER of docs/HARNESS_ARTIFACT_CONTRACT.md for a single machine:
it starts the inference simulator and a gateway as child processes, sets the
attempt epoch (run secret + delay seed) on the simulator's admin port, runs the
recorder (`stt-record`), collects the witness ledger, writes `runner.json`
and seals the attempt directory with `RUN_MANIFEST.json` (written last, by
rename, so a directory never looks sealed before it is). It then judges the
sealed directory with `stt-eval` and with the Python golden judge and reports
whether the two agree.

  scripts/bench/local_attempt.py \
      --gateway-cmd "PORT={port} INFERENCE_URL={inference_url} target/release/stt-rust-axum" \
      --sessions 50 --ramp-secs 5 --spread-ms 1000 --warmup-secs 3 --measure-secs 15

`--gateway-cmd` is split into shell words (no shell is run). Leading
`KEY=VALUE` words become environment variables of the gateway. `{port}` and
`{inference_url}` are substituted in every word.

`--evaluator legacy` runs the old pipeline instead (`stt-loadgen` summary JSON
judged by `eval_slo.py`, as `run_point.sh` does) and writes
`<out-dir>/<attempt_id>-legacy/legacy_verdict.json`. `--evaluator both` runs
v2 and then legacy, each against freshly started processes.

Prints one line per evaluator: `<attempt_id> <verdict> <codes>`.
Standard library only.
"""

import argparse
import contextlib
import datetime
import hashlib
import importlib.util
import json
import os
import re
import secrets
import shlex
import shutil
import signal
import socket
import struct
import subprocess
import sys
import time
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
DEFAULT_SLO = os.path.join(HERE, "slo.json")
GOLDEN_PATH = os.path.join(HERE, "golden", "stt_golden.py")
EVAL_SLO_PATH = os.path.join(HERE, "eval_slo.py")

HOST = "127.0.0.1"
MODEL_MAX_CONCURRENT = "65536"
TERM_GRACE_SECS = 5.0
STARTUP_TIMEOUT_SECS = 30.0
LEDGER_MAGIC = b"STTLED01"
LEDGER_HEADER = struct.Struct("<8sQQQQ")
LEDGER_RECORD_BYTES = 48
ENV_ASSIGNMENT = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=")
# Files the recorder owns, with the record counts copied from its manifest.
RECORDER_FILES = ("run.json", "sessions.jsonl", "frames.bin", "inbound.bin")


class RunnerError(RuntimeError):
    """The attempt could not be run (as opposed to: ran and was judged)."""


# ── small pure helpers ──────────────────────────────────────────────────────


def pick_free_ports(count):
    """`count` distinct TCP ports that were free on localhost just now.

    All sockets are held open until every port is chosen, so the kernel cannot
    hand the same port out twice.
    """
    socks = []
    try:
        for _ in range(count):
            sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
            sock.bind((HOST, 0))
            socks.append(sock)
        return [sock.getsockname()[1] for sock in socks]
    finally:
        for sock in socks:
            sock.close()


def substitute(command, port, inference_url):
    """Split `command` into words and fill `{port}` / `{inference_url}`.

    Returns `(env, argv)`: leading `KEY=VALUE` words are the extra environment.
    Other braces are left alone (plain replacement, not `str.format`).
    """
    words = [
        word.replace("{port}", str(port)).replace("{inference_url}", inference_url)
        for word in shlex.split(command)
    ]
    env = {}
    while words and ENV_ASSIGNMENT.match(words[0]):
        key, _, value = words.pop(0).partition("=")
        env[key] = value
    if not words:
        raise RunnerError("--gateway-cmd has no program to run: %r" % (command,))
    return env, words


def parse_env_assignments(items):
    env = {}
    for item in items or ():
        if not ENV_ASSIGNMENT.match(item):
            raise RunnerError("expected KEY=VALUE, got %r" % (item,))
        key, _, value = item.partition("=")
        env[key] = value
    return env


def hex64(value):
    return "0x%016x" % (value & 0xFFFF_FFFF_FFFF_FFFF)


def parse_u64(text):
    value = int(str(text), 0)
    if not 0 <= value <= 0xFFFF_FFFF_FFFF_FFFF:
        raise argparse.ArgumentTypeError("not a u64: %r" % (text,))
    return value


def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def file_digest(path):
    """Local stand-in for an image digest: the SHA-256 of the binary file."""
    resolved = path if os.path.isfile(path) else shutil.which(path)
    if not resolved or not os.path.isfile(resolved):
        return "file-sha256:unknown"
    return "file-sha256:" + sha256_file(resolved)


def new_attempt_id(label, sessions, now=None):
    """`<label>-<sessions>-<UTC yyyymmddThhmmssZ>-<6 hex>` (contract §2)."""
    now = now or datetime.datetime.now(datetime.timezone.utc)
    return "%s-%d-%s-%s" % (label, sessions, now.strftime("%Y%m%dT%H%M%SZ"), secrets.token_hex(3))


def ledger_counts(raw):
    """`(record_count, overflow_count)` from a ledger file, or None if it is
    not one. `record_count` is what the header claims."""
    if len(raw) < LEDGER_HEADER.size:
        return None
    magic, records, overflow, _mono, _real = LEDGER_HEADER.unpack_from(raw)
    if magic != LEDGER_MAGIC:
        return None
    return records, overflow


def ledger_arrivals_between(raw, clock, start_ns, end_ns):
    """How many ledger records arrived at the simulator in `[start_ns, end_ns)`.

    `clock` picks the ledger epoch the window is given on: "monotonic" (the
    recorder's clock, contract 4.1) or "realtime". None if `raw` is not a
    ledger. A record's arrival is `epoch + arrive_us`.
    """
    if ledger_counts(raw) is None:
        return None
    _magic, _records, _overflow, mono_ns, real_ns = LEDGER_HEADER.unpack_from(raw)
    epoch_ns = mono_ns if clock == "monotonic" else real_ns
    count = 0
    for at in range(LEDGER_HEADER.size, len(raw) - LEDGER_RECORD_BYTES + 1, LEDGER_RECORD_BYTES):
        (arrive_us,) = struct.unpack_from("<Q", raw, at)
        if start_ns <= epoch_ns + arrive_us * 1000 < end_ns:
            count += 1
    return count


def median(values):
    """Nearest-rank median (the ceil(n/2)-th smallest), or None when empty."""
    ordered = sorted(values)
    return ordered[(len(ordered) + 1) // 2 - 1] if ordered else None


def inbound_self_report(raw):
    """What the gateway said about itself in `inbound.bin` (contract 4.4):
    `(text messages, [flush_lateness_ms of every partial])`, whole run.
    Nothing here is verified; that is the judge's job."""
    if len(raw) < 16 or raw[:8] != b"STTINB01":
        return None, []
    at, texts, lateness = 16, 0, []
    while at + 16 <= len(raw):
        _sid, _recv, opcode, _flags, _code, length = struct.unpack_from("<IIBBHI", raw, at)
        payload = raw[at + 16 : at + 16 + length]
        at += 16 + length
        if opcode != 1:
            continue
        texts += 1
        try:
            message = json.loads(payload)
        except ValueError:
            continue
        if isinstance(message, dict) and message.get("type") == "partial":
            value = message.get("flush_lateness_ms")
            if isinstance(value, (int, float)) and not isinstance(value, bool):
                lateness.append(float(value))
    return texts, lateness


def loadgen_reason(exit_code, timed_out):
    if timed_out:
        return "DeadlineExceeded"
    if exit_code == 0:
        return "Completed"
    if exit_code == -signal.SIGKILL:
        return "OOMKilled"  # killed from outside; the local analogue
    return "Error"


def build_runner_json(
    *,
    attempt_id,
    label,
    run_secret,
    workload_seed,
    expected_cpu_passes,
    expected_model_delay_ms,
    loadgen_exit_code,
    loadgen_timed_out,
    loadgen_digest,
    gateway_digest,
    gateway_exited,
    inference_digest,
    ledgers,
    local=None,
):
    """`runner.json` (contract §6) for local mode."""
    runner = {
        "format": "stt-runner/1",
        "attempt_id": attempt_id,
        "label": label,
        "run_secret": hex64(run_secret),
        "workload_seed": hex64(workload_seed),
        "expected": {
            "cpu_passes": expected_cpu_passes,
            "model_delay_ms": expected_model_delay_ms,
        },
        "loadgen": {
            "exit_code": loadgen_exit_code,
            "reason": loadgen_reason(loadgen_exit_code, loadgen_timed_out),
            "image_digest": loadgen_digest,
        },
        "gateway": {
            "image_digest": gateway_digest,
            "restarts_before": 0,
            # A local gateway is never restarted; one that died during the
            # run is recorded as a restart so the judge invalidates it.
            "restarts_after": 1 if gateway_exited else 0,
            "cpu_limit": "unlimited",
            "affinity": "none",
        },
        "inference": {
            "image_digest": inference_digest,
            "replicas": 1,
            "affinity": "none",
            "ledgers": list(ledgers),
        },
        "node": {"name": "local", "foreign_pods": []},
        "shape": "local",
    }
    if local is not None:
        runner["local"] = local
    return runner


def build_manifest(directory, records=None):
    """`stt-manifest/1` over every regular file directly in `directory`
    except `RUN_MANIFEST.json` itself. `verdicts/` is derived and not covered."""
    records = records or {}
    files = {}
    for name in sorted(os.listdir(directory)):
        path = os.path.join(directory, name)
        if name == "RUN_MANIFEST.json" or name.endswith(".tmp") or not os.path.isfile(path):
            continue
        files[name] = {
            "bytes": os.path.getsize(path),
            "records": records.get(name),
            "sha256": sha256_file(path),
        }
    return {"files": files, "format": "stt-manifest/1"}


def dump_json(obj):
    return (json.dumps(obj, sort_keys=True, indent=1) + "\n").encode()


def write_atomic(path, data):
    tmp = path + ".tmp"
    with open(tmp, "wb") as fh:
        fh.write(data)
        fh.flush()
        os.fsync(fh.fileno())
    os.replace(tmp, path)


def seal(directory, records=None):
    """Write `RUN_MANIFEST.json` last. Until the rename lands the directory
    has no run manifest, which every judge treats as INVALID."""
    manifest = build_manifest(directory, records)
    write_atomic(os.path.join(directory, "RUN_MANIFEST.json"), dump_json(manifest))
    return manifest


def recorder_record_counts(directory):
    """Record counts the recorder declared in `LOADGEN_MANIFEST.json`."""
    try:
        with open(os.path.join(directory, "LOADGEN_MANIFEST.json"), "rb") as fh:
            files = json.load(fh)["files"]
        return {
            name: entry.get("records")
            for name, entry in files.items()
            if isinstance(entry, dict) and isinstance(entry.get("records"), int)
        }
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        return {}


def dir_size_bytes(directory):
    total = 0
    for root, _dirs, names in os.walk(directory):
        for name in names:
            total += os.path.getsize(os.path.join(root, name))
    return total


def wrap_legacy_verdict(line, summary, sessions):
    """`legacy_verdict.json` body from the line `eval_slo.py` (or the
    run_point.sh INVALID branches) printed."""
    line = line.strip()
    parts = line.split(None, 2)
    verdict = parts[1] if len(parts) > 1 and parts[1] in ("PASS", "FAIL", "INVALID") else "INVALID"
    if not line:
        line = "%s INVALID no-verdict-line" % sessions
    return {"verdict": verdict, "line": line, "summary": summary}


def legacy_reason(line):
    """The reason part of an eval_slo line: between the verdict and ` | `."""
    parts = line.strip().split(None, 2)
    return parts[2].split(" | ")[0].strip() if len(parts) > 2 else ""


def extract_summary_json(stdout_text):
    """What run_point.sh does to the pod log: from the first line that starts
    with `{`, at most 200 000 characters."""
    lines = stdout_text.splitlines(keepends=True)
    for index, line in enumerate(lines):
        if line.startswith("{"):
            return "".join(lines[index:])[:200000]
    return ""


# ── child processes ─────────────────────────────────────────────────────────


class Children:
    """Child processes this runner started, stopped by the PIDs it recorded.

    Each child gets its own session, so stopping it also stops anything it
    forked; nothing is ever looked up by name.
    """

    def __init__(self):
        self.procs = []  # (name, Popen, log file handle)

    def start(self, name, argv, env, log_path):
        log = open(log_path, "wb")  # noqa: SIM115 - closed in stop_all
        try:
            proc = subprocess.Popen(
                argv,
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=log,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )
        except OSError as error:
            log.close()
            raise RunnerError("cannot start %s (%s): %s" % (name, argv[0], error)) from error
        self.procs.append((name, proc, log))
        return proc

    def pids(self):
        return {name: proc.pid for name, proc, _log in self.procs}

    @staticmethod
    def _signal(proc, signum):
        with contextlib.suppress(ProcessLookupError, PermissionError):
            os.killpg(proc.pid, signum)

    def stop_all(self, grace=TERM_GRACE_SECS):
        """SIGTERM every child, SIGKILL whatever is left after `grace`."""
        for _name, proc, _log in self.procs:
            if proc.poll() is None:
                self._signal(proc, signal.SIGTERM)
        deadline = time.monotonic() + grace
        for _name, proc, _log in self.procs:
            with contextlib.suppress(subprocess.TimeoutExpired):
                proc.wait(timeout=max(0.0, deadline - time.monotonic()))
        for _name, proc, log in self.procs:
            if proc.poll() is None:
                self._signal(proc, signal.SIGKILL)
                proc.wait()
            log.close()
        self.procs = []

    def detach(self):
        """Leave the children running (`--keep-running`)."""
        for _name, _proc, log in self.procs:
            log.close()
        self.procs = []


def tail(path, limit=2000):
    try:
        with open(path, "rb") as fh:
            return fh.read()[-limit:].decode("utf-8", "replace")
    except OSError:
        return ""


def wait_ready(name, proc, log_path, probe, timeout=STARTUP_TIMEOUT_SECS):
    deadline = time.monotonic() + timeout
    while True:
        if proc.poll() is not None:
            raise RunnerError(
                "%s exited with status %s before it was ready; log tail:\n%s"
                % (name, proc.returncode, tail(log_path))
            )
        if probe():
            return
        if time.monotonic() >= deadline:
            raise RunnerError(
                "%s not ready after %.0f s; log tail:\n%s" % (name, timeout, tail(log_path))
            )
        time.sleep(0.05)


def tcp_open(port):
    try:
        with socket.create_connection((HOST, port), timeout=1.0):
            return True
    except OSError:
        return False


def http(method, url, body=None, timeout=30.0):
    request = urllib.request.Request(url, data=body, method=method)
    if body is not None:
        request.add_header("content-type", "application/json")
    with urllib.request.urlopen(request, timeout=timeout) as response:
        return response.read()


def http_ok(url):
    try:
        http("GET", url, timeout=1.0)
        return True
    except (OSError, urllib.error.URLError):
        return False


def require_binary(bin_dir, name, hint):
    path = os.path.join(bin_dir, name)
    if not (os.path.isfile(path) and os.access(path, os.X_OK)):
        raise RunnerError("%s not found at %s; build it with: %s" % (name, path, hint))
    return path


# ── the stack: simulator + gateway ──────────────────────────────────────────


class Stack:
    """A running inference simulator and gateway."""

    def __init__(self, children, scratch, gateway_port, inference_port, admin_port, gateway):
        self.children = children
        self.scratch = scratch
        self.gateway_port = gateway_port
        self.inference_port = inference_port
        self.admin_port = admin_port
        self.gateway = gateway
        self.gateway_log = os.path.join(scratch, "gateway.log")
        self.inference_log = os.path.join(scratch, "inference.log")

    @property
    def ws_url(self):
        return "ws://%s:%d/ws/stt" % (HOST, self.gateway_port)

    @property
    def admin_url(self):
        return "http://%s:%d" % (HOST, self.admin_port)

    def copy_logs(self, directory):
        for src, name in ((self.gateway_log, "gateway.log"), (self.inference_log, "inference.log")):
            shutil.copyfile(src, os.path.join(directory, name))

    def fetch_ledger(self):
        return http("GET", self.admin_url + "/admin/ledger", timeout=120.0)


def start_stack(cfg, children, scratch):
    inference_bin = require_binary(
        cfg.bin_dir, "stt-inference-server", "cargo build --release --locked -p stt-inference-server"
    )
    wanted = 2 if cfg.gateway_port else 3
    ports = pick_free_ports(wanted)
    inference_port, admin_port = ports[0], ports[1]
    gateway_port = cfg.gateway_port or ports[2]
    inference_url = "http://%s:%d" % (HOST, inference_port)

    gateway_env, gateway_argv = substitute(cfg.gateway_cmd, gateway_port, inference_url)
    if shutil.which(gateway_argv[0]) is None and not os.path.isfile(gateway_argv[0]):
        raise RunnerError(
            "gateway program %r not found (from --gateway-cmd); build it first" % gateway_argv[0]
        )

    inference_env = dict(os.environ)
    inference_env.update(cfg.inference_env)
    inference_env.update(
        PORT=str(inference_port),
        ADMIN_PORT=str(admin_port),
        MODEL_MAX_CONCURRENT=MODEL_MAX_CONCURRENT,
    )
    stack = Stack(children, scratch, gateway_port, inference_port, admin_port, None)
    inference = children.start("inference", [inference_bin], inference_env, stack.inference_log)
    wait_ready(
        "stt-inference-server",
        inference,
        stack.inference_log,
        lambda: http_ok(inference_url + "/health") and http_ok(stack.admin_url + "/admin/status"),
    )

    env = dict(os.environ)
    env.update(gateway_env)
    stack.gateway = children.start("gateway", gateway_argv, env, stack.gateway_log)
    wait_ready("gateway", stack.gateway, stack.gateway_log, lambda: tcp_open(gateway_port))
    stack.gateway_argv = gateway_argv
    stack.gateway_env = gateway_env
    stack.inference_bin = inference_bin
    return stack


def loadgen_env(cfg):
    env = dict(os.environ)
    if cfg.loadgen_threads:
        env["TOKIO_WORKER_THREADS"] = str(cfg.loadgen_threads)
    return env


def run_to_files(argv, env, stdout_path, stderr_path, timeout):
    """Run a load generator to completion. Returns `(exit_code, timed_out)`.
    It is killed (by PID) if it outlives `timeout`."""
    with open(stdout_path, "wb") as out, open(stderr_path, "wb") as err:
        proc = subprocess.Popen(argv, env=env, stdin=subprocess.DEVNULL, stdout=out, stderr=err)
        try:
            return proc.wait(timeout=timeout), False
        except subprocess.TimeoutExpired:
            proc.kill()
            return proc.wait(), True
        except BaseException:
            proc.kill()
            proc.wait()
            raise


# ── judges ──────────────────────────────────────────────────────────────────


def load_golden():
    spec = importlib.util.spec_from_file_location("stt_golden", GOLDEN_PATH)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def verdict_brief(verdict):
    """The part of a §7.4 verdict this runner reports and compares."""
    latency = (verdict.get("latency_ms") or {}).get("per_response") or {}
    experience = verdict.get("experience") or {}
    return {
        "gateway_added_p50_ms": (experience.get("gateway_added_ms") or {}).get("p50"),
        "frames_per_partial_p50": (experience.get("frames_per_partial") or {}).get("p50"),
        "inter_partial_p50_ms": (experience.get("inter_partial_ms") or {}).get("p50"),
        "inter_partial_p99_ms": (experience.get("inter_partial_ms") or {}).get("p99"),
        "verdict": verdict.get("verdict"),
        "reason_codes": sorted(r.get("code") for r in verdict.get("reasons") or []),
        "reasons": verdict.get("reasons") or [],
        "publication_eligible": verdict.get("publication_eligible"),
        "responses_measured": (verdict.get("counts") or {}).get("responses_measured"),
        "newest_p50_ms": (latency.get("newest") or {}).get("p50"),
        "witness_requests": (verdict.get("witness") or {}).get("requests"),
    }


def judge_golden(attempt_dir, slo_path, slo_hash):
    golden = load_golden()
    verdict = golden.judge(attempt_dir, slo_path)
    out = os.path.join(attempt_dir, "verdicts", "golden-%s.json" % slo_hash)
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "w") as fh:
        fh.write(golden.dumps_verdict(verdict))
    brief = verdict_brief(verdict)
    brief["file"] = out
    return brief


def judge_stt_eval(attempt_dir, slo_path, slo_hash, bin_dir):
    """Run the Rust judge. Returns `(brief or None, message or None)`."""
    binary = os.path.join(bin_dir, "stt-eval")
    if not (os.path.isfile(binary) and os.access(binary, os.X_OK)):
        return None, "stt-eval not found at %s; Rust judge skipped (build it into --bin-dir)" % binary
    out = os.path.join(attempt_dir, "verdicts", "stt-eval-%s.json" % slo_hash)
    os.makedirs(os.path.dirname(out), exist_ok=True)
    result = subprocess.run(
        [binary, attempt_dir, "--slo", slo_path, "--out", out],
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=1800,
        check=False,
    )
    try:
        with open(out) as fh:
            verdict = json.load(fh)
    except (OSError, ValueError) as error:
        return None, "stt-eval exited %d and left no readable verdict (%s): %s" % (
            result.returncode,
            error,
            result.stderr.strip()[-500:],
        )
    brief = verdict_brief(verdict)
    brief["file"] = out
    brief["exit_code"] = result.returncode
    return brief, None


def judges_agree(a, b):
    return a["verdict"] == b["verdict"] and a["reason_codes"] == b["reason_codes"]


# ── v2 attempt ──────────────────────────────────────────────────────────────


def plan_secs(cfg):
    return (
        cfg.ramp_secs
        + cfg.spread_ms / 1000.0
        + cfg.warmup_secs
        + cfg.measure_secs
        + cfg.margin_secs
        + cfg.drain_secs
    )


def v2_requests_in_measured_window(attempt_dir, ledger_raw):
    """Ledger records that arrived during the recorder's measured window, both
    on the shared monotonic clock (contract 4.1). None if run.json is unusable."""
    try:
        with open(os.path.join(attempt_dir, "run.json"), "rb") as fh:
            run = json.load(fh)
        epoch_ns = run["epoch"]["monotonic_ns"]
        start_ns = epoch_ns + run["plan"]["measure_start_us"] * 1000
        end_ns = epoch_ns + run["plan"]["measure_end_us"] * 1000
    except (OSError, ValueError, KeyError, TypeError):
        return None
    return ledger_arrivals_between(ledger_raw, "monotonic", start_ns, end_ns)


def run_v2(cfg, attempt_id, log=sys.stderr):
    """One recorded attempt. Returns a result dict; the attempt directory is
    sealed unless an exception escapes."""
    started = time.monotonic()
    out_dir = os.path.abspath(cfg.out_dir)
    attempt_dir = os.path.join(out_dir, attempt_id)
    if os.path.exists(attempt_dir):
        raise RunnerError("attempt directory %s exists; attempts are never overwritten" % attempt_dir)
    recorder = require_binary(cfg.bin_dir, "stt-record", "cargo build --release --locked -p stt-loadgen")
    os.makedirs(out_dir, exist_ok=True)
    scratch = os.path.join(out_dir, ".scratch-" + attempt_id)
    os.makedirs(scratch)

    seed = cfg.workload_seed if cfg.workload_seed is not None else secrets.randbits(64)
    secret = cfg.run_secret if cfg.run_secret is not None else secrets.randbits(64)

    children = Children()
    kept = False
    try:
        stack = start_stack(cfg, children, scratch)
        epoch = json.dumps(
            {"attempt_id": attempt_id, "run_secret": hex64(secret), "delay_seed": hex64(seed)}
        ).encode()
        try:
            http("POST", stack.admin_url + "/admin/epoch", epoch)
        except (OSError, urllib.error.URLError) as error:
            raise RunnerError("POST /admin/epoch failed: %s" % error) from error

        argv = [
            recorder,
            "--url", stack.ws_url,
            "--sessions", str(cfg.sessions),
            "--ramp-secs", str(cfg.ramp_secs),
            "--spread-ms", str(cfg.spread_ms),
            "--warmup-secs", str(cfg.warmup_secs),
            "--measure-secs", str(cfg.measure_secs),
            "--margin-secs", str(cfg.margin_secs),
            "--drain-secs", str(cfg.drain_secs),
            "--workload-seed", hex64(seed),
            "--out-dir", out_dir,
            "--attempt-id", attempt_id,
            "--label", cfg.label,
        ]  # fmt: skip
        loadgen_log = os.path.join(scratch, "loadgen.log")
        exit_code, timed_out = run_to_files(
            argv,
            loadgen_env(cfg),
            os.path.join(scratch, "loadgen.stdout"),
            loadgen_log,
            timeout=plan_secs(cfg) + 120,
        )
        gateway_exit = stack.gateway.poll()

        # The recorder creates the directory; if it never got that far the
        # runner still leaves a sealed (and INVALID) record of the attempt.
        os.makedirs(attempt_dir, exist_ok=True)
        with open(os.path.join(attempt_dir, "loadgen.log"), "wb") as fh:
            for name in ("loadgen.log", "loadgen.stdout"):
                with open(os.path.join(scratch, name), "rb") as src:
                    fh.write(src.read())

        records = recorder_record_counts(attempt_dir)
        ledgers = []
        ledger_records = None
        ledger_measured = None
        try:
            raw = stack.fetch_ledger()
        except (OSError, urllib.error.URLError) as error:
            print("warning: GET /admin/ledger failed (%s); attempt has no witness" % error, file=log)
        else:
            with open(os.path.join(attempt_dir, "ledger-0.bin"), "wb") as fh:
                fh.write(raw)
            ledgers.append("ledger-0.bin")
            counts = ledger_counts(raw)
            if counts is not None:
                ledger_records = counts[0]
                records["ledger-0.bin"] = counts[0]
                ledger_measured = v2_requests_in_measured_window(attempt_dir, raw)

        runner = build_runner_json(
            attempt_id=attempt_id,
            label=cfg.label,
            run_secret=secret,
            workload_seed=seed,
            expected_cpu_passes=cfg.expect_cpu_passes,
            expected_model_delay_ms=cfg.expect_model_delay_ms,
            loadgen_exit_code=exit_code,
            loadgen_timed_out=timed_out,
            loadgen_digest=file_digest(recorder),
            gateway_digest=file_digest(stack.gateway_argv[0]),
            gateway_exited=gateway_exit is not None,
            inference_digest=file_digest(stack.inference_bin),
            ledgers=ledgers,
            local={
                "gateway_command": stack.gateway_argv,
                "gateway_env": stack.gateway_env,
                "gateway_exit_code": gateway_exit,
                "inference_env": dict(cfg.inference_env, MODEL_MAX_CONCURRENT=MODEL_MAX_CONCURRENT),
            },
        )
        with open(os.path.join(attempt_dir, "runner.json"), "wb") as fh:
            fh.write(dump_json(runner))
        stack.copy_logs(attempt_dir)
        seal(attempt_dir, records)
        if cfg.keep_running:
            kept = True
            print("left running: %s (logs in %s)" % (children.pids(), scratch), file=log)
            children.detach()
    finally:
        children.stop_all()
        if not kept:
            shutil.rmtree(scratch, ignore_errors=True)
    run_secs = time.monotonic() - started

    with open(cfg.slo, "rb") as fh:
        slo_hash = hashlib.sha256(fh.read()).hexdigest()[:12]
    judge_started = time.monotonic()
    rust, rust_message = judge_stt_eval(attempt_dir, cfg.slo, slo_hash, cfg.bin_dir)
    golden = judge_golden(attempt_dir, cfg.slo, slo_hash)
    judge_secs = time.monotonic() - judge_started
    if rust is None:
        agreement = None
        print("note: %s" % rust_message, file=log)
    else:
        agreement = judges_agree(rust, golden)
        print(
            "judges %s: stt-eval %s %s | golden %s %s"
            % (
                "AGREE" if agreement else "DISAGREE",
                rust["verdict"],
                ",".join(rust["reason_codes"]) or "-",
                golden["verdict"],
                ",".join(golden["reason_codes"]) or "-",
            ),
            file=log,
        )
    primary = rust or golden
    try:
        with open(os.path.join(attempt_dir, "inbound.bin"), "rb") as fh:
            text_messages, self_lateness = inbound_self_report(fh.read())
    except OSError:
        text_messages, self_lateness = None, []
    return {
        "evaluator": "v2",
        "inference_requests_measured": ledger_measured,
        "responses_all": text_messages,
        "gateway_added_p50_ms": primary["gateway_added_p50_ms"],
        "frames_per_partial_p50": primary["frames_per_partial_p50"],
        "inter_partial_p50_ms": primary["inter_partial_p50_ms"],
        "inter_partial_p99_ms": primary["inter_partial_p99_ms"],
        "self_lateness_p50_ms": round(median(self_lateness), 3) if self_lateness else None,
        "self_lateness_max_ms": round(max(self_lateness), 3) if self_lateness else None,
        "attempt_id": attempt_id,
        "attempt_dir": attempt_dir,
        "verdict": primary["verdict"],
        "reason_codes": primary["reason_codes"],
        "judge": "stt-eval" if rust else "golden",
        "stt_eval": rust,
        "stt_eval_missing": rust_message,
        "golden": golden,
        "judges_agree": agreement,
        "loadgen_exit_code": exit_code,
        "gateway_exit_code": gateway_exit,
        "inference_requests": ledger_records,
        "partials": primary["responses_measured"],
        "newest_p50_ms": primary["newest_p50_ms"],
        "run_secs": round(run_secs, 1),
        "judge_secs": round(judge_secs, 1),
        "dir_bytes": dir_size_bytes(attempt_dir),
    }


# ── legacy attempt ──────────────────────────────────────────────────────────


def run_legacy(cfg, attempt_id, log=sys.stderr):
    """The old pipeline: `stt-loadgen` summary judged by `eval_slo.py`, with
    the flags and verdict rules of `run_point.sh`. No epoch is set, so the
    simulator runs with secret 0 and the legacy (seed 0) audio."""
    started = time.monotonic()
    out_dir = os.path.abspath(cfg.out_dir)
    legacy_dir = os.path.join(out_dir, attempt_id + "-legacy")
    if os.path.exists(legacy_dir):
        raise RunnerError("legacy directory %s exists; attempts are never overwritten" % legacy_dir)
    loadgen = require_binary(cfg.bin_dir, "stt-loadgen", "cargo build --release --locked -p stt-loadgen")
    os.makedirs(out_dir, exist_ok=True)
    scratch = os.path.join(out_dir, ".scratch-" + attempt_id + "-legacy")
    os.makedirs(scratch)
    prefix = "%s-%d" % (cfg.label, cfg.sessions)
    sessions = str(cfg.sessions)

    children = Children()
    kept = False
    inference_requests = None
    inference_requests_measured = None
    try:
        stack = start_stack(cfg, children, scratch)
        os.makedirs(legacy_dir)
        summary_path = os.path.join(legacy_dir, prefix + ".summary.json")
        argv = [
            loadgen,
            "--url", stack.ws_url,
            "--service-name", prefix,
            "--sessions", sessions,
            "--warmup-secs", str(cfg.warmup_secs),
            "--measure-secs", str(cfg.measure_secs),
            "--ramp-up-secs", str(cfg.ramp_secs),
            "--session-start-spread-ms", str(cfg.spread_ms),
            "--repeat", "1",
            "--verify-every", "1",
            "--samples-out", os.path.join(legacy_dir, prefix + ".samples.csv"),
        ]  # fmt: skip
        budget = cfg.ramp_secs + cfg.warmup_secs + cfg.measure_secs + 120
        stdout_path = os.path.join(scratch, "loadgen.stdout")
        # stt-loadgen counts its timeline from process start; the simulator's
        # ledger carries a wall-clock epoch. That is the only shared clock the
        # legacy pipeline has, good to the few ms the process takes to start.
        launched_ns = time.time_ns()
        exit_code, timed_out = run_to_files(
            argv, loadgen_env(cfg), stdout_path, os.path.join(legacy_dir, prefix + ".warn.log"), budget
        )
        with open(stdout_path, encoding="utf-8", errors="replace") as fh:
            raw = extract_summary_json(fh.read())
        with open(summary_path, "w") as fh:
            fh.write(raw)
        try:
            ledger_raw = stack.fetch_ledger()
            counts = ledger_counts(ledger_raw)
            inference_requests = counts[0] if counts else None
            measure_start_ns = launched_ns + int(
                (cfg.ramp_secs + cfg.spread_ms / 1000.0 + cfg.warmup_secs) * 1e9
            )
            inference_requests_measured = ledger_arrivals_between(
                ledger_raw, "realtime", measure_start_ns, measure_start_ns + int(cfg.measure_secs * 1e9)
            )
        except (OSError, urllib.error.URLError) as error:
            print("warning: GET /admin/ledger failed (%s)" % error, file=log)
        gateway_exit = stack.gateway.poll()
        stack.copy_logs(legacy_dir)
        if cfg.keep_running:
            kept = True
            print("left running: %s (logs in %s)" % (children.pids(), scratch), file=log)
            children.detach()
    finally:
        children.stop_all()
        if not kept:
            shutil.rmtree(scratch, ignore_errors=True)

    # Same branches as run_point.sh: only a loadgen that ran to completion
    # and exited 0 produced a judgeable summary.
    if timed_out:
        line = "%s INVALID loadgen-deadline (after %ds)" % (sessions, budget)
    elif exit_code != 0:
        line = "%s INVALID loadgen-exit=%d (reason=%s)" % (
            sessions,
            exit_code,
            loadgen_reason(exit_code, False),
        )
    else:
        result = subprocess.run(
            [sys.executable, EVAL_SLO_PATH, sessions],
            input=raw,
            capture_output=True,
            text=True,
            timeout=120,
            check=False,
        )
        line = result.stdout.strip() or "%s INVALID eval_slo-no-output (%s)" % (
            sessions,
            result.stderr.strip()[-200:],
        )
    try:
        summary = json.loads(raw)
    except ValueError:
        summary = None
    wrapped = wrap_legacy_verdict(line, summary, sessions)
    write_atomic(os.path.join(legacy_dir, "legacy_verdict.json"), dump_json(wrapped))

    newest = (summary or {}).get("newest_frame_to_partial_latency") or {}
    return {
        "evaluator": "legacy",
        "attempt_id": attempt_id,
        "attempt_dir": legacy_dir,
        "verdict": wrapped["verdict"],
        "reason": legacy_reason(wrapped["line"]),
        "line": wrapped["line"],
        "loadgen_exit_code": exit_code,
        "gateway_exit_code": gateway_exit,
        "inference_requests": inference_requests,
        "inference_requests_measured": inference_requests_measured,
        "self_lateness_p50_ms": ((summary or {}).get("flush_lateness") or {}).get("p50_ms"),
        "self_lateness_max_ms": ((summary or {}).get("flush_lateness") or {}).get("max_ms"),
        "partials": (summary or {}).get("partials"),
        "newest_p50_ms": newest.get("p50_ms"),
        "run_secs": round(time.monotonic() - started, 1),
        "dir_bytes": dir_size_bytes(legacy_dir),
    }


# ── entry points ────────────────────────────────────────────────────────────


def run_attempt(cfg, log=sys.stderr):
    """Run the evaluator(s) `cfg.evaluator` asks for. Returns
    `{"attempt_id", "v2": result|None, "legacy": result|None}`."""
    attempt_id = new_attempt_id(cfg.label, cfg.sessions)
    results = {"attempt_id": attempt_id, "v2": None, "legacy": None}
    if cfg.evaluator in ("v2", "both"):
        results["v2"] = run_v2(cfg, attempt_id, log)
    if cfg.evaluator in ("legacy", "both"):
        results["legacy"] = run_legacy(cfg, attempt_id, log)
    return results


def result_line(result):
    if result["evaluator"] == "legacy":
        return "%s-legacy %s %s" % (result["attempt_id"], result["verdict"], result["reason"] or "-")
    return "%s %s %s" % (
        result["attempt_id"],
        result["verdict"],
        ",".join(result["reason_codes"]) or "-",
    )


def build_parser():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--gateway-cmd", required=True, help="command that starts the gateway")
    parser.add_argument("--gateway-port", type=int, default=0, help="0 = pick a free port")
    parser.add_argument("--sessions", type=int, required=True)
    parser.add_argument("--ramp-secs", type=int, default=5)
    parser.add_argument("--spread-ms", type=int, default=1000)
    parser.add_argument("--warmup-secs", type=int, default=10)
    parser.add_argument("--measure-secs", type=int, default=45)
    parser.add_argument("--margin-secs", type=int, default=5)
    parser.add_argument("--drain-secs", type=int, default=5)
    parser.add_argument("--label", default="local")
    parser.add_argument("--out-dir", default=os.path.join("results", "local"))
    parser.add_argument("--workload-seed", type=parse_u64, default=None, help="default: random u64")
    parser.add_argument("--run-secret", type=parse_u64, default=None, help="default: random u64")
    parser.add_argument("--inference-env", action="append", default=[], metavar="KEY=VALUE")
    parser.add_argument("--evaluator", choices=("v2", "legacy", "both"), default="v2")
    parser.add_argument("--bin-dir", default=os.path.join("target", "release"))
    parser.add_argument("--keep-running", action="store_true", help="leave simulator and gateway up")
    parser.add_argument("--slo", default=DEFAULT_SLO)
    parser.add_argument("--expect-cpu-passes", type=int, default=None)
    parser.add_argument("--expect-model-delay-ms", type=int, default=None)
    parser.add_argument("--loadgen-threads", type=int, default=None, help="TOKIO_WORKER_THREADS")
    return parser


def finalize_config(cfg):
    """Normalise parsed arguments (also used by cheat_matrix.py)."""
    if not isinstance(cfg.inference_env, dict):
        cfg.inference_env = parse_env_assignments(cfg.inference_env)
    if cfg.expect_cpu_passes is None:
        cfg.expect_cpu_passes = int(cfg.inference_env.get("CPU_PASSES", 4))
    if cfg.expect_model_delay_ms is None:
        cfg.expect_model_delay_ms = int(float(cfg.inference_env.get("MODEL_DELAY_MS", 75)))
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", cfg.label):
        raise RunnerError("--label must be a plain file-name word, got %r" % (cfg.label,))
    return cfg


def _terminate(_signum, _frame):
    raise SystemExit(143)


def main(argv=None):
    signal.signal(signal.SIGTERM, _terminate)  # so try/finally stops the children
    try:
        cfg = finalize_config(build_parser().parse_args(argv))
        results = run_attempt(cfg)
    except RunnerError as error:
        print("local_attempt: %s" % error, file=sys.stderr)
        return 2
    for key in ("v2", "legacy"):
        result = results[key]
        if result is None:
            continue
        print(
            "%s: %s (%.1f s, %d bytes)"
            % (key, result["attempt_dir"], result["run_secs"], result["dir_bytes"]),
            file=sys.stderr,
        )
        print(result_line(result))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
