"""Long torn-read stress test: a Python reader polls while `mft-tree ipc-selftest` publishes as
fast as it can. Exits non-zero if any accepted epoch is inconsistent.

    python viewer/tests/stress.py [--epochs 1000000] [--pop 16] [--k 256]
"""

import argparse
import os
import shutil
import sys
import tempfile
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from test_mftview import consistent, selftest  # noqa: E402

import mftview  # noqa: E402  (path set up by test_mftview)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--epochs", type=int, default=1_000_000)
    ap.add_argument("--pop", type=int, default=16)
    ap.add_argument("--k", type=int, default=256)
    a = ap.parse_args()

    d = tempfile.mkdtemp(prefix="mftview-stress-")
    t0 = time.perf_counter()
    proc = selftest(d, a.epochs, a.pop, a.k, wait=False)
    while not os.path.exists(os.path.join(d, "current")) and proc.poll() is None:
        time.sleep(0.001)
    layout, live = mftview.open_current(d)

    since, accepted, bad, reads = 0, 0, 0, 0
    while True:
        epochs, new_since = live.read(since)
        reads += 1
        accepted += len(epochs)
        bad += sum(not consistent(e, a.pop) for e in epochs)
        since = new_since
        if live.finished and since == live.head:
            break
    proc.wait()
    elapsed = time.perf_counter() - t0
    print(f"writer published {live.head} epochs in {elapsed:.2f} s; reader polled {reads} times, "
          f"accepted {accepted} epochs ({accepted / live.head:.1%}), inconsistent: {bad}")
    layout.close()
    live.close()
    shutil.rmtree(d, ignore_errors=True)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
