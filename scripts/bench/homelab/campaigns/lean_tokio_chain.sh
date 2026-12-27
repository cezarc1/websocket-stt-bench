#!/usr/bin/env bash
# Rust/Tokio with one task per session (SESSION_LOOP=lean, image tag lean-tokio)
# against the default loop in the same image. Budget and prediction:
# docs/research/LOG.md 2026-12-18 17:53. One step at a time; each is resumable.
#   lean_tokio_chain.sh conformance | control | search | all | row
set -u
cd "$(dirname "$0")/../../../.."
export TAG=lean-tokio
free_gb() { df -g results | awk 'NR==2{print $4}'; }
guard() { [ "$(free_gb)" -ge 8 ] || { echo "[$(date +%T)] under 8 GB free, stopping"; exit 1; }; }
conformance() {
  echo "[$(date +%T)] conformance: default loop"
  GATEWAY_TAG=$TAG ONLY=rust scripts/bench/homelab/conformance.sh colocated-rerun
  echo "[$(date +%T)] conformance: lean loop"
  GATEWAY_TAG=$TAG ONLY=rust EXTRA_SETS="gateways.rust.env.SESSION_LOOP=lean" \
    scripts/bench/homelab/conformance.sh colocated-rerun
}
control() { guard; scripts/bench/homelab/campaigns/review_fixes_followup.sh ctl rustClients16 6100,6200; }
search() { guard; scripts/bench/homelab/campaigns/review_fixes_search.sh edge rustLean16 7000 8; }
# After the old loop was deleted (image tag lean-only): the row's three numbers.
row() {
  export TAG=lean-only
  GATEWAY_TAG=$TAG ONLY=rust scripts/bench/homelab/conformance.sh colocated-rerun
  guard; scripts/bench/homelab/campaigns/review_fixes_followup.sh confirm rustClients16 7400,7400,7600
  guard; scripts/bench/homelab/campaigns/review_fixes_search.sh default rust 6500 6
  guard; scripts/bench/homelab/campaigns/review_fixes_search.sh two rustClients16-2vcpu 12000 6
}
case "${1:?conformance|control|search|all|row}" in
  row) row ;;
  conformance) conformance ;;
  control) control ;;
  search) search ;;
  all) conformance && control && search ;;
esac
echo "[$(date +%T)] lean-tokio chain: $1 finished"
