//! `mft-tree ipc-selftest`: publishes a synthetic run without a volume or admin rights, for
//! testing viewers and the Python reader (`viewer/tests`).
//!
//! The fixture (relied on by `viewer/tests/test_mftview.py`):
//! - root (record 5) contains directories `d0`, `d1`, `d2` (records 6–8);
//! - each `dK` holds files `fK_0.bin` … `fK_3.bin` (records 9–20, in that order) of size
//!   `(index + 1) * 1000` bytes, where index counts the files from 0 to 11;
//! - epoch n, individual i: x = y = fitness = (n + i) % 4096, file = (n + i) as u32 (wrapping),
//!   best = mean = evaluations = n. Any mix of two epochs fails `check`.

use std::io;
use std::path::Path;

use super::{LiveInfo, LiveObserver};
use crate::fstree::{synthetic, ROOT};
use crate::observe::{EpochObserver, EpochRecord, Visit};
use crate::space::metric::Size;
use crate::space::treemap::TreemapSpace;

/// The self-consistent epoch `n` (see the module docs).
pub fn record(n: u64, pop: usize) -> EpochRecord {
    let individuals = (0..pop)
        .map(|i| {
            let v = ((n + i as u64) % 4096) as f64;
            Visit {
                id: i,
                pos: vec![v, v],
                file: (n as u32).wrapping_add(i as u32),
                name: String::new(),
                path: String::new(),
                size: 0,
                fitness: v,
                metadata: false,
            }
        })
        .collect();
    EpochRecord { epoch: n as usize, best: n as f64, mean: n as f64, evaluations: n, individuals }
}

/// Checks a slot written from `record`; returns its epoch, or a description of the mismatch.
#[cfg(test)]
pub fn check(slot: &[u8], pop: usize) -> Result<u64, String> {
    use super::format::{get_f32, get_f64, get_u32, get_u64, live as V};
    let n = get_u64(slot, V::SLOT_EPOCH);
    let nf = n as f64;
    if get_f64(slot, V::SLOT_BEST) != nf || get_f64(slot, V::SLOT_MEAN) != nf || get_u64(slot, V::SLOT_EVALUATIONS) != n {
        return Err(format!("epoch {n}: header mismatch"));
    }
    let [cx, cy, cf, cfit] = V::columns(pop);
    for i in 0..pop {
        let v = ((n + i as u64) % 4096) as f32;
        let ok = get_f32(slot, cx + 4 * i) == v
            && get_f32(slot, cy + 4 * i) == v
            && get_f32(slot, cfit + 4 * i) == v
            && get_u32(slot, cf + 4 * i) == (n as u32).wrapping_add(i as u32);
        if !ok {
            return Err(format!("epoch {n}: individual {i} mismatch"));
        }
    }
    Ok(n)
}

/// Publishes `epochs` epochs of the fixture as fast as possible; returns the run id.
pub fn run(dir: &Path, epochs: u64, pop: u32, k: u32) -> io::Result<u64> {
    let names: Vec<String> = (0..3).flat_map(|d| (0..4).map(move |j| format!("f{d}_{j}.bin"))).collect();
    let mut entries = vec![(ROOT, "d0", true, 0), (ROOT, "d1", true, 0), (ROOT, "d2", true, 0)];
    for (idx, name) in names.iter().enumerate() {
        entries.push((ROOT + 1 + (idx / 4) as u32, name.as_str(), false, (idx as u64 + 1) * 1000));
    }
    let fs = synthetic(&entries);
    let space = TreemapSpace::build(&fs, ROOT, &Size);
    let info = LiveInfo { k, pop, epochs_total: epochs, seed: 0, meta: "algo=selftest\n".into() };
    let mut live = LiveObserver::create(dir, &fs, &space, info)?;
    for n in 0..epochs {
        live.on_epoch(&record(n, pop as usize))?;
    }
    live.finish()?;
    Ok(live.run_id)
}
