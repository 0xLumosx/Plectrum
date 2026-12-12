//! Deterministic 50 Hz target and 1 kHz command with a one-sample hold fault.
use plectrum_model::*;
pub fn demo() -> (Run, Vec<Observation>) {
    let stream = |id, name: &str, lag_ns| Stream {
        stream_id: id,
        name: name.into(),
        role: Role::Stage,
        payload_kind: PayloadKind::ScalarF64,
        unit: "mm".into(),
        frame: "hand_base".into(),
        clock_domain_id: 0,
        clock_domain: "monotonic".into(),
        upstream: if id == 1 { vec![] } else { vec![1] },
        stamp_lineage: false,
        contract: None,
        joint_names: vec![],
        window: Window {
            lag_ns,
            ..Default::default()
        },
    };
    let run = Run {
        run_id: "synthetic-multirate".into(),
        trial_id: "glitch-73ms".into(),
        task: Task::Pinch,
        streams: vec![stream(1, "target", 0), stream(2, "command", 3_000_000)],
        clocks: vec![ClockDomain {
            clock_domain_id: 0,
            clock_domain: "monotonic".into(),
            ref_domain: "monotonic".into(),
            offset_ns: 0,
            uncertainty_ns: 0,
            t_sample_ns: 0,
        }],
        criteria: Criteria {
            closed_max_mm: Some(2.),
            released_min_mm: Some(20.),
            tracking_max_mm: 2.,
            hold_range_max_mm: Some(1.),
            hysteresis_mm: 0.2,
            min_duration_ns: 0,
            phase_min_duration_ns: 0,
            max_uncertainty_ns: 0,
        },
        provenance: serde_json::json!({"source_id":"synthetic"}),
        sample_period_ms: None,
        urdf_xml: None,
        tip_links: None,
        use_urdf_limits: false,
        cross_chain_rules: vec![],
        contact_mode: ContactMode::Free,
        cycle_ids: Default::default(),
        warnings: vec![],
    };
    use Phase::*;
    let phases = [Approach, Closure, Closure, Hold, Hold, Release, Release];
    let values = [30., 12., 0.5, 0.5, 0.5, 15., 25.];
    let mut frames = Vec::new();
    let mut emit = |stream_id, seq, t_ms, phase_hint, x| {
        frames.push(Observation {
            id: ParentRef {
                stream_id,
                epoch: 1,
                seq,
            },
            flags: 0,
            t_source_ns: t_ms * 1_000_000,
            t_emit_ns: None,
            t_ingest_ns: None,
            phase_hint,
            parents: vec![],
            payload: Payload::ScalarF64(x),
            row: frames.len() + 1,
        });
    };
    for ms in 0i64..=123 {
        if ms % 20 == 0 {
            let i = (ms / 20) as usize;
            emit(1, i as u64, ms, Some(phases[i]), values[i]);
        }
        if ms >= 3 {
            let i = ((ms - 3) / 20) as usize;
            let x = if ms == 73 {
                6.
            } else if (2..=4).contains(&i) {
                0.8
            } else {
                values[i]
            };
            emit(2, (ms - 3) as u64, ms, None, x);
        }
    }
    (run, frames)
}
