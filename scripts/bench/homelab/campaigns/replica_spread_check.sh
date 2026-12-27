#!/usr/bin/env bash
# Does the 16-connection error wall at 2 vCPU come from how few connections land
# on the simulator's three replicas? docs/research/LOG.md 2026-12-19 (budget and
# predictions). Three fixed-point pairs; the last one runs on the standard layout
# and so puts the simulator back on three replicas.
set -u
cd "$(dirname "$0")/../../../.."
REG=ghcr.io/cezarc1/websocket-stt-bench
LOG=results/homelab/replica-spread-logs
mkdir -p "$LOG"
run() { # campaign key gateway-tag points [extra bisect args]
  local campaign=$1 key=$2 tag=$3 points=$4; shift 4
  [ -e "results/homelab/v2/$campaign/$key.result.json" ] && { echo "[$(date +%T)] skip $campaign/$key"; return; }
  echo "[$(date +%T)] start $campaign/$key $points $*"
  python3 scripts/bench/homelab/bisect_v2.py "$key" --prior "${points%%,*}" --points "$points" \
    --campaign "$campaign" --image-tag colocated-rerun --gateway-image-tag "$tag" \
    --inference-tag harness-v2 --loadgen-image "$REG/loadgen:harness-v2" --pack all --connect-by-ip "$@" \
    > "$LOG/$campaign-$key.log" 2>&1
  echo "[$(date +%T)] done $campaign/$key exit $? :: $(tail -1 "$LOG/$campaign-$key.log" | cut -c1-260)"
}
run replica-spread-one rustClients16-2vcpu lean-only 11000,11400 --inference-replicas 1
run replica-spread-one goClients16-2vcpu review-fixes 7000,7400 --inference-replicas 1
run replica-spread-64 rustClients64-2vcpu lean-only 11000,11400
kubectl --context cezar-4090-cluster -n stt-bench get pods --no-headers | awk '{print $1, $3}'
echo "[$(date +%T)] replica spread check finished"
