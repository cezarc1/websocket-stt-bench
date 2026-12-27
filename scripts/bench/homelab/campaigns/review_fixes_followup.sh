#!/usr/bin/env bash
# Fixed-point follow-ups to the review-fixes campaign: confirm edges the capped
# searches did not confirm, and single-setting A/B checks. Sequential, resumable.
# Results in results/homelab/v2/<campaign>-<name>/.
#
#   scripts/bench/homelab/campaigns/review_fixes_followup.sh <name> <key> <points>
#   e.g. review_fixes_followup.sh confirm ocamlOxcamlEpoll 9600,9700
# A setting A/B uses a variant key defined in sweep.py (its extra --set values).
# The loadgen is given the Service IP, not its DNS name (CONNECT_BY_IP=0 for the name):
# a per-session lookup that hits the resolver's 5 s retry is a connect timeout.
set -u
cd "$(dirname "$0")/../../../.."

NAME="${1:?name}"; KEY="${2:?key}"; POINTS="${3:?points}"
TAG="${TAG:-review-fixes}"
CAMPAIGN="$TAG-$NAME"
REG=ghcr.io/cezarc1/websocket-stt-bench
LOG="results/homelab/$TAG-logs"
mkdir -p "$LOG"

if [ -e "results/homelab/v2/$CAMPAIGN/$KEY.result.json" ]; then
  echo "[$(date +%T)] skip $CAMPAIGN/$KEY (result exists)"; exit 0
fi
by_ip=(--connect-by-ip)
[ "${CONNECT_BY_IP:-1}" = 1 ] || by_ip=()
echo "[$(date +%T)] start $CAMPAIGN/$KEY points $POINTS ${by_ip[*]:-}"
python3 scripts/bench/homelab/bisect_v2.py "$KEY" --prior "${POINTS%%,*}" --points "$POINTS" \
  --campaign "$CAMPAIGN" --image-tag colocated-rerun --gateway-image-tag "$TAG" \
  --inference-tag harness-v2 --loadgen-image "$REG/loadgen:harness-v2" --pack all "${by_ip[@]}" \
  > "$LOG/$CAMPAIGN-$KEY.log" 2>&1
echo "[$(date +%T)] done $CAMPAIGN/$KEY exit $? :: $(tail -1 "$LOG/$CAMPAIGN-$KEY.log" | cut -c1-300)"
