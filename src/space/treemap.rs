//! The file tree laid out as a nested squarified treemap on the unit square (like WizTree's
//! map). A point belongs to the file whose rectangle contains it.

use driveleaf_treemap::{squarify, Rect};

use super::metric::Metric;
use super::Space;
use crate::fstree::FileSystem;

const EMPTY: Rect = Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
const UNIT: [(f64, f64); 2] = [(0.0, 1.0), (0.0, 1.0)];

pub struct TreemapSpace<'a> {
    fs: &'a FileSystem,
    root: u32,
    rects: Vec<Rect>, // indexed by record number; EMPTY outside the layout
}

impl<'a> TreemapSpace<'a> {
    /// Lays out `root`'s subtree. A file's area is proportional to `weight`; a directory's to
    /// the sum of its contents. Zero-weight entries get no area and cannot be landed on.
    pub fn build(fs: &'a FileSystem, root: u32, weight: &dyn Metric) -> Self {
        let n = fs.nodes.len();
        let order = fs.tree.subtree_order(root);

        let mut w = vec![0f64; n];
        for &i in order.iter().rev() {
            let node = fs.node(i);
            if !node.is_dir {
                w[i as usize] = weight.value(node).max(0.0);
            }
            if i != root {
                w[node.parent as usize] += w[i as usize];
            }
        }

        let mut rects = vec![EMPTY; n];
        if w[root as usize] > 0.0 {
            rects[root as usize] = Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };
        }
        // Explicit stack: paths can be deeper than the call stack likes.
        let mut stack = vec![root];
        let (mut kids, mut weights) = (Vec::new(), Vec::new());
        while let Some(d) = stack.pop() {
            kids.clear();
            kids.extend(fs.tree.kids(d).iter().copied().filter(|&k| w[k as usize] > 0.0));
            kids.sort_unstable_by(|&a, &b| w[b as usize].total_cmp(&w[a as usize]));
            weights.clear();
            weights.extend(kids.iter().map(|&k| w[k as usize]));
            let area = rects[d as usize];
            squarify(&weights, area, |idx, r| rects[kids[idx] as usize] = r);
            stack.extend(kids.iter().copied().filter(|&k| fs.node(k).is_dir));
        }
        TreemapSpace { fs, root, rects }
    }

    /// The directory whose subtree fills the unit square.
    pub fn root(&self) -> u32 {
        self.root
    }

    /// A file's or directory's rectangle (all zero if it has no area or is outside the layout).
    pub fn rect(&self, i: u32) -> Rect {
        self.rects[i as usize]
    }
}

impl Space for TreemapSpace<'_> {
    fn bounds(&self) -> &[(f64, f64)] {
        &UNIT
    }

    /// Descends from the root into the child containing the point. Floating-point seams
    /// between siblings fall to the nearest child, so every point maps to some file.
    fn locate(&self, p: &[f64]) -> Option<u32> {
        let (x, y) = (p[0], p[1]);
        let mut cur = self.root;
        loop {
            if !self.fs.node(cur).is_dir {
                return Some(cur);
            }
            let mut best = None;
            let mut best_d = f64::INFINITY;
            for &k in self.fs.tree.kids(cur) {
                let r = &self.rects[k as usize];
                if r.w <= 0.0 || r.h <= 0.0 {
                    continue;
                }
                let dx = (r.x - x).max(x - (r.x + r.w)).max(0.0);
                let dy = (r.y - y).max(y - (r.y + r.h)).max(0.0);
                let d = dx * dx + dy * dy;
                if d < best_d {
                    best_d = d;
                    best = Some(k);
                    if d == 0.0 {
                        break;
                    }
                }
            }
            cur = best?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fstree::{synthetic, ROOT};
    use crate::space::metric::{Size, Uniform};

    // root(5) ─ a(6) ─ f1(8) 600, f2(9) 100
    //         ├ b(7) ─ f3(10) 200, c(11) ─ f4(12) 100
    //         └ f5(13) 0
    fn sample() -> FileSystem {
        synthetic(&[
            (ROOT, "a", true, 0),
            (ROOT, "b", true, 0),
            (6, "f1", false, 600),
            (6, "f2", false, 100),
            (7, "f3", false, 200),
            (7, "c", true, 0),
            (11, "f4", false, 100),
            (ROOT, "f5", false, 0),
        ])
    }

    fn area(r: Rect) -> f64 {
        r.w * r.h
    }

    #[test]
    fn areas_are_proportional_and_children_tile_parents() {
        let fs = sample();
        let s = TreemapSpace::build(&fs, ROOT, &Size);
        for (file, size) in [(8, 600.0), (9, 100.0), (10, 200.0), (12, 100.0)] {
            assert!((area(s.rect(file)) - size / 1000.0).abs() < 1e-12, "file {file}");
        }
        assert_eq!(area(s.rect(13)), 0.0, "empty file gets no area");
        for dir in [ROOT, 6, 7, 11] {
            let kids: f64 = fs.tree.kids(dir).iter().map(|&k| area(s.rect(k))).sum();
            assert!((kids - area(s.rect(dir))).abs() < 1e-12, "dir {dir}");
        }
    }

    #[test]
    fn locate_round_trips_every_file_center() {
        let fs = sample();
        for weight in [&Size as &dyn Metric, &Uniform] {
            let s = TreemapSpace::build(&fs, ROOT, weight);
            for file in [8, 9, 10, 12] {
                let r = s.rect(file);
                assert_eq!(s.locate(&[r.x + r.w / 2.0, r.y + r.h / 2.0]), Some(file));
            }
            // corners and edges still land somewhere
            for p in [[0.0, 0.0], [1.0, 1.0], [1.0, 0.0], [0.5, 1.0]] {
                assert!(s.locate(&p).is_some());
            }
        }
    }

    #[test]
    fn subtree_root_uses_whole_square() {
        let fs = sample();
        let s = TreemapSpace::build(&fs, 7, &Size);
        assert!((area(s.rect(10)) - 200.0 / 300.0).abs() < 1e-12);
        assert_eq!(area(s.rect(8)), 0.0, "outside the subtree");
    }
}
