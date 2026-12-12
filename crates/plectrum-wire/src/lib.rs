// SPDX-License-Identifier: MIT OR Apache-2.0
//! Plectrum v1 SHM and MCAP wire contract, 64-bit little endian only.
#![forbid(unsafe_code)]
#[cfg(not(all(
    target_endian = "little",
    target_pointer_width = "64",
    target_has_atomic = "64"
)))]
compile_error!("Plectrum v1 requires little-endian 64-bit targets with atomic u64");

mod layout;
use bytemuck::{Pod, Zeroable};
pub use layout::*;
use serde::{Deserialize, Serialize};

pub const OBS_MAGIC: u32 = 0x504f_4201;
pub const OBS_HEADER_BYTES: usize = 56;
pub const OBS_ENCODING: &str = "plectrum.obs.v1";
pub const OBS_SCHEMA: &str = "plectrum.observation.v1";
pub const OBS_SCHEMA_ENCODING: &str = "plectrum.binary.v1";
pub const HEALTH_SCHEMA: &str = "plectrum.capture_health.v1";
pub const CLOCK_SCHEMA: &str = "plectrum.clock_sync.v1";
pub const CONFIG_SCHEMA: &str = "plectrum.run_config.v1";

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct ObsHeader {
    pub magic_ver: u32,
    pub stream_id: u32,
    pub epoch: u32,
    pub flags: u16,
    pub parent_count: u16,
    pub seq: u64,
    pub t_source_ns: i64,
    pub t_emit_ns: i64,
    pub t_ingest_ns: i64,
    pub payload_kind: u16,
    pub phase_hint: u16,
    pub payload_len: u32,
}

layout::layout!(
    ObsHeader,
    56,
    8,
    magic_ver = 0,
    stream_id = 4,
    epoch = 8,
    flags = 12,
    parent_count = 14,
    seq = 16,
    t_source_ns = 24,
    t_emit_ns = 32,
    t_ingest_ns = 40,
    payload_kind = 48,
    phase_hint = 50,
    payload_len = 52
);

pub fn valid_payload(kind: u16, payload: &[u8]) -> bool {
    match kind {
        SCALAR_F64 => payload.len() == 8,
        TIPS_XYZ_MM => payload.len() == 48,
        F64_VECTOR => !payload.is_empty() && payload.len().is_multiple_of(8),
        JOINT_STATE_F64 if payload.len() >= 8 => {
            let count = u32::from_le_bytes(payload[..4].try_into().unwrap());
            let mask = u32::from_le_bytes(payload[4..8].try_into().unwrap());
            count > 0
                && (1..=7).contains(&mask)
                && payload.len() == 8 + 8 * count as usize * mask.count_ones() as usize
        }
        _ => false,
    }
}

impl ObsHeader {
    fn valid(&self, parents: usize, payload: &[u8]) -> bool {
        self.magic_ver == OBS_MAGIC
            && self.stream_id != 0
            && self.flags & !u16::from(FLAG_PARENT_OVERFLOW) == 0
            && self.phase_hint <= 4
            && self.t_source_ns >= 0
            && self.t_emit_ns >= -1
            && self.t_ingest_ns >= -1
            && self.parent_count as usize == parents
            && self.payload_len as usize == payload.len()
            && valid_payload(self.payload_kind, payload)
    }

    /// Reuses the recorder's private message buffer.
    pub fn encode(
        &self,
        parents: &[ParentRef],
        payload: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<(), &'static str> {
        if !self.valid(parents.len(), payload) || parents.iter().any(|p| p.stream_id == 0) {
            return Err("invalid observation");
        }
        out.clear();
        out.extend_from_slice(bytemuck::bytes_of(self));
        out.extend_from_slice(bytemuck::cast_slice(parents));
        out.extend_from_slice(payload);
        Ok(())
    }
}

#[derive(Debug)]
pub struct Observation<'a> {
    pub header: ObsHeader,
    pub parents: Vec<ParentRef>,
    pub payload: &'a [u8],
}

impl<'a> Observation<'a> {
    pub fn decode(data: &'a [u8]) -> Option<Self> {
        let header: ObsHeader = bytemuck::pod_read_unaligned(data.get(..OBS_HEADER_BYTES)?);
        let count = header.parent_count as usize;
        let tail = OBS_HEADER_BYTES + count * size_of::<ParentRef>();
        let payload = data.get(tail..)?;
        if !header.valid(count, payload) {
            return None;
        }
        let parents = data[OBS_HEADER_BYTES..tail]
            .as_chunks::<{ size_of::<ParentRef>() }>()
            .0
            .iter()
            .map(|p| bytemuck::pod_read_unaligned(p))
            .collect::<Vec<ParentRef>>();
        if parents.iter().any(|p| p.stream_id == 0) {
            return None;
        }
        Some(Self {
            header,
            parents,
            payload,
        })
    }
}

/// Preserve the caller's run.json verbatim, including unknown provenance fields.
pub type RunConfig = serde_json::value::RawValue;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClockSync {
    pub clock_domain_id: u32,
    pub clock_domain: String,
    pub ref_domain: String,
    pub offset_ns: i64,
    pub uncertainty_ns: u64,
    #[serde(default)]
    pub t_sample_ns: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CaptureHealth {
    pub schema: String,
    pub session_epoch: u64,
    pub finalized: bool,
    #[serde(default)]
    pub unattributed_drops: u64,
    #[serde(default)]
    pub rejected_frames: u64,
    pub streams: Vec<StreamHealth>,
}

impl CaptureHealth {
    pub fn complete(&self) -> bool {
        self.finalized
            && self.unattributed_drops == 0
            && self.rejected_frames == 0
            && self.streams.iter().all(|s| {
                s.probe_dropped_count == 0
                    && s.persisted_count == s.produced_count
                    && s.seq_gaps.is_empty()
            })
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema != HEALTH_SCHEMA {
            return Err("invalid capture_health schema".into());
        }
        for s in &self.streams {
            if s.seq_gaps.iter().any(|[lo, hi]| lo > hi) {
                return Err(format!("invalid seq_gaps for {}", s.name));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StreamHealth {
    pub stream_id: u32,
    pub name: String,
    pub epoch: u32,
    // M1 also accepted absent endpoints. The recorder supplies both for observed streams.
    pub produced_first_seq: Option<u64>,
    pub produced_last_seq: Option<u64>,
    pub produced_count: u64,
    pub probe_dropped_count: u64,
    pub consumed_count: u64,
    pub persisted_count: u64,
    /// Inclusive missing sequence intervals in ascending order.
    pub seq_gaps: Vec<[u64; 2]>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unaligned_little_endian_message_and_bad_lengths() {
        let header = ObsHeader {
            magic_ver: OBS_MAGIC,
            stream_id: 3,
            epoch: 8,
            flags: 1,
            parent_count: 1,
            seq: 1 << 40,
            t_source_ns: 10,
            t_emit_ns: -1,
            t_ingest_ns: 20,
            payload_kind: SCALAR_F64,
            phase_hint: 4,
            payload_len: 8,
        };
        let parent = ParentRef {
            stream_id: 2,
            epoch: 7,
            seq: u64::MAX,
        };
        let payload = 1.25_f64.to_le_bytes();
        let mut data = Vec::new();
        header.encode(&[parent], &payload, &mut data).unwrap();
        assert_eq!(data.len(), 80);
        assert_eq!(&data[0..4], &[1, 0x42, 0x4f, 0x50]);
        assert_eq!(&data[56..64], &[2, 0, 0, 0, 7, 0, 0, 0]);
        for n in 0..80 {
            assert!(Observation::decode(&data[..n]).is_none());
        }
        data.insert(0, 0);
        let obs = Observation::decode(&data[1..]).unwrap();
        assert_eq!(
            (obs.header, obs.parents.as_slice(), obs.payload),
            (header, &[parent][..], &payload[..])
        );
        for pos in [0, 14, 52] {
            data[pos + 1] ^= 255;
            assert!(Observation::decode(&data[1..]).is_none());
            data[pos + 1] ^= 255;
        }
    }

    #[test]
    fn payload_shapes_and_legacy_health() {
        assert!(valid_payload(TIPS_XYZ_MM, &[0; 48]));
        assert!(valid_payload(F64_VECTOR, &[0; 16]));
        let mut joints = [0; 40];
        joints[0] = 2;
        joints[4] = 5;
        assert!(valid_payload(JOINT_STATE_F64, &joints));
        joints[4] = 8;
        assert!(!valid_payload(JOINT_STATE_F64, &joints));
        let h: CaptureHealth = serde_json::from_str(r#"{"schema":"plectrum.capture_health.v1","session_epoch":1,"finalized":true,"streams":[]}"#).unwrap();
        assert_eq!((h.rejected_frames, h.unattributed_drops), (0, 0));
    }
}
