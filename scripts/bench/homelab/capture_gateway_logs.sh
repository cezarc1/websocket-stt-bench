#!/usr/bin/env bash
# Save a server pod's stdout while attempts run: the runner keeps no server logs,
# and some servers (Java: -Xlog:gc*) print what explains a stall there.
# Read-only on the cluster: `kubectl get` and `kubectl logs -f` in the bench namespace.
#
#   capture_gateway_logs.sh <pod-name-prefix> <start-marker> <end-marker> <out-dir>
# Waits for <start-marker> in the driver log, follows every pod whose name starts
# with the prefix until <end-marker> appears, one file per pod, wall-clock stamped.
set -u
cd "$(dirname "$0")/../../.."
PREFIX="${1:?pod prefix}"; START="${2:?start marker}"; END="${3:?end marker}"; OUT="${4:?out dir}"
DRIVER=results/homelab/review-fixes-driver.log
K=(kubectl --context cezar-4090-cluster -n stt-bench --request-timeout=20s)
mkdir -p "$OUT"
until grep -q "$START" "$DRIVER"; do sleep 20; done
pids=()
while ! grep -q "$END" "$DRIVER"; do
  for pod in $("${K[@]}" get pods --no-headers 2>/dev/null | awk -v p="$PREFIX" 'index($1,p)==1 && $3=="Running" {print $1}'); do
    f="$OUT/pod-$pod.log"
    if [ ! -e "$f" ]; then
      kubectl --context cezar-4090-cluster -n stt-bench logs -f --all-containers --prefix --timestamps "$pod" > "$f" 2>&1 &
      pids+=($!)
      echo "[$(date +%T)] following $pod"
    fi
  done
  sleep 5
done
sleep 5
for p in "${pids[@]:-}"; do [ -n "$p" ] && kill "$p" 2>/dev/null; done
echo "[$(date +%T)] log capture finished: $(ls "$OUT" | wc -l | tr -d ' ') pod logs in $OUT"
