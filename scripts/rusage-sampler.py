#!/usr/bin/env python3
"""Samples a process's resource counters for the battery estimate.

    rusage-sampler.py PID_FILE OUTPUT [INTERVAL_SECONDS] [LIMIT_SECONDS]

Waits for PID_FILE to name a process, then appends one JSON line per sample
to OUTPUT until the process ends. It gives up, with an error, if no process
id appears within two minutes, and stops after LIMIT_SECONDS (default two
hours) whatever happens:

    {"t_ns": ..., "cpu_ns": ..., "wakeups": ..., "bytes_written": ...,
     "energy_nj": ...}

- `t_ns` is the wall clock, as the measured process's `SystemTime` reads it,
  so samples line up with its marks (`LIMIARA_FOOTPRINT_MARKS`).
- `cpu_ns` is user and system processor time.
- `wakeups` counts the times the processor was woken for this process
  (package idle exits and interrupt wake-ups): each one costs energy even
  when the work is tiny.
- `bytes_written` is what the process wrote to storage.
- `energy_nj` is macOS's own estimate of the process's energy, in
  nanojoules, where the kernel reports one (0 when it does not, as on
  virtual machines).

On macOS, and so for an iOS Simulator process, which is one of the Mac's
own processes, the counters come from `proc_pid_rusage`. On Linux they come
from `/proc`, with context switches standing in for wake-ups, so the
estimate can be tried locally; the figures are not comparable with the
macOS ones.
"""

import ctypes
import ctypes.util
import json
import os
import sys
import time

# `struct rusage_info_v6` is the 16-byte `ri_uuid` followed by 64-bit
# counters; these are the counters' positions (<libproc.h>,
# <sys/resource.h>). Earlier versions are prefixes of it.
USER_TIME = 0
SYSTEM_TIME = 1
PKG_IDLE_WAKEUPS = 2
INTERRUPT_WAKEUPS = 3
DISKIO_BYTES_WRITTEN = 17
ENERGY_NJ = 40
RUSAGE_INFO_V4 = 4
RUSAGE_INFO_V6 = 6


class Darwin:
    def __init__(self):
        libc = ctypes.CDLL(ctypes.util.find_library("c") or "libSystem.dylib", use_errno=True)
        self.rusage = libc.proc_pid_rusage
        self.rusage.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_void_p]
        self.rusage.restype = ctypes.c_int

        # Processor times are in Mach absolute time units, which are not
        # nanoseconds on Apple silicon.
        class Timebase(ctypes.Structure):
            _fields_ = [("numer", ctypes.c_uint32), ("denom", ctypes.c_uint32)]

        timebase = Timebase()
        libc.mach_timebase_info(ctypes.byref(timebase))
        self.ticks_to_ns = timebase.numer / timebase.denom if timebase.denom else 1.0
        self.flavor = RUSAGE_INFO_V6

    def read(self, pid):
        buffer = (ctypes.c_uint64 * 128)()
        while True:
            if self.rusage(pid, self.flavor, buffer) == 0:
                break
            if self.flavor == RUSAGE_INFO_V6:
                # Older systems: no energy counter.
                self.flavor = RUSAGE_INFO_V4
                continue
            return None
        counters = list(buffer)[2:]  # past ri_uuid
        energy = counters[ENERGY_NJ] if self.flavor == RUSAGE_INFO_V6 else 0
        return {
            "cpu_ns": round((counters[USER_TIME] + counters[SYSTEM_TIME]) * self.ticks_to_ns),
            "wakeups": counters[PKG_IDLE_WAKEUPS] + counters[INTERRUPT_WAKEUPS],
            "bytes_written": counters[DISKIO_BYTES_WRITTEN],
            "energy_nj": energy,
        }


class Linux:
    def __init__(self):
        self.ticks = os.sysconf("SC_CLK_TCK")

    def read(self, pid):
        try:
            with open(f"/proc/{pid}/stat") as handle:
                fields = handle.read().rpartition(")")[2].split()
            # Every thread's switches: the runtime's workers do the work.
            switches = 0
            for thread in os.listdir(f"/proc/{pid}/task"):
                try:
                    with open(f"/proc/{pid}/task/{thread}/status") as handle:
                        for line in handle:
                            if line.startswith(("voluntary_ctxt_switches", "nonvoluntary_ctxt_switches")):
                                switches += int(line.split()[1])
                except OSError:
                    continue
            written = 0
            try:
                with open(f"/proc/{pid}/io") as handle:
                    for line in handle:
                        if line.startswith("write_bytes:"):
                            written = int(line.split()[1])
            except OSError:
                pass
        except (OSError, ValueError, IndexError):
            return None
        # utime and stime are the 12th and 13th fields after the name.
        cpu = (int(fields[11]) + int(fields[12])) * 1_000_000_000 // self.ticks
        return {"cpu_ns": cpu, "wakeups": switches, "bytes_written": written, "energy_nj": 0}


def main():
    pid_file, output = sys.argv[1:3]
    interval = float(sys.argv[3]) if len(sys.argv) > 3 else 0.05
    limit = float(sys.argv[4]) if len(sys.argv) > 4 else 7200.0
    source = Darwin() if sys.platform == "darwin" else Linux()
    started = time.monotonic()
    pid = None
    while pid is None:
        if time.monotonic() - started > 120:
            sys.exit("rusage-sampler: no process id appeared in two minutes")
        try:
            with open(pid_file) as handle:
                text = handle.read().strip()
            pid = int(text) if text else None
        except (OSError, ValueError):
            pid = None
        if pid is None:
            time.sleep(interval)
    with open(output, "a") as out:
        while time.monotonic() - started < limit:
            counters = source.read(pid)
            if counters is None:
                break
            out.write(json.dumps({"t_ns": time.time_ns(), **counters}) + "\n")
            out.flush()
            time.sleep(interval)


if __name__ == "__main__":
    main()
