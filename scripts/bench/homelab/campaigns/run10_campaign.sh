#!/usr/bin/env bash
# run10: re-measure every gateway shape with the v2 harness, one bisect per
# shape, each starting at its run9 confirmed capacity. Sequential (the node is
# one instrument), resumable (a shape with a result file is skipped), and a
# failed shape does not stop the rest.
#
#   scripts/bench/homelab/campaigns/run10_campaign.sh fast|1vcpu|2vcpu|all [campaign]
set -u
cd "$(dirname "$0")/../../../.."

WHICH="${1:-all}"
CAMPAIGN="${2:-run10}"
REG=ghcr.io/cezarc1/websocket-stt-bench
OUT="results/homelab/v2/$CAMPAIGN"
LOG="results/homelab/run10-logs"
mkdir -p "$OUT" "$LOG"

# key:run9-confirmed
FAST="cpp23UWebsockets:8300 rustSync:7500 rust:5100
cpp23UWebsockets-2vcpu:9000 rustSync-2vcpu:8700 rust-2vcpu:8300"
ONE="ocamlOxcamlEpoll:4800 typescriptBun:3400 goNethttp:3250 javaHelidonNima:3200
ocamlOxcaml:3200 ocamlWebsocketAsync:2600 pythonFt315:1450 pythonGil315:1450
elixir:1350 scalaPekko:1300"
TWO="javaHelidonNima-2vcpu:5600 goNethttp-2vcpu:4400 pythonFt315-2vcpu:2500
elixir-2vcpu:2400 scalaPekko-2vcpu:2050 pythonGil315-2vcpu:1950"

case "$WHICH" in
  fast) SHAPES="$FAST" ;;
  1vcpu) SHAPES="$ONE" ;;
  2vcpu) SHAPES="$TWO" ;;
  all) SHAPES="$FAST $ONE $TWO" ;;
  *) echo "usage: $0 fast|1vcpu|2vcpu|all [campaign]" >&2; exit 2 ;;
esac

for shape in $SHAPES; do
  key="${shape%%:*}"
  prior="${shape##*:}"
  if [ -e "$OUT/$key.result.json" ]; then
    echo "[$(date +%T)] skip $key (result exists)"
    continue
  fi
  echo "[$(date +%T)] start $key prior $prior"
  python3 scripts/bench/homelab/bisect_v2.py "$key" --prior "$prior" \
    --campaign "$CAMPAIGN" --image-tag colocated-rerun --inference-tag harness-v2 \
    --loadgen-image "$REG/loadgen:harness-v2" > "$LOG/$CAMPAIGN-$key.log" 2>&1
  echo "[$(date +%T)] done $key exit $? :: $(tail -1 "$LOG/$CAMPAIGN-$key.log" | cut -c1-300)"
done
echo "[$(date +%T)] campaign $WHICH finished"
