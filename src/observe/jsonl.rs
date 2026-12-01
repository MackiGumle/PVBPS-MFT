//! One JSON line per epoch: input for `clean` and for the visualization.

use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::Path;

use super::{EpochObserver, EpochRecord};

pub struct JsonlObserver {
    out: BufWriter<File>,
}

impl JsonlObserver {
    pub fn create(path: &Path) -> io::Result<Self> {
        Ok(JsonlObserver { out: BufWriter::new(File::create(path)?) })
    }
}

impl EpochObserver for JsonlObserver {
    fn on_epoch(&mut self, rec: &EpochRecord) -> io::Result<()> {
        serde_json::to_writer(&mut self.out, rec)?;
        self.out.write_all(b"\n")
    }

    fn finish(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

pub fn read_log(path: &Path) -> io::Result<Vec<EpochRecord>> {
    BufReader::new(File::open(path)?)
        .lines()
        .filter(|l| l.as_ref().map_or(true, |l| !l.trim().is_empty()))
        .map(|l| Ok(serde_json::from_str(&l?)?))
        .collect()
}
