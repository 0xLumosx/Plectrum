use plectrum_core::{Engine, Limits, analyze_mcap};
use plectrum_model::{capture::*, legacy::*, report::*, *};
use std::io::Cursor;

const CONFIG: &str = include_str!("data/run.json");
const CSV: &str = include_str!("data/trace.csv");

fn input(cfg: &str, trace: &str, format: Format) -> (Run, Vec<Observation>) {
    read_table(parse_run(cfg.as_bytes()).unwrap(), trace.as_bytes(), format).unwrap()
}
fn diagnose((run, frames): (Run, Vec<Observation>)) -> Report {
    let mut e = Engine::new(run, Limits::default(), false).unwrap();
    for f in frames {
        e.push(f).unwrap();
    }
    e.finish(None).unwrap()
}

fn health(run: &Run) -> CaptureHealth {
    CaptureHealth {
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
    }
}

fn check(r: &Report) {
    assert_eq!(
        (r.summary.pass, r.summary.fail, r.summary.inconclusive),
        (0, 1, 0)
    );
    let f = &r.findings[0];
    assert_eq!(f.code, "closure_gap_exceeded");
    assert_eq!(f.sample_id, 2);
    assert_eq!(f.evidence.association_basis, AssociationBasis::Explicit);
    assert_eq!(f.frontier.len(), 1);
    let i = &f.frontier[0];
    assert_eq!(
        (&*i.last_passing_stage, &*i.first_failing_stage),
        ("proposal", "limited")
    );
    assert!(i.unobserved_stages.is_empty());
    let delta = &f.increments[1];
    assert_eq!((&*delta.from, &*delta.to), ("proposal", "limited"));
    assert!((delta.delta_a - 7.9).abs() < 1e-9);
    assert_eq!(i.target_error, 8.1);
    assert_eq!(i.excess, 6.6);
    assert_eq!(f.persists_to_command, Some(true));
    assert!(f.root_cause.is_none());
    let m = &r.cycles[0].command;
    assert_eq!(m.hold_peak_to_peak_mm, Some(2.));
    assert_eq!(m.hold_drift_mm, Some(-2.));
    assert_eq!(m.unexpected_openings, 0);
    assert!(!m.closed_observed);
    assert_eq!(m.release_final_mm, Some(23.));
    let d = m.release_delay.as_ref().unwrap();
    assert_eq!(d.delta_ms, 3.);
    assert_eq!(d.output_interval_ns, Some(20_000_000));
    assert!(r.cycles[0].feedback.is_empty());
    assert_eq!(r.coverage.input_rows, 28);
    assert_eq!(r.coverage.streams["limited"].matched, 7);
}

#[test]
fn three_carriers_preserve_the_hand_calculation() {
    let csv = diagnose(input(CONFIG, CSV, Format::Csv));
    check(&csv);
    assert_eq!(csv.findings[0].source_rows, [10, 11, 12, 13]);
    let jsonl=CSV.lines().skip(1).map(|line|{
        let v:Vec<_>=line.split(',').collect();
        serde_json::json!({"cycle_id":v[0],"sample_id":v[1].parse::<u64>().unwrap(),"t_ms":v[2].parse::<f64>().unwrap(),
            "stage":v[3],"phase":v[4],"aperture_mm":v[5].parse::<f64>().unwrap()}).to_string()
    }).collect::<Vec<_>>().join("\n");
    let json = diagnose(input(CONFIG, &jsonl, Format::Jsonl));
    check(&json);
    assert_eq!(json.findings[0].source_rows, [9, 10, 11, 12]);
    let (mut run, frames) = input(CONFIG, CSV, Format::Csv);
    // Exercise native event-time windows, without the legacy cycle-group shortcut.
    run.cycle_ids.clear();
    let mut bytes = Cursor::new(Vec::new());
    write_mcap(&mut bytes, &run, &frames, Some(&health(&run))).unwrap();
    let mcap = analyze_mcap(bytes.get_ref().as_slice(), None, false).unwrap();
    check(&mcap);
    assert_eq!(mcap.capture_complete, Some(true));
    for other in [&json, &mcap] {
        assert_eq!(other.summary, csv.summary);
        assert_eq!(other.cycles, csv.cycles);
        let findings = |r: &Report| {
            let mut v = serde_json::to_value(&r.findings).unwrap();
            for f in v.as_array_mut().unwrap() {
                f.as_object_mut().unwrap().remove("source_rows");
            }
            v
        };
        assert_eq!(findings(other), findings(&csv));
    }
}

#[test]
fn legacy_shared_clock_override_requires_consistent_capture_metadata() {
    let (legacy, frames) = input(CONFIG, CSV, Format::Csv);
    let mut recorded = legacy.clone();
    recorded.clocks[0].clock_domain = "host_monotonic".into();
    recorded.clocks[0].ref_domain = "host_monotonic".into();
    for stream in &mut recorded.streams {
        stream.clock_domain = "host_monotonic".into();
    }
    let analyze = |run: &Run| {
        let mut bytes = Cursor::new(Vec::new());
        write_mcap(&mut bytes, run, &frames, Some(&health(run))).unwrap();
        analyze_mcap(bytes.get_ref().as_slice(), Some(legacy.clone()), false)
    };
    let report = analyze(&recorded).unwrap();
    assert_eq!(report.clocks[0].clock_domain, "host_monotonic");
    check(&report);

    for key in ["role", "unit", "frame", "clock_domain"] {
        let mut changed = recorded.clone();
        let command = &mut changed.streams[3];
        match key {
            "role" => command.role = Role::Feedback,
            "unit" => command.unit = "rad".into(),
            "frame" => command.frame = "other".into(),
            "clock_domain" => command.clock_domain = "other".into(),
            _ => unreachable!(),
        }
        assert!(
            analyze(&changed)
                .unwrap_err()
                .to_string()
                .contains("command channel metadata differs from run_config"),
            "{key}"
        );
    }
    recorded.clocks.push(ClockDomain {
        clock_domain_id: 7,
        clock_domain: "other".into(),
        ref_domain: "other".into(),
        offset_ns: 0,
        uncertainty_ns: 0,
        t_sample_ns: 1,
    });
    assert!(
        analyze(&recorded)
            .unwrap_err()
            .to_string()
            .contains("expected a single shared clock domain")
    );
    recorded.streams[3].clock_domain_id = 7;
    recorded.streams[3].clock_domain = "other".into();
    assert!(
        analyze(&recorded)
            .unwrap_err()
            .to_string()
            .contains("command channel metadata differs from run_config")
    );
}

#[test]
fn line_12_removed_and_per_stage_clock() {
    let r = diagnose(input(
        CONFIG,
        &CSV.replace("c1,2,42,limited,,8.6\n", ""),
        Format::Csv,
    ));
    let f = &r.findings[0].frontier[0];
    assert_eq!(
        (&*f.last_passing_stage, &*f.first_failing_stage),
        ("proposal", "command")
    );
    assert_eq!(f.unobserved_stages, ["limited"]);
    assert_eq!(r.coverage.streams["limited"].missing, 1);
    assert_eq!(r.findings[0].increments.len(), 1);
    let r = diagnose(input(
        &CONFIG.replace("shared_monotonic", "per_stage"),
        CSV,
        Format::Csv,
    ));
    assert_eq!(r.findings[0].frontier[0].first_failing_stage, "limited");
    assert_eq!(r.findings[0].frontier[0].target_error, 8.1);
    assert!(r.cycles[0].command.release_delay.is_none());
    assert_eq!(r.cycles[0].command.hold_peak_to_peak_mm, Some(2.));
}

#[test]
fn lifecycle_and_branch_frontiers_are_distinct() {
    use EventKind::*;
    let changed = CSV.replace("41,proposal,,0.7", "41,proposal,,8.6");
    let r = diagnose(input(
        CONFIG,
        &changed.replace("42,limited,,8.6", "42,limited,,0.7"),
        Format::Csv,
    ));
    let events = &r.findings[0].events;
    assert_eq!(
        events
            .iter()
            .map(|e| (e.stage.as_str(), e.kind))
            .collect::<Vec<_>>(),
        [
            ("proposal", DeviationEntered),
            ("limited", Recovered),
            ("command", ReEntered)
        ]
    );
    let (mut run, frames) = input(CONFIG, &changed, Format::Csv);
    run.streams[2].upstream = vec![1];
    run.streams[3].upstream = vec![2, 3];
    run.streams.reverse();
    let r = diagnose((run, frames));
    assert_eq!(
        r.findings[0]
            .frontier
            .iter()
            .map(|f| f.first_failing_stage.as_str())
            .collect::<Vec<_>>(),
        ["proposal", "limited"]
    );
}

#[test]
fn missing_final_health_and_truncation_invalidate_only_tail() {
    let both = format!(
        "{CSV}{}",
        CSV.lines()
            .skip(1)
            .collect::<Vec<_>>()
            .join("\n")
            .replace("c1,", "c2,")
    );
    let (run, frames) = input(CONFIG, &both, Format::Csv);
    let mut incomplete = health(&run);
    incomplete.finalized = false;
    let mut lost = health(&run);
    lost.streams[0].persisted_count = 6;
    for h in [None, Some(incomplete), Some(lost)] {
        let mut b = Cursor::new(Vec::new());
        write_mcap(&mut b, &run, &frames, h.as_ref()).unwrap();
        for inspect in [false, true] {
            let r = analyze_mcap(b.get_ref().as_slice(), None, inspect).unwrap();
            assert_eq!(r.capture_complete, Some(false));
            assert_eq!(r.cycles[0].status, Verdict::Fail);
            assert_eq!(r.cycles[1].status, Verdict::Inconclusive);
        }
    }
    let mut b = Cursor::new(Vec::new());
    write_mcap(&mut b, &run, &frames, Some(&health(&run))).unwrap();
    let bytes = b.into_inner();
    let r = analyze_mcap(&bytes[..bytes.len() - 5], None, false).unwrap();
    // The health ledger was fully read. Loss of the outer footer is independent.
    assert_eq!(r.capture_complete, Some(true));
    assert!(r.container_truncated);
    assert_eq!(r.summary.inconclusive, 1);
}

#[test]
fn bad_reference_and_feedback_are_independent() {
    let r = diagnose(input(
        CONFIG,
        &CSV.replace("60,target,hold,0.5", "60,target,hold,3"),
        Format::Csv,
    ));
    assert_eq!(r.summary.inconclusive, 1);
    let cfg = CONFIG.replace("\"command\"]", "\"command\", \"feedback\"]");
    let mut trace = CSV.to_owned();
    for line in CSV.lines().filter(|l| l.contains(",target,")) {
        let mut v = line.split(',').collect::<Vec<_>>();
        v[3] = "feedback";
        v[4] = "";
        trace += &format!("{}\n", v.join(","));
    }
    let r = diagnose(input(&cfg, &trace, Format::Csv));
    assert_eq!(r.cycles[0].feedback["feedback"].status, Verdict::Pass);
    assert_eq!(r.cycles[0].command.status, Verdict::Fail);
}

#[test]
fn legacy_errors_preserve_role_line_and_field() {
    for (change, field) in [
        ("NaN", "aperture_mm"),
        ("inf", "aperture_mm"),
        ("-1", "aperture_mm"),
    ] {
        let s = CSV.replacen("approach,30", &format!("approach,{change}"), 1);
        let e = read_table(
            parse_run(CONFIG.as_bytes()).unwrap(),
            s.as_bytes(),
            Format::Csv,
        )
        .unwrap_err();
        assert!(format!("{e:#}").contains(&format!(
            "trace.csv line 2: {}",
            if change == "-1" {
                "negative aperture_mm"
            } else {
                field
            }
        )));
    }
    for (trace, expected) in [
        (
            CSV.replace("41,proposal", "41,oops"),
            "line 11: unknown stage",
        ),
        (
            CSV.replace("42,limited", "42,proposal"),
            "line 12: duplicate",
        ),
        (
            CSV.replace("phase,aperture_mm", "phase,phase"),
            "line 1: duplicate header phase",
        ),
    ] {
        let e = read_table(
            parse_run(CONFIG.as_bytes()).unwrap(),
            trace.as_bytes(),
            Format::Csv,
        )
        .unwrap_err();
        assert!(format!("{e:#}").contains(expected), "{e:#}");
    }
    let json=br#"{"cycle_id":"c1","sample_id":1,"stage":"target","t_ms":0,"phase":"closure","aperture_mm":-1}"#;
    let e = read_table(
        parse_run(CONFIG.as_bytes()).unwrap(),
        &json[..],
        Format::Jsonl,
    )
    .unwrap_err();
    assert!(format!("{e:#}").contains("trace.jsonl line 1: negative aperture_mm"));
    let cfg = CONFIG.replace("aperture_mm", "tips_xyz_mm");
    let trace = "cycle_id,sample_id,t_ms,stage,phase,p1_x_mm,p1_y_mm,p1_z_mm,p2_x_mm,p2_y_mm,p2_z_mm\nc,1,0,target,closure,-1,0,0,2,4,0";
    assert_eq!(
        input(&cfg, trace, Format::Csv).1[0].payload.aperture(),
        Some(5.)
    );
}

#[test]
fn csv_export_and_reversed_clock_preserve_geometry() {
    let (run, rows) = input(CONFIG, CSV, Format::Csv);
    let mut written = Vec::new();
    write_csv(&mut written, &run, &rows).unwrap();
    let (restored, decoded) = read_table(
        parse_run(CONFIG.as_bytes()).unwrap(),
        &written[..],
        Format::Csv,
    )
    .unwrap();
    assert_eq!(restored.cycle_ids, run.cycle_ids);
    assert_eq!(decoded, rows);
    let r = diagnose(input(
        CONFIG,
        &CSV.replace("c1,6,123,command", "c1,6,102,command"),
        Format::Csv,
    ));
    assert_eq!(r.coverage.streams["command"].clock_regressions, 1);
    assert!(r.cycles[0].command.release_delay.is_none());
    assert_eq!(r.cycles[0].command.release_final_mm, Some(23.));
    assert_eq!(r.summary.fail, 1);
}

#[test]
fn field_and_line_errors_for_config_and_jsonl() {
    let bad = CONFIG.replace("\"tracking_max_mm\": 2.0", "\"tracking_max_mm\": -1.0");
    let n = bad
        .lines()
        .position(|s| s.contains("tracking_max_mm"))
        .unwrap()
        + 1;
    let e = parse_run(bad.as_bytes()).unwrap_err();
    assert!(
        format!("{e:#}").contains(&format!("run.json line {n}: criteria.tracking_max_mm")),
        "{e:#}"
    );
    let malformed=br#"{"cycle_id":"c1","sample_id":1,"stage":"target","t_ms":0,"phase":"closure","aperture_mm":NaN}"#;
    let e = read_table(
        parse_run(CONFIG.as_bytes()).unwrap(),
        &malformed[..],
        Format::Jsonl,
    )
    .unwrap_err();
    assert!(
        format!("{e:#}").contains("trace.jsonl line 1: aperture_mm"),
        "{e:#}"
    );
}
