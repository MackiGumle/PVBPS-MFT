//! mft-tree — reads an NTFS volume's `$MFT` (WizTree-style) and lets a swarm of
//! bio-inspired individuals roam the file tree, laid out as a treemap.
//!
//! Raw volume access needs an elevated (Administrator) prompt.

mod algo;
mod fstree;
mod observe;
mod registry;
mod report;
mod space;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use clap::{Args, Parser, Subcommand};
use rand::rngs::StdRng;
use rand::SeedableRng;

use algo::{soma::STRATEGIES, Population, ALGORITHMS};
use fstree::{FileSystem, Res, ROOT};
use observe::ads::{remove_stream, run_parallel, AdsObserver, Tally};
use observe::console::ConsoleObserver;
use observe::jsonl::{read_log, JsonlObserver};
use observe::live::format::live::DEFAULT_K;
use observe::live::{LiveInfo, LiveObserver};
use observe::pace::PaceObserver;
use observe::{EpochObserver, EpochRecord};
use registry::{lookup, Params};
use report::SortKey;
use space::metric::METRICS;
use space::treemap::TreemapSpace;
use space::Evaluator;

#[derive(Parser)]
#[command(about = "WizTree-style NTFS scanner with a bio-inspired swarm over the file tree")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Print the size tree of a volume (and optionally export it to CSV)
    Scan(ScanArgs),
    /// Run a swarm algorithm over the volume's treemap
    Run(RunArgs),
    /// Remove the streams a previous run wrote, using its --log file
    Clean(CleanArgs),
    /// List algorithms, their parameters, SOMA strategies and metrics
    List,
    /// Publish a synthetic live run (for testing viewers; no volume or admin needed)
    #[command(hide = true)]
    IpcSelftest(SelftestArgs),
}

#[derive(Args)]
struct SelftestArgs {
    /// Live directory, as for `run --live`
    dir: PathBuf,
    #[arg(long, default_value_t = 1000)]
    epochs: u64,
    #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u32).range(1..))]
    pop: u32,
    #[arg(long, default_value_t = DEFAULT_K, value_parser = clap::value_parser!(u32).range(1..))]
    k: u32,
}

#[derive(Args)]
struct SourceArgs {
    /// Volume letter (C, C:) or a path to a raw NTFS volume image
    #[arg(default_value = "C:")]
    source: String,
    /// Cache the scanned tree in this file and reuse it on later runs
    #[arg(long)]
    cache: Option<PathBuf>,
    /// Ignore an existing cache and rescan
    #[arg(long)]
    rescan: bool,
}

impl SourceArgs {
    fn open(&self) -> Res<FileSystem> {
        FileSystem::open(&self.source, self.cache.as_deref(), self.rescan)
    }
}

#[derive(Args)]
struct ScanArgs {
    #[command(flatten)]
    src: SourceArgs,
    /// Tree depth to print
    #[arg(long, default_value_t = 2)]
    depth: usize,
    /// Entries shown per directory, and number of largest files
    #[arg(long, default_value_t = 15)]
    top: usize,
    #[arg(long, value_enum, default_value_t = SortKey::Alloc)]
    sort: SortKey,
    /// Write every file and directory with full path and sizes to this CSV file
    #[arg(long)]
    csv: Option<String>,
}

#[derive(Args)]
struct RunArgs {
    #[command(flatten)]
    src: SourceArgs,
    /// Algorithm (see `list`)
    #[arg(long, default_value = "soma")]
    algo: String,
    /// Algorithm parameter as key=value, repeatable (see `list`)
    #[arg(long = "param", short = 'p')]
    params: Vec<String>,
    #[arg(long, default_value_t = 30)]
    pop: usize,
    #[arg(long, default_value_t = 50)]
    epochs: usize,
    /// RNG seed (random if omitted; printed so a run can be repeated)
    #[arg(long)]
    seed: Option<u64>,
    /// Metric the individuals maximise (see `list`)
    #[arg(long, default_value = "log")]
    fitness: String,
    /// Metric that sets each file's treemap area (see `list`)
    #[arg(long, default_value = "log")]
    weight: String,
    /// Only lay out this directory (e.g. "C:\Users")
    #[arg(long)]
    root: Option<String>,
    /// Actually write the alternate data streams (otherwise a dry run)
    #[arg(long)]
    write: bool,
    /// Name of the alternate data stream
    #[arg(long, default_value = "swarm")]
    stream: String,
    /// Write buffered stream lines every N epochs (one file open per distinct file)
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u16).range(1..))]
    flush_every: u16,
    /// Write one JSON line per epoch here (needed for `clean`)
    #[arg(long)]
    log: Option<PathBuf>,
    /// Publish the run live for viewers in this directory (see docs/ipc-format.md)
    #[arg(long)]
    live: Option<PathBuf>,
    /// Make every epoch take at least this many milliseconds (for watching live; 0 = full speed)
    #[arg(long, default_value_t = 0)]
    pace: u64,
}

#[derive(Args)]
struct CleanArgs {
    /// JSONL log of the run to undo
    #[arg(long)]
    log: PathBuf,
    #[arg(long, default_value = "swarm")]
    stream: String,
    /// Actually remove the streams (otherwise only count them)
    #[arg(long)]
    write: bool,
}

fn scan(a: &ScanArgs) -> Res<()> {
    let fs = a.src.open()?;
    report::print_report(&fs, a.depth, a.top, a.sort);
    if let Some(p) = &a.csv {
        let t = Instant::now();
        let rows = report::write_csv(&fs, p)?;
        println!("\nWrote {rows} rows to {p} in {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
    }
    Ok(())
}

fn run(a: &RunArgs) -> Res<()> {
    // Validate everything cheap before the expensive scan.
    let factory = lookup(ALGORITHMS, &a.algo, "algorithm")?;
    let mut optimizer = factory.build(&Params::new(factory.params(), &a.params)?)?;
    let fitness = lookup(METRICS, &a.fitness, "fitness")?;
    let weight = lookup(METRICS, &a.weight, "weight")?;
    if a.pop == 0 {
        return Err("--pop must be at least 1".into());
    }

    let fs = a.src.open()?;
    if a.write && !fs.is_volume() {
        return Err("--write needs a live volume, not an image".into());
    }
    if a.write && a.src.cache.is_some() && !a.src.rescan {
        eprintln!("warning: --write with a cached tree; files changed since the scan will fail to write");
    }
    let root = match &a.root {
        Some(p) => fs.find(p).ok_or_else(|| format!("path not found in the tree: {p}"))?,
        None => ROOT,
    };

    let t = Instant::now();
    let space = TreemapSpace::build(&fs, root, weight);
    eprintln!("Treemap of {} laid out in {:.0} ms", fs.full_path(root), t.elapsed().as_secs_f64() * 1e3);
    let ev = Evaluator::new(&space, fitness, &fs);

    let seed = a.seed.unwrap_or_else(rand::random);
    eprintln!("algo {}  pop {}  epochs {}  fitness {}  weight {}  seed {seed}", factory.name(), a.pop, a.epochs, fitness.name(), weight.name());
    let mut rng = StdRng::seed_from_u64(seed);

    let mut observers: Vec<Box<dyn EpochObserver>> = vec![
        Box::new(ConsoleObserver::new(a.epochs)),
        Box::new(AdsObserver::new(&a.stream, factory.name(), a.write, a.flush_every.into())),
    ];
    if let Some(p) = &a.log {
        observers.push(Box::new(JsonlObserver::create(p)?));
    }
    if let Some(dir) = &a.live {
        let meta = format!(
            "algo={}\nparams={}\nfitness={}\nweight={}\nvolume={}\nroot={}\nstream={}\n",
            factory.name(),
            a.params.join(","),
            fitness.name(),
            weight.name(),
            fs.prefix,
            fs.full_path(root),
            a.stream
        );
        let info = LiveInfo { k: DEFAULT_K, pop: a.pop as u32, epochs_total: a.epochs as u64 + 1, seed, meta };
        let t = Instant::now();
        let live = LiveObserver::create(dir, &fs, &space, info)?;
        eprintln!("Live run {:016x} in {} (layout {:.0} ms)", live.run_id, dir.display(), t.elapsed().as_secs_f64() * 1e3);
        observers.push(Box::new(live));
    }
    if a.pace > 0 {
        // last, so every other observer has handled the epoch before the pause
        observers.push(Box::new(PaceObserver::new(Duration::from_millis(a.pace))));
    }

    let mut pop = Population::random(a.pop, &ev, &mut rng);
    for epoch in 0..=a.epochs {
        if epoch > 0 {
            optimizer.step(&mut pop, &ev, &mut rng);
        }
        let rec = EpochRecord::capture(epoch, &pop, &ev);
        for o in &mut observers {
            o.on_epoch(&rec)?;
        }
    }
    for o in &mut observers {
        o.finish()?;
    }
    Ok(())
}

fn clean(a: &CleanArgs) -> Res<()> {
    let paths: Vec<String> = read_log(&a.log)?
        .into_iter()
        .flat_map(|r| r.individuals)
        .filter(|v| !v.metadata)
        .map(|v| v.path)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let tally = if a.write {
        run_parallel(&paths, "removed", |p| (remove_stream(p, &a.stream), 1))
    } else {
        let mut t = Tally::default();
        t.count("dry run (not removed)", paths.len() as u64);
        t
    };
    println!("{} files in the log; :{}  {}", paths.len(), a.stream, tally.summary());
    Ok(())
}

fn list() {
    println!("Algorithms (--algo, parameters via -p key=value):");
    for f in ALGORITHMS {
        println!("  {:<10} {}", f.name(), f.about());
        for p in f.params() {
            println!("      {:<12} = {:<10} {}", p.key, p.default, p.help);
        }
    }
    println!("\nSOMA strategies (-p strategy=…):");
    for s in STRATEGIES {
        println!("  {:<14} {}", s.name(), s.about());
    }
    println!("\nMetrics (--fitness, --weight):");
    for m in METRICS {
        println!("  {:<10} {}", m.name(), m.about());
    }
}

fn main() -> Res<()> {
    match &Cli::parse().cmd {
        Cmd::Scan(a) => scan(a),
        Cmd::Run(a) => run(a),
        Cmd::Clean(a) => clean(a),
        Cmd::List => {
            list();
            Ok(())
        }
        Cmd::IpcSelftest(a) => {
            let id = observe::live::selftest::run(&a.dir, a.epochs, a.pop, a.k)?;
            println!("{id:016x}");
            Ok(())
        }
    }
}
