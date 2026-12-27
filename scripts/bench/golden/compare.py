#!/usr/bin/env python3
"""Run the Rust judge on every golden fixture and diff it against expected.json.

    python3 -B scripts/bench/golden/compare.py <fixtures-dir> <path-to-stt-eval> [--slo FILE] [-v]

For each <fixtures-dir>/<case>/expected.json it runs

    stt-eval <fixtures-dir>/<case>/<attempt_dir> --slo scripts/bench/slo.json --out <tmp>

and compares verdict, publication_eligible, the sorted reason codes, every
count (`counts.unserved_opportunities` of contract 7.3 included: it must be
in expected.json and in the verdict), `per_second[k].errors` for every row,
every gate's value and pass flag, the `latency_ms.per_frame`
quantiles, `harness.send_lag_harness_ms.p99`, the witness counters
`unmatched_requests`, `matched_partials` and `overlapping_pairs`, and every
field of `experience` (contract 7.6). A block the contract makes null for
damaged evidence (`counts`, `latency_ms`, `harness`, `per_second`,
`experience`) must be null on both sides. The last line printed is always
"N of M fixtures match". Exit status 1 on any mismatch (or when the judge
wrote no parseable verdict), 2 on usage errors.

The judge's own exit status is not interpreted: it may legitimately be
non-zero for FAIL / INVALID. A fixture that produces no verdict file falls
back to parsing stdout; if that also fails, it is a mismatch.
"""
import argparse
import json
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
MS_TOLERANCE = 0.0005  # the verdict file prints ms with 3 decimals
RATE_TOLERANCE = 5e-10  # and rates with 9


def run_judge(binary, attempt_dir, slo, timeout):
    with tempfile.TemporaryDirectory(prefix="stt-eval-out-") as tmp:
        out_path = os.path.join(tmp, "verdict.json")
        try:
            proc = subprocess.run(
                [binary, attempt_dir, "--slo", slo, "--out", out_path],
                capture_output=True,
                text=True,
                timeout=timeout,
            )
        except subprocess.TimeoutExpired:
            return None, "timed out after %ds" % timeout
        except OSError as exc:
            return None, "cannot run %s: %s" % (binary, exc)
        text = None
        if os.path.isfile(out_path):
            with open(out_path) as fh:
                text = fh.read()
        elif proc.stdout.strip():
            text = proc.stdout
        tail = " | ".join((proc.stderr or "").strip().splitlines()[-3:])
        if text is None:
            return None, "exit %d, no verdict written; stderr: %s" % (proc.returncode, tail)
        try:
            return json.loads(text), None
        except ValueError as exc:
            return None, "exit %d, verdict is not JSON (%s); stderr: %s" % (proc.returncode, exc, tail)


def gates_by_name(gates):
    if isinstance(gates, dict):
        return gates
    return {g.get("name"): g for g in gates or [] if isinstance(g, dict)}


def same_number(name, want, got):
    if want is None or got is None:
        return want is None and got is None
    if isinstance(got, bool) or not isinstance(got, (int, float)):
        return False
    tolerance = RATE_TOLERANCE if "rate" in name else MS_TOLERANCE
    return abs(float(want) - float(got)) <= tolerance


def dig(value, *path):
    for key in path:
        value = value.get(key) if isinstance(value, dict) else None
    return value


def diff_quantiles(expected, actual):
    out = []
    for key in sorted(expected["per_frame_ms"]):
        want, got = expected["per_frame_ms"][key], dig(actual, "latency_ms", "per_frame", key)
        if not same_number(key, want, got):
            out.append("latency_ms.per_frame.%s: expected %s, got %s" % (key, want, got))
    want = expected["send_lag_harness_p99_ms"]
    got = dig(actual, "harness", "send_lag_harness_ms", "p99")
    if not same_number("p99", want, got):
        out.append("harness.send_lag_harness_ms.p99: expected %s, got %s" % (want, got))
    return out


def diff_experience(want, got, path="experience"):
    """Every leaf of the expected `experience` block, nulls included; no extra keys."""
    if isinstance(want, dict):
        if not isinstance(got, dict):
            return ["%s: expected an object, got %s" % (path, json.dumps(got)[:60])]
        out = []
        for key in sorted(set(want) | set(got)):
            if key not in want:
                out.append("%s.%s: unexpected" % (path, key))
            elif key not in got:
                out.append("%s.%s: missing" % (path, key))
            else:
                out.extend(diff_experience(want[key], got[key], "%s.%s" % (path, key)))
        return out
    if path.startswith("experience.frames_per_partial."):
        same = want == got and not isinstance(got, (bool, float))  # frame counts are integers
    else:
        same = same_number(path, want, got)
    return [] if same else ["%s: expected %s, got %s" % (path, want, got)]


def diff(expected, actual):
    out = []
    if actual.get("verdict") != expected["verdict"]:
        out.append("verdict: expected %s, got %s" % (expected["verdict"], actual.get("verdict")))
    if actual.get("publication_eligible") != expected["publication_eligible"]:
        out.append(
            "publication_eligible: expected %s, got %s"
            % (expected["publication_eligible"], actual.get("publication_eligible"))
        )
    reasons = actual.get("reasons")
    got_codes = sorted(
        {r.get("code") for r in reasons if isinstance(r, dict)} if isinstance(reasons, list) else []
    )
    want_codes = sorted(set(expected["reason_codes"]))
    if got_codes != want_codes:
        missing = sorted(set(want_codes) - set(got_codes))
        extra = sorted(set(got_codes) - set(want_codes))
        out.append("reasons: missing %s, unexpected %s" % (missing or "-", extra or "-"))
    if expected["nothing_computed"]:
        # Contract 7.5: damaged evidence leaves these five blocks null.
        for key in ("counts", "latency_ms", "harness", "per_second", "experience"):
            if actual.get(key, "<absent>") is not None:
                out.append("%s: expected null, got %s" % (key, json.dumps(actual.get(key))[:60]))
    else:
        counts = actual.get("counts") if isinstance(actual.get("counts"), dict) else {}
        # Contract 7.3 (slo v2.4): |U| is compared even if expected.json is stale.
        for key in sorted(set(expected["counts"]) | {"unserved_opportunities"}):
            want, got = expected["counts"].get(key, "<absent>"), counts.get(key, "<absent>")
            if got != want or isinstance(got, bool):
                out.append("counts.%s: expected %s, got %s" % (key, want, got))
        # 7.3: per_second[k].errors counts E u U in second k.
        rows = actual.get("per_second")
        got_errors = (
            [row.get("errors") if isinstance(row, dict) else None for row in rows]
            if isinstance(rows, list)
            else "<absent>"
        )
        want_errors = expected.get("per_second_errors", "<absent>")
        if got_errors != want_errors:
            out.append("per_second errors: expected %s, got %s" % (want_errors, got_errors))
        out.extend(diff_quantiles(expected, actual))
        out.extend(diff_experience(expected["experience"], actual.get("experience", "<absent>")))
    gates = gates_by_name(actual.get("gates"))
    for name in sorted(expected["gates"]):
        want = expected["gates"][name]
        got = gates.get(name)
        if not isinstance(got, dict):
            out.append("gate %s: missing" % name)
            continue
        if not same_number(name, want["value"], got.get("value")):
            out.append("gate %s value: expected %s, got %s" % (name, want["value"], got.get("value")))
        if got.get("pass") != want["pass"]:
            out.append("gate %s pass: expected %s, got %s" % (name, want["pass"], got.get("pass")))

    witness = actual.get("witness") if isinstance(actual.get("witness"), dict) else {}
    for key in sorted(expected["witness"]):
        want = expected["witness"][key]
        got = witness.get(key, "<absent>")
        if got != want or isinstance(got, bool):
            out.append("witness.%s: expected %s, got %s" % (key, want, got))
    return out


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("fixtures_dir")
    parser.add_argument("stt_eval")
    parser.add_argument("--slo", default=os.path.normpath(os.path.join(HERE, "..", "slo.json")))
    parser.add_argument("--timeout", type=int, default=120)
    parser.add_argument("-v", "--verbose", action="store_true", help="print each case's intent")
    args = parser.parse_args(argv)

    binary = os.path.abspath(args.stt_eval)
    if not os.path.isfile(binary):
        print("no such judge binary: %s" % binary, file=sys.stderr)
        return 2
    cases = sorted(
        name
        for name in os.listdir(args.fixtures_dir)
        if os.path.isfile(os.path.join(args.fixtures_dir, name, "expected.json"))
    )
    if not cases:
        print("no fixtures in %s (run build_fixtures.py first)" % args.fixtures_dir, file=sys.stderr)
        return 2

    failed = 0
    for name in cases:
        case_dir = os.path.join(args.fixtures_dir, name)
        with open(os.path.join(case_dir, "expected.json")) as fh:
            expected = json.load(fh)
        attempt_dir = os.path.join(case_dir, expected["attempt_dir"])
        actual, problem = run_judge(binary, attempt_dir, args.slo, args.timeout)
        problems = [problem] if actual is None else diff(expected, actual)
        if problems:
            failed += 1
            print("MISMATCH %s  (expected %s %s)" % (name, expected["verdict"], expected["reason_codes"]))
            for line in problems:
                print("    " + line)
            print("    intent: " + expected["intent"])
        else:
            print("ok       %s  %s" % (name, expected["verdict"]))
            if args.verbose:
                print("    intent: " + expected["intent"])
    print("%d of %d fixtures match" % (len(cases) - failed, len(cases)))
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
