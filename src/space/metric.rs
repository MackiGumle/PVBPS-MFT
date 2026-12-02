//! Per-file metrics. One trait serves both as fitness (what individuals maximise) and as
//! treemap weight (how much area a file gets), so each metric is written once.

use crate::fstree::Node;
use crate::registry::Named;

pub trait Metric: Named {
    fn value(&self, file: &Node) -> f64;
}

pub struct Size;
pub struct LogSize;
pub struct Allocated;
pub struct Uniform;

impl Named for Size {
    fn name(&self) -> &'static str {
        "size"
    }
    fn about(&self) -> &'static str {
        "logical file size in bytes"
    }
}
impl Metric for Size {
    fn value(&self, f: &Node) -> f64 {
        f.size as f64
    }
}

impl Named for LogSize {
    fn name(&self) -> &'static str {
        "log"
    }
    fn about(&self) -> &'static str {
        "ln(1 + size): tames the ~10 orders of magnitude between file sizes"
    }
}
impl Metric for LogSize {
    fn value(&self, f: &Node) -> f64 {
        (f.size as f64).ln_1p()
    }
}

impl Named for Allocated {
    fn name(&self) -> &'static str {
        "alloc"
    }
    fn about(&self) -> &'static str {
        "bytes allocated on disk"
    }
}
impl Metric for Allocated {
    fn value(&self, f: &Node) -> f64 {
        f.alloc as f64
    }
}

impl Named for Uniform {
    fn name(&self) -> &'static str {
        "uniform"
    }
    fn about(&self) -> &'static str {
        "1 per file (as a weight: every file gets the same area)"
    }
}
impl Metric for Uniform {
    fn value(&self, _: &Node) -> f64 {
        1.0
    }
}

pub struct SqrtSize;

impl Named for SqrtSize {
    fn name(&self) -> &'static str {
        "sqrt"
    }
    fn about(&self) -> &'static str {
        "sqrt(size): between log and size; a 100x bigger file gets 10x the area"
    }
}
impl Metric for SqrtSize {
    fn value(&self, f: &Node) -> f64 {
        (f.size as f64).sqrt()
    }
}

/// Every metric selectable with `--fitness` / `--weight`.
pub const METRICS: &[&dyn Metric] = &[&LogSize, &Size, &SqrtSize, &Allocated, &Uniform];
