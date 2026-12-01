//! Per-epoch side effects. The run loop builds one `EpochRecord` per epoch and hands it to
//! every observer; adding output (e.g. live IPC) means adding an observer.

pub mod ads;
pub mod console;
pub mod jsonl;
pub mod live;
pub mod pace;

use std::io;

use serde::{Deserialize, Serialize};

use crate::algo::Population;
use crate::fstree::NONE;
use crate::space::Evaluator;

/// Where one individual was at the end of an epoch.
#[derive(Serialize, Deserialize, Clone)]
pub struct Visit {
    pub id: usize,
    pub pos: Vec<f64>,
    pub file: u32,
    pub name: String,
    pub path: String,
    pub size: u64,
    pub fitness: f64,
    /// NTFS metadata file; never written to.
    pub metadata: bool,
}

#[derive(Serialize, Deserialize)]
pub struct EpochRecord {
    pub epoch: usize,
    pub best: f64,
    pub mean: f64,
    pub evaluations: u64,
    pub individuals: Vec<Visit>,
}

impl EpochRecord {
    /// Resolves names and paths once, for all observers.
    pub fn capture(epoch: usize, pop: &Population, ev: &Evaluator) -> Self {
        let fs = ev.fs;
        let individuals = pop
            .members
            .iter()
            .map(|m| {
                let f = m.eval.file;
                let (name, path, size, metadata) = if f == NONE {
                    (String::new(), String::new(), 0, true)
                } else {
                    let n = fs.node(f);
                    (n.name.to_string(), fs.full_path(f), n.size, fs.is_metadata(f))
                };
                Visit { id: m.id, pos: m.pos.clone(), file: f, name, path, size, fitness: m.eval.fitness, metadata }
            })
            .collect();
        EpochRecord {
            epoch,
            best: pop.best().eval.fitness,
            mean: pop.mean_fitness(),
            evaluations: ev.evaluations(),
            individuals,
        }
    }
}

pub trait EpochObserver {
    fn on_epoch(&mut self, rec: &EpochRecord) -> io::Result<()>;
    fn finish(&mut self) -> io::Result<()> {
        Ok(())
    }
}
