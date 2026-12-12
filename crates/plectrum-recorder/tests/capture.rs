//! Synthetic capture fixtures use removable-m2-* files in build/.
use plectrum_probe::{EmitError, Probe};
use plectrum_recorder::Recorder;
use plectrum_wire::*;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{
    Barrier, OnceLock,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const CONFIG: &str = r#"{ "trial_id": "synthetic", "provenance": {"n": 9} }"#;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn producer(target: &str) -> Command {
    static BUILT: OnceLock<()> = OnceLock::new();
    BUILT.get_or_init(|| {
        for args in [
            vec!["-S", ".", "-B", "build", "-DCMAKE_BUILD_TYPE=Release"],
            vec!["--build", "build", "-j", "3"],
        ] {
            assert!(
                Command::new("cmake")
                    .current_dir(root())
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
    });
    Command::new(root().join("build").join(target))
}

fn stream(id: u32) -> StreamRegEntry {
    StreamRegEntry {
        stream_id: id,
        role: STAGE,
        payload_kind: SCALAR_F64,
        max_payload_len: 8,
        name: c_string(&format!("sensor{id}")).unwrap(),
        unit: c_string("mm").unwrap(),
        frame: c_string("hand_base").unwrap(),
        clock_domain: c_string("host_monotonic").unwrap(),
        clock_domain_id: 0,
    }
}

struct Case {
    name: String,
    path: PathBuf,
}

impl Drop for Case {
    fn drop(&mut self) {
        for path in [&self.path, &self.path.with_extension("json")] {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => eprintln!("remove {}: {e}", path.display()),
            }
        }
    }
}

impl Case {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let id = format!(
            "{}_{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        );
        let build = root().join("build");
        std::fs::create_dir_all(&build).unwrap();
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        Self {
            name: format!("/plectrum_{id}"),
            path: build.join(format!("removable-m2-{time}-{id}.mcap")),
        }
    }

    fn recorder(&self, lanes: u32, slots: u32) -> Recorder {
        let geometry = Geometry {
            lane_count: lanes,
            slot_count: slots,
            slot_bytes: 128,
        };
        let cfg = serde_json::from_str::<&RunConfig>(CONFIG).unwrap();
        Recorder::create(&self.name, &self.path, geometry, Some(cfg)).unwrap()
    }

    fn probe(&self) -> Probe {
        let p = Probe::attach(&self.name).unwrap();
        assert!(p.enabled());
        p
    }

    fn run(&self, target: &str, mode: &str) {
        assert!(
            producer(target)
                .args([mode, &self.name])
                .status()
                .unwrap()
                .success()
        );
    }

    fn replay(&self, mut check: impl FnMut(&mcap::Channel, &Observation)) -> CaptureHealth {
        assert!(
            !Probe::attach(&self.name).unwrap().enabled(),
            "leaked {}",
            self.name
        );
        let data = std::fs::read(&self.path).unwrap();
        assert!(mcap::Summary::read(&data).unwrap().is_some());
        let mut health: Option<CaptureHealth> = None;
        let mut clock_seen = false;
        let mut config_seen = false;
        let mut count = 0u64;
        for message in mcap::MessageStream::new(&data).unwrap() {
            assert!(health.is_none(), "health must be the last message");
            let m = message.unwrap();
            let c = &m.channel;
            let schema = c.schema.as_ref().unwrap();
            if c.topic.starts_with("/plectrum/stream/") {
                assert_eq!(schema.name, "plectrum.observation.v1");
                assert_eq!(schema.encoding, "plectrum.binary.v1");
                assert_eq!(c.message_encoding, "plectrum.obs.v1");
                let obs = Observation::decode(&m.data).unwrap();
                assert_eq!(m.log_time, obs.header.t_ingest_ns as u64);
                assert!(m.log_time > 0);
                assert_eq!(obs.header.t_emit_ns, -1);
                assert_eq!(m.publish_time, obs.header.t_source_ns as u64);
                assert_eq!(m.sequence, obs.header.seq as u32);
                check(c, &obs);
                count += 1;
                continue;
            }
            assert_eq!(c.message_encoding, "json");
            assert_eq!(schema.encoding, "jsonschema");
            match c.topic.as_str() {
                "/plectrum/run_config" => {
                    assert_eq!(schema.name, "plectrum.run_config.v1");
                    assert_eq!(m.data.as_ref(), CONFIG.as_bytes());
                    config_seen = true;
                }
                "/plectrum/clock_sync" => {
                    assert_eq!(schema.name, "plectrum.clock_sync.v1");
                    let sync: ClockSync = serde_json::from_slice(&m.data).unwrap();
                    assert_eq!(
                        (sync.clock_domain_id, sync.offset_ns, sync.uncertainty_ns),
                        (0, 0, 0)
                    );
                    assert!(!clock_seen, "clock domain was written more than once");
                    assert_eq!(sync.clock_domain, "host_monotonic");
                    assert_eq!(sync.ref_domain, sync.clock_domain);
                    assert!(sync.t_sample_ns > 0);
                    clock_seen = true;
                }
                "/plectrum/capture_health" => {
                    assert_eq!(schema.name, "plectrum.capture_health.v1");
                    health = Some(serde_json::from_slice(&m.data).unwrap());
                }
                _ => panic!("unexpected channel {}", c.topic),
            }
        }
        let health = health.unwrap();
        assert!(clock_seen && config_seen && health.finalized && health.session_epoch > 0);
        assert_eq!(health.schema, "plectrum.capture_health.v1");
        assert_eq!(
            count,
            health
                .streams
                .iter()
                .map(|s| s.persisted_count)
                .sum::<u64>()
        );
        health
    }
}

fn complete(h: &CaptureHealth, counts: &[u64]) {
    assert!(h.finalized);
    assert_eq!((h.unattributed_drops, h.rejected_frames), (0, 0));
    assert_eq!(h.streams.len(), counts.len());
    for (s, &n) in h.streams.iter().zip(counts) {
        assert_eq!(
            (s.produced_first_seq, s.produced_last_seq),
            (Some(0), Some(n - 1))
        );
        assert_eq!(
            (s.produced_count, s.consumed_count, s.persisted_count),
            (n, n, n)
        );
        assert_eq!(s.probe_dropped_count, 0);
        assert!(s.seq_gaps.is_empty());
    }
}

#[test]
fn clock_sync_follows_registered_domains() {
    let case = Case::new();
    let mut rec = case.recorder(1, 8);
    let probe = case.probe();
    for (id, domain, name) in [
        (1, 7, "custom_monotonic"),
        (2, 7, "custom_monotonic"),
        (3, 0, "shared_monotonic"),
    ] {
        let mut descriptor = stream(id);
        descriptor.clock_domain_id = domain;
        descriptor.clock_domain = c_string(name).unwrap();
        probe.register(descriptor).unwrap();
        rec.poll().unwrap();
    }
    rec.finish().unwrap();
    let clocks = |case: &Case| {
        let bytes = std::fs::read(&case.path).unwrap();
        mcap::MessageStream::new(&bytes)
            .unwrap()
            .map(|m| m.unwrap())
            .filter(|m| m.channel.topic == "/plectrum/clock_sync")
            .map(|m| {
                let sync: ClockSync = serde_json::from_slice(&m.data).unwrap();
                assert_eq!(sync.ref_domain, sync.clock_domain);
                assert_eq!((sync.offset_ns, sync.uncertainty_ns), (0, 0));
                assert!(sync.t_sample_ns > 0);
                (sync.clock_domain_id, sync.clock_domain)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        clocks(&case),
        [
            (7, "custom_monotonic".into()),
            (0, "shared_monotonic".into())
        ]
    );
    let empty = Case::new();
    assert!(empty.recorder(1, 8).finish().unwrap().complete());
    assert!(clocks(&empty).is_empty());
}

fn value(o: &Observation) -> f64 {
    f64::from_le_bytes(o.payload.try_into().unwrap())
}

#[test]
fn c11_and_cpp17_multirate_lineage() {
    for program in ["producer_c11", "producer_cpp17"] {
        let case = Case::new();
        let rec = case.recorder(1, 64);
        case.run(program, "multi");
        let health = rec.finish().unwrap();
        let mut seen = [0u64; 2];
        let h = case.replay(|channel, obs| {
            let f = obs.header;
            let i = f.stream_id as usize - 1;
            let name = ["target", "command"][i];
            assert_eq!(channel.topic, format!("/plectrum/stream/{name}"));
            assert_eq!(channel.metadata.len(), 8);
            for (key, expected) in [
                ("stream_id", ["1", "2"][i]),
                ("name", name),
                ("role", ["stage", "feedback"][i]),
                ("payload_kind", "scalar_f64"),
                ("unit", ["mm", "rad"][i]),
                ("frame", ["hand_base", "motor"][i]),
                ("clock_domain", "host_monotonic"),
                ("clock_domain_id", "0"),
            ] {
                assert_eq!(channel.metadata[&format!("plectrum.{key}")], expected);
            }
            assert_eq!(
                (f.epoch, f.seq, f.flags, f.payload_kind),
                (1, seen[i], 0, SCALAR_F64)
            );
            if i == 0 {
                assert_eq!(f.t_source_ns, 1000 + 200 * f.seq as i64);
                assert_eq!(value(obs), f.seq as f64 + 0.25);
                assert!(obs.parents.is_empty());
                assert_eq!(f.phase_hint, 0);
            } else {
                assert_eq!(f.t_source_ns, 1010 + 100 * f.seq as i64);
                assert_eq!(value(obs), f.seq as f64 + 0.5);
                assert_eq!(
                    obs.parents,
                    [ParentRef {
                        stream_id: 1,
                        epoch: 1,
                        seq: f.seq / 2
                    }]
                );
                assert_eq!(f.phase_hint, 3);
            }
            seen[i] += 1;
        });
        assert_eq!(seen, [16, 32]);
        assert_eq!(health, h);
        complete(&h, &seen);
        assert_eq!(
            (&h.streams[0].name[..], &h.streams[1].name[..]),
            ("target", "command")
        );
        for (i, s) in h.streams.iter().enumerate() {
            assert_eq!((s.stream_id, s.epoch), (i as u32 + 1, 1));
        }
        println!("{program}: {seen:?} exact multirate frames");
    }
}

#[test]
fn four_producers_concurrent_drain() {
    const N: u64 = 16384;
    let case = Case::new();
    let mut rec = case.recorder(4, N as u32);
    let p = case.probe();
    let barrier = Barrier::new(5);
    std::thread::scope(|scope| {
        let mut threads = Vec::new();
        for id in 1..=4 {
            let mut s = p.register(stream(id)).unwrap();
            let (p, b) = (&p, &barrier);
            threads.push(scope.spawn(move || {
                let mut lane = p.claim().unwrap();
                b.wait();
                for i in 0..N {
                    let x = (id as f64 * 100000.0 + i as f64).to_le_bytes();
                    let ctx = lane.emit(&mut s, i as i64, &x, &[], 0).unwrap().unwrap();
                    assert_eq!(ctx.seq, i);
                }
            }));
        }
        barrier.wait();
        assert!(p.claim().is_err());
        while threads.iter().any(|t| !t.is_finished()) {
            rec.poll().unwrap();
        }
    });
    rec.finish().unwrap();
    let mut seen = [0u64; 4];
    let h = case.replay(|_, o| {
        let id = o.header.stream_id;
        let n = &mut seen[id as usize - 1];
        assert_eq!((o.header.seq, o.header.t_source_ns), (*n, *n as i64));
        assert_eq!(value(o), id as f64 * 100000.0 + *n as f64);
        *n += 1;
    });
    assert_eq!(seen, [N; 4]);
    complete(&h, &seen);
    println!("four lanes {seen:?}, zero loss");
}

#[test]
fn missing_sidecar_noop() {
    let case = Case::new();
    let p = Probe::attach(&case.name).unwrap();
    assert!(!p.enabled());
    let mut lane = p.claim().unwrap();
    let mut s = p.find("absent").unwrap();
    for _ in 0..100000 {
        assert_eq!(lane.emit(&mut s, -1, &[0; 8], &[], 0), Ok(None));
    }
    for program in ["producer_c11", "producer_cpp17", "producer_cpp20"] {
        assert!(producer(program).status().unwrap().success());
    }
}

#[test]
fn drop_newest_internal_and_trailing_gaps() {
    let case = Case::new();
    let mut rec = case.recorder(1, 8);
    let p = case.probe();
    let mut s = p.register(stream(1)).unwrap();
    let mut lane = p.claim().unwrap();
    for i in 0..100064u64 {
        if i == 100000 {
            assert_eq!(rec.poll().unwrap(), 8);
        }
        let result = lane.emit(&mut s, i as i64, &(i as f64).to_le_bytes(), &[], 0);
        if i % 100000 < 8 {
            assert_eq!(result.unwrap().unwrap().seq, i);
        } else {
            assert_eq!(
                result,
                Err(EmitError::RingFull(ParentRef {
                    stream_id: 1,
                    epoch: 1,
                    seq: i
                }))
            );
        }
    }
    drop(lane);
    rec.finish().unwrap();
    let mut seqs = Vec::new();
    let h = case.replay(|_, o| {
        assert_eq!(value(o), o.header.seq as f64);
        seqs.push(o.header.seq);
    });
    assert_eq!(seqs, (0..8).chain(100000..100008).collect::<Vec<_>>());
    let s = &h.streams[0];
    assert_eq!(s.seq_gaps, [[8, 99999], [100008, 100063]]);
    assert_eq!(
        s.seq_gaps.iter().map(|[a, b]| b - a + 1).sum::<u64>(),
        s.probe_dropped_count
    );
    assert_eq!(
        (
            s.produced_count,
            s.produced_last_seq,
            s.probe_dropped_count,
            s.consumed_count,
            s.persisted_count
        ),
        (100064, Some(100063), 100048, 16, 16)
    );
    assert_eq!(h.unattributed_drops, 0);
    println!("overload: {s:?}");
}

#[test]
fn shared_lane_ambiguous_tail_stays_unattributed() {
    let case = Case::new();
    let rec = case.recorder(1, 2);
    let p = case.probe();
    let mut lane = p.claim().unwrap();
    let mut a = p.register(stream(1)).unwrap();
    let mut b = p.register(stream(2)).unwrap();
    lane.emit(&mut a, 1, &[0; 8], &[], 0).unwrap();
    lane.emit(&mut b, 2, &[0; 8], &[], 0).unwrap();
    for _ in 0..13 {
        assert!(matches!(
            lane.emit(&mut a, 3, &[0; 8], &[], 0),
            Err(EmitError::RingFull(_))
        ));
    }
    drop(lane);
    rec.finish().unwrap();
    let h = case.replay(|_, _| {});
    assert_eq!(h.unattributed_drops, 13);
    assert!(
        h.streams
            .iter()
            .all(|s| s.produced_count == 1 && s.probe_dropped_count == 0)
    );
}

#[test]
fn half_written_exit_and_rejected_slots() {
    for mode in ["half", "bad"] {
        let case = Case::new();
        let mut rec = case.recorder(1, 4);
        case.run("producer_c11", mode);
        assert_eq!(rec.poll().unwrap(), if mode == "half" { 0 } else { 4 });
        rec.finish().unwrap();
        let h = case.replay(|_, o| assert_eq!((o.header.seq, value(o)), (3, 7.5)));
        if mode == "half" {
            complete(&h, &[]);
        } else {
            assert_eq!(h.rejected_frames, 3);
            assert_eq!(h.streams[0].persisted_count, 1);
        }
    }
}

fn expect_line(child: &mut Child, line: &str) {
    let mut buf = String::new();
    BufReader::new(child.stdout.as_mut().unwrap())
        .read_line(&mut buf)
        .unwrap();
    assert_eq!(buf.trim(), line);
}

#[test]
fn sigkill_sidecar_cpp_and_rust_keep_running() {
    let case = Case::new();
    let mut cpp = producer("producer_cpp17");
    let mut recorder = Command::new(env!("CARGO_BIN_EXE_plectrum-recorder"))
        .args([
            "--shm",
            &case.name,
            "--lanes",
            "2",
            "--slot-count",
            "8",
            "--out",
        ])
        .arg(&case.path)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    expect_line(&mut recorder, "ready");
    // SIGKILL bypasses the sidecar's Drop. The harness owns unlink on this path.
    struct Cleanup<'a>(&'a Case);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            self.0.run("producer_c11", "unlink");
        }
    }
    let cleanup = Cleanup(&case);
    let mut child = cpp
        .args(["survive", &case.name])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    expect_line(&mut child, "attached");
    let p = case.probe();
    let mut lane = p.claim().unwrap();
    let mut s = p.register(stream(2)).unwrap();
    recorder.kill().unwrap();
    assert!(!recorder.wait().unwrap().success());
    drop(cleanup);
    child.stdin.take().unwrap().write_all(b"x").unwrap();
    for i in 0..100000 {
        let r = lane.emit(&mut s, i, &[0; 8], &[], 0);
        if i < 8 {
            assert!(r.is_ok());
        } else {
            assert!(matches!(r, Err(EmitError::RingFull(_))));
        }
    }
    assert!(child.wait().unwrap().success());
    assert!(!Probe::attach(&case.name).unwrap().enabled());
    let data = std::fs::read(&case.path).unwrap();
    assert!(!data.is_empty());
    assert!(!String::from_utf8_lossy(&data).contains(r#""finalized":true"#));
    println!("SIGKILL: C++17 and Rust each returned 8 successes + 99992 drops");
}

#[test]
fn released_slots_without_health_trailer() {
    let case = Case::new();
    let mut rec = case.recorder(1, 2);
    let p = case.probe();
    let mut lane = p.claim().unwrap();
    let mut s = p.register(stream(1)).unwrap();
    for i in 0..2 {
        lane.emit(&mut s, i, &[0; 8], &[], 0).unwrap();
    }
    assert_eq!(rec.poll().unwrap(), 2);
    // Reusing a full ring proves read_pos was advanced.
    lane.emit(&mut s, 2, &[0; 8], &[], 0).unwrap();
    drop(rec); // simulate an interrupted caller, no Recorder::finish
    let data = std::fs::read(&case.path).unwrap();
    let mut n = 0;
    for m in mcap::MessageStream::new(&data).unwrap() {
        let m = m.unwrap();
        assert_ne!(m.channel.topic, "/plectrum/capture_health");
        if m.channel.message_encoding == OBS_ENCODING {
            n += 1;
        }
    }
    assert_eq!(n, 2);
}

#[test]
fn epoch_restart_lane_reuse_parent_overflow() {
    let case = Case::new();
    let mut rec = case.recorder(1, 8);
    let p = case.probe();
    let mut s = p.register(stream(1)).unwrap();
    let parents = [ParentRef {
        stream_id: 2,
        epoch: 5,
        seq: 1u64 << 45,
    }; 5];
    for epoch in 1..=2 {
        let mut lane = p.claim().unwrap();
        s.restart(epoch);
        for i in 0..3 {
            let id = lane
                .emit(&mut s, -1, &[0; 8], &parents, 4)
                .unwrap()
                .unwrap();
            assert_eq!((id.epoch, id.seq), (epoch, i));
        }
        drop(lane);
        assert_eq!(rec.poll().unwrap(), 3);
    }
    rec.finish().unwrap();
    let mut ids = Vec::new();
    let h = case.replay(|_, o| {
        assert!(o.header.t_source_ns > 0);
        assert_eq!((o.header.flags, o.header.phase_hint), (1, 4));
        assert_eq!(o.parents, parents[..4]);
        ids.push((o.header.epoch, o.header.seq));
    });
    assert_eq!(ids, [(1, 0), (1, 1), (1, 2), (2, 0), (2, 1), (2, 2)]);
    complete(&h, &[3, 3]);
    assert_eq!((h.streams[0].epoch, h.streams[1].epoch), (1, 2));
}

#[test]
fn cross_process_wrap_50000() {
    let case = Case::new();
    let mut rec = case.recorder(1, 256);
    let mut child = producer("producer_cpp17")
        .args(["wrap", &case.name])
        .spawn()
        .unwrap();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        rec.poll().unwrap();
    }
    rec.finish().unwrap();
    let mut n = 0;
    let h = case.replay(|_, o| {
        assert_eq!((o.header.seq, o.header.t_source_ns), (n, 100000 + n as i64));
        assert_eq!(value(o), n as f64 + 0.125);
        if n == 0 {
            assert!(o.parents.is_empty());
        } else {
            assert_eq!(
                o.parents,
                [ParentRef {
                    stream_id: 1,
                    epoch: 1,
                    seq: n - 1
                }]
            );
        }
        n += 1;
    });
    assert_eq!(n, 50000);
    complete(&h, &[n]);
    println!(
        "256 slots, {n} frames, {} full wraps, no torn records",
        n / 256
    );
}

#[test]
fn geometry_registration_and_ownership() {
    let case = Case::new();
    let mut g = Geometry {
        lane_count: 1,
        slot_count: 2,
        slot_bytes: 136,
    };
    assert!(g.segment_bytes().is_none());
    g.slot_bytes = 128;
    g.slot_count = 3;
    assert!(g.segment_bytes().is_none());
    g.slot_count = 8;
    let rec = case.recorder(1, 8);
    assert!(Recorder::create(&case.name, &case.path, g, None).is_err());
    let p = case.probe();
    let mut bad = stream(1);
    bad.max_payload_len = 33;
    assert!(p.register(bad).is_err());
    assert!(p.register(stream(0)).is_err());
    assert!(p.register(stream(32)).is_err());
    for i in 1..=31 {
        p.register(stream(i)).unwrap();
    }
    assert!(p.register(stream(1)).is_err());
    let mut s = p.find("sensor31").unwrap();
    let mut lane = p.claim().unwrap();
    assert!(p.claim().is_err());
    assert_eq!(
        lane.emit(&mut s, 0, &[0; 9], &[], 0),
        Err(EmitError::Invalid)
    );
    lane.emit(&mut s, 0, &[0; 8], &[], 0).unwrap();
    drop(lane);
    complete(&rec.finish().unwrap(), &[1]);
}

#[test]
fn emit_latency() {
    for cpp in [true, false] {
        let case = Case::new();
        let rec = case.recorder(1, 65536);
        if cpp {
            case.run("producer_cpp17", "bench");
        } else {
            let p = case.probe();
            let mut s = p.register(stream(1)).unwrap();
            let mut lane = p.claim().unwrap();
            let mut ns = vec![0; 50000];
            for (i, n) in ns.iter_mut().enumerate() {
                let payload = (i as f64 + 0.25).to_le_bytes();
                let start = Instant::now();
                let result = lane.emit(&mut s, i as i64, &payload, &[], 0);
                *n = start.elapsed().as_nanos();
                assert!(result.unwrap().is_some());
            }
            ns.sort_unstable();
            println!("Rust n=50000 P50={} ns P99={} ns", ns[24999], ns[49499]);
        }
        complete(&rec.finish().unwrap(), &[50000]);
    }
}

#[test]
fn sigterm_drains_cli_and_unlinks() {
    let case = Case::new();
    let config = case.path.with_extension("json");
    std::fs::write(&config, CONFIG).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_plectrum-recorder"))
        .args([
            "--shm",
            &case.name,
            "--lanes",
            "1",
            "--slot-count",
            "64",
            "--out",
        ])
        .arg(&case.path)
        .arg("--config")
        .arg(&config)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    expect_line(&mut child, "ready");
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::{FileExt, PermissionsExt};
        let file = std::fs::File::open(format!("/dev/shm{}", case.name)).unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        let heartbeat = || {
            let mut bytes = [0; 8];
            file.read_exact_at(&mut bytes, 40).unwrap();
            u64::from_le_bytes(bytes)
        };
        let before = heartbeat();
        let start = Instant::now();
        while heartbeat() == before {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(heartbeat() > before);
    }
    case.run("producer_c11", "multi");
    assert!(
        Command::new("kill")
            .arg("-TERM")
            .arg(child.id().to_string())
            .status()
            .unwrap()
            .success()
    );
    assert!(child.wait().unwrap().success());
    complete(&case.replay(|_, _| {}), &[16, 32]);
}
