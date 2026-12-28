#!/usr/bin/env bash
# Breaks the proved code in many ways, and expects the build to refuse each. It edits the files in place and puts them back.
# mutants.sh BAZEL_COMMAND...: such as `mutants.sh bazel`.
set -uo pipefail
bazel=("$@")
status=0
source=
original=
restore() { [ -z "$source" ] || printf '%s\n' "$original" > "$source"; }
trap restore EXIT

# Breaks this file from here on, and builds this target.
breaks() {
  restore
  source=$1 target=$2
  original=$(cat "$source")
}

# Gives the build's log, or nothing if it passed.
build_with() { # name, old text, new text
  local broken=${original/"$2"/"$3"}
  [ "$broken" != "$original" ] || { echo "STALE    $1"; status=1; return 1; }
  printf '%s\n' "$broken" > "$source"
  if log=$("${bazel[@]}" build --curses=no "$target" 2>&1); then
    echo "SURVIVED $1"
    status=1
    return 1
  fi
}

refused() { # name, what the log has to say, pattern of the line to show
  local line
  if line=$(grep -m1 -E "$2" <<<"$log"); then
    echo "refused  $1: $(sed 's/^ *//' <<<"$line" | cut -c1-90)"
  else
    echo "ERROR    $1: refused for another reason"
    grep -E '^error' <<<"$log" | head -5
    status=1
  fi
}

# The proof has to refuse it: a goal that the tactic can't prove, or one of our own proofs.
mutant() { build_with "$@" && refused "$1" '^    goal |^ +--> .*/proofs/'; }

# The compiler has to refuse it, with this error.
misuse() { build_with "$1" "$2" "$3" && refused "$1" "^error.*$4"; }

breaks core/src/lib.rt //core:stt_core
mutant "starts while a request is pending" "self.pending || self.sent" "self.sent"
mutant "forgets that a request is pending" "self.pending = true;" ""
mutant "never ends a request" "self.pending = false;" ""
mutant "sends the last frame twice" "oldest: self.sent + 1" "oldest: self.sent"
mutant "names one frame too few" "newest: self.heard }" "newest: self.heard - 1 }"
mutant "forgets what it sent" "self.sent = self.heard;" ""
mutant "loses a frame's number" "        self.heard += 1;" ""
mutant "loses a frame's audio" "        self.audio.extend_from_slice(frame);" ""
mutant "keeps a frame's audio twice" "        self.audio.extend_from_slice(frame);" "        self.audio.extend_from_slice(frame); self.audio.extend_from_slice(frame);"
mutant "puts a frame before the others" "        self.audio.extend_from_slice(frame);" "        let old = mem::replace(&mut self.audio, Vec::new()); self.audio.extend_from_slice(frame); self.audio.extend_from_slice(&old);"
mutant "sends no audio" "mem::replace(&mut self.audio, Vec::new());" "{ self.audio.clear(); Vec::new() };"
mutant "sends the same audio again" "mem::replace(&mut self.audio, Vec::new());" "self.audio.clone();"
mutant "refuses every frame" "self.heard - self.sent < MOST_FRAMES && self.heard < u64::MAX" "false"
mutant "drops a good frame" "if frame.len() != FRAME_BYTES || !self.has_room()" "if frame.len() != FRAME_BYTES || frame[0] == 7 || !self.has_room()"
mutant "ignores the limit" "self.heard - self.sent < MOST_FRAMES && " ""

breaks protocol/src/session.rt //protocol:stt_protocol
mutant "never flushes" "if !matches!(self.stage, Stage::Streaming) || now < self.flush_due" "if now < u64::MAX"
mutant "never becomes due" "self.flush_due = now + self.settings.flush_interval + self.phase;" "self.flush_due = u64::MAX;"
mutant "puts the flush off with each frame" "        self.newest_at = now;
        Ok(())" "        self.newest_at = now; self.flush_due = now + self.settings.flush_interval;
        Ok(())"
mutant "sends missed flushes in a burst" "(lateness / interval + 1) * interval" "interval"
mutant "flushes too early" "|| now < self.flush_due {
            return None;
        }
        let lateness = now - self.flush_due;" "{
            return None;
        }
        let lateness = now.saturating_sub(self.flush_due);"
mutant "sends while it closes" "!matches!(self.stage, Stage::Streaming) || now" "now"
mutant "drops the request that it began" "        Some(request)
" "        None
"
mutant "keeps the wrong size for its reply" "bytes: request.audio().len()," "bytes: 0,"
mutant "forgets the request while frames come" "        self.newest_at = now;
        Ok(())" "        self.newest_at = now; self.sent = None;
        Ok(())"
mutant "starts over while it reads" "        self.input.extend_from_slice(bytes);" "        self.input.extend_from_slice(bytes); self.flight = Flight::new();"
mutant "refuses a good frame" "if !self.flight.hear(payload)" "if payload[0] == 7 || !self.flight.hear(payload)"
mutant "says that it kept a frame, but drops it" "        if !self.flight.hear(payload) {
            return Err(UNSUPPORTED_DATA);
        }" "        if !self.flight.has_room() { return Ok(()); }
        if !self.flight.hear(payload) { return Err(UNSUPPORTED_DATA); }"
mutant "decodes a frame, but drops it" "Opcode::Text | Opcode::Binary => self.read_message(frame.opcode, frame.payload, now)?," "Opcode::Text => self.read_message(frame.opcode, frame.payload, now)?,
            Opcode::Binary => {}"
mutant "hangs up after a frame" "        self.newest_at = now;
        Ok(())" "        self.newest_at = now; self.stage = Stage::Closing;
        Ok(())"
mutant "hangs up after it wrote" "        self.written += count;" "        self.written += count; self.stage = Stage::Closing;"
mutant "never flushes again after a reply" "        let outcome = self.flight.finish(finished);" "        let outcome = self.flight.finish(finished); self.flush_due = u64::MAX;"
mutant "opens again after a reply" "        let outcome = self.flight.finish(finished);" "        let outcome = self.flight.finish(finished); self.stage = Stage::Streaming;"
mutant "puts the flush off when asked early" "|| now < self.flush_due {
            return None;" "|| now < self.flush_due {
            self.flush_due = u64::MAX;
            return None;"
mutant "loses a split message when asked early" "|| now < self.flush_due {
            return None;" "|| now < self.flush_due {
            self.partial_message = None;
            return None;"
mutant "begins with another interval" "            settings,
            phase,
            stage" "            settings: Settings { flush_interval: 1, ..settings },
            phase,
            stage"
mutant "changes the interval" "        let request = self.flight.tick()?;" "        self.settings.flush_interval = 1; let request = self.flight.tick()?;"
mutant "forgets the time after the start" "            Opcode::Text | Opcode::Binary => self.read_message(frame.opcode, frame.payload, now)?," "            Opcode::Text | Opcode::Binary => { self.read_message(frame.opcode, frame.payload, now)?; self.flush_due = u64::MAX; }"
mutant "makes up a frame at the start" "self.flush_due = now + self.settings.flush_interval + self.phase;" "self.flush_due = now + self.settings.flush_interval + self.phase; self.flight.hear(&[0; 640]);"
mutant "begins closed" "            stage: Stage::Http," "            stage: Stage::Closing,"
mutant "asks for no wake-up" "(Stage::Streaming, None) => Some(self.flush_due)," "(Stage::Streaming, None) => None,"
mutant "stops waiting for its reply" "self.flight.is_pending() && !matches!(self.stage, Stage::Closing)" "false"
mutant "stops reading" "self.output.is_empty() && (self.stage != Stage::Streaming || self.flight.has_room())" "false"

breaks gateway/src/connection.rt //gateway:gateway
misuse "replies twice to one request" "=> session.reply(finished, now())," "=> { session.reply(finished, now()); session.reply(finished, now()); }" "moved"
misuse "makes up the end of a request" "Either::Second(Either::Second(_)) => session.fail(now())," "Either::Second(Either::Second(_)) => session.reply(Finished { outcome: Err(stt_protocol::infer::Failure::timeout()) }, now())," "no visible field"
misuse "ends one request twice" "request.over(outcome)" "{ let first = request.over(outcome); let _ = request.over(1u8); first }" "moved"
exit $status
