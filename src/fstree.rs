//! The file system as an in-memory tree, loaded from the `$MFT` (or from a cache file).

use std::error::Error;
use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::Path;
use std::time::{Duration, Instant};

use ntfs_reader::{ExtentLocation, Mft, NtfsFile, Volume, FIRST_NORMAL_RECORD, ROOT_RECORD};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

pub type Res<T> = Result<T, Box<dyn Error>>;

pub const NONE: u32 = u32::MAX;
pub const ROOT: u32 = ROOT_RECORD as u32;

/// What the tree needs from one MFT record. Indexed by MFT record number.
#[derive(Serialize, Deserialize, Clone)]
pub struct Node {
    pub name: Box<str>,
    pub parent: u32,
    pub size: u64,  // logical size of the default $DATA stream
    pub alloc: u64, // clusters actually allocated by all $DATA streams
    pub is_dir: bool,
    pub linked: bool, // valid parent reference (sequence number matches)
}

pub struct ScanStats {
    pub mft_bytes: u64,
    pub records: u64,
    pub corrupt: u64,
    pub read: Duration,
    pub parse: Duration,
}

pub struct FileSystem {
    /// Root path prefix, e.g. `C:`.
    pub prefix: String,
    pub nodes: Vec<Option<Node>>,
    pub tree: Tree,
    /// `None` when loaded from a cache.
    pub stats: Option<ScanStats>,
}

/// `C`, `C:` or `C:\` → (`\\.\C:`, `C:`); anything else is a volume image path.
fn device_for(source: &str) -> (String, String) {
    let s = source.trim_end_matches(['\\', '/']);
    match s.as_bytes() {
        [l] | [l, b':'] if l.is_ascii_alphabetic() => {
            let l = (*l as char).to_ascii_uppercase();
            (format!(r"\\.\{l}:"), format!("{l}:"))
        }
        _ => (source.to_string(), "<image>".to_string()),
    }
}

impl FileSystem {
    /// Loads `cache` when it exists and matches `source`, otherwise scans and refreshes it.
    pub fn open(source: &str, cache: Option<&Path>, rescan: bool) -> Res<Self> {
        let (_, prefix) = device_for(source);
        if let Some(c) = cache.filter(|c| !rescan && c.exists()) {
            match Self::load(c) {
                Ok(fs) if fs.prefix == prefix => {
                    eprintln!("Loaded tree from cache {} (use --rescan to refresh)", c.display());
                    return Ok(fs);
                }
                Ok(_) => {}
                Err(e) => eprintln!("Ignoring unreadable cache {}: {e}", c.display()),
            }
        }
        let fs = Self::scan(source)?;
        if let Some(c) = cache {
            fs.save(c)?;
        }
        Ok(fs)
    }

    pub fn scan(source: &str) -> Res<Self> {
        let (dev, prefix) = device_for(source);
        let t0 = Instant::now();
        let mft = Mft::new(Volume::new(&dev).map_err(|e| format!("{dev}: {e} (run as Administrator?)"))?)?;
        let read = t0.elapsed();
        let nodes = load_nodes(&mft);
        let stats = ScanStats {
            mft_bytes: mft.record_count() * mft.volume().file_record_size(),
            records: mft.record_count(),
            corrupt: mft.corrupt_records(),
            read,
            parse: t0.elapsed() - read,
        };
        let mut fs = Self::from_nodes(prefix, nodes);
        fs.stats = Some(stats);
        Ok(fs)
    }

    pub fn from_nodes(prefix: String, nodes: Vec<Option<Node>>) -> Self {
        let tree = Tree::build(&nodes);
        FileSystem { prefix, nodes, tree, stats: None }
    }

    fn load(path: &Path) -> Res<Self> {
        use bincode::Options;
        let file = File::open(path)?;
        // Same encoding as `bincode::serialize_into`, but never reading (or allocating) more
        // than the file holds, so a corrupt cache is an error instead of a huge allocation.
        let opts = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .allow_trailing_bytes()
            .with_limit(file.metadata()?.len());
        let (prefix, nodes): (String, Vec<Option<Node>>) = opts.deserialize_from(BufReader::new(file))?;
        Ok(Self::from_nodes(prefix, nodes))
    }

    fn save(&self, path: &Path) -> Res<()> {
        bincode::serialize_into(BufWriter::new(File::create(path)?), &(&self.prefix, &self.nodes))?;
        Ok(())
    }

    /// Whether the source is a live volume (so its files can be opened by path).
    pub fn is_volume(&self) -> bool {
        self.prefix.ends_with(':')
    }

    /// Panics for records that are not in the tree; only call with indices taken from it.
    pub fn node(&self, i: u32) -> &Node {
        self.nodes[i as usize].as_ref().expect("record is not in the tree")
    }

    pub fn full_path(&self, mut i: u32) -> String {
        let mut parts = Vec::new();
        while i != ROOT {
            parts.push(&*self.node(i).name);
            i = self.node(i).parent;
        }
        parts.reverse();
        format!("{}\\{}", self.prefix, parts.join("\\"))
    }

    /// Resolves `C:\a\b`, `\a\b` or `a\b` (case-insensitive) to a record number.
    pub fn find(&self, path: &str) -> Option<u32> {
        let rest = match path.get(..self.prefix.len()) {
            Some(p) if p.eq_ignore_ascii_case(&self.prefix) => &path[self.prefix.len()..],
            _ => path,
        };
        let mut cur = ROOT;
        for comp in rest.split(['\\', '/']).filter(|c| !c.is_empty()) {
            cur = *self.tree.kids(cur).iter().find(|&&k| self.node(k).name.eq_ignore_ascii_case(comp))?;
        }
        Some(cur)
    }

    /// NTFS metadata (`$MFT`, `$Extend\…`, …): a reserved record on the way to the root.
    pub fn is_metadata(&self, mut i: u32) -> bool {
        while i != ROOT {
            if (i as u64) < FIRST_NORMAL_RECORD {
                return true;
            }
            i = self.node(i).parent;
        }
        false
    }
}

/// Bytes in clusters, summed over all streams (sparse holes and resident data take none).
/// All streams count, so CompactOS/WOF-compressed files show their real on-disk size.
fn allocated(file: &NtfsFile, cluster: u64) -> u64 {
    let mut total = 0;
    for ds in file.data_streams() {
        match file.open_stream(ds.name.as_deref()) {
            Ok(s) => {
                for e in s.extents() {
                    if let ExtentLocation::Volume { .. } = e.location {
                        total += e.length.next_multiple_of(cluster);
                    }
                }
            }
            // e.g. NTFS-compressed streams cannot be opened: approximate with the logical size
            Err(_) => total += ds.size.next_multiple_of(cluster),
        }
    }
    total
}

fn load_nodes(mft: &Mft) -> Vec<Option<Node>> {
    let cluster = mft.volume().cluster_size();
    (0..mft.record_count())
        .into_par_iter()
        .map(|n| {
            let f = mft.record(n)?;
            if !f.is_used() || f.is_extension() {
                return None;
            }
            let is_dir = f.is_directory();
            let (name, parent, linked) = if n == ROOT_RECORD {
                (String::new(), NONE, false)
            } else {
                let name = f.best_name()?;
                let pref = name.parent_reference();
                let linked = mft
                    .record(name.parent_number())
                    .is_some_and(|p| p.is_used() && p.is_directory() && p.reference() == pref);
                (name.to_os_string().to_string_lossy().into_owned(), name.parent_number() as u32, linked)
            };
            let (size, alloc) = if is_dir {
                (0, 0)
            } else {
                let size = f.data_streams().find(|s| s.name.is_none()).map_or(0, |s| s.size);
                (size, allocated(&f, cluster))
            };
            Some(Node { name: name.into_boxed_str(), parent, size, alloc, is_dir, linked })
        })
        .collect()
}

/// Parent → children index plus cumulative sizes.
pub struct Tree {
    child_start: Vec<u32>, // CSR: children of i are children[child_start[i]..child_start[i+1]]
    children: Vec<u32>,
    pub order: Vec<u32>, // BFS order from the root = every reachable entry
    pub size: Vec<u64>,  // cumulative
    pub alloc: Vec<u64>, // cumulative
    pub files: Vec<u64>, // cumulative file count
    pub orphans: usize,
}

impl Tree {
    pub fn kids(&self, i: u32) -> &[u32] {
        &self.children[self.child_start[i as usize] as usize..self.child_start[i as usize + 1] as usize]
    }

    fn build(nodes: &[Option<Node>]) -> Tree {
        let n = nodes.len();
        let parent_of = |i: usize| nodes[i].as_ref().filter(|x| x.linked).map(|x| x.parent as usize);

        let mut child_start = vec![0u32; n + 1];
        let mut orphans = 0;
        for i in 0..n {
            match parent_of(i) {
                Some(p) => child_start[p + 1] += 1,
                None if nodes[i].is_some() && i != ROOT as usize => orphans += 1,
                None => {}
            }
        }
        for i in 0..n {
            child_start[i + 1] += child_start[i];
        }
        let mut fill = child_start.clone();
        let mut children = vec![0u32; child_start[n] as usize];
        for i in 0..n {
            if let Some(p) = parent_of(i) {
                children[fill[p] as usize] = i as u32;
                fill[p] += 1;
            }
        }

        let field = |f: fn(&Node) -> u64| -> Vec<u64> { nodes.iter().map(|x| x.as_ref().map_or(0, f)).collect() };
        let mut t = Tree {
            child_start,
            children,
            order: Vec::with_capacity(n),
            size: field(|x| x.size),
            alloc: field(|x| x.alloc),
            files: field(|x| !x.is_dir as u64),
            orphans,
        };
        if nodes.get(ROOT as usize).is_some_and(|r| r.is_some()) {
            t.order = t.subtree_order(ROOT);
        }
        // Reverse BFS order visits every child before its parent.
        for &i in t.order.iter().rev().filter(|&&i| i != ROOT) {
            let (i, p) = (i as usize, nodes[i as usize].as_ref().unwrap().parent as usize);
            t.size[p] += t.size[i];
            t.alloc[p] += t.alloc[i];
            t.files[p] += t.files[i];
        }
        t
    }

    /// `root` and everything below it, parents before children.
    pub fn subtree_order(&self, root: u32) -> Vec<u32> {
        let mut order = vec![root];
        let mut h = 0;
        while h < order.len() {
            let i = order[h];
            h += 1;
            order.extend_from_slice(self.kids(i));
        }
        order
    }
}

/// A synthetic tree (for tests and `ipc-selftest`): `entries` are (parent, name, is_dir, size);
/// the root is record 5 and entry `k` becomes record `6 + k`.
pub fn synthetic(entries: &[(u32, &str, bool, u64)]) -> FileSystem {
    let mut nodes: Vec<Option<Node>> = vec![None; ROOT as usize];
    let root = Node { name: "".into(), parent: NONE, size: 0, alloc: 0, is_dir: true, linked: false };
    nodes.push(Some(root));
    for &(parent, name, is_dir, size) in entries {
        nodes.push(Some(Node { name: name.into(), parent, size, alloc: size, is_dir, linked: true }));
    }
    FileSystem::from_nodes("T:".into(), nodes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_round_trips_and_a_corrupt_cache_is_an_error() {
        let dir = std::env::temp_dir().join(format!("mft-cache-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("good.cache");
        let fs = synthetic(&[(ROOT, "a", true, 0), (ROOT + 1, "f.bin", false, 1234)]);
        fs.save(&good).unwrap();
        let back = FileSystem::load(&good).unwrap();
        assert_eq!(back.prefix, "T:");
        assert_eq!(back.full_path(ROOT + 2), fs.full_path(ROOT + 2));

        let bad = dir.join("bad.cache");
        std::fs::write(&bad, b"not a cache at all, just text").unwrap();
        assert!(FileSystem::load(&bad).is_err());
        let truncated = dir.join("truncated.cache");
        std::fs::write(&truncated, &std::fs::read(&good).unwrap()[..20]).unwrap();
        assert!(FileSystem::load(&truncated).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
