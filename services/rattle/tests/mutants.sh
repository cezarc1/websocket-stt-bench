#!/usr/bin/env bash
# Breaks the proved core in several ways, and expects the proof to refuse each. It edits the file in place and puts it back.
# mutants.sh BAZEL_COMMAND...: such as `mutants.sh bazel`.
set -uo pipefail
source=core/src/lib.rt
original=$(cat "$source")
restore() { printf '%s\n' "$original" > "$source"; }
trap restore EXIT
status=0

mutant() { # name, old text, new text
  local broken=${original/"$2"/"$3"}
  [ "$broken" != "$original" ] || { echo "STALE    $1"; status=1; return; }
  printf '%s\n' "$broken" > "$source"
  local log
  if log=$("${bazel[@]}" build --curses=no //core:stt_core 2>&1); then
    echo "SURVIVED $1"
    status=1
  elif grep -q '^    goal ' <<<"$log"; then
    echo "refused  $1:$(grep -m1 '^    goal ' <<<"$log" | cut -c9-90)"
  else
    echo "ERROR    $1: not refused by a goal"
    tail -5 <<<"$log"
    status=1
  fi
}

bazel=("$@")
mutant "starts while a request is pending" "self.pending || self.sent" "self.sent"
mutant "forgets that a request is pending" "self.pending = true;" ""
mutant "sends the last frame twice" "oldest: self.sent + 1" "oldest: self.sent"
mutant "forgets what it sent" "self.sent = self.heard;" ""
mutant "loses a frame" "        self.heard += 1;" ""
mutant "refuses every frame" "self.heard - self.sent < MOST_FRAMES && self.heard < u64::MAX" "false"
mutant "ignores the limit" "self.heard - self.sent < MOST_FRAMES && " ""
exit $status
