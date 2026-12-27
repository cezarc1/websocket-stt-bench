#!/usr/bin/env bash
# amdahl4: does the scaling curve implied by each gateway's 1 -> 2 vCPU step
# predict its 4-vCPU capacity? One search per shape on the 4-vCPU core layout
# (charts/stt-bench/values-colocated-4vcpu.yaml), each starting at its
# prediction. Sequential, resumable (a shape with a result file is skipped).
#
#   scripts/bench/homelab/campaigns/amdahl4_campaign.sh control|sample|python-alt|go-control|probes|java|edges|restore [campaign]
#
# control     elixir-2vcpu on the new layout; run10 confirmed 2400, first fail 2500
# sample      elixir, pythonFt315 and goNethttp at 4 vCPU
# python-alt  pythonFt315 at 4 vCPU with one Granian runtime thread per worker
# go-control  goNethttp-2vcpu on the new layout; run10 confirmed 4400, first fail 4500
# probes      scalaPekko and pythonGil315 at 4 vCPU: one attempt each at the estimate -10% and +10%
# java        javaHelidonNima at 4 vCPU, full search (no trustworthy prior)
# edges       scalaPekko and pythonGil315 at 4 vCPU, searching up from the load each passed as a probe;
#             run it under its own campaign name (amdahl4-edges), since the probes' result files exist
# restore     put the release back on the standard layout (inference on CPUs 12-15)
set -u
cd "$(dirname "$0")/../../../.."

WHICH="${1:?usage: $0 control|sample|python-alt|go-control|probes|java|edges|restore [campaign]}"
CAMPAIGN="${2:-amdahl4}"
REG=ghcr.io/cezarc1/websocket-stt-bench
CTX=cezar-4090-cluster
OUT="results/homelab/v2/$CAMPAIGN"
LOG="results/homelab/$CAMPAIGN-logs"
mkdir -p "$OUT" "$LOG"

# key:prior(:extra bisect flag)*
case "$WHICH" in
  control) SHAPES="elixir-2vcpu:2400:--no-baseline:--max-points=6" ;;
  sample) SHAPES="elixir-4vcpu:4100 pythonFt315-4vcpu:3900 goNethttp-4vcpu:5400" ;;
  python-alt) SHAPES="pythonFt315Rt4-4vcpu:${PY_PRIOR:-4300}:--no-baseline:--max-points=6" ;;
  go-control) SHAPES="goNethttp-2vcpu:4400:--no-baseline:--max-points=8" ;;
  probes) SHAPES="scalaPekko-4vcpu:2700:--points=2500,3000 pythonGil315-4vcpu:3400:--points=3100,3700" ;;
  java) SHAPES="javaHelidonNima-4vcpu:8600:--max-points=12" ;;
  edges) SHAPES="scalaPekko-4vcpu:3000:--no-baseline:--max-points=10 pythonGil315-4vcpu:3700:--no-baseline:--max-points=10" ;;
  restore)
    helm --kube-context "$CTX" upgrade --install stt-bench charts/stt-bench -n stt-bench \
      -f charts/stt-bench/values-colocated.yaml -f scripts/bench/homelab/values-1vcpu.yaml \
      --set images.tag=colocated-rerun --set inference.imageTag=harness-v2 \
      --set inference.adminPort=9001 --wait --timeout 8m
    exit $?
    ;;
  *) echo "unknown stage $WHICH" >&2; exit 2 ;;
esac

for shape in $SHAPES; do
  IFS=: read -r key prior flags <<<"$shape"
  if [ -e "$OUT/$key.result.json" ]; then
    echo "[$(date +%T)] skip $key (result exists)"
    continue
  fi
  echo "[$(date +%T)] start $key prior $prior ${flags//:/ }"
  # shellcheck disable=SC2086
  python3 scripts/bench/homelab/bisect_v2.py "$key" --prior "$prior" ${flags//:/ } \
    --campaign "$CAMPAIGN" --image-tag colocated-rerun --inference-tag harness-v2 \
    --loadgen-image "$REG/loadgen:harness-v2" \
    --placement values-colocated-4vcpu.yaml --loadgen-cpuset 8-15 --pack all \
    > "$LOG/$CAMPAIGN-$key.log" 2>&1
  echo "[$(date +%T)] done $key exit $? :: $(tail -1 "$LOG/$CAMPAIGN-$key.log" | cut -c1-300)"
done
echo "[$(date +%T)] stage $WHICH finished"
