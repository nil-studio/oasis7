#!/usr/bin/env python3
"""Compare two extracted ecs-native-timings directories, cold baseline first.

Use the same roots, profile, toolchain, resource limits and concurrency. Each
phase is independent. Matching by logical output, not input hash, keeps changed
actions comparable. Weighted hits are a fraction of matched baseline work,
not wall time saved (parallelism, fetching and scheduling matter). Inspect
coverage before comparing samples. A gateway hit is not evidence of an S3 read.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re


LOCAL = {"local", "linux-sandbox", "processwrapper-sandbox", "worker", "multiplex-worker"}
LOCAL_CACHE = {"action cache hit", "disk cache hit"}
MAX_ACTIONS = 20_000
MAX_RECORD = 8 << 20


def duration_ms(value):
    """Bazel 9.3.3 protobuf JSON Duration (seconds with up to nine decimals)."""
    if isinstance(value, str) and (match := re.fullmatch(r"([0-9]{1,9})(?:\.([0-9]{1,9}))?s", value)):
        return int(match[1]) * 1000 + int(((match[2] or "") + "000")[:3])
    return None


def runner_counts(runners):
    # Each runner occurs once in BuildMetrics. The 'total' and 'internal'
    # buckets also include work outside the local-execution / remote-hit pair.
    names = {}
    for runner in runners:
        if not isinstance(runner, dict):
            continue
        name, value = runner.get("name"), runner.get("count")
        if not isinstance(name, str):
            continue
        if name in names or type(value) is not int or not 0 <= value < 2 ** 31:
            names[name] = None
        else:
            names[name] = value
    counts = {}
    for field, group in [("localExecutions", LOCAL), ("remoteCacheHits", {"remote cache hit"}),
                         ("localCacheHits", LOCAL_CACHE)]:
        observed = [names[key] for key in group if key in names]
        if observed and None not in observed:
            counts[field] = sum(observed)
    return counts


def records(stream):
    # Bazel's JsonOutputStreamWrapper concatenates pretty-printed SpawnExec
    # objects without delimiters. Bound the incomplete tail instead of loading
    # the entire inputs / environment / command log in memory.
    decoder = json.JSONDecoder()
    pending = ""
    while chunk := stream.read(64 << 10):
        pending = (pending + chunk).lstrip()
        offset = 0
        while offset < len(pending):
            try:
                value, offset = decoder.raw_decode(pending, offset)
            except json.JSONDecodeError:
                break
            yield value
            while offset < len(pending) and pending[offset].isspace():
                offset += 1
        pending = pending[offset:]
        if len(pending) > MAX_RECORD:
            raise ValueError("oversize record")
    if pending.strip():
        raise ValueError("incomplete execution log")


def project(spawn, crates):
    """Use only affirmative evidence. Never copy arbitrary text into artifacts."""
    if not isinstance(spawn, dict):
        return None
    label, mnemonic, outputs = (spawn.get(k) for k in ("targetLabel", "mnemonic", "listedOutputs"))
    if (not all(isinstance(s, str) and s for s in (label, mnemonic))
            or not isinstance(outputs, list) or not outputs
            or not all(isinstance(s, str) and s for s in outputs)):
        return None
    key = json.dumps([label, mnemonic, sorted(outputs)], separators=(",", ":"))
    row = {"id": hashlib.sha256(key.encode()).hexdigest(), "kind": "unknown"}
    match = re.fullmatch(r"(?:@@?)?//crates/(oasis7_[a-z0-9_]{1,80}):[^/]+", label)
    if match and match[1] in crates:
        row["crate"] = match[1]
    if mnemonic in ("Rustc", "RustcMetadata", "CppCompile", "CppLink", "CargoBuildScriptRun"):
        row["mnemonic"] = mnemonic
    runner, hit = spawn.get("runner"), spawn.get("cacheHit")
    if spawn.get("status") or spawn.get("exitCode") != 0 or not isinstance(runner, str):
        return row
    if runner == "remote cache hit" and hit is True:
        row["kind"] = "remote"
    elif runner in LOCAL and hit is False:
        row["kind"] = "local"
        metrics = spawn.get("metrics")
        ms = duration_ms(metrics.get("totalTime")) if isinstance(metrics, dict) else None
        if ms is not None:
            row["ms"] = ms
    elif runner in LOCAL_CACHE and hit is True:
        row["kind"] = "local_cache"
    return row


def execution_summary(path, workspace):
    if not path.is_file() or path.is_symlink():
        return {"status": "missing"}
    crates = {p.name for p in (workspace / "crates").glob("oasis7_*") if p.is_dir()}
    actions = {}
    invalid = duplicates = 0
    try:
        with path.open(encoding="utf-8") as stream:
            for index, spawn in enumerate(records(stream)):
                if index >= MAX_ACTIONS:
                    raise ValueError("too many records")
                row = project(spawn, crates)
                if row is None:
                    invalid += 1
                elif row["id"] in actions:
                    # Exclude every occurrence of an ambiguous logical action,
                    # including conflicting retries and byte-identical duplicates.
                    duplicates += 1
                    actions[row["id"]] = None
                else:
                    actions[row["id"]] = row
    except (OSError, ValueError, RecursionError):
        # A truncated log may have discarded retries. Never compare its prefix.
        return {"status": "invalid"}
    rows = [row for row in actions.values() if row is not None]
    timed = sorted((row for row in rows if "ms" in row), key=lambda r: (-r["ms"], r["id"]))
    return {"status": "ok", "invalid": invalid, "duplicates": duplicates,
            "unknown": sum(r["kind"] == "unknown" for r in rows),
            "local": sum(r["kind"] == "local" for r in rows),
            "remote": sum(r["kind"] == "remote" for r in rows),
            "timedLocalMs": sum(r["ms"] for r in timed),
            "expensive": timed[:10], "actions": rows}


def fraction(numerator, denominator):
    return round(numerator / denominator, 6) if denominator else None


def load_phase(path):
    if not path.is_file() or path.is_symlink() or path.stat().st_size > MAX_RECORD:
        return None
    report = json.loads(path.read_text(encoding="utf-8"))
    if report["schema"] != 1 or report["exit_code"] != 0:
        return None
    spawns = report["spawns"]
    if spawns["status"] != "ok" or len(spawns["actions"]) > MAX_ACTIONS:
        return None
    actions = {}
    for row in spawns["actions"]:
        key = row["id"]
        if not re.fullmatch("[0-9a-f]{64}", key) or key in actions:
            return None
        if row["kind"] not in ("remote", "local", "local_cache", "unknown"):
            return None
        if "ms" in row and (type(row["ms"]) is not int or not 0 <= row["ms"] < 10 ** 12):
            return None
        actions[key] = row
    return report, actions


def compare(baseline, current):
    try:
        before, after = load_phase(baseline), load_phase(current)
        if not before or not after:
            return {"status": "unavailable"}
        cold, old = before
        warm, new = after
        if cold["scope"] != warm["scope"]:
            return {"status": "different_targets"}
        if any(type(r["elapsed_ms"]) is not int or r["elapsed_ms"] < 0 for r in (cold, warm)):
            return {"status": "unavailable"}
    except (KeyError, TypeError, ValueError, AttributeError, OSError, RecursionError):
        return {"status": "unavailable"}
    weights = {k: v["ms"] for k, v in old.items() if v["kind"] == "local" and v.get("ms")}
    eligible = {k for k, v in new.items() if v["kind"] in ("remote", "local")}
    hits = {k for k in eligible if new[k]["kind"] == "remote"}
    matched = eligible & weights.keys()
    total = sum(weights.values())
    covered = sum(weights[k] for k in matched)
    hit_ms = sum(weights[k] for k in hits & matched)
    return {
        "status": "ok" if covered else "no_matched_cost",
        "elapsedDeltaMs": warm["elapsed_ms"] - cold["elapsed_ms"],
        "eligible": len(eligible), "matched": len(matched),
        "actionCoverage": fraction(len(matched), len(eligible)),
        "baselineTimedMs": total, "matchedBaselineMs": covered, "remoteBaselineMs": hit_ms,
        "baselineCostCoverage": fraction(covered, total),
        "remoteFraction": fraction(len(hits), len(eligible)),
        "weightedRemoteFraction": fraction(hit_ms, covered),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("current", type=Path)
    args = parser.parse_args()
    result = {}
    for phase in ("native", "chain", "probe"):
        name = f"bazel-{phase}.json"
        result[phase] = compare(args.baseline / name, args.current / name)
    print(json.dumps(result, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
