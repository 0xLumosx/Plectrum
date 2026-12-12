use plectrum_model::{capture::*, report::*, *};
use std::io::Cursor;

fn frame() -> Observation {
    Observation {
        id: ParentRef {
            stream_id: 7,
            epoch: 2,
            seq: 0x1234_5678_90ab_cdef,
        },
        flags: 1,
        t_source_ns: 42,
        t_emit_ns: None,
        t_ingest_ns: Some(100),
        phase_hint: Some(Phase::Hold),
        parents: vec![ParentRef {
            stream_id: 3,
            epoch: 1,
            seq: 1 << 40,
        }],
        payload: Payload::ScalarF64(1.5),
        row: 0,
    }
}

#[test]
fn exact_little_endian_header_and_parent() {
    let o = frame();
    let b = wire::encode(&o).unwrap();
    let expected = [
        1, 0x42, 0x4f, 0x50, 7, 0, 0, 0, 2, 0, 0, 0, 1, 0, 1, 0, 0xef, 0xcd, 0xab, 0x90, 0x78,
        0x56, 0x34, 0x12, 42, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 100, 0,
        0, 0, 0, 0, 0, 0, 1, 0, 3, 0, 8, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0,
        0, 0, 0, 0, 0, 0, 0xf8, 0x3f,
    ];
    assert_eq!(b, expected);
    assert_eq!(wire::decode(&expected).unwrap(), o);
    for len in 0..expected.len() {
        assert!(wire::decode(&expected[..len]).is_err());
    }
    for index in [0, 12, 14, 48, 50, 52] {
        let mut bad = expected;
        bad[index] = 0xff;
        assert!(wire::decode(&bad).is_err());
    }
}

#[test]
fn numeric_variants_and_masks_are_strict() {
    for payload in [
        Payload::TipsXyzMm([-1., 0., 0., 2., 4., 0.]),
        Payload::F64Vector(vec![0., 1., -2.]),
        Payload::JointStateF64 {
            q: vec![1., 2.],
            dq: vec![],
            effort: vec![3., 4.],
        },
    ] {
        let o = Observation { payload, ..frame() };
        let mut b = wire::encode(&o).unwrap();
        assert_eq!(wire::decode(&b).unwrap(), o);
        if o.payload.kind() == PayloadKind::JointStateF64 {
            assert_eq!(&b[72..80], &[2, 0, 0, 0, 5, 0, 0, 0]);
            b[76] = 7;
            assert!(wire::decode(&b).is_err());
        }
    }
    assert!(
        wire::encode(&Observation {
            payload: Payload::ScalarF64(f64::INFINITY),
            ..frame()
        })
        .is_err()
    );
    let mut b = wire::encode(&frame()).unwrap();
    b[72..].copy_from_slice(&f64::NAN.to_le_bytes());
    assert!(wire::decode(&b).is_err());
}

#[test]
fn health_v1_defaults_and_each_loss_condition() {
    let json = r#"{"schema":"plectrum.capture_health.v1","session_epoch":3,"finalized":true,"streams":[
        {"stream_id":1,"name":"test","epoch":1,"produced_first_seq":0,"produced_last_seq":99,
         "produced_count":100,"probe_dropped_count":0,"consumed_count":100,"persisted_count":100,"seq_gaps":[]}]}"#;
    let complete: CaptureHealth = serde_json::from_str(json).unwrap();
    assert!(complete.complete());
    assert_eq!(
        (complete.unattributed_drops, complete.rejected_frames),
        (0, 0)
    );
    for i in 0..6 {
        let mut h = complete.clone();
        match i {
            0 => h.finalized = false,
            1 => h.unattributed_drops = 1,
            2 => h.rejected_frames = 1,
            3 => h.streams[0].probe_dropped_count = 1,
            4 => h.streams[0].persisted_count = 99,
            _ => h.streams[0].seq_gaps = vec![[45, 48], [52, 52]],
        }
        assert!(!h.complete());
        assert_eq!(
            serde_json::from_str::<CaptureHealth>(&serde_json::to_string(&h).unwrap()).unwrap(),
            h
        );
    }
    assert!(serde_json::from_str::<CaptureHealth>(&json.replace("[]", "[[1,2,3]]")).is_err());
    let legacy: CaptureHealth = serde_json::from_str(&json.replace(
        "0,\"produced_last_seq\":99",
        "null,\"produced_last_seq\":null",
    ))
    .unwrap();
    assert_eq!(legacy.streams[0].produced_first_seq, None);
    assert_eq!(legacy.streams[0].produced_last_seq, None);
    assert!(!Manifest::default().capture_complete());
}

#[test]
fn channel_metadata_and_timestamps_checked_independently() {
    let mut run =
        legacy::parse_run(include_bytes!("../../plectrum-core/tests/data/run.json")).unwrap();
    run.streams[1].stream_id = 7;
    run.streams[2].upstream = vec![7];
    let mut bytes = Cursor::new(Vec::new());
    write_mcap(&mut bytes, &run, [frame()], None).unwrap();
    let data = bytes.into_inner();
    let messages = mcap::MessageStream::new(&data)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(messages[0].channel.topic, "/plectrum/run_config");
    assert_eq!(messages[1].channel.topic, "/plectrum/clock_sync");
    let msg = &messages[2];
    let ch = &msg.channel;
    assert_eq!(ch.topic, "/plectrum/stream/proposal");
    assert_eq!(ch.message_encoding, "plectrum.obs.v1");
    let schema = ch.schema.as_ref().unwrap();
    assert_eq!(
        (&*schema.name, &*schema.encoding),
        ("plectrum.observation.v1", "plectrum.binary.v1")
    );
    for (k, v) in [
        ("stream_id", "7"),
        ("role", "stage"),
        ("name", "proposal"),
        ("payload_kind", "scalar_f64"),
        ("unit", "mm"),
        ("frame", "hand_base"),
        ("clock_domain", "shared_monotonic"),
        ("clock_domain_id", "0"),
    ] {
        assert_eq!(ch.metadata[&format!("plectrum.{k}")], v);
    }
    assert_eq!((msg.log_time, msg.publish_time), (100, 42));
    assert_eq!(wire::decode(&msg.data).unwrap(), frame());
}

#[test]
fn evidence_is_orthogonal_and_weakest_wins() {
    use AssociationBasis::*;
    let e = |basis| Evidence {
        association_basis: basis,
        ..Evidence::OBSERVED
    };
    let derived = Evidence {
        value_origin: ValueOrigin::Derived,
        ..e(Explicit)
    };
    let both = derived.weakest(e(Inferred));
    assert_eq!(
        both,
        Evidence {
            association_basis: Inferred,
            ..derived
        }
    );
    assert_eq!(both.weakest(e(Unavailable)).association_basis, Unavailable);
    assert_eq!(derived.weakest(e(SingleStream)), derived);
}
