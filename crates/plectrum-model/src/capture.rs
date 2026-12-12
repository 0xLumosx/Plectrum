use crate::{Observation, Run, Stream, wire};
use anyhow::{Context, Result, bail, ensure};
use mcap::{Channel, McapError, io::MessageReader, records::MessageHeader};
use plectrum_wire::{
    CLOCK_SCHEMA, CONFIG_SCHEMA, ClockSync, HEALTH_SCHEMA, OBS_ENCODING, OBS_SCHEMA,
    OBS_SCHEMA_ENCODING,
};
pub use plectrum_wire::{CaptureHealth, StreamHealth, StreamHealth as HealthStream};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{Read, Seek, Write},
};

#[derive(Default, Debug)]
pub struct Manifest {
    pub run_config: Option<Value>,
    pub streams: BTreeMap<u32, Stream>,
    pub clock_sync: BTreeMap<u32, ClockSync>,
    pub health: Option<CaptureHealth>,
    pub messages: usize,
    pub truncated: bool,
}

impl Manifest {
    pub fn capture_complete(&self) -> bool {
        self.health.as_ref().is_some_and(CaptureHealth::complete)
    }
}

const PREFIX: &str = "/plectrum/stream/";

fn metadata(s: &Stream) -> BTreeMap<String, String> {
    let fields = serde_json::to_value(s).unwrap();
    [
        "stream_id",
        "name",
        "role",
        "payload_kind",
        "unit",
        "frame",
        "clock_domain",
        "clock_domain_id",
    ]
    .into_iter()
    .map(|key| {
        let v = &fields[key];
        (
            format!("plectrum.{key}"),
            v.as_str().map_or_else(|| v.to_string(), String::from),
        )
    })
    .collect()
}

fn stream_channel(ch: &Channel) -> Result<Stream> {
    ensure!(
        ch.message_encoding == OBS_ENCODING
            && ch
                .schema
                .as_ref()
                .is_some_and(|s| s.name == OBS_SCHEMA && s.encoding == OBS_SCHEMA_ENCODING),
        "invalid observation channel schema"
    );
    let field = |k: &str| {
        ch.metadata
            .get(&format!("plectrum.{k}"))
            .cloned()
            .with_context(|| format!("missing plectrum.{k}"))
    };
    let s = Stream {
        stream_id: field("stream_id")?.parse()?,
        name: field("name")?,
        role: serde_json::from_value(Value::String(field("role")?))?,
        payload_kind: serde_json::from_value(Value::String(field("payload_kind")?))?,
        unit: field("unit")?,
        frame: field("frame")?,
        clock_domain: field("clock_domain")?,
        clock_domain_id: field("clock_domain_id")?.parse()?,
        upstream: vec![],
        stamp_lineage: false,
        contract: None,
        joint_names: vec![],
        window: Default::default(),
    };
    ensure!(
        ch.topic == format!("{PREFIX}{}", s.name) && !s.name.is_empty(),
        "topic/name mismatch"
    );
    Ok(s)
}

fn times(o: &Observation) -> (u64, u64) {
    (
        o.t_ingest_ns.unwrap_or(o.t_source_ns) as u64,
        o.t_emit_ns.unwrap_or(o.t_source_ns) as u64,
    )
}

/// Consume file order without materializing a recording. Complete messages preceding an
/// interrupted chunk remain usable, but the tail can never establish a pass.
pub fn read_mcap(
    input: impl Read,
    mut on_frame: impl FnMut(&Manifest, Observation) -> Result<()>,
) -> Result<Manifest> {
    let mut info = Manifest::default();
    let mut channels = BTreeMap::new();
    let options = mcap::sans_io::LinearReaderOptions::default()
        .with_validate_chunk_crcs(true)
        .with_validate_data_section_crc(true)
        .with_validate_summary_section_crc(true);
    for result in MessageReader::new_with_options(input, options) {
        let msg = match result {
            Ok(m) => m,
            Err(McapError::UnexpectedEof) if info.messages > 0 => {
                info.truncated = true;
                break;
            }
            Err(McapError::Io(e)) => return Err(e.into()),
            Err(e) => return Err(e.into()),
        };
        info.messages += 1;
        let ch = &msg.channel;
        if ch.topic.starts_with(PREFIX) {
            if let std::collections::btree_map::Entry::Vacant(entry) = channels.entry(ch.id) {
                let s = stream_channel(ch)?;
                let id = s.stream_id;
                ensure!(
                    info.streams.get(&id).is_none_or(|prev| prev == &s),
                    "conflicting stream metadata"
                );
                info.streams.insert(id, s);
                entry.insert(id);
            }
            let mut o = wire::decode(&msg.data)
                .with_context(|| format!("trace.mcap message {}", info.messages))?;
            let s = &info.streams[&channels[&ch.id]];
            ensure!(
                o.id.stream_id == s.stream_id && o.payload.kind() == s.payload_kind,
                "frame/metadata mismatch"
            );
            ensure!(
                times(&o) == (msg.log_time, msg.publish_time),
                "log_time/publish_time mismatch"
            );
            o.row = info.messages;
            on_frame(&info, o)?;
            continue;
        }
        let Some(name) = ch.topic.strip_prefix("/plectrum/") else {
            continue;
        };
        let schema = match name {
            "run_config" => CONFIG_SCHEMA,
            "clock_sync" => CLOCK_SCHEMA,
            "capture_health" => HEALTH_SCHEMA,
            _ => bail!("unknown control channel {name}"),
        };
        ensure!(
            ch.message_encoding == "json"
                && ch
                    .schema
                    .as_ref()
                    .is_some_and(|s| s.encoding == "jsonschema" && s.name == schema),
            "invalid {name} schema"
        );
        match name {
            "run_config" => info.run_config = Some(serde_json::from_slice(&msg.data)?),
            "clock_sync" => {
                let c: ClockSync = serde_json::from_slice(&msg.data)?;
                info.clock_sync.insert(c.clock_domain_id, c);
            }
            "capture_health" => {
                let h: CaptureHealth = serde_json::from_slice(&msg.data)?;
                h.validate().map_err(anyhow::Error::msg)?;
                if h.finalized || !info.health.as_ref().is_some_and(|v| v.finalized) {
                    info.health = Some(h)
                }
            }
            _ => unreachable!(),
        }
    }
    Ok(info)
}

pub fn write_mcap<W: Write + Seek>(
    out: W,
    run: &Run,
    frames: impl IntoIterator<Item = impl std::borrow::Borrow<Observation>>,
    health: Option<&CaptureHealth>,
) -> Result<()> {
    let mut writer = mcap::Writer::new(out)?;
    let schema = writer.add_schema(OBS_SCHEMA, OBS_SCHEMA_ENCODING, b"")?;
    let mut channels = BTreeMap::new();
    for s in &run.streams {
        let id = writer.add_channel(
            schema,
            &format!("{PREFIX}{}", s.name),
            OBS_ENCODING,
            &metadata(s),
        )?;
        channels.insert(s.stream_id, (id, s.payload_kind));
    }
    let mut control = |name: &str, schema: &str| -> Result<u16> {
        let schema = writer.add_schema(schema, "jsonschema", br#"{"type":"object"}"#)?;
        Ok(writer.add_channel(
            schema,
            &format!("/plectrum/{name}"),
            "json",
            &BTreeMap::new(),
        )?)
    };
    let config = control("run_config", CONFIG_SCHEMA)?;
    let sync = control("clock_sync", CLOCK_SCHEMA)?;
    let health_channel = control("capture_health", HEALTH_SCHEMA)?;
    let header = |channel_id, sequence, t| MessageHeader {
        channel_id,
        sequence,
        log_time: t,
        publish_time: t,
    };
    writer.write_to_known_channel(&header(config, 0, 0), &serde_json::to_vec(run)?)?;
    for (i, c) in run.clocks.iter().enumerate() {
        writer.write_to_known_channel(
            &header(sync, i as u32, c.t_sample_ns as u64),
            &serde_json::to_vec(c)?,
        )?;
    }
    let mut last = 0;
    for item in frames {
        let o = item.borrow();
        let &(channel_id, kind) = channels.get(&o.id.stream_id).context("unknown stream_id")?;
        ensure!(kind == o.payload.kind(), "payload_kind mismatch");
        let (log_time, publish_time) = times(o);
        last = last.max(log_time);
        writer.write_to_known_channel(
            &MessageHeader {
                channel_id,
                sequence: o.id.seq as u32,
                log_time,
                publish_time,
            },
            &wire::encode(o)?,
        )?;
    }
    if let Some(h) = health {
        h.validate().map_err(anyhow::Error::msg)?;
        writer.write_to_known_channel(&header(health_channel, 0, last), &serde_json::to_vec(h)?)?;
    }
    writer.finish()?;
    Ok(())
}
