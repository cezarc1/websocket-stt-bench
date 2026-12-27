#!/usr/bin/env bash
# One edge search for a review-fixes image with the loadgen connecting by Service
# IP (see docs/research/LOG.md 2026-12-17: per-session DNS lookups cost edges).
# Resumable: a key with a result file in the campaign is skipped.
#
#   scripts/bench/homelab/campaigns/review_fixes_search.sh <name> <key> <prior> [max-points]
#   e.g. review_fixes_search.sh edge3 typescriptBun 5200
set -u
cd "$(dirname "$0")/../../../.."

NAME="${1:?name}"; KEY="${2:?key}"; PRIOR="${3:?prior}"; MAXP="${4:-8}"
TAG="${TAG:-review-fixes}"
CAMPAIGN="$TAG-$NAME"
REG=ghcr.io/cezarc1/websocket-stt-bench
LOG="results/homelab/$TAG-logs"
mkdir -p "$LOG"

if [ -e "results/homelab/v2/$CAMPAIGN/$KEY.result.json" ]; then
  echo "[$(date +%T)] skip $CAMPAIGN/$KEY (result exists)"; exit 0
fi
echo "[$(date +%T)] start $CAMPAIGN/$KEY search from $PRIOR (max $MAXP) --connect-by-ip"
python3 scripts/bench/homelab/bisect_v2.py "$KEY" --prior "$PRIOR" --no-baseline --max-points "$MAXP" \
  --campaign "$CAMPAIGN" --image-tag colocated-rerun --gateway-image-tag "$TAG" \
  --inference-tag harness-v2 --loadgen-image "$REG/loadgen:harness-v2" --pack all --connect-by-ip \
  > "$LOG/$CAMPAIGN-$KEY.log" 2>&1
echo "[$(date +%T)] done $CAMPAIGN/$KEY exit $? :: $(tail -1 "$LOG/$CAMPAIGN-$KEY.log" | cut -c1-300)"
