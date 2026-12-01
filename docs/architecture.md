# Architecture

The code follows two rules:

- **Open/Closed:** anything that varies (an algorithm, a SOMA migration strategy, a metric, a
  per-epoch side effect) is a type behind a trait. You add one by writing a new type and adding
  one registry line, without editing the run loop or other components.
- **DRY:** shared mechanics are written once. Population moves, clamping, evaluation,
  name lookup, parameter defaults and path resolution each have exactly one implementation.

## Modules

| File | Responsibility |
|---|---|
| `src/main.rs` | CLI (`scan`, `run`, `clean`, `list`) and the run loop. Only wiring |
| `src/registry.rs` | `Named` trait, `lookup()` by name, `ParamSpec` / `Params` (`key=value` with declared defaults) |
| `src/fstree.rs` | `FileSystem`: MFT scan via `ntfs-reader`, `Node`, `Tree` (CSR children, cumulative sizes), cache, `full_path`, `find`, `is_metadata` |
| `src/report.rs` | `scan` output: summary, size tree, largest files, CSV |
| `src/space/mod.rs` | `Space` trait (geometry), `Eval`, `Evaluator` (space + fitness; evaluate, clamp, sample) |
| `src/space/metric.rs` | `Metric` trait plus `log`, `size`, `alloc`, `uniform`, used both as fitness and as treemap weight |
| `src/space/treemap.rs` | `TreemapSpace`: nested squarified layout and point → file lookup |
| `src/algo/mod.rs` | `Individual`, `Population`, `Optimizer`, `AlgorithmFactory`, the `ALGORITHMS` registry, algorithm tests |
| `src/algo/firefly.rs` | Firefly algorithm |
| `src/algo/soma.rs` | SOMA, the `MigrationStrategy` trait and the `STRATEGIES` registry |
| `src/observe/mod.rs` | `EpochRecord`, `Visit`, `EpochObserver` |
| `src/observe/console.rs` | Progress lines and the best-files summary |
| `src/observe/jsonl.rs` | JSONL log writer and reader |
| `src/observe/ads.rs` | ADS append and remove (one handle, timestamps kept), per-file buffering, background parallel `Writer`, `run_parallel`, `Tally`, `file_hash` |

## Data flow of `run`

```
SourceArgs::open ─▶ FileSystem { nodes, tree }            (scan or cache)
lookup(ALGORITHMS) + Params::new ─▶ Box<dyn Optimizer>   (validated before the scan)
lookup(METRICS) ×2 ─▶ fitness, weight
TreemapSpace::build(fs, root, weight)
Evaluator::new(space, fitness, fs)
Population::random ─▶ for epoch in 0..=epochs:
                          optimizer.step(pop, ev, rng)          (skipped for epoch 0)
                          rec = EpochRecord::capture(epoch, pop, ev)
                          for o in observers: o.on_epoch(&rec)
                       for o in observers: o.finish()
```

All randomness comes from a single `StdRng` seeded with `--seed`, so a run is reproducible.
Algorithms evaluate points only through `Evaluator`, which also counts evaluations.

## Key types

```rust
// registry.rs
pub trait Named { fn name(&self) -> &'static str; fn about(&self) -> &'static str; }
pub struct ParamSpec { pub key: &'static str, pub default: &'static str, pub help: &'static str }
impl Params { fn get<T: FromStr>(&self, key) -> Result<T, String>; fn str(&self, key) -> Result<&str, String>; }

// space/
pub trait Space  { fn bounds(&self) -> &[(f64, f64)]; fn locate(&self, p: &[f64]) -> Option<u32>; }
pub trait Metric: Named { fn value(&self, file: &Node) -> f64; }

// algo/
pub trait Optimizer { fn step(&mut self, pop: &mut Population, ev: &Evaluator, rng: &mut StdRng); }
pub trait AlgorithmFactory: Named {
    fn params(&self) -> &'static [ParamSpec];
    fn build(&self, params: &Params) -> Result<Box<dyn Optimizer>, String>;
}
pub trait MigrationStrategy: Named {
    fn targets(&self, snapshot: &[Individual], leader: usize, i: usize, rng: &mut StdRng) -> Vec<usize>;
}

// observe/
pub trait EpochObserver {
    fn on_epoch(&mut self, rec: &EpochRecord) -> io::Result<()>;
    fn finish(&mut self) -> io::Result<()> { Ok(()) }
}
```

`Population` provides the only ways to change an individual:
- `move_to(i, pos, ev)`: clamp, evaluate, move.
- `try_move(i, pos, ev) -> bool`: clamp, evaluate, move only if fitness improves.

## Extending

### Add an algorithm
1. Create `src/algo/my_algo.rs`:

```rust
use rand::rngs::StdRng;
use super::{AlgorithmFactory, Optimizer, Population};
use crate::registry::{Named, ParamSpec, Params};
use crate::space::Evaluator;

pub struct MyAlgoFactory;

const PARAMS: &[ParamSpec] = &[
    ParamSpec { key: "rate", default: "0.1", help: "how far to jump" },
];

impl Named for MyAlgoFactory {
    fn name(&self) -> &'static str { "myalgo" }
    fn about(&self) -> &'static str { "one-line description shown by `list`" }
}

impl AlgorithmFactory for MyAlgoFactory {
    fn params(&self) -> &'static [ParamSpec] { PARAMS }
    fn build(&self, p: &Params) -> Result<Box<dyn Optimizer>, String> {
        Ok(Box::new(MyAlgo { rate: p.get("rate")? }))
    }
}

struct MyAlgo { rate: f64 }

impl Optimizer for MyAlgo {
    fn step(&mut self, pop: &mut Population, ev: &Evaluator, rng: &mut StdRng) {
        let best = pop.best().pos.clone();
        for i in 0..pop.len() {
            let cand = /* new position from pop.members[i].pos, best, self.rate, rng */;
            pop.try_move(i, cand, ev);
        }
    }
}
```

2. Register it in `src/algo/mod.rs`:

```rust
pub mod my_algo;
pub const ALGORITHMS: &[&dyn AlgorithmFactory] =
    &[&firefly::FireflyFactory, &soma::SomaFactory, &my_algo::MyAlgoFactory];
```

That's all. `--algo myalgo`, `-p rate=…`, `list` and the parameter validation work
automatically. The tests `every_algorithm_climbs_the_peak` and `unknown_parameter_is_rejected`
now cover it too.

### Add a SOMA migration strategy
Implement `Named` + `MigrationStrategy` in `src/algo/soma.rs` and add it to `STRATEGIES`.
`targets` returns indices into the snapshot of the population taken at the start of the
migration loop; an empty vector means the individual stays put. The test
`every_soma_strategy_climbs_the_peak` picks it up.

### Add a metric (fitness or weight)
Implement `Named` + `Metric` in `src/space/metric.rs` and add it to `METRICS`. It becomes
available to both `--fitness` and `--weight`. For example, file age would need a timestamp on
`Node`: add the field in `fstree.rs` and fill it in `load_nodes`. An old `--cache` file won't
have the field, so rescan.

### Add a space
Implement `Space` (bounds plus `locate`). Algorithms are dimension-agnostic, so a 3D or
1D layout works unchanged. `run` currently builds a `TreemapSpace`; selecting another space
would follow the same registry pattern as metrics.

### Add an observer
Implement `EpochObserver` in `src/observe/` and push it onto `observers` in `run`, with a CLI
flag if it's optional. The visualization is planned as an observer, or as a separate
`view` command that reads the JSONL log. `TreemapSpace::rect(file)` gives each file's rectangle
for drawing.

## Testing

`cargo test --release` runs:

| Test | Checks |
|---|---|
| `space::treemap::areas_are_proportional_and_children_tile_parents` | File area = weight share; children exactly tile their parent; zero-size files get no area |
| `space::treemap::locate_round_trips_every_file_center` | The center of each file's rectangle maps back to that file; corners and edges map somewhere |
| `space::treemap::subtree_root_uses_whole_square` | `--root` layouts |
| `algo::every_algorithm_climbs_the_peak` | Every registered algorithm reaches ≥ 90 % of a Gaussian peak on a synthetic 40×40 grid space |
| `algo::every_soma_strategy_climbs_the_peak` | Same, for every SOMA strategy |
| `algo::unknown_parameter_is_rejected` | Parameter validation |
| `observe::ads::hash_depends_on_name_and_size` | Hash input |
| `observe::ads::stream_round_trip_keeps_mtime` | Append twice, read, remove; the main stream and mtime are unchanged (on a temp file) |
| `observe::ads::parallel_tally_counts_failures` | Parallel writes tally successes and failures (missing file, directory); a missing file is not created |
| `observe::ads::observer_batches_in_epoch_order` | Buffered writer: lines in epoch order per file, one write per file per flush, mtime kept |

The synthetic file systems come from `fstree::testing::synthetic`. The algorithm tests use a
test-only `Grid` space, which also shows that algorithms don't depend on the treemap.

End-to-end checks on a real volume need an elevated prompt and the test volume; see the
README's *Safe testing* section.
