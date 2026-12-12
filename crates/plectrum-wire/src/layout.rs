//! The shared ABI contains only integers and byte arrays. Never map a Rust
//! reference to a shared header. Load counters atomically and snapshot fields.
use bytemuck::{Pod, Zeroable};
use serde::{Deserialize, Serialize};

pub const MAGIC: [u8; 8] = *b"PLCTRM01";
pub const ABI_MAJOR: u16 = 1;
pub const ABI_MINOR: u16 = 0;
pub const SEGMENT_BYTES: usize = 4096;
pub const LANE_BYTES: usize = 384;
pub const SLOT_HEADER_BYTES: usize = 96;
pub const MAX_STREAMS: usize = 31;
pub const MAX_PARENTS: usize = 4;
pub const FLAG_PARENT_OVERFLOW: u8 = 1;
pub const FREE: u32 = 0;
pub const CLAIMED: u32 = 1;
pub const DRAINING: u32 = 2;
pub const STAGE: u16 = 1;
pub const FEEDBACK: u16 = 2;
pub const SCALAR_F64: u16 = 1;
pub const TIPS_XYZ_MM: u16 = 2;
pub const F64_VECTOR: u16 = 3;
pub const JOINT_STATE_F64: u16 = 4;

#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct StreamRegEntry {
    pub stream_id: u32,
    pub role: u16,
    pub payload_kind: u16,
    pub max_payload_len: u32,
    pub clock_domain_id: u32,
    pub name: [u8; 32],
    pub unit: [u8; 16],
    pub frame: [u8; 32],
    pub clock_domain: [u8; 32],
}

pub fn text(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes.split_at(bytes.iter().position(|&x| x == 0)?).0).ok()
}

pub fn c_string<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() >= N || s.contains('\0') {
        return None;
    }
    let mut bytes = [0; N];
    bytes[..s.len()].copy_from_slice(s.as_bytes());
    Some(bytes)
}

impl StreamRegEntry {
    pub fn valid(&self, slot_bytes: u32) -> bool {
        (1..=MAX_STREAMS as u32).contains(&self.stream_id)
            && matches!(self.role, STAGE | FEEDBACK)
            && (SCALAR_F64..=JOINT_STATE_F64).contains(&self.payload_kind)
            && self.max_payload_len as usize + SLOT_HEADER_BYTES <= slot_bytes as usize
            && text(&self.name).is_some_and(|s| !s.is_empty())
            && text(&self.unit).is_some()
            && text(&self.frame).is_some()
            && text(&self.clock_domain).is_some()
    }
}

#[repr(C)]
pub struct SegmentHeader {
    pub magic: [u8; 8],
    pub abi_major: u16,
    pub abi_minor: u16,
    pub header_bytes: u32,
    pub lane_count: u32,
    pub slot_bytes: u32,
    pub slot_count: u32,
    pub max_streams: u32,
    pub session_epoch: u64,
    pub sidecar_heartbeat_ns: u64,
    pub registered_stream_count: u64,
    pub reserved_hdr: [u8; 72],
    pub streams: [StreamRegEntry; MAX_STREAMS],
}

#[repr(C, align(128))]
pub struct LaneHeader {
    pub state: u32,
    pub owner_pid: u32,
    pub owner_tid: u32,
    pub generation: u32,
    pub pad_ctrl: [u8; 112],
    pub write_pos: u64,
    pub dropped_total: u64,
    pub pad_prod: [u8; 112],
    pub read_pos: u64,
    pub consumer_state: u32,
    pub pad_cons: [u8; 116],
}

#[repr(C)]
#[derive(
    Clone,
    Copy,
    Default,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    Pod,
    Zeroable,
)]
pub struct ParentRef {
    pub stream_id: u32,
    pub epoch: u32,
    pub seq: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct SlotHeader {
    pub stream_id: u32,
    pub epoch: u32,
    pub seq: u64,
    pub t_source_ns: i64,
    pub payload_len: u32,
    pub payload_kind: u16,
    pub parent_count: u8,
    pub flags: u8,
    pub parents: [ParentRef; MAX_PARENTS],
}

impl SlotHeader {
    /// Only call on a private copy of a slot.
    pub fn read(slot: &[u8]) -> Option<Self> {
        Some(bytemuck::pod_read_unaligned(slot.get(..SLOT_HEADER_BYTES)?))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub lane_count: u32,
    pub slot_bytes: u32,
    pub slot_count: u32,
}

impl Geometry {
    pub fn segment_bytes(self) -> Option<usize> {
        if self.lane_count == 0
            || self.slot_bytes < 128
            || !self.slot_bytes.is_multiple_of(8)
            || !self.slot_count.is_power_of_two()
            || !self.lane_bytes().is_multiple_of(128)
        {
            return None;
        }
        self.lane_bytes()
            .checked_mul(self.lane_count as usize)?
            .checked_add(SEGMENT_BYTES)
            .filter(|&n| n <= isize::MAX as usize)
    }

    pub fn lane_bytes(self) -> usize {
        LANE_BYTES + self.slot_count as usize * self.slot_bytes as usize
    }

    pub fn slot_offset(self, pos: u64) -> usize {
        LANE_BYTES + (pos as usize & (self.slot_count as usize - 1)) * self.slot_bytes as usize
    }
}

macro_rules! layout {
    ($ty:ty, $size:expr, $align:expr, $($field:ident = $offset:expr),+ $(,)?) => {
        const _: () = {
            assert!(size_of::<$ty>() == $size);
            assert!(align_of::<$ty>() == $align);
            $(assert!(std::mem::offset_of!($ty, $field) == $offset);)+
        };
    };
}
pub(crate) use layout;

layout!(
    SegmentHeader,
    4096,
    8,
    magic = 0,
    abi_major = 8,
    abi_minor = 10,
    header_bytes = 12,
    lane_count = 16,
    slot_bytes = 20,
    slot_count = 24,
    max_streams = 28,
    session_epoch = 32,
    sidecar_heartbeat_ns = 40,
    registered_stream_count = 48,
    reserved_hdr = 56,
    streams = 128
);
layout!(
    StreamRegEntry,
    128,
    8,
    stream_id = 0,
    role = 4,
    payload_kind = 6,
    max_payload_len = 8,
    clock_domain_id = 12,
    name = 16,
    unit = 48,
    frame = 64,
    clock_domain = 96
);
layout!(
    LaneHeader,
    384,
    128,
    state = 0,
    owner_pid = 4,
    owner_tid = 8,
    generation = 12,
    pad_ctrl = 16,
    write_pos = 128,
    dropped_total = 136,
    pad_prod = 144,
    read_pos = 256,
    consumer_state = 264,
    pad_cons = 268
);
layout!(ParentRef, 16, 8, stream_id = 0, epoch = 4, seq = 8);
layout!(
    SlotHeader,
    96,
    8,
    stream_id = 0,
    epoch = 4,
    seq = 8,
    t_source_ns = 16,
    payload_len = 24,
    payload_kind = 28,
    parent_count = 30,
    flags = 31,
    parents = 32
);
