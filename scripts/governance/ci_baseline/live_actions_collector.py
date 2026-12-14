#!/usr/bin/env python3
"""Live GitHub Actions workflow/job telemetry collector and `oasis7-ci health` bridge.

Converts GitHub Actions workflow run and job records (`rust.yml`, `rust-full.yml`,
`rust-cache.yml`, `ordinary-cache.yml`, `ci-base-images.yml`) into:
1. Canonical `[[runs]]` TOML consumed by `oasis7-ci health --input <path> --json`
   (`Sub-3c` read-only 4-category failure attribution + Phase 3b/4 readiness).
2. Canonical 4-pool cost and `workflow.created_at -> required-gate.completed_at`
   latency reports consumed by `phase4_readiness.evaluate_phase_exit_gates()`.

Strictly uses Python 3.11+ stdlib only and contains zero hardcoded workspace business crate literals.
"""

from __future__ import annotations

import argparse
from collections.abc import Mapping, Sequence
from concurrent.futures import ThreadPoolExecutor
import hashlib
import io
import json
import math
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import tomllib
from typing import Any
import zipfile

_GOV_DIR = Path(__file__).resolve().parents[1]
if str(_GOV_DIR) not in sys.path:
    sys.path.insert(0, str(_GOV_DIR))

from ci_baseline.cost_telemetry import NON_SUCCESS_OUTCOMES, parse_utc_timestamp  # type: ignore[import-not-found]
from ci_baseline.phase4_readiness import (  # type: ignore[import-not-found]
    DEFAULT_MIN_SAMPLES,
    audit_control_plane_lock_history,
    evaluate_phase_exit_gates,
    normalize_github_actions_runs,
    parse_slice_from_subject,
)
from ci_launcher.oasis7_ci_launcher import (  # type: ignore[import-not-found]
    _default_cache_root,
    package_frozen_rust_bundle,
    resolve_or_bootstrap_binary,
    verify_frozen_rust_bundle,
)

_GH_REPO_RE = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$")
_HEX40_RE = re.compile(r"^[0-9a-fA-F]{40}$")
_ANSI_ESCAPE_RE = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
_TERMINAL_GATE_JOBS = frozenset({"required-gate", "required-gate-label-noop", "explicit-full-gate"})
_NON_CACHE_RUST_JOBS = frozenset(
    {
        "select",
        "fast-preflight",
        "baseline",
        "workflow-governance",
        "required-gate",
        "required-gate-label-noop",
        "explicit-full-gate",
        "main-fast-admission",
    }
)
_INFRA_STEP_MARKERS = (
    "set up job",
    "initialize containers",
    "actions/checkout",
    "actions/download-artifact",
    "actions/upload-artifact",
    "install native libraries",
    "install pinned rust toolchains",
    "configure mold",
)
_CACHE_STEP_MARKERS = (
    "rust-cache",
    "ordinary workspace cache",
    "ordinary workspace units",
)
_TIMING_DIAGNOSTIC_MARKERS = (
    "lease_timeout",
    "lease timeout",
    "quorum_heartbeat",
    "quorum heartbeat",
    "timing_window",
    "timing contention",
    "timed out waiting for quorum",
    "heartbeat deadline exceeded",
)


def _toml_quote_ascii(value: str) -> str:
    cleaned = "".join(ch if 0x20 <= ord(ch) <= 0x7E else "_" for ch in value).strip() or "unknown"
    escaped = cleaned.replace("\\", "\\\\").replace('"', '\\"')
    return f'"{escaped}"'


def _has_verified_merge_evidence(run: Mapping[str, Any]) -> bool:
    """Return True only when explicit verified PR merge metadata is present on `run`."""
    if run.get("prior_attempt") is True:
        return False
    if run.get("merged_code_pr") is True or run.get("pr_merged") is True or run.get("merged") is True:
        return True
    merged_at = run.get("merged_at", run.get("mergedAt"))
    if isinstance(merged_at, str) and merged_at.strip():
        return True
    pr_obj = run.get("pull_request")
    if isinstance(pr_obj, Mapping):
        if pr_obj.get("merged") is True:
            return True
        pr_merged_at = pr_obj.get("merged_at", pr_obj.get("mergedAt"))
        if isinstance(pr_merged_at, str) and pr_merged_at.strip():
            return True
    return False


def _extract_pr_identity_key(run: Mapping[str, Any], fallback_run_id: str) -> str:
    """Extract canonical PR identity key so multiple runs on the same PR count at most once."""
    for key in ("pr_number", "pull_request_number", "prNumber", "number"):
        val = run.get(key)
        if type(val) is int and val > 0:
            return f"pr:{val}"
        if isinstance(val, str) and val.strip().isdigit():
            return f"pr:{int(val.strip())}"
    pr_obj = run.get("pull_request")
    if isinstance(pr_obj, Mapping):
        pr_num = pr_obj.get("number")
        if type(pr_num) is int and pr_num > 0:
            return f"pr:{pr_num}"
    prs_list = run.get("pullRequests")
    if isinstance(prs_list, Sequence) and not isinstance(prs_list, (str, bytes)):
        for item in prs_list:
            if isinstance(item, Mapping) and type(item.get("number")) is int and item["number"] > 0:
                return f"pr:{item['number']}"
    head_branch = run.get("headBranch", run.get("headRefName", run.get("head_branch")))
    if isinstance(head_branch, str) and head_branch.strip():
        return f"branch:{head_branch.strip()}"
    head_sha = run.get("headSha", run.get("head_sha"))
    if isinstance(head_sha, str) and head_sha.strip():
        return f"sha:{head_sha.strip()}"
    return f"run:{fallback_run_id}"


def _classify_workflow_and_pool(run: Mapping[str, Any]) -> tuple[str, str, str, bool, bool]:
    """Return `(workflow_name, pr_class, cost_pool, has_verified_merge, governance_prereq_pr)`."""
    wf_raw = str(run.get("workflow") or run.get("workflowName") or run.get("name") or "rust.yml").strip()
    wf_lower = wf_raw.lower()
    event = str(run.get("event") or "pull_request").strip().lower()
    title = str(run.get("displayTitle") or run.get("title") or "").strip()
    slice_type = parse_slice_from_subject(title)
    verified_merge = _has_verified_merge_evidence(run)

    if "cache" in wf_lower or "ci-base-images" in wf_lower or "image" in wf_lower:
        return (wf_raw, "cache-maintenance", "image_and_cache_writer", False, False)
    if "rust-full" in wf_lower or wf_lower == "rust full" or event in ("schedule", "workflow_dispatch"):
        return (wf_raw, "periodic-full", "periodic_and_candidate_full", False, False)
    if event == "push":
        return (wf_raw, "main-push", "ordinary_pr", False, False)

    explicit_pr_class = str(run.get("pr_class") or "").strip()
    if explicit_pr_class:
        if explicit_pr_class in ("engine-release", "ci-release", "replay"):
            return (wf_raw, "engine-release", "engine_release_and_replay", False, False)
        if explicit_pr_class in ("governance-prereq-pr", "governance_prereq_pr"):
            return (wf_raw, "governance-prereq-pr", "engine_release_and_replay", False, True)
        if explicit_pr_class in ("docs-only", "docs_only"):
            return (wf_raw, "docs-only", "ordinary_pr", False, False)
        if explicit_pr_class in ("cross-workspace-full-pr", "cross_workspace_full_pr"):
            return (wf_raw, "cross-workspace-full-pr", "ordinary_pr", verified_merge, False)

    if slice_type == "CI-Release":
        return (wf_raw, "engine-release", "engine_release_and_replay", False, False)
    if slice_type == "Docs":
        return (wf_raw, "docs-only", "ordinary_pr", False, False)
    if bool(run.get("governance_prereq_pr", False)):
        return (wf_raw, "governance-prereq-pr", "engine_release_and_replay", False, True)

    return (wf_raw, "ordinary-code-pr", "ordinary_pr", verified_merge, False)


def _runner_class_from_executed_jobs(jobs: Sequence[Mapping[str, Any]]) -> str | None:
    """Derive runner class strictly from executed (non-skipped) job labels when present."""
    saw_executed_labels = False
    for job in jobs:
        if str(job.get("conclusion") or "").strip().lower() == "skipped":
            continue
        labels = job.get("labels") or job.get("runs_on") or ()
        if isinstance(labels, str):
            labels = (labels,) if labels.strip() else ()
        if isinstance(labels, Sequence) and not isinstance(labels, (str, bytes)):
            clean_labels = [str(lbl).strip() for lbl in labels if str(lbl).strip()]
            if not clean_labels:
                continue
            saw_executed_labels = True
            for lbl in clean_labels:
                low = lbl.lower()
                if "priority" in low or "larger" in low:
                    return "priority-larger"
    if saw_executed_labels:
        return "ubuntu-24.04"
    return None


def _detect_runner_class(run: Mapping[str, Any], jobs: Sequence[Mapping[str, Any]]) -> str:
    from_jobs = _runner_class_from_executed_jobs(jobs)
    if from_jobs is not None:
        return from_jobs
    explicit = str(run.get("runner_class") or run.get("runner_label") or "").strip()
    if explicit in (
        "priority-larger",
        "priority_larger",
        "ubuntu-24.04-larger",
        "larger-runner",
        "oasis7-priority-linux",
    ):
        return "priority-larger"
    return "ubuntu-24.04"


def _parse_restore_evidence_flag(obj: Mapping[str, Any]) -> bool | None:
    """Extract explicit boolean restore/cache-hit evidence from a run, report, or step mapping."""
    if type(obj.get("cache_hit")) is bool:
        return bool(obj["cache_hit"])
    raw_hit = obj.get("cache-hit", obj.get("action_cache_hit"))
    if type(raw_hit) is bool:
        return bool(raw_hit)
    if isinstance(raw_hit, str) and raw_hit.strip().lower() in ("true", "false"):
        return raw_hit.strip().lower() == "true"
    if type(obj.get("restored")) is bool:
        return bool(obj["restored"])
    matched_key = obj.get("cache_matched_key", obj.get("cache-matched-key", obj.get("matched_key")))
    if isinstance(matched_key, str):
        return bool(matched_key.strip())
    return None


def _has_explicit_cache_evidence(
    run: Mapping[str, Any],
    jobs: Sequence[Mapping[str, Any]],
) -> bool:
    explicit = str(run.get("cache_state") or "").strip()
    if explicit in ("warm", "warm_hit", "warm-hit", "cold", "cold_miss", "cold-miss"):
        return True
    if _parse_restore_evidence_flag(run) is not None:
        return True
    restore_report = run.get("cache_restore_report")
    if isinstance(restore_report, Mapping) and _parse_restore_evidence_flag(restore_report) is not None:
        return True
    for job in jobs:
        if str(job.get("conclusion") or "").lower() == "skipped":
            continue
        if _parse_restore_evidence_flag(job) is not None:
            return True
        steps = job.get("steps")
        if isinstance(steps, Sequence) and not isinstance(steps, (str, bytes)):
            for step in steps:
                if isinstance(step, Mapping) and _parse_restore_evidence_flag(step) is not None:
                    return True
    return False


def _detect_cache_state(
    run: Mapping[str, Any],
    jobs: Sequence[Mapping[str, Any]],
    *,
    require_explicit_for_latency: bool,
    run_id: str,
) -> str:
    """Resolve cache state strictly from explicit annotations or restore reports (never duration)."""
    explicit = str(run.get("cache_state") or "").strip()
    if explicit in ("warm", "warm_hit", "warm-hit"):
        return "warm"
    if explicit in ("cold", "cold_miss", "cold-miss"):
        return "cold"

    direct_flag = _parse_restore_evidence_flag(run)
    if direct_flag is not None:
        return "warm" if direct_flag else "cold"

    restore_report = run.get("cache_restore_report")
    if isinstance(restore_report, Mapping):
        rep_flag = _parse_restore_evidence_flag(restore_report)
        if rep_flag is not None:
            return "warm" if rep_flag else "cold"

    step_flags: list[bool] = []
    for job in jobs:
        if str(job.get("conclusion") or "").lower() == "skipped":
            continue
        job_flag = _parse_restore_evidence_flag(job)
        if job_flag is not None:
            step_flags.append(job_flag)
        steps = job.get("steps")
        if not isinstance(steps, Sequence) or isinstance(steps, (str, bytes)):
            continue
        for step in steps:
            if isinstance(step, Mapping):
                sf = _parse_restore_evidence_flag(step)
                if sf is not None:
                    step_flags.append(sf)
    if step_flags:
        return "warm" if any(step_flags) else "cold"

    if require_explicit_for_latency:
        raise ValueError(
            f"run {run_id!r} requires explicit cache_state, cache_hit, or restore report evidence for PR latency qualification"
        )
    return "cold"


def _has_timing_contention_evidence(obj: Mapping[str, Any]) -> bool:
    if obj.get("timed_out") is True or obj.get("timeout") is True:
        return True
    for text_key in ("failure_reason", "error_message", "log_excerpt", "diagnosis"):
        raw_txt = obj.get(text_key)
        if isinstance(raw_txt, str):
            low = raw_txt.lower()
            if any(marker in low for marker in _TIMING_DIAGNOSTIC_MARKERS):
                return True
    return False


def _infer_failure_signal(run: Mapping[str, Any], jobs: Sequence[Mapping[str, Any]], status: str) -> str:
    if status in ("success", "cancelled"):
        return "none"
    explicit = str(run.get("failure_signal") or "").strip()
    if explicit and explicit != "none":
        return explicit

    raw_conc = str(run.get("conclusion") or status).strip().lower()
    if raw_conc == "timed_out":
        return "timing_window_contention"
    if _has_timing_contention_evidence(run):
        return "timing_lease_timeout"

    for job in jobs:
        j_conc = str(job.get("conclusion") or "").strip().lower()
        if j_conc not in ("failure", "timed_out"):
            continue
        j_name = str(job.get("name") or "").strip().lower()
        if j_name in _TERMINAL_GATE_JOBS:
            continue
        if j_conc == "timed_out":
            return "timing_window_contention"
        if _has_timing_contention_evidence(job):
            return "timing_lease_timeout"

        steps = job.get("steps")
        if isinstance(steps, Sequence) and not isinstance(steps, (str, bytes)):
            for step in steps:
                if not isinstance(step, Mapping):
                    continue
                s_conc = str(step.get("conclusion") or "").strip().lower()
                if s_conc not in ("failure", "timed_out"):
                    continue
                s_name = str(step.get("name") or "").strip().lower()
                if any(m in s_name for m in _CACHE_STEP_MARKERS):
                    return "cache_cold_miss_timeout"
                if any(m in s_name for m in _INFRA_STEP_MARKERS):
                    return "runner_infra_transient"
                if s_conc == "timed_out" or _has_timing_contention_evidence(step):
                    return "timing_lease_timeout"
        return "compile_or_assertion"

    return "compile_or_assertion"


def _compute_billed_minutes_and_timestamps(
    run: Mapping[str, Any],
    jobs: Sequence[Mapping[str, Any]],
) -> tuple[int, int, int, int, str | None]:
    """Return `(created_s, started_s, completed_s, billed_minutes, gate_completed_iso)`."""
    created_iso = run.get("createdAt") or run.get("created_at") or run.get("workflow_created_at")
    if not created_iso:
        raise ValueError("workflow run missing createdAt/created_at")
    created_s = int(parse_utc_timestamp(created_iso, field_name="created_at"))

    started_candidates: list[int] = []
    completed_candidates: list[int] = []
    gate_completed_iso: str | None = None
    gate_completed_s: int | None = None
    billed_minutes_sum = 0

    for job in jobs:
        if not isinstance(job, Mapping):
            continue
        j_conc = str(job.get("conclusion") or "").strip().lower()
        j_start = job.get("startedAt") or job.get("started_at")
        j_end = job.get("completedAt") or job.get("completed_at")
        if not j_start or not j_end:
            continue
        js = int(parse_utc_timestamp(j_start, field_name="job.startedAt"))
        je = int(parse_utc_timestamp(j_end, field_name="job.completedAt"))
        if je < js:
            je = js
        if j_conc != "skipped":
            started_candidates.append(js)
            completed_candidates.append(je)
            dur_s = max(0, je - js)
            if dur_s > 0:
                billed_minutes_sum += max(1, math.ceil(dur_s / 60.0))
        j_name = str(job.get("name") or "").strip()
        if j_name in _TERMINAL_GATE_JOBS and j_conc != "skipped":
            gate_completed_iso = str(j_end)
            gate_completed_s = je

    raw_started = run.get("run_started_at") or run.get("startedAt")
    if raw_started:
        started_s = max(created_s, int(parse_utc_timestamp(raw_started, field_name="run_started_at")))
    elif started_candidates:
        started_s = max(created_s, min(started_candidates))
    else:
        started_s = created_s

    if gate_completed_s is not None:
        completed_s = max(started_s, gate_completed_s)
    else:
        raw_updated = (
            run.get("required_gate_completed_at")
            or run.get("completed_at")
            or run.get("updatedAt")
            or run.get("updated_at")
        )
        if raw_updated:
            completed_s = max(started_s, int(parse_utc_timestamp(raw_updated, field_name="completed_at")))
            if gate_completed_iso is None and str(run.get("conclusion") or "").lower() == "success":
                gate_completed_iso = str(raw_updated)
        elif completed_candidates:
            completed_s = max(started_s, max(completed_candidates))
        else:
            completed_s = started_s

    explicit_billed = run.get("billed_minutes", run.get("billed_runner_minutes"))
    if explicit_billed is not None:
        billed_minutes = max(0, int(explicit_billed))
    else:
        billed_minutes = billed_minutes_sum

    return (created_s, started_s, completed_s, billed_minutes, gate_completed_iso)


def _is_verified_zero_job_skipped_run(
    run: Mapping[str, Any],
    jobs: Sequence[Mapping[str, Any]],
) -> bool:
    """Return True iff a `conclusion == 'skipped'` workflow run has 0 billing and every job/step is explicitly skipped."""
    for bill_key in ("billed_minutes", "billed_runner_minutes"):
        raw_bill = run.get(bill_key)
        if raw_bill is not None:
            if (
                type(raw_bill) is bool
                or not isinstance(raw_bill, (int, float))
                or not math.isfinite(raw_bill)
                or float(raw_bill) != 0.0
            ):
                return False
    raw_jobs = run.get("jobs")
    if raw_jobs is not None:
        if not isinstance(raw_jobs, Sequence) or isinstance(raw_jobs, (str, bytes)):
            return False
        if any(not isinstance(item, Mapping) for item in raw_jobs):
            return False
    for job in jobs:
        j_conc_raw = job.get("conclusion")
        if not isinstance(j_conc_raw, str) or j_conc_raw.strip().lower() != "skipped":
            return False
        j_start = job.get("startedAt") or job.get("started_at")
        j_end = job.get("completedAt") or job.get("completed_at")
        if j_start and j_end:
            if parse_utc_timestamp(j_end, field_name="job.completedAt") > parse_utc_timestamp(
                j_start,
                field_name="job.startedAt",
            ):
                return False
        steps = job.get("steps")
        if steps is not None:
            if not isinstance(steps, Sequence) or isinstance(steps, (str, bytes)):
                return False
            for step in steps:
                if not isinstance(step, Mapping):
                    return False
                s_conc = step.get("conclusion")
                if not isinstance(s_conc, str) or s_conc.strip().lower() != "skipped":
                    return False
    return True


def convert_actions_runs_to_health_and_phase4(
    raw_runs: Sequence[Mapping[str, Any]],
    *,
    window_label: str = "live-actions-window",
    min_samples: int = DEFAULT_MIN_SAMPLES,
) -> dict[str, Any]:
    """Convert raw GitHub Actions runs (with optional embedded `jobs`) into health TOML & Phase 4 payloads."""
    if not isinstance(raw_runs, Sequence) or isinstance(raw_runs, (str, bytes)) or not raw_runs:
        raise ValueError("raw_runs must be a non-empty sequence of workflow run mappings")

    toml_lines: list[str] = [f"window_label = {_toml_quote_ascii(window_label)}", ""]
    normalized_phase4_inputs: list[dict[str, Any]] = []
    counted_merged_pr_keys: set[str] = set()
    counted_gov_prereq_keys: set[str] = set()
    unverified_cache_excluded_run_ids: list[str] = []
    skipped_zero_job_run_ids: list[str] = []
    seen_ids: set[str] = set()

    for idx, run in enumerate(raw_runs):
        if not isinstance(run, Mapping):
            raise ValueError(f"raw_runs[{idx}] must be a mapping")
        raw_id = run.get("databaseId", run.get("id", run.get("run_id", idx + 1)))
        run_id = str(raw_id).strip()
        if not run_id or run_id in seen_ids:
            raise ValueError(f"missing or duplicate run_id {run_id!r} at index {idx}")
        seen_ids.add(run_id)

        jobs_raw = run.get("jobs")
        jobs: Sequence[Mapping[str, Any]] = (
            [j for j in jobs_raw if isinstance(j, Mapping)]
            if isinstance(jobs_raw, Sequence) and not isinstance(jobs_raw, (str, bytes))
            else ()
        )

        raw_conc = str(run.get("conclusion") or run.get("outcome") or run.get("status") or "").strip().lower()
        if raw_conc == "skipped" and _is_verified_zero_job_skipped_run(run, jobs):
            skipped_zero_job_run_ids.append(run_id)
            continue
        if raw_conc == "success":
            health_status = "success"
            phase4_outcome = "success"
        elif raw_conc in ("cancelled", "superseded"):
            health_status = "cancelled"
            phase4_outcome = raw_conc
        elif raw_conc in NON_SUCCESS_OUTCOMES:
            health_status = "failure"
            phase4_outcome = raw_conc
        else:
            raise ValueError(f"unsupported terminal conclusion {raw_conc!r} on run {run_id}")

        wf_name, pr_class, pool, verified_merge, gov_prereq_pr = _classify_workflow_and_pool(run)
        runner_class = _detect_runner_class(run, jobs)
        default_include_latency = (
            pool == "ordinary_pr"
            and pr_class in ("ordinary-code-pr", "docs-only", "cross-workspace-full-pr")
            and not bool(run.get("prior_attempt", False))
        )
        include_latency = bool(run.get("include_in_pr_latency", default_include_latency))

        qualifies_headline_ordinary_latency = (
            health_status == "success"
            and pr_class == "ordinary-code-pr"
            and runner_class == "ubuntu-24.04"
            and not gov_prereq_pr
            and not bool(run.get("prior_attempt", False))
        )
        if qualifies_headline_ordinary_latency and not include_latency:
            if run.get("latency_unqualified_reason") == "missing_verified_cache_evidence":
                unverified_cache_excluded_run_ids.append(run_id)

        cache_state = _detect_cache_state(
            run,
            jobs,
            require_explicit_for_latency=(include_latency and qualifies_headline_ordinary_latency),
            run_id=run_id,
        )
        created_s, started_s, completed_s, billed_minutes, gate_iso = _compute_billed_minutes_and_timestamps(
            run,
            jobs,
        )
        failure_signal = _infer_failure_signal(run, jobs, health_status)

        if gov_prereq_pr:
            counted_gov_prereq_keys.add(_extract_pr_identity_key(run, run_id))

        count_this_run_as_merged = False
        if (
            pr_class in ("ordinary-code-pr", "cross-workspace-full-pr")
            and verified_merge
            and health_status == "success"
        ):
            pr_identity = _extract_pr_identity_key(run, run_id)
            if pr_identity not in counted_merged_pr_keys:
                counted_merged_pr_keys.add(pr_identity)
                count_this_run_as_merged = True

        toml_lines.extend(
            [
                "[[runs]]",
                f"run_id = {_toml_quote_ascii(run_id)}",
                f"workflow = {_toml_quote_ascii(wf_name)}",
                f"pr_class = {_toml_quote_ascii(pr_class)}",
                f"runner_class = {_toml_quote_ascii(runner_class)}",
                f"cache_state = {_toml_quote_ascii(cache_state)}",
                f"created_at_epoch_s = {created_s}",
                f"run_started_at_epoch_s = {started_s}",
                f"completed_at_epoch_s = {completed_s}",
                f"billed_runner_minutes = {billed_minutes}",
                f"merged_code_pr = {'true' if count_this_run_as_merged else 'false'}",
                f"governance_prereq_pr = {'true' if gov_prereq_pr else 'false'}",
                f"status = {_toml_quote_ascii(health_status)}",
                f"failure_signal = {_toml_quote_ascii(failure_signal)}",
                "",
            ]
        )

        change_class = {
            "ordinary-code-pr": "ordinary_code_pr",
            "docs-only": "docs_only",
            "cross-workspace-full-pr": "cross_workspace_full_pr",
        }.get(pr_class, "ordinary_code_pr")

        p4_row: dict[str, Any] = {
            "attempt": int(run.get("run_attempt", run.get("attempt", 1))),
            "billed_minutes": float(billed_minutes),
            "cache_state": "warm_hit" if cache_state == "warm" else "cold_miss",
            "change_class": change_class,
            "completed_at": completed_s,
            "conclusion": phase4_outcome,
            "created_at": created_s,
            "include_in_pr_latency": include_latency,
            "pool": pool,
            "run_started_at": started_s,
            "runner_class": (
                "standard_ubuntu_24_04" if runner_class == "ubuntu-24.04" else "priority_larger"
            ),
        }
        if health_status == "success":
            p4_row["required_gate_completed_at"] = (
                parse_utc_timestamp(gate_iso) if gate_iso is not None else completed_s
            )
        normalized_phase4_inputs.append(p4_row)

    if not normalized_phase4_inputs:
        raise ValueError("raw_runs contains no executed non-skipped workflow runs")

    merged_ordinary_prs = len(counted_merged_pr_keys)
    governance_prereq_prs = len(counted_gov_prereq_keys)
    telemetry_report = normalize_github_actions_runs(
        normalized_phase4_inputs,
        merged_ordinary_code_prs=merged_ordinary_prs,
        window_label=window_label,
        min_samples=min_samples,
    )
    phase_eval = _apply_unverified_cache_block(
        evaluate_phase_exit_gates(
            telemetry_report,
            extra_governance_prereq_prs=governance_prereq_prs,
        ),
        unverified_cache_excluded_run_ids,
    )
    return {
        "governance_prereq_prs": governance_prereq_prs,
        "health_toml": "\n".join(toml_lines),
        "merged_ordinary_code_prs": merged_ordinary_prs,
        "phase_exit_evaluation": phase_eval,
        "run_count": len(normalized_phase4_inputs),
        "skipped_zero_job_run_ids": skipped_zero_job_run_ids,
        "telemetry_report": telemetry_report,
        "unverified_cache_excluded_run_ids": unverified_cache_excluded_run_ids,
    }


def _apply_unverified_cache_block(
    eval_doc: Mapping[str, Any],
    unverified_ids: Sequence[str],
) -> dict[str, Any]:
    out = dict(eval_doc)
    if not unverified_ids:
        return out
    reason = f"unverified_cache_evidence_excluded_runs ({len(unverified_ids)})"
    out["phase3_exit_passed"] = False
    out["phase4_exit_passed"] = False
    out["qualification_status"] = "unqualified (unverified_cache_evidence)"
    p3_reasons = list(out.get("phase3_blocking_reasons") or [])
    if reason not in p3_reasons:
        p3_reasons.append(reason)
    out["phase3_blocking_reasons"] = p3_reasons
    p4_reasons = list(out.get("phase4_blocking_reasons") or [])
    if reason not in p4_reasons:
        p4_reasons.append(reason)
    out["phase4_blocking_reasons"] = p4_reasons
    return out


_WORKSPACE_FANOUT_PREFIXES: tuple[str, ...] = (
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    ".cargo/",
    "docker/",
    "vendor/",
)
_CI_GOVERNANCE_ONLY_PREFIXES: tuple[str, ...] = (
    ".agents/",
    ".github/",
    "ci/",
    "doc/",
    "scripts/",
    "third_party/oasis7-ci/",
    "tools/oasis7-ci/",
)
_TOOL_CACHE_KEY_MARKERS: tuple[str, ...] = (
    "mold-archive-",
    "wasm-bindgen-cli-",
    "cargo-binstall-",
)
_MAX_SELECTION_ZIP_BYTES = 2 * 1024 * 1024


def extract_cache_hit_from_job_log(log_text: str) -> bool | None:
    """Extract verified boolean Rust/workspace cache-hit evidence from a GitHub Actions job log.

    Precedence:
    1. Structured `scripts/ci-workspace-cache.py restore` JSON report lines
       (`"mode": "restore"`, `"restored": bool`) are authoritative when present, preventing
       static tool caches (such as `mold-archive-*`) earlier in the job from masking a cold
       workspace cache miss.
    2. Keyed `Swatinem/rust-cache` (`v0-rust-*`) and non-tool `actions/cache` hit/miss lines.

    Returns `True` on verified cache hit, `False` on verified cache miss, or `None` when
    no Rust/workspace cache restore evidence is present.
    """
    if not isinstance(log_text, str) or not log_text.strip():
        return None
    restore_json_signals: list[bool] = []
    rust_cache_text_signals: list[bool] = []
    for raw_line in log_text.splitlines():
        clean = _ANSI_ESCAPE_RE.sub("", raw_line).strip()
        if not clean:
            continue
        brace_idx = clean.find("{")
        if brace_idx != -1 and clean.endswith("}") and '"mode"' in clean and '"restore"' in clean:
            try:
                payload = json.loads(clean[brace_idx:])
            except ValueError:
                payload = None
            if isinstance(payload, Mapping) and payload.get("mode") == "restore":
                if type(payload.get("restored")) is bool:
                    restore_json_signals.append(bool(payload["restored"]))
                    continue
        low = clean.lower()
        if any(tool_key in low for tool_key in _TOOL_CACHE_KEY_MARKERS):
            continue
        if (
            "cache hit for: v0-rust-" in low
            or "cache hit for restore-key: v0-rust-" in low
            or "cache restored from key:" in low
            or "cache hit occurred on the primary key" in low
        ):
            rust_cache_text_signals.append(True)
        elif (
            "cache not found for input keys" in low
            or "workspace cache unavailable; full build remains enabled:" in low
        ):
            rust_cache_text_signals.append(False)
    if restore_json_signals:
        return any(restore_json_signals)
    if rust_cache_text_signals:
        return any(rust_cache_text_signals)
    return None


def extract_selection_plan_from_zip_bytes(raw_zip: bytes) -> dict[str, Any] | None:
    """Safely extract `selection.json` from a `ci-selection-<run_id>-<attempt>` artifact ZIP."""
    if not isinstance(raw_zip, (bytes, bytearray)) or not raw_zip or len(raw_zip) > _MAX_SELECTION_ZIP_BYTES:
        return None
    try:
        with zipfile.ZipFile(io.BytesIO(raw_zip), mode="r") as zf:
            for info in zf.infolist():
                name = info.filename.strip("/")
                if Path(info.filename).name != "selection.json" or ".." in Path(info.filename).parts:
                    continue
                if (info.flag_bits & 0x1) != 0 or info.file_size > _MAX_SELECTION_ZIP_BYTES:
                    return None
                mode_hi = (info.external_attr >> 16) & 0o170000
                if mode_hi == 0o120000:
                    return None
                if name == "selection.json":
                    doc = json.loads(zf.read(info).decode("utf-8"))
                    return dict(doc) if isinstance(doc, Mapping) else None
    except (OSError, ValueError, zipfile.BadZipFile):
        return None
    return None


def _matches_prefix(path: str, prefixes: Sequence[str]) -> bool:
    return any(path == p.rstrip("/") or (p.endswith("/") and path.startswith(p)) for p in prefixes)


def classify_live_pr_change_class(
    run: Mapping[str, Any],
    *,
    changed_files: Sequence[str] = (),
) -> str:
    """Classify a `rust.yml` pull_request run into §9.2 `pr_class` without business crate literals."""
    title = str(run.get("displayTitle") or run.get("title") or "").strip()
    slice_type = parse_slice_from_subject(title)
    if slice_type == "CI-Release":
        return "engine-release"
    if slice_type == "Docs":
        return "docs-only"

    sel_scope = str(run.get("selection_scope") or "").strip().lower()
    if sel_scope == "docs-only":
        return "docs-only"
    if sel_scope in ("full", "explicit-full"):
        return "cross-workspace-full-pr"

    clean_files = [str(f).strip("/") for f in changed_files if str(f).strip("/")]
    if clean_files and all(
        f.startswith("doc/") or f.startswith(".agents/") or f.endswith(".md")
        for f in clean_files
    ):
        return "docs-only"

    if any(_matches_prefix(f, _WORKSPACE_FANOUT_PREFIXES) for f in clean_files):
        return "cross-workspace-full-pr"

    if clean_files and not any(f.startswith("crates/") for f in clean_files) and all(
        f.endswith(".md") or _matches_prefix(f, _CI_GOVERNANCE_ONLY_PREFIXES)
        for f in clean_files
    ):
        return "engine-release"

    return "ordinary-code-pr"


def enrich_actions_runs_with_pr_metadata(
    raw_runs: Sequence[Mapping[str, Any]],
    pr_records: Sequence[Mapping[str, Any]] = (),
    *,
    since_created_at: str | float | int | None = None,
    leave_unverified_cache_unqualified: bool = True,
) -> list[dict[str, Any]]:
    """Join raw GitHub Actions runs against PR metadata and optionally filter to post-cutover runs."""
    min_created_s: float | None = (
        parse_utc_timestamp(since_created_at, field_name="since_created_at")
        if since_created_at is not None
        else None
    )

    by_sha: dict[str, Mapping[str, Any]] = {}
    branch_candidates: dict[str, list[Mapping[str, Any]]] = {}
    by_num: dict[int, Mapping[str, Any]] = {}
    for pr in pr_records:
        if not isinstance(pr, Mapping):
            continue
        num = pr.get("number")
        if type(num) is int and num > 0:
            by_num[num] = pr
        sha = str(pr.get("headRefOid") or pr.get("head_sha") or "").strip()
        if sha:
            by_sha[sha] = pr
        branch = str(pr.get("headRefName") or pr.get("head_branch") or "").strip()
        if branch:
            branch_candidates.setdefault(branch, []).append(pr)

    by_unique_branch: dict[str, Mapping[str, Any]] = {}
    for branch, items in branch_candidates.items():
        nums = {item.get("number") for item in items}
        if len(nums) == 1:
            by_unique_branch[branch] = items[0]

    enriched: list[dict[str, Any]] = []
    for item in raw_runs:
        if not isinstance(item, Mapping):
            raise ValueError("each run in raw_runs must be a mapping")
        rec = dict(item)
        created_val = rec.get("createdAt") or rec.get("created_at") or rec.get("workflow_created_at")
        if min_created_s is not None:
            if not created_val:
                continue
            if parse_utc_timestamp(created_val, field_name="created_at") < min_created_s:
                continue

        wf_low = str(rec.get("workflow") or rec.get("workflowName") or rec.get("name") or "").lower()
        event_low = str(rec.get("event") or "").strip().lower()
        is_rust_pr = (
            "cache" not in wf_low
            and "image" not in wf_low
            and "full" not in wf_low
            and event_low == "pull_request"
        )

        jobs_seq = rec.get("jobs")
        job_maps: list[Mapping[str, Any]] = (
            [j for j in jobs_seq if isinstance(j, Mapping)]
            if isinstance(jobs_seq, Sequence) and not isinstance(jobs_seq, (str, bytes))
            else []
        )

        matched_pr: Mapping[str, Any] | None = None
        raw_num = rec.get("pr_number", rec.get("pull_request_number"))
        explicit_pr_num = (
            int(raw_num)
            if type(raw_num) is int and raw_num > 0
            else (int(raw_num.strip()) if isinstance(raw_num, str) and raw_num.strip().isdigit() else None)
        )
        r_sha = str(rec.get("headSha") or rec.get("head_sha") or "").strip()
        if explicit_pr_num is not None:
            if explicit_pr_num in by_num:
                matched_pr = by_num[explicit_pr_num]
            elif r_sha and r_sha in by_sha and by_sha[r_sha].get("number") == explicit_pr_num:
                matched_pr = by_sha[r_sha]
        else:
            if r_sha and r_sha in by_sha:
                matched_pr = by_sha[r_sha]
            if matched_pr is None:
                r_branch = str(
                    rec.get("headBranch") or rec.get("headRefName") or rec.get("head_branch") or ""
                ).strip()
                if r_branch and r_branch in by_unique_branch:
                    matched_pr = by_unique_branch[r_branch]

        changed_files: list[str] = []
        if matched_pr is not None:
            p_num = matched_pr.get("number")
            if type(p_num) is int and p_num > 0:
                rec.setdefault("pr_number", p_num)
            if not bool(rec.get("prior_attempt", False)):
                merged_at = matched_pr.get("mergedAt", matched_pr.get("merged_at"))
                if isinstance(merged_at, str) and merged_at.strip():
                    rec["mergedAt"] = merged_at
                    rec["merged"] = True
                elif matched_pr.get("merged") is True:
                    rec["merged"] = True
            p_title = str(matched_pr.get("title") or "").strip()
            if p_title:
                rec["displayTitle"] = p_title
            raw_files = matched_pr.get("files")
            if isinstance(raw_files, Sequence) and not isinstance(raw_files, (str, bytes)):
                for f_item in raw_files:
                    if isinstance(f_item, Mapping):
                        f_path = str(f_item.get("path") or f_item.get("filename") or "").strip()
                        if f_path:
                            changed_files.append(f_path)
                    elif isinstance(f_item, str) and f_item.strip():
                        changed_files.append(f_item.strip())
            if _runner_class_from_executed_jobs(job_maps) is None:
                raw_labels = matched_pr.get("labels")
                if isinstance(raw_labels, Sequence) and not isinstance(raw_labels, (str, bytes)):
                    for l_item in raw_labels:
                        l_name = (
                            str(l_item.get("name") or "")
                            if isinstance(l_item, Mapping)
                            else str(l_item)
                        )
                        if "priority" in l_name.lower():
                            rec.setdefault("runner_class", "priority-larger")

        if is_rust_pr and not rec.get("pr_class"):
            rec["pr_class"] = classify_live_pr_change_class(rec, changed_files=changed_files)

        if (
            leave_unverified_cache_unqualified
            and is_rust_pr
            and not bool(rec.get("prior_attempt", False))
            and str(rec.get("conclusion") or "").strip().lower() == "success"
            and rec.get("pr_class") == "ordinary-code-pr"
            and not _has_explicit_cache_evidence(rec, job_maps)
        ):
            rec["include_in_pr_latency"] = False
            rec["latency_unqualified_reason"] = "missing_verified_cache_evidence"

        enriched.append(rec)
    return enriched


def _is_cache_bearing_rust_job(job_name: str) -> bool:
    clean = job_name.strip()
    if not clean:
        return False
    low = clean.lower()
    if low in _NON_CACHE_RUST_JOBS or low.startswith("fleet-health"):
        return False
    return True


def _is_primary_ordinary_workspace_job(job_name: str) -> bool:
    low = job_name.strip().lower()
    return (
        "test-build-candidate" in low
        or "test-build-trusted" in low
        or "oasis7-required" in low
    )


def _derive_prior_attempt_conclusion(jobs: Sequence[Mapping[str, Any]]) -> str:
    conclusions = [
        str(j.get("conclusion") or "").strip().lower()
        for j in jobs
        if str(j.get("conclusion") or "").strip().lower() != "skipped"
    ]
    if any(c == "timed_out" for c in conclusions):
        return "timed_out"
    if any(c in ("failure", "startup_failure", "action_required") for c in conclusions):
        return "failure"
    if any(c == "cancelled" for c in conclusions):
        return "cancelled"
    return "superseded"


def fetch_github_actions_runs(
    gh_repo: str,
    *,
    rust_limit: int = 120,
    other_limit: int = 30,
    pr_limit: int = 200,
    since_created_at: str | float | int | None = None,
    gh_bin: str = "gh",
) -> list[dict[str, Any]]:
    """Fetch completed 4-pool GitHub Actions runs, all attempts, cache logs, and PR metadata via `gh`."""
    if not isinstance(gh_repo, str) or not _GH_REPO_RE.fullmatch(gh_repo):
        raise ValueError(f"gh_repo must match '<owner>/<repo>', got {gh_repo!r}")

    def _gh_json(*args: str) -> Any:
        out = subprocess.check_output([gh_bin, *args], text=True)
        return json.loads(out)

    def _gh_bytes_optional(*args: str) -> bytes | None:
        proc = subprocess.run([gh_bin, *args], check=False, capture_output=True)
        err_bytes = proc.stderr or b""
        if proc.returncode != 0 and args and args[0] == "api":
            if "--allow-escape-sequences" in args and b"unknown flag" in err_bytes.lower():
                stripped = [a for a in args if a != "--allow-escape-sequences"]
                proc = subprocess.run([gh_bin, *stripped], check=False, capture_output=True)
            elif "--allow-escape-sequences" not in args and b"--allow-escape-sequences" in err_bytes:
                proc = subprocess.run(
                    [gh_bin, "api", "--allow-escape-sequences", *args[1:]],
                    check=False,
                    capture_output=True,
                )
        if proc.returncode != 0 or not proc.stdout:
            return None
        return proc.stdout

    workflows = (
        ("rust.yml", max(1, int(rust_limit))),
        ("rust-full.yml", max(1, int(other_limit))),
        ("rust-cache.yml", max(1, int(other_limit))),
        ("ordinary-cache.yml", max(1, int(other_limit))),
        ("ci-base-images.yml", min(15, max(1, int(other_limit)))),
    )
    min_created_s: float | None = (
        parse_utc_timestamp(since_created_at, field_name="since_created_at")
        if since_created_at is not None
        else None
    )

    queued_runs: list[tuple[str, Mapping[str, Any]]] = []
    for wf_file, limit in workflows:
        per_page = min(100, limit)
        pages = (limit + per_page - 1) // per_page
        collected = 0
        for page in range(1, pages + 1):
            doc = _gh_json(
                "api",
                f"repos/{gh_repo}/actions/workflows/{wf_file}/runs?status=completed&per_page={per_page}&page={page}",
            )
            batch = doc.get("workflow_runs") if isinstance(doc, Mapping) else None
            if not isinstance(batch, Sequence) or not batch:
                break
            for r_obj in batch:
                if not isinstance(r_obj, Mapping):
                    continue
                c_iso = r_obj.get("created_at")
                if min_created_s is not None and c_iso:
                    if parse_utc_timestamp(c_iso, field_name="created_at") < min_created_s:
                        continue
                is_skipped_listing = str(r_obj.get("conclusion") or "").strip().lower() == "skipped"
                queued_runs.append((wf_file, r_obj))
                if not is_skipped_listing:
                    collected += 1
                    if collected >= limit:
                        break
            if collected >= limit:
                break

    if not queued_runs:
        return []

    raw_prs = _gh_json(
        "pr",
        "list",
        "-R",
        gh_repo,
        "--state",
        "all",
        "--limit",
        str(max(1, int(pr_limit))),
        "--json",
        "number,title,headRefOid,headRefName,mergedAt,files,labels",
    )
    pr_records: list[Mapping[str, Any]] = (
        [p for p in raw_prs if isinstance(p, Mapping)]
        if isinstance(raw_prs, Sequence) and not isinstance(raw_prs, (str, bytes))
        else []
    )

    def _normalize_jobs_payload(jobs_doc: Any) -> list[dict[str, Any]]:
        raw_jobs = jobs_doc.get("jobs") if isinstance(jobs_doc, Mapping) else ()
        norm_jobs: list[dict[str, Any]] = []
        if isinstance(raw_jobs, Sequence) and not isinstance(raw_jobs, (str, bytes)):
            for j in raw_jobs:
                if not isinstance(j, Mapping):
                    continue
                job_entry: dict[str, Any] = {
                    "name": j.get("name"),
                    "conclusion": j.get("conclusion"),
                    "startedAt": j.get("started_at"),
                    "completedAt": j.get("completed_at"),
                    "labels": j.get("labels") or [],
                    "steps": [
                        {"name": s.get("name"), "conclusion": s.get("conclusion")}
                        for s in (j.get("steps") or ())
                        if isinstance(s, Mapping)
                    ],
                }
                if type(j.get("id")) is int and j["id"] > 0:
                    job_entry["id"] = int(j["id"])
                norm_jobs.append(job_entry)
        return norm_jobs

    def _fetch_run_attempts(pair: tuple[str, Mapping[str, Any]]) -> list[dict[str, Any]]:
        wf_file, r_obj = pair
        run_id = int(r_obj["id"])
        latest_attempt = max(1, int(r_obj.get("run_attempt") or 1))
        event_name = str(r_obj.get("event") or "pull_request")
        is_rust_pr = wf_file == "rust.yml" and event_name == "pull_request"

        prs = r_obj.get("pull_requests")
        embed_pr = (
            int(prs[0]["number"])
            if isinstance(prs, Sequence) and prs and isinstance(prs[0], Mapping) and prs[0].get("number")
            else None
        )

        sel_scope: str | None = None
        if is_rust_pr and str(r_obj.get("conclusion") or "").strip().lower() != "skipped":
            art_raw = _gh_bytes_optional(
                "api",
                f"repos/{gh_repo}/actions/runs/{run_id}/artifacts?per_page=100",
            )
            if art_raw:
                try:
                    art_doc = json.loads(art_raw.decode("utf-8", errors="replace"))
                except ValueError:
                    art_doc = None
                artifacts = art_doc.get("artifacts") if isinstance(art_doc, Mapping) else ()
                target_name = f"ci-selection-{run_id}-{latest_attempt}"
                if isinstance(artifacts, Sequence):
                    for art in artifacts:
                        if (
                            isinstance(art, Mapping)
                            and art.get("name") == target_name
                            and not art.get("expired", False)
                            and type(art.get("id")) is int
                        ):
                            zip_bytes = _gh_bytes_optional(
                                "api",
                                f"repos/{gh_repo}/actions/artifacts/{int(art['id'])}/zip",
                            )
                            if zip_bytes:
                                plan_doc = extract_selection_plan_from_zip_bytes(zip_bytes)
                                if isinstance(plan_doc, Mapping) and isinstance(plan_doc.get("scope"), str):
                                    sel_scope = plan_doc["scope"]
                            break

        records: list[dict[str, Any]] = []
        for att in range(1, latest_attempt + 1):
            jobs_doc = _gh_json(
                "api",
                f"repos/{gh_repo}/actions/runs/{run_id}/attempts/{att}/jobs?per_page=100",
            )
            norm_jobs = _normalize_jobs_payload(jobs_doc)
            is_final = att == latest_attempt

            run_cache_hit: bool | None = None
            if is_final and is_rust_pr and str(r_obj.get("conclusion") or "").lower() == "success":
                candidate_jobs = [
                    jm
                    for jm in norm_jobs
                    if type(jm.get("id")) is int
                    and str(jm.get("conclusion") or "").strip().lower() != "skipped"
                    and _is_cache_bearing_rust_job(str(jm.get("name") or ""))
                ]
                primary_jobs = [
                    jm for jm in candidate_jobs if _is_primary_ordinary_workspace_job(str(jm.get("name") or ""))
                ]
                aux_jobs = [
                    jm for jm in candidate_jobs if not _is_primary_ordinary_workspace_job(str(jm.get("name") or ""))
                ]

                def _collect_tier_cache_hits(tier_jobs: Sequence[dict[str, Any]]) -> list[bool]:
                    hits: list[bool] = []
                    for jm in tier_jobs:
                        log_bytes = _gh_bytes_optional(
                            "api",
                            "--allow-escape-sequences",
                            f"repos/{gh_repo}/actions/jobs/{int(jm['id'])}/logs",
                        )
                        if not log_bytes:
                            continue
                        hit = extract_cache_hit_from_job_log(
                            log_bytes.decode("utf-8", errors="replace")
                        )
                        if hit is not None:
                            hits.append(hit)
                            if hit:
                                break
                    return hits

                primary_hits = _collect_tier_cache_hits(primary_jobs)
                if primary_hits:
                    run_cache_hit = any(primary_hits)
                else:
                    aux_hits = _collect_tier_cache_hits(aux_jobs)
                    if aux_hits:
                        run_cache_hit = any(aux_hits)

            if is_final:
                rec_id: int | str = run_id
                rec_conc = str(r_obj.get("conclusion") or "failure")
                started_iso = r_obj.get("run_started_at") or r_obj.get("created_at")
                updated_iso = r_obj.get("updated_at")
            else:
                rec_id = f"{run_id}-attempt-{att}"
                rec_conc = _derive_prior_attempt_conclusion(norm_jobs)
                j_starts = [str(j["startedAt"]) for j in norm_jobs if j.get("startedAt")]
                j_ends = [str(j["completedAt"]) for j in norm_jobs if j.get("completedAt")]
                started_iso = min(j_starts) if j_starts else r_obj.get("created_at")
                updated_iso = max(j_ends) if j_ends else started_iso

            rec: dict[str, Any] = {
                "databaseId": rec_id,
                "workflow": wf_file,
                "event": event_name,
                "displayTitle": r_obj.get("display_title") or r_obj.get("name") or wf_file,
                "conclusion": rec_conc,
                "createdAt": started_iso if not is_final else r_obj.get("created_at"),
                "startedAt": started_iso,
                "updatedAt": updated_iso,
                "run_attempt": att,
                "headSha": r_obj.get("head_sha"),
                "headBranch": r_obj.get("head_branch"),
                "jobs": norm_jobs,
            }
            if run_cache_hit is not None:
                rec["cache_hit"] = run_cache_hit
            if not is_final:
                rec["parent_run_id"] = run_id
                rec["prior_attempt"] = True
                rec["include_in_pr_latency"] = False
            if embed_pr is not None:
                rec["pr_number"] = embed_pr
            if sel_scope is not None:
                rec["selection_scope"] = sel_scope
            records.append(rec)
        return records

    with ThreadPoolExecutor(max_workers=6) as pool:
        hydrated_batches = list(pool.map(_fetch_run_attempts, queued_runs))
    hydrated: list[dict[str, Any]] = [rec for batch in hydrated_batches for rec in batch]

    known_nums = {int(p["number"]) for p in pr_records if type(p.get("number")) is int and p["number"] > 0}
    known_shas = {
        str(p.get("headRefOid") or p.get("head_sha") or "").strip()
        for p in pr_records
        if str(p.get("headRefOid") or p.get("head_sha") or "").strip()
    }

    def _hydrate_single_pr(pr_num: int) -> dict[str, Any] | None:
        raw_pr = _gh_bytes_optional("api", f"repos/{gh_repo}/pulls/{pr_num}")
        if not raw_pr:
            return None
        try:
            pr_obj = json.loads(raw_pr.decode("utf-8", errors="replace"))
        except ValueError:
            return None
        if not isinstance(pr_obj, Mapping):
            return None
        files_list: list[dict[str, str]] = []
        raw_files = _gh_bytes_optional("api", f"repos/{gh_repo}/pulls/{pr_num}/files?per_page=100")
        if raw_files:
            try:
                f_doc = json.loads(raw_files.decode("utf-8", errors="replace"))
            except ValueError:
                f_doc = ()
            if isinstance(f_doc, Sequence):
                for f_item in f_doc:
                    if isinstance(f_item, Mapping) and f_item.get("filename"):
                        files_list.append({"path": str(f_item["filename"])})
        head_obj = pr_obj.get("head") if isinstance(pr_obj.get("head"), Mapping) else {}
        return {
            "number": int(pr_obj.get("number") or pr_num),
            "title": pr_obj.get("title") or "",
            "headRefOid": head_obj.get("sha") or "",
            "headRefName": head_obj.get("ref") or "",
            "mergedAt": pr_obj.get("merged_at"),
            "files": files_list,
            "labels": pr_obj.get("labels") or [],
        }

    sha_to_pr_num: dict[str, int | None] = {}
    for rec in hydrated:
        if rec.get("workflow") != "rust.yml" or rec.get("event") != "pull_request":
            continue
        p_num = rec.get("pr_number")
        h_sha = str(rec.get("headSha") or "").strip()
        if type(p_num) is int and p_num > 0:
            if p_num not in known_nums:
                fetched_pr = _hydrate_single_pr(p_num)
                if fetched_pr is not None:
                    pr_records.append(fetched_pr)
                    known_nums.add(p_num)
                    if fetched_pr["headRefOid"]:
                        known_shas.add(str(fetched_pr["headRefOid"]))
        elif h_sha and _HEX40_RE.fullmatch(h_sha) and h_sha not in known_shas:
            if h_sha not in sha_to_pr_num:
                resolved_num: int | None = None
                assoc_raw = _gh_bytes_optional("api", f"repos/{gh_repo}/commits/{h_sha}/pulls")
                if assoc_raw:
                    try:
                        assoc_list = json.loads(assoc_raw.decode("utf-8", errors="replace"))
                    except ValueError:
                        assoc_list = ()
                    if isinstance(assoc_list, Sequence) and assoc_list and isinstance(assoc_list[0], Mapping):
                        cand_num = assoc_list[0].get("number")
                        if type(cand_num) is int and cand_num > 0:
                            resolved_num = int(cand_num)
                            if resolved_num not in known_nums:
                                fetched_pr = _hydrate_single_pr(resolved_num)
                                if fetched_pr is not None:
                                    pr_records.append(fetched_pr)
                                    known_nums.add(resolved_num)
                sha_to_pr_num[h_sha] = resolved_num
            cached_num = sha_to_pr_num.get(h_sha)
            if cached_num is not None:
                rec["pr_number"] = cached_num

    return enrich_actions_runs_with_pr_metadata(
        hydrated,
        pr_records,
        since_created_at=since_created_at,
        leave_unverified_cache_unqualified=True,
    )


def _copy_regular_tree_rejecting_symlinks(src: Path, dst: Path) -> None:
    if src.is_symlink():
        raise ValueError(f"refusing symlink in oasis7-ci source tree: {src}")
    if src.is_file():
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst, follow_symlinks=False)
        return
    if not src.is_dir():
        return
    for dirpath, dirnames, filenames in os.walk(src, followlinks=False):
        cur_src = Path(dirpath)
        rel_dir = cur_src.relative_to(src)
        cur_dst = dst / rel_dir
        cur_dst.mkdir(parents=True, exist_ok=True)
        for dname in dirnames:
            if (cur_src / dname).is_symlink():
                raise ValueError(f"refusing symlink directory in oasis7-ci source tree: {cur_src / dname}")
        for fname in filenames:
            f_src = cur_src / fname
            if f_src.is_symlink():
                raise ValueError(f"refusing symlink file in oasis7-ci source tree: {f_src}")
            shutil.copy2(f_src, cur_dst / fname, follow_symlinks=False)


def _editable_source_digest(base_root: Path, rel_parts: Sequence[str] = ()) -> str | None:
    if base_root.is_symlink():
        raise ValueError(f"refusing symlink in oasis7-ci source path: {base_root}")
    if not base_root.exists():
        return None
    if not stat.S_ISDIR(base_root.lstat().st_mode):
        raise ValueError(f"expected directory in oasis7-ci source path: {base_root}")

    cur = base_root
    for part in rel_parts:
        nxt = cur / part
        if nxt.is_symlink():
            raise ValueError(f"refusing symlink in oasis7-ci source path: {nxt}")
        if not nxt.exists():
            return None
        if not stat.S_ISDIR(nxt.lstat().st_mode):
            raise ValueError(f"expected directory in oasis7-ci source path: {nxt}")
        cur = nxt

    src_root = cur
    for dirpath, dirnames, filenames in os.walk(src_root, topdown=True, followlinks=False):
        cur_dir = Path(dirpath)
        for dname in dirnames:
            dpath = cur_dir / dname
            if dpath.is_symlink() or not stat.S_ISDIR(dpath.lstat().st_mode):
                raise ValueError(f"refusing symlink directory in oasis7-ci source tree: {dpath}")
        if cur_dir == src_root:
            dirnames[:] = sorted(
                d for d in dirnames if d not in ("target", "vendor", ".cargo", ".git")
            )
        else:
            dirnames.sort()
        for fname in sorted(filenames):
            fpath = cur_dir / fname
            if fpath.is_symlink() or not stat.S_ISREG(fpath.lstat().st_mode):
                raise ValueError(f"refusing symlink or special file in oasis7-ci source tree: {fpath}")

    for req in ("Cargo.toml", "Cargo.lock"):
        rpath = src_root / req
        if not rpath.exists() or rpath.is_symlink() or not stat.S_ISREG(rpath.lstat().st_mode):
            raise ValueError(f"missing or invalid {req} in oasis7-ci source tree: {src_root}")
    s_src = src_root / "src"
    if not s_src.exists() or s_src.is_symlink() or not stat.S_ISDIR(s_src.lstat().st_mode):
        raise ValueError(f"missing or invalid src/ directory in oasis7-ci source tree: {src_root}")

    h = hashlib.sha256()
    top_files = ["Cargo.toml", "Cargo.lock"]
    if (src_root / "build.rs").exists():
        top_files.append("build.rs")
    for rel in top_files:
        h.update(rel.encode("utf-8") + b"\0" + (src_root / rel).read_bytes() + b"\0")
    src_rel_files: list[str] = []
    for dirpath, dirnames, filenames in os.walk(s_src, topdown=True, followlinks=False):
        dirnames.sort()
        cur_dir = Path(dirpath)
        for fname in sorted(filenames):
            src_rel_files.append((cur_dir / fname).relative_to(src_root).as_posix())
    for rel in sorted(src_rel_files):
        h.update(rel.encode("utf-8") + b"\0" + (src_root / rel).read_bytes() + b"\0")
    return h.hexdigest()


def _ensure_private_cache_dir(raw_dir: Path) -> Path:
    for candidate in (raw_dir, *raw_dir.parents):
        if candidate.is_symlink():
            raise ValueError(f"refusing symlink in oasis7-ci cache root: {candidate}")
    raw_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
    if raw_dir.is_symlink():
        raise ValueError(f"refusing symlink in oasis7-ci cache root: {raw_dir}")
    st = raw_dir.lstat()
    if not stat.S_ISDIR(st.st_mode):
        raise ValueError(f"oasis7-ci cache root must be a regular directory: {raw_dir}")
    if hasattr(os, "geteuid") and st.st_uid != os.geteuid():
        raise ValueError(
            f"oasis7-ci cache root {raw_dir} owned by uid {st.st_uid}, expected current uid {os.geteuid()}"
        )
    if (st.st_mode & 0o022) != 0:
        os.chmod(raw_dir, 0o700)
        st = raw_dir.lstat()
        if (st.st_mode & 0o022) != 0:
            raise ValueError(f"oasis7-ci cache root must not be group/world-writable: {raw_dir}")
    return raw_dir


def _resolve_oasis7_ci_binary(
    repo_root: Path,
    temp_dir: Path,
    *,
    cache_root: Path | None = None,
    max_bootstrap_seconds: float = 30.0,
) -> Path:
    bundle_dir = repo_root / "third_party" / "oasis7-ci"
    src_root = repo_root / "tools" / "oasis7-ci"
    src_digest = _editable_source_digest(repo_root, ("tools", "oasis7-ci"))
    bundle_digest = _editable_source_digest(repo_root, ("third_party", "oasis7-ci"))

    eff_cache = _ensure_private_cache_dir(
        Path(cache_root) if cache_root is not None else _default_cache_root()
    )
    if (
        bundle_digest is not None
        and not (bundle_dir / "RELEASE_MANIFEST.json").is_symlink()
        and (bundle_dir / "RELEASE_MANIFEST.json").is_file()
        and not (bundle_dir / ".cargo").is_symlink()
        and not (bundle_dir / ".cargo" / "config.toml").is_symlink()
        and (bundle_dir / ".cargo" / "config.toml").is_file()
        and (src_digest is None or src_digest == bundle_digest)
    ):
        return resolve_or_bootstrap_binary(
            bundle_dir=bundle_dir,
            cache_root=eff_cache,
            prebuilt_bin_dir=Path("/opt/oasis7-ci"),
            max_bootstrap_seconds=max_bootstrap_seconds,
            verify_manifest_bin_sha=True,
        ).binary_path

    if src_digest is None:
        raise ValueError(
            f"missing both valid frozen third_party/oasis7-ci bundle and editable tools/oasis7-ci under {repo_root}"
        )

    staged_parent = _ensure_private_cache_dir(eff_cache / "staged-bundles")
    staged_bundle = staged_parent / f"bundle-{src_digest}"
    if staged_bundle.is_symlink():
        raise ValueError(f"refusing symlink staged bundle directory: {staged_bundle}")

    if not staged_bundle.exists():
        clean_src = temp_dir / "clean-source"
        clean_src.mkdir(mode=0o700, parents=True, exist_ok=True)
        stage_items = ["Cargo.toml", "Cargo.lock", "src"]
        if (src_root / "build.rs").exists():
            stage_items.append("build.rs")
        for item in stage_items:
            _copy_regular_tree_rejecting_symlinks(src_root / item, clean_src / item)
        ci_ver = str(
            tomllib.loads((src_root / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
        )
        tmp_stage = staged_parent / f".tmp-{os.getpid()}-{os.urandom(8).hex()}"
        try:
            package_frozen_rust_bundle(
                source_dir=clean_src,
                output_bundle_dir=tmp_stage,
                ci_version=ci_ver,
                measure_host_binary=True,
                overwrite=True,
            )
            verify_frozen_rust_bundle(tmp_stage)
            if not staged_bundle.exists() and not staged_bundle.is_symlink():
                os.replace(tmp_stage, staged_bundle)
        finally:
            if tmp_stage.exists() or tmp_stage.is_symlink():
                shutil.rmtree(tmp_stage, ignore_errors=True)

    verify_frozen_rust_bundle(staged_bundle)
    if _editable_source_digest(staged_bundle) != src_digest:
        raise ValueError(
            f"cached staged bundle digest mismatch for {staged_bundle} (expected {src_digest})"
        )
    return resolve_or_bootstrap_binary(
        bundle_dir=staged_bundle,
        cache_root=eff_cache,
        prebuilt_bin_dir=Path("/nonexistent-oasis7-ci"),
        max_bootstrap_seconds=max_bootstrap_seconds,
        verify_manifest_bin_sha=True,
    ).binary_path


def run_live_health_bridge(
    repo_root: Path | str,
    raw_runs: Sequence[Mapping[str, Any]],
    *,
    window_label: str = "live-actions-window",
    min_samples: int = DEFAULT_MIN_SAMPLES,
    binary_path: Path | None = None,
    cache_root: Path | None = None,
    max_bootstrap_seconds: float = 30.0,
    baseline_report: Mapping[str, Any] | None = None,
    advisory_audit: Mapping[str, Any] | None = None,
    extra_governance_prereq_prs: int = 0,
) -> dict[str, Any]:
    """Convert raw Actions runs and execute `oasis7-ci health --input <toml> --json`."""
    root = Path(repo_root)
    if root.is_symlink():
        raise ValueError(f"repo_root must not be a symlink: {root}")
    root = root.resolve()

    converted = convert_actions_runs_to_health_and_phase4(
        raw_runs,
        window_label=window_label,
        min_samples=min_samples,
    )
    unverified_ids = list(converted["unverified_cache_excluded_run_ids"])
    total_gov_prereq_prs = int(converted["governance_prereq_prs"]) + int(extra_governance_prereq_prs)
    readiness = _apply_unverified_cache_block(
        evaluate_phase_exit_gates(
            converted["telemetry_report"],
            baseline_report=baseline_report,
            advisory_audit=advisory_audit,
            extra_governance_prereq_prs=total_gov_prereq_prs,
        ),
        unverified_ids,
    )
    with tempfile.TemporaryDirectory(prefix="oasis7-ci-live-health-") as tmp_str:
        tmp_dir = Path(tmp_str)
        bin_exe = (
            binary_path
            if binary_path is not None
            else _resolve_oasis7_ci_binary(
                root,
                tmp_dir,
                cache_root=cache_root,
                max_bootstrap_seconds=max_bootstrap_seconds,
            )
        )
        toml_path = tmp_dir / "runs_telemetry.toml"
        toml_path.write_text(converted["health_toml"], encoding="utf-8")
        proc = subprocess.run(
            [str(bin_exe), "health", "--input", str(toml_path), "--json"],
            cwd=str(root),
            check=False,
            capture_output=True,
            text=True,
        )
        if proc.returncode != 0:
            raise RuntimeError(
                f"oasis7-ci health failed (rc={proc.returncode}): {proc.stderr or proc.stdout}"
            )
        rust_health = json.loads(proc.stdout)

    if unverified_ids and isinstance(rust_health, dict):
        rust_health["phase3b_exit_target_met"] = False
        rust_health["phase4_ready"] = False
        if isinstance(rust_health.get("latency"), dict):
            rust_health["latency"]["qualification_status"] = "unqualified (unverified_cache_evidence)"
        reasons = list(rust_health.get("phase4_blocking_reasons") or [])
        reason_msg = f"unverified_cache_evidence_excluded_runs ({len(unverified_ids)})"
        if reason_msg not in reasons:
            reasons.append(reason_msg)
        rust_health["phase4_blocking_reasons"] = reasons

    result: dict[str, Any] = {
        "schema_version": 1,
        "window_label": window_label,
        "run_count": converted["run_count"],
        "skipped_zero_job_run_ids": list(converted["skipped_zero_job_run_ids"]),
        "merged_ordinary_code_prs": converted["merged_ordinary_code_prs"],
        "unverified_cache_excluded_run_ids": unverified_ids,
        "oasis7_ci_health": rust_health,
        "telemetry_report": converted["telemetry_report"],
        "phase_exit_evaluation": readiness,
    }
    if advisory_audit is not None:
        result["advisory_control_plane_audit"] = dict(advisory_audit)
    return result


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", type=Path, default=Path.cwd())
    src_group = parser.add_mutually_exclusive_group(required=True)
    src_group.add_argument(
        "--runs-json",
        type=Path,
        default=None,
        help="Path to JSON array (or {'runs': [...]}) of GitHub Actions workflow runs.",
    )
    src_group.add_argument(
        "--fetch-repo",
        type=str,
        default=None,
        help="Fetch live completed 4-pool GitHub Actions runs & PR metadata from '<owner>/<repo>' via gh CLI.",
    )
    parser.add_argument(
        "--pr-metadata-json",
        type=Path,
        default=None,
        help="Optional PR list JSON to join with --runs-json for PR numbers, merge evidence, and file scope.",
    )
    parser.add_argument(
        "--since-created-at",
        type=str,
        default=None,
        help="Optional ISO-8601 UTC lower bound (e.g. post-Phase-3 cutover timestamp) for included runs.",
    )
    parser.add_argument("--rust-limit", type=int, default=120)
    parser.add_argument("--other-limit", type=int, default=30)
    parser.add_argument("--pr-limit", type=int, default=200)
    parser.add_argument("--save-fetched-runs", type=Path, default=None)
    parser.add_argument("--baseline-report", type=Path, default=None)
    parser.add_argument("--advisory-audit-count", type=int, default=None)
    parser.add_argument("--window-label", type=str, default="live-actions-window")
    parser.add_argument("--min-samples", type=int, default=DEFAULT_MIN_SAMPLES)
    parser.add_argument("--max-bootstrap-seconds", type=float, default=30.0)
    parser.add_argument("--binary-path", type=Path, default=None)
    parser.add_argument("--output", type=Path, default=None)
    args = parser.parse_args(list(argv) if argv is not None else None)

    if args.fetch_repo is not None:
        runs_seq: Sequence[Mapping[str, Any]] = fetch_github_actions_runs(
            args.fetch_repo,
            rust_limit=args.rust_limit,
            other_limit=args.other_limit,
            pr_limit=args.pr_limit,
            since_created_at=args.since_created_at,
        )
        if args.save_fetched_runs is not None:
            args.save_fetched_runs.parent.mkdir(parents=True, exist_ok=True)
            args.save_fetched_runs.write_text(
                json.dumps({"runs": list(runs_seq)}, indent=2) + "\n",
                encoding="utf-8",
            )
    else:
        assert args.runs_json is not None
        raw_doc = json.loads(args.runs_json.read_text(encoding="utf-8"))
        loaded = raw_doc.get("runs") if isinstance(raw_doc, Mapping) else raw_doc
        if not isinstance(loaded, Sequence) or isinstance(loaded, (str, bytes)):
            raise SystemExit("--runs-json must contain a JSON list or {'runs': [...]}")
        runs_seq = loaded
        if args.pr_metadata_json is not None or args.since_created_at is not None:
            pr_docs = (
                json.loads(args.pr_metadata_json.read_text(encoding="utf-8"))
                if args.pr_metadata_json is not None
                else ()
            )
            runs_seq = enrich_actions_runs_with_pr_metadata(
                runs_seq,
                pr_docs if isinstance(pr_docs, Sequence) and not isinstance(pr_docs, (str, bytes)) else (),
                since_created_at=args.since_created_at,
                leave_unverified_cache_unqualified=True,
            )

    baseline_doc = (
        json.loads(args.baseline_report.read_text(encoding="utf-8"))
        if args.baseline_report is not None
        else None
    )
    advisory_doc = (
        audit_control_plane_lock_history(args.repo_root, count=args.advisory_audit_count)
        if args.advisory_audit_count is not None
        else None
    )

    report = run_live_health_bridge(
        args.repo_root,
        runs_seq,
        window_label=args.window_label,
        min_samples=args.min_samples,
        binary_path=args.binary_path,
        max_bootstrap_seconds=args.max_bootstrap_seconds,
        baseline_report=baseline_doc,
        advisory_audit=advisory_doc,
    )
    encoded = json.dumps(report, sort_keys=True, indent=2) + "\n"
    if args.output is not None:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(encoded, encoding="utf-8")
    else:
        sys.stdout.write(encoded)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
