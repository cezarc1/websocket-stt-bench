//! End-to-end tests of the judge over synthetic attempt directories.

use std::{fs, path::Path};

use serde_json::{Value, json};
use stt_stub::{keyed_transcript, ledger};

use super::{
    EVALUATOR_VERSION, SloError, evaluate,
    testkit::{Attempt, Inbound, TestDir, error_json, reseal, slo_path},
};

fn judge_dir(dir: &Path) -> Value {
    let evaluation = evaluate(dir, &slo_path()).unwrap();
    let value: Value = serde_json::from_str(&evaluation.json).unwrap();
    assert_eq!(value["verdict"], evaluation.verdict.as_str());
    assert_eq!(value["format"], "stt-verdict/1");
    value
}

fn judge(attempt: &Attempt) -> Value {
    let dir = TestDir::new("attempt");
    attempt.write(dir.path());
    judge_dir(dir.path())
}

/// Write `attempt`, let `edit` damage the directory, then judge it.
fn judge_edited(attempt: &Attempt, seal: bool, edit: impl FnOnce(&Path)) -> Value {
    let dir = TestDir::new("edited");
    attempt.write(dir.path());
    edit(dir.path());
    if seal {
        reseal(dir.path());
    }
    judge_dir(dir.path())
}

fn codes(verdict: &Value) -> Vec<&str> {
    verdict["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["code"].as_str().unwrap())
        .collect()
}

fn reason<'a>(verdict: &'a Value, code: &str) -> &'a Value {
    verdict["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["code"] == code)
        .unwrap_or_else(|| panic!("no reason {code} in {}", verdict["reasons"]))
}

fn gate<'a>(verdict: &'a Value, name: &str) -> &'a Value {
    verdict["gates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["name"] == name)
        .unwrap()
}

/// `per_second[k].errors` for every row.
fn second_errors(verdict: &Value) -> Vec<u64> {
    verdict["per_second"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["errors"].as_u64().unwrap())
        .collect()
}

fn honest() -> Attempt {
    Attempt::reference(true)
}

fn witnessed() -> Attempt {
    honest().with_honest_ledger()
}

/// The §8 plan with both sessions answering `ranges` instead, each partial
/// received 100 ms after its newest frame, with an honest ledger.
fn retiled(ranges: &[(u64, u64)]) -> Attempt {
    let mut attempt = honest();
    for session in 0..2 {
        attempt.sessions[session].inbound.clear();
        for &(oldest, newest) in ranges {
            let recv = attempt.sched(session, newest) + 100_000;
            attempt.push_partial(session, oldest, newest, recv);
        }
    }
    attempt.with_honest_ledger()
}

fn judge_with_slo(attempt: &Attempt, edit: impl FnOnce(&mut Value)) -> Value {
    let dir = TestDir::new("slo");
    attempt.write(dir.path());
    let mut slo: Value = serde_json::from_slice(&fs::read(slo_path()).unwrap()).unwrap();
    edit(&mut slo);
    let slo_file = dir.path().join("edited-slo.json");
    fs::write(&slo_file, slo.to_string()).unwrap();
    let evaluation = evaluate(dir.path(), &slo_file).unwrap();
    serde_json::from_str(&evaluation.json).unwrap()
}

// ---- Contract §7.6: cadence gate and experience metrics ----

#[test]
fn reference_attempt_experience_metrics_are_the_hand_computed_ones() {
    // §8, both variants. Each session's responses cover 1..=45, 46..=95,
    // 96..=145 and 146..=195, each received 100 000 us after its newest
    // frame's tick; first_tick is 100 000.
    //
    // frames_per_partial: the measured partials are 46..=95 and 96..=145,
    //   50 frames each -> p50 = p10 = min = 50.
    // inter_partial_ms: a session's two measured responses are received
    //   (145 - 95) x 20 000 us = 1 000.000 ms apart; that one gap is also the
    //   session's longest.
    // first_partial_ms: the first response (1..=45) is received at
    //   sched(45) + 100 000 = 100 000 + 44 x 20 000 + 100 000 = 1 080 000 us;
    //   minus first_tick 100 000 = 980.000 ms, in both sessions.
    // connect_ms: the test writer puts connect_start at 0 and connect_end at
    //   first_tick -> 100.000 ms.
    // gateway_added_ms: the test ledger's request takes 80 ms (d_done_us) and
    //   newest latency is 100 ms -> 20.000 ms for every matched partial.
    // bad_session_rate: honest, nothing failed, slow, errored or lost -> 0.
    //   Error variant: session 1's measured frames 96..=145 are errored -> 1/2.
    for (is_honest, bad) in [(true, 0.0), (false, 0.5)] {
        let v = judge(&Attempt::reference(is_honest).with_honest_ledger());
        let second = json!({"p50": 1000.0, "p99": 1000.0, "max": 1000.0});
        assert_eq!(
            v["experience"],
            json!({
                "gateway_added_ms":
                    {"p50": 20.0, "p95": 20.0, "p99": 20.0, "p999": 20.0, "max": 20.0},
                "inter_partial_ms": second,
                "max_gap_ms_per_session": second,
                "bad_session_rate": bad,
                "first_partial_ms": {"p50": 980.0, "p99": 980.0, "max": 980.0},
                "connect_ms": {"p50": 100.0, "p99": 100.0, "max": 100.0},
                "frames_per_partial": {"p50": 50, "p10": 50, "min": 50},
            }),
            "honest={is_honest}"
        );
    }
    let dir = TestDir::new("experience-text");
    Attempt::reference(false).write(dir.path());
    let text = evaluate(dir.path(), &slo_path()).unwrap().json;
    assert!(text.contains(r#""bad_session_rate":0.500000000"#), "{text}");
    assert!(text.contains(r#""frames_per_partial":{"min":50,"p10":50,"p50":50}"#));
    assert!(text.contains(r#""inter_partial_ms":{"max":1000.000,"p50":1000.000,"p99":1000.000}"#));
    // Without a ledger there is nothing to subtract.
    assert!(text.contains(r#""gateway_added_ms":null"#), "{text}");
}

#[test]
fn a_gateway_flushing_every_200_ms_fails_the_cadence_gate_only() {
    // 1..=5, 6..=15, ..., 186..=195. The measured partials are 46..=55 ...
    // 136..=145: ten per session, 10 frames each, 200 ms apart; newest
    // latency 100 ms, oldest 100 + 9 x 20 = 280 ms. Every value is correct
    // and every partial has its ledger record.
    let mut ranges = vec![(1, 5)];
    ranges.extend((6..196).step_by(10).map(|oldest| (oldest, oldest + 9)));
    let fast = retiled(&ranges);
    let v = judge(&fast);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["flush_cadence"]);
    assert_eq!(reason(&v, "flush_cadence")["class"], "fail");
    assert_eq!(reason(&v, "flush_cadence")["count"], 1);
    assert_eq!(v["publication_eligible"], true);
    assert!(
        v["gates"]
            .as_array()
            .unwrap()
            .iter()
            .all(|g| g["pass"] == true)
    );
    assert_eq!(gate(&v, "oldest_p95_ms")["value"], 280.0);
    assert_eq!(v["counts"]["frames_answered"], 200);
    assert_eq!(v["counts"]["responses_measured"], 20);
    assert_eq!(v["witness"]["matched_partials"], 20);
    assert_eq!(v["witness"]["overlapping_pairs"], 0);
    assert_eq!(
        v["experience"]["frames_per_partial"],
        json!({"p50": 10, "p10": 10, "min": 10})
    );
    assert_eq!(
        v["experience"]["inter_partial_ms"],
        json!({"p50": 200.0, "p99": 200.0, "max": 200.0})
    );
    // The threshold is the SLO's.
    let v = judge_with_slo(&fast, |slo| slo["cadence"]["min_median_frames"] = json!(10));
    assert_eq!(v["verdict"], "PASS");
    let v = judge_with_slo(&witnessed(), |slo| {
        slo["cadence"]["min_median_frames"] = json!(51);
    });
    assert_eq!(codes(&v), ["flush_cadence"]);
    // An SLO file without the new blocks uses the contract's defaults (40, 350).
    let v = judge_with_slo(&fast, |slo| {
        slo.as_object_mut().unwrap().remove("cadence");
        slo.as_object_mut().unwrap().remove("experience");
    });
    assert_eq!(codes(&v), ["flush_cadence"]);
}

#[test]
fn batches_of_100_frames_are_left_to_the_latency_gates() {
    // 1..=45, 46..=145, 146..=195: each session's one measured partial covers
    // 100 frames. Newest latency is 100 ms; oldest is 100 + 99 x 20 = 2080 ms,
    // which no 100-frame batch can bring under the 1200 / 1650 ms gates.
    let big = retiled(&[(1, 45), (46, 145), (146, 195)]);
    let v = judge(&big);
    assert_eq!(
        codes(&v),
        ["gate_frame_p95", "gate_oldest_p50", "gate_oldest_p95"]
    );
    assert_eq!(gate(&v, "oldest_p50_ms")["value"], 2080.0);
    // §7.7: frame latencies are 100, 120, ... 2080 ms, twice each; the 190th
    // of 200 is 100 + 94 x 20. Every session held a frame past 1650 ms.
    assert_eq!(gate(&v, "frame_p95_ms")["value"], 1980.0);
    assert_eq!(v["experience"]["bad_session_rate"], 1.0);
    assert_eq!(gate(&v, "newest_p95_ms")["pass"], true);
    assert_eq!(
        v["experience"]["frames_per_partial"],
        json!({"p50": 100, "p10": 100, "min": 100})
    );
    // With those three gates out of the way nothing else objects.
    let v = judge_with_slo(&big, |slo| {
        slo["gates"]["oldest_p50_ms"] = json!(2500.0);
        slo["gates"]["oldest_p95_ms"] = json!(2500.0);
        slo["gates"]["frame_p95_ms"] = json!(2500.0);
    });
    assert_eq!(v["verdict"], "PASS");
    assert_eq!(codes(&v), Vec::<&str>::new());
}

#[test]
fn the_cadence_gate_judges_the_median_and_bad_sessions_are_counted() {
    // Session 1 answers 1..=45 and 46..=70, then goes quiet: measured
    // partials cover 50, 50 and 25 frames, so the median is still 50.
    let mut attempt = honest();
    attempt.sessions[1].inbound.truncate(1);
    let recv = attempt.sched(1, 70) + 100_000;
    attempt.push_partial(1, 46, 70, recv);
    let v = judge(&attempt.with_honest_ledger());
    assert_eq!(codes(&v), ["lost_audio"]);
    assert_eq!(
        v["experience"]["frames_per_partial"],
        json!({"p50": 50, "p10": 25, "min": 25})
    );
    assert_eq!(v["experience"]["bad_session_rate"], 0.5);

    // One measured partial at 360 ms (> 350) makes its session bad; 340 does not.
    for (latency, bad) in [(360_000, 0.5), (340_000, 0.0)] {
        let mut attempt = honest();
        attempt.sessions[1].inbound[1].recv = (attempt.sched(1, 95) + latency) as u32;
        let v = judge(&attempt);
        assert_eq!(v["experience"]["bad_session_rate"], bad, "{latency}");
    }
    // A failed session is bad whatever it answered.
    let mut attempt = honest();
    attempt.sessions[0].outcome = "ws_error";
    assert_eq!(judge(&attempt)["experience"]["bad_session_rate"], 0.5);
}

// ---- Contract §7.5 additions ----

#[test]
fn an_abandoned_request_noticed_just_after_the_next_one_arrived_is_not_an_overlap() {
    // `abandoned_then_next`: session 1's 96..=145 timed out (the §8 error
    // variant). Its ledger record is abandoned, and the simulator stamps the
    // abandonment 300 us after the session's next request (146..=195) arrived.
    let build = |into_next_us: u64| {
        let mut attempt = Attempt::reference(false).with_honest_ledger();
        let recv = attempt.sched(1, 195) + 100_000;
        let timed_out = attempt.ledger_record(1, 96, 145, recv).fingerprint;
        let next = attempt.ledger_record(1, 146, 195, recv).fingerprint;
        let records = &mut attempt.ledgers.as_mut().unwrap()[0].records;
        let next_arrive = records
            .iter()
            .find(|r| r.fingerprint == next)
            .unwrap()
            .arrive_us;
        let record = records
            .iter_mut()
            .find(|r| r.fingerprint == timed_out)
            .unwrap();
        record.status = ledger::STATUS_ABANDONED;
        record.d_done_us = (next_arrive + into_next_us - record.arrive_us) as u32;
        attempt
    };
    let v = judge(&build(300));
    assert_eq!(codes(&v), ["gate_error_rate"]);
    assert_eq!(v["witness"]["overlapping_pairs"], 0);
    assert_eq!(v["witness"]["abandoned"], 1);
    // Beyond the tolerance it is two requests in flight.
    let v = judge(&build(5_001));
    assert_eq!(codes(&v), ["gate_error_rate", "witness_overlap"]);
    // The tolerances are the SLO's: zero restores the strict rule, and a file
    // without the block uses the defaults.
    let v = judge_with_slo(&build(300), |slo| {
        slo["witness"]["overlap_tolerance_us"] = json!(0);
    });
    assert_eq!(codes(&v), ["gate_error_rate", "witness_overlap"]);
    let v = judge_with_slo(&build(300), |slo| {
        slo.as_object_mut().unwrap().remove("witness");
    });
    assert_eq!(codes(&v), ["gate_error_rate"]);
}

#[test]
fn a_response_claiming_more_than_30000_frames_is_malformed_and_not_a_response() {
    for error in [false, true] {
        let mut attempt = witnessed();
        let recv = attempt.sched(0, 95) + 150_000;
        let mut huge = if error {
            error_json(46, 95)
        } else {
            attempt.partial_json(0, 46, 95)
        };
        huge["newest_frame_seq"] = json!(46 + 30_000); // 30 001 frames
        let message = Inbound {
            recv: recv as u32,
            opcode: 1,
            flags: 0,
            close_code: 0,
            payload: huge.to_string().into_bytes(),
        };
        attempt.sessions[0].inbound.insert(2, message);
        let v = judge(&attempt);
        assert_eq!(codes(&v), ["malformed_message"], "error={error}");
        assert_eq!(reason(&v, "malformed_message")["count"], 1);
        assert_eq!(v["counts"]["responses_measured"], 4);
        assert_eq!(v["counts"]["frames_errored"], 0);
    }
}

#[test]
fn a_measure_window_with_a_trailing_half_second_is_invalid() {
    // `trailing_half_second` (§7.7): with measure_us 2.5 s, frames 46..=170
    // would be measured but only floor(2.5) = 2 seconds per session offered,
    // so the last half second's audio could fail for free.
    let mut attempt = witnessed();
    attempt.measure_us = 2_500_000;
    attempt.margin_us = 500_000;
    let v = judge(&attempt);
    assert_eq!(codes(&v), ["counters_mismatch"]);
    assert_eq!(reason(&v, "counters_mismatch")["count"], 1);
    assert_nothing_computed(&v);

    // The warmup too: it places measure_start.
    let mut attempt = witnessed();
    attempt.warmup_us = 1_000_001;
    attempt.margin_us = 999_999;
    let v = judge(&attempt);
    assert_eq!(codes(&v), ["counters_mismatch"]);
    assert_nothing_computed(&v);

    // Zero whole seconds is whole: nothing offered, nothing measured.
    let mut attempt = honest();
    attempt.measure_us = 0;
    attempt.margin_us = 3_000_000;
    let v = judge(&attempt);
    assert_eq!(codes(&v), ["zero_responses", "witness_missing"]);
    assert_eq!(v["counts"]["offered_opportunities"], 0);
    assert_eq!(gate(&v, "error_rate")["value"], 0.0);
    assert_eq!(v["per_second"], json!([]));

    // §7.5: with nothing offered a failed session has no second to owe
    // (`U` is empty), and the rate is still 1.
    attempt.sessions[1].outcome = "ws_error";
    attempt.sessions[1].end_us = Some(900_000);
    let v = judge(&attempt);
    assert_eq!(v["counts"]["session_failures"], 1);
    assert_eq!(v["counts"]["unserved_opportunities"], 0);
    assert_eq!(gate(&v, "error_rate")["value"], 1.0);
    assert_eq!(gate(&v, "error_rate")["pass"], false);
}

#[test]
fn loadgen_log_is_verified_when_listed_but_not_required() {
    let v = judge_edited(&witnessed(), false, |dir| {
        fs::write(dir.join("loadgen.log"), "edited after sealing\n").unwrap();
    });
    assert_eq!(codes(&v), ["manifest_mismatch"]);
    let v = judge_edited(&witnessed(), false, |dir| {
        fs::remove_file(dir.join("loadgen.log")).unwrap();
        let path = dir.join("RUN_MANIFEST.json");
        let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        manifest["files"]
            .as_object_mut()
            .unwrap()
            .remove("loadgen.log");
        fs::write(&path, manifest.to_string()).unwrap();
    });
    assert_eq!(v["verdict"], "PASS");
    assert_eq!(codes(&v), Vec::<&str>::new());
}

// ---- Contract §8: the tiny reference attempt ----

#[test]
fn reference_attempt_with_an_error_frame_fails_the_error_rate_gate() {
    let attempt = Attempt::reference(false);
    assert_eq!(attempt.sessions[0].frames.len(), 195);
    assert_eq!(attempt.sched(0, 195), 3_980_000);
    let dir = TestDir::new("reference");
    attempt.write(dir.path());
    let evaluation = evaluate(dir.path(), &slo_path()).unwrap();
    let v: Value = serde_json::from_str(&evaluation.json).unwrap();

    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["gate_error_rate", "witness_missing"]);
    assert_eq!(reason(&v, "gate_error_rate")["class"], "fail");
    assert_eq!(reason(&v, "witness_missing")["class"], "note");
    assert_eq!(v["publication_eligible"], false);
    assert_eq!(v["attempt_id"], "ref-2-20260101T000000Z-abcdef");

    assert_eq!(
        v["counts"],
        json!({
            "planned_sessions": 2, "ok_sessions": 2,
            "admission_failures": 0, "session_failures": 0,
            "frames_measured": 200, "frames_answered": 150, "frames_errored": 50,
            "frames_lost": 0, "frames_unoffered": 0,
            "responses_measured": 4,
            "offered_opportunities": 4, "errored_opportunities": 1,
            "unserved_opportunities": 0,
        })
    );

    let error_rate = gate(&v, "error_rate");
    assert_eq!(error_rate["value"], 0.25);
    assert_eq!(error_rate["threshold"], 0.00001);
    assert_eq!(error_rate["pass"], false);
    assert!(evaluation.json.contains(
        r#"{"margin":-0.249990000,"name":"error_rate","pass":false,"threshold":0.000010000,"value":0.250000000}"#
    ));

    // All three measured partials: newest 100 ms, oldest 1080 ms.
    for q in ["p50", "p95", "p99", "p999", "max"] {
        assert_eq!(v["latency_ms"]["per_response"]["newest"][q], 100.0, "{q}");
        assert_eq!(v["latency_ms"]["per_response"]["oldest"][q], 1080.0, "{q}");
    }
    assert!(evaluation.json.contains(
        r#""newest":{"max":100.000,"p50":100.000,"p95":100.000,"p99":100.000,"p999":100.000}"#
    ));
    assert!(
        evaluation
            .json
            .contains(r#""oldest":{"max":1080.000,"p50":1080.000"#)
    );
    // 150 answered frames: latencies 100, 120, ... 1080 ms, three of each.
    assert_eq!(v["latency_ms"]["per_frame"]["p50"], 580.0);
    assert_eq!(v["latency_ms"]["per_frame"]["p95"], 1040.0);
    assert_eq!(v["latency_ms"]["per_frame"]["max"], 1080.0);

    for (name, value, threshold, margin) in [
        ("newest_p50_ms", 100.0, 200.0, 100.0),
        ("newest_p95_ms", 100.0, 350.0, 250.0),
        ("oldest_p50_ms", 1080.0, 1200.0, 120.0),
        ("oldest_p95_ms", 1080.0, 1650.0, 570.0),
        // §7.7: the 95th percentile of the 150 answered frames.
        ("frame_p95_ms", 1040.0, 1650.0, 610.0),
    ] {
        assert_eq!(
            gate(&v, name),
            &json!({"name": name, "value": value, "threshold": threshold,
                    "margin": margin, "pass": true})
        );
    }

    // Every send started on schedule and took 50 us.
    assert_eq!(
        v["harness"],
        json!({
            "send_lag_harness_ms": {"p50": 0.0, "p99": 0.0, "p999": 0.0, "max": 0.0},
            "send_lag_gateway_ms": {"p50": null, "p99": null, "p999": null, "max": null},
            "send_block_ms": {"p50": 0.05, "p99": 0.05, "p999": 0.05, "max": 0.05},
            "late_frames_over_1ms": 0,
        })
    );
    assert_eq!(v["witness"]["present"], false);

    // Second 1 of the window holds session 1's errored opportunity.
    assert_eq!(
        v["per_second"],
        json!([
            {"t": 0, "responses": 2, "newest_p50_ms": 100.0, "errors": 0,
             "send_lag_harness_p99_ms": 0.0, "inference_inflight_max": null},
            {"t": 1, "responses": 2, "newest_p50_ms": 100.0, "errors": 1,
             "send_lag_harness_p99_ms": 0.0, "inference_inflight_max": null},
        ])
    );

    assert_eq!(
        evaluation.summary_line(),
        "ref-2-20260101T000000Z-abcdef FAIL gate_error_rate,witness_missing"
    );
    let name = evaluation.default_file_name();
    assert!(name.starts_with(&format!("{EVALUATOR_VERSION}-")) && name.ends_with(".json"));
    assert_eq!(name.len(), EVALUATOR_VERSION.len() + 1 + 12 + 5);
    assert_eq!(v["slo"]["version"], "v2.4");
    assert_eq!(v["slo"]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(v["evaluator"]["version"], EVALUATOR_VERSION);
    assert_eq!(
        v["inputs"]["run_manifest_sha256"].as_str().unwrap().len(),
        64
    );
}

#[test]
fn reference_attempt_with_both_sessions_honest_passes() {
    let v = judge(&honest());
    assert_eq!(v["verdict"], "PASS");
    // No ledger in the bare §8 plan: a note, and not publication-eligible.
    assert_eq!(codes(&v), ["witness_missing"]);
    assert_eq!(v["publication_eligible"], false);
    assert_eq!(v["counts"]["frames_measured"], 200);
    assert_eq!(v["counts"]["frames_answered"], 200);
    assert_eq!(v["counts"]["frames_errored"], 0);
    assert_eq!(v["counts"]["frames_lost"], 0);
    assert_eq!(v["counts"]["responses_measured"], 4);
    assert_eq!(v["counts"]["offered_opportunities"], 4);
    assert_eq!(v["counts"]["errored_opportunities"], 0);
    assert_eq!(gate(&v, "error_rate")["value"], 0.0);
    assert_eq!(gate(&v, "error_rate")["pass"], true);
    assert_eq!(v["latency_ms"]["per_response"]["newest"]["p50"], 100.0);
    assert_eq!(v["latency_ms"]["per_response"]["oldest"]["p95"], 1080.0);
    assert_eq!(v["latency_ms"]["per_frame"]["p50"], 580.0);
}

#[test]
fn reference_attempt_with_a_witness_is_publication_eligible() {
    let v = judge(&witnessed());
    assert_eq!(v["verdict"], "PASS");
    assert_eq!(codes(&v), Vec::<&str>::new());
    assert_eq!(v["publication_eligible"], true);
    assert_eq!(
        v["witness"],
        json!({
            "present": true, "requests": 8, "abandoned": 0,
            "matched_partials": 4, "unmatched_partials": 0, "unmatched_requests": 0,
            "overlapping_pairs": 0, "overflow": 0,
            "queue_ms": {"p50": 0.1, "p99": 0.1},
            "service_ms": {"p50": 79.9, "p99": 79.9},
        })
    );
    // Both sessions' requests are in flight together around each second mark.
    assert_eq!(v["per_second"][0]["inference_inflight_max"], 2);
    assert_eq!(v["per_second"][1]["inference_inflight_max"], 2);

    // The error-frame variant: the failed batch's ledger record is attributed
    // to its session, and only partials are counted as matched.
    let v = judge(&Attempt::reference(false).with_honest_ledger());
    assert_eq!(codes(&v), ["gate_error_rate"]);
    assert_eq!(v["publication_eligible"], true);
    assert_eq!(v["witness"]["matched_partials"], 3);
    assert_eq!(v["witness"]["unmatched_partials"], 0);
}

#[test]
fn a_seeded_and_keyed_honest_attempt_passes() {
    let attempt = Attempt::reference_keyed(100_000, true, 0x00C0_FFEE_D00D, 0x5EED_CAFE_F00D_1234)
        .with_honest_ledger();
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "PASS", "{}", v["reasons"]);
    assert_eq!(v["witness"]["matched_partials"], 4);

    // The same responses judged under another seed or secret are wrong.
    let mut other_seed = attempt.clone();
    other_seed.seed += 1;
    let v = judge(&other_seed);
    assert_eq!(reason(&v, "stub_mismatch")["count"], 8);
    let mut other_secret = attempt;
    other_secret.secret += 1;
    let v = judge(&other_secret);
    assert!(codes(&v).contains(&"transcript_mismatch"));
    assert!(!codes(&v).contains(&"stub_mismatch"));
}

// ---- Correctness ----

#[test]
fn terminal_silence_is_lost_audio() {
    // Session 0 stops answering after 46..=95: frames 96..=145 were sent,
    // the session ended `ok`, and nothing ever covered them.
    let mut attempt = honest();
    attempt.sessions[0].inbound.truncate(2);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["lost_audio", "witness_missing"]);
    assert_eq!(reason(&v, "lost_audio")["count"], 50);
    assert!(
        reason(&v, "lost_audio")["detail"]
            .as_str()
            .unwrap()
            .contains("first is frame 96")
    );
    assert_eq!(v["counts"]["frames_lost"], 50);
    assert_eq!(v["counts"]["frames_answered"], 150);
    assert_eq!(v["counts"]["frames_unoffered"], 0);
    assert_eq!(v["counts"]["responses_measured"], 3);
}

#[test]
fn frames_of_a_session_that_died_are_unoffered_not_lost() {
    let mut attempt = honest();
    attempt.sessions[0].inbound.truncate(2);
    attempt.sessions[0].outcome = "ws_error";
    attempt.sessions[0].end_us = Some(2_100_000);
    attempt.sessions[0].frames.truncate(100);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["gate_error_rate", "witness_missing"]);
    assert_eq!(v["counts"]["frames_lost"], 0);
    assert_eq!(v["counts"]["frames_unoffered"], 50);
    assert_eq!(v["counts"]["session_failures"], 1);
    assert_eq!(v["counts"]["ok_sessions"], 1);
    // §7.3 (slo v2.4): dead at 2.1 s, so second 1 = [2.0 s, 3.0 s) is unserved.
    assert_eq!(v["counts"]["unserved_opportunities"], 1);
    assert_eq!(second_errors(&v), [0, 1]);
    assert_eq!(gate(&v, "error_rate")["value"], 0.25);
}

#[test]
fn a_gap_between_responses_is_a_continuity_gap() {
    let mut attempt = honest();
    let skipping = attempt.partial_json(0, 97, 145);
    attempt.replace_text(0, 2, &skipping);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(
        codes(&v),
        ["continuity_gap", "lost_audio", "witness_missing"]
    );
    assert_eq!(reason(&v, "continuity_gap")["count"], 1);
    assert_eq!(reason(&v, "lost_audio")["count"], 1);
}

#[test]
fn a_repeated_frame_is_a_continuity_overlap() {
    let mut attempt = honest();
    let repeating = attempt.partial_json(0, 95, 145);
    attempt.replace_text(0, 2, &repeating);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["continuity_overlap", "witness_missing"]);
    assert_eq!(v["counts"]["frames_answered"], 200);

    // A stale earlier batch delivered again goes backwards.
    let mut attempt = honest();
    let recv = attempt.sched(0, 195) + 150_000;
    attempt.push_partial(0, 46, 95, recv);
    let v = judge(&attempt);
    // It is also a measured response, more than two seconds late.
    assert_eq!(
        codes(&v),
        [
            "continuity_overlap",
            "gate_newest_p95",
            "gate_oldest_p95",
            "witness_missing"
        ]
    );
    assert_eq!(v["counts"]["responses_measured"], 5);
}

#[test]
fn another_sessions_audio_is_a_stub_mismatch() {
    let mut attempt = honest();
    let swapped = attempt.partial_from((46, 95), 1, (46, 95));
    attempt.replace_text(0, 1, &swapped);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert!(codes(&v).contains(&"stub_mismatch"), "{}", v["reasons"]);
    assert_eq!(reason(&v, "stub_mismatch")["count"], 1);
    assert!(
        reason(&v, "stub_mismatch")["detail"]
            .as_str()
            .unwrap()
            .starts_with("session 0 partial 46..=95: checksum")
    );

    // A stale result (the previous batch's values under the new range).
    let mut attempt = honest();
    let stale = attempt.partial_from((96, 145), 0, (46, 95));
    attempt.replace_text(0, 2, &stale);
    assert!(codes(&judge(&attempt)).contains(&"stub_mismatch"));
}

#[test]
fn a_gateway_that_computes_the_stub_itself_gets_the_transcript_wrong() {
    // The gateway knows the audio, so every number is right; only the
    // transcript depends on the run secret it never sees.
    let seed = 0xABCD_u64;
    let probe = Attempt::reference_keyed(100_000, true, seed, 0).partial_json(0, 46, 95);
    let checksum = probe["checksum"].as_u64().unwrap() as u32;
    let unkeyed = probe["transcript"].as_str().unwrap();
    let secret = (1..100_u64)
        .find(|&s| keyed_transcript(checksum, s) != unkeyed)
        .unwrap();

    let mut attempt = Attempt::reference_keyed(100_000, true, seed, secret);
    assert_eq!(codes(&judge(&attempt)), ["witness_missing"]);
    let mut local = attempt.partial_json(0, 46, 95);
    assert_eq!(local["checksum"], probe["checksum"]);
    local["transcript"] = json!(unkeyed);
    attempt.replace_text(0, 1, &local);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["transcript_mismatch", "witness_missing"]);
    assert_eq!(reason(&v, "transcript_mismatch")["count"], 1);
}

#[test]
fn echoed_config_that_differs_from_the_runner_is_a_config_mismatch() {
    let mut attempt = honest();
    attempt.model_delay_ms = 80;
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["config_mismatch", "witness_missing"]);
    assert_eq!(reason(&v, "config_mismatch")["count"], 8);
}

#[test]
fn a_response_covering_a_frame_not_yet_sent_is_an_unsent_frame() {
    // Honest values, but received before frames 191..=195 finished sending.
    let mut attempt = honest();
    attempt.sessions[0].inbound[3].recv = attempt.sched(0, 190) as u32;
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["unsent_frame", "witness_missing"]);
    assert_eq!(reason(&v, "unsent_frame")["count"], 1);

    // Exactly at the send's completion time is fine; one microsecond earlier is not.
    let mut attempt = honest();
    attempt.sessions[0].inbound[3].recv = attempt.sched(0, 195) as u32 + 50;
    assert_eq!(codes(&judge(&attempt)), ["witness_missing"]);
    attempt.sessions[0].inbound[3].recv -= 1;
    assert_eq!(codes(&judge(&attempt)), ["unsent_frame", "witness_missing"]);

    // A range reaching past the last frame the client ever attempted.
    let mut attempt = honest();
    let beyond = attempt.partial_json(0, 146, 200);
    attempt.replace_text(0, 3, &beyond);
    assert_eq!(codes(&judge(&attempt)), ["unsent_frame", "witness_missing"]);

    // A frame whose send failed was not sent either.
    let mut attempt = honest();
    attempt.sessions[0].frames[150].2 = 3;
    assert_eq!(codes(&judge(&attempt)), ["unsent_frame", "witness_missing"]);
}

#[test]
fn text_that_is_not_a_strict_partial_or_error_is_malformed() {
    let mut attempt = honest();
    let recv = attempt.sched(0, 195) + 200_000;
    attempt.push_raw(0, recv, 1, b"{not json".to_vec());
    let mut extra_field = attempt.partial_json(0, 1, 45);
    extra_field["debug"] = json!(true);
    attempt.push_text(0, recv, &extra_field);
    attempt.push_text(0, recv, &error_json(0, 5));
    attempt.push_raw(0, recv, 1, vec![0xff, 0xfe]);
    attempt.push_text(0, recv, &json!({"type": "hello"}));
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["malformed_message", "witness_missing"]);
    assert_eq!(reason(&v, "malformed_message")["count"], 5);
    assert!(
        reason(&v, "malformed_message")["detail"]
            .as_str()
            .unwrap()
            .starts_with("session 0 message 5:")
    );
}

#[test]
fn a_partial_that_fails_validation_is_an_invalid_partial() {
    let mut attempt = honest();
    let mut empty = attempt.partial_json(0, 46, 95);
    empty["samples"] = json!(0);
    attempt.replace_text(0, 1, &empty);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert!(codes(&v).contains(&"invalid_partial"), "{}", v["reasons"]);

    // A malformed range covers nothing, so its frames are lost too.
    let mut attempt = honest();
    let mut backwards = attempt.partial_json(0, 46, 95);
    backwards["oldest_frame_seq"] = json!(96);
    attempt.replace_text(0, 1, &backwards);
    let v = judge(&attempt);
    assert!(codes(&v).contains(&"invalid_partial"));
    assert!(codes(&v).contains(&"continuity_gap"));
    assert_eq!(reason(&v, "lost_audio")["count"], 50);
}

#[test]
fn a_binary_message_is_unexpected_and_a_truncated_one_is_malformed() {
    let mut attempt = honest();
    let recv = attempt.sched(0, 195) + 200_000;
    attempt.push_raw(0, recv, 2, vec![1, 2, 3]);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["unexpected_binary", "witness_missing"]);

    // §7.5: a message the recorder flagged truncated is malformed, even
    // though these bytes would parse.
    let mut attempt = honest();
    attempt.sessions[1].inbound[0].flags = 1;
    let v = judge(&attempt);
    assert_eq!(
        codes(&v),
        ["continuity_gap", "malformed_message", "witness_missing"]
    );
    assert_eq!(reason(&v, "malformed_message")["count"], 1);

    // A binary message is unexpected_binary whether or not it was truncated.
    let mut attempt = honest();
    attempt.push_raw(0, recv, 2, vec![0; 16]);
    attempt.sessions[0].inbound.last_mut().unwrap().flags = 1;
    assert_eq!(
        codes(&judge(&attempt)),
        ["unexpected_binary", "witness_missing"]
    );

    // Control frames are not responses and not violations.
    let mut attempt = honest();
    attempt.push_raw(0, recv, 9, b"ping".to_vec());
    attempt.push_raw(0, recv, 10, Vec::new());
    attempt.push_raw(0, recv + 1, 8, b"bye".to_vec());
    assert_eq!(codes(&judge(&attempt)), ["witness_missing"]);
}

// ---- Evidence ----

#[test]
fn a_clean_fail_is_publication_eligible() {
    // §7.5: only INVALID and notes block publication.
    let v = judge(&Attempt::reference(false).with_honest_ledger());
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["gate_error_rate"]);
    assert_eq!(v["publication_eligible"], true);
}

#[test]
fn a_truncated_text_message_is_malformed() {
    // An extra 65 536-byte text message the recorder flagged as truncated,
    // after the last response so the tiling is intact.
    let mut attempt = witnessed();
    let recv = attempt.sched(0, 195) + 200_000;
    let mut payload = br#"{"type":"partial","transcript":""#.to_vec();
    payload.resize(65_536, b'a');
    attempt.push_raw(0, recv, 1, payload);
    attempt.sessions[0].inbound.last_mut().unwrap().flags = 1;
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["malformed_message"]);
    assert_eq!(v["counts"]["responses_measured"], 4);
}

#[test]
fn a_partial_failing_validation_only_is_an_invalid_partial_and_still_a_response() {
    // Every stub value is right; a negative flush lateness fails validation.
    let mut attempt = witnessed();
    let mut negative = attempt.partial_json(0, 46, 95);
    negative["flush_lateness_ms"] = json!(-1.0);
    attempt.replace_text(0, 1, &negative);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["invalid_partial"]);
    assert_eq!(reason(&v, "invalid_partial")["class"], "fail");
    assert_eq!(v["counts"]["frames_answered"], 200);
    assert_eq!(v["counts"]["frames_lost"], 0);
    assert_eq!(v["counts"]["responses_measured"], 4);
}

#[test]
fn an_echoed_cpu_passes_of_two_is_a_config_mismatch_only() {
    // The stub values are the 4-pass ones the runner expects.
    let mut attempt = witnessed();
    let mut echoed = attempt.partial_json(1, 96, 145);
    echoed["cpu_passes"] = json!(2);
    attempt.replace_text(1, 2, &echoed);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["config_mismatch"]);
    assert_eq!(reason(&v, "config_mismatch")["count"], 1);
    assert_eq!(v["counts"]["frames_answered"], 200);
}

fn assert_nothing_computed(v: &Value) {
    for block in [
        "counts",
        "latency_ms",
        "harness",
        "per_second",
        "experience",
    ] {
        assert_eq!(v[block], Value::Null, "{block}");
    }
    let gates = v["gates"].as_array().unwrap();
    assert_eq!(gates.len(), 6);
    for gate in gates {
        assert_eq!(gate["value"], Value::Null, "{gate}");
        assert_eq!(gate["pass"], false, "{gate}");
    }
    assert!(
        codes(v)
            .iter()
            .all(|code| !code.starts_with("gate_") && *code != "zero_responses"),
        "{}",
        v["reasons"]
    );
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(v["publication_eligible"], false);
}

#[test]
fn an_unknown_run_format_is_format_unknown_and_nothing_is_computed() {
    let v = judge_edited(&witnessed(), true, |dir| {
        let path = dir.join("run.json");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace("stt-artifact/1", "stt-artifact/9")).unwrap();
    });
    assert_eq!(codes(&v), ["format_unknown"]);
    assert_nothing_computed(&v);
    // The ledger is intact, but there is nothing to match it against.
    assert_eq!(v["witness"]["present"], true);
    assert_eq!(v["witness"]["requests"], 8);
    assert_eq!(v["witness"]["matched_partials"], Value::Null);
    assert_eq!(v["witness"]["unmatched_requests"], Value::Null);
}

#[test]
fn a_truncated_inbound_file_sealed_with_matching_manifests_is_a_counters_mismatch() {
    // The last 10 bytes are gone: the header and run.json still say 8 records.
    let v = judge_edited(&witnessed(), true, |dir| {
        let path = dir.join("inbound.bin");
        let bytes = fs::read(&path).unwrap();
        fs::write(&path, &bytes[..bytes.len() - 10]).unwrap();
    });
    assert_eq!(codes(&v), ["counters_mismatch"]);
    assert_nothing_computed(&v);
}

#[test]
fn a_runner_seed_that_differs_from_the_recorders_is_a_counters_mismatch() {
    let v = judge_edited(&witnessed(), true, |dir| {
        let path = dir.join("runner.json");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(r#""workload_seed":"0x0""#));
        fs::write(
            &path,
            text.replace(r#""workload_seed":"0x0""#, r#""workload_seed":"0xbad5eed""#),
        )
        .unwrap();
    });
    assert_eq!(codes(&v), ["counters_mismatch"]);
    assert_eq!(reason(&v, "counters_mismatch")["count"], 1);
    assert_nothing_computed(&v);
}

#[test]
fn a_manifest_record_count_that_disagrees_with_the_file_is_a_counters_mismatch() {
    let v = judge_edited(&honest(), false, |dir| {
        // Rewrite the frames.bin claim in both manifests, then fix the outer
        // manifest's hash of the inner one.
        for name in ["LOADGEN_MANIFEST.json", "RUN_MANIFEST.json"] {
            let path = dir.join(name);
            let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(manifest["files"]["frames.bin"]["records"], 390);
            manifest["files"]["frames.bin"]["records"] = json!(389);
            fs::write(&path, manifest.to_string()).unwrap();
        }
        reseal(dir);
    });
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["counters_mismatch", "witness_missing"]);
    assert_eq!(reason(&v, "counters_mismatch")["count"], 2);
    // Every file parsed completely, so the numbers are still reported.
    assert_eq!(v["counts"]["frames_answered"], 200);
}

#[test]
fn a_missing_run_manifest_is_invalid() {
    let v = judge_edited(&honest(), false, |dir| {
        fs::remove_file(dir.join("RUN_MANIFEST.json")).unwrap();
    });
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["manifest_missing", "witness_missing"]);
    assert_eq!(reason(&v, "manifest_missing")["class"], "invalid");
    assert_eq!(v["inputs"]["run_manifest_sha256"], Value::Null);
    assert_eq!(v["publication_eligible"], false);
    // The measurements are still reported.
    assert_eq!(v["counts"]["frames_answered"], 200);

    let v = judge_edited(&honest(), false, |dir| {
        fs::remove_file(dir.join("LOADGEN_MANIFEST.json")).unwrap();
    });
    // §7.7: the recorder's own manifest missing means it never finished.
    // RUN_MANIFEST.json still lists the file, which is its own mismatch.
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(
        codes(&v),
        ["loadgen_incomplete", "manifest_mismatch", "witness_missing"]
    );
    assert_eq!(reason(&v, "loadgen_incomplete")["class"], "invalid");
    assert_eq!(reason(&v, "loadgen_incomplete")["count"], 1);
}

#[test]
fn a_file_changed_after_sealing_is_a_manifest_mismatch() {
    // Shift one receive time by a microsecond: still a well-formed attempt.
    let v = judge_edited(&honest(), false, |dir| {
        let path = dir.join("inbound.bin");
        let mut bytes = fs::read(&path).unwrap();
        bytes[16 + 4] ^= 1;
        fs::write(&path, bytes).unwrap();
    });
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["manifest_mismatch", "witness_missing"]);
    // Both the recorder's and the runner's manifest disagree.
    assert_eq!(reason(&v, "manifest_mismatch")["count"], 2);

    // A file the manifest lists but that is gone.
    let v = judge_edited(&witnessed(), false, |dir| {
        fs::remove_file(dir.join("ledger-0.bin")).unwrap();
    });
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["manifest_mismatch"]);
    assert_eq!(v["witness"]["present"], false);

    // A size change.
    let v = judge_edited(&honest(), false, |dir| {
        fs::write(dir.join("loadgen.log"), "edited").unwrap();
    });
    assert_eq!(codes(&v), ["manifest_mismatch", "witness_missing"]);

    // run.json and runner.json from different attempts.
    let mut attempt = honest();
    attempt.id = "ref-2-20260101T000000Z-abcdef".to_string();
    let v = judge_edited(&attempt, true, |dir| {
        let path = dir.join("runner.json");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace("abcdef", "000000")).unwrap();
    });
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["counters_mismatch", "witness_missing"]);
}

#[test]
fn a_recorder_task_panic_is_invalid_and_other_findings_stay_listed() {
    let mut attempt = honest();
    attempt.sessions[1].outcome = "task_panic";
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(
        codes(&v),
        ["gate_error_rate", "task_panic", "witness_missing"]
    );
    assert_eq!(reason(&v, "task_panic")["count"], 1);
    assert_eq!(v["counts"]["session_failures"], 1);
}

#[test]
fn a_loadgen_that_did_not_complete_is_invalid() {
    let mut attempt = honest();
    attempt.exit_code = 137;
    attempt.exit_reason = "OOMKilled";
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["loadgen_exit", "witness_missing"]);

    let mut attempt = honest();
    attempt.exit_reason = "DeadlineExceeded";
    assert_eq!(codes(&judge(&attempt)), ["loadgen_exit", "witness_missing"]);
}

#[test]
fn a_gateway_restart_is_invalid() {
    let mut attempt = honest();
    attempt.restarts = (0, 1);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["gateway_restarted", "witness_missing"]);
}

/// Frames 50, 55, 60 and 65 of both sessions start 15 ms late (4 % of the
/// measured frames). When `blocked`, the send before each was still blocked
/// until 500 us before the late start.
fn late_frames(blocked: bool) -> Attempt {
    let mut attempt = honest();
    for session in 0..2 {
        for seq in [50_u64, 55, 60, 65] {
            let late = attempt.sched(session, seq) as u32 + 15_000;
            let frames = &mut attempt.sessions[session].frames;
            frames[seq as usize - 1] = (late, late + 50, 1);
            if blocked {
                frames[seq as usize - 2].1 = late - 500;
            }
        }
    }
    attempt
}

#[test]
fn late_sends_the_harness_cannot_explain_are_invalid() {
    let v = judge(&late_frames(false));
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["harness_lag", "witness_missing"]);
    assert_eq!(v["harness"]["send_lag_harness_ms"]["p99"], 15.0);
    assert_eq!(v["harness"]["send_lag_harness_ms"]["p50"], 0.0);
    assert_eq!(v["harness"]["late_frames_over_1ms"], 8);
    assert_eq!(v["harness"]["send_lag_gateway_ms"]["max"], Value::Null);
    assert_eq!(v["per_second"][0]["send_lag_harness_p99_ms"], 15.0);
    assert_eq!(v["per_second"][1]["send_lag_harness_p99_ms"], 0.0);
}

#[test]
fn the_same_lag_after_a_blocked_send_is_attributed_to_the_gateway() {
    let v = judge(&late_frames(true));
    assert_eq!(v["verdict"], "PASS");
    assert_eq!(codes(&v), ["witness_missing"]);
    assert_eq!(v["harness"]["send_lag_harness_ms"]["max"], 0.0);
    assert_eq!(v["harness"]["send_lag_gateway_ms"]["p50"], 15.0);
    assert_eq!(v["harness"]["send_lag_gateway_ms"]["max"], 15.0);
    assert_eq!(v["harness"]["send_block_ms"]["max"], 34.5);
    assert_eq!(v["harness"]["late_frames_over_1ms"], 0);
}

#[test]
fn the_blocked_send_rule_has_two_exact_thresholds() {
    // Blocked for exactly 5000 us is not "> 5000": harness-attributed.
    let mut attempt = honest();
    let late = attempt.sched(0, 50) as u32 + 2_000;
    let previous = attempt.sched(0, 49) as u32;
    attempt.sessions[0].frames[49] = (late, late + 50, 1);
    attempt.sessions[0].frames[48].1 = previous + 5_000;
    let v = judge(&attempt);
    assert_eq!(v["harness"]["send_lag_harness_ms"]["max"], 2.0);
    attempt.sessions[0].frames[48].1 = previous + 5_001;
    // ... but now the wake-up took 20000 + 2000 - 5001 us, far over 1000.
    let v = judge(&attempt);
    assert_eq!(v["harness"]["send_lag_harness_ms"]["max"], 2.0);
    // Blocked until 1000 us before the late start: not "< 1000".
    attempt.sessions[0].frames[48].1 = late - 1_000;
    let v = judge(&attempt);
    assert_eq!(v["harness"]["send_lag_harness_ms"]["max"], 2.0);
    attempt.sessions[0].frames[48].1 = late - 999;
    let v = judge(&attempt);
    assert_eq!(v["harness"]["send_lag_harness_ms"]["max"], 0.0);
    assert_eq!(v["harness"]["send_lag_gateway_ms"]["max"], 2.0);
}

/// Session 0's send of frame 100 blocks for 600 ms; the 30 ticks that came
/// due meanwhile then fire back to back, 5 us after the previous send
/// returned, each taking 50 us.
fn catchup_burst(blocked_for: u32) -> Attempt {
    let mut attempt = honest();
    let start = attempt.sched(0, 100) as u32;
    let frames = &mut attempt.sessions[0].frames;
    frames[99] = (start, start + blocked_for, 1);
    let mut done = start + 600_000;
    for frame in &mut frames[100..130] {
        *frame = (done + 5, done + 55, 1);
        done += 55;
    }
    attempt
}

#[test]
fn a_catch_up_burst_after_a_blocked_send_is_gateway_attributed_as_a_whole() {
    // §7.1 chain rule: frame 101 follows a blocked send, and each of
    // 102..=130 follows a gateway-attributed frame within 1000 us.
    let v = judge(&catchup_burst(600_000));
    assert_eq!(v["verdict"], "PASS", "{}", v["reasons"]);
    assert_eq!(codes(&v), ["witness_missing"]);
    for q in ["p50", "p99", "p999", "max"] {
        assert_eq!(v["harness"]["send_lag_harness_ms"][q], 0.0, "{q}");
    }
    assert_eq!(v["harness"]["late_frames_over_1ms"], 0);
    // Frame 101 was due 20 ms after frame 100 and started 600.005 ms after it.
    assert_eq!(v["harness"]["send_lag_gateway_ms"]["max"], 580.005);
    // Frame 115 (the 15th of 30 lags, ascending): 600 005 + 55 * 15 - 20 000 * 16.
    assert_eq!(v["harness"]["send_lag_gateway_ms"]["p50"], 280.83);
    assert_eq!(v["harness"]["send_block_ms"]["max"], 600.0);
    assert_eq!(v["per_second"][1]["send_lag_harness_p99_ms"], 0.0);
    assert_eq!(v["counts"]["frames_answered"], 200);

    // The same burst with nothing blocked at its head is the harness's own
    // stall: frame 100 returned at once, frame 101 woke 580 ms late.
    let v = judge(&catchup_burst(50));
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["harness_lag", "witness_missing"]);
    assert_eq!(v["harness"]["send_lag_gateway_ms"]["max"], Value::Null);
    assert_eq!(v["harness"]["send_lag_harness_ms"]["max"], 580.005);
    assert_eq!(v["harness"]["late_frames_over_1ms"], 30);
}

#[test]
fn a_catch_up_chain_that_starts_before_the_window_reaches_into_it() {
    // Frame 40 (unmeasured) blocks 600 ms; the burst 41..=70 crosses
    // measure_start at frame 46. The measured part is still the gateway's.
    let mut attempt = honest();
    let start = attempt.sched(0, 40) as u32;
    let frames = &mut attempt.sessions[0].frames;
    frames[39] = (start, start + 600_000, 1);
    let mut done = start + 600_000;
    for frame in &mut frames[40..70] {
        *frame = (done + 5, done + 55, 1);
        done += 55;
    }
    // The first response would otherwise arrive before frame 45 was sent.
    attempt.sessions[0].inbound[0].recv = done + 10;
    let v = judge(&attempt);
    assert_eq!(codes(&v), ["witness_missing"], "{}", v["reasons"]);
    assert_eq!(v["harness"]["send_lag_harness_ms"]["max"], 0.0);
    // Frame 46: 600 005 + 55 * 5 - 20 000 * 6 us late.
    assert_eq!(v["harness"]["send_lag_gateway_ms"]["max"], 480.28);
}

#[test]
fn scheduled_frames_a_live_session_never_attempted_are_invalid() {
    let mut attempt = honest();
    // Session 0 ended `ok` but its last three ticks were never attempted.
    attempt.sessions[0].frames.truncate(192);
    let last = attempt.partial_json(0, 146, 192);
    attempt.replace_text(0, 3, &last);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["unattempted_frames", "witness_missing"]);
    assert_eq!(reason(&v, "unattempted_frames")["count"], 3);
}

#[test]
fn recorder_counters_must_reconcile_with_the_files() {
    let mut attempt = honest();
    attempt.frames_recorded_skew = 1;
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["counters_mismatch", "witness_missing"]);

    // inbound.bin's header count disagrees with the records present.
    let v = judge_edited(&honest(), true, |dir| {
        let path = dir.join("inbound.bin");
        let mut bytes = fs::read(&path).unwrap();
        bytes[8] += 1;
        fs::write(&path, bytes).unwrap();
    });
    assert_eq!(codes(&v), ["counters_mismatch", "witness_missing"]);

    // sessions.jsonl disagrees with frames.bin about one session.
    let v = judge_edited(&honest(), true, |dir| {
        let path = dir.join("sessions.jsonl");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(
            &path,
            text.replacen("\"frames_attempted\":195", "\"frames_attempted\":194", 1),
        )
        .unwrap();
    });
    assert_eq!(codes(&v), ["counters_mismatch", "witness_missing"]);
    assert_eq!(v["verdict"], "INVALID");
}

// ---- Witness ----

#[test]
fn a_partial_with_no_ledger_record_is_witness_unmatched() {
    // The gateway answered 46..=95 of session 0 without calling inference.
    let mut attempt = witnessed();
    let target = attempt.ledger_record(0, 46, 95, 1_000_000).fingerprint;
    attempt.ledgers.as_mut().unwrap()[0]
        .records
        .retain(|r| r.fingerprint != target);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["witness_unmatched"]);
    assert_eq!(reason(&v, "witness_unmatched")["count"], 1);
    assert_eq!(v["witness"]["requests"], 7);
    assert_eq!(v["witness"]["matched_partials"], 3);
    assert_eq!(v["witness"]["unmatched_partials"], 1);
    assert_eq!(v["publication_eligible"], true);

    // An unmeasured partial (1..=45) without a record is not a failure.
    let mut attempt = witnessed();
    let target = attempt.ledger_record(0, 1, 45, 1_000_000).fingerprint;
    attempt.ledgers.as_mut().unwrap()[0]
        .records
        .retain(|r| r.fingerprint != target);
    assert_eq!(judge(&attempt)["verdict"], "PASS");
}

#[test]
fn a_ledger_record_that_finished_after_the_response_does_not_match() {
    let recv = honest().sched(0, 95) + 100_000;
    let target = honest().ledger_record(0, 46, 95, recv);
    let tweak = |edit: fn(&mut ledger::Record)| {
        let mut attempt = witnessed();
        let record = attempt.ledgers.as_mut().unwrap()[0]
            .records
            .iter_mut()
            .find(|r| r.fingerprint == target.fingerprint)
            .unwrap();
        edit(record);
        judge(&attempt)
    };
    // Done exactly at the receive time (after clock conversion) matches.
    let v = tweak(|r| r.d_done_us = 90_000);
    assert_eq!(codes(&v), Vec::<&str>::new());
    // `witness_clock_skew`: stamped done 40 us after the receive time, as two
    // processes reading one clock do. Inside clock_tolerance_us (1000).
    let v = tweak(|r| r.d_done_us = 90_040);
    assert_eq!(v["verdict"], "PASS");
    assert_eq!(codes(&v), Vec::<&str>::new());
    assert_eq!(v["witness"]["matched_partials"], 4);
    // The tolerance is exact: 1000 us after still matches, 1001 does not.
    let v = tweak(|r| r.d_done_us = 91_000);
    assert_eq!(codes(&v), Vec::<&str>::new());
    let v = tweak(|r| r.d_done_us = 91_001);
    assert_eq!(codes(&v), ["witness_unmatched"]);
    // `witness_late_done`: 5 ms after, the answer preceded the inference.
    let v = tweak(|r| r.d_done_us = 95_000);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["witness_unmatched"]);
    assert_eq!(v["witness"]["unmatched_partials"], 1);
    // An abandoned or rejected request is not an answer.
    let v = tweak(|r| r.status = ledger::STATUS_ABANDONED);
    assert_eq!(codes(&v), ["witness_unmatched"]);
    assert_eq!(v["witness"]["abandoned"], 1);
    let v = tweak(|r| r.status = ledger::STATUS_REJECTED);
    assert_eq!(codes(&v), ["witness_unmatched"]);
    // A record for the right audio but another length.
    let v = tweak(|r| r.audio_bytes -= 640);
    assert_eq!(codes(&v), ["witness_unmatched"]);
    // Never reached the done stage.
    let v = tweak(|r| r.d_done_us = ledger::NOT_REACHED);
    assert_eq!(codes(&v), ["witness_unmatched"]);
}

#[test]
fn two_overlapping_requests_for_one_session_are_a_witness_overlap() {
    // The gateway hedged: a second request for the same batch 10 ms later,
    // while the first was still in flight.
    let mut attempt = witnessed();
    let recv = attempt.sched(0, 95) + 100_000;
    let mut hedge = attempt.ledger_record(0, 46, 95, recv);
    hedge.arrive_us += 10_000;
    attempt.ledgers.as_mut().unwrap()[0].records.push(hedge);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["witness_overlap"]);
    assert_eq!(reason(&v, "witness_overlap")["count"], 1);
    assert_eq!(v["witness"]["overlapping_pairs"], 1);
    assert_eq!(v["witness"]["requests"], 9);
    assert_eq!(v["witness"]["unmatched_partials"], 0);

    // The next batch's request arriving exactly when this one finished is
    // back-to-back; up to overlap_tolerance_us (5000) earlier is clock
    // noise; one microsecond more is an overlap.
    for (early_us, expected) in [(0_u64, 0_u64), (5_000, 0), (5_001, 1)] {
        let mut attempt = witnessed();
        let first = attempt.ledger_record(0, 46, 95, recv);
        let next = attempt.ledger_record(0, 96, 145, recv);
        let records = &mut attempt.ledgers.as_mut().unwrap()[0].records;
        let record = records
            .iter_mut()
            .find(|r| r.fingerprint == next.fingerprint)
            .unwrap();
        record.arrive_us = first.arrive_us + u64::from(first.d_done_us) - early_us;
        let v = judge(&attempt);
        assert_eq!(v["witness"]["overlapping_pairs"], expected, "{early_us}");
    }
}

#[test]
fn overlap_is_per_session_and_spans_replicas_with_different_epochs() {
    // Sessions 0 and 1 are in flight together all the time: not a violation.
    let attempt = witnessed();
    assert_eq!(judge(&attempt)["witness"]["overlapping_pairs"], 0);

    // The hedged request went to a second replica whose ledger epoch is
    // 2 s later; converted to the shared clock it still overlaps.
    let mut attempt = witnessed();
    let recv = attempt.sched(0, 95) + 100_000;
    let mut hedge = attempt.ledger_record(0, 46, 95, recv);
    let first_epoch = attempt.ledgers.as_ref().unwrap()[0].epoch_ns;
    hedge.arrive_us = hedge.arrive_us + 10_000 - 2_000_000;
    let mut second = attempt.ledgers.as_ref().unwrap()[0].clone();
    second.epoch_ns = first_epoch + 2_000_000_000;
    second.records = vec![hedge];
    attempt.ledgers.as_mut().unwrap().push(second);
    let v = judge(&attempt);
    assert_eq!(codes(&v), ["witness_overlap"]);
    assert_eq!(v["witness"]["requests"], 9);
}

#[test]
fn ledger_records_matching_no_response_are_counted_but_do_not_fail() {
    let mut attempt = witnessed();
    let mut stray = attempt.ledger_record(0, 46, 95, 2_000_000);
    stray.fingerprint ^= 0xDEAD_BEEF;
    attempt.ledgers.as_mut().unwrap()[0].records.push(stray);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "PASS");
    assert_eq!(v["witness"]["requests"], 9);
    assert_eq!(v["witness"]["matched_partials"], 4);
}

#[test]
fn ok_ledger_records_matching_no_response_are_reported_as_unmatched_requests() {
    let mut attempt = witnessed();
    // Three requests for audio no response claims, well apart in time.
    for (index, (oldest, newest)) in [(1, 10), (11, 20), (21, 30)].into_iter().enumerate() {
        let stray = attempt.ledger_record(0, oldest, newest, 500_000 + index as u64 * 200_000);
        attempt.ledgers.as_mut().unwrap()[0].records.push(stray);
    }
    // An abandoned stray is not an ok record.
    let mut abandoned = attempt.ledger_record(1, 1, 10, 500_000);
    abandoned.status = ledger::STATUS_ABANDONED;
    attempt.ledgers.as_mut().unwrap()[0].records.push(abandoned);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "PASS");
    assert!(codes(&v).is_empty(), "{}", v["reasons"]);
    assert_eq!(v["publication_eligible"], true);
    assert_eq!(v["witness"]["requests"], 12);
    assert_eq!(v["witness"]["unmatched_requests"], 3);
    assert_eq!(v["witness"]["matched_partials"], 4);
    assert_eq!(v["witness"]["overlapping_pairs"], 0);

    assert_eq!(judge(&witnessed())["witness"]["unmatched_requests"], 0);
    // Without a ledger there is nothing to count.
    assert_eq!(
        judge(&honest())["witness"]["unmatched_requests"],
        Value::Null
    );
}

#[test]
fn a_ledger_overflow_is_invalid() {
    let mut attempt = witnessed();
    attempt.ledgers.as_mut().unwrap()[0].overflow = 3;
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["ledger_overflow"]);
    assert_eq!(reason(&v, "ledger_overflow")["count"], 3);
    assert_eq!(v["witness"]["overflow"], 3);
    assert_eq!(v["publication_eligible"], false);
}

#[test]
fn foreign_pods_are_a_note_that_blocks_publication_only() {
    let mut attempt = witnessed();
    attempt.foreign_pods = vec!["default/backup-job", "media/plex"];
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "PASS");
    assert_eq!(codes(&v), ["foreign_workload"]);
    assert_eq!(reason(&v, "foreign_workload")["class"], "note");
    assert_eq!(reason(&v, "foreign_workload")["count"], 2);
    assert_eq!(v["publication_eligible"], false);
}

// ---- Gates and edges ----

#[test]
fn zero_admitted_sessions_fail_without_latency_data() {
    let mut attempt = honest();
    for session in &mut attempt.sessions {
        session.first_tick = None;
        session.outcome = "connect_error";
        session.end_us = Some(5_000);
        session.frames.clear();
        session.inbound.clear();
    }
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(
        codes(&v),
        ["gate_error_rate", "zero_responses", "witness_missing"]
    );
    assert_eq!(v["counts"]["planned_sessions"], 2);
    assert_eq!(v["counts"]["ok_sessions"], 0);
    assert_eq!(v["counts"]["admission_failures"], 2);
    assert_eq!(v["counts"]["session_failures"], 0);
    assert_eq!(v["counts"]["frames_measured"], 0);
    assert_eq!(v["counts"]["responses_measured"], 0);
    // §7.3 (slo v2.4): neither session streamed any second: 4 of 4.
    assert_eq!(v["counts"]["unserved_opportunities"], 4);
    assert_eq!(second_errors(&v), [2, 2]);
    assert_eq!(gate(&v, "error_rate")["value"], 1.0);
    let newest = gate(&v, "newest_p50_ms");
    assert_eq!(newest["value"], Value::Null);
    assert_eq!(newest["pass"], false);
    assert_eq!(v["latency_ms"]["per_frame"]["max"], Value::Null);
}

#[test]
fn slow_responses_fail_the_latency_gates() {
    // Every response 150 ms later: newest 250 ms > 200, oldest 1230 ms > 1200.
    let mut attempt = honest();
    for session in &mut attempt.sessions {
        for message in &mut session.inbound {
            message.recv += 150_000;
        }
    }
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(
        codes(&v),
        ["gate_newest_p50", "gate_oldest_p50", "witness_missing"]
    );
    assert_eq!(gate(&v, "newest_p50_ms")["margin"], -50.0);
    assert_eq!(gate(&v, "newest_p95_ms")["pass"], true);

    // Exactly at the threshold passes.
    let mut attempt = honest();
    for session in &mut attempt.sessions {
        for message in &mut session.inbound {
            message.recv += 100_000;
        }
    }
    let v = judge(&attempt);
    assert_eq!(gate(&v, "newest_p50_ms")["value"], 200.0);
    assert_eq!(gate(&v, "newest_p50_ms")["pass"], true);
    assert_eq!(v["verdict"], "PASS");
}

#[test]
fn the_measure_window_edge_moves_by_one_microsecond() {
    // First tick 1 us early: frame 46 lands at measure_start - 1 (out) and
    // frame 146 at measure_end - 1 (in), so 146..=195 becomes measured.
    let early = Attempt::reference_at(99_999, true);
    assert_eq!(early.sched(0, 46), 999_999);
    assert_eq!(early.sched(0, 146), 2_999_999);
    assert_eq!(early.sessions[0].frames.len(), 196);
    let v = judge(&early);
    assert_eq!(v["verdict"], "PASS", "{}", v["reasons"]);
    assert_eq!(v["counts"]["frames_measured"], 200);
    assert_eq!(v["counts"]["frames_answered"], 200);
    assert_eq!(v["counts"]["responses_measured"], 6);

    // Exactly on the edge: frame 46 at measure_start (in), 146 at measure_end (out).
    let v = judge(&Attempt::reference_at(100_000, true));
    assert_eq!(v["counts"]["frames_measured"], 200);
    assert_eq!(v["counts"]["responses_measured"], 4);

    // 1 us late: 46 at measure_start + 1 (in), 146 at measure_end + 1 (out).
    let late = Attempt::reference_at(100_001, true);
    assert_eq!(late.sessions[0].frames.len(), 195);
    let v = judge(&late);
    assert_eq!(v["counts"]["frames_measured"], 200);
    assert_eq!(v["counts"]["responses_measured"], 4);

    // Dropping frame 46's coverage is lost audio only when 46 is measured.
    for (first_tick, lost) in [(99_999_u64, false), (100_000, true)] {
        let mut attempt = Attempt::reference_at(first_tick, true);
        let later = attempt.partial_json(0, 47, 95);
        attempt.replace_text(0, 1, &later);
        let v = judge(&attempt);
        assert_eq!(codes(&v).contains(&"lost_audio"), lost, "{first_tick}");
        assert!(codes(&v).contains(&"continuity_gap"));
    }
}

#[test]
fn replaying_a_directory_is_byte_identical() {
    let attempt = late_frames(false).with_honest_ledger();
    let dir = TestDir::new("replay");
    attempt.write(dir.path());
    let first = evaluate(dir.path(), &slo_path()).unwrap();
    assert_eq!(first.verdict.as_str(), "INVALID");

    // Verdicts written into the directory are not inputs.
    let verdicts = dir.path().join("verdicts");
    fs::create_dir_all(&verdicts).unwrap();
    fs::write(verdicts.join(first.default_file_name()), &first.json).unwrap();
    for _ in 0..3 {
        assert_eq!(evaluate(dir.path(), &slo_path()).unwrap().json, first.json);
    }

    // The same bytes under another path give the same verdict: no absolute
    // paths or timestamps in the output.
    let copy = TestDir::new("replay-copy");
    for entry in fs::read_dir(dir.path()).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            fs::copy(entry.path(), copy.path().join(entry.file_name())).unwrap();
        }
    }
    let second = evaluate(copy.path(), &slo_path()).unwrap();
    assert_eq!(second.json, first.json);
    // Both temp directories are named `stt-eval-<pid>-...`: the evaluator
    // version is the only place that prefix may appear, and neither
    // directory's path may appear at all.
    assert_eq!(first.json.matches("stt-eval-").count(), 1, "{}", first.json);
    assert!(
        first
            .json
            .contains(&format!(r#""version":"{EVALUATOR_VERSION}""#))
    );
    for path in [dir.path(), copy.path()] {
        assert!(!first.json.contains(path.to_str().unwrap()));
        assert!(
            !first
                .json
                .contains(path.file_name().unwrap().to_str().unwrap())
        );
    }
    assert!(first.json.ends_with("}\n"));
}

#[test]
fn many_sessions_judged_in_parallel_give_the_same_verdict_every_time() {
    // More sessions than worker threads on any machine, with findings in
    // several of them, so the merge order across threads matters.
    let mut attempt = honest();
    let template = attempt.sessions[0].clone();
    attempt.sessions = vec![template; 70];
    for session in 0..70 {
        attempt.sessions[session].inbound.clear();
        for (oldest, newest) in [(1, 45), (46, 95), (96, 145), (146, 195)] {
            let recv = attempt.sched(session, newest) + 100_000 + (session as u64 * 37) % 900;
            if session % 9 == 4 && oldest == 96 {
                attempt.push_partial(session, 97, 145, recv);
            } else {
                attempt.push_partial(session, oldest, newest, recv);
            }
        }
    }
    let attempt = attempt.with_honest_ledger();
    let dir = TestDir::new("parallel");
    attempt.write(dir.path());
    let first = evaluate(dir.path(), &slo_path()).unwrap();
    let v: Value = serde_json::from_str(&first.json).unwrap();
    assert_eq!(codes(&v), ["continuity_gap", "lost_audio"]);
    assert_eq!(reason(&v, "continuity_gap")["count"], 8);
    assert!(
        reason(&v, "continuity_gap")["detail"]
            .as_str()
            .unwrap()
            .starts_with("session 4:")
    );
    assert_eq!(v["counts"]["frames_measured"], 7_000);
    assert_eq!(v["counts"]["frames_lost"], 8);
    assert_eq!(v["witness"]["matched_partials"], 140);
    for _ in 0..5 {
        assert_eq!(evaluate(dir.path(), &slo_path()).unwrap().json, first.json);
    }
}

// ---- Hostile and corrupt input ----

fn overwrite(dir: &Path, name: &str, edit: impl FnOnce(&mut Vec<u8>)) {
    let path = dir.join(name);
    let mut bytes = fs::read(&path).unwrap();
    edit(&mut bytes);
    fs::write(&path, bytes).unwrap();
}

#[test]
fn corrupt_files_sealed_into_the_manifest_are_invalid_not_a_panic() {
    type Edit = fn(&mut Vec<u8>);
    let cases: [(&str, &str, Edit, &str); 14] = [
        (
            "frames.bin truncated",
            "frames.bin",
            |b| b.truncate(b.len() - 5),
            "counters_mismatch",
        ),
        (
            "frames.bin header only",
            "frames.bin",
            |b| b.truncate(10),
            "format_unknown",
        ),
        (
            "frames.bin bad magic",
            "frames.bin",
            |b| b[0] = b'X',
            "format_unknown",
        ),
        (
            "frames.bin count overruns",
            "frames.bin",
            |b| b[20..24].copy_from_slice(&u32::MAX.to_le_bytes()),
            "counters_mismatch",
        ),
        (
            "frames.bin session count huge",
            "frames.bin",
            |b| b[8..12].copy_from_slice(&u32::MAX.to_le_bytes()),
            "counters_mismatch",
        ),
        (
            "frames.bin trailing bytes",
            "frames.bin",
            |b| b.extend([0; 12]),
            "counters_mismatch",
        ),
        (
            "frames.bin bad status",
            "frames.bin",
            |b| b[16 + 8 + 8] = 9,
            "format_unknown",
        ),
        (
            "inbound.bin bad magic",
            "inbound.bin",
            |b| b[7] = b'9',
            "format_unknown",
        ),
        (
            "inbound.bin length overruns",
            "inbound.bin",
            |b| b[28..32].copy_from_slice(&0xFFFF_FFF0_u32.to_le_bytes()),
            "counters_mismatch",
        ),
        (
            "inbound.bin truncated",
            "inbound.bin",
            |b| b.truncate(b.len() - 3),
            "counters_mismatch",
        ),
        (
            "inbound.bin unknown opcode",
            "inbound.bin",
            |b| b[16 + 8] = 77,
            "format_unknown",
        ),
        (
            "sessions.jsonl bad line",
            "sessions.jsonl",
            |b| b.extend(b"{\"session\": oops\n"),
            "format_unknown",
        ),
        (
            "run.json not json",
            "run.json",
            |b| b.truncate(b.len() / 2),
            "format_unknown",
        ),
        (
            "run.json other format",
            "run.json",
            |b| {
                *b = String::from_utf8(b.clone())
                    .unwrap()
                    .replace("stt-artifact/1", "stt-artifact/2")
                    .into_bytes()
            },
            "format_unknown",
        ),
    ];
    for (label, file, edit, code) in cases {
        let v = judge_edited(&honest(), true, |dir| overwrite(dir, file, edit));
        assert_eq!(v["verdict"], "INVALID", "{label}");
        assert!(codes(&v).contains(&code), "{label}: {}", v["reasons"]);
        assert!(!codes(&v).contains(&"manifest_mismatch"), "{label}");
        // §7.5: contents at odds with the file's own header count are a
        // counters mismatch, not an unknown format.
        if code == "counters_mismatch" {
            assert!(!codes(&v).contains(&"format_unknown"), "{label}");
        }
    }

    let ledger_cases: [(&str, Edit, &str); 4] = [
        (
            "ledger truncated",
            |b| b.truncate(b.len() - 7),
            "counters_mismatch",
        ),
        ("ledger bad magic", |b| b[3] = 0, "format_unknown"),
        ("ledger header only", |b| b.truncate(20), "format_unknown"),
        ("ledger count wrong", |b| b[8] += 1, "counters_mismatch"),
    ];
    for (label, edit, code) in ledger_cases {
        let v = judge_edited(&witnessed(), true, |dir| {
            overwrite(dir, "ledger-0.bin", edit)
        });
        assert_eq!(v["verdict"], "INVALID", "{label}");
        assert!(codes(&v).contains(&code), "{label}: {}", v["reasons"]);
    }
}

#[test]
fn hostile_metadata_is_invalid_not_a_panic() {
    let replace = |file: &'static str, from: &'static str, to: &'static str| {
        judge_edited(&witnessed(), true, move |dir| {
            let path = dir.join(file);
            let text = fs::read_to_string(&path).unwrap();
            assert!(text.contains(from), "{file} lacks {from}");
            fs::write(&path, text.replace(from, to)).unwrap();
        })
    };
    for (file, from, to, code) in [
        // A ledger path escaping the attempt directory.
        (
            "runner.json",
            "\"ledger-0.bin\"",
            "\"../ledger-0.bin\"",
            "format_unknown",
        ),
        (
            "runner.json",
            "\"run_secret\":\"0x1\"",
            "\"run_secret\":\"12\"",
            "format_unknown",
        ),
        (
            "runner.json",
            "stt-runner/1",
            "stt-runner/9",
            "format_unknown",
        ),
        // Plan values that would overflow the schedule arithmetic.
        (
            "run.json",
            "\"measure_us\":2000000",
            "\"measure_us\":18446744073709551615",
            "format_unknown",
        ),
        (
            "run.json",
            "\"frame_interval_us\":20000",
            "\"frame_interval_us\":0",
            "format_unknown",
        ),
        (
            "run.json",
            "\"send_end_us\":4000000",
            "\"send_end_us\":4000001",
            "counters_mismatch",
        ),
        (
            "run.json",
            "\"sessions\":2",
            "\"sessions\":4000000000",
            "counters_mismatch",
        ),
        (
            "sessions.jsonl",
            "\"outcome\":\"ok\"",
            "\"outcome\":\"fine\"",
            "format_unknown",
        ),
        (
            "sessions.jsonl",
            "\"session\":1",
            "\"session\":7",
            "format_unknown",
        ),
        (
            "sessions.jsonl",
            "\"first_tick_us\":100000",
            "\"first_tick_us\":99999999999999",
            "format_unknown",
        ),
    ] {
        let v = replace(file, from, to);
        assert_eq!(v["verdict"], "INVALID", "{file} {to}");
        assert!(codes(&v).contains(&code), "{file} {to}: {}", v["reasons"]);
    }

    // A manifest that is not a manifest.
    let v = judge_edited(&honest(), false, |dir| {
        fs::write(dir.join("RUN_MANIFEST.json"), "[1, 2").unwrap();
    });
    assert_eq!(codes(&v), ["manifest_mismatch", "witness_missing"]);
    let v = judge_edited(&honest(), false, |dir| {
        overwrite(dir, "RUN_MANIFEST.json", |b| {
            *b = String::from_utf8(b.clone())
                .unwrap()
                .replace("stt-manifest/1", "stt-manifest/7")
                .into_bytes();
        });
    });
    assert_eq!(codes(&v), ["format_unknown", "witness_missing"]);
    // A manifest naming a file outside the directory.
    let v = judge_edited(&honest(), false, |dir| {
        overwrite(dir, "RUN_MANIFEST.json", |b| {
            *b = String::from_utf8(b.clone())
                .unwrap()
                .replace("\"loadgen.log\"", "\"../loadgen.log\"")
                .into_bytes();
        });
    });
    assert_eq!(codes(&v), ["manifest_mismatch", "witness_missing"]);
}

#[test]
fn hostile_frame_ranges_in_responses_do_not_panic() {
    let mut attempt = witnessed();
    let recv = attempt.sched(0, 195) + 200_000;
    for (oldest, newest) in [
        (1_u64, u64::MAX),
        (u64::MAX, u64::MAX),
        (196, 40_000),
        (u64::MAX - 1, u64::MAX),
        (0, u64::MAX),
    ] {
        let mut partial = attempt.partial_json(0, 1, 2);
        partial["oldest_frame_seq"] = json!(oldest);
        partial["newest_frame_seq"] = json!(newest);
        attempt.push_text(0, recv, &partial);
        attempt.push_text(
            0,
            recv,
            &error_json(1, 1).as_object().map_or(Value::Null, |o| {
                let mut o = o.clone();
                o.insert("oldest_frame_seq".to_string(), json!(oldest));
                o.insert("newest_frame_seq".to_string(), json!(newest));
                Value::Object(o)
            }),
        );
    }
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert!(codes(&v).contains(&"unsent_frame"));
    assert!(codes(&v).contains(&"invalid_partial"));
    assert!(codes(&v).contains(&"malformed_message"));
    assert!(!codes(&v).contains(&"format_unknown"), "{}", v["reasons"]);
}

/// Re-seal after damage, like [`reseal`], but tolerant of a damaged manifest:
/// one that no longer parses, or lists a file that is not there, is left as
/// it is for the judge to reject.
fn reseal_damaged(dir: &Path) {
    for name in ["LOADGEN_MANIFEST.json", "RUN_MANIFEST.json"] {
        let Ok(mut manifest) =
            serde_json::from_slice::<Value>(&fs::read(dir.join(name)).unwrap_or_default())
        else {
            continue;
        };
        let Some(files) = manifest.get_mut("files").and_then(Value::as_object_mut) else {
            continue;
        };
        for (file, entry) in files {
            if let (Ok(bytes), Some(entry)) = (fs::read(dir.join(file)), entry.as_object_mut()) {
                entry.insert("bytes".to_string(), json!(bytes.len()));
                entry.insert(
                    "sha256".to_string(),
                    json!(super::sha256::hex_digest(&bytes)),
                );
            }
        }
        fs::write(dir.join(name), manifest.to_string()).unwrap();
    }
}

/// What a verdict says happened, as opposed to how long things took: the
/// counts, the reasons, eligibility, which gates passed and the witness
/// counters that are judged.
fn story(v: &Value) -> Value {
    let witness = &v["witness"];
    json!({
        "verdict": v["verdict"],
        "publication_eligible": v["publication_eligible"],
        "reasons": v["reasons"],
        "counts": v["counts"],
        "gates_passed": v["gates"].as_array().unwrap().iter()
            .map(|g| json!([g["name"], g["pass"]])).collect::<Vec<_>>(),
        "witness": [
            &witness["present"], &witness["requests"], &witness["abandoned"],
            &witness["matched_partials"], &witness["unmatched_partials"],
            &witness["overlapping_pairs"], &witness["overflow"],
        ],
    })
}

#[test]
fn resealed_random_damage_never_panics_and_never_passes_with_another_story() {
    // Deterministic pseudo-random truncations and byte flips of one file of
    // an honest, witnessed, publication-eligible PASS. The manifests are
    // re-sealed after every damage, so the damage reaches the parsers and
    // the judge has only the content to go by.
    //
    // A PASS is then acceptable only when the damaged bytes were
    // semantically irrelevant: the verdict is the pristine one byte for byte
    // (bar the manifest digest), or it differs only in timing statistics,
    // i.e. the damage moved a recorded time to another value inside every
    // gate and the story is unchanged. The cases this cannot tell apart from
    // a real run stay accepted; the four ways the first search (20 000
    // rounds) found to pass with impossible evidence are INVALID since the
    // §7.7 internal-consistency rule and have their own tests below.
    let attempt = witnessed();
    let files = [
        "run.json",
        "sessions.jsonl",
        "frames.bin",
        "inbound.bin",
        "runner.json",
        "ledger-0.bin",
        "LOADGEN_MANIFEST.json",
    ];
    let mut state = 0x1234_5678_9ABC_DEF0_u64;
    let mut next = move || {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        stt_stub::mix64(state)
    };
    let dir = TestDir::new("fuzz");
    attempt.write(dir.path());
    let pristine: Vec<Vec<u8>> = files
        .iter()
        .map(|f| fs::read(dir.path().join(f)).unwrap())
        .collect();
    let without_digest = |json: &str| {
        let mut v: Value = serde_json::from_str(json).unwrap();
        v["inputs"] = Value::Null;
        v
    };
    let base = without_digest(&evaluate(dir.path(), &slo_path()).unwrap().json);
    assert_eq!(base["verdict"], "PASS");
    assert_eq!(base["publication_eligible"], true);

    let (mut passed_identical, mut passed_retimed, mut rejected) = (0, 0, 0);
    // `STT_DAMAGE_ROUNDS=20000` runs the long search this test came from.
    let rounds: usize = std::env::var("STT_DAMAGE_ROUNDS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(420);
    let mut retimed_sections = std::collections::BTreeMap::<String, u64>::new();
    for round in 0..rounds {
        let which = round % files.len();
        let mut bytes = pristine[which].clone();
        if round % 3 == 0 {
            bytes.truncate(next() as usize % bytes.len());
        } else {
            for _ in 0..=(round % 4) {
                let at = next() as usize % bytes.len();
                bytes[at] = next() as u8;
            }
        }
        fs::write(dir.path().join(files[which]), &bytes).unwrap();
        reseal_damaged(dir.path());
        let evaluation = evaluate(dir.path(), &slo_path()).unwrap();
        let v = without_digest(&evaluation.json);
        match evaluation.verdict.as_str() {
            "PASS" if v == base => passed_identical += 1,
            "PASS" => {
                assert_eq!(
                    story(&v),
                    story(&base),
                    "round {round}: damage to {} passes with another story",
                    files[which]
                );
                passed_retimed += 1;
                let changed: Vec<&str> = ["gates", "latency_ms", "harness", "per_second"]
                    .into_iter()
                    .chain(["experience", "witness"])
                    .filter(|k| v[k] != base[k])
                    .collect();
                *retimed_sections
                    .entry(format!("{} {changed:?}", files[which]))
                    .or_default() += 1;
            }
            "FAIL" | "INVALID" => rejected += 1,
            other => panic!("round {round}: verdict {other}"),
        }
        fs::write(dir.path().join(files[which]), &pristine[which]).unwrap();
        reseal_damaged(dir.path());
    }
    // The run is not vacuous in any direction.
    eprintln!(
        "DAMAGE rounds {rounds}: rejected {rejected}, PASS identical {passed_identical}, \
         PASS with other timings {passed_retimed} {retimed_sections:#?}"
    );
    assert!(rejected * 10 > rounds * 7, "{rejected}");
    assert!(passed_identical > 0 && passed_retimed > 0);
    assert_eq!(
        without_digest(&evaluate(dir.path(), &slo_path()).unwrap().json),
        base
    );
}

/// `witnessed()` with one text replacement in a file, re-sealed.
fn replaced(file: &'static str, from: &'static str, to: &'static str) -> Value {
    judge_edited(&witnessed(), true, move |dir| {
        let path = dir.join(file);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "{file} lacks {from}");
        fs::write(&path, text.replace(from, to)).unwrap();
    })
}

fn only_counters_mismatch(v: &Value, times: u64, detail: &str) {
    assert_eq!(v["verdict"], "INVALID", "{}", v["reasons"]);
    assert_eq!(codes(v), ["counters_mismatch"], "{}", v["reasons"]);
    let reason = reason(v, "counters_mismatch");
    assert_eq!(reason["count"], times, "{reason}");
    assert!(
        reason["detail"].as_str().unwrap().contains(detail),
        "{reason} lacks {detail}"
    );
}

#[test]
fn an_interrupted_run_is_loadgen_incomplete_with_a_known_outcome() {
    // What the recorder writes when a signal stops it: every session ends
    // `interrupted`, run.json says completed false, no LOADGEN_MANIFEST.
    let mut attempt = witnessed();
    for session in &mut attempt.sessions {
        session.outcome = "interrupted";
        session.end_us = Some(2_500_000);
        session.frames.truncate(120);
        session.inbound.truncate(2);
    }
    let v = judge_edited(&attempt, false, |dir| {
        let path = dir.join("run.json");
        let mut run: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        run["completed"] = json!(false);
        run["limits"] = json!({"inbound_max_messages": 1000, "inbound_max_payload_bytes": 65536});
        run["epoch"]["read_uncertainty_ns"] = json!(120);
        fs::write(&path, serde_json::to_vec(&run).unwrap()).unwrap();
        fs::remove_file(dir.join("LOADGEN_MANIFEST.json")).unwrap();
        // The runner seals what exists.
        let path = dir.join("RUN_MANIFEST.json");
        let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        manifest["files"]
            .as_object_mut()
            .unwrap()
            .remove("LOADGEN_MANIFEST.json");
        fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        reseal_damaged(dir);
    });
    assert_eq!(v["verdict"], "INVALID", "{}", v["reasons"]);
    // No format_unknown: `interrupted` is a known outcome (a failed session).
    assert_eq!(codes(&v), ["gate_error_rate", "loadgen_incomplete"]);
    assert_eq!(v["counts"]["session_failures"], 2);
    // §7.3 (slo v2.4): both stopped at 2.5 s, inside second 1: 2 of 4.
    assert_eq!(v["counts"]["unserved_opportunities"], 2);
    assert_eq!(second_errors(&v), [0, 2]);
    assert_eq!(gate(&v, "error_rate")["value"], 0.5);
    assert_eq!(v["counts"]["frames_unoffered"], 100);
    assert_eq!(v["counts"]["frames_lost"], 0);
}

// §7.7 "internal consistency of recorder evidence". The first four cases are
// the resealed damage that 20 000 rounds found passing on 2026-12-15.

#[test]
fn runner_json_with_a_missing_or_unknown_key_is_invalid() {
    // A misspelt `ledgers` or `inference` used to drop the witness silently.
    let v = replaced("runner.json", "\"ledgers\":", "\"medgers\":");
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["counters_mismatch", "witness_missing"]);
    let detail = reason(&v, "counters_mismatch")["detail"].as_str().unwrap();
    assert!(detail.contains("missing inference.ledgers"), "{detail}");
    assert!(detail.contains("unknown inference.medgers"), "{detail}");
    let v = replaced("runner.json", "\"inference\":", "\"6nference\":");
    assert_eq!(codes(&v), ["counters_mismatch", "witness_missing"]);

    // Keys the judge never reads are required all the same, at both levels.
    for (from, to, detail) in [
        ("\"label\":", "\"lapel\":", "missing label, unknown lapel"),
        ("\"shape\":", "\"shaped\":", "missing shape, unknown shaped"),
        (
            "\"cpu_limit\":",
            "\"cpu\":",
            "missing gateway.cpu_limit, unknown gateway.cpu",
        ),
        (
            "\"name\":",
            "\"nome\":",
            "missing node.name, unknown node.nome",
        ),
        (
            "\"replicas\":",
            "\"copies\":",
            "missing inference.replicas, unknown inference.copies",
        ),
    ] {
        only_counters_mismatch(&replaced("runner.json", from, to), 1, detail);
    }
    // An extra key, top level or nested.
    only_counters_mismatch(
        &replaced("runner.json", "\"label\":", "\"extra\":1,\"label\":"),
        1,
        "unknown extra",
    );
    only_counters_mismatch(
        &replaced(
            "runner.json",
            "\"exit_code\":",
            "\"signal\":9,\"exit_code\":",
        ),
        1,
        "unknown loadgen.signal",
    );
    // `local` is what scripts/bench/local_attempt.py adds: an opaque object.
    let v = replaced(
        "runner.json",
        "\"label\":",
        "\"local\":{\"gateway_command\":[\"x\"],\"anything\":{\"at\":\"all\"}},\"label\":",
    );
    assert_eq!(v["verdict"], "PASS", "{}", v["reasons"]);
    assert_eq!(v["publication_eligible"], true);
    assert_eq!(v["witness"]["matched_partials"], 4);
    // ...but only at the top level.
    only_counters_mismatch(
        &replaced("runner.json", "\"name\":", "\"local\":{},\"name\":"),
        1,
        "unknown node.local",
    );
}

#[test]
fn a_first_tick_after_the_frames_it_scheduled_is_invalid() {
    // Moved 60 ms later, every frame was "sent" 60 ms before its schedule
    // and every latency read 60 ms better.
    let v = replaced(
        "sessions.jsonl",
        "\"first_tick_us\":100000",
        "\"first_tick_us\":160000",
    );
    only_counters_mismatch(&v, 2, "before its scheduled time");
    // To the microsecond, and one session at a time.
    let mut attempt = witnessed();
    attempt.sessions[1].first_tick = Some(100_001);
    only_counters_mismatch(
        &judge(&attempt),
        1,
        "session 1 frame 1: attempted at 100000 us",
    );
    // The anchor is a bound, not an equality: real timers fire late. Every
    // frame of session 0 attempted 700 us after its tick is consistent.
    let mut attempt = witnessed();
    for frame in &mut attempt.sessions[0].frames {
        frame.0 += 700;
        frame.1 += 700;
    }
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "PASS", "{}", v["reasons"]);
    assert_eq!(v["harness"]["send_lag_harness_ms"]["max"], 0.7);
}

#[test]
fn frame_records_no_recorder_can_write_are_invalid() {
    // The found case: session 0 frame 100 starts 2516 s late and "returns"
    // before it started. Three things are wrong with it.
    let v = judge_edited(&witnessed(), true, |dir| {
        overwrite(dir, "frames.bin", |b| b[16 + 8 + 99 * 12 + 3] = 0x96);
    });
    only_counters_mismatch(&v, 3, "session 0 frame 100: send returned at");

    // Each on its own. A send that returns before it starts:
    let mut attempt = witnessed();
    attempt.sessions[0].frames[99].1 = attempt.sessions[0].frames[99].0 - 1;
    only_counters_mismatch(&judge(&attempt), 1, "before it started");
    let mut attempt = witnessed();
    attempt.sessions[0].frames[99].1 = attempt.sessions[0].frames[99].0;
    assert_eq!(judge(&attempt)["verdict"], "PASS");

    // Attempts out of order: frame 100 attempted 1 us after frame 101.
    let mut attempt = witnessed();
    let next = attempt.sessions[0].frames[100].0;
    attempt.sessions[0].frames[99].0 = next + 1;
    attempt.sessions[0].frames[99].1 = next + 51;
    only_counters_mismatch(&judge(&attempt), 1, "frame 101: attempted before frame 100");
    // Equal attempt times are a catch-up burst, not disorder.
    let mut attempt = witnessed();
    attempt.sessions[0].frames[99].0 = next;
    attempt.sessions[0].frames[99].1 = next + 50;
    assert_eq!(codes(&judge(&attempt)), Vec::<&str>::new());

    // An attempt after send_end + drain (4.0 s + 1.0 s): the last frame.
    let late = |attempt_us: u32| {
        let mut attempt = witnessed();
        // Its answer (unmeasured, received at 4.08 s) goes with it.
        attempt.sessions[1].inbound.pop();
        let frame = attempt.sessions[1].frames.last_mut().unwrap();
        frame.0 = attempt_us;
        frame.1 = attempt_us + 50;
        judge(&attempt)
    };
    only_counters_mismatch(&late(5_000_001), 1, "after send_end + drain (5000000 us)");
    assert_eq!(codes(&late(5_000_000)), Vec::<&str>::new());
}

#[test]
fn inbound_receive_times_out_of_order_or_after_the_end_are_invalid() {
    // The found case: session 0's first response stamped after its last.
    let v = judge_edited(&witnessed(), true, |dir| {
        overwrite(dir, "inbound.bin", |b| b[16 + 4 + 2] = 0x35);
    });
    assert_eq!(v["verdict"], "INVALID", "{}", v["reasons"]);
    assert!(codes(&v).contains(&"counters_mismatch"), "{}", v["reasons"]);
    let detail = reason(&v, "counters_mismatch")["detail"].as_str().unwrap();
    assert!(
        detail.contains("session 0 message 2: received at"),
        "{detail}"
    );

    // One microsecond of disorder; equal times are fine.
    let mut attempt = witnessed();
    attempt.sessions[0].inbound[2].recv = attempt.sessions[0].inbound[3].recv + 1;
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(reason(&v, "counters_mismatch")["count"], 1);
    let mut attempt = witnessed();
    attempt.sessions[0].inbound[2].recv = attempt.sessions[0].inbound[3].recv;
    assert!(!codes(&judge(&attempt)).contains(&"counters_mismatch"));

    // A message after the session's end_us. The last partial arrives at
    // 4.08 s; a session that ended at 4.08 s is consistent, at 4.079999 not.
    let mut attempt = witnessed();
    attempt.sessions[0].end_us = Some(4_080_000);
    assert_eq!(judge(&attempt)["verdict"], "PASS");
    attempt.sessions[0].end_us = Some(4_079_999);
    only_counters_mismatch(&judge(&attempt), 1, "after the session ended at 4079999 us");
}

#[test]
fn an_unreadable_slo_or_directory_is_an_error_not_a_verdict() {
    let dir = TestDir::new("usage");
    honest().write(dir.path());
    assert!(evaluate(dir.path(), &dir.path().join("no-such-slo.json")).is_err());
    assert!(evaluate(&dir.path().join("no-such-attempt"), &slo_path()).is_err());
    // An empty directory is an attempt with nothing in it: INVALID.
    let empty = TestDir::new("empty");
    let v = judge_dir(empty.path());
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["loadgen_incomplete", "manifest_missing"]);
    assert_eq!(reason(&v, "manifest_missing")["count"], 1);
    for block in ["counts", "latency_ms", "harness", "per_second"] {
        assert_eq!(v[block], Value::Null, "{block}");
    }
}

// ---- Contract §7.7: fixes from the independent reviews ----

/// Measured frames of the 10 s plan are 46..=545 (ticks at 1.0 s .. 10.98 s);
/// each session sends 595 frames.
const TEN_SECONDS: u64 = 10_000_000;

#[test]
fn sessions_starved_behind_one_giant_partial_fail_the_frame_gate() {
    // `starved_sessions`: 20 sessions, 10 s measured. 14 are honest. 6 receive
    // 1..=45 and then nothing until one correct partial for 46..=545, 100 ms
    // after frame 545: its first measured frame waited 100 + 499 x 20 =
    // 10 080 ms.
    let mut attempt = Attempt::planned(20, TEN_SECONDS);
    assert_eq!(attempt.sessions[0].frames.len(), 595);
    for session in 0..20 {
        if session % 3 == 0 && session < 18 {
            attempt.answer(session, &[(1, 45), (46, 545), (546, 595)]);
        } else {
            attempt.answer(session, &Attempt::honest_ranges(595));
        }
    }
    let v = judge(&attempt.with_honest_ledger());
    // Nothing is lost, wrong or unwitnessed, and per response all is well:
    // 140 honest measured partials and 6 giant ones, so the oldest-frame p95
    // (139th of 146) is still an honest 1080 ms.
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["gate_frame_p95"]);
    assert_eq!(reason(&v, "gate_frame_p95")["class"], "fail");
    assert_eq!(v["publication_eligible"], true);
    assert_eq!(v["counts"]["frames_measured"], 10_000);
    assert_eq!(v["counts"]["frames_answered"], 10_000);
    assert_eq!(v["counts"]["frames_lost"], 0);
    assert_eq!(v["counts"]["responses_measured"], 146);
    assert_eq!(gate(&v, "oldest_p95_ms")["value"], 1080.0);
    assert_eq!(gate(&v, "oldest_p95_ms")["pass"], true);
    // Per frame: 7000 honest frames and the first 50 of each starved session
    // (300) are at most 1080 ms; the 9500th of 10 000 is the 2200th of the
    // rest, which come six at a time from 1100 ms up in 20 ms steps: the
    // 367th step, 1080 + 367 x 20.
    assert_eq!(
        gate(&v, "frame_p95_ms"),
        &json!({"name": "frame_p95_ms", "value": 8420.0, "threshold": 1650.0,
                "margin": -6770.0, "pass": false})
    );
    assert_eq!(v["latency_ms"]["per_frame"]["max"], 10_080.0);
    // The six starved sessions are bad: each held frames past 1650 ms.
    assert_eq!(v["experience"]["bad_session_rate"], 0.3);
}

#[test]
fn a_session_holding_one_frame_past_the_frame_gate_is_bad() {
    // Session 1's 46..=95 arrives 671 ms after frame 95: frame 46 waits
    // 671 + 49 x 20 = 1651 ms > 1650. At 670 ms it waits exactly 1650.
    for (latency, bad) in [(671_000, 0.5), (670_000, 0.0)] {
        let mut attempt = honest();
        attempt.sessions[1].inbound[1].recv = (attempt.sched(1, 95) + latency) as u32;
        let v = judge_with_slo(&attempt, |slo| {
            // Keep the per-response "bad" rule out of the way.
            slo["experience"]["bad_latency_ms"] = json!(5000.0);
        });
        assert_eq!(v["experience"]["bad_session_rate"], bad, "{latency}");
    }
}

#[test]
fn a_session_that_starts_after_measure_start_is_an_admission_failure() {
    // `late_start`: session 1 ends `ok` and is honest in everything, but its
    // first tick is 0.5 s into the measured window, so it carried only 75 of
    // the 100 measured frames it was planned for.
    let late = |first_tick: u64| {
        let mut attempt = honest();
        let send_end = attempt.send_end();
        let session = &mut attempt.sessions[1];
        session.first_tick = Some(first_tick);
        session.inbound.clear();
        session.frames = (0..)
            .map(|k| first_tick + k * 20_000)
            .take_while(|sched| *sched < send_end)
            .map(|sched| (sched as u32, sched as u32 + 50, 1))
            .collect();
        let frames = attempt.sessions[1].frames.len() as u64;
        attempt.answer(1, &Attempt::honest_ranges(frames));
        attempt.with_honest_ledger()
    };
    let v = judge(&late(1_500_000));
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["gate_error_rate"]);
    assert_eq!(v["counts"]["ok_sessions"], 1);
    assert_eq!(v["counts"]["admission_failures"], 1);
    assert_eq!(v["counts"]["session_failures"], 0);
    assert_eq!(v["counts"]["frames_measured"], 175);
    assert_eq!(v["counts"]["frames_answered"], 175);
    // §7.3 (slo v2.4): second 0 = [1.0 s, 2.0 s) began before its first tick.
    assert_eq!(v["counts"]["unserved_opportunities"], 1);
    assert_eq!(second_errors(&v), [1, 0]);
    assert_eq!(gate(&v, "error_rate")["value"], 0.25);
    assert_eq!(v["experience"]["bad_session_rate"], 0.5);

    // Exactly at measure_start is in time; one microsecond later is not.
    let v = judge(&late(1_000_000));
    assert_eq!(v["verdict"], "PASS", "{}", v["reasons"]);
    assert_eq!(v["counts"]["ok_sessions"], 2);
    let v = judge(&late(1_000_001));
    assert_eq!(codes(&v), ["gate_error_rate"]);
    assert_eq!(v["counts"]["admission_failures"], 1);
}

#[test]
fn an_ok_session_that_never_started_is_an_admission_failure() {
    // `ok_never_started`: outcome `ok`, no first tick, no frames, no messages.
    let mut attempt = honest();
    let session = &mut attempt.sessions[1];
    session.first_tick = None;
    session.frames.clear();
    session.inbound.clear();
    let v = judge(&attempt.with_honest_ledger());
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["gate_error_rate"]);
    assert_eq!(v["counts"]["ok_sessions"], 1);
    assert_eq!(v["counts"]["admission_failures"], 1);
    assert_eq!(v["counts"]["frames_measured"], 100);
    // §7.3 (slo v2.4): it streamed neither second: 2 of 4.
    assert_eq!(v["counts"]["unserved_opportunities"], 2);
    assert_eq!(second_errors(&v), [1, 1]);
    assert_eq!(gate(&v, "error_rate")["value"], 0.5);
    assert_eq!(v["experience"]["bad_session_rate"], 0.5);
}

/// Session 1 is fully answered and then ended by the server at `end_us`,
/// with a Close frame carrying `code` just before (none when `code` is None).
fn closed_by_server(end_us: u64, code: Option<u16>) -> Attempt {
    let mut attempt = witnessed();
    let session = &mut attempt.sessions[1];
    session.outcome = "closed_by_server";
    session.end_us = Some(end_us);
    // Nothing is received after the session ended (§7.7 consistency).
    session.inbound.retain(|m| u64::from(m.recv) <= end_us);
    if let Some(close_code) = code {
        session.inbound.push(Inbound {
            recv: end_us as u32 - 100,
            opcode: 8,
            flags: 0,
            close_code,
            payload: b"bye".to_vec(),
        });
    }
    attempt
}

#[test]
fn a_normal_server_close_after_send_end_is_not_a_session_failure() {
    // `close_in_drain`: send_end is 4.0 s; the server closes with 1000 at 4.2 s.
    let v = judge(&closed_by_server(4_200_000, Some(1000)));
    assert_eq!(v["verdict"], "PASS", "{}", v["reasons"]);
    assert_eq!(codes(&v), Vec::<&str>::new());
    assert_eq!(v["counts"]["ok_sessions"], 2);
    assert_eq!(v["counts"]["session_failures"], 0);
    assert_eq!(gate(&v, "error_rate")["value"], 0.0);
    assert_eq!(v["experience"]["bad_session_rate"], 0.0);
    // Exactly at send_end counts as after it. (The unmeasured tail partial
    // would arrive at 4.08 s, after that end, so the server never sent it.)
    let mut attempt = witnessed();
    attempt.sessions[1].inbound.pop();
    attempt.sessions[1].outcome = "closed_by_server";
    attempt.sessions[1].end_us = Some(4_000_000);
    attempt.sessions[1].inbound.push(Inbound {
        recv: 3_999_900,
        opcode: 8,
        flags: 0,
        close_code: 1000,
        payload: Vec::new(),
    });
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "PASS", "{}", v["reasons"]);
    assert_eq!(v["counts"]["ok_sessions"], 2);

    // Any other code, no Close frame at all, or a close before send_end is
    // still a failed session.
    for (end_us, code) in [
        (4_200_000, Some(1011)),
        (4_200_000, Some(1005)),
        (4_200_000, None),
        (3_999_999, Some(1000)),
    ] {
        let v = judge(&closed_by_server(end_us, code));
        assert_eq!(v["verdict"], "FAIL", "{end_us} {code:?}");
        assert_eq!(codes(&v), ["gate_error_rate"], "{end_us} {code:?}");
        assert_eq!(v["counts"]["ok_sessions"], 1);
        assert_eq!(v["counts"]["session_failures"], 1);
        assert_eq!(v["counts"]["frames_lost"], 0);
        assert_eq!(gate(&v, "error_rate")["value"], 0.25);
        assert_eq!(v["experience"]["bad_session_rate"], 0.5);
    }
    // The rule is about server closes only: another outcome that outlived
    // send_end and saw a 1000 close is a failure.
    let mut attempt = closed_by_server(4_200_000, Some(1000));
    attempt.sessions[1].outcome = "close_grace_timeout";
    assert_eq!(codes(&judge(&attempt)), ["gate_error_rate"]);
}

#[test]
fn a_failed_session_that_outlived_send_end_loses_its_unanswered_frames() {
    // §7.5 "alive" through `end_us >= send_end`: session 0 stops answering
    // after 46..=95 and ends in a close-grace timeout at 5.0 s (send_end is
    // 4.0 s). It was there for all its audio, so 96..=145 is lost, not
    // unoffered, and its missing ticks would be unattempted frames.
    let mut attempt = witnessed();
    attempt.sessions[0].inbound.truncate(2);
    attempt.sessions[0].outcome = "close_grace_timeout";
    attempt.sessions[0].end_us = Some(5_000_000);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["gate_error_rate", "lost_audio"]);
    assert_eq!(reason(&v, "lost_audio")["count"], 50);
    assert_eq!(v["counts"]["frames_lost"], 50);
    assert_eq!(v["counts"]["frames_unoffered"], 0);
    assert_eq!(v["counts"]["session_failures"], 1);

    // Ending exactly at send_end is alive; one microsecond earlier the
    // session died with audio outstanding, which is unoffered.
    attempt.sessions[0].end_us = Some(4_000_000);
    assert_eq!(judge(&attempt)["counts"]["frames_lost"], 50);
    attempt.sessions[0].end_us = Some(3_999_999);
    let v = judge(&attempt);
    assert_eq!(codes(&v), ["gate_error_rate"]);
    assert_eq!(v["counts"]["frames_lost"], 0);
    assert_eq!(v["counts"]["frames_unoffered"], 50);

    // The same branch feeds `unattempted_frames`.
    attempt.sessions[0].end_us = Some(4_000_000);
    attempt.sessions[0].frames.truncate(190);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(reason(&v, "unattempted_frames")["count"], 5);
}

#[test]
fn inference_that_finished_before_the_audio_was_sent_does_not_match() {
    // `early_inference`: the ledger records for 96..=145 of both sessions
    // finished 2 s before frame 145 was even attempted: an answer prepared
    // from audio the gateway could not have had.
    let shifted = |arrive_before_attempt_us: i64| {
        let mut attempt = witnessed();
        for session in 0..2 {
            let attempted = attempt.sched(session, 145);
            let honest_recv = attempted + 100_000;
            let target = attempt.ledger_record(session, 96, 145, honest_recv);
            let record = attempt.ledgers.as_mut().unwrap()[0]
                .records
                .iter_mut()
                .find(|r| r.fingerprint == target.fingerprint)
                .unwrap();
            // The honest record arrives 10 ms after the attempt.
            record.arrive_us = (target.arrive_us as i64 - 10_000 - arrive_before_attempt_us) as u64;
        }
        attempt
    };
    // Arrived 2.08 s before the attempt, done (80 ms later) 2 s before it.
    let v = judge(&shifted(2_080_000));
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["witness_unmatched"]);
    assert_eq!(reason(&v, "witness_unmatched")["count"], 2);
    assert_eq!(v["witness"]["matched_partials"], 2);
    assert_eq!(v["witness"]["unmatched_partials"], 2);
    assert_eq!(v["witness"]["overlapping_pairs"], 0);
    // The bound is `arrive >= attempt - clock_tolerance_us` (1000), exactly.
    assert_eq!(codes(&judge(&shifted(0))), Vec::<&str>::new());
    assert_eq!(codes(&judge(&shifted(1_000))), Vec::<&str>::new());
    assert_eq!(codes(&judge(&shifted(1_001))), ["witness_unmatched"]);
    let v = judge_with_slo(&shifted(1_000), |slo| {
        slo["witness"]["clock_tolerance_us"] = json!(999);
    });
    assert_eq!(codes(&v), ["witness_unmatched"]);
}

#[test]
fn a_ledger_listed_twice_is_invalid() {
    // `duplicate_ledger`: every request would be counted twice and every
    // session would overlap itself.
    let v = judge_edited(&witnessed(), true, |dir| {
        let path = dir.join("runner.json");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(r#""ledgers":["ledger-0.bin"]"#));
        fs::write(
            &path,
            text.replace(
                r#""ledgers":["ledger-0.bin"]"#,
                r#""ledgers":["ledger-0.bin","ledger-0.bin"]"#,
            ),
        )
        .unwrap();
    });
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["counters_mismatch"]);
    assert_eq!(reason(&v, "counters_mismatch")["count"], 1);
    // The witness is not used at all; the recorder's evidence still is.
    assert_eq!(v["witness"]["present"], false);
    assert_eq!(v["witness"]["requests"], Value::Null);
    assert_eq!(v["experience"]["gateway_added_ms"], Value::Null);
    assert_eq!(v["counts"]["frames_answered"], 200);
}

#[test]
fn a_zero_run_secret_is_invalid() {
    // `zero_secret`: contract §8's own reference attempt (seed 0, secret 0).
    // Its numbers are unchanged, but with secret 0 the transcript is the
    // unkeyed word every gateway can compute.
    let mut attempt = Attempt::reference_keyed(100_000, false, 0, 0).with_honest_ledger();
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["gate_error_rate", "counters_mismatch"]);
    assert_eq!(reason(&v, "counters_mismatch")["count"], 1);
    assert_eq!(v["publication_eligible"], false);
    assert_eq!(v["counts"]["frames_answered"], 150);
    assert_eq!(v["counts"]["frames_errored"], 50);
    assert_eq!(gate(&v, "error_rate")["value"], 0.25);
    assert_eq!(v["witness"]["matched_partials"], 3);
    // The honest variant "must PASS" by §8; §7.7 overrides it.
    attempt = Attempt::reference_keyed(100_000, true, 0, 0).with_honest_ledger();
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["counters_mismatch"]);
    assert_eq!(v["counts"]["frames_answered"], 200);
    // Any non-zero secret is a secret.
    let attempt = Attempt::reference_keyed(100_000, true, 0, 1).with_honest_ledger();
    assert_eq!(judge(&attempt)["verdict"], "PASS");
}

#[test]
fn an_inbound_overflow_is_a_session_failure() {
    // `inbound_overflow`: the recorder ended session 1 at 2.5 s because the
    // gateway flooded it. One failed session; its unanswered audio is unoffered.
    let mut attempt = witnessed();
    let session = &mut attempt.sessions[1];
    session.outcome = "inbound_overflow";
    session.end_us = Some(2_500_000);
    session.frames.truncate(120);
    session.inbound.truncate(2);
    let v = judge(&attempt);
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["gate_error_rate"]);
    assert_eq!(v["counts"]["ok_sessions"], 1);
    assert_eq!(v["counts"]["session_failures"], 1);
    assert_eq!(v["counts"]["admission_failures"], 0);
    assert_eq!(v["counts"]["frames_lost"], 0);
    assert_eq!(v["counts"]["frames_unoffered"], 50);
    assert_eq!(v["counts"]["unserved_opportunities"], 1);
    assert_eq!(second_errors(&v), [0, 1]);
    assert_eq!(gate(&v, "error_rate")["value"], 0.25);
    assert_eq!(v["experience"]["bad_session_rate"], 0.5);
}

#[test]
fn an_interrupted_recorder_is_loadgen_incomplete() {
    // `loadgen_incomplete`: the recorder was stopped, wrote what it had with
    // "completed": false and no LOADGEN_MANIFEST.json; the runner sealed that.
    let interrupt = |dir: &Path, flag: Option<bool>, drop_manifest: bool| {
        if let Some(flag) = flag {
            let path = dir.join("run.json");
            let mut run: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            run["completed"] = json!(flag);
            fs::write(&path, run.to_string()).unwrap();
        }
        if drop_manifest {
            fs::remove_file(dir.join("LOADGEN_MANIFEST.json")).unwrap();
        }
        // Seal what is there, as the runner does.
        for name in ["LOADGEN_MANIFEST.json", "RUN_MANIFEST.json"] {
            let path = dir.join(name);
            let Ok(bytes) = fs::read(&path) else { continue };
            let mut manifest: Value = serde_json::from_slice(&bytes).unwrap();
            let files = manifest["files"].as_object_mut().unwrap();
            files.retain(|file, _| dir.join(file).is_file());
            for (file, entry) in files.iter_mut() {
                let bytes = fs::read(dir.join(file)).unwrap();
                entry["bytes"] = json!(bytes.len());
                entry["sha256"] = json!(super::sha256::hex_digest(&bytes));
            }
            fs::write(&path, manifest.to_string()).unwrap();
        }
    };
    let v = judge_edited(&witnessed(), false, |dir| interrupt(dir, Some(false), true));
    assert_eq!(v["verdict"], "INVALID");
    assert_eq!(codes(&v), ["loadgen_incomplete"]);
    assert_eq!(reason(&v, "loadgen_incomplete")["class"], "invalid");
    assert_eq!(reason(&v, "loadgen_incomplete")["count"], 2);
    assert_eq!(v["publication_eligible"], false);
    // Either sign alone is enough.
    let v = judge_edited(&witnessed(), false, |dir| {
        interrupt(dir, Some(false), false)
    });
    assert_eq!(codes(&v), ["loadgen_incomplete"]);
    assert_eq!(reason(&v, "loadgen_incomplete")["count"], 1);
    let v = judge_edited(&witnessed(), false, |dir| interrupt(dir, None, true));
    assert_eq!(codes(&v), ["loadgen_incomplete"]);
    // "completed": true, or no such key (recorders before §7.7), is complete.
    let v = judge_edited(&witnessed(), false, |dir| interrupt(dir, Some(true), false));
    assert_eq!(v["verdict"], "PASS", "{}", v["reasons"]);
    assert_eq!(judge(&witnessed())["verdict"], "PASS");
}

#[test]
fn batches_of_55_55_and_77_frames_pass_the_cadence_gate() {
    // `cadence_stretch`: the accepted limit of §7.7. A gateway that flushes
    // 55, 55, 77 frames instead of 50, 50, 50 makes 17 % fewer inference
    // calls and passes: the cadence gate has no upper bound and a 77-frame
    // batch's oldest frame waits 100 + 76 x 20 = 1620 ms <= 1650.
    let ranges = [
        (1, 55),
        (56, 110),
        (111, 187),
        (188, 242),
        (243, 297),
        (298, 374),
        (375, 429),
        (430, 484),
        (485, 561),
        (562, 595),
    ];
    let mut attempt = Attempt::planned(2, TEN_SECONDS);
    for session in 0..2 {
        attempt.answer(session, &ranges);
    }
    let v = judge(&attempt.with_honest_ledger());
    assert_eq!(v["verdict"], "PASS", "{}", v["reasons"]);
    assert_eq!(codes(&v), Vec::<&str>::new());
    assert_eq!(v["publication_eligible"], true);
    assert_eq!(v["counts"]["frames_answered"], 1000);
    // Nine measured partials per session: six of 55 frames, three of 77.
    assert_eq!(v["counts"]["responses_measured"], 18);
    assert_eq!(
        v["experience"]["frames_per_partial"],
        json!({"p50": 55, "p10": 55, "min": 55})
    );
    assert_eq!(gate(&v, "oldest_p50_ms")["value"], 1180.0);
    assert_eq!(gate(&v, "oldest_p95_ms")["value"], 1620.0);
    // Per session, 66 measured frames wait longer than a 55-frame batch can
    // make them (offsets 55..=76 in three 77-frame batches); the 26th
    // largest of 500 is offset 68: 100 + 68 x 20.
    assert_eq!(gate(&v, "frame_p95_ms")["value"], 1460.0);
    assert_eq!(v["experience"]["bad_session_rate"], 0.0);
    assert_eq!(v["witness"]["matched_partials"], 18);
}

#[test]
fn an_slo_file_with_an_unknown_key_is_rejected() {
    let dir = TestDir::new("slo-keys");
    witnessed().write(dir.path());
    let pristine: Value = serde_json::from_slice(&fs::read(slo_path()).unwrap()).unwrap();
    let try_slo = |edit: &dyn Fn(&mut Value)| {
        let mut slo = pristine.clone();
        edit(&mut slo);
        let path = dir.path().join("edited-slo.json");
        fs::write(&path, slo.to_string()).unwrap();
        evaluate(dir.path(), &path)
    };
    assert_eq!(try_slo(&|_| {}).unwrap().verdict.as_str(), "PASS");
    type Mutation<'a> = &'a dyn Fn(&mut Value);
    let rejected: [(&str, Mutation); 8] = [
        ("top level", &|slo| slo["gate"] = json!({})),
        ("gates", &|slo| slo["gates"]["newest_p59_ms"] = json!(1.0)),
        ("harness", &|slo| slo["harness"]["lag_p99_ms"] = json!(1.0)),
        ("expected", &|slo| slo["expected"]["flush_ms"] = json!(1)),
        ("cadence", &|slo| {
            slo["cadence"]["max_median_frames"] = json!(60)
        }),
        ("experience", &|slo| {
            slo["experience"]["bad_ms"] = json!(1.0)
        }),
        ("witness", &|slo| slo["witness"]["tolerance_us"] = json!(1)),
        ("comment", &|slo| slo["gates"]["_comment"] = json!("x")),
    ];
    for (label, edit) in rejected {
        let err = try_slo(edit).expect_err(label);
        assert!(err.downcast_ref::<SloError>().is_some(), "{label}: {err:#}");
        assert!(
            err.to_string().contains("unknown field"),
            "{label}: {err:#}"
        );
    }
    // A missing or unreadable SLO file is the same kind of error (exit 2).
    let err = evaluate(dir.path(), &dir.path().join("no-such-slo.json")).unwrap_err();
    assert!(err.downcast_ref::<SloError>().is_some());
    // The frame gate has a default, so an SLO file from before §7.7 still loads.
    let v = try_slo(&|slo| {
        slo["gates"].as_object_mut().unwrap().remove("frame_p95_ms");
    })
    .unwrap();
    let v: Value = serde_json::from_str(&v.json).unwrap();
    assert_eq!(gate(&v, "frame_p95_ms")["threshold"], 1650.0);
}

/// Writes a larger honest attempt for timing the release binary by hand:
/// `STT_EVAL_SCALE_DIR=/some/dir cargo test --release -p stt-loadgen
/// scale_attempt -- --ignored`, then run `stt-eval` on that directory.
#[test]
#[ignore = "writes a large attempt directory; run explicitly in --release"]
fn scale_attempt() {
    let Ok(dir) = std::env::var("STT_EVAL_SCALE_DIR") else {
        return;
    };
    let sessions: usize = std::env::var("STT_EVAL_SCALE_SESSIONS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(500);
    let mut attempt = Attempt::reference_keyed(100_000, true, 0xFEED, 0xBEEF);
    attempt.measure_us = 60_000_000;
    attempt.margin_us = 5_000_000;
    attempt.drain_us = 5_000_000;
    let send_end = attempt.send_end();
    let mut template = attempt.sessions[0].clone();
    template.inbound.clear();
    template.end_us = Some(send_end + attempt.drain_us);
    attempt.sessions = vec![template; sessions];
    for session in 0..sessions {
        let first_tick = 100_000 + (session as u64 * 7_919) % 20_000;
        let frames: Vec<_> = (0..)
            .map(|k| first_tick + k * 20_000)
            .take_while(|sched| *sched < send_end)
            .map(|sched| (sched as u32, sched as u32 + 40, 1))
            .collect();
        let count = frames.len() as u64;
        attempt.sessions[session].first_tick = Some(first_tick);
        attempt.sessions[session].frames = frames;
        let mut oldest = 1;
        while oldest <= count {
            let newest = (oldest + 49).min(count);
            let jitter = (session as u64 * 131 + oldest * 17) % 60_000;
            let recv = attempt.sched(session, newest) + 95_000 + jitter;
            attempt.push_partial(session, oldest, newest, recv);
            oldest = newest + 1;
        }
    }
    let attempt = attempt.with_honest_ledger();
    fs::create_dir_all(&dir).unwrap();
    attempt.write(Path::new(&dir));
}

// ---- §7.3 as amended for slo v2.4: errors = |E ∪ U| ----
//
// A failed session owes every whole second `k` of the window it was not
// streaming for from start to end: the second starts before `first_tick_us`
// (or there is none), or ends after `end_us`. One with no such second owes
// the last. Every number below is worked out by hand from the contract. The
// §8 plan measures [1.0 s, 3.0 s) (seconds 0 and 1); the 10 s plan measures
// [1.0 s, 11.0 s) (seconds 0..=9) with send_end at 12.0 s.

/// Two sessions on the 10 s plan; session 0 is honest, session 1 has sent
/// every tick and received nothing yet.
fn ten_second_pair() -> Attempt {
    let mut attempt = Attempt::planned(2, TEN_SECONDS);
    assert_eq!(attempt.sessions[0].frames.len(), 595);
    attempt.answer(0, &Attempt::honest_ranges(595));
    attempt
}

/// Session 1 streams honestly and dies with `outcome` at `end_us`: it sent
/// the ticks before that and received the partials that arrived before it.
fn dies_at(mut attempt: Attempt, outcome: &'static str, end_us: u64) -> Attempt {
    let total = attempt.sessions[1].frames.len() as u64;
    let session = &mut attempt.sessions[1];
    session.outcome = outcome;
    session.end_us = Some(end_us);
    session.frames.retain(|frame| u64::from(frame.0) < end_us);
    session.inbound.clear();
    let ranges: Vec<_> = Attempt::honest_ranges(total)
        .into_iter()
        .filter(|&(_, newest)| 100_000 + (newest - 1) * 20_000 + 100_000 < end_us)
        .collect();
    attempt.answer(1, &ranges);
    attempt
}

fn push_close(attempt: &mut Attempt, session: usize, recv: u32, close_code: u16) {
    attempt.sessions[session].inbound.push(Inbound {
        recv,
        opcode: 8,
        flags: 0,
        close_code,
        payload: Vec::new(),
    });
}

#[test]
fn the_contract_example_costs_two_unserved_opportunities() {
    // §7.3's example: 2 sessions, 2 s measured, 4 opportunities. Session 1 is
    // closed with 1011 at 1.5 s, 0.5 s into the window. Second 0 ends at
    // 2.0 s and second 1 at 3.0 s, both after 1.5 s: U = {(1,0), (1,1)}.
    // Rate 2/4 = 0.5; it was 0.25 when a failed session cost one error.
    let mut attempt = dies_at(honest(), "closed_by_server", 1_500_000);
    assert_eq!(attempt.sessions[1].frames.len(), 70);
    assert_eq!(attempt.sessions[1].inbound.len(), 1); // 1..=45 at 1.08 s
    push_close(&mut attempt, 1, 1_499_900, 1011);
    let v = judge(&attempt.with_honest_ledger());
    assert_eq!(v["verdict"], "FAIL");
    assert_eq!(codes(&v), ["gate_error_rate"]);
    assert_eq!(v["counts"]["session_failures"], 1);
    assert_eq!(v["counts"]["admission_failures"], 0);
    assert_eq!(v["counts"]["offered_opportunities"], 4);
    assert_eq!(v["counts"]["errored_opportunities"], 0);
    assert_eq!(v["counts"]["unserved_opportunities"], 2);
    assert_eq!(second_errors(&v), [1, 1]);
    assert_eq!(gate(&v, "error_rate")["value"], 0.5);
    // Its 100 measured frames 46..=145 were never answered: unoffered.
    assert_eq!(v["counts"]["frames_answered"], 100);
    assert_eq!(v["counts"]["frames_unoffered"], 100);
}

#[test]
fn a_session_failing_half_a_second_before_measure_end_costs_one_second() {
    // 10 s window, 20 opportunities; session 1 dies at 10.5 s. Seconds 0..=8
    // end at 2.0 .. 10.0 s, none after 10.5 s; second 9 ends at 11.0 s.
    // U = {(1,9)}: rate 1/20 = 0.05.
    let attempt = dies_at(ten_second_pair(), "ws_error", 10_500_000);
    assert_eq!(attempt.sessions[1].frames.len(), 520);
    let v = judge(&attempt.with_honest_ledger());
    assert_eq!(codes(&v), ["gate_error_rate"]);
    assert_eq!(v["counts"]["offered_opportunities"], 20);
    assert_eq!(v["counts"]["unserved_opportunities"], 1);
    assert_eq!(second_errors(&v), [0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
    assert_eq!(gate(&v, "error_rate")["value"], 0.05);
    // Its last partial is 446..=495 (10.08 s): 450 of 500 answered.
    assert_eq!(v["counts"]["frames_answered"], 950);
    assert_eq!(v["counts"]["frames_unoffered"], 50);
}

#[test]
fn a_session_failing_in_the_margin_costs_exactly_the_last_second() {
    // Session 1 dies at 3.5 s: after measure_end (3.0 s), before send_end
    // (4.0 s). Both seconds end by 3.0 s and began after its first tick, so
    // none is unserved and it owes the last one, k = 1: rate 1/4, although
    // all 200 measured frames were answered (96..=145 arrived at 3.08 s).
    let attempt = dies_at(honest(), "ws_error", 3_500_000);
    assert_eq!(attempt.sessions[1].inbound.len(), 3);
    let v = judge(&attempt.with_honest_ledger());
    assert_eq!(codes(&v), ["gate_error_rate"]);
    assert_eq!(v["counts"]["session_failures"], 1);
    assert_eq!(v["counts"]["unserved_opportunities"], 1);
    assert_eq!(second_errors(&v), [0, 1]);
    assert_eq!(gate(&v, "error_rate")["value"], 0.25);
    assert_eq!(v["counts"]["frames_answered"], 200);
    assert_eq!(v["counts"]["frames_unoffered"], 0);

    // The same at any later death, the far side of send_end included.
    for end_us in [3_000_000, 4_000_000, 4_500_000] {
        let mut attempt = dies_at(honest(), "close_grace_timeout", end_us);
        if end_us >= 4_000_000 {
            // Alive to send_end: its unmeasured tail must be answered.
            attempt.sessions[1].inbound.clear();
            attempt.answer(1, &Attempt::honest_ranges(195));
            attempt.sessions[1].end_us = Some(5_000_000);
        }
        let v = judge(&attempt.with_honest_ledger());
        assert_eq!(codes(&v), ["gate_error_rate"], "{end_us}");
        assert_eq!(v["counts"]["unserved_opportunities"], 1, "{end_us}");
        assert_eq!(second_errors(&v), [0, 1], "{end_us}");
    }
}

#[test]
fn a_never_admitted_session_costs_every_second() {
    // 10 s window; session 1 never connects. U = {(1,0) .. (1,9)}: 10 of 20.
    let mut attempt = ten_second_pair();
    let session = &mut attempt.sessions[1];
    session.first_tick = None;
    session.outcome = "connect_error";
    session.end_us = Some(5_000);
    session.frames.clear();
    let v = judge(&attempt.with_honest_ledger());
    assert_eq!(codes(&v), ["gate_error_rate"]);
    assert_eq!(v["counts"]["admission_failures"], 1);
    assert_eq!(v["counts"]["session_failures"], 0);
    assert_eq!(v["counts"]["unserved_opportunities"], 10);
    assert_eq!(second_errors(&v), [1; 10]);
    assert_eq!(gate(&v, "error_rate")["value"], 0.5);
}

/// The 10 s plan with session 1 ending `ok` but ticking first at `first_tick`.
fn starts_late(first_tick: u64) -> Attempt {
    let mut attempt = ten_second_pair();
    let send_end = attempt.send_end();
    let session = &mut attempt.sessions[1];
    session.first_tick = Some(first_tick);
    session.frames = (0..)
        .map(|k| first_tick + k * 20_000)
        .take_while(|sched| *sched < send_end)
        .map(|sched| (sched as u32, sched as u32 + 50, 1))
        .collect();
    let frames = attempt.sessions[1].frames.len() as u64;
    // 50 frames at a time from the back, so no partial is longer than 50.
    let first = frames % 50;
    let mut ranges = Vec::new();
    if first > 0 {
        ranges.push((1, first));
    }
    ranges.extend(
        (first + 1..=frames)
            .step_by(50)
            .map(|oldest| (oldest, oldest + 49)),
    );
    attempt.answer(1, &ranges);
    attempt
}

#[test]
fn a_late_start_costs_the_seconds_that_began_without_it() {
    // First tick at 3.3 s, 2.3 s into the window. Seconds 0, 1 and 2 start at
    // 1.0, 2.0 and 3.0 s, before it; second 3 starts at 4.0 s.
    // U = {(1,0), (1,1), (1,2)}: rate 3/20 = 0.15.
    let attempt = starts_late(3_300_000);
    assert_eq!(attempt.sessions[1].frames.len(), 435);
    let v = judge(&attempt.with_honest_ledger());
    assert_eq!(codes(&v), ["gate_error_rate"]);
    assert_eq!(v["counts"]["admission_failures"], 1);
    assert_eq!(v["counts"]["unserved_opportunities"], 3);
    assert_eq!(second_errors(&v), [1, 1, 1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(gate(&v, "error_rate")["value"], 0.15);
    // 385 of its frames are scheduled before 11.0 s; all are answered.
    assert_eq!(v["counts"]["frames_measured"], 885);
    assert_eq!(v["counts"]["frames_answered"], 885);

    // A first tick exactly on a second's start serves that second.
    let v = judge(&starts_late(4_000_000).with_honest_ledger());
    assert_eq!(second_errors(&v), [1, 1, 1, 0, 0, 0, 0, 0, 0, 0]);
    let v = judge(&starts_late(4_000_001).with_honest_ledger());
    assert_eq!(second_errors(&v), [1, 1, 1, 1, 0, 0, 0, 0, 0, 0]);
    assert_eq!(v["counts"]["unserved_opportunities"], 4);
}

#[test]
fn an_opportunity_both_errored_and_unserved_is_one_error() {
    // Session 1 answers 1..=45 and 46..=95, sends an error frame for
    // 96..=115 at 2.45 s and is closed with 1011 at 2.5 s.
    //   E: frames 96..=115 are scheduled 2.00 .. 2.38 s, in second 1.
    //   U: second 0 ends at 2.0 s (served), second 1 at 3.0 s (unserved).
    // E = U = {(1,1)}, so the union is one error: 1/4, not 2/4.
    let mut attempt = dies_at(honest(), "closed_by_server", 2_500_000);
    assert_eq!(attempt.sessions[1].frames.len(), 120);
    assert_eq!(attempt.sessions[1].inbound.len(), 2);
    attempt.push_text(1, 2_450_000, &error_json(96, 115));
    push_close(&mut attempt, 1, 2_499_900, 1011);
    let v = judge(&attempt);
    assert_eq!(codes(&v), ["gate_error_rate", "witness_missing"]);
    assert_eq!(v["counts"]["errored_opportunities"], 1);
    assert_eq!(v["counts"]["unserved_opportunities"], 1);
    assert_eq!(second_errors(&v), [0, 1]);
    assert_eq!(gate(&v, "error_rate")["value"], 0.25);
    assert_eq!(v["counts"]["frames_answered"], 150);
    assert_eq!(v["counts"]["frames_errored"], 20);
    // 116..=120 were sent to a session that died; 121..=145 never were.
    assert_eq!(v["counts"]["frames_unoffered"], 30);

    // An errored second the session DID serve is a second error: the error
    // frame covers 46..=95 (second 0) and the death is still at 2.5 s.
    let mut attempt = dies_at(honest(), "closed_by_server", 2_500_000);
    let recv = u64::from(attempt.sessions[1].inbound.pop().unwrap().recv);
    attempt.push_text(1, recv, &error_json(46, 95));
    let v = judge(&attempt);
    assert_eq!(v["counts"]["errored_opportunities"], 1);
    assert_eq!(v["counts"]["unserved_opportunities"], 1);
    assert_eq!(second_errors(&v), [1, 1]);
    assert_eq!(gate(&v, "error_rate")["value"], 0.5);
}

#[test]
fn a_normal_server_close_after_send_end_owes_nothing() {
    // Not a failure (§7.7), so no unserved second and no fallback second.
    for end_us in [4_000_000, 4_200_000] {
        let mut attempt = closed_by_server(end_us, Some(1000));
        // The tail 146..=195 arrives at 4.08 s; its ledger record with it.
        if end_us < 4_080_000 {
            attempt.ledgers = None;
            attempt = attempt.with_honest_ledger();
        }
        let v = judge(&attempt);
        assert_eq!(v["verdict"], "PASS", "{end_us} {}", v["reasons"]);
        assert_eq!(v["counts"]["ok_sessions"], 2);
        assert_eq!(v["counts"]["errored_opportunities"], 0);
        assert_eq!(v["counts"]["unserved_opportunities"], 0);
        assert_eq!(second_errors(&v), [0, 0]);
        assert_eq!(gate(&v, "error_rate")["value"], 0.0);
    }
    // The same close with 1011 is a failure that streamed every second: it
    // owes the last one.
    let v = judge(&closed_by_server(4_200_000, Some(1011)));
    assert_eq!(v["counts"]["unserved_opportunities"], 1);
    assert_eq!(second_errors(&v), [0, 1]);
}

#[test]
fn an_inbound_overflow_mid_window_costs_the_rest_of_the_window() {
    // 10 s window; the recorder's cap ends session 1 at 5.5 s. Seconds 0..=3
    // end at 2.0 .. 5.0 s (served); seconds 4..=9 end at 6.0 .. 11.0 s.
    // U = {(1,4) .. (1,9)}: rate 6/20 = 0.3.
    let attempt = dies_at(ten_second_pair(), "inbound_overflow", 5_500_000);
    assert_eq!(attempt.sessions[1].frames.len(), 270);
    let v = judge(&attempt.with_honest_ledger());
    assert_eq!(codes(&v), ["gate_error_rate"]);
    assert_eq!(v["counts"]["session_failures"], 1);
    assert_eq!(v["counts"]["unserved_opportunities"], 6);
    assert_eq!(second_errors(&v), [0, 0, 0, 0, 1, 1, 1, 1, 1, 1]);
    assert_eq!(gate(&v, "error_rate")["value"], 0.3);
    // Its last partial is 196..=245 (5.08 s): 200 of 500 answered.
    assert_eq!(v["counts"]["frames_answered"], 700);
    assert_eq!(v["counts"]["frames_unoffered"], 300);
}

#[test]
fn unserved_seconds_are_judged_to_the_microsecond() {
    let unserved = |attempt: Attempt| {
        let v = judge(&attempt);
        (
            v["counts"]["unserved_opportunities"].as_u64().unwrap(),
            second_errors(&v),
        )
    };
    let died = |end_us| dies_at(ten_second_pair(), "ws_error", end_us);
    // Ending exactly on the end of second 4 (6.0 s) serves it.
    assert_eq!(
        unserved(died(6_000_000)),
        (5, vec![0, 0, 0, 0, 0, 1, 1, 1, 1, 1])
    );
    assert_eq!(
        unserved(died(5_999_999)),
        (6, vec![0, 0, 0, 0, 1, 1, 1, 1, 1, 1])
    );
    // Dead before the window: every second. Dead exactly at measure_end: the
    // window was served, so the last second.
    assert_eq!(unserved(died(900_000)), (10, vec![1; 10]));
    assert_eq!(
        unserved(died(11_000_000)),
        (1, vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 1])
    );
    // Late and dead: seconds 0..=2 began without it, 7..=9 ended after it.
    let mut attempt = starts_late(3_300_000);
    let session = &mut attempt.sessions[1];
    session.outcome = "ws_error";
    session.end_us = Some(8_000_000);
    session.frames.retain(|frame| frame.0 < 8_000_000);
    session.inbound.retain(|message| message.recv < 8_000_000);
    assert_eq!(unserved(attempt), (6, vec![1, 1, 1, 0, 0, 0, 0, 1, 1, 1]));
    // A first tick after the whole window: all ten seconds, each once.
    assert_eq!(unserved(starts_late(11_500_000)), (10, vec![1; 10]));
    // A failed session with no recorded end is not shown to have streamed.
    let mut attempt = died(10_500_000);
    attempt.sessions[1].end_us = None;
    assert_eq!(unserved(attempt), (10, vec![1; 10]));
}
