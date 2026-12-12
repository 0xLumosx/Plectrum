use plectrum_core::{Engine, Limits, demo::demo};
use plectrum_model::{report::*, *};

fn evaluate(run: Run, frames: Vec<Observation>, limits: Limits) -> Report {
    let mut e = Engine::new(run, limits, false).unwrap();
    for o in frames {
        e.push(o).unwrap();
    }
    e.finish(None).unwrap()
}

fn clean_demo() -> (Run, Vec<Observation>) {
    let (run, mut data) = demo();
    data.iter_mut()
        .find(|o| o.t_source_ns == 73_000_000)
        .unwrap()
        .payload = Payload::ScalarF64(0.8);
    (run, data)
}

#[test]
fn raw_path_preserves_glitch_while_target_path_passes() {
    let (run, data) = demo();
    for ms in [63, 83] {
        assert_eq!(
            data.iter()
                .find(|o| o.t_source_ns == ms * 1_000_000)
                .unwrap()
                .payload,
            Payload::ScalarF64(0.8)
        );
    }
    let report = evaluate(run, data, Limits::default());
    let m = &report.cycles[0].command;
    assert_eq!(m.tracking, Verdict::Pass);
    assert_eq!(m.hold, Verdict::Fail);
    assert_eq!(m.unexpected_openings, 1);
    assert_eq!(m.hold_peak_to_peak_mm, Some(5.2));
    let f = &report.findings[0];
    assert_eq!(
        (f.code, f.t_source_ns, f.observed),
        ("unexpected_opening", 73_000_000, 6.)
    );
    assert_eq!(f.evidence.association_basis, AssociationBasis::Inferred);
    assert_eq!(
        report.coverage.streams["command"].interval_median_ns,
        Some(1_000_000.)
    );
    assert_eq!(report.coverage.streams["command"].samples, 121);
    assert_eq!(report.coverage.streams["target"].samples, 7);
}

#[test]
fn target_only_phase_inference_and_dwell_hysteresis() {
    let (mut run, mut data) = clean_demo();
    for f in &mut data {
        f.phase_hint = None;
    }
    let report = evaluate(run.clone(), data.clone(), Limits::default());
    assert_eq!(report.summary.pass, 1);
    assert_eq!(report.cycles[0].phase_origin, Some(ValueOrigin::Derived));
    assert_eq!(
        report.cycles[0].command.evidence.unwrap().value_origin,
        ValueOrigin::Derived
    );
    run.criteria.min_duration_ns = 2_000_000;
    run.criteria.hold_range_max_mm = Some(10.);
    let change = |frames: &mut Vec<Observation>, ms: i64, x| {
        frames
            .iter_mut()
            .find(|o| o.t_source_ns == ms * 1_000_000)
            .unwrap()
            .payload = Payload::ScalarF64(x);
    };
    change(&mut data, 70, 2.1);
    let r = evaluate(run.clone(), data.clone(), Limits::default());
    assert_eq!(r.cycles[0].command.sustained_violations, 0);
    for (ms, x) in [
        (71, 2.2),
        (72, 2.3),
        (73, 1.9),
        (74, 2.4),
        (75, 2.5),
        (76, 2.6),
    ] {
        change(&mut data, ms, x);
    }
    let r = evaluate(run, data, Limits::default());
    assert_eq!(r.cycles[0].command.sustained_violations, 1);
    assert_eq!(r.cycles[0].command.unexpected_openings, 1);
}

#[test]
fn reorder_budget_watermark_and_explicit_late_degradation() {
    let (mut run, mut data) = clean_demo();
    run.clocks[0].uncertainty_ns = 100_000;
    let mut engine = Engine::new(run.clone(), Limits::default(), false).unwrap();
    for o in data.iter().take(3) {
        engine.push(o.clone()).unwrap();
    }
    assert_eq!(engine.stream_watermark(1), Some(-5_100_000));
    assert_eq!(engine.stream_watermark(2), Some(-1_100_000));
    assert_eq!(engine.rule_watermark(&[1, 2]), Some(-5_100_000));
    let at = data
        .iter()
        .position(|o| o.t_source_ns == 72_000_000)
        .unwrap();
    data.swap(at, at + 3);
    let r = evaluate(run.clone(), data.clone(), Limits::default());
    assert_eq!(r.summary.pass, 1);
    assert_eq!(r.coverage.streams["command"].late, 0);
    assert!(r.coverage.streams["command"].reordered > 0);
    data.swap(at, at + 3);
    let late = data.remove(at);
    data.push(late);
    let r = evaluate(run, data, Limits::default());
    assert_eq!(r.coverage.streams["command"].late, 1);
    assert_eq!(r.summary.inconclusive, 1);
    assert_eq!(r.coverage.streams["command"].seq_gaps, 1);
}

#[test]
fn independent_buffer_caps_apply_even_when_an_input_stalls() {
    let (run, data) = clean_demo();
    for limit in [
        Limits {
            max_span_ns: 4_000_000,
            ..Limits::default()
        },
        Limits {
            max_samples: 4,
            ..Limits::default()
        },
        Limits {
            max_bytes: 512,
            ..Limits::default()
        },
    ] {
        let r = evaluate(run.clone(), data.clone(), limit);
        let s = &r.coverage.streams["command"];
        assert!(s.evicted > 0);
        assert!(s.peak_bytes <= limit.max_bytes);
        assert!(s.peak_samples <= limit.max_samples);
        assert!(s.peak_span_ns <= limit.max_span_ns);
        assert_eq!(r.summary.pass, 0);
    }
    let r = evaluate(run, data, Limits::default());
    assert!(r.coverage.streams["command"].peak_samples < 40);
    assert_eq!(r.coverage.streams["command"].evicted, 0);
}

#[test]
fn no_ambiguous_or_cross_clock_inference() {
    let (mut run, data) = clean_demo();
    run.streams[1].window.epsilon_plus_ns = 1_000_001;
    let r = evaluate(run.clone(), data.clone(), Limits::default());
    assert_eq!(r.coverage.streams["command"].ambiguous, 6);
    assert_eq!(r.summary.inconclusive, 1);
    run.streams[1].window.epsilon_plus_ns = 1_000_000;
    let r = evaluate(run.clone(), data.clone(), Limits::default());
    assert_eq!(r.summary.pass, 1);
    run.clocks.push(ClockDomain {
        clock_domain_id: 1,
        clock_domain: "sensor".into(),
        uncertainty_ns: 10,
        ..run.clocks[0].clone()
    });
    run.streams[1].clock_domain = "sensor".into();
    run.streams[1].clock_domain_id = 1;
    let r = evaluate(run.clone(), data.clone(), Limits::default());
    assert_eq!(r.coverage.streams["command"].matched, 0);
    assert_eq!(r.summary.inconclusive, 1);
    run.criteria.max_uncertainty_ns = 10;
    let r = evaluate(run, data, Limits::default());
    assert_eq!(r.summary.pass, 1);
    assert_eq!(
        r.cycles[0]
            .command
            .release_delay
            .as_ref()
            .unwrap()
            .uncertainty_ns,
        10
    );
}

#[test]
fn vector_tracking_prefers_explicit_multihop_and_preserves_epoch() {
    let (mut run, data) = clean_demo();
    run.task = Task::Tracking;
    let mut mid = run.streams[1].clone();
    mid.stream_id = 3;
    mid.name = "filter".into();
    run.streams[1].upstream = vec![3];
    run.streams.push(mid);
    for s in &mut run.streams {
        s.payload_kind = PayloadKind::F64Vector;
        s.unit = "rad".into();
    }
    let mut frames = vec![];
    for epoch in 1..=2 {
        for (i, id) in [1, 3, 2].into_iter().enumerate() {
            let mut o = data[0].clone();
            o.phase_hint = None;
            o.id = ParentRef {
                stream_id: id,
                epoch,
                seq: 9_000_000_000,
            };
            o.t_source_ns = epoch as i64 * 30_000_000 + i as i64;
            o.payload = Payload::F64Vector(vec![-2., if id == 2 && epoch == 2 { 4. } else { 0. }]);
            if i > 0 {
                o.parents = vec![ParentRef {
                    stream_id: if i == 1 { 1 } else { 3 },
                    ..o.id
                }];
            }
            frames.push(o);
        }
    }
    let r = evaluate(run, frames, Limits::default());
    assert_eq!(r.summary.pass, 1);
    assert_eq!(r.summary.fail, 1);
    assert_eq!(r.findings[0].channel, 1);
    assert_eq!(
        r.findings[0].evidence.association_basis,
        AssociationBasis::Explicit
    );
    assert_eq!(r.findings[0].increments[1].delta_a, 4.);
    assert_eq!(r.cycles[1].command.max_abs_error, [0., 4.]);
}

#[test]
fn one_to_many_then_many_to_one_follows_all_parent_refs() {
    let (mut run, sample) = clean_demo();
    run.task = Task::Tracking;
    let mut mid = run.streams[1].clone();
    mid.stream_id = 3;
    mid.name = "filter".into();
    run.streams[1].upstream = vec![3];
    run.streams.push(mid);
    let make = |stream_id, seq, t_source_ns, parents| Observation {
        id: ParentRef {
            stream_id,
            epoch: 1,
            seq,
        },
        t_source_ns,
        phase_hint: None,
        parents,
        payload: Payload::ScalarF64(5.),
        ..sample[0].clone()
    };
    let a = make(1, 0, 0, vec![]);
    let b = make(1, 1, 20_000_000, vec![]);
    let one = make(3, 0, 2_000_000, vec![a.id]);
    let two = make(3, 1, 8_000_000, vec![a.id]);
    let three = make(3, 2, 21_000_000, vec![b.id]);
    let result = make(2, 0, 22_000_000, vec![two.id, three.id]);
    let r = evaluate(run, vec![a, one, two, b, three, result], Limits::default());
    assert_eq!(r.coverage.streams["filter"].samples, 3);
    assert_eq!(r.coverage.streams["filter"].unmatched, 0);
    assert_eq!(r.coverage.streams["command"].samples, 1);
    assert_eq!(r.coverage.streams["command"].matched, 2);
    assert_eq!(
        r.cycles[0].command.evidence.unwrap().association_basis,
        AssociationBasis::Explicit
    );
    assert_eq!(r.summary.pass, 1);
}

#[test]
fn unlinked_glitch_does_not_escape_raw_path_and_duplicate_identity_is_invalid() {
    let (run, mut data) = demo();
    data.iter_mut()
        .find(|o| o.t_source_ns == 73_000_000)
        .unwrap()
        .parents
        .push(ParentRef {
            stream_id: 1,
            epoch: 9,
            seq: 3,
        });
    let r = evaluate(run.clone(), data.clone(), Limits::default());
    assert_eq!(r.cycles[0].command.unexpected_openings, 1);
    let mut e = Engine::new(run, Limits::default(), false).unwrap();
    e.push(data[0].clone()).unwrap();
    let mut duplicate = data[0].clone();
    duplicate.t_source_ns += 1;
    assert!(e.push(duplicate).is_err());
}

#[test]
fn recorder_metadata_without_criteria_allows_only_raw_inspection() {
    let mut bytes = std::io::Cursor::new(Vec::new());
    let mut writer = mcap::Writer::new(&mut bytes).unwrap();
    let schema = writer
        .add_schema("plectrum.observation.v1", "plectrum.binary.v1", b"")
        .unwrap();
    let fields = [
        ("stream_id", "1"),
        ("name", "target"),
        ("role", "stage"),
        ("payload_kind", "scalar_f64"),
        ("unit", "mm"),
        ("frame", "hand_base"),
        ("clock_domain", "monotonic"),
        ("clock_domain_id", "0"),
    ]
    .into_iter()
    .map(|(k, v)| (format!("plectrum.{k}"), v.to_owned()))
    .collect();
    let channel_id = writer
        .add_channel(
            schema,
            "/plectrum/stream/target",
            "plectrum.obs.v1",
            &fields,
        )
        .unwrap();
    let first = &demo().1[0];
    writer
        .write_to_known_channel(
            &mcap::records::MessageHeader {
                channel_id,
                sequence: 0,
                log_time: 0,
                publish_time: 0,
            },
            &wire::encode(first).unwrap(),
        )
        .unwrap();
    writer.finish().unwrap();
    drop(writer);
    let data = bytes.into_inner();
    let r = plectrum_core::analyze_mcap(&data[..], None, true).unwrap();
    assert!(r.criteria.is_none());
    assert_eq!(r.capture_complete, Some(false));
    assert_eq!(r.coverage.streams["target"].max, [30.]);
    assert_eq!(r.coverage.executable_criteria, ["raw_extrema"]);
    assert!(plectrum_core::analyze_mcap(&data[..], None, false).is_err());
}

#[test]
fn late_frame_degrades_its_original_cycle_not_an_unrelated_tail() {
    let (run, mut first) = clean_demo();
    let mut second = first.clone();
    for o in &mut second {
        o.id.epoch = 2;
        o.t_source_ns += 140_000_000;
    }
    let mut late = first[1].clone();
    late.t_source_ns = 73_500_000;
    late.id.seq = 900;
    first.extend(second);
    first.push(late);
    let r = evaluate(run, first, Limits::default());
    assert_eq!(r.cycles[0].status, Verdict::Inconclusive);
    assert_eq!(r.cycles[1].status, Verdict::Pass);
}

#[test]
fn consecutive_scalar_deviations_collapse_until_recovery() {
    let (mut run, frames) = clean_demo();
    run.task = Task::Tracking;
    let mut data = Vec::new();
    for i in 0..1000 {
        for stream_id in [1, 2] {
            let obs = Observation {
                id: ParentRef {
                    stream_id,
                    epoch: 1,
                    seq: i,
                },
                t_source_ns: i as i64 * 20_000_000 + if stream_id == 2 { 3_000_000 } else { 0 },
                payload: Payload::ScalarF64(if stream_id == 1 || i == 500 { 0. } else { 3. }),
                phase_hint: None,
                ..frames[0].clone()
            };
            data.push(obs);
        }
    }
    let r = evaluate(run, data, Limits::default());
    assert_eq!(r.findings.len(), 2);
    assert_eq!(r.findings[0].sample_count, 500);
    assert_eq!(r.findings[0].last_sample_id, 499);
    assert_eq!(r.findings[1].sample_id, 501);
    assert!(r.coverage.streams["command"].peak_samples <= 4);
    assert_eq!(r.coverage.streams["command"].evicted, 0);
}

#[test]
fn repeated_open_targets_do_not_create_an_interrupted_cycle() {
    let (run, mut data) = clean_demo();
    for f in &mut data {
        f.phase_hint = None;
    }
    for (stream_id, seq, t) in [(1, 7, 140_000_000), (2, 121, 143_000_000)] {
        data.push(Observation {
            id: ParentRef {
                stream_id,
                epoch: 1,
                seq,
            },
            t_source_ns: t,
            payload: Payload::ScalarF64(25.),
            ..data[0].clone()
        });
    }
    let r = evaluate(run, data, Limits::default());
    assert_eq!(r.cycles.len(), 1);
    assert_eq!(r.summary.pass, 1);
}

#[test]
fn physical_feedback_may_cite_a_later_numbered_command() {
    let (mut run, data) = clean_demo();
    run.task = Task::Tracking;
    run.streams[1].stream_id = 3;
    let mut feedback = run.streams[1].clone();
    feedback.stream_id = 2;
    feedback.name = "encoder".into();
    feedback.role = Role::Feedback;
    feedback.upstream.clear();
    run.streams.push(feedback);
    let mut target = data[0].clone();
    target.phase_hint = None;
    let mut command = data[1].clone();
    command.id.stream_id = 3;
    command.parents = vec![target.id];
    let fb = Observation {
        parents: vec![command.id],
        t_source_ns: 9_000_000,
        payload: Payload::ScalarF64(0.),
        ..data[1].clone()
    };
    let r = evaluate(run, vec![target, command, fb], Limits::default());
    assert_eq!(r.summary.pass, 1);
    assert_eq!(r.cycles[0].feedback["encoder"].status, Verdict::Fail);
    assert!(r.findings.is_empty());
}
