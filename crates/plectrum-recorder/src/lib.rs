//! POSIX SHM sidecar. Poll periodically, stop producers, then call finish.
//! Dropping the recorder without finish never emits a finalized health record.
#![deny(unsafe_code)]
mod command;
#[allow(unsafe_code)]
mod shm;
pub use command::RecordArgs;
use mcap::{Writer, records::MessageHeader};
use plectrum_wire::*;
use shm::{Segment, monotonic_ns};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
type Output = Writer<BufWriter<File>>;
type Key = (u32, u32);

#[derive(Default)]
struct LaneStats {
    first: Option<Key>,
    mixed: bool,
    attributed: u64,
}

pub struct Recorder {
    shm: Segment,
    geometry: Geometry,
    session_epoch: u64,
    writer: Output,
    schema: u16,
    clock_channel: u16,
    health_channel: u16,
    registered: usize,
    streams: [Option<(StreamRegEntry, u16)>; MAX_STREAMS + 1],
    stats: BTreeMap<Key, StreamHealth>,
    lanes: Vec<LaneStats>,
    rejected: u64,
    slot: Vec<u8>,
    message: Vec<u8>,
}

fn json_channel(w: &mut Output, topic: &str, schema: &str) -> Result<u16> {
    let id = w.add_schema(schema, "jsonschema", br#"{"type":"object"}"#)?;
    Ok(w.add_channel(id, topic, "json", &BTreeMap::new())?)
}

fn json(w: &mut Output, channel_id: u16, value: &impl serde::Serialize) -> Result<()> {
    let now = monotonic_ns() as u64;
    let header = MessageHeader {
        channel_id,
        sequence: 0,
        log_time: now,
        publish_time: now,
    };
    w.write_to_known_channel(&header, &serde_json::to_vec(value)?)?;
    Ok(())
}

fn add_stream(w: &mut Output, schema: u16, r: &StreamRegEntry) -> Result<u16> {
    let name = text(&r.name).unwrap();
    let role = if r.role == STAGE { "stage" } else { "feedback" };
    let kind = match r.payload_kind {
        SCALAR_F64 => "scalar_f64",
        TIPS_XYZ_MM => "tips_xyz_mm",
        F64_VECTOR => "f64_vector",
        JOINT_STATE_F64 => "joint_state_f64",
        _ => unreachable!(), // validated on the private descriptor
    };
    let metadata = BTreeMap::from([
        ("plectrum.stream_id".into(), r.stream_id.to_string()),
        ("plectrum.name".into(), name.into()),
        ("plectrum.role".into(), role.into()),
        ("plectrum.payload_kind".into(), kind.into()),
        ("plectrum.unit".into(), text(&r.unit).unwrap().into()),
        ("plectrum.frame".into(), text(&r.frame).unwrap().into()),
        (
            "plectrum.clock_domain".into(),
            text(&r.clock_domain).unwrap().into(),
        ),
        (
            "plectrum.clock_domain_id".into(),
            r.clock_domain_id.to_string(),
        ),
    ]);
    Ok(w.add_channel(
        schema,
        &format!("/plectrum/stream/{name}"),
        OBS_ENCODING,
        &metadata,
    )?)
}

impl Recorder {
    /// Creates a new session and a new output. Existing evidence is never truncated.
    pub fn create(
        name: &str,
        out: impl AsRef<Path>,
        geometry: Geometry,
        config: Option<&RunConfig>,
    ) -> Result<Self> {
        let session_epoch = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos() as u64;
        let shm = Segment::create(name, geometry, session_epoch)?;
        let mut writer = mcap::WriteOptions::new()
            .compression(None)
            .create(BufWriter::new(File::create_new(out)?))?;
        let schema = writer.add_schema(OBS_SCHEMA, OBS_SCHEMA_ENCODING, b"")?;
        let cfg = json_channel(&mut writer, "/plectrum/run_config", CONFIG_SCHEMA)?;
        if let Some(config) = config {
            json(&mut writer, cfg, &config)?;
        }
        let clock_channel = json_channel(&mut writer, "/plectrum/clock_sync", CLOCK_SCHEMA)?;
        let health_channel = json_channel(&mut writer, "/plectrum/capture_health", HEALTH_SCHEMA)?;
        writer.flush()?;
        Ok(Self {
            shm,
            geometry,
            session_epoch,
            writer,
            schema,
            clock_channel,
            health_channel,
            registered: 0,
            streams: [None; MAX_STREAMS + 1],
            stats: BTreeMap::new(),
            lanes: (0..geometry.lane_count)
                .map(|_| LaneStats::default())
                .collect(),
            rejected: 0,
            slot: vec![0; geometry.slot_bytes as usize],
            message: Vec::new(),
        })
    }

    fn refresh(&mut self) -> Result<()> {
        while let Some(r) = self.shm.entry(self.registered) {
            self.registered += 1;
            if !r.valid(self.geometry.slot_bytes)
                || self.streams.iter().flatten().any(|(prev, _)| {
                    prev.stream_id == r.stream_id || text(&prev.name) == text(&r.name)
                })
            {
                continue;
            }
            let channel = add_stream(&mut self.writer, self.schema, &r)?;
            if !self
                .streams
                .iter()
                .flatten()
                .any(|(prev, _)| prev.clock_domain_id == r.clock_domain_id)
            {
                let name = text(&r.clock_domain).unwrap();
                json(
                    &mut self.writer,
                    self.clock_channel,
                    &ClockSync {
                        clock_domain_id: r.clock_domain_id,
                        clock_domain: name.into(),
                        ref_domain: name.into(),
                        offset_ns: 0,
                        uncertainty_ns: 0,
                        t_sample_ns: monotonic_ns(),
                    },
                )?;
            }
            self.streams[r.stream_id as usize] = Some((r, channel));
        }
        Ok(())
    }

    /// At most one ring per lane per pass so a busy producer cannot starve others.
    /// Returns the number of slots released, including rejected frames.
    pub fn poll(&mut self) -> Result<usize> {
        self.shm.heartbeat();
        self.refresh()?;
        let mut count = 0;
        for i in 0..self.lanes.len() {
            for _ in 0..self.geometry.slot_count {
                if !self.shm.copy_next(i, &mut self.slot)? {
                    break;
                }
                count += 1;
                if !self.record(i)? {
                    self.rejected += 1;
                }
            }
        }
        Ok(count)
    }

    fn record(&mut self, lane: usize) -> Result<bool> {
        let now = monotonic_ns();
        let h = SlotHeader::read(&self.slot).unwrap();
        let id = h.stream_id as usize;
        if !(1..=MAX_STREAMS).contains(&id) || h.parent_count as usize > MAX_PARENTS {
            return Ok(false);
        }
        // A producer may have registered and published during this poll.
        if self.streams[id].is_none() {
            self.refresh()?;
        }
        let Some((r, channel_id)) = self.streams[id] else {
            return Ok(false);
        };
        if h.payload_len > r.max_payload_len || h.payload_kind != r.payload_kind {
            return Ok(false);
        }
        let header = ObsHeader {
            magic_ver: OBS_MAGIC,
            stream_id: h.stream_id,
            epoch: h.epoch,
            flags: (h.flags & 0x0f) as u16,
            parent_count: h.parent_count as u16,
            seq: h.seq,
            t_source_ns: h.t_source_ns,
            t_emit_ns: -1,
            t_ingest_ns: now,
            payload_kind: h.payload_kind,
            phase_hint: (h.flags >> 4) as u16,
            payload_len: h.payload_len,
        };
        let parents = &h.parents[..h.parent_count as usize];
        let payload = &self.slot[SLOT_HEADER_BYTES..SLOT_HEADER_BYTES + h.payload_len as usize];
        if header.encode(parents, payload, &mut self.message).is_err() {
            return Ok(false);
        }

        let key = (h.stream_id, h.epoch);
        let stats = self.stats.entry(key).or_insert_with(|| StreamHealth {
            stream_id: h.stream_id,
            name: text(&r.name).unwrap().into(),
            epoch: h.epoch,
            produced_first_seq: Some(h.seq),
            produced_last_seq: Some(h.seq),
            produced_count: 0,
            probe_dropped_count: 0,
            consumed_count: 0,
            persisted_count: 0,
            seq_gaps: Vec::new(),
        });
        let Some(produced) = h
            .seq
            .checked_sub(stats.produced_first_seq.unwrap())
            .and_then(|n| n.checked_add(1))
        else {
            return Ok(false);
        };
        if produced <= stats.produced_count {
            return Ok(false);
        }
        let lane_stats = &mut self.lanes[lane];
        if *lane_stats.first.get_or_insert(key) != key {
            lane_stats.mixed = true;
        }
        let gap = produced - stats.produced_count - 1;
        if gap != 0 {
            stats
                .seq_gaps
                .push([stats.produced_last_seq.unwrap() + 1, h.seq - 1]);
            // Invalid slots can create gaps too. Never debit more drops than
            // the producer has actually reported on this lane.
            let drops = gap.min(self.shm.drops(lane).saturating_sub(lane_stats.attributed));
            stats.probe_dropped_count += drops;
            lane_stats.attributed += drops;
        }
        stats.produced_last_seq = Some(h.seq);
        stats.produced_count = produced;
        stats.consumed_count += 1;
        let message = MessageHeader {
            channel_id,
            sequence: h.seq as u32,
            log_time: now as u64,
            publish_time: h.t_source_ns as u64,
        };
        self.writer
            .write_to_known_channel(&message, &self.message)?;
        stats.persisted_count += 1;
        Ok(true)
    }

    /// Close the current MCAP chunk without declaring the session complete.
    pub fn flush(&mut self) -> Result<()> {
        self.writer.flush()?;
        Ok(())
    }

    /// Stop producers first. Only a normal drain and successful chunk flush
    /// can emit a health trailer. Integrity failures remain separate counters.
    pub fn finish(mut self) -> Result<CaptureHealth> {
        while self.poll()? != 0 {}
        self.flush()?;
        let mut unattributed_drops = 0u64;
        for (i, lane) in self.lanes.iter().enumerate() {
            let tail = self.shm.drops(i).saturating_sub(lane.attributed);
            if tail == 0 {
                continue;
            }
            if !lane.mixed
                && let Some(key) = lane.first
            {
                let s = self.stats.get_mut(&key).unwrap();
                let previous = s.produced_last_seq.unwrap();
                if let (Some(last), Some(count)) = (
                    previous.checked_add(tail),
                    s.produced_count.checked_add(tail),
                ) {
                    s.seq_gaps.push([previous + 1, last]);
                    s.produced_last_seq = Some(last);
                    s.produced_count = count;
                    s.probe_dropped_count += tail;
                    continue;
                }
            }
            unattributed_drops = unattributed_drops.saturating_add(tail);
        }
        let health = CaptureHealth {
            schema: HEALTH_SCHEMA.into(),
            session_epoch: self.session_epoch,
            finalized: true,
            unattributed_drops,
            rejected_frames: self.rejected,
            streams: self.stats.into_values().collect(),
        };
        json(&mut self.writer, self.health_channel, &health)?;
        self.writer.finish()?;
        let mut output = self.writer.into_inner();
        output.flush()?;
        output.get_ref().sync_all()?;
        Ok(health)
    }
}
