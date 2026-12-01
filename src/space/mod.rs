//! The search space: where an individual is (a point) and what it is worth (a file).

pub mod metric;
pub mod treemap;

use std::cell::Cell;

use rand::rngs::StdRng;
use rand::Rng;
use serde::{Deserialize, Serialize};

use crate::fstree::{FileSystem, NONE};
use metric::Metric;

/// Geometry only: maps a point to the file it lands on.
pub trait Space {
    fn bounds(&self) -> &[(f64, f64)];
    fn locate(&self, p: &[f64]) -> Option<u32>;
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Eval {
    pub file: u32,
    pub fitness: f64,
}

/// Space + fitness metric: the single place every algorithm evaluates, clamps and samples
/// positions.
pub struct Evaluator<'a> {
    pub space: &'a dyn Space,
    pub fitness: &'a dyn Metric,
    pub fs: &'a FileSystem,
    evaluations: Cell<u64>,
}

impl<'a> Evaluator<'a> {
    pub fn new(space: &'a dyn Space, fitness: &'a dyn Metric, fs: &'a FileSystem) -> Self {
        Evaluator { space, fitness, fs, evaluations: Cell::new(0) }
    }

    pub fn evaluate(&self, p: &[f64]) -> Eval {
        self.evaluations.set(self.evaluations.get() + 1);
        match self.space.locate(p) {
            Some(file) => Eval { file, fitness: self.fitness.value(self.fs.node(file)) },
            None => Eval { file: NONE, fitness: f64::NEG_INFINITY },
        }
    }

    pub fn evaluations(&self) -> u64 {
        self.evaluations.get()
    }

    /// Width of dimension `d`; step sizes are expressed as fractions of it.
    pub fn span(&self, d: usize) -> f64 {
        let (lo, hi) = self.space.bounds()[d];
        hi - lo
    }

    pub fn clamp(&self, p: &mut [f64]) {
        for (x, &(lo, hi)) in p.iter_mut().zip(self.space.bounds()) {
            *x = x.clamp(lo, hi);
        }
    }

    pub fn random_point(&self, rng: &mut StdRng) -> Vec<f64> {
        self.space.bounds().iter().map(|&(lo, hi)| rng.random_range(lo..=hi)).collect()
    }
}
