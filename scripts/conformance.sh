#!/usr/bin/env bash
# Black-box protocol conformance for the servers you name, and only those.
#
#   scripts/conformance.sh rust-axum [go-nethttp ...]   build and test these
#   scripts/conformance.sh --all                        build and test every server
#   scripts/conformance.sh --list                       names it accepts
#
# Servers and ports come from the `single` profile in docker-compose.yml, so a
# new gateway needs no edit here: a service named <gateway>-single that
# publishes its container port is enough.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

# "<gateway> <container port>" per line.
servers="$(docker compose --profile single config --format json | python3 -c '
import json, sys
for name, service in sorted(json.load(sys.stdin)["services"].items()):
    if name.endswith("-single") and service.get("ports"):
        print(name[: -len("-single")], service["ports"][0]["target"])
')"

usage() {
  echo "usage: just conformance <server> [<server> ...]   (every server: just conformance-all)"
  echo "servers:"
  printf '%s\n' "$servers" | awk '{print "  " $1}'
}

case "${1:-}" in
  "") usage >&2; exit 2 ;;
  --list) printf '%s\n' "$servers" | awk '{print $1}'; exit 0 ;;
  --all)
    [ "$#" -eq 1 ] || { echo "--all takes no server names" >&2; exit 2; }
    # shellcheck disable=SC2046 # one word per server
    set -- $(printf '%s\n' "$servers" | awk '{print $1}')
    ;;
esac

services=()
targets=()
for name in "$@"; do
  name="${name%-single}"
  port="$(printf '%s\n' "$servers" | awk -v n="$name" '$1 == n {print $2}')"
  if [ -z "$port" ]; then
    echo "unknown server: $name" >&2
    usage >&2
    exit 2
  fi
  services+=("$name-single")
  targets+=(--service "$name-single=ws://$name-single:$port/ws/stt")
done

cleanup() { docker compose --profile single --profile loadgen down; }
trap cleanup EXIT

docker compose --profile single --profile loadgen build inference-server loadgen "${services[@]}"
docker compose --profile single up -d --no-build "${services[@]}"
docker compose --profile loadgen run --rm --no-deps \
  --entrypoint /usr/local/bin/stt-conformance loadgen "${targets[@]}"
