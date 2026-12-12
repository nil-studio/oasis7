#!/usr/bin/env python3
"""End-to-end Phase 3 (`Sub-3a` / `Sub-3b` / `Sub-3c`) pre-cutover readiness & `R4` dual-corpus evidence generator.

Synthesizes live repository evidence across all three Phase 3 single-capability rollout lanes without
mutating any repository file or containing any hardcoded workspace business crate literals (`R1`):
1. `Sub-3a`: Trusted Git-ref -> candidate workspace 60/60 `check-graph` & `reconcile` (`enforce` audit).
2. `Sub-3b`:
   - Flag 1 (`enable_inline_container_cache`): `cache-identity` writer/reader pairing & zero retired `v4` keys.
   - Flag 2 (`enable_rust_planner`): `R4` curated corpus + live rolling first-parent merged PR independent
     obligation audit (`0` `incomplete_coverage`, `0` coverage/lane regressions, `0` false rejections).
   - Flag 3 (`enable_evidence_compile_dedup`): per-invocation `CompileUnitIdentity` evidence-backed dedup
     validating actual `PlanResult` fields (`deduped_count`, `dedup_receipts`, `compile_checks`,
     `retained_compile_check_count`) and fail-closed `0` speculative dedup without evidence.
3. `Sub-3c`: Live `ci-required-scope.json` Tier-2 `partition-tier2 --enforce-budget` suite conservation
   (`--test-threads=1` `serial-timing-pool` + `cpu-parallel-pool`, `<= 90m` budget) & `health` schema audit.
"""

from __future__ import annotations

import argparse
from collections import Counter
from collections.abc import Mapping, Sequence
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
from typing import Any

_THIS_FILE = Path(__file__).resolve()
_GOV_DIR = _THIS_FILE.parents[1]
_SCRIPTS_DIR = _THIS_FILE.parents[2]
for _sys_entry in (str(_GOV_DIR), str(_SCRIPTS_DIR)):
    if _sys_entry not in sys.path:
        sys.path.insert(0, _sys_entry)


def evaluate_flag2_planner_readiness(
    *,
    parity_passed: bool,
    curated_r4: Mapping[str, Any],
    rolling_shadow: Mapping[str, Any],
) -> tuple[bool, bool]:
    """Evaluate Flag 2 readiness from curated R4 and rolling independent obligation audit."""
    dark_aud = curated_r4.get("dark_default_audit") if isinstance(curated_r4, Mapping) else {}
    cand_aud = curated_r4.get("candidate_preview_audit") if isinstance(curated_r4, Mapping) else {}
    curated_ok = bool(
        parity_passed
        and isinstance(dark_aud, Mapping)
        and isinstance(cand_aud, Mapping)
        and dark_aud.get("gate_passed") is True
        and cand_aud.get("gate_passed") is True
        and dark_aud.get("incomplete_coverage_samples", 1) == 0
        and cand_aud.get("incomplete_coverage_samples", 1) == 0
        and curated_r4.get("complete_sample_count", 0) >= 1
    )
    ob_audit = rolling_shadow.get("obligation_audit")
    rolling_audit_ok = bool(
        isinstance(ob_audit, Mapping)
        and ob_audit.get("gate_passed") is True
        and ob_audit.get("failed_samples", 1) == 0
        and ob_audit.get("incomplete_coverage_samples", 1) == 0
        and ob_audit.get("coverage_regressions", 1) == 0
        and ob_audit.get("lane_placement_regressions", 1) == 0
        and ob_audit.get("unproven_dedup_regressions", 1) == 0
        and ob_audit.get("false_rejections", 1) == 0
    )
    flag2_ready = bool(
        curated_ok
        and rolling_shadow.get("all_samples_planned") is True
        and rolling_shadow.get("incomplete_coverage_count", 1) == 0
        and rolling_shadow.get("evaluated_count", 0) >= 1
        and rolling_audit_ok
    )
    return curated_ok, flag2_ready


def evaluate_flag3_dedup_fail_closed(
    plan_response: Mapping[str, Any],
) -> tuple[bool, dict[str, Any]]:
    """Validate actual PlanResult deduplication fields (`deduped_count`, `dedup_receipts`, `compile_checks`)."""
    rc = plan_response.get("returncode")
    norm = plan_response.get("normalized")
    raw_plan = plan_response.get("raw_rust_plan")
    if (
        rc != 0
        or not isinstance(norm, Mapping)
        or norm.get("status") != "ok"
        or not isinstance(raw_plan, Mapping)
        or raw_plan.get("status") != "ok"
        or raw_plan.get("rejected") is not False
    ):
        return False, {"reason": "plan_not_successful"}

    required_fields = ("deduped_count", "dedup_receipts", "compile_checks", "retained_compile_check_count")
    if any(field not in raw_plan for field in required_fields):
        missing = [field for field in required_fields if field not in raw_plan]
        return False, {"missing_fields": missing, "reason": "missing_dedup_output_fields"}

    rollout_flags = raw_plan.get("rollout_flags")
    deduped_count = raw_plan.get("deduped_count")
    dedup_receipts = raw_plan.get("dedup_receipts")
    compile_checks = raw_plan.get("compile_checks")
    retained_count = raw_plan.get("retained_compile_check_count")

    if (
        not isinstance(rollout_flags, Mapping)
        or rollout_flags.get("enable_evidence_compile_dedup") is not True
        or isinstance(deduped_count, bool)
        or not isinstance(deduped_count, int)
        or isinstance(retained_count, bool)
        or not isinstance(retained_count, int)
        or not isinstance(dedup_receipts, list)
        or not isinstance(compile_checks, list)
    ):
        return False, {"reason": "invalid_dedup_field_types"}

    no_speculative_dedup = bool(
        len(compile_checks) >= 1
        and retained_count == len(compile_checks)
        and deduped_count == 0
        and len(dedup_receipts) == 0
    )
    return no_speculative_dedup, {
        "compile_check_count": len(compile_checks),
        "dedup_receipt_count": len(dedup_receipts),
        "deduped_count": deduped_count,
        "fail_closed_without_evidence_verified": no_speculative_dedup,
        "retained_compile_check_count": retained_count,
    }


def build_phase3_cutover_evidence_bundle(
    repo_root: Path | str,
    *,
    policy_ref: str = "HEAD",
    rolling_count: int = 20,
    binary_path: Path | None = None,
    cache_root: Path | None = None,
) -> dict[str, Any]:
    """Collect reproducible pre-cutover readiness evidence across Sub-3a, Sub-3b, and Sub-3c."""
    from ci_baseline.tier2_live_bridge import run_live_tier2_partition_bridge
    from ci_replay.live_shadow_plan import (
        build_live_plan_request_toml,
        run_rolling_shadow_plan_audit,
    )
    from ci_replay.normalizer import normalize_replay_output
    from ci_shadow.git_ref_reconcile import run_git_ref_reconcile
    from ci_shadow.shadow_parity import (
        _ensure_non_symlink_dir,
        bootstrap_real_oasis7_ci,
        run_shadow_parity_suite,
    )

    if isinstance(rolling_count, bool) or not isinstance(rolling_count, int) or rolling_count < 1:
        raise ValueError(f"rolling_count must be an integer >= 1 (got {rolling_count!r})")
    root = _ensure_non_symlink_dir(repo_root, "repo_root")

    with tempfile.TemporaryDirectory(prefix="oasis7-ci-evidence-bundle-") as tmp_str:
        tmp_dir = Path(tmp_str)
        eff_cache = cache_root or (tmp_dir / "cache")
        eff_cache.mkdir(parents=True, exist_ok=True)

        preboot = bootstrap_real_oasis7_ci(root, work_dir=tmp_dir / "boot")
        resolved_bin = binary_path.resolve() if binary_path is not None else preboot[1]
        boot_summary = dict(preboot[3])
        if binary_path is not None:
            boot_summary["binary_path"] = str(resolved_bin)
            boot_summary["resolution"] = "explicit_binary_path"

        parity = run_shadow_parity_suite(root, prebootstrapped=(preboot[0], resolved_bin, preboot[2], boot_summary))
        parity_passed = bool(parity.get("passed") is True)

        # 1. Sub-3a: Trusted Git-ref check-graph & reconcile enforcement readiness
        sub3a = run_git_ref_reconcile(
            root,
            policy_ref=policy_ref,
            candidate_root=root,
            mode="enforce",
            binary_path=resolved_bin,
            cache_root=eff_cache,
        )
        sub3a_ready = bool(
            sub3a["passed"] is True
            and sub3a["blocking"] is False
            and sub3a["candidate_member_count"] > 0
            and sub3a["candidate_migrated_member_count"] == sub3a["candidate_member_count"]
        )

        # 2. Sub-3b: Three independent single-capability cutover flags
        cache_id_audit = parity["cache_identity"]
        cache_key = str(cache_id_audit.get("cache_key") or "")
        flag1_ready = bool(
            parity_passed
            and bool(cache_key)
            and "--v4--" not in cache_key
            and cache_id_audit.get("reader_save_allowed") is False
            and cache_id_audit.get("writer_save_allowed") is True
        )

        curated_r4 = parity["r4_curated_replay"]
        rolling_shadow = run_rolling_shadow_plan_audit(
            root,
            count=rolling_count,
            flags={
                "enable_inline_container_cache": True,
                "enable_rust_planner": True,
                "enable_evidence_compile_dedup": False,
            },
            binary_path=resolved_bin,
            cache_root=eff_cache,
        )
        scope_dist = dict(
            sorted(Counter(str(s.get("candidate_scope") or "unknown") for s in rolling_shadow["samples"]).items())
        )
        curated_ok, flag2_ready = evaluate_flag2_planner_readiness(
            parity_passed=parity_passed,
            curated_r4=curated_r4,
            rolling_shadow=rolling_shadow,
        )

        # Verify Flag 3 fail-closed behavior on a dynamically discovered workspace crate source path
        # (with enable_evidence_compile_dedup=True and zero CompileUnitIdentity evidence -> >=1 compile_checks,
        # deduped_count == 0, dedup_receipts == [])
        ws_doc = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
        ws_members = [str(m).rstrip("/") for m in ((ws_doc.get("workspace") or {}).get("members") or ())]
        if not ws_members:
            raise ValueError("Cargo.toml [workspace].members must not be empty")
        probe_changed_file = f"{ws_members[0]}/src/lib.rs"
        flag3_req_toml = build_live_plan_request_toml(
            root,
            policy_ref=policy_ref,
            changed_files=[probe_changed_file],
            sample_id="flag3-failclosed-probe",
            profile="pr-fast",
            flags={
                "enable_inline_container_cache": True,
                "enable_rust_planner": True,
                "enable_evidence_compile_dedup": True,
            },
        )
        flag3_req_toml += (
            "\n[[invocation_checks]]\n"
            'check_id = "rust-baseline-clippy"\n'
            'job_id = "rust-baseline"\n'
            'command = "cargo clippy --locked"\n'
            "is_test_execution = false\n"
            'satisfies_modes = ["clippy", "check"]\n'
            "\n[[invocation_checks]]\n"
            'check_id = "rust-architecture-check"\n'
            'job_id = "rust-architecture"\n'
            'command = "cargo check --locked"\n'
            "is_test_execution = false\n"
            'satisfies_modes = ["check"]\n'
        )
        flag3_req_path = tmp_dir / "flag3_probe_request.toml"
        flag3_req_path.write_text(flag3_req_toml, encoding="utf-8")
        f3_proc = subprocess.run(
            [str(resolved_bin), "plan", "--input", str(flag3_req_path), "--json"],
            capture_output=True,
            text=True,
            check=False,
            timeout=60.0,
        )
        f3_raw = json.loads(f3_proc.stdout) if f3_proc.stdout.strip() else {}
        f3_resp = {
            "normalized": (
                normalize_replay_output("flag3-failclosed-probe", f3_raw, default_carrier_kind="rust-cli-v1")
                if f3_raw
                else {"status": "incomplete_coverage"}
            ),
            "raw_rust_plan": f3_raw,
            "returncode": f3_proc.returncode,
        }
        flag3_ready, flag3_details = evaluate_flag3_dedup_fail_closed(f3_resp)

        # 3. Sub-3c: Live Tier-2 suite conservation, <= 90m wall-clock budget, and health report parity
        sub3c_tier2 = run_live_tier2_partition_bridge(
            root,
            candidate_preview=True,
            execution_mode="candidate-full",
            binary_path=resolved_bin,
            cache_root=eff_cache,
        )
        t2_plan = sub3c_tier2["partition_plan"]
        health_ok = bool(parity_passed and isinstance(parity.get("health"), Mapping))
        sub3c_ready = bool(
            t2_plan.get("valid") is True
            and t2_plan.get("conservation_verified") is True
            and t2_plan.get("disjointness_verified") is True
            and health_ok
        )

    all_ready = bool(sub3a_ready and flag1_ready and flag2_ready and flag3_ready and sub3c_ready)
    ob_summary = rolling_shadow.get("obligation_audit") or {}
    return {
        "all_lanes_pre_cutover_ready": all_ready,
        "bootstrap": boot_summary,
        "r1_zero_business_dependency_passed": bool((parity.get("r1_audit") or {}).get("passed") is True),
        "schema_version": 1,
        "sub3a_reconcile": {
            "candidate_member_count": sub3a["candidate_member_count"],
            "candidate_migrated_member_count": sub3a["candidate_migrated_member_count"],
            "graph_sha256": sub3a["check_graph"]["graph_sha256"],
            "policy_sha": sub3a["policy_sha"],
            "ready": sub3a_ready,
        },
        "sub3b_planner_cache_dedup": {
            "flag1_inline_container_cache": {
                "cache_identity_audit": cache_id_audit,
                "ready": flag1_ready,
            },
            "flag2_rust_planner": {
                "curated_complete_samples": curated_r4.get("complete_sample_count", 0),
                "curated_passed": curated_ok,
                "ready": flag2_ready,
                "rolling_coverage_regressions": ob_summary.get("coverage_regressions"),
                "rolling_evaluated_count": rolling_shadow["evaluated_count"],
                "rolling_false_rejections": ob_summary.get("false_rejections"),
                "rolling_gate_passed": ob_summary.get("gate_passed"),
                "rolling_incomplete_coverage_count": rolling_shadow["incomplete_coverage_count"],
                "rolling_lane_placement_regressions": ob_summary.get("lane_placement_regressions"),
                "rolling_scope_distribution": scope_dist,
            },
            "flag3_evidence_compile_dedup": {
                **flag3_details,
                "ready": flag3_ready,
            },
        },
        "sub3c_tier2_dual_pool": {
            "discovered_suite_count": t2_plan["discovered_suite_count"],
            "estimated_wall_clock_minutes": t2_plan.get("estimated_wall_clock_minutes"),
            "health_audit_passed": health_ok,
            "parallel_suite_count": t2_plan["parallel_suite_count"],
            "ready": sub3c_ready,
            "serial_suite_count": t2_plan["serial_suite_count"],
            "serial_thread_args": t2_plan["serial_timing_pool"]["cargo_test_args"],
        },
    }


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", type=Path, default=Path.cwd())
    parser.add_argument("--policy-ref", default="HEAD")
    parser.add_argument("--rolling-count", type=int, default=20)
    parser.add_argument("--binary-path", type=Path, default=None)
    parser.add_argument("--output", type=Path, default=None)
    args = parser.parse_args(list(argv) if argv is not None else None)

    bundle = build_phase3_cutover_evidence_bundle(
        args.repo_root,
        policy_ref=args.policy_ref,
        rolling_count=args.rolling_count,
        binary_path=args.binary_path,
    )
    encoded = json.dumps(bundle, sort_keys=True, indent=2) + "\n"
    if args.output is not None:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(encoded, encoding="utf-8")
    else:
        sys.stdout.write(encoded)
    return 0 if bundle["all_lanes_pre_cutover_ready"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
