#!/usr/bin/env python3
"""Unified CI latency telemetry (created_at -> required-gate) and R6 whole-repo cost accounting."""

from __future__ import annotations

import argparse
from datetime import datetime, timedelta
import json
import math
from pathlib import Path
import re
import sys
from typing import Any

DEFAULT_MIN_SAMPLES = 30

RUNNER_CLASSES = ("standard_ubuntu_24_04", "priority_larger")
CHANGE_CLASSES = ("docs_only", "ordinary_code_pr", "cross_workspace_full_pr")
ATTEMPT_BUCKETS = ("attempt_1", "rerun")
OUTCOME_BUCKETS = ("success", "non_success")
CACHE_STATES = ("warm_hit", "cold_miss")

NON_SUCCESS_OUTCOMES = frozenset(
    {
        "failure",
        "cancelled",
        "timed_out",
        "superseded",
        "startup_failure",
        "stale",
        "action_required",
        "non_success",
    }
)

COST_POOLS = (
    "ordinary_pr",
    "engine_release_and_replay",
    "image_and_cache_writer",
    "periodic_and_candidate_full",
)

_ISO_UTC_RE = re.compile(
    r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|z|[+-]00:00)$"
)


def _reject_nonfinite(token: str) -> Any:
    raise ValueError(f"non-finite JSON constant is not allowed: {token}")


def parse_utc_timestamp(value: Any, *, field_name: str = "timestamp") -> float:
    """Parse ISO-8601 UTC string or finite epoch float/int into epoch seconds."""
    if value is None or type(value) is bool:
        raise ValueError(f"missing or invalid {field_name}: {value!r}")
    if type(value) in (int, float):
        if not math.isfinite(value) or value < 0:
            raise ValueError(f"{field_name} must be a finite non-negative epoch timestamp, got {value!r}")
        return float(value)
    if isinstance(value, str):
        if not _ISO_UTC_RE.fullmatch(value):
            raise ValueError(
                f"{field_name} must be an ISO-8601 UTC timestamp (Z or +00:00), got {value!r}"
            )
        dt = datetime.fromisoformat(value)
        if dt.tzinfo is None or dt.utcoffset() != timedelta(0):
            raise ValueError(f"{field_name} must be UTC, got {value!r}")
        return dt.timestamp()
    raise ValueError(f"{field_name} must be an ISO-8601 UTC string or epoch seconds, got {type(value).__name__}")


def _normalize_outcome(raw_outcome: Any) -> str:
    if not isinstance(raw_outcome, str) or not raw_outcome.strip():
        raise ValueError(f"run outcome must be a valid terminal outcome string, got {raw_outcome!r}")
    if raw_outcome == "success":
        return "success"
    if raw_outcome in NON_SUCCESS_OUTCOMES:
        return raw_outcome
    raise ValueError(f"unsupported run outcome: {raw_outcome!r}")


def _extract_attempt(run: dict[str, Any]) -> int:
    if "attempt" in run:
        attempt = run["attempt"]
    elif "run_attempt" in run:
        attempt = run["run_attempt"]
    else:
        return 1
    if type(attempt) is not int or attempt < 1:
        raise ValueError(f"attempt must be a positive integer, got {attempt!r}")
    return attempt


def compute_run_timing(run: dict[str, Any]) -> dict[str, Any]:
    """Compute queue, execution, and created_at-anchored end-to-end duration for one run."""
    if not isinstance(run, dict):
        raise ValueError("run must be a dict")

    outcome = _normalize_outcome(run.get("outcome", "success") if "outcome" in run else "success")

    if "workflow_created_at" not in run or run["workflow_created_at"] is None:
        raise ValueError("missing workflow_created_at")
    if "run_started_at" not in run or run["run_started_at"] is None:
        raise ValueError("missing run_started_at")

    created_ts = parse_utc_timestamp(run["workflow_created_at"], field_name="workflow_created_at")
    started_ts = parse_utc_timestamp(run["run_started_at"], field_name="run_started_at")

    gate_completed = run.get("required_gate_completed_at")
    if outcome == "success":
        if gate_completed is None:
            raise ValueError("missing required_gate_completed_at on outcome == 'success'")
        completed_ts = parse_utc_timestamp(gate_completed, field_name="required_gate_completed_at")
    else:
        if gate_completed is not None:
            completed_ts = parse_utc_timestamp(gate_completed, field_name="required_gate_completed_at")
        elif run.get("completed_at") is not None:
            completed_ts = parse_utc_timestamp(run["completed_at"], field_name="completed_at")
        elif run.get("conclusion_at") is not None:
            completed_ts = parse_utc_timestamp(run["conclusion_at"], field_name="conclusion_at")
        elif run.get("workflow_completed_at") is not None:
            completed_ts = parse_utc_timestamp(run["workflow_completed_at"], field_name="workflow_completed_at")
        else:
            raise ValueError("missing required_gate_completed_at or conclusion timestamp on non-success run")

    if started_ts < created_ts:
        raise ValueError(
            f"inverted timestamps: run_started_at ({started_ts}) < workflow_created_at ({created_ts})"
        )
    if completed_ts < started_ts:
        raise ValueError(
            f"inverted timestamps: completion ({completed_ts}) < run_started_at ({started_ts})"
        )
    if completed_ts < created_ts:
        raise ValueError(
            f"inverted timestamps: completion ({completed_ts}) < workflow_created_at ({created_ts})"
        )

    attempt = _extract_attempt(run)
    attempt_bucket = "attempt_1" if attempt == 1 else "rerun"
    outcome_bucket = "success" if outcome == "success" else "non_success"

    return {
        "queue_seconds": round(started_ts - created_ts, 6),
        "execution_seconds": round(completed_ts - started_ts, 6),
        "end_to_end_seconds": round(completed_ts - created_ts, 6),
        "attempt": attempt,
        "attempt_bucket": attempt_bucket,
        "outcome": outcome,
        "outcome_bucket": outcome_bucket,
    }


def _percentile(sorted_values: list[float], q: float) -> float | None:
    n = len(sorted_values)
    if n == 0:
        return None
    if n == 1:
        return round(sorted_values[0], 6)
    pos = q * (n - 1)
    lo = math.floor(pos)
    hi = math.ceil(pos)
    if lo == hi:
        return round(sorted_values[lo], 6)
    frac = pos - lo
    interpolated = sorted_values[lo] + frac * (sorted_values[hi] - sorted_values[lo])
    return round(interpolated, 6)


def _summarize_timings(items: list[dict[str, Any]]) -> dict[str, Any]:
    count = len(items)
    e2e = sorted(item["end_to_end_seconds"] for item in items)
    queue = sorted(item["queue_seconds"] for item in items)
    exec_ = sorted(item["execution_seconds"] for item in items)
    return {
        "sample_count": count,
        "p50_seconds": _percentile(e2e, 0.50),
        "p90_seconds": _percentile(e2e, 0.90),
        "p95_seconds": _percentile(e2e, 0.95),
        "min_seconds": round(e2e[0], 6) if e2e else None,
        "max_seconds": round(e2e[-1], 6) if e2e else None,
        "mean_seconds": round(sum(e2e) / count, 6) if count else None,
        "queue_p50_seconds": _percentile(queue, 0.50),
        "queue_p95_seconds": _percentile(queue, 0.95),
        "execution_p50_seconds": _percentile(exec_, 0.50),
        "execution_p95_seconds": _percentile(exec_, 0.95),
    }


def aggregate_latency_metrics(runs: list[dict[str, Any]], min_samples: int = DEFAULT_MIN_SAMPLES) -> dict[str, Any]:
    """Stratify run timings across all 5 dimensions and enforce warm+cold inclusion & sample gate."""
    if not isinstance(runs, list):
        raise ValueError("runs must be a list")
    if type(min_samples) is not int or min_samples < 1:
        raise ValueError(f"min_samples must be a positive integer, got {min_samples!r}")

    parsed: list[dict[str, Any]] = []
    for idx, run in enumerate(runs):
        if not isinstance(run, dict):
            raise ValueError(f"runs[{idx}] must be a dict")
        if "outcome" not in run:
            raise ValueError(f"runs[{idx}] missing required field 'outcome'")

        runner_class = run.get("runner_class")
        if runner_class not in RUNNER_CLASSES:
            raise ValueError(f"runs[{idx}].runner_class must be one of {RUNNER_CLASSES}, got {runner_class!r}")

        change_class = run.get("change_class")
        if change_class not in CHANGE_CLASSES:
            raise ValueError(f"runs[{idx}].change_class must be one of {CHANGE_CLASSES}, got {change_class!r}")

        cache_state = run.get("cache_state")
        if cache_state not in CACHE_STATES:
            raise ValueError(f"runs[{idx}].cache_state must be one of {CACHE_STATES}, got {cache_state!r}")

        try:
            timing = compute_run_timing(run)
        except ValueError as exc:
            raise ValueError(f"runs[{idx}]: {exc}") from exc

        if "attempt_bucket" in run and run["attempt_bucket"] != timing["attempt_bucket"]:
            raise ValueError(
                f"runs[{idx}].attempt_bucket={run['attempt_bucket']!r} contradicts attempt={timing['attempt']}"
            )

        parsed.append(
            {
                **timing,
                "runner_class": runner_class,
                "change_class": change_class,
                "cache_state": cache_state,
            }
        )

    combined_ordinary_success = [
        item
        for item in parsed
        if item["runner_class"] == "standard_ubuntu_24_04"
        and item["change_class"] == "ordinary_code_pr"
        and item["outcome_bucket"] == "success"
    ]
    headline = _summarize_timings(combined_ordinary_success)
    headline["warm_hit_samples"] = sum(1 for item in combined_ordinary_success if item["cache_state"] == "warm_hit")
    headline["cold_miss_samples"] = sum(1 for item in combined_ordinary_success if item["cache_state"] == "cold_miss")
    headline["combines_warm_and_cold"] = True

    qualification_status = (
        "observational_only (insufficient_sample)"
        if headline["sample_count"] < min_samples
        else "qualified"
    )

    cache_attribution = {
        state: _summarize_timings([item for item in combined_ordinary_success if item["cache_state"] == state])
        for state in CACHE_STATES
    }

    all_non_success = [item for item in parsed if item["outcome_bucket"] == "non_success"]
    std_ord_non_success = [
        item
        for item in all_non_success
        if item["runner_class"] == "standard_ubuntu_24_04" and item["change_class"] == "ordinary_code_pr"
    ]
    failure_to_conclusion = {
        "overall": _summarize_timings(all_non_success),
        "standard_ordinary_pr": _summarize_timings(std_ord_non_success),
    }

    dimensions = {
        "runner_class": {
            val: _summarize_timings([item for item in parsed if item["runner_class"] == val])
            for val in RUNNER_CLASSES
        },
        "change_class": {
            val: _summarize_timings([item for item in parsed if item["change_class"] == val])
            for val in CHANGE_CLASSES
        },
        "attempt_bucket": {
            val: _summarize_timings([item for item in parsed if item["attempt_bucket"] == val])
            for val in ATTEMPT_BUCKETS
        },
        "outcome": {
            val: _summarize_timings([item for item in parsed if item["outcome_bucket"] == val])
            for val in OUTCOME_BUCKETS
        },
        "cache_state": {
            val: _summarize_timings([item for item in parsed if item["cache_state"] == val])
            for val in CACHE_STATES
        },
    }

    grouped: dict[tuple[str, str, str, str, str], list[dict[str, Any]]] = {}
    for item in parsed:
        key = (
            item["runner_class"],
            item["change_class"],
            item["attempt_bucket"],
            item["outcome_bucket"],
            item["cache_state"],
        )
        grouped.setdefault(key, []).append(item)

    strata = [
        {
            "runner_class": key[0],
            "change_class": key[1],
            "attempt_bucket": key[2],
            "outcome": key[3],
            "cache_state": key[4],
            **_summarize_timings(grouped[key]),
        }
        for key in sorted(grouped)
    ]

    return {
        "schema_version": 1,
        "min_samples": min_samples,
        "total_runs": len(parsed),
        "qualification_status": qualification_status,
        "headline_ordinary_success": headline,
        "cache_attribution": cache_attribution,
        "failure_to_conclusion": failure_to_conclusion,
        "dimensions": dimensions,
        "strata": strata,
    }


def aggregate_whole_repo_cost(
    entries: list[dict[str, Any]],
    merged_ordinary_code_prs: int,
) -> dict[str, Any]:
    """Sum billed runner minutes across all 4 R6 pools (including failed/cancelled/reruns)."""
    if not isinstance(entries, list):
        raise ValueError("entries must be a list")
    if type(merged_ordinary_code_prs) is not int or merged_ordinary_code_prs < 0:
        raise ValueError(
            f"merged_ordinary_code_prs must be a non-negative integer, got {merged_ordinary_code_prs!r}"
        )

    pool_acc: dict[str, dict[str, Any]] = {
        pool: {
            "total_minutes": 0.0,
            "entry_count": 0,
            "success_minutes": 0.0,
            "non_success_minutes": 0.0,
            "rerun_minutes": 0.0,
        }
        for pool in COST_POOLS
    }

    for idx, entry in enumerate(entries):
        if not isinstance(entry, dict):
            raise ValueError(f"entries[{idx}] must be a dict")
        pool = entry.get("pool")
        if pool not in COST_POOLS:
            raise ValueError(f"entries[{idx}].pool must be one of {COST_POOLS}, got {pool!r}")

        if "billed_minutes" in entry:
            raw_minutes = entry["billed_minutes"]
            if "minutes" in entry and entry["minutes"] != raw_minutes:
                raise ValueError(f"entries[{idx}] has conflicting billed_minutes and minutes fields")
        elif "minutes" in entry:
            raw_minutes = entry["minutes"]
        else:
            raise ValueError(f"entries[{idx}] missing billed_minutes")

        if type(raw_minutes) not in (int, float) or not math.isfinite(raw_minutes) or raw_minutes < 0:
            raise ValueError(
                f"entries[{idx}].billed_minutes must be a finite non-negative number, got {raw_minutes!r}"
            )
        minutes = float(raw_minutes)

        outcome = _normalize_outcome(entry.get("outcome", "success") if "outcome" in entry else "success")
        attempt = _extract_attempt(entry)

        acc = pool_acc[pool]
        acc["total_minutes"] += minutes
        acc["entry_count"] += 1
        if outcome == "success":
            acc["success_minutes"] += minutes
        else:
            acc["non_success_minutes"] += minutes
        if attempt >= 2:
            acc["rerun_minutes"] += minutes

    pools = {
        pool: {
            "total_minutes": round(acc["total_minutes"], 6),
            "entry_count": acc["entry_count"],
            "success_minutes": round(acc["success_minutes"], 6),
            "non_success_minutes": round(acc["non_success_minutes"], 6),
            "rerun_minutes": round(acc["rerun_minutes"], 6),
        }
        for pool, acc in pool_acc.items()
    }
    window_total = round(sum(acc["total_minutes"] for acc in pool_acc.values()), 6)
    amortized = (
        round(window_total / merged_ordinary_code_prs, 6) if merged_ordinary_code_prs > 0 else None
    )

    return {
        "schema_version": 1,
        "window_total_minutes": window_total,
        "pools": pools,
        "merged_ordinary_code_prs": merged_ordinary_code_prs,
        "amortized_minutes_per_merged_ordinary_code_pr": amortized,
        "includes_failed_cancelled_and_reruns": True,
    }


def collect_baseline_report(
    payload: dict[str, Any],
    *,
    min_samples_override: int | None = None,
) -> dict[str, Any]:
    """Build combined latency + whole-repo cost baseline report from offline JSON input."""
    if not isinstance(payload, dict):
        raise ValueError("baseline input payload must be a JSON object")

    runs = payload.get("runs")
    if runs is None:
        raise ValueError("baseline input missing 'runs' list")

    if "cost_entries" in payload:
        cost_entries = payload["cost_entries"]
    elif "entries" in payload:
        cost_entries = payload["entries"]
    else:
        raise ValueError("baseline input missing 'cost_entries' list")

    if "merged_ordinary_code_prs" not in payload:
        raise ValueError("baseline input missing 'merged_ordinary_code_prs'")
    merged_prs = payload["merged_ordinary_code_prs"]

    min_samples = (
        min_samples_override
        if min_samples_override is not None
        else payload.get("min_samples", DEFAULT_MIN_SAMPLES)
    )
    window_label = payload.get("window_label")
    if window_label is not None and (not isinstance(window_label, str) or not window_label.strip()):
        raise ValueError("window_label must be null or a non-empty string")

    latency = aggregate_latency_metrics(runs, min_samples=min_samples)
    whole_repo_cost = aggregate_whole_repo_cost(cost_entries, merged_prs)

    return {
        "schema_version": 1,
        "report_kind": "ci_baseline_telemetry_report_v1",
        "window_label": window_label,
        "latency": latency,
        "whole_repo_cost": whole_repo_cost,
    }


def _build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    collect = subparsers.add_parser(
        "collect-baseline",
        help="Collect offline Phase 1 latency and R6 whole-repo cost baseline report from JSON",
    )
    collect.add_argument("--input", type=Path, required=True, help="Offline JSON input path")
    collect.add_argument("--output", type=Path, default=None, help="Output JSON report path (default: stdout)")
    collect.add_argument(
        "--min-samples",
        type=int,
        default=None,
        help="Override minimum combined ordinary success samples for qualification (default: 30)",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = _build_arg_parser()
    args = parser.parse_args(argv)

    if args.command == "collect-baseline":
        try:
            raw = args.input.read_text(encoding="utf-8")
            payload = json.loads(raw, parse_constant=_reject_nonfinite)
            report = collect_baseline_report(payload, min_samples_override=args.min_samples)
        except (OSError, UnicodeDecodeError, ValueError) as exc:
            print(f"cost_telemetry collect-baseline failed: {exc}", file=sys.stderr)
            return 1

        rendered = json.dumps(report, sort_keys=True, indent=2, allow_nan=False, ensure_ascii=False) + "\n"
        if args.output is not None:
            args.output.parent.mkdir(parents=True, exist_ok=True)
            args.output.write_text(rendered, encoding="utf-8")
        else:
            sys.stdout.write(rendered)
        return 0

    return 2


if __name__ == "__main__":
    raise SystemExit(main())
