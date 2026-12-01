//! Byte layout of the live IPC files: the single Rust definition of `docs/ipc-format.md`.
//! Every offset the writer uses, and the test reader checks, comes from here.
//! All integers and floats are little-endian; sections start on 64-byte boundaries.

pub const VERSION: u32 = 1;
pub const ALIGN: usize = 64;

pub fn align(n: usize) -> usize {
    n.next_multiple_of(ALIGN)
}

/// `layout-<run>.bin`: the treemap and the file table, written once per run.
pub mod layout {
    pub const MAGIC: &[u8; 8] = b"MFTLAYT\0";
    pub const HEADER_SIZE: usize = 256;

    pub const OFF_MAGIC: usize = 0;
    pub const OFF_VERSION: usize = 8; // u32
    pub const OFF_HEADER_SIZE: usize = 12; // u32
    pub const OFF_RUN_ID: usize = 16; // u64
    pub const OFF_N: usize = 24; // u64, record slots
    pub const OFF_ROOT: usize = 32; // u32, layout root record
    pub const OFF_PREFIX: usize = 36; // [u8; 16], UTF-8, NUL-padded
    pub const PREFIX_LEN: usize = 16;
    pub const OFF_SECTIONS: usize = 64; // SECTIONS × (offset u64, length u64)

    /// Flags column bits.
    pub const FLAG_IN_LAYOUT: u8 = 1;
    pub const FLAG_DIR: u8 = 2;
    pub const FLAG_METADATA: u8 = 4;

    /// Section order in the header table and in the file.
    pub const X: usize = 0; // f32[n]
    pub const Y: usize = 1; // f32[n]
    pub const W: usize = 2; // f32[n]
    pub const H: usize = 3; // f32[n]
    pub const PARENT: usize = 4; // u32[n], u32::MAX = none
    pub const DEPTH: usize = 5; // u16[n]
    pub const FLAGS: usize = 6; // u8[n]
    pub const SIZE: usize = 7; // u64[n]
    pub const ALLOC: usize = 8; // u64[n]
    pub const NAME_OFF: usize = 9; // u32[n + 1]
    pub const NAMES: usize = 10; // u8[names_len]
    pub const SECTIONS: usize = 11;

    /// Byte length of every section.
    pub fn lengths(n: usize, names_len: usize) -> [usize; SECTIONS] {
        [4 * n, 4 * n, 4 * n, 4 * n, 4 * n, 2 * n, n, 8 * n, 8 * n, 4 * (n + 1), names_len]
    }

    /// (offset, length) of every section, each offset 64-byte aligned.
    pub fn sections(n: usize, names_len: usize) -> [(usize, usize); SECTIONS] {
        let mut out = [(0, 0); SECTIONS];
        let mut off = HEADER_SIZE;
        for (s, len) in out.iter_mut().zip(lengths(n, names_len)) {
            *s = (off, len);
            off = super::align(off + len);
        }
        out
    }

    const _: () = assert!(OFF_SECTIONS + SECTIONS * 16 <= HEADER_SIZE);
}

/// `live-<run>.bin`: a ring of K epoch slots, each protected by a seqlock.
pub mod live {
    pub const MAGIC: &[u8; 8] = b"MFTLIVE\0";
    pub const HEADER_SIZE: usize = 4096;
    pub const DEFAULT_K: u32 = 256;

    pub const OFF_MAGIC: usize = 0;
    pub const OFF_VERSION: usize = 8; // u32
    pub const OFF_HEADER_SIZE: usize = 12; // u32
    pub const OFF_RUN_ID: usize = 16; // u64
    pub const OFF_K: usize = 24; // u32
    pub const OFF_POP: usize = 28; // u32
    pub const OFF_SLOT_SIZE: usize = 32; // u32
    pub const OFF_SLOTS_OFFSET: usize = 36; // u32
    pub const OFF_EPOCHS_TOTAL: usize = 40; // u64, epochs the run will publish
    pub const OFF_SEED: usize = 48; // u64
    pub const OFF_HEAD: usize = 64; // atomic u64: epochs published so far
    pub const OFF_STATE: usize = 72; // atomic u32: STATE_*
    pub const OFF_HEARTBEAT_MS: usize = 80; // atomic u64: Unix ms of the last publish
    pub const OFF_META_LEN: usize = 128; // u32
    pub const OFF_META: usize = 132; // UTF-8 `key=value` lines
    pub const META_MAX: usize = HEADER_SIZE - OFF_META;

    pub const STATE_RUNNING: u32 = 0;
    pub const STATE_FINISHED: u32 = 1;

    // Slot: header then columns of `pop` entries each.
    pub const SLOT_SEQ: usize = 0; // atomic u64: odd = being written
    pub const SLOT_EPOCH: usize = 8; // u64
    pub const SLOT_BEST: usize = 16; // f64
    pub const SLOT_MEAN: usize = 24; // f64
    pub const SLOT_EVALUATIONS: usize = 32; // u64
    pub const SLOT_DATA: usize = 48;

    /// Column offsets inside a slot: x f32, y f32, file u32, fitness f32.
    pub fn columns(pop: usize) -> [usize; 4] {
        [SLOT_DATA, SLOT_DATA + 4 * pop, SLOT_DATA + 8 * pop, SLOT_DATA + 12 * pop]
    }

    pub fn slot_size(pop: usize) -> usize {
        super::align(SLOT_DATA + 16 * pop)
    }

    pub fn file_len(k: usize, pop: usize) -> usize {
        HEADER_SIZE + k * slot_size(pop)
    }
}

pub fn put_u16(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

pub fn put_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

pub fn put_u64(buf: &mut [u8], off: usize, v: u64) {
    buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

pub fn put_f32(buf: &mut [u8], off: usize, v: f32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

pub fn put_f64(buf: &mut [u8], off: usize, v: f64) {
    buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

#[cfg(test)]
pub fn get_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(buf[off..off + 4].try_into().unwrap())
}

#[cfg(test)]
pub fn get_u64(buf: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(buf[off..off + 8].try_into().unwrap())
}

#[cfg(test)]
pub fn get_f32(buf: &[u8], off: usize) -> f32 {
    f32::from_le_bytes(buf[off..off + 4].try_into().unwrap())
}

#[cfg(test)]
pub fn get_f64(buf: &[u8], off: usize) -> f64 {
    f64::from_le_bytes(buf[off..off + 8].try_into().unwrap())
}
