//! Convert between typed offline observations and plectrum.obs.v1 frames.
use crate::{Observation, ParentRef, Payload, Phase};
use anyhow::{Context, Result, ensure};
pub use plectrum_wire::OBS_HEADER_BYTES as HEADER_BYTES;
use plectrum_wire::{
    F64_VECTOR, JOINT_STATE_F64, OBS_MAGIC, ObsHeader, Observation as WireObservation, SCALAR_F64,
    TIPS_XYZ_MM,
};

pub const FLAG_PARENT_OVERFLOW: u16 = plectrum_wire::FLAG_PARENT_OVERFLOW as u16;

pub fn encode(o: &Observation) -> Result<Vec<u8>> {
    ensure!(
        o.t_emit_ns.unwrap_or(0) >= 0 && o.t_ingest_ns.unwrap_or(0) >= 0,
        "invalid timestamp"
    );
    let mut data = Vec::new();
    match &o.payload {
        Payload::ScalarF64(x) => floats(&mut data, std::slice::from_ref(x))?,
        Payload::TipsXyzMm(v) => floats(&mut data, v)?,
        Payload::F64Vector(v) => floats(&mut data, v)?,
        Payload::JointStateF64 { q, dq, effort } => {
            let n = q.len().max(dq.len()).max(effort.len());
            ensure!(n > 0, "empty joint state");
            data.extend(u32::try_from(n)?.to_le_bytes());
            let mask = u32::from(!q.is_empty())
                | u32::from(!dq.is_empty()) << 1
                | u32::from(!effort.is_empty()) << 2;
            data.extend(mask.to_le_bytes());
            for v in [q, dq, effort] {
                if !v.is_empty() {
                    ensure!(v.len() == n, "joint_count mismatch");
                    floats(&mut data, v)?;
                }
            }
        }
    }
    let header = ObsHeader {
        magic_ver: OBS_MAGIC,
        stream_id: o.id.stream_id,
        epoch: o.id.epoch,
        flags: o.flags,
        parent_count: u16::try_from(o.parents.len())?,
        seq: o.id.seq,
        t_source_ns: o.t_source_ns,
        t_emit_ns: o.t_emit_ns.unwrap_or(-1),
        t_ingest_ns: o.t_ingest_ns.unwrap_or(-1),
        payload_kind: o.payload.kind() as u16,
        phase_hint: o.phase_hint.map_or(0, |p| p as u16),
        payload_len: u32::try_from(data.len())?,
    };
    let mut out = Vec::with_capacity(HEADER_BYTES + size_of_val(o.parents.as_slice()) + data.len());
    header
        .encode(&o.parents, &data, &mut out)
        .map_err(anyhow::Error::msg)?;
    Ok(out)
}

fn floats(b: &mut Vec<u8>, v: &[f64]) -> Result<()> {
    ensure!(
        !v.is_empty() && v.iter().all(|x| x.is_finite()),
        "empty or non-finite payload"
    );
    for x in v {
        b.extend(x.to_le_bytes())
    }
    Ok(())
}

pub fn decode(b: &[u8]) -> Result<Observation> {
    let WireObservation {
        header,
        parents,
        payload: data,
    } = WireObservation::decode(b).context("invalid obs.v1 observation")?;
    let kind = header.payload_kind;
    let offset = if kind == JOINT_STATE_F64 { 8 } else { 0 };
    let mut values = data[offset..]
        .as_chunks::<8>()
        .0
        .iter()
        .copied()
        .map(f64::from_le_bytes);
    ensure!(values.clone().all(f64::is_finite), "non-finite payload");
    let payload = match kind {
        SCALAR_F64 => Payload::ScalarF64(values.next().unwrap()),
        TIPS_XYZ_MM => Payload::TipsXyzMm(std::array::from_fn(|_| values.next().unwrap())),
        F64_VECTOR => Payload::F64Vector(values.collect()),
        JOINT_STATE_F64 => {
            let n = u32::from_le_bytes(data[..4].try_into().unwrap()) as usize;
            let mask = u32::from_le_bytes(data[4..8].try_into().unwrap());
            let mut field = |bit| {
                if mask & bit != 0 {
                    values.by_ref().take(n).collect()
                } else {
                    Vec::new()
                }
            };
            Payload::JointStateF64 {
                q: field(1),
                dq: field(2),
                effort: field(4),
            }
        }
        _ => unreachable!(),
    };
    Ok(Observation {
        id: ParentRef {
            stream_id: header.stream_id,
            epoch: header.epoch,
            seq: header.seq,
        },
        flags: header.flags,
        t_source_ns: header.t_source_ns,
        t_emit_ns: (header.t_emit_ns != -1).then_some(header.t_emit_ns),
        t_ingest_ns: (header.t_ingest_ns != -1).then_some(header.t_ingest_ns),
        phase_hint: match header.phase_hint {
            0 => None,
            1 => Some(Phase::Approach),
            2 => Some(Phase::Closure),
            3 => Some(Phase::Hold),
            4 => Some(Phase::Release),
            _ => unreachable!(),
        },
        parents,
        payload,
        row: 0,
    })
}
