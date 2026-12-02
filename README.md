# mft-tree

Reads every file on an NTFS volume straight from the Master File Table (`$MFT`), the way
WizTree does, then lets a swarm of bio-inspired individuals (Firefly, SOMA) roam the file tree.

- **Scan:** about 1.4 M files from a 1.4 GiB `$MFT` in ~8 s, limited by the disk; parsing and
  building the tree take ~0.25 s on top of that.
- **Swarm:** the tree is laid out as a 2D treemap. Each individual is a point on it, and the
  file under that point is where it is. Its fitness is that file's size.
- **Footprint:** each epoch, every individual appends a hash of its file's name and size to an
  alternate data stream (`file:swarm`) on that file. The file's timestamps are preserved, and a
  run can be undone with `clean`.

> **Windows only, Administrator required.** Reading a raw volume (`\\.\C:`) needs an elevated
> prompt. Develop and test writes on the throw-away volume from
> [`scripts/make-testvol.ps1`](scripts/make-testvol.ps1), not on your system drive.

## Contents
- [Build](#build)
- [Quick start](#quick-start)
- [Double-click use](#double-click-use)
- [Commands](#commands)
- [How it works](#how-it-works)
- [The ADS footprint](#the-ads-footprint)
- [Safe testing](#safe-testing)
- [Limitations](#limitations)
- [Further reading](#further-reading)

## Build

Needs Rust 1.85+ (edition 2024).

```powershell
cargo build --release                        # target\release\mft-tree.exe
cargo test --release                         # unit tests (no admin needed)
python -m unittest discover -s viewer/tests  # Python reader vs. the binary (needs numpy)
```

`.cargo/config.toml` links the C runtime statically, so the exe runs on a PC without the
Visual C++ redistributable. `build.rs` embeds the version information and the icon
(`assets/snowglobe.ico`).

## Quick start

```powershell
# elevated prompt
.\scripts\make-testvol.ps1                       # creates T: (VHDX) with ~3000 random files

mft-tree scan T: --depth 2                       # size tree, WizTree-style
mft-tree list                                    # what can be plugged in
mft-tree run T: --algo soma --epochs 20          # dry run: nothing is written
mft-tree run T: --algo soma --epochs 20 --write --log run.jsonl
Get-Content T:\data\some\file.bin -Stream swarm  # inspect a footprint
mft-tree clean --log run.jsonl --write           # undo the run

.\scripts\drop-testvol.ps1                       # detach and delete T:
```

## Double-click use

Started without arguments (e.g. double-clicked in Explorer), `mft-tree.exe` asks for the
volume (default `C:`) and what to do: a scan summary, a swarm run (always a dry run) or the
algorithm list. Reading a volume needs administrator rights. In that case it asks Windows for
them (UAC) and continues in a new, elevated window. The window stays open until you press
Enter.

## Commands

### `scan [SOURCE]`
Prints a volume summary, the size tree and the largest files.

| Option | Default | Meaning |
|---|---|---|
| `SOURCE` | `C:` | Volume letter (`C`, `C:`) or a path to a raw NTFS volume image |
| `--depth N` | 2 | Tree depth to print |
| `--top N` | 15 | Entries per directory, and number of largest files |
| `--sort size\|alloc` | alloc | Sort by logical size or by allocated (on-disk) size |
| `--csv FILE` | — | Export every file and directory: `path,is_dir,size,allocated,files` |
| `--cache FILE` | — | Save the scanned tree here and reuse it on later runs |
| `--rescan` | — | Ignore an existing cache |

### `run [SOURCE]`
Runs a swarm algorithm over the treemap of the volume.

| Option | Default | Meaning |
|---|---|---|
| `--algo NAME` | `soma` | `firefly` or `soma` (see `list`) |
| `-p, --param k=v` | — | Algorithm parameter, repeatable, e.g. `-p strategy=all-to-all -p prt=0.4` |
| `--pop N` | 30 | Population size |
| `--epochs N` | 50 | Epochs after the random initial one (epoch 0) |
| `--seed N` | random | RNG seed. It's printed, so any run can be repeated exactly |
| `--fitness M` | `log` | Metric individuals maximise |
| `--weight M` | `sqrt` | Metric that sets each file's area in the treemap |
| `--root PATH` | volume root | Lay out only this directory, e.g. `"C:\Users"` |
| `--write` | off | Actually write the ADS. **Without it, nothing is written** |
| `--stream NAME` | `swarm` | ADS name |
| `--flush-every N` | 10 | Write buffered stream lines every N epochs (and at the end); 1 = every epoch |
| `--log FILE` | — | JSON Lines log, one line per epoch (needed for `clean`) |
| `--live DIR` | — | Publish the run live for external viewers (see [Live view](#live-view)) |
| `--pace MS` | 0 | Make every epoch take at least MS ms, so a live run is watchable (0 = full speed) |
| `--cache`, `--rescan` | | As for `scan` |
| `--parent-pid PID` | — | Hidden; for launchers. End the run cleanly (streams flushed, live run marked finished) once process PID has exited |

Two more hidden options, accepted by every command:
- `--console-log FILE` sends stdout and stderr to FILE. Launchers use it when they start the
  program with a hidden window.
- `--pause` waits for Enter before exiting.

Output: one line per epoch (best and mean fitness, evaluations so far, the best file), then the
ten best distinct files visited, then the ADS tally. The tally counts lines by outcome
(`written`, `skipped (NTFS metadata)`, and failures by kind, e.g. `permission denied`), plus
the number of file operations it took.

### `clean --log FILE`
Removes the stream from every file listed in a run's log, again preserving timestamps. Without
`--write` it only counts the files. `--stream` must match the run's.

### `list [--json]`
Prints every registered algorithm with its parameters and defaults, the SOMA migration
strategies, and the metrics. `--json` prints the same as
`{"algorithms":[{name,about,params:[{key,default,help}]}],"strategies":[{name,about}],"metrics":[…]}`
for launchers (the Snow Globe fills its menus from it).

#### Algorithm parameters

| Algorithm | Parameter | Default | Meaning |
|---|---|---|---|
| firefly | `alpha` | 0.2 | Random step, as a fraction of the space width |
| | `beta0` | 1.0 | Attractiveness at distance 0 |
| | `gamma` | 100 | Light absorption (higher = more local attraction) |
| | `alpha_decay` | 1.0 | `alpha` is multiplied by this every epoch |
| soma | `strategy` | `all-to-random` | `all-to-one`, `all-to-all` or `all-to-random` |
| | `path_length` | 3.0 | How far past the target to travel (1 = stop at it) |
| | `step` | 0.11 | Sampling step along the path |
| | `prt` | 0.3 | Chance that a dimension moves at each step |

**Why these defaults.**
- **The landscape:** a treemap of a whole volume is a very rugged landscape. Neighbouring files
  say little about each other's size, and with `--weight log` the biggest file covers only
  about 2·10⁻⁶ of the area.
- **The textbook defaults failed:**
  - Firefly with γ = 1 on the unit square attracts every firefly to the brightest one, and its
    random step decays to nothing.
  - SOMA all-to-one never moves its leader.
  - Both stopped improving within about 15 epochs.
- **Measured with `--weight log` on a 1.07 M-file C: (300 epochs, population 30, 20 seeds):**

| | Old defaults: mean rank of the best file found | New defaults | Random sampling, same evaluations |
|---|---|---|---|
| SOMA | 90 | 3.4 (top 10 in 100 % of runs) | 2.1 |
| Firefly | 190 | 3.1 (top 10 in 95 %) | 3.5 |

- **What the new defaults do:**
  - Firefly: a high γ makes attraction local (sub-swarms), and a constant α keeps exploring.
  - SOMA: all-to-random keeps the population spread out.
- **With 50 epochs** they beat random sampling with the same number of evaluations: SOMA 4.1 vs. 10.4,
  Firefly 11.8 vs. 20.4.
- **The weight decides how hard the search is** (same setup, mean rank / epoch found):

| Weight | SOMA | Firefly | Random sampling |
|---|---|---|---|
| `log` | 3.4 / 52 | 3.1 / 102 | 2.1–3.5 |
| `sqrt` (default) | 1.5 / 2 | 1.0 / 4 | 1.0 |
| `size` | 1.0 / 0 | 1.0 / 0 | 1.0 |

  With `sqrt` the biggest file covers enough of the area that the swarm finds it in a few
  epochs. The parameter defaults above were tuned for `log`, the hard case.

#### Metrics

| Name | Value per file |
|---|---|
| `log` | ln(1 + size): tames the ~10 orders of magnitude between file sizes |
| `size` | Logical size in bytes |
| `sqrt` | √size: between the two; a 100× bigger file gets 10× the area |
| `alloc` | Bytes allocated on disk (sparse and compressed aware) |
| `uniform` | 1, so as a weight every file gets the same area |

## How it works

```
 \\.\C:  ──ntfs-reader──▶  $MFT in memory ──rayon──▶ Node per record ──▶ Tree (children, cumulative sizes)
                                                                          │
                                         squarified treemap on [0,1]² ◀───┘
                                                     │
   Population ──Optimizer.step()──▶ points ──Evaluator──▶ (file, fitness)
        │
        └──▶ EpochRecord ──▶ observers: console │ JSONL log │ ADS writer │ live IPC (mmap) ──▶ viewers
```

1. **Scan** (`fstree.rs`). `ntfs-reader` reads the whole `$MFT` with large sequential reads, and
   records are turned into `Node`s (name, parent, size, allocated size) in parallel. The tree is
   rebuilt as a CSR child index, and sizes are summed bottom-up. Names come from the Win32
   namespace. A parent reference is trusted only if its sequence number matches, which filters
   out stale entries.
2. **Space** (`space/`). The tree is laid out as a nested squarified treemap on the unit square,
   with file areas proportional to `--weight`. A point is mapped to a file by descending from the
   root into the child rectangle that contains it. Points on a floating-point seam go to the
   nearest child, so every point lands on some file.
3. **Search** (`algo/`). One epoch is one `Optimizer::step`. All moves go through `Population`:
   `move_to` moves unconditionally, `try_move` moves only on improvement. Both clamp the point
   to the space and evaluate it.
   - **Firefly:** each firefly moves toward every brighter one by β0·e^(−γr²) of the distance,
     plus a random step α. The brightest takes a random step and keeps it only if it improves.
   - **SOMA:** each individual travels toward its target(s) along
     `x + (L − x)·t·PRTVector`, for t = step, 2·step, … ≤ path_length. It keeps the best position
     sampled on the path. The `MigrationStrategy` decides the targets.
4. **Observe** (`observe/`). After each epoch the loop builds one `EpochRecord` (paths resolved
   once) and passes it to every observer.

Why these defaults: raw sizes range from 0 B to tens of GB.
- **Fitness `log`:** with `--fitness size`, Firefly's attraction is dominated by a single file.
- **Weight `sqrt`:** houses visibly grow with file size, so the town shows where the space
  goes. The price is an easy search (see the table below): big files are now big targets.
  For a harder search, use `--weight log`, where a 1 GB file gets only about 3× the area of a
  1 KB one; `--weight size` is the extreme (true-to-scale areas, trivial search).

## The ADS footprint

Each visit appends one line to `<file>:<stream>` (default `:swarm`):

```
<epoch>\t<algorithm>\t<individual id>\t<blake3(name ‖ size as u64 LE) in hex>\n
1	soma	18	8a7c82b7c0805cb74e693c5e477b1269cce2a42acc9b1bb6a16b96bef51643a6
```

- **Timestamps:** the stream is opened once, and NTFS is told not to update the file's modified
  and accessed times for that handle (`SetFileTime` with `0xFFFFFFFF`). Explorer's "Date
  modified" is therefore unchanged. The NTFS change time (`ChangeTime`, not shown in Explorer)
  does change.
- **Batching:** lines are buffered per file and written every `--flush-every` epochs, one open per
  distinct file. A batch's files are written in parallel on a background thread, so the
  algorithm doesn't wait for the disk. Each file's lines stay in epoch order. If the process is
  killed, at most the last `--flush-every` epochs of lines are lost.
- **Skipped:** NTFS metadata files (`$MFT`, `$LogFile`, `$Extend\…`, …) are never written, even
  though they are part of the map.
- **Failures don't stop a run:** read-only files, locked files and denied access are counted in
  the tally and the run continues. A file deleted since the scan is reported as `not found` and
  is not recreated.
- **Long paths:** paths are written with the `\\?\` prefix, so they work beyond `MAX_PATH`.
- **Undo:** `clean` reads the log and deletes the stream from every file listed, in parallel and
  with timestamps kept. It only knows the files in *that* log, so keep a run's log if you may
  want to undo it.

Measured on the test volume (SOMA, `--write`, Defender real-time protection on):

| Run | Per-visit writer (before) | Batched writer (`--flush-every 10`) |
|---|---|---|
| pop 30 × 50 epochs (1523 lines, 56 files) | 9.7 s | 0.07 s |
| pop 100 × 100 epochs (10 091 lines, 143 files) | 72.9 s | 0.13 s |

Each file open costs about 0.1–0.8 ms (part of that is probably antivirus scanning), while the
number of bytes barely matters. The batched writer is fast because it opens files much less
often.

Inspect footprints with:

```powershell
Get-Item  T:\path\file -Stream *          # lists :$DATA and :swarm
Get-Content T:\path\file -Stream swarm
dir /r T:\path                            # cmd.exe
```

## Live view

`run --live DIR` publishes the run through memory-mapped files, so any program can watch it
in real time. It's one-way:
- **The run never waits for a viewer.**
- **Viewers can come and go at any time.**
- **No admin needed:** a viewer runs as a normal user even when the run is elevated (put `DIR`
  somewhere your user can read, e.g. `%TEMP%\mftlive`).

What gets published:
- **`layout-<id>.bin`:** written once. It holds the treemap rectangles and the file table
  (parents, depths, flags, sizes, names) as columns indexed by MFT record number.
- **`live-<id>.bin`:** a ring of the last 256 epochs (each individual's position, file and
  fitness), protected by per-slot seqlocks.
- **`current`:** names the newest run.

Cost: writing the layout takes a few ms on the test volume (estimated ~0.1 s on a system
drive). Publishing an epoch is a memory copy of a few KB; it made no measurable difference to
run time.

```powershell
mft-tree run T: --algo soma --epochs 500 --live $env:TEMP\mftlive   # elevated prompt
python my_viewer.py   # normal prompt; see the quick start in docs/ipc-format.md
```

- [docs/ipc-format.md](docs/ipc-format.md): the byte-level format and the reading protocol.
  This is the contract for viewers.
- `viewer/mftview.py`: the Python reference reader (numpy only).
- `mft-tree ipc-selftest DIR`: publishes a synthetic run without a volume or admin rights,
  for developing a viewer.
- `--pace MS` slows the run down so a viewer can follow it (a full run otherwise takes about
  a second).
- **No admin needed after the first scan:** with `--cache`, a run doesn't touch the volume, so
  `run C: --cache c.cache --live DIR` works without admin once an elevated scan has written the
  cache. `--write` still needs admin and a live volume.

## Safe testing

`scripts/make-testvol.ps1` (elevated) creates an expandable VHDX (`testvol\testvol.vhdx`,
4 GiB max), formats it NTFS as `T:` and fills it with a reproducible random tree: by default
300 directories and 3000 files within a 2.5 GiB budget. Most files are tiny (resident in the
MFT); a few are hundreds of MiB (created with `fsutil file createnew`, so they're cheap). It
also adds edge cases: a read-only file, a hidden file, and a path longer than `MAX_PATH`.

| Parameter | Default |
|---|---|
| `-Path` | `testvol\testvol.vhdx` |
| `-SizeMB` | 4096 |
| `-Letter` | `T` (refuses to run if the letter is in use) |
| `-DirCount` / `-FileCount` | 300 / 3000 |
| `-BudgetMB` | 2500 |
| `-Seed` | 42 |

The volume stays mounted until reboot or until you run `scripts/drop-testvol.ps1`.

## Limitations

- **Hard links:** a file with several hard links appears once, under its primary name.
- **Directory size:** a directory's size is the sum of its contents; its own index allocation
  isn't counted.
- **NTFS-compressed streams:** their allocated size is estimated from the logical size.
- **Live volumes:** the volume can change between the scan and the writes. Files that have
  disappeared or been replaced fail to write and show up in the tally. With `--cache`, the tree
  can be arbitrarily old, and `run --write` warns about this.
- **Hiding small files:** with `--weight size`, tiny files get areas around 1e-12 and are
  practically unreachable. Use `log` or `uniform` to keep them in play.

## Further reading
- [docs/architecture.md](docs/architecture.md): modules, data flow, and step-by-step guides for
  adding an algorithm, SOMA strategy, metric or observer.
- [docs/log-format.md](docs/log-format.md): the JSONL run log (input for `clean`).
- [docs/ipc-format.md](docs/ipc-format.md): the live IPC files for viewers.

### Built on
[`ntfs-reader`](https://crates.io/crates/ntfs-reader) (MFT access) ·
[`driveleaf-treemap`](https://crates.io/crates/driveleaf-treemap) (squarified layout) ·
[`rayon`](https://crates.io/crates/rayon) · [`clap`](https://crates.io/crates/clap) ·
[`blake3`](https://crates.io/crates/blake3) · [`rand`](https://crates.io/crates/rand) ·
[`serde_json`](https://crates.io/crates/serde_json) · [`bincode`](https://crates.io/crates/bincode) ·
[`memmap2`](https://crates.io/crates/memmap2) · [`windows-sys`](https://crates.io/crates/windows-sys) ·
[`csv`](https://crates.io/crates/csv) · [`humansize`](https://crates.io/crates/humansize)
