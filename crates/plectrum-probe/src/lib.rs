// SPDX-License-Identifier: MIT OR Apache-2.0
//! Native single-producer probe. Attach, register/find and claim off the
//! real-time thread. Keep exactly one cursor for each (stream_id, epoch).
use plectrum_wire::*;
use std::ffi::CString;
use std::io::{self, Error, ErrorKind};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};

pub struct Probe(Option<Mapping>);

struct Mapping {
    header: *mut SegmentHeader,
    bytes: usize,
    geometry: Geometry,
}

// The mapping outlives every borrowed lane. Its geometry is immutable,
// registrations publish once, and CAS grants exclusive access to a lane.
unsafe impl Sync for Mapping {}
unsafe impl Send for Mapping {}

impl Drop for Mapping {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.header.cast(), self.bytes);
        }
    }
}

pub struct Stream {
    id: u32,
    epoch: u32,
    next_seq: u64,
    kind: u16,
    max_len: u32,
}

impl Stream {
    fn new(r: StreamRegEntry) -> Self {
        Self {
            id: r.stream_id,
            epoch: 1,
            next_seq: 0,
            kind: r.payload_kind,
            max_len: r.max_payload_len,
        }
    }

    pub fn restart(&mut self, epoch: u32) {
        self.epoch = epoch;
        self.next_seq = 0;
    }
}

impl Probe {
    /// ENOENT is a successful no-op attachment. No background reconnect.
    pub fn attach(name: &str) -> io::Result<Self> {
        let name = CString::new(name)?;
        // SAFETY: validate the file length before accessing the fixed header.
        // Copy immutable geometry once and bound all offsets against the mapping.
        unsafe {
            let fd = libc::shm_open(name.as_ptr(), libc::O_RDWR, 0);
            if fd < 0 {
                let e = Error::last_os_error();
                return if e.kind() == ErrorKind::NotFound {
                    Ok(Self(None))
                } else {
                    Err(e)
                };
            }
            let fd = OwnedFd::from_raw_fd(fd);
            let mut stat = MaybeUninit::uninit();
            if libc::fstat(fd.as_raw_fd(), stat.as_mut_ptr()) != 0 {
                return Err(Error::last_os_error());
            }
            let size = stat.assume_init().st_size;
            if size < SEGMENT_BYTES as i64 {
                return Ok(Self(None));
            }
            let bytes = size as usize;
            let base = libc::mmap(
                ptr::null_mut(),
                bytes,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                0,
            );
            if base == libc::MAP_FAILED {
                return Err(Error::last_os_error());
            }
            let h = base.cast::<SegmentHeader>();
            if AtomicU64::from_ptr(&raw mut (*h).sidecar_heartbeat_ns).load(Acquire) == 0 {
                libc::munmap(base, bytes);
                return Ok(Self(None));
            }
            let geometry = Geometry {
                lane_count: (*h).lane_count,
                slot_bytes: (*h).slot_bytes,
                slot_count: (*h).slot_count,
            };
            let map = Mapping {
                header: h,
                bytes,
                geometry,
            };
            if (*h).magic != MAGIC
                || (*h).abi_major != ABI_MAJOR
                || (*h).abi_minor != ABI_MINOR
                || (*h).header_bytes != SEGMENT_BYTES as u32
                || (*h).max_streams != MAX_STREAMS as u32
                || geometry.segment_bytes().is_none_or(|n| n > bytes)
            {
                return Err(ErrorKind::InvalidData.into());
            }
            Ok(Self(Some(map)))
        }
    }

    pub fn enabled(&self) -> bool {
        self.0.is_some()
    }

    pub fn register(&self, entry: StreamRegEntry) -> io::Result<Stream> {
        let Some(map) = &self.0 else {
            return Ok(Stream::new(entry));
        };
        if !entry.valid(map.geometry.slot_bytes) {
            return Err(ErrorKind::InvalidInput.into());
        }
        let count = map.count()?;
        if count == MAX_STREAMS {
            return Err(ErrorKind::StorageFull.into());
        }
        for i in 0..count {
            let prev = map.entry(i);
            if prev.stream_id == entry.stream_id || text(&prev.name) == text(&entry.name) {
                return Err(ErrorKind::AlreadyExists.into());
            }
        }
        // The initially zero ID reserves an unpublished entry. No writer
        // touches its ID non-atomically while another registrar can race.
        unsafe {
            let h = map.header;
            let dst = &raw mut (*h).streams[count];
            AtomicU32::from_ptr(&raw mut (*dst).stream_id)
                .compare_exchange(0, entry.stream_id, AcqRel, Relaxed)
                .map_err(|_| ErrorKind::WouldBlock)?;
            ptr::copy_nonoverlapping(
                (&raw const entry).cast::<u8>().add(4),
                dst.cast::<u8>().add(4),
                size_of::<StreamRegEntry>() - 4,
            );
            AtomicU64::from_ptr(&raw mut (*h).registered_stream_count)
                .store(count as u64 + 1, Release);
        }
        Ok(Stream::new(entry))
    }

    pub fn find(&self, name: &str) -> io::Result<Stream> {
        let Some(map) = &self.0 else {
            return Ok(Stream::new(StreamRegEntry::default()));
        };
        for i in 0..map.count()? {
            let entry = map.entry(i);
            if entry.valid(map.geometry.slot_bytes) && text(&entry.name) == Some(name) {
                return Ok(Stream::new(entry));
            }
        }
        Err(ErrorKind::NotFound.into())
    }

    pub fn claim(&self) -> io::Result<Lane<'_>> {
        let Some(map) = &self.0 else {
            return Ok(Lane {
                probe: self,
                header: ptr::null_mut(),
                write_pos: 0,
                cached_read_pos: 0,
            });
        };
        let g = map.geometry;
        for i in 0..g.lane_count as usize {
            // SAFETY: each aligned lane fits the validated mapping. Only
            // the thread winning the CAS can publish or release this lane.
            unsafe {
                let base = map
                    .header
                    .cast::<u8>()
                    .add(SEGMENT_BYTES + i * g.lane_bytes());
                let h = base.cast::<LaneHeader>();
                if AtomicU32::from_ptr(&raw mut (*h).state)
                    .compare_exchange(FREE, CLAIMED, AcqRel, Relaxed)
                    .is_err()
                {
                    continue;
                }
                (*h).owner_pid = libc::getpid() as u32;
                #[cfg(target_os = "linux")]
                {
                    (*h).owner_tid = libc::gettid() as u32;
                }
                #[cfg(target_os = "macos")]
                {
                    (*h).owner_tid = libc::pthread_self() as usize as u32;
                }
                AtomicU32::from_ptr(&raw mut (*h).generation).fetch_add(1, Relaxed);
                #[cfg(target_os = "linux")]
                {
                    for offset in (LANE_BYTES..g.lane_bytes()).step_by(4096) {
                        base.add(offset).write_volatile(0);
                    }
                    base.add(g.lane_bytes() - 1).write_volatile(0);
                }
                return Ok(Lane {
                    probe: self,
                    header: h,
                    write_pos: AtomicU64::from_ptr(&raw mut (*h).write_pos).load(Relaxed),
                    cached_read_pos: AtomicU64::from_ptr(&raw mut (*h).read_pos).load(Acquire),
                });
            }
        }
        Err(ErrorKind::WouldBlock.into())
    }
}

impl Mapping {
    fn count(&self) -> io::Result<usize> {
        let n = unsafe {
            AtomicU64::from_ptr(&raw mut (*self.header).registered_stream_count).load(Acquire)
        };
        if n > MAX_STREAMS as u64 {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(n as usize)
    }

    fn entry(&self, i: usize) -> StreamRegEntry {
        // count was acquired before reading this immutable entry.
        unsafe { (&raw const (*self.header).streams[i]).read() }
    }
}

/// Thread-bound by the raw pointer. Drop after the last emission to drain.
pub struct Lane<'a> {
    probe: &'a Probe,
    header: *mut LaneHeader,
    write_pos: u64,
    cached_read_pos: u64,
}

impl Drop for Lane<'_> {
    fn drop(&mut self) {
        if !self.header.is_null() {
            unsafe {
                AtomicU32::from_ptr(&raw mut (*self.header).state).store(DRAINING, Release);
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum EmitError {
    Invalid,
    RingFull(ParentRef),
}

impl Lane<'_> {
    /// Returns None only for the disabled handle. Negative time requests
    /// CLOCK_MONOTONIC. A dropped attempt still has a lineage identity.
    #[inline]
    pub fn emit(
        &mut self,
        stream: &mut Stream,
        t_source_ns: i64,
        payload: &[u8],
        parents: &[ParentRef],
        phase_hint: u8,
    ) -> Result<Option<ParentRef>, EmitError> {
        let Some(map) = &self.probe.0 else {
            return Ok(None);
        };
        let g = map.geometry;
        if payload.len() > stream.max_len as usize
            || payload.len() > g.slot_bytes as usize - SLOT_HEADER_BYTES
            || phase_hint > 4
        {
            return Err(EmitError::Invalid);
        }
        let id = ParentRef {
            stream_id: stream.id,
            epoch: stream.epoch,
            seq: stream.next_seq,
        };
        stream.next_seq = stream.next_seq.wrapping_add(1);
        let pos = self.write_pos;
        let h = self.header;
        // SAFETY: exclusive writer, bounded slot and payload. The consumer
        // releases a slot only after copying it; publish after both copies.
        unsafe {
            if pos.wrapping_sub(self.cached_read_pos) == g.slot_count as u64 {
                self.cached_read_pos = AtomicU64::from_ptr(&raw mut (*h).read_pos).load(Acquire);
                if pos.wrapping_sub(self.cached_read_pos) == g.slot_count as u64 {
                    AtomicU64::from_ptr(&raw mut (*h).dropped_total).fetch_add(1, Relaxed);
                    return Err(EmitError::RingFull(id));
                }
            }
            let source = if t_source_ns < 0 {
                let mut ts = libc::timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                };
                libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts);
                ts.tv_sec * 1_000_000_000 + ts.tv_nsec
            } else {
                t_source_ns
            };
            let n = parents.len().min(MAX_PARENTS);
            let mut frame = SlotHeader {
                stream_id: id.stream_id,
                epoch: id.epoch,
                seq: id.seq,
                t_source_ns: source,
                payload_len: payload.len() as u32,
                payload_kind: stream.kind,
                parent_count: n as u8,
                flags: (phase_hint << 4) | u8::from(parents.len() > MAX_PARENTS),
                parents: [ParentRef::default(); MAX_PARENTS],
            };
            frame.parents[..n].copy_from_slice(&parents[..n]);
            let slot = h.cast::<u8>().add(g.slot_offset(pos));
            slot.cast::<SlotHeader>().write(frame);
            ptr::copy_nonoverlapping(payload.as_ptr(), slot.add(SLOT_HEADER_BYTES), payload.len());
            self.write_pos = pos.wrapping_add(1);
            AtomicU64::from_ptr(&raw mut (*h).write_pos).store(self.write_pos, Release);
        }
        Ok(Some(id))
    }
}
