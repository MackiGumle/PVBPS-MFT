//! Live IPC for external viewers (`run --live DIR`): one-way, through memory-mapped files.
//!
//! Per run, `DIR` gets `layout-<id>.bin` (the treemap and the file table, written once) and
//! `live-<id>.bin` (a seqlocked ring of the latest epochs). `DIR/current` names the newest run
//! and is replaced atomically once both files exist, so viewers never see a partial run.
//! The byte format is specified in `docs/ipc-format.md` and defined in code in `format.rs`.

pub mod format;
mod layout;
mod ring;
pub mod selftest;

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use super::{EpochObserver, EpochRecord};
use crate::fstree::FileSystem;
use crate::space::treemap::TreemapSpace;
use ring::{Ring, RingInfo};

/// Hint to keep the file in the page cache rather than writing it to disk.
const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x100;
const CURRENT: &str = "current";

pub struct LiveInfo {
    pub k: u32,
    pub pop: u32,
    pub epochs_total: u64,
    pub seed: u64,
    /// `key=value` lines describing the run (algorithm, parameters, …).
    pub meta: String,
}

pub struct LiveObserver {
    ring: Ring,
    pub run_id: u64,
}

pub fn layout_name(run_id: u64) -> String {
    format!("layout-{run_id:016x}.bin")
}

pub fn live_name(run_id: u64) -> String {
    format!("live-{run_id:016x}.bin")
}

impl LiveObserver {
    /// Writes the layout, creates the ring and points `DIR/current` at the new run.
    pub fn create(dir: &Path, fs: &FileSystem, space: &TreemapSpace, info: LiveInfo) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        remove_old_runs(dir);
        let run_id: u64 = rand::random();
        layout::write_layout(&dir.join(layout_name(run_id)), run_id, fs, space)?;
        let ring = Ring::create(
            &dir.join(live_name(run_id)),
            &RingInfo {
                run_id,
                k: info.k,
                pop: info.pop,
                epochs_total: info.epochs_total,
                seed: info.seed,
                meta: info.meta,
            },
        )?;
        publish_current(dir, run_id)?;
        Ok(LiveObserver { ring, run_id })
    }
}

impl EpochObserver for LiveObserver {
    fn on_epoch(&mut self, rec: &EpochRecord) -> io::Result<()> {
        self.ring.publish(rec);
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        self.ring.finish();
        Ok(())
    }
}

/// Creates or replaces `path` with `data`, cache-friendly.
fn write_temporary_file(path: &Path, data: &[u8]) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .attributes(FILE_ATTRIBUTE_TEMPORARY)
        .open(path)?
        .write_all(data)
}

/// Atomically replaces `DIR/current` with the run id. A viewer reading `current` at that
/// moment can make the rename fail with a sharing violation, so retry briefly.
fn publish_current(dir: &Path, run_id: u64) -> io::Result<()> {
    let tmp = dir.join(format!("{CURRENT}.tmp"));
    write_temporary_file(&tmp, format!("{run_id:016x}\n").as_bytes())?;
    let mut last = None;
    for _ in 0..50 {
        match fs::rename(&tmp, dir.join(CURRENT)) {
            Ok(()) => return Ok(()),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err(last.unwrap())
}

/// Deletes earlier runs' files. A file a viewer opened without delete sharing (e.g. Python's
/// `open`/`mmap`) can't be deleted while open; it is left for the next run to try again.
/// A file opened with delete sharing loses its name, but the viewer's mapping stays valid.
fn remove_old_runs(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if (name.starts_with("layout-") || name.starts_with("live-")) && name.ends_with(".bin") {
            let _ = fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ring::reader::RingReader;
    use super::*;

    #[test]
    fn current_follows_the_newest_run_even_while_an_old_one_is_mapped() {
        let dir = std::env::temp_dir().join(format!("mft-tree-live-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let first = selftest::run(&dir, 10, 3, 8).unwrap();
        let old = RingReader::open(&dir.join(live_name(first))); // a viewer keeps the old run mapped
        let second = selftest::run(&dir, 10, 3, 8).unwrap();
        assert_ne!(first, second);
        let current = fs::read_to_string(dir.join(CURRENT)).unwrap();
        assert_eq!(current.trim(), format!("{second:016x}"));
        assert!(dir.join(live_name(second)).exists() && dir.join(layout_name(second)).exists());
        // Cleanup may or may not remove the old name (it can when the viewer opened the file
        // with delete sharing, as Rust does), but the viewer's mapping must stay valid.
        assert_eq!(old.head(), 10, "old mapping still readable");
        assert!(old.read(9).is_some());
        drop(old);
        selftest::run(&dir, 1, 1, 1).unwrap();
        assert!(!dir.join(live_name(first)).exists(), "cleaned up once unmapped");
        assert!(!dir.join(layout_name(first)).exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
