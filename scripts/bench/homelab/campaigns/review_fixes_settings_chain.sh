#!/usr/bin/env bash
# One-setting checks of the inference connection count for the servers that
# multiplex HTTP/2 (Elixir, Go, C++, Java), two fixed points each: the confirmed
# edge and one above the first fail. Runs after the marker line appears in the
# driver log. Budget and reasoning: docs/research/LOG.md, 2026-12-18 00:30.
#
#   scripts/bench/homelab/campaigns/review_fixes_settings_chain.sh <marker> >> results/homelab/review-fixes-driver.log 2>&1
set -u
cd "$(dirname "$0")/../../../.."
MARK="${1:?marker line to wait for}"
DRIVER=results/homelab/review-fixes-driver.log
running() { pgrep -f '^[^ ]*python[^ ]* scripts/bench/homelab/bisect_v2\.py' >/dev/null; }
free_gb() { df -g . | awk 'NR==2 {print $4}'; }

until grep -q "$MARK" "$DRIVER"; do sleep 30; done
while running; do sleep 20; done
for spec in elixirPool16:1700,1850 goClients16:4800,5100 cppClients32:8700,9200 \
            cppClients512:8700,9200 javaClients16:3400,3600; do
  if [ "$(free_gb)" -lt 8 ]; then echo "[$(date +%T)] stop: under 8 GB free"; break; fi
  scripts/bench/homelab/campaigns/review_fixes_followup.sh ab "${spec%%:*}" "${spec##*:}"
done
echo "[$(date +%T)] settings checks finished"
