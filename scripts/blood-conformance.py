"""Run only the Blood gateway against the unmodified Rust conformance binary."""

import subprocess
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace

from bench import local_attempt


def run(delay, script=None, clients=16):
    binaries = Path("target/debug")
    cfg = SimpleNamespace(
        bin_dir=binaries,
        gateway_cmd=(
            "PORT={port} INFERENCE_URL={inference_url} CPU_PASSES=4 "
            f"MODEL_DELAY_MS={delay} INFERENCE_HTTP_CLIENTS={clients} "
            "FLUSH_INTERVAL_MS=1000 FLUSH_PHASE_JITTER_MS=0 target/debug/stt-blood"
        ),
        gateway_port=None,
        inference_env={
            "CPU_PASSES": "4",
            "MODEL_DELAY_MS": str(delay),
            "MODEL_JITTER_SIGMA": "0",
            "MODEL_LONGTAIL_PROB": "0",
            "MODEL_BATCH_WAIT_MAX_MS": "0",
            "LEDGER_CAPACITY": "4096",
        },
    )
    children = local_attempt.Children()
    with tempfile.TemporaryDirectory() as scratch:
        try:
            stack = local_attempt.start_stack(cfg, children, scratch)
            if not local_attempt.http_ok(
                f"http://127.0.0.1:{stack.gateway_port}/health"
            ):
                raise RuntimeError("Blood health check failed")
            if script:
                command = [
                    ".tools/bin/bun",
                    f"services/blood-vein/tests/{script}",
                    stack.ws_url,
                    stack.admin_url,
                ]
            else:
                command = [
                    binaries / "stt-conformance",
                    "--service",
                    f"blood-vein={stack.ws_url}",
                ]
            subprocess.run(command, check=True, timeout=60 if script else 90)
        except Exception:
            for name in ("gateway.log", "inference.log"):
                print(local_attempt.tail(Path(scratch) / name), file=sys.stderr)
            raise
        finally:
            children.stop_all()


if __name__ == "__main__":
    run(75)
    run(1500, "slow-model.mjs")
    run(1500, "adversarial.mjs")
    run(1500, "overload.mjs", clients=1)
