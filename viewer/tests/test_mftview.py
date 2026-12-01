"""Checks mftview against files written by `mft-tree ipc-selftest` (no admin, no volume).

    python -m unittest discover -s viewer/tests      (or: python -m pytest viewer/tests)

Set MFT_TREE_EXE to use another binary than target/release/mft-tree.exe.
"""

import os
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))
import mftview  # noqa: E402

REPO = os.path.dirname(os.path.dirname(HERE))
EXE = os.environ.get("MFT_TREE_EXE", os.path.join(REPO, "target", "release", "mft-tree.exe"))
ROOT = 5


def selftest(live_dir, epochs, pop=8, k=256, wait=True):
    args = [EXE, "ipc-selftest", live_dir, "--epochs", str(epochs), "--pop", str(pop), "--k", str(k)]
    if wait:
        return subprocess.run(args, check=True, capture_output=True, text=True).stdout.strip()
    return subprocess.Popen(args, stdout=subprocess.PIPE, text=True)


def consistent(e, pop):
    """The selftest fixture: every field encodes the epoch number (see selftest.rs)."""
    n = e.epoch
    v = [float((n + i) % 4096) for i in range(pop)]
    return (e.best == n and e.mean == n and e.evaluations == n
            and list(e.x) == v and list(e.y) == v and list(e.fitness) == v
            and list(e.file) == [(n + i) & 0xFFFFFFFF for i in range(pop)])


@unittest.skipUnless(os.path.exists(EXE), f"build mft-tree first ({EXE})")
class FixtureTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.mkdtemp(prefix="mftview-")
        cls.run_id = selftest(cls.dir, epochs=1000, pop=8)
        cls.layout, cls.live = mftview.open_current(cls.dir)

    @classmethod
    def tearDownClass(cls):
        cls.layout.close()
        cls.live.close()
        shutil.rmtree(cls.dir, ignore_errors=True)

    def test_current_points_at_run(self):
        self.assertEqual(mftview.current_run(self.dir), self.run_id)
        self.assertEqual(f"{self.live.run_id:016x}", self.run_id)

    def test_layout_tree(self):
        lay = self.layout
        self.assertEqual(lay.root, ROOT)
        self.assertEqual(lay.n, 21)  # records 0..20
        self.assertEqual([lay.name(i) for i in (6, 7, 8)], ["d0", "d1", "d2"])
        self.assertEqual(lay.path(9), "T:\\d0\\f0_0.bin")
        self.assertEqual(lay.path(20), "T:\\d2\\f2_3.bin")
        self.assertEqual(int(lay.parent[ROOT]), mftview.NONE)
        self.assertEqual(int(lay.depth[20]), 2)
        self.assertTrue(lay.flags[6] & mftview.FLAG_DIR)
        self.assertFalse(lay.flags[9] & mftview.FLAG_DIR)
        self.assertEqual(int(lay.flags[0]), 0, "record 0 is not in the synthetic tree")
        self.assertEqual(int(lay.size[ROOT]), sum((i + 1) * 1000 for i in range(12)))

    def test_layout_geometry(self):
        lay = self.layout
        files = [i for i in range(lay.n) if lay.flags[i] & mftview.FLAG_IN_LAYOUT and not lay.flags[i] & mftview.FLAG_DIR]
        area = sum(float(lay.w[i]) * float(lay.h[i]) for i in files)
        self.assertAlmostEqual(area, 1.0, places=5, msg="files tile the unit square")
        total = int(lay.size[ROOT])
        for i in files:  # weighted by size in the selftest
            self.assertAlmostEqual(float(lay.w[i]) * float(lay.h[i]), int(lay.size[i]) / total, places=5)

    def test_live_header(self):
        live = self.live
        self.assertEqual((live.k, live.pop, live.epochs_total), (256, 8, 1000))
        self.assertEqual(live.head, 1000)
        self.assertTrue(live.finished)
        self.assertEqual(live.meta.get("algo"), "selftest")
        self.assertLess(live.heartbeat_age, 60)

    def test_read_returns_last_k_epochs(self):
        epochs, head = self.live.read(0)
        self.assertEqual(head, 1000)
        self.assertEqual([e.epoch for e in epochs], list(range(744, 1000)))
        self.assertTrue(all(consistent(e, 8) for e in epochs))
        again, _ = self.live.read(head)
        self.assertEqual(again, [])
        self.assertIsNone(self.live.read_epoch(743), "overwritten")

    def test_concurrent_reading_never_accepts_torn_slots(self):
        d = tempfile.mkdtemp(prefix="mftview-stress-")
        proc = selftest(d, epochs=300_000, pop=16, k=4, wait=False)  # tiny ring: constant reuse
        try:
            # `current` appears once both files are complete
            while not os.path.exists(os.path.join(d, "current")) and proc.poll() is None:
                pass
            layout, live = mftview.open_current(d)
            since, accepted, bad = 0, 0, 0
            while True:
                epochs, since = live.read(since)
                accepted += len(epochs)
                bad += sum(not consistent(e, 16) for e in epochs)
                if live.finished and since == live.head:
                    break
            proc.wait(timeout=60)
            self.assertEqual(bad, 0)
            self.assertGreater(accepted, 0)
            layout.close()
            live.close()
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.stdout.close()
            shutil.rmtree(d, ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
