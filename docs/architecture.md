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
| `src/main.rs` | CLI (`scan`, `run`, `clean`, `list [--json]`, hidden `ipc-selftest`; global hidden `--console-log`, `--pause`). Only wiring |
| `src/menu.rs` | No-argument (double-click) mode: questions become ordinary arguments; elevates only for actions that read the volume |
| `src/winutil.rs` | Windows helpers: elevation check and `runas` relaunch, NTFS drive list, argument quoting, console-to-file redirect |
| `src/registry.rs` | `Named` trait, `lookup()` by name, `ParamSpec` / `Params` (`key=value` with declared defaults) |
| `src/fstree.rs` | `FileSystem`: MFT scan via `ntfs-reader`, `Node`, `Tree` (CSR children, cumulative sizes), cache, `full_path`, `find`, `is_metadata` |
| `src/report.rs` | `scan` output: summary, size tree, largest files, CSV |
| `src/space/mod.rs` | `Space` trait (geometry), `Eval`, `Evaluator` (space + fitness; evaluate, clamp, sample) |
| `src/space/metric.rs` | `Metric` trait plus `log`, `size`, `sqrt`, `alloc`, `uniform`, used both as fitness and as treemap weight |
| `src/space/treemap.rs` | `TreemapSpace`: nested squarified layout and point → file lookup |
| `src/algo/mod.rs` | `Individual`, `Population`, `Optimizer`, `AlgorithmFactory`, the `ALGORITHMS` registry, algorithm tests |
| `src/algo/firefly.rs` | Firefly algorithm |
| `src/algo/soma.rs` | SOMA, the `MigrationStrategy` trait and the `STRATEGIES` registry |
| `src/observe/mod.rs` | `EpochRecord`, `Visit`, `EpochObserver`, `drive` (the epoch loop: early stop, always `finish`) |
| `src/observe/console.rs` | Progress lines and the best-files summary |
| `src/observe/jsonl.rs` | JSONL log writer and reader |
| `src/observe/ads.rs` | ADS append and remove (one handle, timestamps kept), per-file buffering, background parallel `Writer`, `run_parallel`, `Tally`, `file_hash` |
| `src/observe/live/mod.rs` | `LiveObserver` (`--live`): run directory, atomic `current` pointer, cleanup of old runs |
| `src/observe/live/format.rs` | The live IPC byte format: every offset, magic and size. The single Rust definition of `docs/ipc-format.md` |
| `src/observe/live/layout.rs` | Writes `layout-<id>.bin` from `FileSystem` + `TreemapSpace` |
| `src/observe/live/ring.rs` | `live-<id>.bin`: the seqlocked ring writer (plus a test-only Rust reader) |
| `src/observe/live/selftest.rs` | Synthetic run for `ipc-selftest` and the tests; the fixture the Python tests rely on |
| `src/observe/pace.rs` | `PaceObserver` (`--pace MS`): sleeps so each epoch takes at least MS ms; registered last |
| `src/observe/parent.rs` | `ParentObserver` (`--parent-pid PID`): `keep_going` is false once the launching process has exited |
| `viewer/mftview.py` | Python reference reader of the live files (numpy only); `viewer/tests/` checks it against the binary |

## Data flow of `run`

```
SourceArgs::open ─▶ FileSystem { nodes, tree }            (scan or cache)
lookup(ALGORITHMS) + Params::new ─▶ Box<dyn Optimizer>   (validated before the scan)
lookup(METRICS) ×2 ─▶ fitness, weight
TreemapSpace::build(fs, root, weight)
Evaluator::new(space, fitness, fs)
Population::random ─▶ drive(observers, epochs):
                         for epoch in 0..=epochs:
                           optimizer.step(pop, ev, rng)         (skipped for epoch 0)
                           rec = EpochRecord::capture(epoch, pop, ev)
                           for o in observers: o.on_epoch(&rec)
                           stop if any !o.keep_going()
                         for o in observers: o.finish()         (also after an early stop)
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
    fn keep_going(&self) -> bool { true }   // false ends the run early; finish still runs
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
flag if it's optional. `LiveObserver` (`--live`) is an example: it needed no change to the run
loop or to other observers.

### Change the live IPC format
The format is defined once in `src/observe/live/format.rs` and specified in
`docs/ipc-format.md`; `viewer/mftview.py` mirrors it. Change all three together, bump
`format::VERSION`, and extend `viewer/tests` so the Python reader is tested against the new
binary.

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
| `observe::live::layout::layout_round_trip` | Every layout column read back matches `FileSystem`/`TreemapSpace`; sections aligned; UTF-8 names |
| `observe::live::ring::wraps_around_and_leaves_stable_slots` | 1000 epochs in 256 slots: head, last 256 readable and consistent, older ones overwritten |
| `observe::live::ring::concurrent_reader_never_accepts_a_torn_slot` | Writer at full speed on a 4-slot ring vs. a concurrent reader: no inconsistent slot is ever accepted |
| `observe::live::current_follows_the_newest_run_even_while_an_old_one_is_mapped` | `current` switches runs; an old mapping stays readable; old files are cleaned up once unmapped |
| `observe::pace::epochs_take_at_least_the_pace` | 6 epochs at 20 ms pace take ≥ 100 ms |
| `observe::keep_going_stops_early_and_finish_still_runs`, `observe::drive_runs_every_epoch_by_default` | The epoch loop |
| `observe::parent::*` | A running parent keeps the run going; an exited one stops it |
| `winutil::quoting_round_trips_through_the_windows_rules` | `quote_arg` survives `CommandLineToArgvW` (spaces, quotes, trailing backslashes) |
| `winutil::system_drive_is_ntfs` | NTFS drive detection |
| `menu::answers_become_regular_arguments`, `tests::menu_answers_parse_as_commands` | The double-click menu builds valid command lines |
| `tests::list_json_has_every_registry_entry`, `tests::launcher_flags_parse` | The launcher-facing interface |

`python -m unittest discover -s viewer/tests` (6 tests) checks `viewer/mftview.py` against
files written by `mft-tree ipc-selftest`: the layout tree, geometry, names and paths, the live
header, reading the last K epochs, and a concurrent reader on a tiny ring.
`viewer/tests/stress.py` runs the same check against 1 M epochs.

The synthetic file systems come from `fstree::testing::synthetic`. The algorithm tests use a
test-only `Grid` space, which also shows that algorithms don't depend on the treemap.

End-to-end checks on a real volume need an elevated prompt and the test volume; see the
README's *Safe testing* section.
