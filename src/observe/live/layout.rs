//! Writes `layout-<run>.bin`: the treemap rectangles and the file table, as columns indexed by
//! MFT record number (see `format::layout`).

use std::io;
use std::path::Path;

use super::format::{layout as L, put_f32, put_u16, put_u32, put_u64};
use super::write_temporary_file;
use crate::fstree::{FileSystem, NONE};
use crate::space::treemap::TreemapSpace;

pub fn write_layout(path: &Path, run_id: u64, fs: &FileSystem, space: &TreemapSpace) -> io::Result<()> {
    let n = fs.nodes.len();
    let root = space.root();

    // Parents come before children in BFS order, so depth is one pass.
    let mut in_layout = vec![false; n];
    let mut depth = vec![0u16; n];
    for &i in &fs.tree.subtree_order(root) {
        in_layout[i as usize] = true;
        if i != root {
            depth[i as usize] = depth[fs.node(i).parent as usize].saturating_add(1);
        }
    }

    let mut name_off = Vec::with_capacity(n + 1);
    let mut names = Vec::new();
    let too_big = || io::Error::other("layout name table exceeds 4 GiB");
    for i in 0..n {
        name_off.push(u32::try_from(names.len()).map_err(|_| too_big())?);
        if in_layout[i] {
            names.extend_from_slice(fs.node(i as u32).name.as_bytes());
        }
    }
    name_off.push(u32::try_from(names.len()).map_err(|_| too_big())?);

    let secs = L::sections(n, names.len());
    let mut buf = vec![0u8; secs[L::NAMES].0 + secs[L::NAMES].1];

    buf[L::OFF_MAGIC..L::OFF_MAGIC + 8].copy_from_slice(L::MAGIC);
    put_u32(&mut buf, L::OFF_VERSION, super::format::VERSION);
    put_u32(&mut buf, L::OFF_HEADER_SIZE, L::HEADER_SIZE as u32);
    put_u64(&mut buf, L::OFF_RUN_ID, run_id);
    put_u64(&mut buf, L::OFF_N, n as u64);
    put_u32(&mut buf, L::OFF_ROOT, root);
    let prefix = fs.prefix.as_bytes();
    let plen = prefix.len().min(L::PREFIX_LEN);
    buf[L::OFF_PREFIX..L::OFF_PREFIX + plen].copy_from_slice(&prefix[..plen]);
    for (s, &(off, len)) in secs.iter().enumerate() {
        put_u64(&mut buf, L::OFF_SECTIONS + 16 * s, off as u64);
        put_u64(&mut buf, L::OFF_SECTIONS + 16 * s + 8, len as u64);
    }

    let col = |s: usize| secs[s].0;
    for i in 0..n {
        if !in_layout[i] {
            put_u32(&mut buf, col(L::PARENT) + 4 * i, NONE);
            continue; // everything else stays zero
        }
        let rec = i as u32;
        let node = fs.node(rec);
        let r = space.rect(rec);
        put_f32(&mut buf, col(L::X) + 4 * i, r.x as f32);
        put_f32(&mut buf, col(L::Y) + 4 * i, r.y as f32);
        put_f32(&mut buf, col(L::W) + 4 * i, r.w as f32);
        put_f32(&mut buf, col(L::H) + 4 * i, r.h as f32);
        put_u32(&mut buf, col(L::PARENT) + 4 * i, if rec == root { NONE } else { node.parent });
        put_u16(&mut buf, col(L::DEPTH) + 2 * i, depth[i]);
        let mut flags = L::FLAG_IN_LAYOUT;
        if node.is_dir {
            flags |= L::FLAG_DIR;
        }
        if fs.is_metadata(rec) {
            flags |= L::FLAG_METADATA;
        }
        buf[col(L::FLAGS) + i] = flags;
        put_u64(&mut buf, col(L::SIZE) + 8 * i, fs.tree.size[i]);
        put_u64(&mut buf, col(L::ALLOC) + 8 * i, fs.tree.alloc[i]);
    }
    for (i, &o) in name_off.iter().enumerate() {
        put_u32(&mut buf, col(L::NAME_OFF) + 4 * i, o);
    }
    buf[col(L::NAMES)..col(L::NAMES) + names.len()].copy_from_slice(&names);

    write_temporary_file(path, &buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fstree::{synthetic, ROOT};
    use crate::observe::live::format::{get_f32, get_u32, get_u64};
    use crate::space::metric::Size;

    #[test]
    fn layout_round_trip() {
        let fs = synthetic(&[
            (ROOT, "a", true, 0),
            (ROOT, "b", true, 0),
            (6, "f1", false, 600),
            (6, "žluťoučký.txt", false, 100),
            (7, "f3", false, 300),
        ]);
        let space = TreemapSpace::build(&fs, ROOT, &Size);
        let dir = std::env::temp_dir().join(format!("mft-tree-layout-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layout.bin");
        write_layout(&path, 0xABCD, &fs, &space).unwrap();
        let b = std::fs::read(&path).unwrap();

        assert_eq!(&b[..8], L::MAGIC);
        assert_eq!(get_u64(&b, L::OFF_RUN_ID), 0xABCD);
        let n = get_u64(&b, L::OFF_N) as usize;
        assert_eq!(n, fs.nodes.len());
        assert_eq!(get_u32(&b, L::OFF_ROOT), ROOT);
        assert_eq!(&b[L::OFF_PREFIX..L::OFF_PREFIX + 3], b"T:\0");
        let sec = |s: usize| get_u64(&b, L::OFF_SECTIONS + 16 * s) as usize;
        for s in 0..L::SECTIONS {
            assert_eq!(sec(s) % 64, 0, "section {s} aligned");
        }
        for i in 0..n {
            let flags = b[sec(L::FLAGS) + i];
            let parent = get_u32(&b, sec(L::PARENT) + 4 * i);
            if i < ROOT as usize {
                assert_eq!((flags, parent), (0, NONE), "record {i} not in layout");
                continue;
            }
            let r = space.rect(i as u32);
            assert_eq!(get_f32(&b, sec(L::X) + 4 * i), r.x as f32);
            assert_eq!(get_f32(&b, sec(L::W) + 4 * i), r.w as f32);
            assert_eq!(get_f32(&b, sec(L::H) + 4 * i), r.h as f32);
            assert_eq!(get_u64(&b, sec(L::SIZE) + 8 * i), fs.tree.size[i]);
            assert_eq!(flags & L::FLAG_DIR != 0, fs.node(i as u32).is_dir);
            let (a, z) = (get_u32(&b, sec(L::NAME_OFF) + 4 * i) as usize, get_u32(&b, sec(L::NAME_OFF) + 4 * i + 4) as usize);
            assert_eq!(std::str::from_utf8(&b[sec(L::NAMES) + a..sec(L::NAMES) + z]).unwrap(), &*fs.node(i as u32).name);
        }
        let depth = |i: usize| u16::from_le_bytes([b[sec(L::DEPTH) + 2 * i], b[sec(L::DEPTH) + 2 * i + 1]]);
        assert_eq!((depth(5), depth(6), depth(8)), (0, 1, 2));
        assert_eq!(get_u32(&b, sec(L::PARENT) + 4 * 5), NONE, "root has no parent");
        assert_eq!(get_u32(&b, sec(L::PARENT) + 4 * 8), 6);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
