"""Reference reader for mft-tree's live IPC files (``run --live DIR``).

Read-only and numpy-only; the byte format is specified in ``docs/ipc-format.md``.

    from mftview import open_current
    layout, live = open_current(r"C:\\Temp\\mftlive")
    since = 0
    while True:
        epochs, since = live.read(since)          # newest epochs since the last call
        for e in epochs:
            best = e.file[e.fitness.argmax()]
            print(e.epoch, e.best, layout.path(best))
        if live.finished and not epochs:
            break

Arrays in ``Layout`` are zero-copy views of the mapped file, indexed by MFT record number
(the ``file`` values of an epoch). Epoch arrays are copies, safe to keep.
"""

from __future__ import annotations

import mmap
import os
import struct
import time
from dataclasses import dataclass

import numpy as np

VERSION = 1
NONE = 0xFFFFFFFF

LAYOUT_MAGIC = b"MFTLAYT\0"
LAYOUT_COLUMNS = [  # section order; must match src/observe/live/format.rs
    ("x", "<f4"), ("y", "<f4"), ("w", "<f4"), ("h", "<f4"),
    ("parent", "<u4"), ("depth", "<u2"), ("flags", "u1"),
    ("size", "<u8"), ("alloc", "<u8"), ("name_off", "<u4"), ("names", "u1"),
]
FLAG_IN_LAYOUT, FLAG_DIR, FLAG_METADATA = 1, 2, 4

LIVE_MAGIC = b"MFTLIVE\0"
STATE_RUNNING, STATE_FINISHED = 0, 1
_OFF_HEAD, _OFF_STATE, _OFF_HEARTBEAT = 64, 72, 80
_SLOT_DATA = 48


class FormatError(Exception):
    pass


def _map(path: str) -> mmap.mmap:
    with open(path, "rb") as f:
        return mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)


def _check(buf, magic: bytes, path: str) -> None:
    if bytes(buf[:8]) != magic:
        raise FormatError(f"{path}: not an mft-tree file (bad magic)")
    (version,) = struct.unpack_from("<I", buf, 8)
    if version != VERSION:
        raise FormatError(f"{path}: format version {version}, this reader supports {VERSION}")


class Layout:
    """The treemap and file table of one run. Columns are numpy views indexed by record number:
    x, y, w, h (rectangle in [0,1]^2), parent, depth, flags, size, alloc, name_off, names."""

    def __init__(self, path: str):
        self._mm = _map(path)
        _check(self._mm, LAYOUT_MAGIC, path)
        self.run_id, self.n = struct.unpack_from("<QQ", self._mm, 16)
        (self.root,) = struct.unpack_from("<I", self._mm, 32)
        self.prefix = bytes(self._mm[36:52]).rstrip(b"\0").decode("utf-8")
        for i, (name, dtype) in enumerate(LAYOUT_COLUMNS):
            off, length = struct.unpack_from("<QQ", self._mm, 64 + 16 * i)
            count = length // np.dtype(dtype).itemsize
            setattr(self, name, np.frombuffer(self._mm, dtype=dtype, count=count, offset=off))

    def name(self, i: int) -> str:
        """Decodes one name; never decode all of them (millions on a system drive)."""
        a, b = int(self.name_off[i]), int(self.name_off[i + 1])
        return bytes(self.names[a:b]).decode("utf-8", "replace")

    def path(self, i: int) -> str:
        parts = []
        while i != self.root and i != NONE:
            parts.append(self.name(i))
            i = int(self.parent[i])
        return self.prefix + "\\" + "\\".join(reversed(parts))

    def close(self) -> None:
        for name, _ in LAYOUT_COLUMNS:
            self.__dict__.pop(name, None)  # release the views before unmapping
        self._mm.close()


@dataclass
class Epoch:
    epoch: int
    best: float
    mean: float
    evaluations: int
    x: np.ndarray        # f32[pop]
    y: np.ndarray        # f32[pop]
    file: np.ndarray     # u32[pop], record numbers; NONE = no file
    fitness: np.ndarray  # f32[pop]


class Live:
    """The ring of the latest epochs of one run (K slots, seqlocked)."""

    def __init__(self, path: str):
        self._mm = _map(path)
        _check(self._mm, LIVE_MAGIC, path)
        (self.run_id, self.k, self.pop, self.slot_size, self.slots_offset,
         self.epochs_total, self.seed) = struct.unpack_from("<QIIIIQQ", self._mm, 16)
        (meta_len,) = struct.unpack_from("<I", self._mm, 128)
        text = bytes(self._mm[132:132 + meta_len]).decode("utf-8", "replace")
        self.meta = dict(line.split("=", 1) for line in text.splitlines() if "=" in line)
        # Aligned 8-byte loads through numpy are single loads on x86-64 (see the spec).
        self._header = np.frombuffer(self._mm, dtype="<u8", count=16, offset=0)
        stride = self.slot_size // 8
        self._seq = np.frombuffer(self._mm, dtype="<u8", count=self.k * stride,
                                  offset=self.slots_offset)[::stride]

    @property
    def head(self) -> int:
        """Number of epochs published so far."""
        return int(self._header[_OFF_HEAD // 8])

    @property
    def state(self) -> int:
        return int(self._header[_OFF_STATE // 8]) & 0xFFFFFFFF

    @property
    def finished(self) -> bool:
        return self.state == STATE_FINISHED

    @property
    def heartbeat_age(self) -> float:
        """Seconds since the writer last published (large while running = stalled writer)."""
        return time.time() - int(self._header[_OFF_HEARTBEAT // 8]) / 1000.0

    def read_epoch(self, n: int, retries: int = 1) -> Epoch | None:
        """Epoch n, or None if it's being written right now or was already overwritten."""
        slot = n % self.k
        off = self.slots_offset + slot * self.slot_size
        for _ in range(retries + 1):
            s1 = int(self._seq[slot])
            if s1 & 1:
                continue
            data = self._mm[off:off + self.slot_size]  # bytes copy
            if int(self._seq[slot]) != s1:
                continue
            epoch, best, mean, evaluations = struct.unpack_from("<QddQ", data, 8)
            if epoch != n:
                return None
            p = self.pop
            col = lambda i, dt: np.frombuffer(data, dtype=dt, count=p, offset=_SLOT_DATA + 4 * p * i)
            return Epoch(epoch, best, mean, evaluations,
                         col(0, "<f4"), col(1, "<f4"), col(2, "<u4"), col(3, "<f4"))
        return None

    def read(self, since: int) -> tuple[list[Epoch], int]:
        """Epochs published since the epoch count `since`, oldest first, at most K of them.
        Returns them with the new count to pass next time."""
        head = self.head
        out = [e for n in range(max(since, head - self.k), head)
               if (e := self.read_epoch(n)) is not None]
        return out, head

    def close(self) -> None:
        del self._header, self._seq
        self._mm.close()


def current_run(live_dir: str) -> str:
    """The run id (16 hex digits) that DIR/current points at."""
    for _ in range(50):  # the writer replaces `current` atomically; retry a sharing violation
        try:
            with open(os.path.join(live_dir, "current"), encoding="ascii") as f:
                return f.read().strip()
        except PermissionError:
            time.sleep(0.01)
    raise TimeoutError(f"cannot read {live_dir}\\current")


def open_current(live_dir: str) -> tuple[Layout, Live]:
    """Opens the newest run in DIR. Poll `current_run(DIR)` to notice a newer run."""
    run = current_run(live_dir)
    layout = Layout(os.path.join(live_dir, f"layout-{run}.bin"))
    live = Live(os.path.join(live_dir, f"live-{run}.bin"))
    if layout.run_id != live.run_id or f"{live.run_id:016x}" != run:
        raise FormatError(f"{live_dir}: layout and live files belong to different runs")
    return layout, live
