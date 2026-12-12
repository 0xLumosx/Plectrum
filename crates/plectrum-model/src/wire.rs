//! Frozen plectrum.obs.v1 body. Offsets are independent of Rust struct layout.
use crate::{Observation, ParentRef, Payload, Phase};
use anyhow::{Result, bail, ensure};

const MAGIC: u32 = 0x504f_4201;
pub const HEADER_BYTES: usize = 56;
pub const FLAG_PARENT_OVERFLOW: u16 = 1;

fn validate(o: &Observation) -> Result<()> {
    ensure!(
        o.id.stream_id != 0 && o.parents.iter().all(|p| p.stream_id != 0),
        "invalid stream_id"
    );
    ensure!(o.flags & !FLAG_PARENT_OVERFLOW == 0, "unknown flags");
    ensure!(
        o.t_source_ns >= 0 && o.t_emit_ns.unwrap_or(0) >= 0 && o.t_ingest_ns.unwrap_or(0) >= 0,
        "invalid timestamp"
    );
    Ok(())
}

pub fn encode(o: &Observation) -> Result<Vec<u8>> {
    validate(o)?;
    let mut b = Vec::with_capacity(HEADER_BYTES + 16 * o.parents.len() + 8);
    b.extend(MAGIC.to_le_bytes());
    b.extend(o.id.stream_id.to_le_bytes());
    b.extend(o.id.epoch.to_le_bytes());
    b.extend(o.flags.to_le_bytes());
    b.extend(u16::try_from(o.parents.len())?.to_le_bytes());
    b.extend(o.id.seq.to_le_bytes());
    b.extend(o.t_source_ns.to_le_bytes());
    b.extend(o.t_emit_ns.unwrap_or(-1).to_le_bytes());
    b.extend(o.t_ingest_ns.unwrap_or(-1).to_le_bytes());
    b.extend((o.payload.kind() as u16).to_le_bytes());
    b.extend(o.phase_hint.map_or(0, |p| p as u16).to_le_bytes());
    b.extend([0; 4]);
    for p in &o.parents {
        b.extend(p.stream_id.to_le_bytes());
        b.extend(p.epoch.to_le_bytes());
        b.extend(p.seq.to_le_bytes());
    }
    let start = b.len();
    match &o.payload {
        Payload::ScalarF64(x) => floats(&mut b, std::slice::from_ref(x))?,
        Payload::TipsXyzMm(v) => floats(&mut b, v)?,
        Payload::F64Vector(v) => floats(&mut b, v)?,
        Payload::JointStateF64 { q, dq, effort } => {
            let n = q.len().max(dq.len()).max(effort.len());
            ensure!(n > 0, "empty joint state");
            b.extend(u32::try_from(n)?.to_le_bytes());
            let mask = u32::from(!q.is_empty())
                | u32::from(!dq.is_empty()) << 1
                | u32::from(!effort.is_empty()) << 2;
            b.extend(mask.to_le_bytes());
            for v in [q, dq, effort] {
                if !v.is_empty() {
                    ensure!(v.len() == n, "joint_count mismatch");
                    floats(&mut b, v)?;
                }
            }
        }
    }
    let len = u32::try_from(b.len() - start)?;
    b[52..56].copy_from_slice(&len.to_le_bytes());
    Ok(b)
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

fn word<const N: usize>(b: &[u8], offset: usize) -> [u8; N] {
    b[offset..offset + N].try_into().unwrap()
}
fn u32_at(b: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(word(b, offset))
}
fn u16_at(b: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(word(b, offset))
}

pub fn decode(b: &[u8]) -> Result<Observation> {
    ensure!(
        b.len() >= HEADER_BYTES && u32_at(b, 0) == MAGIC,
        "invalid obs.v1 header"
    );
    let start = HEADER_BYTES + 16 * usize::from(u16_at(b, 14));
    let len = u32_at(b, 52) as usize;
    ensure!(
        b.len() == start + len && len > 0 && len.is_multiple_of(8),
        "invalid payload_len or parent_count"
    );
    let parents = b[HEADER_BYTES..start]
        .as_chunks::<16>()
        .0
        .iter()
        .map(|p| ParentRef {
            stream_id: u32_at(p, 0),
            epoch: u32_at(p, 4),
            seq: u64::from_le_bytes(word(p, 8)),
        })
        .collect();
    let data = &b[start..];
    fn read(v: &[u8]) -> impl Iterator<Item = f64> + '_ {
        v.as_chunks::<8>().0.iter().copied().map(f64::from_le_bytes)
    }
    let kind = u16_at(b, 48);
    ensure!(
        read(&data[if kind == 4 { 8 } else { 0 }..]).all(f64::is_finite),
        "non-finite payload"
    );
    let payload = match kind {
        1 if len == 8 => Payload::ScalarF64(f64::from_le_bytes(word(data, 0))),
        2 if len == 48 => Payload::TipsXyzMm(std::array::from_fn(|i| {
            f64::from_le_bytes(word(data, i * 8))
        })),
        3 => Payload::F64Vector(read(data).collect()),
        4 => {
            let n = u32_at(data, 0) as usize;
            let mask = u32_at(data, 4);
            ensure!(
                n > 0 && (1..=7).contains(&mask) && len == 8 + 8 * n * mask.count_ones() as usize,
                "invalid joint_count or field_mask"
            );
            let mut it = read(&data[8..]);
            let mut field = |bit: u32| {
                if mask & bit != 0 {
                    it.by_ref().take(n).collect()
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
        _ => bail!("invalid payload_kind or length"),
    };
    let timestamp = |i| i64::from_le_bytes(word(b, i));
    let optional = |i| (timestamp(i) != -1).then(|| timestamp(i));
    let o = Observation {
        id: ParentRef {
            stream_id: u32_at(b, 4),
            epoch: u32_at(b, 8),
            seq: u64::from_le_bytes(word(b, 16)),
        },
        flags: u16_at(b, 12),
        t_source_ns: timestamp(24),
        t_emit_ns: optional(32),
        t_ingest_ns: optional(40),
        phase_hint: match u16_at(b, 50) {
            0 => None,
            1 => Some(Phase::Approach),
            2 => Some(Phase::Closure),
            3 => Some(Phase::Hold),
            4 => Some(Phase::Release),
            _ => bail!("invalid phase_hint"),
        },
        parents,
        payload,
        row: 0,
    };
    validate(&o)?;
    Ok(o)
}
