//! Writes each visited file's hash into an alternate data stream (`file:swarm`), keeping the
//! file's timestamps. Dry run unless `write` is set.

use std::collections::BTreeMap;
use std::fs::{self, FileTimes, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};

use super::{EpochObserver, EpochRecord};

const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
const FILE_SHARE_ALL: u32 = 0x7;

/// blake3(name ‖ size as little-endian u64), hex.
pub fn file_hash(name: &str, size: u64) -> String {
    let mut h = blake3::Hasher::new();
    h.update(name.as_bytes());
    h.update(&size.to_le_bytes());
    h.finalize().to_hex().to_string()
}

/// `\\?\` form, so paths longer than MAX_PATH work.
fn long(path: &str) -> String {
    if path.starts_with(r"\\") { path.to_string() } else { format!(r"\\?\{path}") }
}

fn stream_path(path: &str, stream: &str) -> String {
    format!("{}:{stream}", long(path))
}

/// Runs `op` on the file's streams and restores its created/modified/accessed times after.
fn with_preserved_times(path: &str, op: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    let p = long(path);
    let m = fs::metadata(&p)?;
    let times = FileTimes::new()
        .set_accessed(m.accessed()?)
        .set_modified(m.modified()?)
        .set_created(m.created()?);
    op()?;
    OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .share_mode(FILE_SHARE_ALL)
        .open(&p)?
        .set_times(times)
}

pub fn append_stream(path: &str, stream: &str, data: &[u8]) -> io::Result<()> {
    with_preserved_times(path, || {
        OpenOptions::new().create(true).append(true).open(stream_path(path, stream))?.write_all(data)
    })
}

pub fn remove_stream(path: &str, stream: &str) -> io::Result<()> {
    with_preserved_times(path, || fs::remove_file(stream_path(path, stream)))
}

/// Outcome counts, keyed by a short label ("written", "access denied", …).
#[derive(Default)]
pub struct Tally(BTreeMap<String, u64>);

impl Tally {
    pub fn add(&mut self, r: io::Result<()>, ok: &str) {
        let key = match r {
            Ok(()) => ok.to_string(),
            Err(e) => e.kind().to_string(),
        };
        *self.0.entry(key).or_default() += 1;
    }

    pub fn count(&mut self, label: &str) {
        *self.0.entry(label.to_string()).or_default() += 1;
    }

    pub fn summary(&self) -> String {
        self.0.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join(", ")
    }
}

pub struct AdsObserver {
    stream: String,
    algo: String,
    write: bool,
    tally: Tally,
}

impl AdsObserver {
    pub fn new(stream: &str, algo: &str, write: bool) -> Self {
        AdsObserver { stream: stream.into(), algo: algo.into(), write, tally: Tally::default() }
    }
}

impl EpochObserver for AdsObserver {
    fn on_epoch(&mut self, rec: &EpochRecord) -> io::Result<()> {
        for v in &rec.individuals {
            if v.metadata {
                self.tally.count("skipped (NTFS metadata)");
                continue;
            }
            if !self.write {
                self.tally.count("dry run (not written)");
                continue;
            }
            let line = format!("{}\t{}\t{}\t{}\n", rec.epoch, self.algo, v.id, file_hash(&v.name, v.size));
            self.tally.add(append_stream(&v.path, &self.stream, line.as_bytes()), "written");
        }
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        println!("\nADS :{}  {}", self.stream, self.tally.summary());
        if !self.write {
            println!("(dry run: pass --write to write the streams)");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_depends_on_name_and_size() {
        assert_eq!(file_hash("a.txt", 1), file_hash("a.txt", 1));
        assert_ne!(file_hash("a.txt", 1), file_hash("a.txt", 2));
        assert_ne!(file_hash("a.txt", 1), file_hash("b.txt", 1));
    }

    #[test]
    fn stream_round_trip_keeps_mtime() {
        let dir = std::env::temp_dir().join(format!("mft-tree-ads-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("f.bin");
        fs::write(&file, b"data").unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        fs::File::options().write(true).open(&file).unwrap().set_modified(old).unwrap();

        let p = file.to_str().unwrap();
        append_stream(p, "swarm", b"one\n").unwrap();
        append_stream(p, "swarm", b"two\n").unwrap();
        assert_eq!(fs::read_to_string(stream_path(p, "swarm")).unwrap(), "one\ntwo\n");
        assert_eq!(fs::metadata(p).unwrap().modified().unwrap(), old);
        assert_eq!(fs::read(p).unwrap(), b"data", "main stream untouched");

        remove_stream(p, "swarm").unwrap();
        assert!(fs::metadata(stream_path(p, "swarm")).is_err());
        assert_eq!(fs::metadata(p).unwrap().modified().unwrap(), old);
        fs::remove_dir_all(&dir).unwrap();
    }
}
