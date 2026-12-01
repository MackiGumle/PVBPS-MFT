//! Firefly algorithm (X.-S. Yang, 2008). Brightness is fitness; every firefly moves toward
//! each brighter one with attractiveness β0·e^(−γr²) plus a random step α. The brightest one
//! walks randomly and keeps the step only if it improves.

use rand::rngs::StdRng;
use rand::Rng;

use super::{AlgorithmFactory, Optimizer, Population};
use crate::registry::{Named, ParamSpec, Params};
use crate::space::Evaluator;

pub struct FireflyFactory;

const PARAMS: &[ParamSpec] = &[
    ParamSpec { key: "alpha", default: "0.05", help: "random step, as a fraction of the space width" },
    ParamSpec { key: "beta0", default: "1.0", help: "attractiveness at distance 0" },
    ParamSpec { key: "gamma", default: "1.0", help: "light absorption (higher = more local attraction)" },
    ParamSpec { key: "alpha_decay", default: "0.97", help: "alpha is multiplied by this every epoch" },
];

impl Named for FireflyFactory {
    fn name(&self) -> &'static str {
        "firefly"
    }
    fn about(&self) -> &'static str {
        "Firefly algorithm: dimmer fireflies fly toward brighter (bigger) files"
    }
}

impl AlgorithmFactory for FireflyFactory {
    fn params(&self) -> &'static [ParamSpec] {
        PARAMS
    }
    fn build(&self, p: &Params) -> Result<Box<dyn Optimizer>, String> {
        Ok(Box::new(Firefly {
            alpha: p.get("alpha")?,
            beta0: p.get("beta0")?,
            gamma: p.get("gamma")?,
            alpha_decay: p.get("alpha_decay")?,
        }))
    }
}

struct Firefly {
    alpha: f64,
    beta0: f64,
    gamma: f64,
    alpha_decay: f64,
}

impl Firefly {
    /// `from` moved by `pull` of the way toward `to`, plus a random α step.
    fn shifted(&self, from: &[f64], to: &[f64], pull: f64, ev: &Evaluator, rng: &mut StdRng) -> Vec<f64> {
        from.iter()
            .zip(to)
            .enumerate()
            .map(|(d, (a, b))| a + pull * (b - a) + self.alpha * ev.span(d) * (rng.random::<f64>() - 0.5))
            .collect()
    }
}

impl Optimizer for Firefly {
    fn step(&mut self, pop: &mut Population, ev: &Evaluator, rng: &mut StdRng) {
        for i in 0..pop.len() {
            let mut attracted = false;
            for j in 0..pop.len() {
                let (xi, xj) = (&pop.members[i], &pop.members[j]);
                if xj.eval.fitness <= xi.eval.fitness {
                    continue;
                }
                let r2: f64 = xi.pos.iter().zip(&xj.pos).map(|(a, b)| (a - b).powi(2)).sum();
                let beta = self.beta0 * (-self.gamma * r2).exp();
                let new = self.shifted(&xi.pos, &xj.pos, beta, ev, rng);
                pop.move_to(i, new, ev);
                attracted = true;
            }
            if !attracted {
                let here = pop.members[i].pos.clone();
                let new = self.shifted(&here, &here, 0.0, ev, rng);
                pop.try_move(i, new, ev);
            }
        }
        self.alpha *= self.alpha_decay;
    }
}
