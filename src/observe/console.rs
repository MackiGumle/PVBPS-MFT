//! Progress per epoch and, at the end, the best distinct files the swarm found.

use std::collections::HashMap;
use std::io;

use super::{EpochObserver, EpochRecord, Visit};
use crate::report::human;

pub struct ConsoleObserver {
    epochs: usize,
    found: HashMap<u32, (Visit, u32)>, // file → (visit, times visited)
}

impl ConsoleObserver {
    pub fn new(epochs: usize) -> Self {
        ConsoleObserver { epochs, found: HashMap::new() }
    }
}

impl EpochObserver for ConsoleObserver {
    fn on_epoch(&mut self, rec: &EpochRecord) -> io::Result<()> {
        let best = rec.individuals.iter().max_by(|a, b| a.fitness.total_cmp(&b.fitness));
        println!(
            "epoch {:>4}/{}  best {:>10.3}  mean {:>10.3}  evals {:>8}  {}",
            rec.epoch,
            self.epochs,
            rec.best,
            rec.mean,
            rec.evaluations,
            best.map_or(String::new(), |b| format!("{} ({})", b.path, human(b.size)))
        );
        for v in &rec.individuals {
            self.found.entry(v.file).or_insert_with(|| (v.clone(), 0)).1 += 1;
        }
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        let mut found: Vec<_> = self.found.values().collect();
        found.sort_by(|a, b| b.0.fitness.total_cmp(&a.0.fitness));
        println!("\n{} distinct files visited. Best:", found.len());
        for (v, visits) in found.iter().take(10) {
            println!("{:>11}  {:>4}x  {}", human(v.size), visits, v.path);
        }
        Ok(())
    }
}
