#!/usr/bin/env python3
"""Live GitHub Actions workflow/job telemetry collector and `oasis7-ci health` bridge.

Converts GitHub Actions workflow run and job records (`rust.yml`, `rust-full.yml`,
`rust-cache.yml`, `ci-base-images.yml`) into:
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
import json
import math
from pathlib import Path
import subprocess
import sys
import tempfile
from typing import Any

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
    package_frozen_rust_bundle,
    resolve_or_bootstrap_binary,
)

_TERMINAL_GATE_JOBS = frozenset({"required-gate", "explicit-full-gate"})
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


def _detect_runner_class(run: Mapping[str, Any], jobs: Sequence[Mapping[str, Any]]) -> str:
    explicit = str(run.get("runner_class") or run.get("runner_label") or "").strip()
    if explicit in (
        "priority-larger",
        "priority_larger",
        "ubuntu-24.04-larger",
        "larger-runner",
        "oasis7-priority-linux",
    ):
        return "priority-larger"
    for job in jobs:
        labels = job.get("labels") or job.get("runs_on") or ()
        if isinstance(labels, str):
            labels = (labels,)
        if isinstance(labels, Sequence):
            for lbl in labels:
                if "priority" in str(lbl).lower() or "larger" in str(lbl).lower():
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
        if not isinstance(steps, Sequence):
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
        if isinstance(steps, Sequence):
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
        include_latency = bool(
            run.get(
                "include_in_pr_latency",
                pool == "ordinary_pr"
                and pr_class in ("ordinary-code-pr", "docs-only", "cross-workspace-full-pr"),
            )
        )
        runner_class = _detect_runner_class(run, jobs)
        cache_state = _detect_cache_state(
            run,
            jobs,
            require_explicit_for_latency=include_latency,
            run_id=run_id,
        )
        created_s, started_s, completed_s, billed_minutes, gate_iso = _compute_billed_minutes_and_timestamps(
            run,
            jobs,
        )
        failure_signal = _infer_failure_signal(run, jobs, health_status)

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

    merged_ordinary_prs = len(counted_merged_pr_keys)
    telemetry_report = normalize_github_actions_runs(
        normalized_phase4_inputs,
        merged_ordinary_code_prs=merged_ordinary_prs,
        window_label=window_label,
        min_samples=min_samples,
    )
    return {
        "health_toml": "\n".join(toml_lines),
        "merged_ordinary_code_prs": merged_ordinary_prs,
        "phase_exit_evaluation": evaluate_phase_exit_gates(telemetry_report),
        "run_count": len(raw_runs),
        "telemetry_report": telemetry_report,
    }


_CONTROL_PLANE_FULL_PREFIXES: tuple[str, ...] = (
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    ".cargo/",
    ".github/",
    "ci/",
    "docker/",
    "scripts/",
    "third_party/",
    "vendor/",
)


def infer_cache_state_from_live_jobs(jobs: Sequence[Mapping[str, Any]]) -> str:
    """Infer warm vs cold cache state from live GitHub REST API job/step records."""
    for job in jobs:
        if not isinstance(job, Mapping):
            continue
        j_conc = str(job.get("conclusion") or "").strip().lower()
        if j_conc == "skipped":
            continue
        j_name = str(job.get("name") or "")
        if "test-build-trusted" in j_name and j_conc == "success":
            return "warm"
        steps = job.get("steps")
        if not isinstance(steps, Sequence):
            continue
        for step in steps:
            if not isinstance(step, Mapping):
                continue
            s_name = str(step.get("name") or "")
            s_conc = str(step.get("conclusion") or "").strip().lower()
            if s_conc != "success":
                continue
            if (
                "Restore compatible inline ordinary workspace cache" in s_name
                or "rust-cache" in s_name.lower()
                or "Unpack exact ordinary consumption closure" in s_name
            ):
                return "warm"
    return "cold"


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

    clean_files = [str(f).strip("/") for f in changed_files if str(f).strip("/")]
    if clean_files and all(
        f.startswith("doc/") or f.startswith(".agents/") or f.endswith(".md")
        for f in clean_files
    ):
        return "docs-only"

    jobs_raw = run.get("jobs")
    jobs: Sequence[Mapping[str, Any]] = (
        [j for j in jobs_raw if isinstance(j, Mapping)]
        if isinstance(jobs_raw, Sequence) and not isinstance(jobs_raw, (str, bytes))
        else ()
    )
    rust_baseline_skipped = False
    artifact_builder_executed = False
    for job in jobs:
        j_name = str(job.get("name") or "")
        j_conc = str(job.get("conclusion") or "").strip().lower()
        if j_name == "rust-baseline" and j_conc == "skipped":
            rust_baseline_skipped = True
        if "test-build-candidate /" in j_name and j_name.endswith("test-build-candidate"):
            if j_conc not in ("", "skipped"):
                artifact_builder_executed = True

    if rust_baseline_skipped and not artifact_builder_executed and not clean_files:
        return "docs-only"
    if artifact_builder_executed:
        return "cross-workspace-full-pr"
    if any(
        f == p.rstrip("/") or (p.endswith("/") and f.startswith(p))
        for f in clean_files
        for p in _CONTROL_PLANE_FULL_PREFIXES
    ):
        return "cross-workspace-full-pr"
    return "ordinary-code-pr"


def enrich_actions_runs_with_pr_metadata(
    raw_runs: Sequence[Mapping[str, Any]],
    pr_records: Sequence[Mapping[str, Any]] = (),
    *,
    since_created_at: str | float | int | None = None,
    infer_step_cache_evidence: bool = False,
) -> list[dict[str, Any]]:
    """Join raw GitHub Actions runs against PR metadata and optionally filter to post-cutover runs."""
    min_created_s: float | None = (
        parse_utc_timestamp(since_created_at, field_name="since_created_at")
        if since_created_at is not None
        else None
    )

    by_sha: dict[str, Mapping[str, Any]] = {}
    by_branch: dict[str, Mapping[str, Any]] = {}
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
            by_branch.setdefault(branch, pr)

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
        is_rust_pr = ("cache" not in wf_low and "image" not in wf_low and "full" not in wf_low and event_low == "pull_request")

        matched_pr: Mapping[str, Any] | None = None
        raw_num = rec.get("pr_number", rec.get("pull_request_number"))
        if type(raw_num) is int and raw_num in by_num:
            matched_pr = by_num[raw_num]
        if matched_pr is None:
            r_sha = str(rec.get("headSha") or rec.get("head_sha") or "").strip()
            if r_sha and r_sha in by_sha:
                matched_pr = by_sha[r_sha]
        if matched_pr is None:
            r_branch = str(rec.get("headBranch") or rec.get("headRefName") or rec.get("head_branch") or "").strip()
            if r_branch and r_branch in by_branch:
                matched_pr = by_branch[r_branch]

        changed_files: list[str] = []
        if matched_pr is not None:
            p_num = matched_pr.get("number")
            if type(p_num) is int and p_num > 0:
                rec.setdefault("pr_number", p_num)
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

        if infer_step_cache_evidence and not rec.get("cache_state"):
            has_explicit = _parse_restore_evidence_flag(rec) is not None
            jobs_seq = rec.get("jobs")
            if not has_explicit and isinstance(jobs_seq, Sequence) and not isinstance(jobs_seq, (str, bytes)):
                job_maps = [j for j in jobs_seq if isinstance(j, Mapping)]
                for jm in job_maps:
                    if _parse_restore_evidence_flag(jm) is not None:
                        has_explicit = True
                        break
                    for st in (jm.get("steps") or ()):
                        if isinstance(st, Mapping) and _parse_restore_evidence_flag(st) is not None:
                            has_explicit = True
                            break
                if not has_explicit:
                    rec["cache_state"] = infer_cache_state_from_live_jobs(job_maps)

        enriched.append(rec)
    return enriched


def fetch_github_actions_runs(
    gh_repo: str,
    *,
    rust_limit: int = 120,
    other_limit: int = 30,
    pr_limit: int = 200,
    since_created_at: str | float | int | None = None,
    gh_bin: str = "gh",
) -> list[dict[str, Any]]:
    """Fetch completed 4-pool GitHub Actions runs, attempt jobs, and PR metadata via `gh` CLI."""
    if not gh_repo or "/" not in gh_repo:
        raise ValueError(f"gh_repo must be '<owner>/<repo>', got {gh_repo!r}")

    def _gh_json(*args: str) -> Any:
        out = subprocess.check_output([gh_bin, *args], text=True)
        return json.loads(out)

    workflows = (
        ("rust.yml", max(1, int(rust_limit))),
        ("rust-full.yml", max(1, int(other_limit))),
        ("rust-cache.yml", max(1, int(other_limit))),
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
                queued_runs.append((wf_file, r_obj))
                collected += 1
                if collected >= limit:
                    break
            if collected >= limit:
                break

    if not queued_runs:
        return []

    pr_records = _gh_json(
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
    if not isinstance(pr_records, Sequence):
        pr_records = ()

    def _fetch_jobs(pair: tuple[str, Mapping[str, Any]]) -> dict[str, Any]:
        wf_file, r_obj = pair
        run_id = int(r_obj["id"])
        attempt = int(r_obj.get("run_attempt") or 1)
        jobs_doc = _gh_json(
            "api",
            f"repos/{gh_repo}/actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100",
        )
        raw_jobs = jobs_doc.get("jobs") if isinstance(jobs_doc, Mapping) else ()
        norm_jobs = []
        if isinstance(raw_jobs, Sequence):
            for j in raw_jobs:
                if not isinstance(j, Mapping):
                    continue
                norm_jobs.append(
                    {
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
                )
        prs = r_obj.get("pull_requests")
        embed_pr = (
            int(prs[0]["number"])
            if isinstance(prs, Sequence) and prs and isinstance(prs[0], Mapping) and prs[0].get("number")
            else None
        )
        rec: dict[str, Any] = {
            "databaseId": run_id,
            "workflow": wf_file,
            "event": r_obj.get("event") or "pull_request",
            "displayTitle": r_obj.get("display_title") or r_obj.get("name") or wf_file,
            "conclusion": r_obj.get("conclusion") or "failure",
            "createdAt": r_obj.get("created_at"),
            "startedAt": r_obj.get("run_started_at") or r_obj.get("created_at"),
            "updatedAt": r_obj.get("updated_at"),
            "run_attempt": attempt,
            "headSha": r_obj.get("head_sha"),
            "headBranch": r_obj.get("head_branch"),
            "jobs": norm_jobs,
        }
        if embed_pr is not None:
            rec["pr_number"] = embed_pr
        return rec

    with ThreadPoolExecutor(max_workers=6) as pool:
        hydrated = list(pool.map(_fetch_jobs, queued_runs))

    return enrich_actions_runs_with_pr_metadata(
        hydrated,
        pr_records,
        since_created_at=since_created_at,
        infer_step_cache_evidence=True,
    )


def _resolve_oasis7_ci_binary(
    repo_root: Path,
    temp_dir: Path,
    *,
    cache_root: Path | None = None,
    max_bootstrap_seconds: float = 30.0,
) -> Path:
    eff_cache = cache_root or (Path(tempfile.gettempdir()) / "oasis7-ci-live-health-cache")
    bundle_dir = repo_root / "third_party" / "oasis7-ci"
    if (bundle_dir / "RELEASE_MANIFEST.json").is_file() and (
        bundle_dir / ".cargo" / "config.toml"
    ).is_file():
        return resolve_or_bootstrap_binary(
            bundle_dir=bundle_dir,
            cache_root=eff_cache,
            prebuilt_bin_dir=Path("/opt/oasis7-ci"),
            max_bootstrap_seconds=max_bootstrap_seconds,
        ).binary_path
    staged_bundle = temp_dir / "staged-bundle"
    clean_src = temp_dir / "clean-source"
    clean_src.mkdir(parents=True, exist_ok=True)
    src_root = repo_root / "tools" / "oasis7-ci"
    for item in ("Cargo.toml", "Cargo.lock", "src"):
        src_item = src_root / item
        dst_item = clean_src / item
        if src_item.is_dir():
            subprocess.run(["cp", "-R", str(src_item), str(dst_item)], check=True)
        elif src_item.is_file():
            dst_item.write_bytes(src_item.read_bytes())
    doc = json.loads((bundle_dir / "RELEASE_MANIFEST.json").read_text(encoding="utf-8"))
    package_frozen_rust_bundle(
        source_dir=clean_src,
        output_bundle_dir=staged_bundle,
        ci_version=str(doc.get("ci_version") or "0.1.1"),
    )
    return resolve_or_bootstrap_binary(
        bundle_dir=staged_bundle,
        cache_root=eff_cache,
        prebuilt_bin_dir=Path("/nonexistent-oasis7-ci"),
        max_bootstrap_seconds=max_bootstrap_seconds,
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
    readiness = evaluate_phase_exit_gates(
        converted["telemetry_report"],
        baseline_report=baseline_report,
        advisory_audit=advisory_audit,
        extra_governance_prereq_prs=extra_governance_prereq_prs,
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

    result: dict[str, Any] = {
        "schema_version": 1,
        "window_label": window_label,
        "run_count": converted["run_count"],
        "merged_ordinary_code_prs": converted["merged_ordinary_code_prs"],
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
                pr_docs if isinstance(pr_docs, Sequence) else (),
                since_created_at=args.since_created_at,
                infer_step_cache_evidence=(args.pr_metadata_json is not None),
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
