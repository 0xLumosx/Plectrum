use plectrum_core::{Engine, Limits, demo::demo};
use plectrum_model::{report::*, *};
use serde_json::json;

fn diagnose(run: Run, data: Vec<Observation>) -> Report {
    let mut engine = Engine::new(run, Limits::default(), false).unwrap();
    for frame in data {
        engine.push(frame).unwrap();
    }
    engine.finish(None).unwrap()
}

fn scalar(stream_id: u32, seq: u64, ms: i64, x: f64) -> Observation {
    Observation {
        id: ParentRef {
            stream_id,
            epoch: 1,
            seq,
        },
        t_source_ns: ms * 1_000_000,
        t_emit_ns: None,
        t_ingest_ns: None,
        flags: 0,
        phase_hint: None,
        parents: vec![],
        payload: Payload::ScalarF64(x),
        row: seq as usize * 10 + stream_id as usize,
    }
}

fn tracking() -> Run {
    let mut r = demo().0;
    r.task = Task::Tracking;
    r.criteria.tracking_max_mm = 0.01;
    for s in &mut r.streams {
        s.unit = "rad".into();
        s.window = Window::default();
    }
    r
}

fn limiter() -> StageContract {
    StageContract {
        r_max: Some(vec![2.]),
        tol: 1e-12,
        ..Default::default()
    }
}

fn joint(q: f64) -> Payload {
    Payload::JointStateF64 {
        q: vec![q],
        dq: vec![],
        effort: vec![],
    }
}

#[test]
fn compliant_rate_limiter_explains_deviation_but_does_not_close_the_pinch() {
    use Phase::*;
    let mut run = demo().0;
    run.urdf_xml=Some(r#"<robot name="hinge">
    <link name="base"/><link name="finger"/><link name="a"/><link name="b"/>
    <joint name="drive" type="revolute">
      <parent link="base"/><child link="finger"/><axis xyz="0 0 1"/>
    </joint>
    <joint name="left" type="fixed"><parent link="base"/><child link="a"/><origin xyz=".1 0 0"/></joint>
    <joint name="right" type="fixed"><parent link="finger"/><child link="b"/><origin xyz=".1 0 0"/></joint>
    </robot>"#.into());
    run.tip_links = Some(["a".into(), "b".into()]);
    for s in &mut run.streams {
        s.payload_kind = PayloadKind::JointStateF64;
        s.joint_names = vec!["drive".into()];
        s.unit = "rad".into();
        s.window = Window::default();
    }
    run.streams.push(Stream {
        stream_id: 3,
        name: "limited".into(),
        contract: Some(limiter()),
        ..run.streams[1].clone()
    });
    run.streams[1].upstream = vec![3];
    let mut data = vec![];
    for (k, (phase, u, y)) in [
        (Approach, 0.3, 0.3),
        (Closure, 0., 0.298),
        (Hold, 0., 0.296),
        (Hold, 0., 0.294),
        (Release, 0.3, 0.296),
    ]
    .into_iter()
    .enumerate()
    {
        for (id, q) in [(1, u), (3, y), (2, y)] {
            let mut o = scalar(id, k as u64, k as i64, 0.);
            o.phase_hint = (id == 1).then_some(phase);
            o.payload = joint(q);
            data.push(o);
        }
    }
    let report = diagnose(run, data);
    let stats = &report.coverage.streams["limited"];
    assert_eq!(
        (
            stats.tracking_samples,
            stats.by_design_samples,
            stats.contract_violations
        ),
        (1, 4, 0)
    );
    assert!(stats.explained_by_contract);
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.code == "closure_gap_exceeded"
                && f.stage == "limited"
                && f.explained_by_contract)
    );
    assert_eq!(report.cycles[0].command.closure, Verdict::Fail);
    assert_eq!(report.summary.fail, 1);
    let m = &report.cycles[0].command;
    assert_eq!(m.evidence.unwrap().value_origin, ValueOrigin::Derived);
    assert!((m.closure_final_mm.unwrap() - 200. * (0.298_f64 / 2.).sin()).abs() < 1e-9);
}

#[test]
fn tracking_cannot_hide_a_jump_or_a_position_breach() {
    let mut r = tracking();
    r.streams[1].contract = Some(StageContract {
        bounds: Some(vec![[0., 0.05]]),
        ..limiter()
    });
    let data = vec![
        scalar(1, 0, 0, 0.),
        scalar(2, 0, 0, 0.),
        scalar(1, 1, 1, 0.1),
        scalar(2, 1, 1, 0.1),
    ];
    let report = diagnose(r, data);
    assert_eq!(report.cycles[0].command.tracking, Verdict::Pass);
    assert_eq!(report.cycles[0].status, Verdict::Fail);
    assert_eq!(
        report.findings.iter().map(|f| f.code).collect::<Vec<_>>(),
        ["contract_overspeed", "contract_out_of_bounds"]
    );
    assert_eq!(report.findings[0].observed, 0.1);
    assert_eq!(report.findings[0].source_rows, [2, 12]);
    let stats = &report.coverage.streams["command"];
    assert_eq!(stats.contract_violations, 2);
    assert!(!stats.explained_by_contract);
}

#[test]
fn raw_checks_reanchor_after_a_glitch_and_time_unexplained_lag() {
    let mut r = tracking();
    r.criteria.min_duration_ns = 1_000_000;
    r.streams[1].contract = Some(StageContract {
        max_lag_ns: Some(1_000_000),
        ..limiter()
    });
    let mut data = vec![scalar(1, 0, 0, 0.2)];
    for (i, x) in [0., 0.1, 0.102, 0.102, 0.102, 0.102]
        .into_iter()
        .enumerate()
    {
        data.push(scalar(2, i as u64, i as i64, x));
    }
    let report = diagnose(r, data);
    let stats = &report.coverage.streams["command"];
    assert_eq!(stats.by_design_samples, 1);
    assert_eq!(stats.contract_violations, 2);
    let bad: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.code.starts_with("contract_"))
        .map(|f| (f.code, f.sample_id))
        .collect();
    assert_eq!(
        bad,
        [
            ("contract_overspeed", 1),
            ("contract_unexplained_deviation", 5)
        ]
    );
}

fn coordinated(delay: i64) -> (Run, Vec<Observation>) {
    let mut r = tracking();
    r.criteria.tracking_max_mm = 0.5;
    for (stream_id, name, parent) in [
        (3, "hand_policy", 1),
        (4, "hand_limiter", 3),
        (5, "arm_planner", 1),
        (6, "arm_command", 5),
    ] {
        let mut s = Stream {
            stream_id,
            name: name.into(),
            upstream: vec![parent],
            ..r.streams[1].clone()
        };
        if stream_id >= 5 {
            s.unit = "m".into();
            s.payload_kind = PayloadKind::F64Vector;
        }
        if stream_id == 4 {
            s.contract = Some(limiter());
        }
        r.streams.push(s);
    }
    r.streams[1].upstream = vec![4];
    r.cross_chain_rules=serde_json::from_value(json!([{
        "name":"close_before_lift","first_stream":"command","first_dir":"at_most","first_threshold":0.,
        "second_stream":"arm_command","second_channel":1,"second_dir":"at_least","second_threshold":0.05
    }])).unwrap();
    let mut data = vec![];
    for ms in 0..=310 {
        let q = (delay + 200 - ms).clamp(0, 200) as f64 * 0.002;
        let request = if ms <= delay { 0.4 } else { 0. };
        for (id, x) in [(1, 0.), (3, request), (4, q), (2, q), (5, 0.), (6, 0.)] {
            let mut o = scalar(id, ms as u64, ms, x);
            if id >= 5 {
                o.payload = Payload::F64Vector(vec![123., if ms >= 250 { 0.05 } else { 0. }]);
            }
            data.push(o);
        }
    }
    (r, data)
}

#[test]
fn parallel_mixed_units_and_dimensions_preserve_hand_contract_and_measure_margin() {
    for (delay, status, margin) in [(30, Verdict::Pass, 20.), (100, Verdict::Fail, -50.)] {
        let (mut r, data) = coordinated(delay);
        r.validate().unwrap();
        let mut invalid = r.clone();
        invalid
            .streams
            .iter_mut()
            .find(|s| s.name == "command")
            .unwrap()
            .unit = "m".into();
        assert!(invalid.validate().is_err());
        let report = diagnose(r, data);
        let cycle = &report.cycles[0];
        assert_eq!(cycle.command.status, Verdict::Pass);
        assert_eq!(cycle.status, status);
        let rule = &cycle.cross_chain[0];
        assert_eq!(rule.t_first_ns, Some(i128::from(delay + 200) * 1_000_000));
        assert_eq!(rule.t_second_ns, Some(250_000_000));
        assert_eq!(rule.measured_margin_ms, Some(margin));
        assert_eq!(rule.uncertainty_ns, Some(0));
        let limiter = &report.coverage.streams["hand_limiter"];
        assert_eq!(limiter.contract_violations, 0);
        assert_eq!(limiter.by_design_samples, 199);
        if status == Verdict::Fail {
            assert_eq!(report.findings.len(), 1);
            let f = &report.findings[0];
            assert_eq!(f.code, "cross_chain_timing_violated");
            assert_eq!(f.cross_chain.as_ref().unwrap().deficit_ms, Some(50.));
        } else {
            assert!(report.findings.is_empty());
        }
    }
}

#[test]
fn crossing_uses_mapped_raw_times_and_requires_comparable_clocks() {
    let (mut r, mut data) = coordinated(30);
    r.clocks.push(ClockDomain {
        clock_domain_id: 1,
        clock_domain: "arm".into(),
        offset_ns: -10_000_000,
        uncertainty_ns: 5,
        ..r.clocks[0].clone()
    });
    r.streams[5].clock_domain_id = 1;
    r.streams[5].clock_domain = "arm".into();
    r.cross_chain_rules[0].min_margin_ns = 11_000_000;
    let unknown = diagnose(r.clone(), data.clone());
    assert_eq!(unknown.summary.inconclusive, 1);
    assert_eq!(unknown.cycles[0].cross_chain[0].measured_margin_ms, None);
    assert!(unknown.findings.is_empty());
    r.criteria.max_uncertainty_ns = 5;
    let mapped = diagnose(r.clone(), data.clone());
    let timing = &mapped.cycles[0].cross_chain[0];
    assert_eq!(timing.status, Verdict::Fail);
    assert_eq!(timing.measured_margin_ms, Some(10.));
    assert_eq!(timing.deficit_ms, Some(1.));
    assert_eq!(timing.uncertainty_ns, Some(5));
    data.retain(|o| o.id.stream_id != 1 || o.id.seq % 20 == 0);
    for o in &mut data {
        if o.id.stream_id == 1 {
            o.id.seq /= 20;
        }
    }
    r.cross_chain_rules[0].first_threshold = -1.;
    let missing = diagnose(r, data);
    let timing = &missing.cycles[0].cross_chain[0];
    assert_eq!(timing.status, Verdict::Fail);
    assert_eq!(timing.t_first_ns, None);
    assert_eq!(timing.t_second_ns, Some(240_000_000));
    assert_eq!(timing.deficit_ms, None);
}

#[test]
fn stamp_matches_actual_parent_not_target_window_and_refuses_ambiguity() {
    let mut r = tracking();
    r.streams.push(Stream {
        stream_id: 3,
        name: "policy".into(),
        ..r.streams[1].clone()
    });
    r.streams[1].upstream = vec![3];
    r.streams[1].stamp_lineage = true;
    let a = scalar(1, 0, 0, 0.);
    let mut b = scalar(3, 0, 12, 0.);
    b.parents.push(a.id);
    let c = scalar(2, 0, 12, 0.);
    let report = diagnose(r.clone(), vec![a.clone(), b.clone(), c.clone()]);
    assert_eq!(report.coverage.streams["command"].stamp_matched, 1);
    assert_eq!(
        report.cycles[0].command.evidence.unwrap().association_basis,
        AssociationBasis::Inferred
    );
    let mut other = b.clone();
    other.id.seq += 1;
    let report = diagnose(
        r.clone(),
        vec![a.clone(), b.clone(), other.clone(), c.clone()],
    );
    let stats = &report.coverage.streams["command"];
    assert_eq!(
        (stats.ambiguous, stats.stamp_matched, stats.matched),
        (1, 0, 0)
    );
    assert_eq!(report.summary.inconclusive, 1);
    let mut explicit = c;
    explicit.parents.push(b.id);
    let report = diagnose(r, vec![a, b, other, explicit]);
    assert_eq!(report.coverage.streams["command"].stamp_matched, 0);
    assert_eq!(
        report.cycles[0].command.evidence.unwrap().association_basis,
        AssociationBasis::Explicit
    );
}

const SLIDER: &str = r#"<robot name="parallel">
<link name="base"/><link name="a"/><link name="b"/>
<joint name="slide" type="prismatic"><parent link="base"/><child link="a"/>
<limit lower="0" upper=".025" velocity="1"/></joint>
<joint name="copy" type="prismatic"><parent link="base"/><child link="b"/>
<mimic joint="slide" multiplier="-1"/></joint></robot>"#;

fn gripper() -> Run {
    let mut run = demo().0;
    run.tip_links = Some(["a".into(), "b".into()]);
    run.urdf_xml = Some(SLIDER.into());
    let s = &mut run.streams[1];
    s.unit = "m".into();
    s.window = Window::default();
    s.payload_kind = PayloadKind::JointStateF64;
    s.joint_names = vec!["slide".into()];
    run
}

#[test]
fn urdf_validation_injects_only_unspecified_contract_parameters() {
    let mut r = gripper();
    r.use_urdf_limits = true;
    let mut override_rate = r.clone();
    override_rate.streams[1].contract = Some(limiter());
    override_rate.validate().unwrap();
    let contract = override_rate
        .stream("command")
        .unwrap()
        .contract
        .as_ref()
        .unwrap();
    assert_eq!(contract.r_max, Some(vec![2.]));
    assert_eq!(contract.bounds, Some(vec![[0., 0.025]]));
    assert_eq!(contract.tol, 1e-12);
    r.validate().unwrap();
    let contract = r.stream("command").unwrap().contract.as_ref().unwrap();
    assert_eq!(contract.r_max, Some(vec![1.]));
    assert_eq!(contract.bounds, Some(vec![[0., 0.025]]));
    assert_eq!(contract.tol, 0.);
    r.tip_links = Some(["a".into(), "missing".into()]);
    assert!(r.validate().is_err());
    let mut unknown = gripper();
    unknown.streams[1].joint_names[0] = "missing".into();
    assert!(unknown.validate().is_err());
    let mut bad = tracking();
    bad.urdf_xml = Some(SLIDER.replace("prismatic", "planar"));
    assert!(bad.validate().is_err());
}

#[test]
fn scalar_joint_names_enable_defaults_without_tips() {
    let mut run = tracking();
    run.urdf_xml = Some(SLIDER.into());
    run.use_urdf_limits = true;
    for stream in &mut run.streams {
        stream.unit = "m".into();
    }
    run.streams[1].joint_names = vec!["slide".into()];
    run.validate().unwrap();
    let command = run.stream("command").unwrap();
    let contract = command.contract.as_ref().unwrap();
    assert_eq!(contract.r_max, Some(vec![1.]));
    assert_eq!(contract.bounds, Some(vec![[0., 0.025]]));
    assert!(run.stream("target").unwrap().contract.is_none());

    let mut invalid = tracking();
    invalid.streams[1].joint_names = vec!["first".into(), "second".into()];
    assert!(
        invalid
            .validate()
            .unwrap_err()
            .to_string()
            .contains("channel count")
    );

    run.streams[1].payload_kind = PayloadKind::TipsXyzMm;
    assert!(
        run.validate()
            .unwrap_err()
            .to_string()
            .contains("tips_xyz_mm")
    );
}

#[test]
fn mixed_joint_limits_follow_the_declared_channel_order() {
    let mut r = tracking();
    r.use_urdf_limits = true;
    r.urdf_xml = Some(
        r#"<robot name="arm">
    <link name="base"/><link name="a"/><link name="b"/>
    <joint name="elbow" type="revolute">
      <parent link="base"/><child link="a"/><limit lower="-1" upper="1" velocity="2"/>
    </joint>
    <joint name="wrist" type="continuous">
      <parent link="a"/><child link="b"/><limit velocity="5"/>
    </joint></robot>"#
            .into(),
    );
    for kind in [PayloadKind::JointStateF64, PayloadKind::F64Vector] {
        let mut run = r.clone();
        for s in &mut run.streams {
            s.payload_kind = kind;
            s.joint_names = vec!["wrist".into(), "elbow".into()];
        }
        run.validate().unwrap();
        let c = run.stream("command").unwrap().contract.as_ref().unwrap();
        assert_eq!(c.r_max, Some(vec![5., 2.]));
        assert_eq!(c.bounds, Some(vec![[f64::MIN, f64::MAX], [-1., 1.]]));
        let encoded = serde_json::to_vec(&run).unwrap();
        let restored = legacy::parse_run(&encoded).unwrap();
        assert_eq!(run.streams, restored.streams);
        if kind == PayloadKind::F64Vector {
            let mut engine = Engine::new(run, Limits::default(), false).unwrap();
            let mut frame = scalar(1, 0, 0, 0.);
            frame.payload = Payload::F64Vector(vec![0.]);
            assert!(
                engine
                    .push(frame)
                    .unwrap_err()
                    .to_string()
                    .contains("channel count")
            );
        }
    }
}

fn stalled(load: f64, velocity: f64) -> Vec<Observation> {
    use Phase::*;
    let mut data = vec![];
    for (k, (phase, reference, mm, effort)) in [
        (Approach, 30., 30., 1.),
        (Approach, 28., 28., 10.),
        (Approach, 26., 26., 1.),
        (Closure, 0., 8., load),
        (Hold, 0., 8., load),
        (Hold, 0., 8., load),
        (Release, 30., 30., 1.),
    ]
    .into_iter()
    .enumerate()
    {
        let mut t = scalar(1, k as u64, 20 * k as i64, reference);
        t.phase_hint = Some(phase);
        data.push(t);
        let mut o = scalar(2, k as u64, 20 * k as i64, 0.);
        o.payload = Payload::JointStateF64 {
            q: vec![mm / 2000.],
            dq: vec![velocity],
            effort: vec![effort],
        };
        data.push(o);
    }
    data
}

#[test]
fn object_requires_stall_width_and_increased_load_relative_to_this_cycle() {
    let mut r = gripper();
    let data = stalled(3., 0.);
    let free = diagnose(r.clone(), data.clone());
    assert_eq!(free.summary.fail, 1);
    assert_eq!(free.cycles[0].command.closure_final_mm, Some(8.));
    assert_eq!(free.cycles[0].closure_state, None);
    assert_eq!(free.cycles[0].grasp_success, None);
    r.contact_mode = serde_json::from_value(json!({"object":{
        "width_mm":[7.,9.],"min_load_delta":1.,"stall_vel_eps":0.01
    }}))
    .unwrap();
    let run = legacy::parse_run(&serde_json::to_vec(&r).unwrap()).unwrap();
    let report = diagnose(run, data.clone());
    let c = &report.cycles[0];
    assert_eq!(c.closure_state, Some("blocked_contact_consistent"));
    assert_eq!(c.status, Verdict::Pass);
    assert_eq!(c.grasp_success, None);
    assert_eq!(c.command.max_abs_error, [8.]);
    assert_eq!(c.command.sustained_violations, 0);
    assert!(
        report
            .findings
            .iter()
            .all(|f| f.code == "tracking_error_exceeded")
    );
    assert!(report.markdown().contains("blocked_contact_consistent"));
    assert_eq!(
        c.command.hold_evidence.unwrap().value_origin,
        ValueOrigin::Derived
    );
    assert!(report.json().unwrap().contains("\"grasp_success\": null"));
    for data in [stalled(1., 0.), stalled(3., 0.1)] {
        let c = &diagnose(r.clone(), data).cycles[0];
        assert_eq!(c.closure_state, None);
        assert_eq!(c.status, Verdict::Fail);
    }
    r.contact_mode = serde_json::from_value(json!({"object":{"width_mm":[2.,5.]}})).unwrap();
    assert_eq!(diagnose(r, data).cycles[0].closure_state, None);
}

#[test]
fn a_missing_target_does_not_disable_independent_hard_checks() {
    let mut r = tracking();
    r.streams[1].contract = Some(limiter());
    let report = diagnose(r, vec![scalar(2, 0, 0, 0.), scalar(2, 1, 1, 0.1)]);
    assert_eq!(report.summary.inconclusive, 1);
    assert_eq!(report.findings[0].code, "contract_overspeed");
    assert_eq!(
        report.findings[0].evidence.association_basis,
        AssociationBasis::SingleStream
    );
}

#[test]
fn milestones_reset_between_cycles_and_equality_passes() {
    let mut r = tracking();
    r.cross_chain_rules = serde_json::from_value(json!([{
        "name":"step","first_stream":"target","first_dir":"at_most","first_threshold":0.,
        "second_stream":"command","second_dir":"at_least","second_threshold":0.,
        "min_margin_ns":1_000_000
    }]))
    .unwrap();
    let mut data = vec![];
    for (epoch, ms, x) in [(1, 0, 0.), (2, 10, 0.1)] {
        let mut a = scalar(1, 0, ms, x);
        let mut b = scalar(2, 0, ms + 1, x);
        a.id.epoch = epoch;
        b.id.epoch = epoch;
        b.parents.push(a.id);
        data.extend([a, b]);
    }
    let report = diagnose(r, data);
    assert_eq!(report.cycles[0].status, Verdict::Pass);
    assert_eq!(report.cycles[1].status, Verdict::Fail);
    assert_eq!(report.cycles[1].cross_chain[0].t_first_ns, None);
    assert_eq!(report.findings[0].cycle_id, "c2");
}
