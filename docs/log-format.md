# Run log format (`--log run.jsonl`)

[JSON Lines](https://jsonlines.org/): one JSON object per epoch, starting with epoch 0 (the
random initial population). `run --log` writes it; `clean` and the planned visualization read
it. The structs are `EpochRecord` and `Visit` in `src/observe/mod.rs`. Writer and reader share
them, so the format is defined in one place.

## Epoch line

| Field | Type | Meaning |
|---|---|---|
| `epoch` | integer | 0 = initial population, then 1 … `--epochs` |
| `best` | float | Best fitness in the population after this epoch |
| `mean` | float | Mean fitness |
| `evaluations` | integer | Fitness evaluations so far (cumulative) |
| `individuals` | array of Visit | One entry per individual, in id order |

## Visit

| Field | Type | Meaning |
|---|---|---|
| `id` | integer | Individual id (stable for the whole run) |
| `pos` | array of float | Position in the space; for the treemap, `[x, y]` in [0,1]² |
| `file` | integer | MFT record number of the file (4294967295 = no file) |
| `name` | string | File name |
| `path` | string | Full path, e.g. `T:\data\a\file.bin` |
| `size` | integer | Logical size in bytes |
| `fitness` | float | Value of the `--fitness` metric |
| `metadata` | bool | NTFS metadata file; never written to, and skipped by `clean` |

## Example

The last epoch of a SOMA run on the test volume, pretty-printed and showing only the best
individual (in the file, each epoch is one line with all individuals):

```json
{
  "epoch": 10,
  "best": 19.596284891182975,
  "mean": 18.612987946818937,
  "evaluations": 5150,
  "individuals": [
    {
      "id": 19,
      "pos": [0.6748159382325023, 0.13419509371799668],
      "file": 708,
      "name": "file_369.txt",
      "path": "T:\\data\\photos_2\\photos_7\\video_9\\projects_19\\music_72\\cache_83\\file_369.txt",
      "size": 324009984,
      "fitness": 19.596284891182975,
      "metadata": false
    }
  ]
}
```

## Reading it

```powershell
# best fitness per epoch
Get-Content run.jsonl | ForEach-Object { $r = $_ | ConvertFrom-Json; "{0,4} {1:N3}" -f $r.epoch, $r.best }
```

```python
import json
for line in open("run.jsonl"):
    rec = json.loads(line)
    print(rec["epoch"], rec["best"], len({v["file"] for v in rec["individuals"]}))
```
