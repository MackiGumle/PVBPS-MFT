//! The `scan` command's output: summary, size tree, largest files, CSV export.

use std::cmp::Reverse;
use std::fs::File;
use std::io::BufWriter;

use humansize::{format_size, BINARY};

use crate::fstree::{FileSystem, Res, ROOT};

pub fn human(b: u64) -> String {
    format_size(b, BINARY)
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum SortKey {
    Size,
    Alloc,
}

pub fn print_report(fs: &FileSystem, depth: usize, top: usize, sort: SortKey) {
    let t = &fs.tree;
    let key = match sort {
        SortKey::Alloc => &t.alloc,
        SortKey::Size => &t.size,
    };
    let r = ROOT as usize;
    let dirs = t.order.iter().filter(|&&i| fs.node(i).is_dir).count();

    println!("Volume            {}\\", fs.prefix);
    if let Some(s) = &fs.stats {
        println!("MFT               {} ({} records), {} corrupt", human(s.mft_bytes), s.records, s.corrupt);
        println!(
            "Time              read {:.0} ms ({:.0} MiB/s), parse {:.0} ms",
            s.read.as_secs_f64() * 1e3,
            s.mft_bytes as f64 / (1 << 20) as f64 / s.read.as_secs_f64(),
            s.parse.as_secs_f64() * 1e3
        );
    }
    println!("Entries           {} files, {} directories ({} unlinked)", t.files[r], dirs, t.orphans);
    println!("Total size        {}", human(t.size[r]));
    println!("Total allocated   {}", human(t.alloc[r]));
    if depth == 0 {
        return;
    }

    println!("\n{:>11} {:>11} {:>7} {:>9}  Name", "Size", "Allocated", "%", "Files");
    print_level(fs, key, ROOT, 0, depth, top, key[r]);

    let mut files: Vec<u32> = t.order.iter().copied().filter(|&i| !fs.node(i).is_dir).collect();
    let k = top.min(files.len());
    if k > 0 {
        files.select_nth_unstable_by_key(k - 1, |&i| Reverse(key[i as usize]));
        files.truncate(k);
        files.sort_unstable_by_key(|&i| Reverse(key[i as usize]));
        println!("\nLargest files:");
        for i in files {
            println!("{:>11} {:>11}  {}", human(t.size[i as usize]), human(t.alloc[i as usize]), fs.full_path(i));
        }
    }
}

fn print_level(fs: &FileSystem, key: &[u64], at: u32, depth: usize, max_depth: usize, top: usize, total: u64) {
    if depth >= max_depth {
        return;
    }
    let t = &fs.tree;
    let mut kids = t.kids(at).to_vec();
    kids.sort_unstable_by_key(|&c| Reverse(key[c as usize]));
    for &c in kids.iter().take(top) {
        let x = fs.node(c);
        let pct = if total > 0 { key[c as usize] as f64 * 100.0 / total as f64 } else { 0.0 };
        println!(
            "{:>11} {:>11} {:>6.2}% {:>9}  {}{}{}",
            human(t.size[c as usize]),
            human(t.alloc[c as usize]),
            pct,
            t.files[c as usize],
            "  ".repeat(depth),
            x.name,
            if x.is_dir { "\\" } else { "" }
        );
        if x.is_dir {
            print_level(fs, key, c, depth + 1, max_depth, top, total);
        }
    }
    if kids.len() > top {
        println!("{:>42}{}... {} more", "", "  ".repeat(depth), kids.len() - top);
    }
}

pub fn write_csv(fs: &FileSystem, path: &str) -> Res<u64> {
    let t = &fs.tree;
    let mut w = csv::Writer::from_writer(BufWriter::with_capacity(1 << 20, File::create(path)?));
    w.write_record(["path", "is_dir", "size", "allocated", "files"])?;
    // Depth-first so the path can be built incrementally in one buffer.
    let mut buf = String::new();
    let mut lens: Vec<usize> = Vec::new();
    let mut stack = vec![(ROOT, 0usize)];
    let mut rows = 0;
    while let Some((i, d)) = stack.pop() {
        if d == 0 {
            buf = format!("{}\\", fs.prefix);
        } else {
            buf.truncate(lens[d - 1]);
            if d > 1 {
                buf.push('\\');
            }
            buf.push_str(&fs.node(i).name);
        }
        lens.truncate(d);
        lens.push(buf.len());
        let u = i as usize;
        w.write_record([
            buf.as_str(),
            if fs.node(i).is_dir { "1" } else { "0" },
            &t.size[u].to_string(),
            &t.alloc[u].to_string(),
            &t.files[u].to_string(),
        ])?;
        rows += 1;
        stack.extend(t.kids(i).iter().rev().map(|&c| (c, d + 1)));
    }
    w.flush()?;
    Ok(rows)
}
