//! Population-based optimizers. The shared mechanics (population, moves, best tracking) live
//! here; each algorithm only describes how individuals move.
//!
//! To add an algorithm: implement `Optimizer` + `AlgorithmFactory` in a new module and add the
//! factory to `ALGORITHMS`. Nothing else changes; the tests pick it up from the registry.

pub mod firefly;
pub mod soma;

use rand::rngs::StdRng;

use crate::registry::{Named, ParamSpec, Params};
use crate::space::{Eval, Evaluator};

#[derive(Clone)]
pub struct Individual {
    pub id: usize,
    pub pos: Vec<f64>,
    pub eval: Eval,
}

pub struct Population {
    pub members: Vec<Individual>,
}

impl Population {
    pub fn random(size: usize, ev: &Evaluator, rng: &mut StdRng) -> Self {
        let members = (0..size)
            .map(|id| {
                let pos = ev.random_point(rng);
                let eval = ev.evaluate(&pos);
                Individual { id, pos, eval }
            })
            .collect();
        Population { members }
    }

    pub fn len(&self) -> usize {
        self.members.len()
    }

    pub fn best_index(&self) -> usize {
        (0..self.len())
            .max_by(|&a, &b| self.members[a].eval.fitness.total_cmp(&self.members[b].eval.fitness))
            .expect("empty population")
    }

    pub fn best(&self) -> &Individual {
        &self.members[self.best_index()]
    }

    pub fn mean_fitness(&self) -> f64 {
        self.members.iter().map(|m| m.eval.fitness).sum::<f64>() / self.len() as f64
    }

    /// Clamps and evaluates `pos`, then moves individual `i` there unconditionally.
    pub fn move_to(&mut self, i: usize, pos: Vec<f64>, ev: &Evaluator) {
        let (pos, eval) = Self::place(pos, ev);
        let m = &mut self.members[i];
        m.pos = pos;
        m.eval = eval;
    }

    /// Clamps and evaluates `pos`; moves individual `i` there only if that is an improvement.
    pub fn try_move(&mut self, i: usize, pos: Vec<f64>, ev: &Evaluator) -> bool {
        let (pos, eval) = Self::place(pos, ev);
        let m = &mut self.members[i];
        let better = eval.fitness > m.eval.fitness;
        if better {
            m.pos = pos;
            m.eval = eval;
        }
        better
    }

    fn place(mut pos: Vec<f64>, ev: &Evaluator) -> (Vec<f64>, Eval) {
        ev.clamp(&mut pos);
        let eval = ev.evaluate(&pos);
        (pos, eval)
    }
}

/// One epoch of an algorithm.
pub trait Optimizer {
    fn step(&mut self, pop: &mut Population, ev: &Evaluator, rng: &mut StdRng);
}

/// Builds an optimizer from its declared parameters.
pub trait AlgorithmFactory: Named {
    fn params(&self) -> &'static [ParamSpec];
    fn build(&self, params: &Params) -> Result<Box<dyn Optimizer>, String>;
}

/// Every algorithm selectable with `--algo`.
pub const ALGORITHMS: &[&dyn AlgorithmFactory] = &[&firefly::FireflyFactory, &soma::SomaFactory];

#[cfg(test)]
mod tests {
    use rand::SeedableRng;

    use super::*;
    use crate::fstree::{testing::synthetic, ROOT};
    use crate::space::metric::Size;
    use crate::space::Space;

    const N: usize = 40;
    const FIRST: u32 = ROOT + 1;

    /// N×N grid of files; file sizes form a Gaussian peak at (0.7, 0.3).
    struct Grid;
    impl Space for Grid {
        fn bounds(&self) -> &[(f64, f64)] {
            &[(0.0, 1.0), (0.0, 1.0)]
        }
        fn locate(&self, p: &[f64]) -> Option<u32> {
            let cell = |v: f64| ((v * N as f64) as usize).min(N - 1);
            Some(FIRST + (cell(p[1]) * N + cell(p[0])) as u32)
        }
    }

    fn peak_fs() -> crate::fstree::FileSystem {
        let names: Vec<String> = (0..N * N).map(|i| format!("f{i}")).collect();
        let entries: Vec<_> = (0..N * N)
            .map(|i| {
                let (cx, cy) = (((i % N) as f64 + 0.5) / N as f64, ((i / N) as f64 + 0.5) / N as f64);
                let size = 1e6 * (-((cx - 0.7).powi(2) + (cy - 0.3).powi(2)) / 0.02).exp();
                (ROOT, names[i].as_str(), false, size as u64)
            })
            .collect();
        synthetic(&entries)
    }

    fn run(factory: &dyn AlgorithmFactory, raw: &[String]) -> (f64, f64, f64) {
        let fs = peak_fs();
        let ev = Evaluator::new(&Grid, &Size, &fs);
        let max = fs.nodes.iter().flatten().filter(|n| !n.is_dir).map(|n| n.size).max().unwrap() as f64;
        let mut opt = factory.build(&Params::new(factory.params(), raw).unwrap()).unwrap();
        let mut rng = StdRng::seed_from_u64(7);
        let mut pop = Population::random(20, &ev, &mut rng);
        let start = pop.best().eval.fitness;
        for _ in 0..30 {
            opt.step(&mut pop, &ev, &mut rng);
        }
        (start, pop.best().eval.fitness, max)
    }

    #[test]
    fn every_algorithm_climbs_the_peak() {
        for f in ALGORITHMS {
            let (start, end, max) = run(*f, &[]);
            assert!(end >= start, "{}: got worse", f.name());
            assert!(end >= 0.9 * max, "{}: best {end} < 90% of {max}", f.name());
        }
    }

    #[test]
    fn every_soma_strategy_climbs_the_peak() {
        for s in soma::STRATEGIES {
            let (_, end, max) = run(&soma::SomaFactory, &[format!("strategy={}", s.name())]);
            assert!(end >= 0.9 * max, "soma/{}: best {end} < 90% of {max}", s.name());
        }
    }

    #[test]
    fn unknown_parameter_is_rejected() {
        for f in ALGORITHMS {
            assert!(Params::new(f.params(), &["nope=1".into()]).is_err());
        }
    }
}
