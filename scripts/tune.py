"""Runs mft-tree with several parameter sets x seeds on a cached volume and reports search
quality against random sampling with the same number of evaluations. No admin needed once the
cache exists (one elevated `mft-tree scan C: --cache c.cache`).

    python scripts/tune.py EXE VOLUME CACHE OUTDIR EPOCHS POP SEEDS CONFIG [CONFIG ...]
    CONFIG = "label|--algo soma -p strategy=all-to-one ..."

    e.g. python scripts/tune.py target/release/mft-tree.exe C: c.cache out 300 30 20 ^
           "soma|--algo soma" "firefly|--algo firefly"

Per config (means over seeds):
  rank     size rank of the best file found (1 = the biggest file on the volume)
  top10    fraction of seeds that found one of the 10 biggest files
  found@   epoch at which the final best was first reached
  div50    distinct files occupied by the population at 50 % of the run (out of POP)
  divEnd   distinct files at the end
"""
import csv
import json
import math
import os
import shlex
import statistics
import subprocess
import sys


def sizes_desc(exe, vol, cache, out):
    path = os.path.join(out, f"{vol.rstrip(':')}-files.csv")
    if not os.path.exists(path):
        subprocess.run([exe, "scan", vol, "--cache", cache, "--csv", path, "--top", "1", "--depth", "0"],
                       check=True, capture_output=True)
    s = []
    with open(path, encoding="utf-8", errors="replace") as f:
        for row in csv.DictReader(f):
            if row["is_dir"] in ("false", "0", "False"):
                s.append(int(row["size"]))
    s.sort(reverse=True)
    return s


def rank_of(size, desc):
    lo, hi = 0, len(desc)  # first index with desc[i] < size  -> files strictly bigger = that index
    while lo < hi:
        mid = (lo + hi) // 2
        if desc[mid] > size:
            lo = mid + 1
        else:
            hi = mid
    return lo + 1


def one(exe, vol, cache, out, epochs, pop, seed, args):
    log = os.path.join(out, "tune.jsonl")
    cmd = [exe, "run", vol, "--cache", cache, "--epochs", str(epochs), "--pop", str(pop),
           "--seed", str(seed), "--log", log, *args]
    subprocess.run(cmd, check=True, capture_output=True)
    best_size, best_fit, found_at, div, evals = 0, -1.0, 0, [], 0
    with open(log, encoding="utf-8") as f:
        for line in f:
            r = json.loads(line)
            files = {v["file"] for v in r["individuals"]}
            div.append(len(files))
            evals = r["evaluations"]
            for v in r["individuals"]:
                if v["fitness"] > best_fit:
                    best_fit, best_size, found_at = v["fitness"], v["size"], r["epoch"]
    return best_size, found_at, div[len(div) // 2], div[-1], evals


WEIGHTS = {  # mirrors src/space/metric.rs, for the random baseline
    "log": math.log1p, "size": float, "alloc": float, "sqrt": math.sqrt, "uniform": lambda x: 1.0,
}


def random_baseline(desc, n, weight="log"):
    """Expected rank of the best of n uniform points in a treemap weighted by `weight`:
    E[rank] = sum_k P(none of the top k hit) = sum_k (1 - W_k/W)^n.
    ("alloc" is approximated by the logical size.)"""
    w = [WEIGHTS[weight](x) for x in desc]
    total, acc, e = sum(w), 0.0, 1.0
    top = 0.0
    for k in range(len(w)):
        acc += w[k]
        miss = (1 - acc / total) ** n
        if k < 10:
            top = 1 - miss  # P(best is within top k+1); last assignment = top-10
        e += miss
        if miss < 1e-12:
            break
    return e, top


def main():
    if len(sys.argv) < 9:
        sys.exit(__doc__)
    exe, vol, cache, out, epochs, pop, seeds = sys.argv[1:8]
    os.makedirs(out, exist_ok=True)
    epochs, pop, seeds = int(epochs), int(pop), int(seeds)
    desc = sizes_desc(exe, vol, cache, out)
    print(f"{vol}: {len(desc)} files, biggest {desc[0]:,} B, 10th {desc[9]:,} B; epochs {epochs}, pop {pop}, {seeds} seeds")
    print(f"{'config':<34}{'rank':>9}{'median':>8}{'top10':>7}{'found@':>8}{'div50':>7}{'divEnd':>7}")
    for spec in sys.argv[8:]:
        label, args = spec.split("|", 1)
        res = [one(exe, vol, cache, out, epochs, pop, 1000 + s, shlex.split(args)) for s in range(seeds)]
        ranks = [rank_of(r[0], desc) for r in res]
        n = int(statistics.mean(r[4] for r in res))
        a = shlex.split(args)
        weight = a[a.index("--weight") + 1] if "--weight" in a else "log"
        e, top = random_baseline(desc, n, weight)
        print(f"{label:<34}{statistics.mean(ranks):>9.1f}{statistics.median(ranks):>8.0f}"
              f"{sum(r <= 10 for r in ranks) / len(ranks):>7.0%}{statistics.mean(r[1] for r in res):>8.0f}"
              f"{statistics.mean(r[2] for r in res):>7.1f}{statistics.mean(r[3] for r in res):>7.1f}"
              f"   | random search, same {n:,} evals: rank {e:.1f}, top10 {top:.0%}", flush=True)


if __name__ == "__main__":
    main()
