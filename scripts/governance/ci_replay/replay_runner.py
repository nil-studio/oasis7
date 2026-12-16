#!/usr/bin/env python3
"""Language-neutral dual-corpus CI replay runner (extract-rolling, frozen-baseline, compare).

Strictly uses Python 3.12 stdlib only and remains free of hardcoded repository business
crate names or business filenames. Supports standalone frozen semantic obligation snapshot
reconciliation without requiring `scripts/plan-rust-required-scope.py` on disk.
"""

from __future__ import annotations

import argparse
from collections.abc import Mapping, Sequence
import json
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import time
from typing import Any

if __package__ in (None, ""):
    _GOV_DIR = Path(__file__).resolve().parents[1]
    if str(_GOV_DIR) not in sys.path:
        sys.path.insert(0, str(_GOV_DIR))
    from ci_replay.normalizer import (  # type: ignore[import-not-found]
        normalize_replay_output,
        normalize_v0_planner_output,
    )
    from ci_replay.obligation_auditor import (  # type: ignore[import-not-found]
        audit_corpus,
        audit_sample,
    )
else:
    from .normalizer import normalize_replay_output, normalize_v0_planner_output
    from .obligation_auditor import audit_corpus, audit_sample

ROLLING_CORPUS_SCHEMA_VERSION = 1
REPLAY_INPUT_SCHEMA_VERSION = 1
FROZEN_BASELINE_SCHEMA_VERSION = 1
FROZEN_SEMANTIC_BASELINE_PATH = Path(__file__).resolve().with_name("curated_corpus.json")
_GIT_SHA_FIELDS = ("base_sha", "head_sha")


def _run_git(repo_root: Path, *args: str) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(
        ["git", "-C", str(repo_root), *args],
        capture_output=True,
        check=False,
    )


def _changed_paths_from_git(repo_root: Path, base_sha: str, head_sha: str) -> tuple[list[str], str | None]:
    for ref in (base_sha, head_sha):
        check = _run_git(repo_root, "cat-file", "-e", f"{ref}^{{tree}}")
        if check.returncode != 0:
            return [], f"missing git tree object for {ref}"
    diff = _run_git(
        repo_root,
        "-c",
        "core.quotePath=false",
        "diff",
        "--name-status",
        "--find-renames",
        "-z",
        base_sha,
        head_sha,
    )
    if diff.returncode != 0:
        err = diff.stderr.decode("utf-8", errors="replace").strip()
        return [], f"git diff failed for {base_sha}..{head_sha}: {err or 'unknown error'}"
    records = diff.stdout.split(b"\0")
    if not records or records[-1] != b"":
        return [], f"incomplete git diff output for {base_sha}..{head_sha}"
    records.pop()
    paths: list[str] = []
    while records:
        status = records.pop(0).decode("ascii", errors="replace")
        count = 2 if status.startswith(("R", "C")) else 1
        if len(records) < count:
            return [], f"malformed rename/copy diff record for {base_sha}..{head_sha}"
        for _ in range(count):
            paths.append(records.pop(0).decode("utf-8", errors="surrogateescape"))
    deduped = list(dict.fromkeys(p for p in paths if p))
    if not deduped:
        return [], f"empty diff between {base_sha} and {head_sha}"
    return deduped, None


def extract_rolling_corpus(
    repo_root: Path,
    count: int = 100,
    *,
    merges_only: bool = False,
    first_parent_all: bool = False,
) -> dict[str, Any]:
    """Extract recent merged commits from local git history, marking unresolvable diffs incomplete_coverage."""
    if count < 1:
        raise ValueError("count must be >= 1")
    if merges_only and first_parent_all:
        raise ValueError("merges_only and first_parent_all are mutually exclusive")
    root = Path(repo_root).resolve()
    rev_check = _run_git(root, "rev-parse", "--verify", "HEAD^{commit}")
    if rev_check.returncode != 0:
        raise ValueError(f"not a valid git repository with HEAD: {root}")

    if first_parent_all:
        log_proc = _run_git(
            root,
            "log",
            "--first-parent",
            f"-n{count}",
            "--format=%H%x00%P%x00%s%x1e",
        )
        if log_proc.returncode != 0:
            raise RuntimeError(log_proc.stderr.decode("utf-8", errors="replace").strip() or "git log failed")
        history_mode = "first_parent_all"
        raw_entries = [item for item in log_proc.stdout.split(b"\x1e") if item.strip(b"\n\r")]
    else:
        log_proc = _run_git(
            root,
            "log",
            "--first-parent",
            "--merges",
            f"-n{count}",
            "--format=%H%x00%P%x00%s%x1e",
        )
        history_mode = "first_parent_merges"
        if log_proc.returncode != 0:
            raise RuntimeError(log_proc.stderr.decode("utf-8", errors="replace").strip() or "git log failed")

        raw_entries = [item for item in log_proc.stdout.split(b"\x1e") if item.strip(b"\n\r")]
        if not raw_entries and not merges_only:
            log_proc = _run_git(
                root,
                "log",
                "--first-parent",
                f"-n{count}",
                "--format=%H%x00%P%x00%s%x1e",
            )
            if log_proc.returncode != 0:
                raise RuntimeError(log_proc.stderr.decode("utf-8", errors="replace").strip() or "git log failed")
            history_mode = "first_parent_squash"
            raw_entries = [item for item in log_proc.stdout.split(b"\x1e") if item.strip(b"\n\r")]

    samples: list[dict[str, Any]] = []
    incomplete_count = 0

    for entry in raw_entries:
        cleaned = entry.lstrip(b"\n\r")
        parts = cleaned.split(b"\x00", 2)
        if len(parts) < 2:
            incomplete_count += 1
            samples.append({
                "sample_id": f"rolling_malformed_{len(samples)}",
                "base_sha": "",
                "head_sha": "",
                "policy_sha": "",
                "tested_sha": "",
                "profile": "pr-fast",
                "changed_paths": [],
                "preserved_material_complete": False,
                "status": "incomplete_coverage",
                "incomplete_reason": "malformed git log record",
                "expected_obligations": {"expect_rejected": False},
            })
            continue
        commit_sha = parts[0].decode("ascii", errors="replace").strip()
        parents = [p for p in parts[1].decode("ascii", errors="replace").split() if p]
        subject = parts[2].decode("utf-8", errors="replace").strip() if len(parts) > 2 else ""

        if not parents:
            incomplete_count += 1
            samples.append({
                "sample_id": f"rolling_{commit_sha[:12]}",
                "commit_subject": subject,
                "base_sha": "",
                "head_sha": commit_sha,
                "policy_sha": "",
                "tested_sha": commit_sha,
                "profile": "pr-fast",
                "changed_paths": [],
                "preserved_material_complete": False,
                "status": "incomplete_coverage",
                "incomplete_reason": "commit has no parent; parent..commit diff cannot be resolved",
                "expected_obligations": {"expect_rejected": False},
            })
            continue

        parent_sha = parents[0]
        changed_paths, diff_err = _changed_paths_from_git(root, parent_sha, commit_sha)
        if diff_err is not None:
            incomplete_count += 1
            samples.append({
                "sample_id": f"rolling_{commit_sha[:12]}",
                "commit_subject": subject,
                "base_sha": parent_sha,
                "head_sha": commit_sha,
                "policy_sha": parent_sha,
                "tested_sha": commit_sha,
                "profile": "pr-fast",
                "changed_paths": [],
                "preserved_material_complete": False,
                "status": "incomplete_coverage",
                "incomplete_reason": diff_err,
                "expected_obligations": {"expect_rejected": False},
            })
            continue

        samples.append({
            "sample_id": f"rolling_{commit_sha[:12]}",
            "commit_subject": subject,
            "base_sha": parent_sha,
            "head_sha": commit_sha,
            "policy_sha": parent_sha,
            "tested_sha": commit_sha,
            "profile": "pr-fast",
            "changed_paths": changed_paths,
            "preserved_material_complete": True,
            "status": "complete",
            "expected_obligations": {"expect_rejected": False},
        })

    return {
        "corpus_schema_version": ROLLING_CORPUS_SCHEMA_VERSION,
        "corpus_kind": "rolling",
        "history_mode": history_mode,
        "requested_count": count,
        "extracted_count": len(samples),
        "incomplete_coverage_count": incomplete_count,
        "samples": samples,
    }


def _has_required_sample_inputs(sample: object) -> bool:
    if not isinstance(sample, Mapping):
        return False
    if sample.get("preserved_material_complete") is not True:
        return False
    changed = sample.get("changed_paths")
    if not isinstance(changed, list) or not changed or any(not isinstance(p, str) or not p.strip() for p in changed):
        return False
    for key in ("profile", *_GIT_SHA_FIELDS):
        val = sample.get(key)
        if not isinstance(val, str) or not val.strip():
            return False
    return True


def _commit_exists(repo_root: Path, ref: str) -> bool:
    if not ref:
        return False
    return _run_git(repo_root, "cat-file", "-e", f"{ref}^{{commit}}").returncode == 0


def load_frozen_semantic_baseline(path: Path | None = None) -> dict[str, Any]:
    """Load the frozen semantic baseline obligation snapshot JSON (standalone or embedded in curated_corpus.json)."""
    eff_path = Path(path) if path is not None else FROZEN_SEMANTIC_BASELINE_PATH
    if eff_path.is_symlink() or not eff_path.is_file():
        raise FileNotFoundError(f"missing frozen semantic baseline snapshot: {eff_path}")
    raw_doc = json.loads(eff_path.read_text(encoding="utf-8"))
    doc = (
        raw_doc["frozen_semantic_baseline"]
        if isinstance(raw_doc, dict) and isinstance(raw_doc.get("frozen_semantic_baseline"), dict)
        else raw_doc
    )
    if (
        not isinstance(doc, dict)
        or doc.get("schema_version") != FROZEN_BASELINE_SCHEMA_VERSION
        or not isinstance(doc.get("samples"), dict)
    ):
        raise ValueError(f"invalid frozen semantic baseline schema in {eff_path}")
    return doc


def _resolve_frozen_sample_baseline(
    sample_id: str,
    preserved: Mapping[str, Any],
    frozen_samples: Mapping[str, Any] | None,
) -> dict[str, Any] | None:
    if isinstance(frozen_samples, Mapping) and isinstance(frozen_samples.get(sample_id), Mapping):
        entry = frozen_samples[sample_id]
        if entry.get("status") != "incomplete_coverage":
            return normalize_replay_output(
                sample_id,
                entry,
                default_carrier_kind="frozen-semantic-v1",
            )
    raw_baseline = preserved.get("preserved_v0_output")
    if raw_baseline is not None:
        return normalize_v0_planner_output(sample_id, raw_baseline)
    return None


def _enrich_host_docker_targets(
    raw_plan: dict[str, Any],
    scope_config_path: Path,
) -> dict[str, Any]:
    """Attach active registered host_docker_targets when planner marks host_docker_partitions non-empty."""
    ord_contract = raw_plan.get("ordinary_execution_contract")
    if not isinstance(ord_contract, Mapping):
        return raw_plan
    hd_parts = ord_contract.get("host_docker_partitions") or []
    cand_eligible = ord_contract.get("candidate_container_eligible")
    if (not hd_parts and cand_eligible is not False) or "ordinary_host_docker_targets" in raw_plan:
        return raw_plan
    if not scope_config_path.is_file():
        return raw_plan
    try:
        cfg = json.loads(scope_config_path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return raw_plan
    registered = cfg.get("ordinary_host_docker_targets")
    if not isinstance(registered, list) or not registered:
        return raw_plan
    selected = set(ord_contract.get("selected_packages") or ())
    active = [
        row
        for row in registered
        if isinstance(row, Mapping) and (not selected or row.get("package") in selected)
    ]
    if not active:
        return raw_plan
    enriched = dict(raw_plan)
    enriched["ordinary_host_docker_targets"] = active
    return enriched


def _invoke_v0_planner(
    planner_script: Path,
    work_repo: Path,
    *,
    base_ref: str,
    head_ref: str,
    policy_ref: str,
    profile: str,
    config_path: Path | None = None,
) -> dict[str, Any]:
    cmd = [
        sys.executable,
        str(planner_script),
        "--base-ref",
        base_ref,
        "--head-ref",
        head_ref,
        "--policy-ref",
        policy_ref,
        "--profile",
        profile,
    ]
    eff_config = config_path or (work_repo / "scripts" / "ci-required-scope.json")
    if eff_config.is_file():
        cmd.extend(["--config", str(eff_config)])
    proc = subprocess.run(
        cmd,
        cwd=str(work_repo),
        capture_output=True,
        text=True,
        timeout=240,
    )
    if proc.returncode != 0:
        err_msg = (proc.stderr or proc.stdout or "").strip()
        if "CI scope planning failed:" in err_msg or proc.returncode == 2:
            return {
                "status": "rejected",
                "rejected": True,
                "rejection_reason": err_msg or f"planner exited with code {proc.returncode}",
            }
        return {
            "status": "incomplete_coverage",
            "failure_reason": err_msg or f"planner subprocess failed ({proc.returncode})",
        }
    try:
        parsed = json.loads(proc.stdout)
    except ValueError as exc:
        return {
            "status": "incomplete_coverage",
            "failure_reason": f"invalid planner stdout JSON: {exc}",
        }
    if not isinstance(parsed, dict):
        return {
            "status": "incomplete_coverage",
            "failure_reason": "planner stdout JSON must be an object",
        }
    return _enrich_host_docker_targets(parsed, eff_config)


def _materialize_synthetic_repo(root: Path, fixture: Mapping[str, Any]) -> tuple[str, str, str, Path | None]:
    subprocess.run(["git", "init", "-q", str(root)], check=True)
    subprocess.run(["git", "-C", str(root), "config", "user.email", "ci-replay@example.invalid"], check=True)
    subprocess.run(["git", "-C", str(root), "config", "user.name", "CI Replay Fixture"], check=True)

    base_files = fixture.get("base_files") or {}
    if not isinstance(base_files, Mapping):
        raise ValueError("synthetic_repo.base_files must be an object")
    for rel_path, content in base_files.items():
        dest = root / rel_path
        dest.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(content, (dict, list)):
            dest.write_text(json.dumps(content, indent=2) + "\n", encoding="utf-8")
        else:
            dest.write_text(str(content), encoding="utf-8")

    subprocess.run(["git", "-C", str(root), "add", "-A"], check=True)
    subprocess.run(["git", "-C", str(root), "commit", "-qm", "base"], check=True)
    base_sha = subprocess.check_output(["git", "-C", str(root), "rev-parse", "HEAD"], text=True).strip()

    head_files = fixture.get("head_files") or {}
    if not isinstance(head_files, Mapping):
        raise ValueError("synthetic_repo.head_files must be an object")
    for rel_path, content in head_files.items():
        dest = root / rel_path
        if content is None:
            if dest.exists():
                dest.unlink()
            continue
        dest.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(content, (dict, list)):
            dest.write_text(json.dumps(content, indent=2) + "\n", encoding="utf-8")
        else:
            dest.write_text(str(content), encoding="utf-8")

    deleted_files = fixture.get("deleted_files") or ()
    for rel_path in deleted_files:
        dest = root / rel_path
        if dest.exists():
            dest.unlink()

    subprocess.run(["git", "-C", str(root), "add", "-A"], check=True)
    subprocess.run(["git", "-C", str(root), "commit", "--allow-empty", "-qm", "head"], check=True)
    head_sha = subprocess.check_output(["git", "-C", str(root), "rev-parse", "HEAD"], text=True).strip()

    config_override: Path | None = None
    if fixture.get("use_head_config") is True:
        candidate_cfg = root / "scripts" / "ci-required-scope.json"
        if candidate_cfg.is_file():
            config_override = candidate_cfg
    else:
        base_cfg_path = root / ".ci-replay-base-config.json"
        base_cfg_content = base_files.get("scripts/ci-required-scope.json")
        if base_cfg_content is not None:
            if isinstance(base_cfg_content, (dict, list)):
                base_cfg_path.write_text(json.dumps(base_cfg_content, indent=2) + "\n", encoding="utf-8")
            else:
                base_cfg_path.write_text(str(base_cfg_content), encoding="utf-8")
            config_override = base_cfg_path

    return base_sha, head_sha, base_sha, config_override


def _run_synthetic_planner(planner_script: Path, fixture: Mapping[str, Any], profile: str) -> dict[str, Any]:
    with tempfile.TemporaryDirectory(prefix="ci-replay-synth-") as tmp:
        work_repo = Path(tmp)
        base_sha, head_sha, policy_sha, cfg_path = _materialize_synthetic_repo(work_repo, fixture)
        return _invoke_v0_planner(
            planner_script,
            work_repo,
            base_ref=base_sha,
            head_ref=head_sha,
            policy_ref=policy_sha,
            profile=profile,
            config_path=cfg_path,
        )


def run_frozen_baseline_selfcheck(
    corpus: Mapping[str, Any],
    *,
    frozen_baseline: Mapping[str, Any] | None = None,
    frozen_baseline_path: Path | None = None,
    candidate_cmd: str | Sequence[str] | None = None,
    repo_root: Path | None = None,
) -> dict[str, Any]:
    """Audit corpus samples against frozen semantic obligation snapshots with zero live Python v0 dependency."""
    samples = corpus.get("samples")
    if not isinstance(samples, list):
        raise ValueError("corpus must contain a 'samples' list")
    eff_frozen_doc = (
        dict(frozen_baseline)
        if isinstance(frozen_baseline, Mapping)
        else load_frozen_semantic_baseline(frozen_baseline_path)
    )
    frozen_samples = eff_frozen_doc.get("samples") if isinstance(eff_frozen_doc.get("samples"), Mapping) else {}
    cand_argv = (
        (shlex.split(candidate_cmd) if isinstance(candidate_cmd, str) else list(candidate_cmd))
        if candidate_cmd is not None
        else None
    )
    if cand_argv is not None and not cand_argv:
        raise ValueError("candidate_cmd must be non-empty when provided")

    t0 = time.monotonic()
    root_str = str(Path(repo_root).resolve()) if repo_root is not None else ""
    sample_results: list[dict[str, Any]] = []

    for sample in samples:
        if not _has_required_sample_inputs(sample):
            sample_results.append(audit_sample(sample if isinstance(sample, dict) else {}, None, None))
            continue

        sample_id = str(sample.get("sample_id") or "<unknown>")
        preserved = sample.get("preserved_materials") or {}
        if not isinstance(preserved, Mapping):
            sample_results.append(audit_sample(sample, None, None))
            continue

        baseline_output = _resolve_frozen_sample_baseline(sample_id, preserved, frozen_samples)
        if cand_argv is not None:
            payload = {
                "schema_version": REPLAY_INPUT_SCHEMA_VERSION,
                "sample_id": sample_id,
                "repo_root": root_str,
                "base_sha": sample["base_sha"],
                "head_sha": sample["head_sha"],
                "policy_sha": sample.get("policy_sha") or sample["base_sha"],
                "tested_sha": sample.get("tested_sha") or sample["head_sha"],
                "profile": sample["profile"],
                "changed_paths": sample["changed_paths"],
                "preserved_materials": preserved,
            }
            candidate_output = _invoke_planner_cmd(
                cand_argv,
                payload,
                sample_id=sample_id,
                default_carrier_kind="rust-cli-v1",
            )
        else:
            candidate_output = baseline_output

        sample_results.append(audit_sample(sample, baseline_output, candidate_output))

    elapsed = time.monotonic() - t0
    return audit_corpus(
        sample_results,
        offline_replay_seconds=elapsed,
        real_execution_seconds=0.0,
        real_execution_samples=0,
    )


def run_v0_selfcheck(
    repo_root: Path,
    corpus: Mapping[str, Any],
    *,
    real_planner: bool = False,
    frozen_baseline_path: Path | None = None,
) -> dict[str, Any]:
    """Run offline frozen/preserved self-reconciliation or optional live v0 planner reconciliation."""
    root = Path(repo_root).resolve()
    planner_script = root / "scripts" / "plan-rust-required-scope.py"
    has_v0_script = planner_script.is_file()
    if real_planner and not has_v0_script:
        raise FileNotFoundError(f"missing planner script for --real-planner: {planner_script}")

    frozen_samples: Mapping[str, Any] = {}
    eff_frozen_path = frozen_baseline_path or FROZEN_SEMANTIC_BASELINE_PATH
    if eff_frozen_path.is_file() and not eff_frozen_path.is_symlink():
        try:
            frozen_doc = load_frozen_semantic_baseline(eff_frozen_path)
            if isinstance(frozen_doc.get("samples"), Mapping):
                frozen_samples = frozen_doc["samples"]
        except (OSError, ValueError):
            frozen_samples = {}

    samples = corpus.get("samples")
    if not isinstance(samples, list):
        raise ValueError("corpus must contain a 'samples' list")

    t0 = time.monotonic()
    real_exec_seconds = 0.0
    real_exec_samples = 0
    sample_results: list[dict[str, Any]] = []

    for sample in samples:
        if not _has_required_sample_inputs(sample):
            sample_results.append(audit_sample(sample if isinstance(sample, dict) else {}, None, None))
            continue

        sample_id = str(sample.get("sample_id") or "<unknown>")
        profile = str(sample["profile"])
        base_sha = str(sample["base_sha"])
        head_sha = str(sample["head_sha"])
        policy_sha = str(sample.get("policy_sha") or base_sha)
        preserved = sample.get("preserved_materials") or {}
        if not isinstance(preserved, Mapping):
            sample_results.append(audit_sample(sample, None, None))
            continue

        synth_fixture = preserved.get("synthetic_repo")
        raw_baseline = preserved.get("preserved_v0_output")

        if raw_baseline is not None:
            baseline_output = normalize_v0_planner_output(sample_id, raw_baseline)
        elif isinstance(synth_fixture, Mapping) and has_v0_script:
            synth_raw = _run_synthetic_planner(planner_script, synth_fixture, profile)
            baseline_output = normalize_v0_planner_output(sample_id, synth_raw)
        elif not real_planner:
            baseline_output = _resolve_frozen_sample_baseline(sample_id, preserved, frozen_samples)
        elif real_planner and _commit_exists(root, base_sha) and _commit_exists(root, head_sha):
            rt0 = time.monotonic()
            real_raw = _invoke_v0_planner(
                planner_script,
                root,
                base_ref=base_sha,
                head_ref=head_sha,
                policy_ref=policy_sha if _commit_exists(root, policy_sha) else base_sha,
                profile=profile,
            )
            real_exec_seconds += time.monotonic() - rt0
            real_exec_samples += 1
            baseline_output = normalize_v0_planner_output(sample_id, real_raw)
        else:
            baseline_output = None

        if real_planner and _commit_exists(root, base_sha) and _commit_exists(root, head_sha):
            rt0 = time.monotonic()
            cand_raw = _invoke_v0_planner(
                planner_script,
                root,
                base_ref=base_sha,
                head_ref=head_sha,
                policy_ref=policy_sha if _commit_exists(root, policy_sha) else base_sha,
                profile=profile,
            )
            real_exec_seconds += time.monotonic() - rt0
            real_exec_samples += 1
            candidate_output = normalize_v0_planner_output(sample_id, cand_raw)
        elif isinstance(synth_fixture, Mapping) and has_v0_script:
            cand_raw = _run_synthetic_planner(planner_script, synth_fixture, profile)
            candidate_output = normalize_v0_planner_output(sample_id, cand_raw)
        elif raw_baseline is not None:
            candidate_output = normalize_v0_planner_output(sample_id, raw_baseline)
        else:
            candidate_output = baseline_output

        sample_results.append(audit_sample(sample, baseline_output, candidate_output))

    total_elapsed = time.monotonic() - t0
    offline_seconds = max(0.0, total_elapsed - real_exec_seconds)
    return audit_corpus(
        sample_results,
        offline_replay_seconds=offline_seconds,
        real_execution_seconds=real_exec_seconds,
        real_execution_samples=real_exec_samples,
    )


def _invoke_planner_cmd(
    cmd: Sequence[str],
    payload: Mapping[str, Any],
    *,
    sample_id: str,
    default_carrier_kind: str,
) -> dict[str, Any]:
    try:
        proc = subprocess.run(
            list(cmd),
            input=json.dumps(payload, separators=(",", ":"), ensure_ascii=True),
            capture_output=True,
            text=True,
            timeout=120,
        )
    except (OSError, subprocess.SubprocessError) as exc:
        return normalize_replay_output(
            sample_id,
            {"status": "incomplete_coverage", "failure_reason": f"command execution failed: {exc}"},
            default_carrier_kind=default_carrier_kind,
        )

    stdout = (proc.stdout or "").strip()
    if stdout:
        try:
            parsed = json.loads(stdout)
        except ValueError as exc:
            return normalize_replay_output(
                sample_id,
                {"status": "incomplete_coverage", "failure_reason": f"invalid JSON from command: {exc}"},
                default_carrier_kind=default_carrier_kind,
            )
        if proc.returncode != 0 and isinstance(parsed, dict) and parsed.get("status") not in ("rejected", "incomplete_coverage"):
            if parsed.get("rejected") is True:
                parsed = dict(parsed, status="rejected")
            else:
                return normalize_replay_output(
                    sample_id,
                    {
                        "status": "incomplete_coverage",
                        "failure_reason": (
                            f"command exited {proc.returncode} without explicit rejection status: "
                            f"{(proc.stderr or '').strip()}"
                        ),
                    },
                    default_carrier_kind=default_carrier_kind,
                )
        return normalize_replay_output(
            sample_id,
            parsed,
            default_carrier_kind=default_carrier_kind,
        )

    err = (proc.stderr or "").strip()
    return normalize_replay_output(
        sample_id,
        {
            "status": "incomplete_coverage",
            "failure_reason": f"command exited {proc.returncode} with empty stdout: {err or 'no details'}",
        },
        default_carrier_kind=default_carrier_kind,
    )


def run_compare(
    baseline_cmd: str | Sequence[str],
    candidate_cmd: str | Sequence[str],
    corpus: Mapping[str, Any],
    *,
    repo_root: Path | None = None,
) -> dict[str, Any]:
    """Compare baseline and candidate planners through the language-neutral JSON stdin/stdout contract."""
    base_argv = shlex.split(baseline_cmd) if isinstance(baseline_cmd, str) else list(baseline_cmd)
    cand_argv = shlex.split(candidate_cmd) if isinstance(candidate_cmd, str) else list(candidate_cmd)
    if not base_argv or not cand_argv:
        raise ValueError("baseline-cmd and candidate-cmd must be non-empty")

    samples = corpus.get("samples")
    if not isinstance(samples, list):
        raise ValueError("corpus must contain a 'samples' list")

    t0 = time.monotonic()
    sample_results: list[dict[str, Any]] = []
    root_str = str(Path(repo_root).resolve()) if repo_root is not None else ""

    for sample in samples:
        if not _has_required_sample_inputs(sample):
            sample_results.append(audit_sample(sample if isinstance(sample, dict) else {}, None, None))
            continue

        sample_id = str(sample.get("sample_id") or "<unknown>")
        payload = {
            "schema_version": REPLAY_INPUT_SCHEMA_VERSION,
            "sample_id": sample_id,
            "repo_root": root_str,
            "base_sha": sample["base_sha"],
            "head_sha": sample["head_sha"],
            "policy_sha": sample.get("policy_sha") or sample["base_sha"],
            "tested_sha": sample.get("tested_sha") or sample["head_sha"],
            "profile": sample["profile"],
            "changed_paths": sample["changed_paths"],
            "preserved_materials": sample.get("preserved_materials") or {},
        }
        baseline_output = _invoke_planner_cmd(
            base_argv,
            payload,
            sample_id=sample_id,
            default_carrier_kind="python-v0",
        )
        candidate_output = _invoke_planner_cmd(
            cand_argv,
            payload,
            sample_id=sample_id,
            default_carrier_kind="candidate",
        )
        sample_results.append(audit_sample(sample, baseline_output, candidate_output))

    elapsed = time.monotonic() - t0
    return audit_corpus(
        sample_results,
        offline_replay_seconds=elapsed,
        real_execution_seconds=0.0,
        real_execution_samples=0,
    )


def _write_or_print(data: Mapping[str, Any], output_path: Path | None) -> None:
    encoded = json.dumps(data, indent=2, sort_keys=False, ensure_ascii=True) + "\n"
    if output_path is not None:
        output_path.parent.mkdir(parents=True, exist_ok=True)
        output_path.write_text(encoded, encoding="utf-8")
    else:
        sys.stdout.write(encoded)


def _selfcheck_exit_code(corpus: Mapping[str, Any], report: Mapping[str, Any], *, strict_gate: bool) -> int:
    if report.get("failed_samples", 0) != 0 or report.get("coverage_regressions", 0) != 0:
        return 1
    if strict_gate:
        return 0 if report.get("gate_passed") is True else 1
    samples = corpus.get("samples") or []
    results = report.get("sample_results") or []
    if len(samples) != len(results):
        return 1
    for sample, res in zip(samples, results):
        complete = isinstance(sample, Mapping) and sample.get("preserved_material_complete") is True
        expected_status = "passed" if complete else "incomplete_coverage"
        if res.get("status") != expected_status:
            return 1
    return 0


def _compare_exit_code(corpus: Mapping[str, Any], report: Mapping[str, Any], *, allow_expected_incomplete: bool) -> int:
    if report.get("failed_samples", 0) != 0:
        return 1
    if not allow_expected_incomplete:
        return 0 if report.get("gate_passed") is True else 1
    samples = corpus.get("samples") or []
    results = report.get("sample_results") or []
    if len(samples) != len(results):
        return 1
    for sample, res in zip(samples, results):
        complete = isinstance(sample, Mapping) and sample.get("preserved_material_complete") is True
        expected_status = "passed" if complete else "incomplete_coverage"
        if res.get("status") != expected_status:
            return 1
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="subcommand", required=True)

    p_extract = subparsers.add_parser("extract-rolling", help="Extract recent merged commits from local git history.")
    p_extract.add_argument("--repo-root", required=True, type=Path)
    p_extract.add_argument("--count", type=int, default=100)
    p_extract.add_argument("--merges-only", action="store_true")
    p_extract.add_argument(
        "--first-parent-all",
        action="store_true",
        help="Sample the latest N first-parent commits directly (covering both squash and merge PRs).",
    )
    p_extract.add_argument("--output", type=Path, default=None)

    p_self = subparsers.add_parser("replay-v0-selfcheck", help="Run offline frozen/preserved or live v0 self-reconciliation.")
    p_self.add_argument("--repo-root", required=True, type=Path)
    p_self.add_argument("--corpus", required=True, type=Path)
    p_self.add_argument("--real-planner", action="store_true")
    p_self.add_argument("--strict-gate", action="store_true")
    p_self.add_argument("--frozen-baseline", type=Path, default=None)
    p_self.add_argument("--output", type=Path, default=None)

    p_frozen = subparsers.add_parser(
        "replay-frozen-baseline",
        help="Audit corpus against frozen semantic obligation snapshots with zero Python v0 dependency.",
    )
    p_frozen.add_argument("--corpus", required=True, type=Path)
    p_frozen.add_argument("--frozen-baseline", type=Path, default=None)
    p_frozen.add_argument("--candidate-cmd", default=None)
    p_frozen.add_argument("--repo-root", type=Path, default=None)
    p_frozen.add_argument("--strict-gate", action="store_true")
    p_frozen.add_argument("--output", type=Path, default=None)

    p_cmp = subparsers.add_parser("compare", help="Compare baseline and candidate planners via JSON stdin/stdout.")
    p_cmp.add_argument("--baseline-cmd", required=True)
    p_cmp.add_argument("--candidate-cmd", required=True)
    p_cmp.add_argument("--corpus", required=True, type=Path)
    p_cmp.add_argument("--repo-root", type=Path, default=None)
    p_cmp.add_argument("--allow-expected-incomplete", action="store_true")
    p_cmp.add_argument("--output", type=Path, default=None)

    args = parser.parse_args(argv)

    if args.subcommand == "extract-rolling":
        rolling = extract_rolling_corpus(
            args.repo_root,
            count=args.count,
            merges_only=args.merges_only,
            first_parent_all=args.first_parent_all,
        )
        _write_or_print(rolling, args.output)
        return 0

    if args.subcommand == "replay-v0-selfcheck":
        corpus = json.loads(args.corpus.read_text(encoding="utf-8"))
        report = run_v0_selfcheck(
            args.repo_root,
            corpus,
            real_planner=args.real_planner,
            frozen_baseline_path=args.frozen_baseline,
        )
        _write_or_print(report, args.output)
        return _selfcheck_exit_code(corpus, report, strict_gate=args.strict_gate)

    if args.subcommand == "replay-frozen-baseline":
        corpus = json.loads(args.corpus.read_text(encoding="utf-8"))
        report = run_frozen_baseline_selfcheck(
            corpus,
            frozen_baseline_path=args.frozen_baseline,
            candidate_cmd=args.candidate_cmd,
            repo_root=args.repo_root,
        )
        _write_or_print(report, args.output)
        return _selfcheck_exit_code(corpus, report, strict_gate=args.strict_gate)

    if args.subcommand == "compare":
        corpus = json.loads(args.corpus.read_text(encoding="utf-8"))
        report = run_compare(
            args.baseline_cmd,
            args.candidate_cmd,
            corpus,
            repo_root=args.repo_root,
        )
        _write_or_print(report, args.output)
        return _compare_exit_code(
            corpus,
            report,
            allow_expected_incomplete=args.allow_expected_incomplete,
        )

    return 2


if __name__ == "__main__":
    raise SystemExit(main())
