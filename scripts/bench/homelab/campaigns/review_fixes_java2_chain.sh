#!/usr/bin/env bash
# Java after the overlap fixes (no re-send; one flush interval of quiet after a
# failed call; HTTP/1.1 said plainly): build the image on the node, run cluster
# conformance for it, then three fixed points. 3,400 and 3,600 repeat the
# confirmed edge and first fail of the previous image; 3,800 is where the witness
# counted 282 overlapping pairs. Waits for the marker line and for the cluster to
# be idle, because a build shares the node's CPUs with any measurement.
#
#   scripts/bench/homelab/campaigns/review_fixes_java2_chain.sh <marker> >> results/homelab/review-fixes-driver.log 2>&1
set -u
cd "$(dirname "$0")/../../../.."
MARK="${1:?marker line to wait for}"
DRIVER=results/homelab/review-fixes-driver.log
TAG=review-fixes2
running() { pgrep -f '^[^ ]*python[^ ]* scripts/bench/homelab/bisect_v2\.py' >/dev/null; }

until grep -q "$MARK" "$DRIVER"; do sleep 30; done
while running; do sleep 20; done
echo "[$(date +%T)] java2: build $TAG on the node"
scripts/bench/homelab/build-on-node.sh up
scripts/bench/homelab/build-on-node.sh build "$TAG" java-helidon-nima
built=$?
scripts/bench/homelab/build-on-node.sh down
if [ "$built" -ne 0 ]; then echo "[$(date +%T)] java2: build failed, stopping"; exit 1; fi
echo "[$(date +%T)] java2: conformance"
out=$(ONLY=javaHelidonNima scripts/bench/homelab/campaigns/review_fixes_campaign.sh conformance "$TAG" 2>&1)
printf '%s\n' "$out" | tail -6
if ! printf '%s\n' "$out" | grep -q "conformance: 0 failure(s)"; then
  echo "[$(date +%T)] java2: conformance failed, stopping"; exit 1
fi
TAG="$TAG" scripts/bench/homelab/campaigns/review_fixes_followup.sh check javaHelidonNima 3400,3600,3800
echo "[$(date +%T)] java2 finished"
