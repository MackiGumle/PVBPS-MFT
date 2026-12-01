# Live IPC format (`run --live DIR`)

`mft-tree run … --live DIR` publishes the run for external viewers through memory-mapped
files. It's **one-way**: the run writes and viewers only read. The run never waits for a
viewer. A viewer can start or stop at any time, and doesn't need admin rights even when the
run is elevated.

- **Rust definition:** `src/observe/live/format.rs`, where every offset below is defined.
- **Python reference reader:** `viewer/mftview.py`, numpy only.
- **Synthetic test run:** `mft-tree ipc-selftest DIR [--epochs N] [--pop P] [--k K]`
  publishes a fake run without a volume or admin rights, for developing a viewer.

All integers and floats are **little-endian**. Every section and slot starts on a **64-byte
boundary**.

## Files in `DIR`

| File | Written | Content |
|---|---|---|
| `current` | last, atomically replaced | one line: the run id as 16 lowercase hex digits |
| `layout-<id>.bin` | once, before epoch 0 | the treemap and file table |
| `live-<id>.bin` | every epoch | ring of the latest K epochs |

`current` is replaced (written to a temp file, then renamed) only after both `.bin` files are
complete, so a viewer never sees a half-written run.

- **New runs:** to follow them, re-read `current` from time to time; when it changes, open the
  new pair of files. Viewers should read `current` quickly and close it, because an open handle
  can delay the next run's replace (the writer retries for ~0.5 s).
- **Cleanup:** a new run deletes older `layout-*`/`live-*` files. A file a viewer still has open
  without delete sharing (e.g. Python's `mmap`) is skipped and deleted by a later run.
- **One run per directory:** two concurrent runs in the same `DIR` aren't supported.

## `layout-<id>.bin`

### Header (256 bytes)

| Offset | Type | Field |
|---|---|---|
| 0 | `u8[8]` | magic `MFTLAYT\0` |
| 8 | u32 | version = 1 |
| 12 | u32 | header size = 256 |
| 16 | u64 | run id (same as in `live-<id>.bin`) |
| 24 | u64 | `n`: number of record slots (one past the highest MFT record number) |
| 32 | u32 | root: record number of the directory that fills the unit square (5 = volume root, or the `--root` directory) |
| 36 | `u8[16]` | volume prefix, UTF-8, NUL-padded, e.g. `C:` |
| 64 | 11 × (u64 offset, u64 length) | section table, in the order below |

### Sections (columns)

Every column is **indexed by MFT record number** (0 … n−1). The `file` values in an epoch
index them directly.

| # | Name | Type | Meaning |
|---|---|---|---|
| 0–3 | `x`, `y`, `w`, `h` | f32[n] | rectangle in [0,1]²; zero for entries without area |
| 4 | `parent` | u32[n] | parent record; `0xFFFFFFFF` for the root and for records not in the layout |
| 5 | `depth` | u16[n] | depth below the root (root = 0) |
| 6 | `flags` | u8[n] | bit 0 = in layout, bit 1 = directory, bit 2 = NTFS metadata (`$MFT`, `$Extend\…`) |
| 7 | `size` | u64[n] | logical size in bytes; for directories, the sum of their contents |
| 8 | `alloc` | u64[n] | allocated size in bytes; cumulative like `size` |
| 9 | `name_off` | u32[n+1] | name of record i = `names[name_off[i] .. name_off[i+1]]` |
| 10 | `names` | u8[] | UTF-8 names of all records, concatenated; records not in the layout have empty names |

Records with `flags & 1 == 0` (free MFT records, or outside `--root`) have all-zero values
and an empty name. The full path of a record comes from following `parent` up to `root` and
joining the names with `\`, after the prefix.

The area weighting (`--weight`) decides the rectangles; the run's metadata says which one was
used. Directory rectangles contain their children's rectangles. Size estimate for a system
drive with 1.4 M records: ~75 MB.

## `live-<id>.bin`

### Header (4096 bytes)

| Offset | Type | Field |
|---|---|---|
| 0 | `u8[8]` | magic `MFTLIVE\0` |
| 8 | u32 | version = 1 |
| 12 | u32 | header size = 4096 |
| 16 | u64 | run id |
| 24 | u32 | `k`: number of slots (256 for `run`) |
| 28 | u32 | `pop`: individuals per epoch |
| 32 | u32 | `slot_size` in bytes |
| 36 | u32 | `slots_offset` (= 4096) |
| 40 | u64 | epochs the run will publish in total |
| 48 | u64 | RNG seed of the run |
| **64** | **u64, atomic** | **head**: number of epochs published so far (epochs 0 … head−1) |
| **72** | **u32, atomic** | **state**: 0 = running, 1 = finished |
| **80** | **u64, atomic** | **heartbeat**: Unix time in ms of the last publish |
| 128 | u32 | length of the metadata |
| 132 | UTF-8 | metadata, `key=value` lines: `algo`, `params`, `fitness`, `weight`, `volume`, `root`, `stream` |

Only `head`, `state` and `heartbeat` change after the file is created.

### Slots

Epoch n is stored in slot `n % k`, at `slots_offset + (n % k) * slot_size`.
`slot_size = align64(48 + 16 * pop)`.

| Offset | Type | Field |
|---|---|---|
| 0 | u64, atomic | `seq`: odd while the slot is being written, even when stable |
| 8 | u64 | epoch number |
| 16 | f64 | best fitness |
| 24 | f64 | mean fitness |
| 32 | u64 | evaluations so far (cumulative) |
| 48 | f32[pop] | `x` position of each individual |
| 48 + 4·pop | f32[pop] | `y` |
| 48 + 8·pop | u32[pop] | `file`: record number the individual is on (`0xFFFFFFFF` = none) |
| 48 + 12·pop | f32[pop] | `fitness` |

Entry i in each column is individual i, and the ids are stable for the whole run.

### Reading protocol (seqlock)

**Writer**, per epoch n:
1. Set `seq` odd.
2. Write the slot.
3. Set `seq` even (release).
4. Set `head = n + 1`, then the heartbeat.

**Reader**, for each epoch n it wants, among the last k (`max(since, head − k) … head − 1`):
1. Read the slot's `seq` → s1. If it's odd, the slot is being written: retry or skip.
2. Copy the whole slot.
3. Read `seq` again → s2.
4. Accept the copy only if `s1 == s2` and the copy's epoch number equals n. Otherwise the slot
   changed while you copied it, or it already holds a newer epoch (n + k, …).

A reader that falls more than k epochs behind silently misses epochs; it can tell from the
epoch numbers. The writer is never slowed down by readers.

**Platform note:** in languages without explicit memory fences, such as Python, the reader
relies on x86-64 memory ordering, where loads aren't reordered with other loads, and on
aligned 8-byte loads being single loads (numpy does this). Windows on ARM is not supported by
`mftview.py`.

### Run state

| `state` | Heartbeat | Meaning |
|---|---|---|
| 1 | any | finished; `head` is final |
| 0 | recent | running |
| 0 | older than ~2 s | the run stalled or crashed |

## Notes for viewer authors
- **How often to read:** at most once per frame. One `read` copies only the new slots, a few KB.
- **Names:** decode one only when you need it, e.g. on hover. A system drive has millions;
  decoding them all costs seconds and hundreds of MB.
- **Indexing:** an individual's file is `layout.<column>[epoch.file[i]]`. There is no lookup
  table, because the columns are dense by record number.
- **Zero-copy:** the layout arrays are zero-copy views of the mapped file; release them before
  closing the mapping (`Layout.close()` in `mftview.py` does this).
- **Versioning:** check magic and version, and refuse files with an unknown version.

## Python quick start

```python
import sys; sys.path.insert(0, r"path\to\repo\viewer")
from mftview import open_current

layout, live = open_current(r"C:\Temp\mftlive")
since = 0
while True:
    epochs, since = live.read(since)
    for e in epochs:
        i = int(e.fitness.argmax())
        print(e.epoch, e.best, layout.path(int(e.file[i])))
    if live.finished and since == live.head:
        break
```

Tests: `python -m unittest discover -s viewer/tests` (or `python -m pytest viewer/tests`) checks
the reader against `mft-tree ipc-selftest`. `python viewer/tests/stress.py` runs a reader
against a writer publishing 1 M epochs as fast as it can.
