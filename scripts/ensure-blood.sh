#!/usr/bin/env bash
set -euo pipefail
source "$(dirname "$0")/common.sh"

tools="$(repo_root)/.tools"
version="$(version_value blood version)"
dest="$tools/blood-$version"

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) platform=macos-arm64 ;;
  Linux-aarch64|Linux-arm64) platform=linux-arm64 ;;
  Linux-x86_64) platform=linux-x86_64 ;;
  *) echo "No Blood $version release for this platform" >&2; exit 1 ;;
esac

if [[ ! -x "$dest/blood" ]]; then
  mkdir -p "$tools"
  tmp="$(mktemp -d "$tools/blood.XXXXXX")"
  trap 'rm -rf "$tmp"' EXIT
  asset="blood-$version-$platform.tar.gz"
  curl -fsSL --retry 3 "https://github.com/anomalyco/blood/releases/download/v$version/$asset" -o "$tmp/$asset"
  digest="$(version_value blood "${platform//-/_}")"
  if command -v sha256sum >/dev/null; then
    hash=(sha256sum)
  else
    hash=(shasum -a 256)
  fi
  echo "$digest  $tmp/$asset" | "${hash[@]}" -c -
  mkdir "$tmp/release"
  tar -xzf "$tmp/$asset" -C "$tmp/release"
  mv "$tmp/release" "$dest"
fi

mkdir -p "$tools/bin"
ln -sfn "../blood-$version/blood" "$tools/bin/blood"
"$tools/bin/blood" --version
