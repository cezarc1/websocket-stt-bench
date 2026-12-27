#!/usr/bin/env bash
# 4-vCPU edges on the post-review images, so the 1-2-4 scaling chart shows one
# set of images. Uses the 4-vCPU core layout that campaign amdahl4 validated
# (server on CPUs 0,2,4,6; loadgen 8-15; inference 16-23) and connects by IP.
# Sequential, resumable (a key with a result file is skipped).
#
#   scripts/bench/homelab/campaigns/review_fixes_4vcpu.sh run|restore
set -u
cd "$(dirname "$0")/../../../.."

WHICH="${1:?usage: $0 run|restore}"
CAMPAIGN=review-fixes-4vcpu
REG=ghcr.io/cezarc1/websocket-stt-bench
OUT="results/homelab/v2/$CAMPAIGN"
LOG=results/homelab/review-fixes-logs
mkdir -p "$OUT" "$LOG"

[ "$WHICH" = restore ] && exec scripts/bench/homelab/campaigns/amdahl4_campaign.sh restore
[ "$WHICH" = run ] || { echo "unknown stage $WHICH" >&2; exit 2; }

# key:prior:server image tag. Priors: run10's 4-vCPU edge, or the curve through
# tonight's 1- and 2-vCPU edges where the setting changed (Go, Java).
SHAPES="elixir-4vcpu:4200:review-fixes pythonFt315-4vcpu:4400:review-fixes
        pythonGil315-4vcpu:3800:review-fixes scalaPekko-4vcpu:3400:review-fixes
        goClients16-4vcpu:8800:review-fixes javaCarriers8-4vcpu:11000:review-fixes2"

for shape in $SHAPES; do
  IFS=: read -r key prior tag <<<"$shape"
  if [ -e "$OUT/$key.result.json" ]; then
    echo "[$(date +%T)] skip $CAMPAIGN/$key (result exists)"
    continue
  fi
  if [ "$(df -g . | awk 'NR==2 {print $4}')" -lt 8 ]; then
    echo "[$(date +%T)] stop: under 8 GB free"; break
  fi
  echo "[$(date +%T)] start $CAMPAIGN/$key search from $prior, image $tag, 4-vCPU layout --connect-by-ip"
  python3 scripts/bench/homelab/bisect_v2.py "$key" --prior "$prior" --no-baseline --max-points 8 \
    --campaign "$CAMPAIGN" --image-tag colocated-rerun --gateway-image-tag "$tag" \
    --inference-tag harness-v2 --loadgen-image "$REG/loadgen:harness-v2" \
    --placement values-colocated-4vcpu.yaml --loadgen-cpuset 8-15 --pack all --connect-by-ip \
    > "$LOG/$CAMPAIGN-$key.log" 2>&1
  echo "[$(date +%T)] done $CAMPAIGN/$key exit $? :: $(tail -1 "$LOG/$CAMPAIGN-$key.log" | cut -c1-300)"
done
echo "[$(date +%T)] 4vcpu searches finished"
