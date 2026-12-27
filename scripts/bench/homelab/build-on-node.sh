#!/usr/bin/env bash
# Build linux/amd64 server images natively on the bench node (no emulation) and
# push them to GHCR. A BuildKit pod runs in the bench namespace only while this
# is in use; registry credentials come from this machine's `docker login ghcr.io`
# at push time and are not stored in the cluster.
#   build-on-node.sh up                      start the builder pod
#   build-on-node.sh build <tag> [image ...] build and push (default: all of node-builds.txt)
#   build-on-node.sh down                    remove the builder pod
# Never run `build` while a measurement is running: it shares the node's CPUs.
set -uo pipefail
REPO="$(cd "$(dirname "$0")/../../.." && pwd)"
cd "$REPO"
CTX=${KUBE_CONTEXT:-cezar-4090-cluster}
NS=${BENCH_NAMESPACE:-stt-bench}
NODE=${BUILD_NODE:-cezar-4090}
NAME=stt-node-build
STATE="$REPO/results/homelab/.node-build"
LIST="$REPO/scripts/bench/homelab/node-builds.txt"
export KUBECONFIG="$STATE/kubeconfig"

case "${1:?up|build|down}" in
  up)
    mkdir -p "$STATE"; chmod 700 "$STATE"
    (umask 077; KUBECONFIG= kubectl config view --raw --minify --context "$CTX" > "$STATE/kubeconfig")
    opts="namespace=$NS,nodeselector=kubernetes.io/hostname=$NODE,requests.cpu=8,limits.cpu=${BUILD_CPUS:-24},requests.memory=8Gi,limits.memory=48Gi"
    [ "${ROOTLESS:-1}" = 1 ] && opts="$opts,rootless=true"
    docker buildx create --name "$NAME" --driver kubernetes --driver-opt "$opts" --platform linux/amd64 --bootstrap
    ;;
  build)
    tag=${2:?tag}; shift 2
    mkdir -p "$REPO/results/homelab/node-build-logs"
    one() {
      IFS='|' read -r img df args <<<"$1"
      log="$REPO/results/homelab/node-build-logs/$img.log"
      echo "[$(date +%T)] build $img"
      # shellcheck disable=SC2086
      if docker buildx build --builder "$NAME" --platform linux/amd64 -f "$df" $args \
           -t "ghcr.io/cezarc1/websocket-stt-bench/$img:$TAG" --push . > "$log" 2>&1; then
        echo "[$(date +%T)] OK $img"
      else
        echo "[$(date +%T)] FAIL $img: $(grep -m1 -E 'ERROR' "$log" | cut -c1-200)"; return 1
      fi
    }
    export -f one; export NAME REPO TAG="$tag"
    if [ "$#" -gt 0 ]; then sel=$(printf '%s\n' "$@"); else sel=$(cut -d'|' -f1 "$LIST"); fi
    grep -E "^($(echo "$sel" | paste -sd'|' -))\|" "$LIST" | tr '\n' '\0' \
      | xargs -0 -n1 -P "${BUILD_PARALLEL:-3}" bash -c 'one "$0"'
    ;;
  down)
    docker buildx rm "$NAME"; rm -rf "$STATE"
    ;;
esac
