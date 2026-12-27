#!/usr/bin/env bash
# Waits for the stock-OCaml session's edge search to finish, then runs the
# Rust/Tokio connection follow-ups and the 2-vCPU stage. Kept in a file so that
# no waiting shell carries the runner's name in its command line.
#
#   scripts/bench/homelab/campaigns/review_fixes_stage2_chain.sh >> results/homelab/review-fixes-driver.log 2>&1
set -u
cd "$(dirname "$0")/../../../.."
DRIVER=results/homelab/review-fixes-driver.log
MARK=results/homelab/v2/review-fixes-edge/ocamlEpoll.result.json
running() { pgrep -f '^[^ ]*python[^ ]* scripts/bench/homelab/bisect_v2\.py' >/dev/null; }

until grep -q "followups-6 finished" "$DRIVER"; do sleep 20; done
echo "[$(date +%T)] waiting for the stock-OCaml session's search"
n=0
until [ -e "$MARK" ] || [ "$n" -ge 225 ]; do sleep 20; n=$((n + 1)); done
[ -e "$MARK" ] || echo "[$(date +%T)] gave up waiting after 75 min"
while running; do sleep 20; done
scripts/bench/homelab/campaigns/review_fixes_search.sh edge3 rustClients16 6100 6
scripts/bench/homelab/campaigns/review_fixes_followup.sh ab rustClients4 6000,6400
echo "[$(date +%T)] stage two start"
scripts/bench/homelab/campaigns/review_fixes_campaign.sh two
echo "[$(date +%T)] followups-7 finished"
