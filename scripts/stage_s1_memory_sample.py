#!/usr/bin/env python3
"""Strict Linux process memory observation; not an MVP acceptance verdict.

Usage: python3 scripts/stage_s1_memory_sample.py --pid PID --samples 10000 \
    --interval-ms 100 > memory.jsonl

Attach to a dedicated Linux workload process. Each flushed JSONL row contains
current statm RSS, independently read status VmRSS, lifetime VmHWM, process start
ticks and monotonic read boundaries. Reads are not atomic; RSS values can differ.
Actual intervals include read/output overhead and scheduler delays. Short peaks
between samples may be missed; VmHWM covers the process lifetime, including time
before attachment. Heap usage is unavailable. Missing process/fields, invalid
units, overflow or process replacement terminate with nonzero exit; existing
rows remain partial evidence, never a successful complete run. Observe each
worker separately; this tool does not discover or aggregate child processes.
World tick/checkpoint, disk retention, executable/configuration hashes and
measurement phase metadata must be collected by the workload harness (#8021).
"""

import argparse
import json
import math
import os
from pathlib import Path
import time


def unsigned(value):
    if not value.isascii() or not value.isdecimal():
        raise ValueError("expected unsigned decimal")
    number = int(value)
    if number > (1 << 64) - 1:
        raise ValueError("u64 overflow")
    return number


def multiply(left, right):
    result = left * right
    if result > (1 << 64) - 1:
        raise ValueError("byte count overflow")
    return result


def parse_memory(statm, status, page_size):
    if not isinstance(page_size, int) or page_size <= 0:
        raise ValueError("invalid page size")
    fields = statm.split()
    if len(fields) != 7:
        raise ValueError("invalid statm field count")
    pages = [unsigned(field) for field in fields]
    values = {}
    for line in status.splitlines():
        key, separator, value = line.partition(":")
        if key not in ("VmRSS", "VmHWM"):
            continue
        parts = value.split()
        if not separator or key in values or len(parts) != 2 or parts[1] != "kB":
            raise ValueError("invalid or duplicate memory status field")
        values[key] = multiply(unsigned(parts[0]), 1024)
    if set(values) != {"VmRSS", "VmHWM"}:
        raise ValueError("missing memory status field")
    return {"rss_bytes": multiply(pages[1], page_size),
            "status_rss_bytes": values["VmRSS"],
            "lifetime_hwm_bytes": values["VmHWM"]}


def identity(stat):
    # comm can contain spaces and parentheses; fields after its last ')' start at 3.
    prefix, separator, tail = stat.rpartition(")")
    if not separator or "(" not in prefix:
        raise ValueError("invalid process stat")
    fields = tail.split()
    if len(fields) < 20:
        raise ValueError("missing process start time")
    return unsigned(fields[19])


def sample(pid, proc_root=Path("/proc")):
    if pid <= 0:
        raise ValueError("PID must be positive")
    directory = proc_root / str(pid)
    started = time.monotonic_ns()
    before = identity((directory / "stat").read_text())
    result = parse_memory((directory / "statm").read_text(),
                          (directory / "status").read_text(), os.sysconf("SC_PAGE_SIZE"))
    if identity((directory / "stat").read_text()) != before:
        raise ValueError("process identity changed during observation")
    return {"pid": pid, "start_time_ticks": before,
            "monotonic_start_ns": started, "monotonic_end_ns": time.monotonic_ns(),
            "heap_bytes": None, **result}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--samples", type=int, default=1)
    parser.add_argument("--interval-ms", type=float, default=100)
    args = parser.parse_args()
    if args.samples <= 0 or not math.isfinite(args.interval_ms) or args.interval_ms <= 0:
        parser.error("samples and finite interval-ms must be positive")
    try:
        process_start = None
        previous = None
        for index in range(args.samples):
            observation = sample(args.pid)
            if process_start is not None and observation["start_time_ticks"] != process_start:
                raise ValueError("process identity changed between observations")
            process_start = observation["start_time_ticks"]
            now = observation["monotonic_start_ns"]
            observation.update(sample_index=index, requested_interval_ms=args.interval_ms,
                               actual_interval_ns=None if previous is None else now - previous)
            print(json.dumps(observation, sort_keys=True), flush=True)
            previous = now
            if index + 1 < args.samples:
                time.sleep(args.interval_ms / 1000)
    except (OSError, ValueError) as error:
        parser.exit(1, f"memory observation failed: {error}\n")


if __name__ == "__main__":
    main()
