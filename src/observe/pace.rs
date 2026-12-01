//! `--pace MS`: slows a run down so each epoch takes at least `MS` milliseconds, for watching
//! it live. Registered last, so the other observers publish an epoch before the pause.

use std::io;
use std::time::{Duration, Instant};

use super::{EpochObserver, EpochRecord};

pub struct PaceObserver {
    pace: Duration,
    last: Option<Instant>,
}

impl PaceObserver {
    pub fn new(pace: Duration) -> Self {
        PaceObserver { pace, last: None }
    }
}

impl EpochObserver for PaceObserver {
    fn on_epoch(&mut self, _: &EpochRecord) -> io::Result<()> {
        if let Some(prev) = self.last {
            if let Some(rest) = self.pace.checked_sub(prev.elapsed()) {
                std::thread::sleep(rest);
            }
        }
        self.last = Some(Instant::now());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observe::live::selftest;

    #[test]
    fn epochs_take_at_least_the_pace() {
        let mut p = PaceObserver::new(Duration::from_millis(20));
        let t = Instant::now();
        for n in 0..6 {
            p.on_epoch(&selftest::record(n, 1)).unwrap();
        }
        assert!(t.elapsed() >= Duration::from_millis(100), "5 gaps of 20 ms");
    }
}
