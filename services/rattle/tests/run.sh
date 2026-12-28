#!/usr/bin/env bash
# run.sh IMAGE: tests a gateway image on this machine, and stops what it started.
# It needs Python 3.10 or later, and `cargo build --locked -p stt-inference-server -p stt-loadgen --bin stt-inference-server --bin stt-conformance`.
set -euo pipefail
cd "$(dirname "$0")/../../.."
image=${1:?usage: run.sh IMAGE}
pids=() containers=()
trap 'docker rm -f ${containers[@]+"${containers[@]}"} >/dev/null 2>&1 || true; kill ${pids[@]+"${pids[@]}"} 2>/dev/null || true' EXIT

simulator() { # port, admin port, delay
  PORT=$1 ADMIN_PORT=$2 MODEL_DELAY_MS=$3 MODEL_JITTER_SIGMA=0 MODEL_LONGTAIL_PROB=0 MODEL_MAX_CONCURRENT=512 \
    target/debug/stt-inference-server >/dev/null 2>&1 &
  pids+=($!)
}
gateway() { # port, inference port, settings
  local name=rattle-test-$1 port=$1 upstream=$2
  shift 2
  containers+=("$name")
  docker run -d --name "$name" --platform linux/amd64 --cpus 1 --memory 1g --cap-drop ALL \
    --security-opt no-new-privileges --init -p "127.0.0.1:$port:9500" --add-host host.docker.internal:host-gateway \
    -e INFERENCE_URL="http://host.docker.internal:$upstream" -e WORKER_THREADS=1 "$@" "$image" >/dev/null
}
simulator 9600 9601 75
simulator 9610 9611 1200
gateway 9500 9600 -e FLUSH_PHASE_JITTER_MS=0
gateway 9510 9610 -e CPU_PASSES=3 -e MODEL_DELAY_MS=1200
gateway 9520 9620 -e INFERENCE_HTTP_CLIENTS=1
gateway 9530 9600 -e FLUSH_PHASE_JITTER_MS=1000

status=0
python3 services/rattle/tests/wire_test.py || status=1
for _ in 1 2 3; do
  target/debug/stt-conformance --service rattle=ws://127.0.0.1:9500/ws/stt || status=1
done
for name in "${containers[@]}"; do
  state=$(docker inspect -f '{{.State.Status}} {{.State.ExitCode}}' "$name")
  [ "$state" = "running 0" ] || { echo "$name: $state"; docker logs --tail 5 "$name"; status=1; }
done
exit $status
