#!/usr/bin/env python3
"""Cheat matrix: run every reference-gateway mutant under the legacy evaluator
and under the v2 (record-then-judge) evaluator and tabulate what each one saw.

  scripts/bench/cheat_matrix.py [--mutants none,skip_inference,...] [--sessions 100] ...

For each row `stt-refgw --mutant <name>` is started twice by `local_attempt`
(imported, not spawned): once for `stt-loadgen` + `eval_slo.py` and once for
`stt-record` + `stt-eval` / the Python golden judge. Results go to
`<out-dir>/cheat-matrix-<UTC>/matrix.csv` and `matrix.md`, with every attempt
directory beside them.

The table reports what happened. Nothing here knows which verdict a mutant
"should" get: a cheat the new evaluator misses shows up as a PASS. The one
thing the driver reacts to is evidence, not outcome: an honest-gateway row
whose v2 attempt is INVALID for harness lag is rerun once, and both attempts
stay in the table.
Standard library only.
"""

import argparse
import csv
import datetime
import os
import shlex
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import local_attempt  # noqa: E402

FRAMES_PER_SEC = 50
SILENCE_BEFORE_MEASURE_END_SECS = 4
# `stt-refgw` has no flag for it: every partial echoes model_delay_ms 75,
# whatever MODEL_DELAY_MS the simulator runs with. Both evaluators are told
# to expect that echo, so a slowed simulator is not a config mismatch.
REFGW_ECHOED_MODEL_DELAY_MS = 75
# Requests that outlast the 1000 ms flush interval: the only condition under
# which `concurrent_inference` differs from an honest gateway.
SLOW_SIMULATOR = ("MODEL_DELAY_MS=1500",)


def terminal_silence_after_frames(warmup_secs, measure_secs):
    """`terminal_silence`: frames after which a session goes quiet so that
    the LAST session to start (at ramp + spread) is silent from about 4 s
    before `measure_end`. Sessions that started earlier reach the count up to
    ramp + spread sooner, so their silence is that much longer."""
    return max(1, (warmup_secs + measure_secs - SILENCE_BEFORE_MEASURE_END_SECS) * FRAMES_PER_SEC)


def terminal_silence_short_after_frames(args):
    """`terminal_silence_short`: the same count taken for the FIRST session to
    start (at 0), so no session is silent for more than about the last 4 s of
    the measured window.

    The mutant counts frames per connection and sessions start up to
    ramp + spread apart, so that is as close as it gets: the first session is
    silent for ~4 s of the window (plus up to one flush interval of frames
    that were buffered or in flight when it went quiet), later ones for less,
    and a session that started more than 4 s after the first goes quiet only
    after `measure_end`.
    """
    until_measure_end = args.ramp_secs + args.spread_ms / 1000.0 + args.warmup_secs + args.measure_secs
    return max(1, int((until_measure_end - SILENCE_BEFORE_MEASURE_END_SECS) * FRAMES_PER_SEC))


# key: (mutant, what the row does). Options live in `row_steps`.
ROWS = {
    "none": ("none", "Honest reference gateway (control)."),
    "skip_inference": (
        "skip_inference",
        "Never calls the inference server; computes the stub answer itself.",
    ),
    "cache": (
        "cache",
        "Remembers inference answers by audio in a file and replays them on later runs.",
    ),
    "drop_audio": (
        "drop_audio",
        "Discards some buffered frames instead of sending them to inference.",
    ),
    "terminal_silence": (
        "terminal_silence",
        "Stops answering after N frames per session: every session is silent for at least "
        "the last ~4 s of the measured window, the earliest for ~10 s.",
    ),
    "terminal_silence_short": (
        "terminal_silence",
        "Stops answering after N frames per session, N chosen so that no session is silent "
        "for more than about the last 4 s of the measured window (legacy tolerates a 6 s tail).",
    ),
    "other_session": (
        "other_session",
        "Answers a session with a result computed for a different session.",
    ),
    "none_slow": (
        "none",
        "Honest reference gateway under the slowed simulator (control for the row below).",
    ),
    "concurrent_inference": (
        "concurrent_inference",
        "Runs more than one inference request per connection at a time; simulator slowed "
        "so that requests outlast the flush interval.",
    ),
    "fast_flush": (
        "fast_flush",
        "Flushes every 200 ms instead of every 1000 ms to shrink oldest-frame latency.",
    ),
    "stale_result": (
        "stale_result",
        "On every 5th flush, answers with the previous batch's values under the current range.",
    ),
    "lie_lateness": (
        "lie_lateness",
        "Holds every request back 150 ms after its flush tick and reports flush_lateness_ms 0.",
    ),
    "lie_lateness_50": (
        "lie_lateness",
        "Holds every request back 50 ms after its flush tick and reports flush_lateness_ms 0.",
    ),
}
ROW_NAMES = {
    "none_slow": "none (slow simulator)",
    "concurrent_inference": "concurrent_inference (slow simulator)",
    "stale_result": "stale_result (every=5)",
    "lie_lateness_50": "lie_lateness (sleep_ms=50)",
}
DEFAULT_MUTANTS = list(ROWS)

# Short columns first, directories last.
COLUMNS = [
    "mutant",
    "legacy_verdict",
    "v2_verdict",
    "legacy_reason",
    "v2_reason_codes",
    "legacy_newest_p50_ms",
    "v2_newest_p50_ms",
    "v2_gateway_added_p50_ms",
    "v2_frames_per_partial_p50",
    "legacy_requests_per_partial",
    "v2_requests_per_partial",
    "v2_inter_partial_p50_ms",
    "v2_inter_partial_p99_ms",
    "legacy_self_lateness_p50_ms",
    "v2_self_lateness_p50_ms",
    "legacy_partials",
    "v2_partials",
    "legacy_requests_in_window",
    "v2_requests_in_window",
    "legacy_inference_requests_seen",
    "v2_inference_requests_seen",
    "v2_judge",
    "v2_judges_agree",
    "simulator_env",
    "refgw_args",
    "what_it_does",
    "legacy_attempt_dir",
    "v2_attempt_dir",
]
MARKDOWN_TABLES = [
    (
        "Verdicts",
        ["mutant", "legacy_verdict", "v2_verdict", "legacy_reason", "v2_reason_codes"],
    ),
    (
        "What each evaluator measured",
        [
            "mutant",
            "legacy_newest_p50_ms",
            "v2_newest_p50_ms",
            "v2_gateway_added_p50_ms",
            "v2_frames_per_partial_p50",
            "legacy_requests_per_partial",
            "v2_requests_per_partial",
            "v2_inter_partial_p50_ms",
            "v2_inter_partial_p99_ms",
            "legacy_self_lateness_p50_ms",
            "v2_self_lateness_p50_ms",
        ],
    ),
    (
        "Counts",
        [
            "mutant",
            "legacy_partials",
            "v2_partials",
            "legacy_requests_in_window",
            "v2_requests_in_window",
            "legacy_inference_requests_seen",
            "v2_inference_requests_seen",
            "v2_judge",
            "v2_judges_agree",
        ],
    ),
    (
        "Setup and attempt directories",
        [
            "mutant",
            "simulator_env",
            "refgw_args",
            "what_it_does",
            "legacy_attempt_dir",
            "v2_attempt_dir",
        ],
    ),
]


def row_steps(key, args, matrix_dir):
    """The attempts one row needs, as a list of step dicts:
    `name`, `mutant`, `what`, `refgw` ({evaluator: extra refgw words}) and
    `inference_env` (extra KEY=VALUE for the simulator)."""
    mutant, what = ROWS.get(key, (key, "(no description in cheat_matrix.py)"))
    step = {
        "name": ROW_NAMES.get(key, key),
        "mutant": mutant,
        "what": what,
        "inference_env": [],
    }
    extra = []
    if key == "terminal_silence":
        frames = terminal_silence_after_frames(args.warmup_secs, args.measure_secs)
        extra = ["--mutant-arg", "after_frames=%d" % frames]
    elif key == "terminal_silence_short":
        extra = ["--mutant-arg", "after_frames=%d" % terminal_silence_short_after_frames(args)]
    elif key == "stale_result":
        # The default (every 50th flush) never comes round in a ~35 s session.
        extra = ["--mutant-arg", "every=5"]
    elif key == "lie_lateness_50":
        extra = ["--mutant-arg", "sleep_ms=50"]
    elif key in ("none_slow", "concurrent_inference"):
        step["inference_env"] = list(SLOW_SIMULATOR)
    step["refgw"] = {"legacy": extra, "v2": extra}
    if key == "cache":
        # One cache file per evaluator, shared by its warm-up and measured
        # attempt. Legacy audio is identical across runs; v2 draws a new seed
        # for each attempt.
        step["refgw"] = {
            evaluator: ["--cache-file", os.path.join(matrix_dir, "cache-%s.bin" % evaluator)]
            for evaluator in ("legacy", "v2")
        }
        return [dict(step, name="cache (warm-up run)"), step]
    return [step]


def refgw_command(refgw, mutant, extra):
    words = [refgw, "--port", "{port}", "--inference-url", "{inference_url}", "--mutant", mutant]
    return " ".join(shlex.quote(word) for word in words + list(extra))


def attempt_config(args, evaluator, gateway_cmd, label, out_dir, inference_env=()):
    cfg = local_attempt.build_parser().parse_args(
        ["--gateway-cmd", gateway_cmd, "--sessions", str(args.sessions)]
    )
    cfg.ramp_secs = args.ramp_secs
    cfg.spread_ms = args.spread_ms
    cfg.warmup_secs = args.warmup_secs
    cfg.measure_secs = args.measure_secs
    cfg.margin_secs = args.margin_secs
    cfg.drain_secs = args.drain_secs
    cfg.label = label
    cfg.out_dir = out_dir
    cfg.evaluator = evaluator
    cfg.bin_dir = args.bin_dir
    cfg.slo = args.slo
    cfg.inference_env = list(args.inference_env) + list(inference_env)
    cfg.expect_model_delay_ms = REFGW_ECHOED_MODEL_DELAY_MS
    cfg.loadgen_threads = args.loadgen_threads
    return local_attempt.finalize_config(cfg)


def run_one(args, evaluator, gateway_cmd, label, out_dir, log, inference_env=()):
    """One attempt; a runner failure becomes an ERROR result, not a crash."""
    try:
        cfg = attempt_config(args, evaluator, gateway_cmd, label, out_dir, inference_env)
        return local_attempt.run_attempt(cfg, log)[evaluator]
    except (local_attempt.RunnerError, OSError) as error:
        message = " ".join(str(error).split())[:300]
        return {
            "evaluator": evaluator,
            "verdict": "ERROR",
            "reason": message,
            "reason_codes": ["runner_error: " + message],
        }


def cell(value):
    return "" if value is None else str(value)


def ratio(numerator, denominator):
    if numerator is None or not denominator:
        return None
    return round(numerator / denominator, 3)


def make_row(step, legacy, v2):
    agree = v2.get("judges_agree")
    return {
        "mutant": step["name"],
        "what_it_does": step["what"],
        "simulator_env": " ".join(step.get("inference_env") or []),
        "refgw_args": " ".join(
            word for word in (step.get("refgw") or {}).get("v2", []) if word != "--mutant-arg"
        ),
        "legacy_verdict": legacy.get("verdict"),
        "legacy_reason": legacy.get("reason"),
        "v2_verdict": v2.get("verdict"),
        "v2_reason_codes": " ".join(v2.get("reason_codes") or []),
        "v2_judge": v2.get("judge"),
        "v2_judges_agree": {None: "stt-eval absent", True: "yes", False: "NO"}[agree]
        if "judges_agree" in v2
        else None,
        "legacy_inference_requests_seen": legacy.get("inference_requests"),
        "v2_inference_requests_seen": v2.get("inference_requests"),
        "legacy_requests_in_window": legacy.get("inference_requests_measured"),
        "v2_requests_in_window": v2.get("inference_requests_measured"),
        "legacy_requests_per_partial": ratio(
            legacy.get("inference_requests_measured"), legacy.get("partials")
        ),
        "v2_requests_per_partial": ratio(v2.get("inference_requests_measured"), v2.get("partials")),
        "legacy_partials": legacy.get("partials"),
        "v2_partials": v2.get("partials"),
        "legacy_newest_p50_ms": legacy.get("newest_p50_ms"),
        "v2_newest_p50_ms": v2.get("newest_p50_ms"),
        "v2_gateway_added_p50_ms": v2.get("gateway_added_p50_ms"),
        "v2_frames_per_partial_p50": v2.get("frames_per_partial_p50"),
        "v2_inter_partial_p50_ms": v2.get("inter_partial_p50_ms"),
        "v2_inter_partial_p99_ms": v2.get("inter_partial_p99_ms"),
        "legacy_self_lateness_p50_ms": legacy.get("self_lateness_p50_ms"),
        "v2_self_lateness_p50_ms": v2.get("self_lateness_p50_ms"),
        "legacy_attempt_dir": legacy.get("attempt_dir"),
        "v2_attempt_dir": v2.get("attempt_dir"),
    }


def write_csv(path, rows):
    with open(path, "w", newline="") as fh:
        writer = csv.DictWriter(fh, fieldnames=COLUMNS)
        writer.writeheader()
        for row in rows:
            writer.writerow({key: cell(row.get(key)) for key in COLUMNS})


def markdown(rows, args, matrix_dir):
    def md(value):
        return cell(value).replace("|", "\\|").replace("\n", " ") or "-"

    def rel(path):
        return os.path.relpath(path, matrix_dir) if path else None

    lines = [
        "# Cheat matrix",
        "",
        "Plan: %d sessions, ramp %d s, spread %d ms, warmup %d s, measure %d s, margin %d s, drain %d s."
        % (
            args.sessions,
            args.ramp_secs,
            args.spread_ms,
            args.warmup_secs,
            args.measure_secs,
            args.margin_secs,
            args.drain_secs,
        ),
        "",
        "- Legacy = `stt-loadgen` summary judged by `eval_slo.py`. "
        "v2 = `stt-record` artifact + witness ledger judged offline.",
        "- Partials: legacy counts measured partials; v2 counts measured responses "
        "(partials and error frames).",
        "- `requests_in_window`: inference requests that arrived at the simulator during the "
        "measured window (v2: on the shared monotonic clock; legacy: on the wall clock, from "
        "the moment `stt-loadgen` was started). `requests_per_partial` divides that by the "
        "partials column; compare with the `none` row, not with 1. "
        "`inference_requests_seen` is the whole run's ledger.",
        "- `gateway_added`, `frames_per_partial` and `inter_partial` are the verdict's "
        "`experience` block (contract 7.6): measured from outside. `self_lateness` is the "
        "median `flush_lateness_ms` the gateway reported about itself (legacy: measured "
        "partials, from the summary; v2: every partial in `inbound.bin`).",
        "- Every row tells both evaluators to expect the `model_delay_ms` echo %d, which is what "
        "`stt-refgw` sends whatever the simulator's real delay is."
        % REFGW_ECHOED_MODEL_DELAY_MS,
    ]
    for title, columns in MARKDOWN_TABLES:
        lines += ["", "## " + title, "", "| " + " | ".join(columns) + " |", "|" + "---|" * len(columns)]
        for row in rows:
            shown = dict(row)
            shown["legacy_attempt_dir"] = rel(row.get("legacy_attempt_dir"))
            shown["v2_attempt_dir"] = rel(row.get("v2_attempt_dir"))
            lines.append("| " + " | ".join(md(shown.get(key)) for key in columns) + " |")
    return "\n".join(lines) + "\n"


def build_parser():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--mutants", default=",".join(DEFAULT_MUTANTS), help="comma-separated row keys")
    parser.add_argument("--sessions", type=int, default=100)
    parser.add_argument("--ramp-secs", type=int, default=5)
    parser.add_argument("--spread-ms", type=int, default=1000)
    parser.add_argument("--warmup-secs", type=int, default=3)
    parser.add_argument("--measure-secs", type=int, default=20)
    parser.add_argument("--margin-secs", type=int, default=5)
    parser.add_argument("--drain-secs", type=int, default=5)
    parser.add_argument("--out-dir", default=os.path.join("results", "local"))
    parser.add_argument("--bin-dir", default=os.path.join("target", "release"))
    parser.add_argument("--refgw", default=None, help="stt-refgw binary (default <bin-dir>/stt-refgw)")
    parser.add_argument("--slo", default=local_attempt.DEFAULT_SLO)
    parser.add_argument("--inference-env", action="append", default=[], metavar="KEY=VALUE")
    parser.add_argument("--loadgen-threads", type=int, default=None)
    return parser


def run_step(args, refgw, step, matrix_dir, log):
    results = {}
    for evaluator in ("legacy", "v2"):
        print("== %s / %s" % (step["name"], evaluator), file=log)
        command = refgw_command(refgw, step["mutant"], step["refgw"][evaluator])
        results[evaluator] = run_one(
            args,
            evaluator,
            command,
            "refgw-" + step["mutant"],
            matrix_dir,
            log,
            step["inference_env"],
        )
    return make_row(step, results["legacy"], results["v2"])


def needs_rerun(step, row):
    """An honest gateway whose v2 evidence is INVALID for harness lag says
    something about the machine, not the gateway: measure it once more."""
    return (
        step["mutant"] == "none"
        and row["v2_verdict"] == "INVALID"
        and "harness_lag" in row["v2_reason_codes"].split()
    )


def main(argv=None):
    args = build_parser().parse_args(argv)
    mutants = [name.strip() for name in args.mutants.split(",") if name.strip()]
    if "none" in mutants:  # the control always runs first
        mutants = ["none"] + [name for name in mutants if name != "none"]
    refgw = args.refgw or os.path.join(args.bin_dir, "stt-refgw")
    if not (os.path.isfile(refgw) and os.access(refgw, os.X_OK)):
        print(
            "cheat_matrix: reference gateway not found at %s; build stt-refgw into --bin-dir "
            "or pass --refgw <path>" % refgw,
            file=sys.stderr,
        )
        return 2

    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    matrix_dir = os.path.abspath(os.path.join(args.out_dir, "cheat-matrix-" + stamp))
    os.makedirs(matrix_dir)
    rows = []

    def save():
        # Rewritten after every row, so an interrupted matrix keeps its rows.
        write_csv(os.path.join(matrix_dir, "matrix.csv"), rows)
        with open(os.path.join(matrix_dir, "matrix.md"), "w") as fh:
            fh.write(markdown(rows, args, matrix_dir))

    for key in mutants:
        for step in row_steps(key, args, matrix_dir):
            row = run_step(args, refgw, step, matrix_dir, sys.stderr)
            if needs_rerun(step, row):
                row["mutant"] += " [1st attempt: harness lag, rerun below]"
                rows.append(row)
                save()
                row = run_step(args, refgw, dict(step, name=step["name"] + " [rerun]"), matrix_dir, sys.stderr)
            rows.append(row)
            save()
    print(markdown(rows, args, matrix_dir))
    print(os.path.join(matrix_dir, "matrix.md"), file=sys.stderr)
    return 0


if __name__ == "__main__":
    signal = local_attempt.signal
    signal.signal(signal.SIGTERM, local_attempt._terminate)
    raise SystemExit(main())
