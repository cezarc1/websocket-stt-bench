#!/usr/bin/env bash
# CPU-profile a server pod at one fixed load. Two attempts run back to back on
# one pod: `perf record` slices during the first, reports and syscall counts
# after it (so the reports do not eat the server's CPU quota while it is judged).
# The profiler is a privileged debug container in the server pod, sharing only
# that pod's process namespace; it goes away with the pod. Bench namespace only.
# It runs as root (the pod itself is non-root): profile_debug_profile.json.
#
#   profile_server.sh <sweep-key>:<pod-name-prefix>:<process-name-prefix> [...]   env: TAG, SESSIONS, CAMPAIGN
# Output: results/homelab/profile/<campaign>/<key>.{perf.txt,driver.log,debug.log}
set -u
cd "$(dirname "$0")/../../.."
TAG="${TAG:-review-fixes}"; SESSIONS="${SESSIONS:-6000}"
REG=ghcr.io/cezarc1/websocket-stt-bench
CAMPAIGN="${CAMPAIGN:-profile-$TAG}"
OUT="results/homelab/profile/$CAMPAIGN"; mkdir -p "$OUT"
K=(kubectl --context cezar-4090-cluster -n stt-bench --request-timeout=20s)
INPOD="$(cat scripts/bench/homelab/profile_in_pod.sh)"
for pair in "$@"; do
  IFS=: read -r key prefix comm <<<"$pair"; lpid=""
  if [ -e "results/homelab/v2/$CAMPAIGN/$key.result.json" ]; then
    echo "[$(date +%T)] skip $key (result exists)"; continue
  fi
  echo "[$(date +%T)] start $key at $SESSIONS, twice on one pod"
  python3 scripts/bench/homelab/bisect_v2.py "$key" --prior "$SESSIONS" --points "$SESSIONS,$SESSIONS" --reuse-pod --settle-secs 45 \
    --campaign "$CAMPAIGN" --image-tag colocated-rerun --gateway-image-tag "$TAG" \
    --inference-tag harness-v2 --loadgen-image "$REG/loadgen:harness-v2" --pack all --connect-by-ip \
    > "$OUT/$key.driver.log" 2>&1 &
  bpid=$!
  pod=""
  while kill -0 "$bpid" 2>/dev/null && [ -z "$pod" ]; do
    pod=$("${K[@]}" get pods --no-headers 2>/dev/null | awk -v p="$prefix" 'index($1,p)==1 && $3=="Running" {split($2,r,"/"); if (r[1]==r[2]) {print $1; exit}}')
    [ -n "$pod" ] || sleep 2
  done
  if [ -n "$pod" ]; then
    echo "[$(date +%T)] attaching profiler to $pod"
    "${K[@]}" debug "$pod" --profile=sysadmin --custom=scripts/bench/homelab/profile_debug_profile.json --image=debian:bookworm-slim --target=gateway --container=perf \
      -- sh -c "$INPOD" sh "$comm" > "$OUT/$key.debug.log" 2>&1
    for _ in $(seq 40); do "${K[@]}" logs "$pod" -c perf >/dev/null 2>&1 && break; sleep 1; done
    kubectl --context cezar-4090-cluster -n stt-bench logs -f --timestamps "$pod" -c perf > "$OUT/$key.perf.txt" 2>&1 &
    lpid=$!
  else
    echo "[$(date +%T)] no server pod seen for $key"
  fi
  wait "$bpid"; echo "[$(date +%T)] done $key exit $? :: $(tail -1 "$OUT/$key.driver.log" | cut -c1-240)"
  [ -n "$lpid" ] && { sleep 3; kill "$lpid" 2>/dev/null; }
done
echo "[$(date +%T)] profile queue finished"
