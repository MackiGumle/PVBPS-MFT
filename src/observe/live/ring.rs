//! Writes `live-<run>.bin`: a ring of K epoch slots in a memory-mapped file (see
//! `format::live`). Epoch n goes to slot n % K under a per-slot seqlock: the slot's `seq` is odd
//! while it's being written and even when stable. Publishing never blocks; readers that fall
//! more than K epochs behind just miss epochs.

use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{fence, AtomicU32, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use memmap2::MmapMut;

use super::format::{live as V, put_f32, put_f64, put_u32, put_u64, VERSION};
use super::FILE_ATTRIBUTE_TEMPORARY;
use crate::observe::EpochRecord;

pub struct RingInfo {
    pub run_id: u64,
    pub k: u32,
    pub pop: u32,
    pub epochs_total: u64,
    pub seed: u64,
    pub meta: String,
}

pub struct Ring {
    map: MmapMut,
    k: usize,
    pop: usize,
    slot_size: usize,
    scratch: Vec<u8>, // the next slot, assembled before the seqlock is taken
}

/// # Safety
/// `base + off` must be inside the mapping and 8-byte aligned (the mapping is page aligned
/// and every atomic field sits at a multiple of 8).
unsafe fn atomic_u64<'a>(base: *mut u8, off: usize) -> &'a AtomicU64 {
    debug_assert_eq!(off % 8, 0);
    unsafe { &*(base.add(off) as *const AtomicU64) }
}

/// # Safety
/// As for `atomic_u64`, with 4-byte alignment.
unsafe fn atomic_u32<'a>(base: *mut u8, off: usize) -> &'a AtomicU32 {
    debug_assert_eq!(off % 4, 0);
    unsafe { &*(base.add(off) as *const AtomicU32) }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl Ring {
    pub fn create(path: &Path, info: &RingInfo) -> io::Result<Self> {
        if info.k == 0 || info.pop == 0 {
            return Err(io::Error::other("live ring needs k > 0 and pop > 0"));
        }
        if info.meta.len() > V::META_MAX {
            return Err(io::Error::other("live ring metadata too long"));
        }
        let (k, pop) = (info.k as usize, info.pop as usize);
        let slot_size = V::slot_size(pop);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .attributes(FILE_ATTRIBUTE_TEMPORARY)
            .open(path)?;
        file.set_len(V::file_len(k, pop) as u64)?;
        // SAFETY: we created the file and are its only writer; readers map it read-only.
        let mut map = unsafe { MmapMut::map_mut(&file)? };

        let h = &mut map[..V::HEADER_SIZE];
        h[V::OFF_MAGIC..V::OFF_MAGIC + 8].copy_from_slice(V::MAGIC);
        put_u32(h, V::OFF_VERSION, VERSION);
        put_u32(h, V::OFF_HEADER_SIZE, V::HEADER_SIZE as u32);
        put_u64(h, V::OFF_RUN_ID, info.run_id);
        put_u32(h, V::OFF_K, info.k);
        put_u32(h, V::OFF_POP, info.pop);
        put_u32(h, V::OFF_SLOT_SIZE, slot_size as u32);
        put_u32(h, V::OFF_SLOTS_OFFSET, V::HEADER_SIZE as u32);
        put_u64(h, V::OFF_EPOCHS_TOTAL, info.epochs_total);
        put_u64(h, V::OFF_SEED, info.seed);
        put_u64(h, V::OFF_HEARTBEAT_MS, now_ms());
        put_u32(h, V::OFF_STATE, V::STATE_RUNNING);
        put_u32(h, V::OFF_META_LEN, info.meta.len() as u32);
        h[V::OFF_META..V::OFF_META + info.meta.len()].copy_from_slice(info.meta.as_bytes());

        Ok(Ring { map, k, pop, slot_size, scratch: vec![0; slot_size] })
    }

    /// Publishes `rec` as epoch `rec.epoch`; epochs must be published as 0, 1, 2, …
    pub fn publish(&mut self, rec: &EpochRecord) {
        assert_eq!(rec.individuals.len(), self.pop, "population size changed");
        let n = rec.epoch as u64;
        let s = &mut self.scratch;
        put_u64(s, V::SLOT_EPOCH, n);
        put_f64(s, V::SLOT_BEST, rec.best);
        put_f64(s, V::SLOT_MEAN, rec.mean);
        put_u64(s, V::SLOT_EVALUATIONS, rec.evaluations);
        let [cx, cy, cf, cfit] = V::columns(self.pop);
        for (i, v) in rec.individuals.iter().enumerate() {
            put_f32(s, cx + 4 * i, v.pos.first().copied().unwrap_or(0.0) as f32);
            put_f32(s, cy + 4 * i, v.pos.get(1).copied().unwrap_or(0.0) as f32);
            put_u32(s, cf + 4 * i, v.file);
            put_f32(s, cfit + 4 * i, v.fitness as f32);
        }

        let base = self.map.as_mut_ptr();
        let slot = V::HEADER_SIZE + (n as usize % self.k) * self.slot_size;
        // SAFETY: all offsets are inside the mapping and aligned (see `format::live`).
        unsafe {
            let seq = atomic_u64(base, slot + V::SLOT_SEQ);
            let even = seq.load(Ordering::Relaxed) & !1;
            seq.store(even + 1, Ordering::Relaxed); // odd: readers must not trust the slot
            fence(Ordering::Release); // the odd seq is visible before any data write
            std::ptr::copy_nonoverlapping(s.as_ptr().add(8), base.add(slot + 8), self.slot_size - 8);
            seq.store(even + 2, Ordering::Release); // even again: data complete
            atomic_u64(base, V::OFF_HEAD).store(n + 1, Ordering::Release);
            atomic_u64(base, V::OFF_HEARTBEAT_MS).store(now_ms(), Ordering::Release);
        }
    }

    pub fn finish(&mut self) {
        let base = self.map.as_mut_ptr();
        // SAFETY: header fields, aligned.
        unsafe {
            atomic_u64(base, V::OFF_HEARTBEAT_MS).store(now_ms(), Ordering::Release);
            atomic_u32(base, V::OFF_STATE).store(V::STATE_FINISHED, Ordering::Release);
        }
    }
}

#[cfg(test)]
pub(crate) mod reader {
    //! The reader protocol from `docs/ipc-format.md`, in Rust, for tests.

    use std::sync::atomic::{fence, AtomicU64, Ordering};

    use memmap2::Mmap;

    use crate::observe::live::format::{get_u32, get_u64, live as V};

    pub struct RingReader {
        pub map: Mmap,
        pub k: usize,
        pub slot_size: usize,
    }

    impl RingReader {
        pub fn open(path: &std::path::Path) -> Self {
            let file = std::fs::File::open(path).unwrap();
            // SAFETY: read-only view of a file another thread writes under the seqlock.
            let map = unsafe { Mmap::map(&file).unwrap() };
            assert_eq!(&map[..8], V::MAGIC);
            let (k, slot_size) = (get_u32(&map, V::OFF_K) as usize, get_u32(&map, V::OFF_SLOT_SIZE) as usize);
            RingReader { map, k, slot_size }
        }

        fn atomic(&self, off: usize) -> &AtomicU64 {
            // SAFETY: inside the mapping, 8-byte aligned.
            unsafe { &*(self.map.as_ptr().add(off) as *const AtomicU64) }
        }

        pub fn head(&self) -> u64 {
            self.atomic(V::OFF_HEAD).load(Ordering::Acquire)
        }

        /// A consistent copy of epoch `n`'s slot, or `None` if it's being written or has
        /// already been reused for a later epoch.
        pub fn read(&self, n: u64) -> Option<Vec<u8>> {
            let slot = V::HEADER_SIZE + (n as usize % self.k) * self.slot_size;
            let seq = self.atomic(slot + V::SLOT_SEQ);
            let s1 = seq.load(Ordering::Acquire);
            if s1 & 1 == 1 {
                return None;
            }
            let mut copy = vec![0u8; self.slot_size];
            for (i, b) in copy.iter_mut().enumerate() {
                // SAFETY: inside the mapping; volatile because another thread writes it.
                *b = unsafe { std::ptr::read_volatile(self.map.as_ptr().add(slot + i)) };
            }
            fence(Ordering::Acquire);
            let s2 = seq.load(Ordering::Relaxed);
            (s1 == s2 && get_u64(&copy, V::SLOT_EPOCH) == n).then_some(copy)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::reader::RingReader;
    use super::*;
    use crate::observe::live::format::{get_u32, get_u64};
    use crate::observe::live::selftest;

    fn temp(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mft-tree-ring-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn info(k: u32, pop: u32) -> RingInfo {
        RingInfo { run_id: 1, k, pop, epochs_total: 0, seed: 0, meta: "algo=test\n".into() }
    }

    #[test]
    fn wraps_around_and_leaves_stable_slots() {
        let dir = temp("wrap");
        let path = dir.join("live.bin");
        let mut ring = Ring::create(&path, &info(256, 5)).unwrap();
        for n in 0..1000 {
            ring.publish(&selftest::record(n, 5));
        }
        ring.finish();
        let r = RingReader::open(&path);
        assert_eq!(r.head(), 1000);
        assert_eq!(get_u32(&r.map, V::OFF_STATE), V::STATE_FINISHED);
        for n in 744..1000 {
            let slot = r.read(n).expect("recent epoch readable");
            assert_eq!(selftest::check(&slot, 5), Ok(n));
            assert_eq!(get_u64(&slot, V::SLOT_SEQ) % 2, 0);
        }
        assert!(r.read(743).is_none(), "overwritten by epoch 999");
        drop((r, ring));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn concurrent_reader_never_accepts_a_torn_slot() {
        let dir = temp("torn");
        let path = dir.join("live.bin");
        let (k, pop, epochs) = (4u32, 64usize, 200_000u64); // tiny ring: slots are reused constantly
        let mut ring = Ring::create(&path, &info(k, pop as u32)).unwrap();
        let reader = RingReader::open(&path);
        let (accepted, torn) = std::thread::scope(|s| {
            s.spawn(|| {
                for n in 0..epochs {
                    ring.publish(&selftest::record(n, pop));
                }
            });
            let (mut accepted, mut torn) = (0u64, 0u64);
            loop {
                let head = reader.head();
                if head > 0 {
                    if let Some(slot) = reader.read(head - 1) {
                        match selftest::check(&slot, pop) {
                            Ok(_) => accepted += 1,
                            Err(_) => torn += 1,
                        }
                    }
                }
                if head == epochs {
                    break (accepted, torn);
                }
            }
        });
        assert_eq!(torn, 0, "accepted inconsistent slots");
        assert!(accepted > 0);
        drop((reader, ring)); // Windows can't delete files that are still mapped
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
