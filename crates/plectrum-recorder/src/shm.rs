//! Only this module touches the mapping. The recorder owns the geometry
//! and read cursors. Shared fields never become Rust references, including
//! transient references to atomic integers.
use plectrum_wire::*;
use std::arch::asm;
use std::ffi::CString;
use std::io::{self, Error, ErrorKind};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr;

// Aligned, single-copy atomic loads/stores. asm! has a compiler memory
// clobber by default. TSO already orders MOV; ARM requires LDAR/STLR.
// AtomicU64::from_ptr would construct a reference into untrusted memory.
macro_rules! atomic_access {
    ($load:ident, $store:ident, $ty:ty, $xload:literal, $xstore:literal, $aload:literal, $astore:literal) => {
        unsafe fn $load(p: *const $ty) -> $ty {
            let v;
            unsafe {
                #[cfg(target_arch="x86_64")]
                asm!($xload, p=in(reg) p, v=out(reg) v, options(nostack, preserves_flags));
                #[cfg(target_arch="aarch64")]
                asm!($aload, p=in(reg) p, v=out(reg) v, options(nostack, preserves_flags));
            }
            v
        }
        unsafe fn $store(p: *mut $ty, v: $ty) {
            unsafe {
                #[cfg(target_arch="x86_64")]
                asm!($xstore, p=in(reg) p, v=in(reg) v, options(nostack, preserves_flags));
                #[cfg(target_arch="aarch64")]
                asm!($astore, p=in(reg) p, v=in(reg) v, options(nostack, preserves_flags));
            }
        }
    };
}
atomic_access!(
    acquire64,
    release64,
    u64,
    "mov {v}, [{p}]",
    "mov [{p}], {v}",
    "ldar {v}, [{p}]",
    "stlr {v}, [{p}]"
);
atomic_access!(
    acquire32,
    release32,
    u32,
    "mov {v:e}, [{p}]",
    "mov [{p}], {v:e}",
    "ldar {v:w}, [{p}]",
    "stlr {v:w}, [{p}]"
);

pub fn monotonic_ns() -> i64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe {
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts);
    }
    ts.tv_sec * 1_000_000_000 + ts.tv_nsec
}

struct Name(CString);
impl Drop for Name {
    fn drop(&mut self) {
        unsafe {
            libc::shm_unlink(self.0.as_ptr());
        }
    }
}

pub struct Segment {
    _name: Name,
    header: *mut SegmentHeader,
    bytes: usize,
    geometry: Geometry,
    read: Vec<u64>,
}

impl Drop for Segment {
    fn drop(&mut self) {
        // Other processes may still be emitting. Never truncate the object.
        unsafe {
            libc::munmap(self.header.cast(), self.bytes);
        }
    }
}

impl Segment {
    pub fn create(name: &str, g: Geometry, session_epoch: u64) -> io::Result<Self> {
        let bytes = g.segment_bytes().ok_or(ErrorKind::InvalidInput)?;
        let name = CString::new(name)?;
        // SAFETY: O_EXCL guarantees a fresh zero-filled mapping. Publish
        // the immutable fields with a release heartbeat only after setup.
        unsafe {
            let fd = libc::shm_open(
                name.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
                0o600,
            );
            if fd < 0 {
                return Err(Error::last_os_error());
            }
            let name = Name(name);
            let fd = OwnedFd::from_raw_fd(fd);
            if libc::ftruncate(fd.as_raw_fd(), bytes as libc::off_t) != 0 {
                return Err(Error::last_os_error());
            }
            #[cfg(target_os = "linux")]
            {
                let err = libc::posix_fallocate(fd.as_raw_fd(), 0, bytes as libc::off_t);
                if err != 0 {
                    return Err(Error::from_raw_os_error(err));
                }
            }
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
            let header = base.cast::<SegmentHeader>();
            (*header).magic = MAGIC;
            (*header).abi_major = ABI_MAJOR;
            (*header).abi_minor = ABI_MINOR;
            (*header).header_bytes = SEGMENT_BYTES as u32;
            (*header).lane_count = g.lane_count;
            (*header).slot_bytes = g.slot_bytes;
            (*header).slot_count = g.slot_count;
            (*header).max_streams = MAX_STREAMS as u32;
            (*header).session_epoch = session_epoch;
            let segment = Self {
                _name: name,
                header,
                bytes,
                geometry: g,
                read: vec![0; g.lane_count as usize],
            };
            segment.heartbeat();
            Ok(segment)
        }
    }

    pub fn heartbeat(&self) {
        unsafe {
            release64(
                &raw mut (*self.header).sidecar_heartbeat_ns,
                monotonic_ns() as u64,
            );
        }
    }

    pub fn entry(&self, index: usize) -> Option<StreamRegEntry> {
        // Never use an untrusted count as an array bound.
        unsafe {
            let count = acquire64(&raw const (*self.header).registered_stream_count);
            if index >= MAX_STREAMS || index as u64 >= count {
                return None;
            }
            Some((&raw const (*self.header).streams[index]).read_volatile())
        }
    }

    fn lane(&self, i: usize) -> *mut LaneHeader {
        assert!(i < self.read.len());
        let offset = SEGMENT_BYTES + i * self.geometry.lane_bytes();
        unsafe { self.header.cast::<u8>().add(offset).cast() }
    }

    pub fn drops(&self, i: usize) -> u64 {
        let h = self.lane(i);
        unsafe { acquire64(&raw const (*h).dropped_total) }
    }

    pub fn copy_next(&mut self, i: usize, private: &mut [u8]) -> io::Result<bool> {
        let h = self.lane(i);
        let read = self.read[i];
        let g = self.geometry;
        assert_eq!(private.len(), g.slot_bytes as usize);
        // SAFETY: stride, mask and copy length come solely from creation.
        // Acquire DRAINING before sampling the final published write cursor.
        unsafe {
            let state = acquire32(&raw const (*h).state);
            let write = acquire64(&raw const (*h).write_pos);
            if write == read {
                release32(&raw mut (*h).consumer_state, 0);
                if state == DRAINING {
                    release32(&raw mut (*h).state, FREE);
                }
                return Ok(false);
            }
            if write.wrapping_sub(read) > g.slot_count as u64 {
                return Err(ErrorKind::InvalidData.into());
            }
            release32(&raw mut (*h).consumer_state, 1);
            let slot = h.cast::<u8>().add(g.slot_offset(read));
            ptr::copy_nonoverlapping(slot, private.as_mut_ptr(), private.len());
            self.read[i] = read.wrapping_add(1);
            release64(&raw mut (*h).read_pos, self.read[i]);
        }
        Ok(true)
    }
}
