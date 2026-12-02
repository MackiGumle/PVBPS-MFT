//! SOMA, the Self-Organizing Migrating Algorithm (I. Zelinka). In each migration loop an
//! individual travels toward a target along x + (L − x)·t·PRTVector, for t = step, 2·step, …
//! up to path_length, and ends at the best position it sampled.
//!
//! Who migrates toward whom is a `MigrationStrategy`; add one by implementing the trait and
//! listing it in `STRATEGIES`.

use rand::rngs::StdRng;
use rand::Rng;

use super::{AlgorithmFactory, Individual, Optimizer, Population};
use crate::registry::{lookup, Named, ParamSpec, Params};
use crate::space::Evaluator;

pub trait MigrationStrategy: Named {
    /// Indices into `snapshot` (the population at the start of the loop) that individual `i`
    /// migrates toward, in order.
    fn targets(&self, snapshot: &[Individual], leader: usize, i: usize, rng: &mut StdRng) -> Vec<usize>;
}

pub struct AllToOne;
pub struct AllToAll;
pub struct AllToRandom;

impl Named for AllToOne {
    fn name(&self) -> &'static str {
        "all-to-one"
    }
    fn about(&self) -> &'static str {
        "everyone migrates toward the leader (the best individual)"
    }
}
impl MigrationStrategy for AllToOne {
    fn targets(&self, _: &[Individual], leader: usize, i: usize, _: &mut StdRng) -> Vec<usize> {
        if i == leader { vec![] } else { vec![leader] }
    }
}

impl Named for AllToAll {
    fn name(&self) -> &'static str {
        "all-to-all"
    }
    fn about(&self) -> &'static str {
        "everyone migrates toward every other individual"
    }
}
impl MigrationStrategy for AllToAll {
    fn targets(&self, snapshot: &[Individual], _: usize, i: usize, _: &mut StdRng) -> Vec<usize> {
        (0..snapshot.len()).filter(|&j| j != i).collect()
    }
}

impl Named for AllToRandom {
    fn name(&self) -> &'static str {
        "all-to-random"
    }
    fn about(&self) -> &'static str {
        "everyone migrates toward one randomly chosen other individual"
    }
}
impl MigrationStrategy for AllToRandom {
    fn targets(&self, snapshot: &[Individual], _: usize, i: usize, rng: &mut StdRng) -> Vec<usize> {
        if snapshot.len() < 2 {
            return vec![];
        }
        let j = rng.random_range(0..snapshot.len() - 1);
        vec![if j >= i { j + 1 } else { j }]
    }
}

/// Every strategy selectable with `--param strategy=…`.
pub const STRATEGIES: &[&dyn MigrationStrategy] = &[&AllToOne, &AllToAll, &AllToRandom];

pub struct SomaFactory;

const PARAMS: &[ParamSpec] = &[
    ParamSpec { key: "strategy", default: "all-to-random", help: "migration strategy (see `list`)" },
    ParamSpec { key: "path_length", default: "3.0", help: "how far past the target to travel (1 = stop at it)" },
    ParamSpec { key: "step", default: "0.11", help: "sampling step along the path" },
    ParamSpec { key: "prt", default: "0.3", help: "perturbation: chance that a dimension moves at a step" },
];

impl Named for SomaFactory {
    fn name(&self) -> &'static str {
        "soma"
    }
    fn about(&self) -> &'static str {
        "Self-Organizing Migrating Algorithm: individuals migrate toward each other, keeping the best spot"
    }
}

impl AlgorithmFactory for SomaFactory {
    fn params(&self) -> &'static [ParamSpec] {
        PARAMS
    }
    fn build(&self, p: &Params) -> Result<Box<dyn Optimizer>, String> {
        let soma = Soma {
            strategy: lookup(STRATEGIES, p.str("strategy")?, "migration strategy")?,
            path_length: p.get("path_length")?,
            step: p.get("step")?,
            prt: p.get("prt")?,
        };
        if soma.step <= 0.0 || soma.path_length < soma.step {
            return Err("SOMA needs 0 < step <= path_length".into());
        }
        Ok(Box::new(soma))
    }
}

struct Soma {
    strategy: &'static dyn MigrationStrategy,
    path_length: f64,
    step: f64,
    prt: f64,
}

impl Soma {
    /// 1 for each dimension that moves at this step; at least one always does.
    fn prt_vector(&self, dims: usize, rng: &mut StdRng) -> Vec<f64> {
        let mut v: Vec<f64> = (0..dims).map(|_| (rng.random::<f64>() < self.prt) as u8 as f64).collect();
        if v.iter().all(|&m| m == 0.0) {
            v[rng.random_range(0..dims)] = 1.0;
        }
        v
    }
}

impl Optimizer for Soma {
    fn step(&mut self, pop: &mut Population, ev: &Evaluator, rng: &mut StdRng) {
        let snapshot = pop.members.clone();
        let leader = pop.best_index();
        let steps = (self.path_length / self.step + 1e-9).floor() as usize;
        for i in 0..pop.len() {
            for target in self.strategy.targets(&snapshot, leader, i, rng) {
                let start = pop.members[i].pos.clone();
                let goal = &snapshot[target].pos;
                for k in 1..=steps {
                    let t = k as f64 * self.step;
                    let prt = self.prt_vector(start.len(), rng);
                    let cand = start.iter().zip(goal).zip(&prt).map(|((x, l), m)| x + (l - x) * t * m).collect();
                    pop.try_move(i, cand, ev); // keeps the best position seen on the path
                }
            }
        }
    }
}
