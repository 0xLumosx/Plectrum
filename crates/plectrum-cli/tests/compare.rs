use plectrum_model::{
    Observation, Payload, PayloadKind, Run, Task,
    capture::{self, CaptureHealth, HealthStream},
    legacy,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

const CSV: &str = include_str!("../../plectrum-core/tests/data/trace.csv");
const RUN: &str = include_str!("../../plectrum-core/tests/data/run.json");
const CUP: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../benchmark/scenarios/arm_hand_cup_knockover"
);

struct Case(PathBuf);

impl Case {
    fn new() -> Self {
        // Mark disposable inputs and reports in the Cargo target tree.
        let dir = std::env::current_exe().unwrap().with_file_name(format!(
            "removable-compare-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let case = Self(dir);
        case.write("run.json", RUN);
        case.write("base.csv", CSV);
        case.write(
            "fixed.json",
            RUN.replace("baseline-01", "fixed-02")
                .replace("baseline", "fixed"),
        );
        case.write(
            "fixed.csv",
            CSV.replace(",,8.6", ",,0.9")
                .replace(",,8.0", ",,1.0")
                .replace(",,6.0", ",,1.1"),
        );
        case
    }

    fn write(&self, file: &str, bytes: impl AsRef<[u8]>) {
        fs::write(self.0.join(file), bytes).unwrap();
    }

    fn run(&self, args: &[&str], code: i32) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_plectrum"))
            .current_dir(&self.0)
            .arg("compare")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(code),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn json(&self, args: &[&str], code: i32) -> Value {
        serde_json::from_str(&self.run(args, code)).unwrap()
    }
}

fn near(value: &Value, target: f64) {
    assert!(
        (value.as_f64().unwrap() - target).abs() < 1e-12,
        "{value} vs {target}"
    );
}

#[test]
fn controlled_replay_improvement_and_reverse_failure_with_junit() {
    let case = Case::new();
    let args = [
        "base.csv",
        "fixed.csv",
        "--candidate-config",
        "fixed.json",
        "--fail-on",
        "regression",
    ];
    let report = case.json(&args, 0);
    assert_eq!(report["schema"], "plectrum.compare.v1");
    assert_eq!(report["tier"], "strict_replay");
    assert_eq!(report["attribution_allowed"], true);
    assert_eq!(report["pass_rate_delta_pp"], 100.);
    assert_eq!(report["common_pass_rate_delta_pp"], 100.);
    assert_eq!(report["earliest_differing_stage"], "limited");
    assert_eq!(report["new_hard_violations"], json!([]));
    assert!(!report["resolved_violations"].as_array().unwrap().is_empty());
    let pair = &report["paired_cycles"][0];
    assert_eq!(pair["transition"], "fail -> pass");
    let m = &pair["metrics"];
    for (name, base, candidate) in [
        ("max_abs_error", 8.1, 2.),
        ("closure_final_mm", 8.6, 0.9),
        ("closure_final_error_mm", 8.1, 0.4),
        ("hold_peak_to_peak_mm", 2., 0.1),
        ("approach_mae_mm", 0., 0.),
        ("release_delay", 3., 3.),
    ] {
        near(&m[name]["baseline"], base);
        near(&m[name]["candidate"], candidate);
        near(&m[name]["delta"], candidate - base);
    }
    assert!(m["closure_delay"]["baseline"].is_null());
    near(&m["closure_delay"]["candidate"], 3.);
    assert!(m["closure_delay"]["delta"].is_null());

    case.write("bad.json", RUN.replace("baseline-01", "bad<&>\\u0001"));
    let reverse = [
        "fixed.csv",
        "base.csv",
        "--baseline-config",
        "fixed.json",
        "--candidate-config",
        "bad.json",
        "--fail-on",
        "regression",
        "--junit",
        "ci.xml",
    ];
    let r = case.json(&reverse, 3);
    assert_eq!(r["paired_cycles"][0]["transition"], "pass -> fail");
    assert!(r["gate_failed"].as_bool().unwrap());
    assert!(!r["new_hard_violations"].as_array().unwrap().is_empty());
    let xml = fs::read_to_string(case.0.join("ci.xml")).unwrap();
    let doc = roxmltree::Document::parse(&xml).unwrap();
    assert_eq!(doc.root_element().attribute("failures"), Some("1"));
    assert!(
        doc.descendants()
            .any(|n| n.has_tag_name("failure") && n.text().unwrap().contains("bad<&>"))
    );
    case.run(&reverse, 1);
    assert_eq!(fs::read_to_string(case.0.join("ci.xml")).unwrap(), xml);
    case.json(
        &["fixed.csv", "base.csv", "--fail-on", "new_hard_violation"],
        3,
    );
    case.json(&["fixed.csv", "base.csv"], 0);
    let md = case.run(&["base.csv", "fixed.csv", "--format", "md"], 0);
    assert!(
        md.contains("fail -> pass")
            && md.contains("closure_final_error_mm")
            && md.contains("limited")
    );
}

#[test]
fn lossless_target_identity_no_rounding_and_no_descriptive_attribution() {
    let case = Case::new();
    case.write(
        "other.csv",
        CSV.replace("approach,30", "approach,29.9999996"),
    );
    let r = case.json(&["base.csv", "other.csv", "--fail-on", "regression"], 3);
    assert_eq!(r["tier"], "descriptive_comparison");
    assert_eq!(r["attribution_allowed"], false);
    assert_ne!(
        r["baseline"]["root_input_sha256"],
        r["candidate"]["root_input_sha256"]
    );
    assert!(
        r["incomparability_reasons"]
            .to_string()
            .contains("root_input_sha256")
    );
    assert_eq!(r["paired_cycles"], json!([]));
    assert_eq!(r["resolved_violations"], json!([]));
    assert!(r["pass_rate_delta_pp"].is_null() && r["regression"].is_null());
    let md = case.run(&["base.csv", "other.csv", "--format", "md"], 0);
    assert!(
        md.contains("Attribution unavailable")
            && !md.contains("Resolved violations")
            && !md.contains("Δ")
    );
    case.json(&["base.csv", "other.csv", "--fail-on", "inconclusive"], 3);
    case.json(
        &["base.csv", "other.csv", "--fail-on", "new_hard_violation"],
        0,
    );

    let mut cfg: Value = serde_json::from_str(RUN).unwrap();
    cfg["trial_id"] = json!("different");
    cfg["provenance"]["model_id"] = Value::Null;
    cfg["provenance"]["extra"] = json!(42);
    cfg["criteria"]["tracking_max_mm"] = json!(1.9);
    case.write("changed.json", cfg.to_string());
    let r = case.json(
        &[
            "base.csv",
            "other.csv",
            "--candidate-config",
            "changed.json",
        ],
        0,
    );
    let reasons = r["incomparability_reasons"].to_string();
    for key in [
        "trial_id",
        "criteria",
        "missing provenance.model_id",
        "provenance.extra",
        "root_input_sha256",
    ] {
        assert!(reasons.contains(key), "{reasons}");
    }
}

#[test]
fn cycle_identity_and_stage_timing_are_part_of_the_evidence() {
    let case = Case::new();
    let rows = CSV.lines().skip(1).collect::<Vec<_>>().join("\n");
    let header = CSV.lines().next().unwrap();
    let second = rows.replace("c1,", "c2,");
    case.write("two.csv", format!("{header}\n{rows}\n{second}"));
    case.write("swapped.csv", format!("{header}\n{second}\n{rows}"));
    let r = case.json(&["two.csv", "swapped.csv", "--fail-on", "regression"], 3);
    assert_eq!(
        r["baseline"]["root_input_sha256"],
        r["candidate"]["root_input_sha256"]
    );
    assert_ne!(
        r["baseline"]["cycle_input_sha256"],
        r["candidate"]["cycle_input_sha256"]
    );
    assert_eq!(r["tier"], "descriptive_comparison");
    assert!(
        r["incomparability_reasons"]
            .to_string()
            .contains("cycle c2")
    );

    case.write("delayed.csv", CSV.replace("123,command", "124,command"));
    let r = case.json(&["base.csv", "delayed.csv", "--fail-on", "regression"], 3);
    assert_eq!(r["earliest_differing_stage"], "command");
    near(
        &r["paired_cycles"][0]["metrics"]["release_delay"]["delta"],
        1.,
    );
}

#[test]
fn missing_hard_samples_never_buy_an_improvement() {
    let case = Case::new();
    // Two approach points, one of which contributes all of the error.
    let base = CSV
        .replace("20,target,closure", "20,target,approach")
        .replace("23,command,,12", "23,command,,22");
    case.write("hard.csv", &base);
    case.write("lost.csv", base.replace("c1,1,23,command,,22\n", ""));
    for policy in ["coverage_drop", "regression"] {
        let r = case.json(&["hard.csv", "lost.csv", "--fail-on", policy], 3);
        assert_eq!(r["coverage_degraded"], true);
        assert!(
            r["coverage_issues"]
                .to_string()
                .contains("command: match_rate")
        );
        let metric = &r["paired_cycles"][0]["metrics"]["approach_mae_mm"];
        near(&metric["baseline"], 5.);
        near(&metric["candidate"], 0.);
        assert!(metric["delta"].is_null());
        assert_eq!(r["resolved_violations"], json!([]));
    }

    // Whole sample gone, even the denominator shrinks.
    let trimmed = base
        .lines()
        .filter(|line| !line.starts_with("c1,1,"))
        .collect::<Vec<_>>()
        .join("\n");
    case.write("trimmed.csv", trimmed);
    let r = case.json(
        &["hard.csv", "trimmed.csv", "--fail-on", "coverage_drop"],
        3,
    );
    assert_eq!(
        r["candidate"]["coverage"]["streams"]["command"]["match_rate"],
        1.
    );
    assert_eq!(r["attribution_allowed"], false);
    assert!(r["coverage_issues"].to_string().contains("targets"));
}

#[test]
fn gate_checks_each_metric_even_if_both_cycles_pass() {
    let case = Case::new();
    let fixed = fs::read_to_string(case.0.join("fixed.csv")).unwrap();
    case.write(
        "tradeoff.csv",
        fixed
            .replace("3,command,,30", "3,command,,29.9")
            .replace("83,command,,1.1", "83,command,,1.0"),
    );
    let r = case.json(&["fixed.csv", "tradeoff.csv", "--fail-on", "regression"], 3);
    assert_eq!(r["new_hard_violations"], json!([]));
    assert_eq!(r["pass_rate_delta_pp"], 0.);
    let m = &r["paired_cycles"][0]["metrics"];
    near(&m["approach_mae_mm"]["delta"], 0.1);
    near(&m["hold_peak_to_peak_mm"]["delta"], -0.1);
}

#[test]
fn time_shift_signed_zero_and_carrier_independence() {
    let case = Case::new();
    let csv = CSV.replace("approach,30", "approach,-0.0");
    case.write("zero.csv", &csv);
    let jsonl = CSV
        .lines()
        .skip(1)
        .map(|line| {
            let v: Vec<_> = line.split(',').collect();
            json!({"cycle_id":v[0],"sample_id":v[1].parse::<u64>().unwrap(),
            "t_ms":v[2].parse::<u64>().unwrap()+10000, "stage":v[3],"phase":v[4],
            "aperture_mm": if v[4]=="approach" {0.0} else {v[5].parse::<f64>().unwrap()}})
            .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    case.write("shift.jsonl", &jsonl);
    let r = case.json(&["zero.csv", "shift.jsonl"], 0);
    assert_eq!(r["tier"], "strict_replay");
    assert!(r["earliest_differing_stage"].is_null());
    assert_eq!(
        r["baseline"]["root_input_sha256"],
        r["candidate"]["root_input_sha256"]
    );
    case.write("changed.jsonl", jsonl.replace("10040", "10041"));
    let r = case.json(&["zero.csv", "changed.jsonl"], 0);
    assert_eq!(r["tier"], "descriptive_comparison");
}

fn native_inputs() -> (Run, Vec<Observation>, CaptureHealth) {
    let (mut run, frames) = legacy::read_table(
        legacy::parse_run(RUN.as_bytes()).unwrap(),
        CSV.as_bytes(),
        legacy::Format::Csv,
    )
    .unwrap();
    run.cycle_ids.clear();
    let health = CaptureHealth {
        schema: "plectrum.capture_health.v1".into(),
        session_epoch: 1,
        finalized: true,
        unattributed_drops: 0,
        rejected_frames: 0,
        streams: run
            .streams
            .iter()
            .map(|s| HealthStream {
                stream_id: s.stream_id,
                name: s.name.clone(),
                epoch: 1,
                produced_first_seq: Some(0),
                produced_last_seq: Some(6),
                produced_count: 7,
                probe_dropped_count: 0,
                consumed_count: 7,
                persisted_count: 7,
                seq_gaps: vec![],
            })
            .collect(),
    };
    (run, frames, health)
}

#[test]
fn native_mcap_coverage_and_cross_format_replay() {
    let case = Case::new();
    let (run, frames, health) = native_inputs();
    let mut bytes = std::io::Cursor::new(Vec::new());
    capture::write_mcap(&mut bytes, &run, &frames, Some(&health)).unwrap();
    let data = bytes.into_inner();
    case.write("native.mcap", &data);
    let r = case.json(&["base.csv", "native.mcap", "--fail-on", "regression"], 0);
    assert_eq!(r["tier"], "strict_replay");
    near(
        &r["paired_cycles"][0]["metrics"]["closure_final_error_mm"]["candidate"],
        8.1,
    );
    case.write("cut.mcap", &data[..data.len() - 5]);
    let r = case.json(
        &[
            "native.mcap",
            "cut.mcap",
            "--candidate-config",
            "run.json",
            "--fail-on",
            "coverage_drop",
        ],
        3,
    );
    assert_eq!(r["candidate"]["container_truncated"], true);
    assert!(
        r["coverage_issues"]
            .to_string()
            .contains("evaluable cycles")
    );
    assert!(
        r["coverage_issues"]
            .to_string()
            .contains("container_truncated")
    );
    let mut bytes = std::io::Cursor::new(Vec::new());
    capture::write_mcap(&mut bytes, &run, &frames, None).unwrap();
    case.write("unfinished.mcap", bytes.into_inner());
    let r = case.json(
        &[
            "native.mcap",
            "unfinished.mcap",
            "--fail-on",
            "coverage_drop",
        ],
        3,
    );
    assert!(
        r["coverage_issues"]
            .to_string()
            .contains("capture_complete")
    );
}

#[test]
fn compare_errors_and_exclusive_output() {
    let case = Case::new();
    case.run(&["base.csv", "missing.csv"], 1);
    case.run(&["base.csv", "run.json"], 2);
    case.run(&["base.csv", "base.csv", "--fail-on", "bad"], 2);
    case.run(
        &["base.csv", "base.csv", "--out", "one", "--junit", "one"],
        2,
    );
    let args = ["base.csv", "fixed.csv", "--out", "result.json"];
    assert!(case.run(&args, 0).is_empty());
    let report = fs::read(case.0.join("result.json")).unwrap();
    case.run(&args, 1);
    assert_eq!(report, fs::read(case.0.join("result.json")).unwrap());
}

#[test]
fn native_tracking_gates_channels_individually_and_checks_units() {
    let case = Case::new();
    let (mut run, mut frames, health) = native_inputs();
    run.task = Task::Tracking;
    for s in &mut run.streams {
        s.payload_kind = PayloadKind::F64Vector;
        s.unit = "rad".into();
    }
    let command = run.stream("command").unwrap().stream_id;
    for o in &mut frames {
        o.phase_hint = None;
        o.payload = Payload::F64Vector(vec![0., 0.]);
    }
    let save = |file, config: &Run, frames: &[Observation]| {
        capture::write_mcap(
            fs::File::create(case.0.join(file)).unwrap(),
            config,
            frames,
            Some(&health),
        )
        .unwrap();
    };
    save("a.mcap", &run, &frames);
    let changed = frames
        .iter_mut()
        .find(|o| o.id.stream_id == command && o.id.seq == 3)
        .unwrap();
    changed.payload = Payload::F64Vector(vec![0., 0.25]);
    save("b.mcap", &run, &frames);
    let r = case.json(&["a.mcap", "b.mcap", "--fail-on", "regression"], 3);
    assert_eq!(r["paired_cycles"][0]["transition"], "pass -> pass");
    let metrics = &r["paired_cycles"][0]["metrics"];
    near(&metrics["max_abs_error[0]"]["delta"], 0.);
    near(&metrics["max_abs_error[1]"]["delta"], 0.25);
    for s in &mut run.streams {
        s.unit = "deg".into();
    }
    save("degrees.mcap", &run, &frames);
    let r = case.json(&["a.mcap", "degrees.mcap", "--fail-on", "inconclusive"], 3);
    assert_eq!(r["attribution_allowed"], false);
    assert!(
        r["incomparability_reasons"]
            .to_string()
            .contains("unit differs")
    );
}

#[test]
fn replay_requires_the_same_diagnostic_configuration() {
    let case = Case::new();
    let baseline = format!("{CUP}/baseline.mcap");
    let config = format!("{CUP}/baseline_run.json");
    let run: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    let mut rules = run["cross_chain_rules"].clone();
    rules[0]["min_margin_ns"] = json!(0);
    for (field, value) in [
        ("contact_mode", json!({"object": {}})),
        ("cross_chain_rules", rules),
        ("tip_links", json!(["finger_left_tip", "finger_right_tip"])),
        (
            "urdf_xml",
            json!(format!("{}\n", run["urdf_xml"].as_str().unwrap())),
        ),
    ] {
        let mut changed = run.clone();
        changed[field] = value;
        case.write("trial.json", changed.to_string());
        let report = case.json(
            &[
                &baseline,
                &baseline,
                "--baseline-config",
                &config,
                "--candidate-config",
                "trial.json",
                "--fail-on",
                "inconclusive",
            ],
            3,
        );
        assert_eq!(report["tier"], "descriptive_comparison");
        assert_eq!(
            report["incomparability_reasons"],
            json!([format!("{field} differs")])
        );
    }
}

#[test]
fn replay_gates_contract_changes_and_distinguishes_timing_rules() {
    let case = Case::new();
    let baseline = format!("{CUP}/baseline.mcap");
    let candidate = format!("{CUP}/candidate.mcap");
    let base = fs::read(format!("{CUP}/baseline_run.json")).unwrap();
    let run: Value = serde_json::from_slice(&base).unwrap();
    case.write("reference.json", base);
    let compare = |right: &str, config: &Value, gate| {
        case.write("trial.json", config.to_string());
        case.json(
            &[
                &baseline,
                right,
                "--baseline-config",
                "reference.json",
                "--candidate-config",
                "trial.json",
                "--fail-on",
                gate,
            ],
            3,
        )
    };
    let mut changed = run.clone();
    let limiter = changed["streams"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|s| s["name"] == "hand_limiter")
        .unwrap();
    limiter["contract"]["r_max"] = json!([1.0]);
    limiter["contract"]["bounds"] = json!([[0.0, 0.3]]);
    let report = compare(&baseline, &changed, "new_hard_violation");
    assert_eq!(report["tier"], "strict_replay");
    assert!(report["earliest_differing_stage"].is_null());
    let violations = report["new_hard_violations"].as_array().unwrap();
    for code in ["contract_overspeed", "contract_out_of_bounds"] {
        assert!(
            violations
                .iter()
                .any(|v| v["stage"] == "hand_limiter" && v["code"] == code)
        );
    }
    let mut changed = run.clone();
    let limiter = changed["streams"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|s| s["name"] == "hand_limiter")
        .unwrap();
    limiter["contract"]["r_max"] = json!([3.0]);
    let report = compare(&baseline, &changed, "regression");
    assert_eq!(report["tier"], "strict_replay");
    assert!(
        report["new_hard_violations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| {
                v["stage"] == "hand_limiter" && v["code"] == "contract_unexplained_deviation"
            })
    );

    let mut changed = run;
    let mut stricter = changed["cross_chain_rules"][0].clone();
    stricter["name"] = json!("stricter_lead");
    stricter["min_margin_ns"] = json!(30_000_000);
    changed["cross_chain_rules"]
        .as_array_mut()
        .unwrap()
        .push(stricter);
    case.write("reference.json", changed.to_string());
    for gate in ["new_hard_violation", "regression"] {
        let report = compare(&candidate, &changed, gate);
        assert_eq!(report["paired_cycles"][0]["transition"], "fail -> fail");
        let violations = report["new_hard_violations"].as_array().unwrap();
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0]["code"], "cross_chain_timing_violated");
        assert_eq!(violations[0]["rule"], "hand_closed_before_arm_lift");
    }
}
