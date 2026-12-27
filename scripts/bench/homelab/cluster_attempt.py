#!/usr/bin/env python3
"""Run ONE record-then-judge attempt on the homelab k3s node.

This is the cluster RUNNER of docs/HARNESS_ARTIFACT_CONTRACT.md: the same
steps as scripts/bench/local_attempt.py (whose sealing, manifest and judging
code is imported, not copied), against a gateway that is already deployed in
namespace `stt-bench` (bisect_v2.py deploys it; `helm upgrade` is never run
here). It produces a sealed attempt directory

    results/homelab/v2/<campaign>/<attempt-id>/

judged by the local `target/release/stt-eval` (verdict in `verdicts/`), and
prints one line: `<attempt_id> <verdict> <codes> | <cpu summary>`.

  scripts/bench/homelab/cluster_attempt.py --campaign smoke --key rust \
      --sessions 200 --loadgen-image ghcr.io/cezarc1/websocket-stt-bench/loadgen:harness-v2

Design choices (the two things that differ from the local runner):

LEDGER ACCESS. Each inference replica has its own ledger and admin listener
(port 9001, deliberately not on the Service), so the epoch is POSTed to, and
the ledger fetched from, EVERY pod. Access is through the API server's pod
proxy (`/api/v1/namespaces/<ns>/pods/<pod>:9001/proxy/admin/...`) behind one
local `kubectl proxy` on an ephemeral port. That needs no Service, no
port-forward per pod and no exec; unlike `kubectl create --raw` it lets this
script set the request body and content type itself, stream the binary ledger
straight to disk, and apply its own timeouts. After the POST each pod's
`/admin/status` must echo the attempt id; after the run each pod must still be
the same pod with the same restart count and the same attempt id. If not, the
witness is incomplete: the ledgers are left out of runner.json (so the judge
cannot turn a lost ledger into a false gateway FAIL) and the attempt is
reported INVALID with a `runner:` code.

ARTIFACT RETURN. The recorder writes into an emptyDir in the Job pod; when it
exits the container prints `::loadgen-exit::<rc>` and stays alive (bounded by
--hold-secs) while this script streams `tar | gzip -1` of the directory out
through `kubectl exec` and unpacks it locally, checking every file against
the recorder's own LOADGEN_MANIFEST.json (retried on mismatch). Why not the
alternatives: pod logs cannot carry 0.5 GB of binary; a hostPath or PVC would
leave the evidence on the node, but the judge runs here, and it would need
node access or a second pod to fetch it. The stream is the only step that
uses exec, and only into the Job pod this script created. gzip -1 because it
is in the base image and costs ~5 s per 400 MB; frames.bin shrinks to ~54 %,
inbound.bin to ~18 % (see `estimate_attempt_bytes`).
A recorder that fails still yields a sealed attempt that judges INVALID: the
wrapper survives a non-zero exit or an OOM kill of the recorder process
(`::oom-kill::` comes from the container's memory.events) and whatever files
exist are collected; if the whole pod is gone, the attempt is sealed with
runner.json and the pod log only, and the judge reports the missing evidence.

`runner.json` follows contract §6 exactly (both judges reject unknown keys).
Everything else this runner observes goes to `cluster.json` in the attempt
directory (covered by RUN_MANIFEST.json): per-attempt gateway CPU (mean cores
and CFS-throttled fraction from the kubelet's cAdvisor endpoint over the
steady-state window), loadgen and inference CPU, every foreign pod on the node
with its `kubectl top` CPU, the Job manifest, pod names and transfer stats.

Nothing outside namespace `stt-bench` is ever modified; reads outside it are
the node's cAdvisor metrics and the list of pods on the node (for
`node.foreign_pods`). `--dry-run` prints every kubectl command, every admin
request and the Job manifest, and executes nothing.

Standard library only.
"""

import argparse
import contextlib
import hashlib
import json
import os
import re
import secrets
import shlex
import shutil
import signal
import subprocess
import sys
import tarfile
import time
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
BENCH = os.path.dirname(HERE)
REPO = os.path.dirname(os.path.dirname(BENCH))
sys.path.insert(0, BENCH)
sys.path.insert(0, HERE)
import local_attempt as la  # noqa: E402
import sweep  # noqa: E402

RunnerError = la.RunnerError

SYSTEM_NAMESPACES = ("kube-system",)
DEFAULT_OUT_ROOT = os.path.join("results", "homelab", "v2")
POD_LOG_FILES = ("loadgen.stderr", "loadgen.stdout")
SAFE_FILE = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]*")
MARK_START = "::recorder-start::"
MARK_EXIT = re.compile(r"^::loadgen-exit::(-?\d+)$", re.M)
MARK_OOM = re.compile(r"^::oom-kill::(\d+)$", re.M)
START_TIMEOUT_SECS = 300  # image pull + scheduling
END_SLACK_SECS = 150  # recorder close/session grace (5 + 15 s) and file writes
MAX_STREAM_BYTES = 16 << 30
STREAM_TRIES = 3

# Size model, bytes. frames.bin is exact (12 bytes per 20 ms tick). The rest
# was measured on a 200-session rust-axum attempt (2026-12-15): one response
# and one inference request per session-second, 295 bytes per inbound record
# (16-byte header + the partial's JSON), 48 per ledger record, 260 per
# sessions.jsonl line. Compression ratios measured on the same files.
FRAME_RECORD_BYTES = 12
FRAMES_PER_SEC = 50
INBOUND_RECORD_BYTES = 295
LEDGER_RECORD_BYTES = 48
SESSION_LINE_BYTES = 260
GZIP1_RATIO = {"frames": 0.54, "inbound": 0.18}
XZ1_RATIO = {"frames": 0.26, "inbound": 0.14, "ledger": 0.53}


# ── pure helpers ────────────────────────────────────────────────────────────


def estimate_attempt_bytes(sessions, ramp_secs=30, spread_ms=1000, warmup_secs=10,
                           measure_secs=45, margin_secs=5):
    """Expected size of one attempt: raw on disk, as streamed (gzip -1) and as
    packed by bisect_v2.py (xz preset 1).

    A session sends from its start (spread evenly over ramp + spread) until
    `send_end`, so on average for warmup + measure + margin + (ramp + spread) / 2.

    >>> e = estimate_attempt_bytes(9000)
    >>> round(e["frames"] / 1e6), round(e["raw"] / 1e6), round(e["packed"] / 1e6)
    (408, 648, 153)
    >>> [round(estimate_attempt_bytes(n)["raw"] / 1e6) for n in (2000, 5000)]
    [144, 360]
    """
    send_secs = warmup_secs + measure_secs + margin_secs + (ramp_secs + spread_ms / 1000.0) / 2
    frames = sessions * send_secs * FRAMES_PER_SEC * FRAME_RECORD_BYTES
    inbound = sessions * (send_secs + 1.5) * INBOUND_RECORD_BYTES
    ledger = sessions * (send_secs + 1.0) * LEDGER_RECORD_BYTES
    lines = sessions * SESSION_LINE_BYTES
    return {
        "frames": int(frames),
        "inbound": int(inbound),
        "ledger": int(ledger),
        "raw": int(frames + inbound + ledger + lines),
        "stream": int(frames * GZIP1_RATIO["frames"] + inbound * GZIP1_RATIO["inbound"] + lines / 4),
        "packed": int(
            frames * XZ1_RATIO["frames"]
            + inbound * XZ1_RATIO["inbound"]
            + ledger * XZ1_RATIO["ledger"]
            + lines / 6
        ),
    }


def parse_cpu(quantity):
    """Kubernetes CPU quantity -> cores. None when absent or not a number.

    >>> parse_cpu("1"), parse_cpu("500m"), parse_cpu(2), parse_cpu(None), parse_cpu("x")
    (1.0, 0.5, 2.0, None, None)
    """
    if quantity is None:
        return None
    text = str(quantity)
    try:
        return float(text[:-1]) / 1000.0 if text.endswith("m") else float(text)
    except ValueError:
        return None


def job_name(label, sessions, attempt_id):
    """A DNS label for the Job: `stt-loadgen-v2-<label>-<sessions>-<6 hex>`.
    The `stt-loadgen-` prefix is what the legacy tooling uses for loadgen pods."""
    word = re.sub(r"[^a-z0-9-]+", "-", label.lower()).strip("-")[:24].strip("-") or "x"
    return "stt-loadgen-v2-%s-%d-%s" % (word, sessions, attempt_id.rsplit("-", 1)[-1].lower())


def recorder_argv(cfg, attempt_id, seed):
    return [
        "stt-record",
        "--url", cfg.url,
        "--sessions", str(cfg.sessions),
        "--ramp-secs", str(cfg.ramp_secs),
        "--spread-ms", str(cfg.spread_ms),
        "--warmup-secs", str(cfg.warmup_secs),
        "--measure-secs", str(cfg.measure_secs),
        "--margin-secs", str(cfg.margin_secs),
        "--drain-secs", str(cfg.drain_secs),
        "--workload-seed", la.hex64(seed),
        "--memory-budget-mb", str(cfg.memory_budget_mb),
        "--out-dir", "/out",
        "--attempt-id", attempt_id,
        "--label", cfg.label,
    ]  # fmt: skip


def container_script(cfg, attempt_id, seed):
    """What the Job container runs. The recorder is a child of this shell, so
    its exit status (or its OOM kill) is reported and the pod stays up for
    collection either way."""
    pin = "taskset -c %s " % shlex.quote(cfg.loadgen_cpuset) if cfg.loadgen_cpuset else ""
    recorder = " ".join(shlex.quote(word) for word in recorder_argv(cfg, attempt_id, seed))
    return "\n".join(
        [
            "set -u",
            "trap 'exit 143' TERM INT",
            "mkdir -p /out",
            "sleep 5",  # as run_point.sh: let the pod's network settle
            "echo '%s'" % MARK_START,
            "rc=0",
            "TOKIO_WORKER_THREADS=%d %s%s > /out/loadgen.stdout 2> /out/loadgen.stderr || rc=$?"
            % (cfg.loadgen_threads, pin, recorder),
            # cgroup v2: kills inside this container's own memory cgroup.
            "oom=$(sed -n 's/^oom_kill //p' /sys/fs/cgroup/memory.events 2>/dev/null || true)",
            'echo "::oom-kill::${oom:-unknown}"',
            'echo "::loadgen-exit::$rc"',
            # Stay alive so the runner can stream the files out; it deletes
            # the Job when it has them.
            "i=0",
            "while [ $i -lt %d ]; do sleep 1; i=$((i+1)); done" % cfg.hold_secs,
            "exit $rc",
        ]
    )


def build_job(cfg, attempt_id, seed):
    """The recorder Job, pinned and sized like run_point.sh's loadgen Job.
    The run secret is never part of it: only the simulator and judge know it."""
    cpu, mem = str(cfg.loadgen_cpu), cfg.loadgen_mem
    labels = {"app": "stt-benchmark", "component": "loadgen", "harness": "v2"}
    return {
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "name": job_name(cfg.label, cfg.sessions, attempt_id),
            "namespace": cfg.namespace,
            "labels": labels,
            "annotations": {"stt-bench/attempt-id": attempt_id},
        },
        "spec": {
            "backoffLimit": 0,
            "ttlSecondsAfterFinished": 3600,
            "activeDeadlineSeconds": int(5 + la.plan_secs(cfg) + END_SLACK_SECS + cfg.hold_secs),
            "template": {
                "metadata": {"labels": labels, "annotations": {"stt-bench/attempt-id": attempt_id}},
                "spec": {
                    "restartPolicy": "Never",
                    "terminationGracePeriodSeconds": 2,
                    "nodeSelector": {"kubernetes.io/hostname": cfg.node},
                    "imagePullSecrets": [{"name": "ghcr-pull-secret"}],
                    "volumes": [{"name": "out", "emptyDir": {"sizeLimit": "8Gi"}}],
                    "containers": [
                        {
                            "name": "loadgen",
                            "image": cfg.loadgen_image,
                            "imagePullPolicy": cfg.loadgen_pull_policy,
                            "command": ["/bin/sh", "-c"],
                            "args": [container_script(cfg, attempt_id, seed)],
                            "volumeMounts": [{"name": "out", "mountPath": "/out"}],
                            "resources": {
                                "requests": {"cpu": cpu, "memory": mem},
                                "limits": {"cpu": cpu, "memory": mem},
                            },
                        }
                    ],
                },
            },
        },
    }


def parse_markers(log_text):
    """`{"started", "exit_code", "oom_kill"}` from the Job pod's log."""
    exit_match = MARK_EXIT.search(log_text)
    oom_match = MARK_OOM.search(log_text)
    return {
        "started": MARK_START in log_text,
        "exit_code": int(exit_match.group(1)) if exit_match else None,
        "oom_kill": int(oom_match.group(1)) if oom_match else None,
    }


def container_status(pod, name):
    statuses = ((pod or {}).get("status") or {}).get("containerStatuses") or []
    return next((status for status in statuses if status.get("name") == name), {})


def image_digest(pod, name):
    """`sha256:…` of the image a container actually runs (from pod status)."""
    image_id = container_status(pod, name).get("imageID") or ""
    return image_id.rsplit("@", 1)[-1] if image_id else "unknown"


def terminated_state(pod, name):
    status = container_status(pod, name)
    return (status.get("state") or {}).get("terminated") or {}


def loadgen_outcome(markers, timed_out, pod):
    """`(exit_code, reason)` for runner.json. Anything but `(0, "Completed")`
    makes the judge report INVALID `loadgen_exit`."""
    terminated = terminated_state(pod, "loadgen")
    code = markers["exit_code"]
    if code is None:
        # The wrapper never reported: the container (or pod) died under it.
        if timed_out:
            return -1, "DeadlineExceeded"
        reason = terminated.get("reason")
        return int(terminated.get("exitCode", -1)), "OOMKilled" if reason == "OOMKilled" else "Error"
    if code == 0:
        return 0, "Completed"
    if (markers["oom_kill"] or 0) > 0 or (markers["oom_kill"] is None and code == 137):
        return code, "OOMKilled"
    return code, "Error"


def container_spec(pod, name):
    containers = ((pod or {}).get("spec") or {}).get("containers") or []
    return next((c for c in containers if c.get("name") == name), {})


def gateway_facts(pod):
    """What runner.json records about the gateway pod (None if there is none)."""
    if not pod:
        return None
    status = container_status(pod, "gateway")
    spec = container_spec(pod, "gateway")
    # The chart's cpu-pin sidecar is how a gateway is pinned.
    pin = " ".join(container_spec(pod, "cpu-pin").get("args") or [])
    match = re.search(r"taskset -a -pc (\S+)", pin)
    limit = ((spec.get("resources") or {}).get("limits") or {}).get("cpu")
    return {
        "pod": pod["metadata"]["name"],
        "node": pod["spec"].get("nodeName"),
        "ready": bool(status.get("ready")),
        "restarts": int(status.get("restartCount", 0)),
        "last_reason": ((status.get("lastState") or {}).get("terminated") or {}).get("reason"),
        "image": spec.get("image"),
        "image_digest": image_digest(pod, "gateway"),
        "cpu_limit": str(limit) if limit is not None else "unlimited",
        "affinity": match.group(1) if match else "none",
    }


def inference_facts(pod, container="inference-server"):
    status = container_status(pod, container)
    spec = container_spec(pod, container)
    command = spec.get("command") or []
    env = {item.get("name"): item.get("value") for item in spec.get("env") or []}
    return {
        "pod": pod["metadata"]["name"],
        "uid": pod["metadata"].get("uid"),
        "node": pod["spec"].get("nodeName"),
        "ready": bool(status.get("ready")),
        "restarts": int(status.get("restartCount", 0)),
        "image": spec.get("image"),
        "image_digest": image_digest(pod, container),
        "affinity": command[2] if command[:2] == ["taskset", "-c"] and len(command) > 2 else "none",
        "env": env,
    }


def pod_ref(pod):
    return "%s/%s" % (pod["metadata"]["namespace"], pod["metadata"]["name"])


def split_node_pods(pods, namespace, own):
    """Running pods on the node, split into foreign (contract §6: outside the
    bench namespace and kube-system) and other bench pods (in the namespace,
    not in `own`, e.g. a second gateway or a stray loadgen)."""
    foreign, other = [], []
    for pod in pods:
        if (pod.get("status") or {}).get("phase") != "Running":
            continue
        ns = pod["metadata"]["namespace"]
        if ns == namespace:
            # A pod being deleted (the previous attempt's Job) is only asleep.
            terminating = pod["metadata"].get("deletionTimestamp")
            if pod["metadata"]["name"] not in own and not terminating:
                other.append(pod_ref(pod))
        elif ns not in SYSTEM_NAMESPACES:
            foreign.append(pod_ref(pod))
    return sorted(foreign), sorted(other)


def parse_top(text):
    """`kubectl top pod -A --no-headers` -> {"ns/name": millicores}."""
    usage = {}
    for line in text.splitlines():
        parts = line.split()
        if len(parts) < 3:
            continue
        cores = parse_cpu(parts[2])
        if cores is not None:
            usage["%s/%s" % (parts[0], parts[1])] = round(cores * 1000)
    return usage


def cpu_summary(s0, s1, gateway_pod, loadgen_pod, inference_pods, gateway_limit):
    """Per-attempt CPU from two cAdvisor samples (sweep.py's parser and delta
    code): mean cores and CFS-throttled fraction over the sampled window."""
    deltas = sweep.Sweep.deltas(s0, s1)

    def one(pod):
        d = deltas.get(pod)
        if not d:
            return None
        window = s1[pod]["ts"] - s0[pod]["ts"]
        return {
            "cores_mean": d["cores"],
            "throttled_fraction": d["throttled"],
            "window_secs": round(window, 1),
            "mem_mib": [d["mem0_mib"], d["mem1_mib"]],
            "peak_mib": d["peak_mib"],
            "mem_limit_hits": d["mem_limit_hits"],
        }

    gateway = one(gateway_pod)
    if gateway is not None:
        gateway["cpu_limit_cores"] = gateway_limit
        gateway["cores_over_limit"] = (
            round(gateway["cores_mean"] / gateway_limit, 3) if gateway_limit else None
        )
    inference = [d for d in (one(pod) for pod in inference_pods) if d]
    return {
        "gateway": gateway,
        "loadgen": one(loadgen_pod),
        "inference": {
            "cores_total": round(sum(d["cores_mean"] for d in inference), 3),
            # HTTP/2 connections pin to one replica: report the busiest one too.
            "cores_max": max(d["cores_mean"] for d in inference),
            "throttled_max": max((d["throttled_fraction"] or 0) for d in inference),
        }
        if inference
        else None,
    }


def build_runner_json(*, attempt_id, label, run_secret, workload_seed, expected, loadgen,
                      gateway, inference, node, foreign_pods, shape):
    """`runner.json`, exactly the keys of contract §6."""
    return {
        "format": "stt-runner/1",
        "attempt_id": attempt_id,
        "label": label,
        "run_secret": la.hex64(run_secret),
        "workload_seed": la.hex64(workload_seed),
        "expected": {
            "cpu_passes": expected["cpu_passes"],
            "model_delay_ms": expected["model_delay_ms"],
        },
        "loadgen": {
            "exit_code": loadgen["exit_code"],
            "reason": loadgen["reason"],
            "image_digest": loadgen["image_digest"],
        },
        "gateway": {
            "image_digest": gateway["image_digest"],
            "restarts_before": gateway["restarts_before"],
            "restarts_after": gateway["restarts_after"],
            "cpu_limit": gateway["cpu_limit"],
            "affinity": gateway["affinity"],
        },
        "inference": {
            "image_digest": inference["image_digest"],
            "replicas": inference["replicas"],
            "affinity": inference["affinity"],
            "ledgers": list(inference["ledgers"]),
        },
        "node": {"name": node, "foreign_pods": list(foreign_pods)},
        "shape": shape,
    }


def extract_stream(fileobj, attempt_id, attempt_dir, scratch, max_bytes=MAX_STREAM_BYTES):
    """Unpack the pod's `tar | gzip` stream. Only plain files are written, and
    only to two places: `<attempt_id>/<name>` -> attempt_dir, and the
    recorder's stdout/stderr -> scratch. Anything else is listed, not written.
    Returns `{"files", "bytes", "ignored"}`."""
    files, total, ignored = 0, 0, []
    with tarfile.open(fileobj=fileobj, mode="r|gz") as tar:
        for member in tar:
            parts = [part for part in member.name.split("/") if part not in ("", ".")]
            if member.isdir():
                continue
            if not member.isfile():
                ignored.append(member.name)
                continue
            if len(parts) == 1 and parts[0] in POD_LOG_FILES:
                dest = os.path.join(scratch, parts[0])
            elif len(parts) == 2 and parts[0] == attempt_id and SAFE_FILE.fullmatch(parts[1]):
                dest = os.path.join(attempt_dir, parts[1])
            else:
                ignored.append(member.name)
                continue
            total += member.size
            if total > max_bytes:
                raise RunnerError("pod stream exceeds %d bytes" % max_bytes)
            source = tar.extractfile(member)
            with open(dest, "wb") as out:
                shutil.copyfileobj(source, out, 1 << 20)
            files += 1
    return {"files": files, "bytes": total, "ignored": ignored}


def recorder_mismatches(directory):
    """Files that differ from the recorder's LOADGEN_MANIFEST.json (a damaged
    transfer). None when there is no readable manifest: nothing to check
    against, and the judge will say so."""
    try:
        with open(os.path.join(directory, "LOADGEN_MANIFEST.json"), "rb") as fh:
            files = json.load(fh)["files"]
        items = sorted(files.items())
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        return None
    bad = []
    for name, entry in items:
        path = os.path.join(directory, name)
        if not SAFE_FILE.fullmatch(name) or not os.path.isfile(path):
            bad.append(name)
        elif not isinstance(entry, dict) or la.sha256_file(path) != entry.get("sha256"):
            bad.append(name)
    return bad


def ledger_file_records(path):
    """Record count of a downloaded ledger, or None if the file is not a
    complete ledger (bad magic, or shorter/longer than its header says)."""
    try:
        size = os.path.getsize(path)
        with open(path, "rb") as fh:
            counts = la.ledger_counts(fh.read(la.LEDGER_HEADER.size))
    except OSError:
        return None
    if counts is None or size != la.LEDGER_HEADER.size + counts[0] * la.LEDGER_RECORD_BYTES:
        return None
    return counts[0]


def redact_epoch(body):
    shown = dict(body)
    shown["run_secret"] = "<redacted>"
    return json.dumps(shown, sort_keys=True)


# ── cluster access ──────────────────────────────────────────────────────────


def fake_pod(name, namespace, containers, node, **extra):
    """A minimal pod object: dry-run stand-ins and unit-test fixtures."""
    return {
        "metadata": {"name": name, "namespace": namespace, "uid": "uid-" + name},
        "spec": {"nodeName": node, "containers": [dict(c) for c in containers]},
        "status": {
            "phase": extra.get("phase", "Running"),
            "containerStatuses": [
                {
                    "name": c["name"],
                    "ready": True,
                    "restartCount": extra.get("restarts", 0),
                    "imageID": "ghcr.io/x/%s@sha256:%s" % (c["name"], "0" * 64),
                    "state": {"running": {}},
                }
                for c in containers
            ],
        },
    }


class Kube:
    """kubectl for one context and namespace. Every mutating call is confined
    to the namespace; in dry-run nothing is executed and reads return
    stand-in objects so the whole flow can be printed."""

    def __init__(self, cfg, out=None):
        self.cfg = cfg
        self.dry = cfg.dry_run
        self.out = out or sys.stdout
        self.proxy = None
        self.proxy_url = "http://127.0.0.1:<proxy-port>"

    # -- commands ---------------------------------------------------------
    def argv(self, *args, namespaced=True):
        base = ["kubectl", "--context", self.cfg.context]
        if namespaced:
            base += ["-n", self.cfg.namespace]
        return [*base, "--request-timeout=20s", *args]

    def show(self, text):
        print("+ " + text, file=self.out, flush=True)

    def read(self, *args, namespaced=True, retries=5):
        """A read-only kubectl call, retried on API errors."""
        argv = self.argv(*args, namespaced=namespaced)
        if self.dry:
            self.show(shlex.join(argv))
            return subprocess.CompletedProcess(argv, 0, self._dry_stdout(args), "")
        result = None
        for attempt in range(retries):
            result = subprocess.run(argv, text=True, capture_output=True, check=False)
            if result.returncode == 0:
                break
            time.sleep(2 * (attempt + 1))
        return result

    def mutate(self, *args, stdin=None, retries=3):
        """A kubectl call that changes the cluster: always inside the namespace."""
        argv = self.argv(*args, namespaced=True)
        if self.dry:
            self.show(shlex.join(argv) + (" <<JOB (below)" if stdin else ""))
            return subprocess.CompletedProcess(argv, 0, "", "")
        result = None
        for attempt in range(retries):
            result = subprocess.run(argv, text=True, capture_output=True, input=stdin, check=False)
            if result.returncode == 0:
                break
            time.sleep(2 * (attempt + 1))
        return result

    def _dry_stdout(self, args):
        cfg = self.cfg
        if args[0] == "logs":
            return "%s\n::oom-kill::0\n::loadgen-exit::0\n" % MARK_START
        if args[0] != "get" or "json" not in args:
            return ""
        selector = args[args.index("-l") + 1] if "-l" in args else ""
        if selector.startswith("job-name="):
            pods = [fake_pod("<loadgen-pod>", cfg.namespace, [{"name": "loadgen"}], cfg.node)]
        elif selector == "app=" + cfg.inference_app:
            container = {
                "name": "inference-server",
                "command": ["taskset", "-c", "12-15", "stt-inference-server"],
                "env": [{"name": "CPU_PASSES", "value": "4"}, {"name": "MODEL_DELAY_MS", "value": "75"}],
            }
            pods = [
                fake_pod("<inference-pod-%d>" % i, cfg.namespace, [container], cfg.node)
                for i in range(3)
            ]
        elif selector == "app=" + cfg.svc:
            containers = [
                {"name": "gateway", "resources": {"limits": {"cpu": "1"}}},
                {"name": "cpu-pin", "args": ["taskset -a -pc 0,2 $p"]},
            ]
            pods = [fake_pod("<gateway-pod>", cfg.namespace, containers, cfg.node)]
        else:
            pods = []
        return json.dumps({"items": pods})

    def pods(self, selector):
        result = self.read("get", "pod", "-l", selector, "-o", "json")
        if result.returncode != 0:
            return None
        return json.loads(result.stdout).get("items", [])

    def node_pods(self):
        result = self.read(
            "get", "pods", "-A", "--field-selector", "spec.nodeName=" + self.cfg.node,
            "-o", "json", namespaced=False,
        )  # fmt: skip
        if result.returncode != 0:
            raise RunnerError("cannot list pods on %s: %s" % (self.cfg.node, result.stderr[-300:]))
        return json.loads(result.stdout).get("items", [])

    def top(self):
        result = self.read("top", "pod", "-A", "--no-headers", namespaced=False, retries=2)
        return parse_top(result.stdout) if result.returncode == 0 else None

    def cadvisor(self):
        """sweep.py's cAdvisor sample (kubelet `/metrics/cadvisor`, bench
        namespace only), or None."""
        if self.dry:
            self.show(
                "kubectl --context %s --request-timeout=20s get --raw /api/v1/nodes/%s/proxy/metrics/cadvisor"
                % (self.cfg.context, self.cfg.node)
            )
            return None
        try:
            return sweep.Sweep.cadvisor(None) or None
        except Exception:  # noqa: BLE001 - CPU sampling never fails an attempt
            return None

    # -- API proxy (admin endpoints of each inference pod) ----------------
    def start_proxy(self):
        argv = ["kubectl", "--context", self.cfg.context, "proxy", "--port=0", "--address=127.0.0.1"]
        if self.dry:
            self.show(shlex.join(argv) + "   # local API proxy, stopped at the end")
            return
        self.proxy = subprocess.Popen(
            argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True
        )
        line = self.proxy.stdout.readline()
        match = re.search(r"127\.0\.0\.1:(\d+)", line)
        if not match:
            self.stop_proxy()
            raise RunnerError("kubectl proxy did not start: %r" % line)
        self.proxy_url = "http://127.0.0.1:" + match.group(1)

    def stop_proxy(self):
        if self.proxy is not None:
            self.proxy.terminate()
            try:
                self.proxy.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proxy.kill()
                self.proxy.wait()
            self.proxy.stdout.close()
            self.proxy = None

    def admin_url(self, pod, path):
        return "%s/api/v1/namespaces/%s/pods/%s:%d/proxy%s" % (
            self.proxy_url, self.cfg.namespace, pod, self.cfg.admin_port, path,
        )  # fmt: skip

    def admin(self, method, pod, path, body=None, to_file=None, timeout=60.0, shown_body=None):
        """One request to a pod's admin listener. Returns the body, or the
        byte count when streamed to `to_file`. Raises OSError on failure."""
        url = self.admin_url(pod, path)
        if self.dry:
            self.show("%s %s%s" % (method, url, " " + shown_body if shown_body else ""))
            return 0 if to_file else b""
        request = urllib.request.Request(url, data=body, method=method)
        if body is not None:
            request.add_header("content-type", "application/json")
        with urllib.request.urlopen(request, timeout=timeout) as response:
            if to_file is None:
                return response.read()
            with open(to_file, "wb") as out:
                shutil.copyfileobj(response, out, 1 << 20)
            return os.path.getsize(to_file)

    def admin_status(self, pod):
        try:
            raw = self.admin("GET", pod, "/admin/status", timeout=15.0)
            return json.loads(raw) if raw else {}
        except (OSError, ValueError) as error:
            return {"error": str(error)}


# ── the attempt ─────────────────────────────────────────────────────────────


class Attempt:
    def __init__(self, cfg, log=sys.stderr):
        self.cfg = cfg
        self.log = log
        self.kube = Kube(cfg)
        self.invalid = []  # runner-level reasons this attempt cannot be trusted
        self.notes = {}

    def say(self, message):
        print("[%s] %s" % (time.strftime("%H:%M:%S"), message), file=self.log, flush=True)

    def sleep_until(self, deadline):
        if not self.cfg.dry_run:
            time.sleep(max(0.0, deadline - time.monotonic()))

    # -- before ------------------------------------------------------------
    def preflight(self):
        cfg, kube = self.cfg, self.kube
        gateways = kube.pods("app=" + cfg.svc)
        if not gateways:
            raise RunnerError("no gateway pod with app=%s in %s (deploy it first)" % (cfg.svc, cfg.namespace))
        if len(gateways) != 1:
            raise RunnerError("%d pods behind %s; the contract shape is one" % (len(gateways), cfg.svc))
        gateway = gateway_facts(gateways[0])
        if not gateway["ready"] or gateway["node"] != cfg.node:
            raise RunnerError("gateway %s is not ready on %s: %s" % (cfg.svc, cfg.node, gateway))

        inference = [inference_facts(pod) for pod in kube.pods("app=" + cfg.inference_app) or []]
        inference.sort(key=lambda facts: facts["pod"])
        if not inference:
            raise RunnerError("no inference pods with app=%s" % cfg.inference_app)
        unready = [f["pod"] for f in inference if not f["ready"] or f["node"] != cfg.node]
        if unready:
            raise RunnerError("inference pods not ready on %s: %s" % (cfg.node, unready))
        if cfg.inference_tag and not cfg.dry_run:
            wrong = [f["pod"] for f in inference if not str(f["image"]).endswith(":" + cfg.inference_tag)]
            if wrong:
                raise RunnerError(
                    "inference pods %s do not run tag %s (roll the inference server first)"
                    % (wrong, cfg.inference_tag)
                )
        return gateway, inference

    def node_state(self, own):
        foreign, other = split_node_pods(self.kube.node_pods(), self.cfg.namespace, own)
        if other and not self.cfg.allow_other_bench_pods:
            raise RunnerError(
                "other bench pods are running on %s: %s (scale them down, or pass "
                "--allow-other-bench-pods)" % (self.cfg.node, ", ".join(other))
            )
        usage = self.kube.top()
        return foreign, other, [
            {"pod": ref, "cpu_millicores": (usage or {}).get(ref)} for ref in foreign
        ]

    def set_epoch(self, inference, attempt_id, secret, seed):
        body = {"attempt_id": attempt_id, "run_secret": la.hex64(secret), "delay_seed": la.hex64(seed)}
        raw = json.dumps(body).encode()
        for facts in inference:
            pod = facts["pod"]
            try:
                self.kube.admin("POST", pod, "/admin/epoch", raw, shown_body=redact_epoch(body))
            except OSError as error:
                raise RunnerError(
                    "POST /admin/epoch on %s failed: %s (is the inference image harness v2, "
                    "with admin port %d?)" % (pod, error, self.cfg.admin_port)
                ) from error
            status = self.kube.admin_status(pod)
            facts["status_before"] = status
            if not self.cfg.dry_run and status.get("attempt_id") != attempt_id:
                raise RunnerError("%s did not take the epoch: %s" % (pod, status))

    # -- the Job -----------------------------------------------------------
    def job_pod(self, job):
        pods = self.kube.pods("job-name=" + job)
        return pods[0] if pods else None

    def logs(self, pod_name):
        result = self.kube.read("logs", pod_name, "-c", "loadgen", "--tail=2000", retries=1)
        return result.stdout if result.returncode == 0 else ""

    def wait_started(self, job):
        """Wait for the recorder-start marker. Returns `(pod name, monotonic
        time the recorder started, give or take one poll)`."""
        deadline = time.monotonic() + START_TIMEOUT_SECS
        while True:
            pod = self.job_pod(job)
            if pod:
                name = pod["metadata"]["name"]
                waiting = (container_status(pod, "loadgen").get("state") or {}).get("waiting") or {}
                if waiting.get("reason") in ("ErrImagePull", "ImagePullBackOff", "InvalidImageName"):
                    raise RunnerError("loadgen image cannot be pulled: %s" % waiting.get("message"))
                phase = pod["status"].get("phase")
                if phase in ("Running", "Succeeded", "Failed"):
                    if phase != "Running" or MARK_START in self.logs(name):
                        return name, time.monotonic()
            if time.monotonic() >= deadline:
                raise RunnerError("Job %s did not start within %d s" % (job, START_TIMEOUT_SECS))
            self.sleep_until(time.monotonic() + 1.0)

    def watch(self, pod_name, started):
        """Follow the run: poll the pod log for the exit marker and take two
        cAdvisor samples inside the steady state (all sessions up: from
        ramp + spread until send_end). cAdvisor refreshes every 10-15 s, so the
        first read is late enough that its sample is already steady. Returns
        `(markers, timed_out, s0, s1)`."""
        cfg = self.cfg
        steady = cfg.ramp_secs + cfg.spread_ms / 1000.0
        measure_end = steady + cfg.warmup_secs + cfg.measure_secs
        sample_at = [started + steady + min(16.0, (measure_end - steady) / 3), started + measure_end]
        samples = []
        expected = started + la.plan_secs(cfg)
        deadline = expected + END_SLACK_SECS
        while True:
            while len(samples) < 2 and (cfg.dry_run or time.monotonic() >= sample_at[len(samples)]):
                samples.append(self.kube.cadvisor())
            markers = parse_markers(self.logs(pod_name))
            if markers["exit_code"] is not None:
                break
            pod = self.pod_by_name(pod_name)
            if pod is None or (pod and pod["status"].get("phase") in ("Succeeded", "Failed")):
                markers = parse_markers(self.logs(pod_name))  # gone, or died under the wrapper
                break
            now = time.monotonic()
            if now >= deadline:
                return markers, True, *(samples + [None, None])[:2]
            # Rarely during the run (an early crash is still noticed within
            # 10 s), often once the recorder is due.
            wake = now + (10.0 if now < expected - 5 else 2.0)
            if len(samples) < 2:
                wake = min(wake, max(sample_at[len(samples)], now + 0.5))
            self.sleep_until(wake)
        return markers, False, *(samples + [None, None])[:2]

    def pod_by_name(self, pod_name):
        """The pod object; None when it no longer exists; False when the API
        could not be asked (never mistaken for a pod event)."""
        if self.cfg.dry_run:
            return self.job_pod(self.job)
        result = self.kube.read("get", "pod", pod_name, "-o", "json", "--ignore-not-found")
        if result.returncode != 0:
            return False
        return json.loads(result.stdout) if result.stdout.strip() else None

    def collect(self, pod_name, attempt_id, attempt_dir, scratch):
        """Stream the recorder's files out of the live pod (module docstring:
        ARTIFACT RETURN). Returns transfer stats; never raises for a failed
        transfer, because the attempt is sealed and judged regardless."""
        pin = "taskset -c %s " % shlex.quote(self.cfg.loadgen_cpuset) if self.cfg.loadgen_cpuset else ""
        argv = self.kube.argv("exec", pod_name, "-c", "loadgen", "--", "sh", "-c",
                              "cd /out && tar -cf - . | %sgzip -1" % pin)  # fmt: skip
        argv.remove("--request-timeout=20s")  # the stream outlives any request timeout
        if self.cfg.dry_run:
            self.kube.show(shlex.join(argv) + "   # stream unpacked locally, verified against LOADGEN_MANIFEST.json")
            return {}
        stats = {"tries": 0}
        for attempt in range(1, STREAM_TRIES + 1):
            incoming = os.path.join(scratch, "incoming-%d" % attempt)
            os.makedirs(incoming)
            began = time.monotonic()
            proc = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                    stderr=subprocess.PIPE)  # fmt: skip
            error = None
            try:
                stats.update(extract_stream(proc.stdout, attempt_id, incoming, scratch))
            except (tarfile.TarError, EOFError, OSError, RunnerError) as exc:
                error = "unpack: %s" % exc
            finally:
                proc.stdout.close()
                stderr = proc.stderr.read().decode("utf-8", "replace")
                proc.stderr.close()
                code = proc.wait()
            if error is None and code != 0:
                error = "kubectl exec exited %d: %s" % (code, stderr.strip()[-300:])
            bad = recorder_mismatches(incoming)
            if error is None and bad:
                error = "files differ from LOADGEN_MANIFEST.json: %s" % ", ".join(bad)
            stats.update(tries=attempt, secs=round(time.monotonic() - began, 1), error=error)
            if error is None or attempt == STREAM_TRIES:
                # Keep the last copy even if damaged: the judge then reports
                # the mismatch (INVALID) instead of the files being missing.
                for name in os.listdir(incoming):
                    os.replace(os.path.join(incoming, name), os.path.join(attempt_dir, name))
                return stats
            self.say("collect try %d failed (%s); retrying" % (attempt, error))
            shutil.rmtree(incoming, ignore_errors=True)
            time.sleep(3)
        return stats

    def fetch_ledgers(self, inference, attempt_id, attempt_dir):
        """Download every replica's ledger. Returns `(names, records)`; names
        is empty unless every replica produced a complete ledger for this
        attempt (module docstring: LEDGER ACCESS)."""
        cfg, kube = self.cfg, self.kube
        names, records = [], {}
        now = {f["pod"]: f for f in (inference_facts(p) for p in kube.pods("app=" + cfg.inference_app) or [])}
        for index, facts in enumerate(inference):
            pod, name = facts["pod"], "ledger-%d.bin" % index
            facts["ledger"] = name
            after = now.get(pod)
            facts["restarts_after"] = after["restarts"] if after else None
            if not cfg.dry_run and (after is None or after["uid"] != facts["uid"]):
                self.invalid.append("inference_pod_replaced")
                continue
            if not cfg.dry_run and after["restarts"] != facts["restarts"]:
                self.invalid.append("inference_pod_restarted")
                continue
            status = kube.admin_status(pod)
            facts["status_after"] = status
            if not cfg.dry_run and status.get("attempt_id") != attempt_id:
                self.invalid.append("inference_epoch_lost")
                continue
            path = os.path.join(attempt_dir, name)
            try:
                kube.admin("GET", pod, "/admin/ledger", to_file=path, timeout=300.0)
            except OSError as error:
                facts["ledger_error"] = str(error)
                self.invalid.append("ledger_fetch_failed")
                with contextlib.suppress(OSError):
                    os.remove(path)
                continue
            if cfg.dry_run:
                continue
            count = ledger_file_records(path)
            if count is None:
                facts["ledger_error"] = "incomplete ledger file"
                self.invalid.append("ledger_fetch_failed")
                os.remove(path)
                continue
            names.append(name)
            records[name] = count
        if self.invalid:
            # An incomplete witness would read as the gateway skipping
            # inference. Leave it out; the attempt is INVALID at runner level.
            for name in names:
                os.rename(os.path.join(attempt_dir, name), os.path.join(attempt_dir, "unlisted-" + name))
            return [], {}
        return names, records

    # -- the whole attempt ---------------------------------------------------
    def run(self):
        cfg, kube = self.cfg, self.kube
        began = time.monotonic()
        out_dir = os.path.abspath(os.path.join(cfg.out_root, cfg.campaign))
        attempt_id = cfg.attempt_id or la.new_attempt_id(cfg.label, cfg.sessions)
        attempt_dir = os.path.join(out_dir, attempt_id)
        scratch = os.path.join(out_dir, ".scratch-" + attempt_id)
        stt_eval = os.path.join(cfg.bin_dir, "stt-eval")
        if not cfg.dry_run:
            if os.path.exists(attempt_dir):
                raise RunnerError("attempt directory %s exists; attempts are never overwritten" % attempt_dir)
            la.require_binary(cfg.bin_dir, "stt-eval", "cargo build --release --locked -p stt-loadgen")
        seed = cfg.workload_seed if cfg.workload_seed is not None else secrets.randbits(64)
        secret = cfg.run_secret if cfg.run_secret is not None else secrets.randbits(64) or 1
        if getattr(cfg, "connect_by_ip", False) and not cfg.dry_run:
            ip = kube.read("get", "svc", cfg.svc, "-o", "jsonpath={.spec.clusterIP}").stdout.strip()
            if not re.fullmatch(r"\d+(\.\d+){3}", ip):
                raise RunnerError("--connect-by-ip: service %s has no ClusterIP (%r)" % (cfg.svc, ip))
            cfg.url = "ws://%s:%d/ws/stt" % (ip, cfg.port)
        manifest = build_job(cfg, attempt_id, seed)
        self.job = manifest["metadata"]["name"]

        gateway, inference = self.preflight()
        own = {gateway["pod"], *(f["pod"] for f in inference)}
        foreign, other, foreign_usage = self.node_state(own)
        env = inference[0]["env"]
        expected = {
            "cpu_passes": cfg.expect_cpu_passes
            if cfg.expect_cpu_passes is not None
            else int(env.get("CPU_PASSES") or 4),
            "model_delay_ms": cfg.expect_model_delay_ms
            if cfg.expect_model_delay_ms is not None
            else int(float(env.get("MODEL_DELAY_MS") or 75)),
        }

        s0 = s1 = None
        markers = {"started": False, "exit_code": None, "oom_kill": None}
        timed_out, pod, pod_name, pod_log, transfer = False, None, None, "", {}
        ledgers, records = [], {}
        kube.start_proxy()
        try:
            self.set_epoch(inference, attempt_id, secret, seed)
            if cfg.dry_run:
                print(json.dumps(manifest, indent=2), file=kube.out)
            applied = kube.mutate("apply", "-f", "-", stdin=json.dumps(manifest))
            if applied.returncode != 0:
                raise RunnerError("kubectl apply of the Job failed: %s" % applied.stderr[-400:])
            pod_name, started = self.wait_started(self.job)
            self.say("%s: recorder started in %s (%d sessions, %.0f s plan)"
                     % (attempt_id, pod_name, cfg.sessions, la.plan_secs(cfg)))  # fmt: skip
            # From here on there is an attempt: it is sealed whatever happens.
            if not cfg.dry_run:
                os.makedirs(scratch)
                os.makedirs(attempt_dir)
            markers, timed_out, s0, s1 = self.watch(pod_name, started)
            pod = self.pod_by_name(pod_name) or None
            pod_log = self.logs(pod_name)
            if pod is not None and pod["status"].get("phase") == "Running":
                transfer = self.collect(pod_name, attempt_id, attempt_dir, scratch)
                if transfer.get("error"):
                    self.say("collect failed: %s" % transfer["error"])
            else:
                transfer = {"error": "pod not running at collection; no recorder files"}
            ledgers, records = self.fetch_ledgers(inference, attempt_id, attempt_dir)
            after = kube.pods("app=" + cfg.svc) or []
            gateway_after = gateway_facts(after[0]) if after else None
        finally:
            kube.stop_proxy()
            if not cfg.keep_job:
                kube.mutate("delete", "job", self.job, "--ignore-not-found", "--wait=false")
                if pod_name:
                    # Read-only: let the pod go before the next attempt starts.
                    kube.read("wait", "--for=delete", "pod/" + pod_name, "--timeout=60s", retries=1)
        if cfg.dry_run:
            print("dry-run: would then write loadgen.log, runner.json and cluster.json into\n"
                  "  %s\nseal it (RUN_MANIFEST.json) and judge it with\n  %s %s --slo %s"
                  % (attempt_dir, stt_eval, attempt_dir, cfg.slo), file=kube.out)  # fmt: skip
            return None

        # A gateway pod that is gone or replaced counts as a restart.
        same_pod = gateway_after is not None and gateway_after["pod"] == gateway["pod"]
        restarts_after = gateway_after["restarts"] if same_pod else gateway["restarts"] + 1
        exit_code, reason = loadgen_outcome(markers, timed_out, pod)
        with open(os.path.join(attempt_dir, "loadgen.log"), "wb") as fh:
            for name in POD_LOG_FILES:
                with contextlib.suppress(OSError), open(os.path.join(scratch, name), "rb") as src:
                    shutil.copyfileobj(src, fh)
            fh.write(b"\n--- pod log ---\n" + pod_log.encode())
        digests = sorted({f["image_digest"] for f in inference})
        runner = build_runner_json(
            attempt_id=attempt_id,
            label=cfg.label,
            run_secret=secret,
            workload_seed=seed,
            expected=expected,
            loadgen={"exit_code": exit_code, "reason": reason,
                     "image_digest": image_digest(pod, "loadgen")},
            gateway={**gateway, "restarts_before": gateway["restarts"], "restarts_after": restarts_after},
            inference={"image_digest": ",".join(digests), "replicas": len(inference),
                       "affinity": inference[0]["affinity"], "ledgers": ledgers},
            node=cfg.node,
            foreign_pods=foreign,
            shape="%svcpu" % gateway["cpu_limit"],
        )  # fmt: skip
        limit = parse_cpu(gateway["cpu_limit"])
        cpu = (
            cpu_summary(s0, s1, gateway["pod"], pod_name, [f["pod"] for f in inference], limit)
            if s0 and s1
            else {"gateway": None, "loadgen": None, "inference": None}
        )
        cluster = {
            "format": "stt-cluster/1",
            "attempt_id": attempt_id,
            "context": cfg.context,
            "namespace": cfg.namespace,
            "url": cfg.url,
            "cpu": cpu,
            "gateway": {**gateway, "service": cfg.svc, "port": cfg.port,
                        "after": gateway_after, "cpu_limit_cores": limit},
            "loadgen": {"job": self.job, "pod": pod_name, "image": cfg.loadgen_image,
                        "cpu": cfg.loadgen_cpu, "memory": cfg.loadgen_mem, "cpuset": cfg.loadgen_cpuset,
                        "threads": cfg.loadgen_threads, "oom_kill": markers["oom_kill"],
                        "timed_out": timed_out, "transfer": transfer},
            "inference": [{k: v for k, v in f.items() if k != "env"} for f in inference],
            "foreign_pods": foreign_usage,
            "other_bench_pods": other,
            "runner_invalid": sorted(set(self.invalid)),
            "job_manifest": manifest,
        }  # fmt: skip
        la.write_atomic(os.path.join(attempt_dir, "runner.json"), la.dump_json(runner))
        la.write_atomic(os.path.join(attempt_dir, "cluster.json"), la.dump_json(cluster))
        records.update(la.recorder_record_counts(attempt_dir))
        la.seal(attempt_dir, records)
        shutil.rmtree(scratch, ignore_errors=True)
        run_secs = time.monotonic() - began

        with open(cfg.slo, "rb") as fh:
            slo_hash = hashlib.sha256(fh.read()).hexdigest()[:12]
        judge_began = time.monotonic()
        brief, message = la.judge_stt_eval(attempt_dir, cfg.slo, slo_hash, cfg.bin_dir)
        if brief is None:
            raise RunnerError("attempt %s is sealed but was not judged: %s" % (attempt_dir, message))
        verdict, codes = brief["verdict"], list(brief["reason_codes"])
        if cluster["runner_invalid"]:
            verdict = "INVALID"
            codes = ["runner:" + code for code in cluster["runner_invalid"]] + codes
        return {
            "attempt_id": attempt_id,
            "attempt_dir": attempt_dir,
            "sessions": cfg.sessions,
            "verdict": verdict,
            "judge_verdict": brief["verdict"],
            "reason_codes": codes,
            "publication_eligible": brief["publication_eligible"] and not cluster["runner_invalid"],
            "verdict_file": brief["file"],
            "loadgen": {"exit_code": exit_code, "reason": reason},
            "gateway_restarts": [gateway["restarts"], restarts_after],
            "gateway_last_reason": gateway_after["last_reason"] if gateway_after else None,
            "cpu": cpu,
            "foreign_pods": foreign_usage,
            "newest_p50_ms": brief["newest_p50_ms"],
            "run_secs": round(run_secs, 1),
            "judge_secs": round(time.monotonic() - judge_began, 1),
            "dir_bytes": la.dir_size_bytes(attempt_dir),
        }


def result_line(result):
    gateway = (result["cpu"] or {}).get("gateway") or {}
    return "%s %s %s | gw_cores=%s/%s throttled=%s foreign_pods=%d bytes=%d" % (
        result["attempt_id"],
        result["verdict"],
        ",".join(result["reason_codes"]) or "-",
        gateway.get("cores_mean"),
        gateway.get("cpu_limit_cores"),
        gateway.get("throttled_fraction"),
        len(result["foreign_pods"]),
        result["dir_bytes"],
    )


# ── entry points ────────────────────────────────────────────────────────────


def add_common_arguments(parser):
    """Flags shared with bisect_v2.py: the fixed timing contract (same numbers
    as run_point.sh, plus the recorder's margin and drain), the loadgen pod
    shape, and where things are."""
    parser.add_argument("--ramp-secs", type=int, default=30)
    parser.add_argument("--spread-ms", type=int, default=1000)
    parser.add_argument("--warmup-secs", type=int, default=10)
    parser.add_argument("--measure-secs", type=int, default=45)
    parser.add_argument("--margin-secs", type=int, default=5)
    parser.add_argument("--drain-secs", type=int, default=5)
    parser.add_argument("--loadgen-image", required=True, help="full image reference of the loadgen")
    parser.add_argument("--loadgen-pull-policy", default="Always",
                        help="Always: a re-pushed tag is never served stale (the digest is recorded)")  # fmt: skip
    parser.add_argument("--loadgen-cpu", type=int, default=8)
    parser.add_argument("--loadgen-mem", default=None, help="default: <loadgen-cpu>Gi")
    parser.add_argument("--loadgen-threads", type=int, default=None, help="default: --loadgen-cpu")
    parser.add_argument("--loadgen-cpuset", default="4-11", help='taskset CPU list; "" = unpinned')
    parser.add_argument("--memory-budget-mb", type=int, default=3072, help="recorder buffer budget")
    parser.add_argument("--hold-secs", type=int, default=900,
                        help="how long the pod waits for collection after the recorder exits")  # fmt: skip
    parser.add_argument("--inference-app", default="stt-inference-server")
    parser.add_argument("--inference-tag", default=None,
                        help="refuse to run unless every inference pod runs this image tag")  # fmt: skip
    parser.add_argument("--admin-port", type=int, default=9001)
    parser.add_argument("--context", default=sweep.CTX)
    parser.add_argument("--namespace", default=sweep.NS)
    parser.add_argument("--node", default=sweep.NODE)
    parser.add_argument("--campaign", required=True, help="directory under --out-root")
    parser.add_argument("--out-root", default=DEFAULT_OUT_ROOT)
    parser.add_argument("--slo", default=la.DEFAULT_SLO)
    parser.add_argument("--bin-dir", default=os.path.join("target", "release"))
    parser.add_argument("--expect-cpu-passes", type=int, default=None, help="default: inference pod env")
    parser.add_argument("--expect-model-delay-ms", type=int, default=None, help="default: inference pod env")
    parser.add_argument("--allow-other-bench-pods", action="store_true")
    parser.add_argument("--keep-job", action="store_true", help="do not delete the Job afterwards")
    parser.add_argument("--connect-by-ip", action="store_true",
                        help="give the loadgen the Service's ClusterIP instead of its DNS name "
                             "(one resolver timeout is 5 s, the same as the connect timeout)")  # fmt: skip
    parser.add_argument("--dry-run", action="store_true",
                        help="print every command and the Job manifest; execute nothing")  # fmt: skip


def build_parser():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--key", default=None, help="gateway key from sweep.py (sets service, port, label)")
    parser.add_argument("--svc", default=None, help="gateway Service name (instead of --key)")
    parser.add_argument("--port", type=int, default=None)
    parser.add_argument("--label", default=None)
    parser.add_argument("--sessions", type=int, required=True)
    parser.add_argument("--attempt-id", default=None)
    parser.add_argument("--workload-seed", type=la.parse_u64, default=None, help="default: random u64")
    parser.add_argument("--run-secret", type=la.parse_u64, default=None, help="default: random u64")
    add_common_arguments(parser)
    return parser


def key_label(key):
    """sweep.py's label for a gateway key."""
    return sweep.key_label(key)


def finalize_config(cfg):
    if getattr(cfg, "key", None):
        if cfg.key not in sweep.ALL:
            raise RunnerError("unknown gateway key %r" % cfg.key)
        spec = sweep.ALL[cfg.key]
        cfg.svc = cfg.svc or spec[0]
        cfg.port = cfg.port or spec[1]
        cfg.label = cfg.label or key_label(cfg.key)
    if not (cfg.svc and cfg.port and cfg.label):
        raise RunnerError("give --key, or --svc, --port and --label")
    for word, flag in ((cfg.label, "--label"), (cfg.campaign, "--campaign")):
        if not SAFE_FILE.fullmatch(word):
            raise RunnerError("%s must be a plain file-name word, got %r" % (flag, word))
    if cfg.sessions < 1:
        raise RunnerError("--sessions must be positive")
    if cfg.run_secret == 0:
        raise RunnerError("--run-secret 0 is INVALID by contract 7.7")
    cfg.loadgen_mem = cfg.loadgen_mem or "%dGi" % cfg.loadgen_cpu
    cfg.loadgen_threads = cfg.loadgen_threads or cfg.loadgen_cpu
    cfg.url = "ws://%s.%s.svc.cluster.local:%d/ws/stt" % (cfg.svc, cfg.namespace, cfg.port)
    if not hasattr(cfg, "attempt_id"):
        cfg.attempt_id = None
    # sweep.py's helpers (cAdvisor) address the cluster through module globals.
    sweep.CTX, sweep.NS, sweep.NODE = cfg.context, cfg.namespace, cfg.node
    return cfg


def run_attempt(cfg, log=sys.stderr):
    """Run one attempt for a finalized config. Returns the result dict (None
    in dry-run). Raises RunnerError when no attempt could be started."""
    return Attempt(cfg, log).run()


def _terminate(_signum, _frame):
    raise SystemExit(143)


def main(argv=None):
    signal.signal(signal.SIGTERM, _terminate)  # so `finally` deletes the Job
    try:
        cfg = finalize_config(build_parser().parse_args(argv))
        result = run_attempt(cfg)
    except RunnerError as error:
        print("cluster_attempt: %s" % error, file=sys.stderr)
        return 2
    if result is not None:
        print("%s (%.1f s run, %.1f s judge)" % (result["attempt_dir"], result["run_secs"],
                                                 result["judge_secs"]), file=sys.stderr)  # fmt: skip
        print(result_line(result))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
