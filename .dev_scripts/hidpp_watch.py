#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
# SPDX-License-Identifier: GPL-3.0-or-later
"""Watch HID++ input reports on a hidraw node, e.g. to see who writes a slot name (spec §7.6.2).

Sends exactly one request: root GetFeature(0x1815) (spec §7.2, read-only) to learn the
0x1815 feature index. Everything else is passive. Only report headers are printed, except for
0x1815 reports (host names/OS records, not secret). 0x0021 payloads are never printed.
"""

from __future__ import annotations

import argparse
import os
import select
import time
from dataclasses import dataclass
from pprint import pprint

HOSTS_INFO = 0x1815
SWID = 0x0E  # distinct from linflow's software id


@dataclass(frozen=True)
class Report:
    raw: bytes

    @property
    def report_id(self) -> int:
        return self.raw[0]

    @property
    def device_index(self) -> int:
        return self.raw[1] if len(self.raw) > 1 else -1

    @property
    def feature_index(self) -> int:
        return self.raw[2] if len(self.raw) > 2 else -1

    @property
    def function(self) -> int:
        return self.raw[3] >> 4 if len(self.raw) > 3 else -1

    @property
    def swid(self) -> int:
        return self.raw[3] & 0x0F if len(self.raw) > 3 else -1


class Watcher:
    def __init__(self, node: str, device_index: int) -> None:
        self.node = node
        self.device_index = device_index
        self.fd = os.open(node, os.O_RDWR)
        self.hosts_index: int | None = None

    def read(self, timeout: float) -> Report | None:
        ready, _, _ = select.select([self.fd], [], [], timeout)
        if not ready:
            return None
        return Report(raw=os.read(self.fd, 64))

    def lookup_hosts_index(self) -> None:
        req = bytes([0x10, self.device_index, 0x00, (0 << 4) | SWID, 0x18, 0x15, 0x00])
        os.write(self.fd, req)
        deadline = time.monotonic() + 2.0
        while time.monotonic() < deadline:
            r = self.read(timeout=0.2)
            if r and r.device_index == self.device_index and r.feature_index == 0 and r.swid == SWID:
                self.hosts_index = r.raw[4]
                return

    def describe(self, r: Report) -> str:
        head = (
            f"id={r.report_id:#04x} dev={r.device_index} fi={r.feature_index:#04x} "
            f"fn={r.function} sw={r.swid:#x}"
        )
        if self.hosts_index and r.feature_index == self.hosts_index:
            payload = r.raw[4:]
            text = payload.decode("ascii", errors="replace").replace("\x00", ".")
            return f"{head}  0x1815 payload={payload.hex()} '{text}'"
        return head

    def run(self, seconds: float) -> None:
        self.lookup_hosts_index()
        pprint({"node": self.node, "device_index": self.device_index, "0x1815_index": self.hosts_index})
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            r = self.read(timeout=0.5)
            if r is not None:
                print(f"{time.strftime('%H:%M:%S')} {self.describe(r)}", flush=True)


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--node", default="/dev/hidraw5")
    p.add_argument("--device-index", type=int, default=2)
    p.add_argument("--seconds", type=float, default=120.0)
    a = p.parse_args()
    Watcher(node=a.node, device_index=a.device_index).run(seconds=a.seconds)


if __name__ == "__main__":
    main()
