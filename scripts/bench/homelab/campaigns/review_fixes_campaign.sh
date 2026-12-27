#!/usr/bin/env bash
# Re-measure every server after the 2026-12-17 review fixes (docs/research/LOG.md).
# Each search starts at the edge its fixer predicted. Sequential, resumable (a shape
# with a result file is skipped). Results in results/homelab/v2/<campaign>/.
#
#   scripts/bench/homelab/campaigns/review_fixes_campaign.sh one|two|conformance|restore [tag] [campaign]
#   ONLY="rust rustSync" limits a stage to those keys.
#
# one          1 vCPU, standard layout, fastest servers first
# two          2 vCPU, standard layout (run after reading the 1-vCPU results)
# conformance  in-cluster protocol conformance for the new images
# restore      put the release back on the standard layout with the run10 images
set -u
cd "$(dirname "$0")/../../../.."

WHICH="${1:?usage: $0 one|two|conformance|restore [tag] [campaign]}"
TAG="${2:-review-fixes}"
CAMPAIGN="${3:-$TAG}"
REG=ghcr.io/cezarc1/websocket-stt-bench
LOG="results/homelab/$CAMPAIGN-logs"
mkdir -p "$LOG"

# Stage one ran with the loadgen connecting by the Service's DNS name; a per-session
# lookup that hits the resolver's 5 s retry is a connect timeout (LOG, 2026-12-17), so
# everything since connects by IP. CONNECT_BY_IP=0 restores the name.
BY_IP=(--connect-by-ip)
[ "${CONNECT_BY_IP:-1}" = 1 ] || BY_IP=()

# key:prior, in run order.
ONE="rustSync:9000 cpp23UWebsockets:8400 rust:6500 ocamlOxcamlEpoll:6000 ocamlEpoll:5500
typescriptBun:4000 ocamlOxcaml:4200 javaHelidonNima:3500 ocamlWebsocketAsync:3500
scalaPekko:2000 pythonFt315:1550 pythonGil315:1500 elixir:1450"
# Priors: run10's 2-vCPU edge scaled by the 1-vCPU change measured in stage one. Slow
# servers first: the top two are expected above the harness's clean range (12,000).
TWO="elixir-2vcpu:3100 pythonFt315-2vcpu:2900 pythonGil315-2vcpu:2800 scalaPekko-2vcpu:3100
javaHelidonNima-2vcpu:5800 rust-2vcpu:8500 rustSync-2vcpu:12000 cpp23UWebsockets-2vcpu:12000"

# The pod's cpu-pin sidecar is the loadgen image at the chart-wide tag, so that tag
# stays colocated-rerun and only the server's own image moves to the new tag.
run() { # key prior
  local key=$1 prior=$2
  if [ -n "${ONLY:-}" ] && ! printf ' %s ' $ONLY | grep -q " $key "; then return; fi
  if [ -e "results/homelab/v2/$CAMPAIGN/$key.result.json" ]; then
    echo "[$(date +%T)] skip $key (result exists)"; return
  fi
  echo "[$(date +%T)] start $key prior $prior"
  python3 scripts/bench/homelab/bisect_v2.py "$key" --prior "$prior" --no-baseline \
    --max-points "${MAX_POINTS:-8}" --campaign "$CAMPAIGN" \
    --image-tag colocated-rerun --gateway-image-tag "$TAG" --inference-tag harness-v2 \
    --loadgen-image "$REG/loadgen:harness-v2" --pack all "${BY_IP[@]}" > "$LOG/$key.log" 2>&1
  echo "[$(date +%T)] done $key exit $? :: $(tail -1 "$LOG/$key.log" | cut -c1-300)"
}

case "$WHICH" in
  one) for kp in $ONE; do run "${kp%%:*}" "${kp##*:}"; done ;;
  two) for kp in $TWO; do run "${kp%%:*}" "${kp##*:}"; done ;;
  conformance)
    GATEWAY_TAG="$TAG" ONLY="${ONLY:-}" scripts/bench/homelab/conformance.sh colocated-rerun ;;
  restore) exec scripts/bench/homelab/campaigns/amdahl4_campaign.sh restore ;;
  *) echo "unknown stage $WHICH" >&2; exit 2 ;;
esac
echo "[$(date +%T)] stage $WHICH finished"
