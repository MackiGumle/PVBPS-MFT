//! Per-epoch side effects. The run loop builds one `EpochRecord` per epoch and hands it to
//! every observer; adding output (e.g. live IPC) means adding an observer.

pub mod ads;
pub mod console;
pub mod jsonl;
pub mod live;
pub mod pace;
pub mod parent;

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
    /// Asked after every epoch; `false` ends the run early (`finish` still runs).
    fn keep_going(&self) -> bool {
        true
    }
    fn try_encrypt(&mut self, _stream: &str) -> io::Result<()> {
        Ok(())
    }
}

/// Feeds epochs `0..=epochs` (made by `next`) to every observer, stops early when one of them
/// asks to, and always finishes every observer, so buffered output is never lost.
pub fn drive(
    observers: &mut [Box<dyn EpochObserver>],
    epochs: usize,
    mut next: impl FnMut(usize) -> EpochRecord,
) -> io::Result<usize> {
    let mut done = 0;
    for epoch in 0..=epochs {
        let rec = next(epoch);
        for o in observers.iter_mut() {
            o.on_epoch(&rec)?;
        }
        done = epoch + 1;
        if observers.iter().any(|o| !o.keep_going()) {
            break;
        }
    }
    for o in observers.iter_mut() {
        o.finish()?;
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    struct Probe {
        seen: Rc<RefCell<Vec<usize>>>,
        finished: Rc<RefCell<bool>>,
        stop_after: usize,
    }

    impl EpochObserver for Probe {
        fn on_epoch(&mut self, rec: &EpochRecord) -> io::Result<()> {
            self.seen.borrow_mut().push(rec.epoch);
            Ok(())
        }
        fn finish(&mut self) -> io::Result<()> {
            *self.finished.borrow_mut() = true;
            Ok(())
        }
        fn keep_going(&self) -> bool {
            self.seen.borrow().len() < self.stop_after
        }
    }

    fn empty(epoch: usize) -> EpochRecord {
        EpochRecord { epoch, best: 0.0, mean: 0.0, evaluations: 0, individuals: vec![] }
    }

    #[test]
    fn keep_going_stops_early_and_finish_still_runs() {
        let seen = Rc::new(RefCell::new(vec![]));
        let finished = Rc::new(RefCell::new(false));
        let mut obs: Vec<Box<dyn EpochObserver>> =
            vec![Box::new(Probe { seen: seen.clone(), finished: finished.clone(), stop_after: 3 })];
        let done = drive(&mut obs, 100, empty).unwrap();
        assert_eq!(done, 3);
        assert_eq!(*seen.borrow(), vec![0, 1, 2]);
        assert!(*finished.borrow());
    }

    #[test]
    fn drive_runs_every_epoch_by_default() {
        let seen = Rc::new(RefCell::new(vec![]));
        let finished = Rc::new(RefCell::new(false));
        let mut obs: Vec<Box<dyn EpochObserver>> =
            vec![Box::new(Probe { seen: seen.clone(), finished: finished.clone(), stop_after: usize::MAX })];
        assert_eq!(drive(&mut obs, 4, empty).unwrap(), 5);
        assert_eq!(*seen.borrow(), vec![0, 1, 2, 3, 4]);
        assert!(*finished.borrow());
    }
}
