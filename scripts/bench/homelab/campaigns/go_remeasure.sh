#!/usr/bin/env bash
# Re-measure the Go gateway after a code change, against a same-day control on
# the image it replaces. Sequential, resumable (a shape with a result file is
# skipped). Results in results/homelab/v2/<campaign>/.
#
#   scripts/bench/homelab/campaigns/go_remeasure.sh control|base|four|restore <new-image-tag> [campaign]
#
# control  old image (colocated-rerun) at 1 vCPU: one attempt each at run10's edge and two steps above
# base     new image at 1 and 2 vCPU on the standard layout
# four     new image at 4 vCPU on the 4-vCPU layout (values-colocated-4vcpu.yaml)
# restore  put the release back on the standard layout with the run10 images
set -u
cd "$(dirname "$0")/../../../.."

WHICH="${1:?usage: $0 control|base|four|restore <new-image-tag> [campaign]}"
TAG="${2:?new image tag}"
CAMPAIGN="${3:-go-$TAG}"
REG=ghcr.io/cezarc1/websocket-stt-bench
LOG="results/homelab/$CAMPAIGN-logs"
mkdir -p "$LOG"

# The pod's cpu-pin sidecar is the loadgen image at the chart-wide tag, so that tag
# stays colocated-rerun and only the Go server's own image moves to the new tag.
run() { # campaign key go-image-tag bisect-flags...
  local campaign=$1 key=$2 tag=$3; shift 3
  local gw=()
  [ "$tag" = colocated-rerun ] || gw=(--gateway-image-tag "$tag")
  if [ -e "results/homelab/v2/$campaign/$key.result.json" ]; then
    echo "[$(date +%T)] skip $campaign/$key (result exists)"; return
  fi
  echo "[$(date +%T)] start $campaign/$key tag $tag $*"
  python3 scripts/bench/homelab/bisect_v2.py "$key" "$@" --campaign "$campaign" \
    --image-tag colocated-rerun "${gw[@]}" --inference-tag harness-v2 --loadgen-image "$REG/loadgen:harness-v2" \
    --pack all > "$LOG/$campaign-$key.log" 2>&1
  echo "[$(date +%T)] done $campaign/$key exit $? :: $(tail -1 "$LOG/$campaign-$key.log" | cut -c1-300)"
}

case "$WHICH" in
  control) run "$CAMPAIGN-control" goNethttp colocated-rerun --prior 3200 --points 3200,3400 ;;
  base)
    run "$CAMPAIGN" goNethttp "$TAG" --prior "${PRIOR_1V:-3800}" --no-baseline --max-points 10
    run "$CAMPAIGN" goNethttp-2vcpu "$TAG" --prior "${PRIOR_2V:-5000}" --no-baseline --max-points 10
    ;;
  four)
    run "$CAMPAIGN" goNethttp-4vcpu "$TAG" --prior "${PRIOR_4V:-9500}" --no-baseline --max-points 10 \
      --placement values-colocated-4vcpu.yaml --loadgen-cpuset 8-15
    ;;
  restore) exec scripts/bench/homelab/campaigns/amdahl4_campaign.sh restore ;;
  *) echo "unknown stage $WHICH" >&2; exit 2 ;;
esac
echo "[$(date +%T)] stage $WHICH finished"
