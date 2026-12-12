"""Independent language-neutral CI obligation auditor for R4 dual-corpus replay.

This module is strictly independent of production scope planners and contains zero
repository-specific business crate names or filenames.
"""

from __future__ import annotations

from collections.abc import Mapping, Sequence
from typing import Any

AUDIT_REPORT_SCHEMA_VERSION = 1

REQUIRED_SAMPLE_STRING_FIELDS = ("profile", "base_sha", "head_sha")
REQUIRED_COMPILE_UNIT_STRING_FIELDS = (
    "package",
    "target_kind",
    "target_name",
    "compile_context",
    "execution_mode",
    "profile",
    "input_fingerprint",
)

COVERAGE_REGRESSION_TYPES = frozenset({
    "missing_groups",
    "missing_packages",
    "missing_affected_packages",
    "missing_required_wasm_packages",
    "missing_support_profiles",
    "missing_support_host_profiles",
    "test_policy_downgrade",
    "yaml_drift",
    "missing_host_docker_targets",
    "missing_host_docker_partitions",
    "silent_container_downgrade",
    "missing_host_docker_fixtures",
})

LANE_REGRESSION_TYPES = frozenset({
    "missing_host_docker_targets",
    "missing_host_docker_partitions",
    "silent_container_downgrade",
    "missing_host_docker_fixtures",
})

SCOPE_REGRESSION_TYPES = frozenset({
    "unexpected_scope_escalation",
    "unexpected_scope_mismatch",
})


def _as_str_set(value: object) -> set[str]:
    if not isinstance(value, (list, tuple, set, frozenset)):
        return set()
    return {item for item in value if isinstance(item, str) and item.strip()}


def validate_compile_unit_evidence(evidence_list: object) -> list[dict[str, Any]]:
    """Fail-closed validation of compile unit evidence entries when satisfied_by is set."""
    if evidence_list is None:
        return []
    if not isinstance(evidence_list, list):
        return [{
            "type": "unproven_dedup",
            "index": -1,
            "missing_fields": ["compile_unit_evidence_not_a_list"],
        }]
    regressions: list[dict[str, Any]] = []
    for idx, entry in enumerate(evidence_list):
        if not isinstance(entry, Mapping):
            regressions.append({
                "type": "unproven_dedup",
                "index": idx,
                "missing_fields": ["entry_not_an_object"],
            })
            continue
        satisfied_by = entry.get("satisfied_by")
        if satisfied_by is None:
            continue
        missing_fields: list[str] = []
        if not isinstance(satisfied_by, str) or not satisfied_by.strip():
            missing_fields.append("satisfied_by")
        for field in REQUIRED_COMPILE_UNIT_STRING_FIELDS:
            val = entry.get(field)
            if not isinstance(val, str) or not val.strip():
                missing_fields.append(field)
        if type(entry.get("default_features")) is not bool:
            missing_fields.append("default_features")
        features = entry.get("features")
        if not isinstance(features, list) or any(not isinstance(f, str) or not f.strip() for f in features):
            missing_fields.append("features")
        if missing_fields:
            regressions.append({
                "type": "unproven_dedup",
                "index": idx,
                "satisfied_by": satisfied_by,
                "missing_fields": missing_fields,
            })
    return regressions


def _check_sample_completeness(
    sample: object,
    baseline_output: object,
    candidate_output: object,
) -> list[str]:
    reasons: list[str] = []
    if not isinstance(sample, Mapping):
        return ["sample must be a JSON object"]
    if sample.get("status") == "incomplete_coverage":
        reasons.append(str(sample.get("incomplete_reason") or "sample flagged incomplete_coverage"))
    if sample.get("preserved_material_complete") is not True:
        reasons.append("preserved_material_complete is false or missing")
    changed_paths = sample.get("changed_paths")
    if (
        not isinstance(changed_paths, list)
        or not changed_paths
        or any(not isinstance(p, str) or not p.strip() for p in changed_paths)
    ):
        reasons.append("missing or invalid required field: changed_paths")
    for field in REQUIRED_SAMPLE_STRING_FIELDS:
        val = sample.get(field)
        if not isinstance(val, str) or not val.strip():
            reasons.append(f"missing or invalid required field: {field}")

    if baseline_output is None or not isinstance(baseline_output, Mapping):
        reasons.append("baseline_output is missing or invalid")
    elif baseline_output.get("status") == "incomplete_coverage":
        reasons.append(
            f"baseline_output incomplete_coverage: {baseline_output.get('failure_reason') or 'unknown'}"
        )

    if candidate_output is None or not isinstance(candidate_output, Mapping):
        reasons.append("candidate_output is missing or invalid")
    elif candidate_output.get("status") == "incomplete_coverage":
        reasons.append(
            f"candidate_output incomplete_coverage: {candidate_output.get('failure_reason') or 'unknown'}"
        )
    return reasons


def _is_rejected(output: Mapping[str, Any]) -> bool:
    return output.get("status") == "rejected" or output.get("rejected") is True


def audit_sample(
    sample: dict[str, Any],
    baseline_output: dict[str, Any] | None,
    candidate_output: dict[str, Any] | None,
) -> dict[str, Any]:
    """Independently audit baseline vs candidate planner replay outputs against 5 invariants."""
    sample_id = (
        str(sample.get("sample_id"))
        if isinstance(sample, Mapping) and isinstance(sample.get("sample_id"), str) and sample.get("sample_id")
        else "<unknown>"
    )
    incomplete_reasons = _check_sample_completeness(sample, baseline_output, candidate_output)
    if incomplete_reasons:
        return {
            "sample_id": sample_id,
            "status": "incomplete_coverage",
            "incomplete_reasons": incomplete_reasons,
            "regressions": [],
            "rejected_as_expected": False,
            "coverage_regression_count": 0,
        }

    assert isinstance(sample, Mapping)
    assert isinstance(baseline_output, Mapping)
    assert isinstance(candidate_output, Mapping)

    expected = sample.get("expected_obligations")
    if expected is None:
        expected = {}
    if not isinstance(expected, Mapping):
        return {
            "sample_id": sample_id,
            "status": "incomplete_coverage",
            "incomplete_reasons": ["expected_obligations must be an object"],
            "regressions": [],
            "rejected_as_expected": False,
            "coverage_regression_count": 0,
        }

    expect_rejected = bool(expected.get("expect_rejected", False))
    base_rejected = _is_rejected(baseline_output)
    cand_rejected = _is_rejected(candidate_output)

    regressions: list[dict[str, Any]] = []

    if expect_rejected:
        if cand_rejected:
            return {
                "sample_id": sample_id,
                "status": "passed",
                "incomplete_reasons": [],
                "regressions": [],
                "rejected_as_expected": True,
                "coverage_regression_count": 0,
            }
        regressions.append({
            "type": "expected_rejection_missed",
            "detail": "expected_obligations.expect_rejected=true but candidate accepted without rejection",
        })
    else:
        if base_rejected:
            regressions.append({
                "type": "baseline_rejected",
                "detail": str(baseline_output.get("rejection_reason") or "baseline rejected positive sample"),
            })
        if cand_rejected:
            regressions.append({
                "type": "false_rejection",
                "detail": str(candidate_output.get("rejection_reason") or "candidate falsely rejected positive sample"),
            })

    # Run Invariants 1-4 whenever candidate did not reject (so negative-case silent
    # acceptance also surfaces any coverage/lane regressions it tried to sneak through).
    if not cand_rejected:
        # Invariant 1: Zero coverage regression (groups, packages, support, test policy, yaml drift)
        req_groups = (_as_str_set(baseline_output.get("groups")) if not base_rejected else set()) | _as_str_set(
            expected.get("groups")
        )
        cand_groups = _as_str_set(candidate_output.get("groups"))
        missing_groups = sorted(req_groups - cand_groups)
        if missing_groups:
            regressions.append({"type": "missing_groups", "missing": missing_groups})

        req_packages = (
            (_as_str_set(baseline_output.get("selected_packages")) if not base_rejected else set())
            | _as_str_set(expected.get("packages"))
            | _as_str_set(expected.get("selected_packages"))
        )
        cand_packages = _as_str_set(candidate_output.get("selected_packages"))
        missing_packages = sorted(req_packages - cand_packages)
        if missing_packages:
            regressions.append({"type": "missing_packages", "missing": missing_packages})

        exp_affected = _as_str_set(expected.get("affected_packages"))
        if exp_affected:
            cand_affected = _as_str_set(candidate_output.get("affected_packages"))
            missing_affected = sorted(exp_affected - cand_affected)
            if missing_affected:
                regressions.append({"type": "missing_affected_packages", "missing": missing_affected})

        req_wasm = (
            (_as_str_set(baseline_output.get("required_wasm_packages")) if not base_rejected else set())
            | _as_str_set(expected.get("required_wasm_packages"))
        )
        cand_wasm = _as_str_set(candidate_output.get("required_wasm_packages"))
        missing_wasm = sorted(req_wasm - cand_wasm)
        if missing_wasm:
            regressions.append({"type": "missing_required_wasm_packages", "missing": missing_wasm})

        req_support = (
            (_as_str_set(baseline_output.get("workspace_support_profiles")) if not base_rejected else set())
            | _as_str_set(expected.get("workspace_support_profiles"))
        )
        cand_support = _as_str_set(candidate_output.get("workspace_support_profiles"))
        missing_support = sorted(req_support - cand_support)
        if missing_support:
            regressions.append({"type": "missing_support_profiles", "missing": missing_support})

        req_support_host = (
            (_as_str_set(baseline_output.get("workspace_support_host_profiles")) if not base_rejected else set())
            | _as_str_set(expected.get("workspace_support_host_profiles"))
        )
        cand_support_host = _as_str_set(candidate_output.get("workspace_support_host_profiles"))
        missing_support_host = sorted(req_support_host - cand_support_host)
        if missing_support_host:
            regressions.append({"type": "missing_support_host_profiles", "missing": missing_support_host})

        if (
            (not base_rejected and baseline_output.get("test_policy_changed") is True)
            or expected.get("preserve_test_policy_changed") is True
        ) and candidate_output.get("test_policy_changed") is not True:
            regressions.append({
                "type": "test_policy_downgrade",
                "detail": "test_policy_changed downgraded from true to false",
            })

        if expected.get("zero_yaml_drift") is True and candidate_output.get("zero_yaml_drift") is not True:
            regressions.append({
                "type": "yaml_drift",
                "detail": "candidate caused workflow YAML drift when zero_yaml_drift=true is required",
            })

        # Invariant 2: Lane placement integrity (host_docker_targets & container eligibility)
        req_host_docker = (
            (_as_str_set(baseline_output.get("host_docker_targets")) if not base_rejected else set())
            | _as_str_set(expected.get("host_docker_targets"))
        )
        cand_host_docker = _as_str_set(candidate_output.get("host_docker_targets"))
        missing_host_docker = sorted(req_host_docker - cand_host_docker)
        if missing_host_docker:
            regressions.append({"type": "missing_host_docker_targets", "missing": missing_host_docker})

        req_hd_parts = (
            (_as_str_set(baseline_output.get("host_docker_partitions")) if not base_rejected else set())
            | _as_str_set(expected.get("host_docker_partitions"))
        )
        cand_hd_parts = _as_str_set(candidate_output.get("host_docker_partitions"))
        if req_hd_parts:
            if not cand_hd_parts:
                regressions.append({
                    "type": "silent_container_downgrade",
                    "detail": "host_docker_partitions silently dropped to empty",
                })
            elif req_hd_parts - cand_hd_parts:
                regressions.append({
                    "type": "missing_host_docker_partitions",
                    "missing": sorted(req_hd_parts - cand_hd_parts),
                })

        if (
            (not base_rejected and baseline_output.get("candidate_container_eligible") is False)
            or expected.get("candidate_container_eligible") is False
        ) and candidate_output.get("candidate_container_eligible") is not False:
            regressions.append({
                "type": "silent_container_downgrade",
                "detail": "host_docker lane downgraded to candidate_container_eligible != false",
            })

        req_fixtures = (
            (_as_str_set(baseline_output.get("required_host_docker_wasm_fixtures")) if not base_rejected else set())
            | _as_str_set(expected.get("required_host_docker_wasm_fixtures"))
        )
        cand_fixtures = _as_str_set(candidate_output.get("required_host_docker_wasm_fixtures"))
        missing_fixtures = sorted(req_fixtures - cand_fixtures)
        if missing_fixtures:
            regressions.append({"type": "missing_host_docker_fixtures", "missing": missing_fixtures})

        # Invariant 3: Targeted fast-path non-regression
        if not expect_rejected:
            base_scope = baseline_output.get("scope") if not base_rejected else None
            cand_scope = candidate_output.get("scope")
            exp_scope = expected.get("scope")
            if (
                (base_scope == "targeted" or exp_scope == "targeted")
                and cand_scope in ("full", "explicit-full")
                and not expected.get("allow_scope_escalation", False)
            ):
                regressions.append({
                    "type": "unexpected_scope_escalation",
                    "baseline_scope": base_scope,
                    "candidate_scope": cand_scope,
                })
            elif isinstance(exp_scope, str) and exp_scope and cand_scope != exp_scope:
                regressions.append({
                    "type": "unexpected_scope_mismatch",
                    "expected_scope": exp_scope,
                    "candidate_scope": cand_scope,
                })

        # Invariant 4: Evidence-backed dedup integrity
        evidence_regressions = validate_compile_unit_evidence(candidate_output.get("compile_unit_evidence"))
        regressions.extend(evidence_regressions)
        if expected.get("require_valid_compile_unit_evidence") is True and not candidate_output.get(
            "compile_unit_evidence"
        ):
            regressions.append({
                "type": "unproven_dedup",
                "index": -1,
                "missing_fields": ["compile_unit_evidence_empty"],
            })

    coverage_count = sum(1 for reg in regressions if reg.get("type") in COVERAGE_REGRESSION_TYPES)
    return {
        "sample_id": sample_id,
        "status": "failed" if regressions else "passed",
        "incomplete_reasons": [],
        "regressions": regressions,
        "rejected_as_expected": False,
        "coverage_regression_count": coverage_count,
    }


def audit_corpus(
    sample_results: list[dict[str, Any]],
    *,
    offline_replay_seconds: float,
    real_execution_seconds: float = 0.0,
    real_execution_samples: int = 0,
) -> dict[str, Any]:
    """Aggregate sample audit results into ObligationAuditReportV1 with strict two-tier cost reporting."""
    if not isinstance(sample_results, list):
        raise ValueError("sample_results must be a list")
    if type(offline_replay_seconds) not in (int, float) or offline_replay_seconds < 0:
        raise ValueError("offline_replay_seconds must be a non-negative number")
    if type(real_execution_seconds) not in (int, float) or real_execution_seconds < 0:
        raise ValueError("real_execution_seconds must be a non-negative number")
    if type(real_execution_samples) is not int or real_execution_samples < 0:
        raise ValueError("real_execution_samples must be a non-negative int")

    passed = 0
    failed = 0
    incomplete = 0
    coverage_regressions = 0
    lane_regressions = 0
    scope_regressions = 0
    unproven_dedup_regressions = 0
    negative_case_failures = 0
    false_rejections = 0
    normalized_results: list[dict[str, Any]] = []

    for row in sample_results:
        if not isinstance(row, Mapping):
            incomplete += 1
            normalized_results.append({
                "sample_id": "<invalid>",
                "status": "incomplete_coverage",
                "incomplete_reasons": ["sample result must be an object"],
                "regressions": [],
            })
            continue
        status = row.get("status")
        if status == "passed":
            passed += 1
        elif status == "failed":
            failed += 1
        else:
            # Fail-closed: unknown/unrecognized statuses count as incomplete_coverage, never passed.
            incomplete += 1
        for reg in row.get("regressions") or ():
            if not isinstance(reg, Mapping):
                continue
            rtype = reg.get("type")
            if rtype in COVERAGE_REGRESSION_TYPES:
                coverage_regressions += 1
            if rtype in LANE_REGRESSION_TYPES:
                lane_regressions += 1
            if rtype in SCOPE_REGRESSION_TYPES:
                scope_regressions += 1
            if rtype == "unproven_dedup":
                unproven_dedup_regressions += 1
            if rtype == "expected_rejection_missed":
                negative_case_failures += 1
            if rtype == "false_rejection":
                false_rejections += 1
        normalized_results.append(dict(row))

    total = len(sample_results)
    gate_passed = total > 0 and failed == 0 and incomplete == 0
    return {
        "schema_version": AUDIT_REPORT_SCHEMA_VERSION,
        "total_samples": total,
        "passed_samples": passed,
        "failed_samples": failed,
        "incomplete_coverage_samples": incomplete,
        "coverage_regressions": coverage_regressions,
        "lane_placement_regressions": lane_regressions,
        "scope_escalation_regressions": scope_regressions,
        "unproven_dedup_regressions": unproven_dedup_regressions,
        "negative_case_failures": negative_case_failures,
        "false_rejections": false_rejections,
        "gate_passed": gate_passed,
        "execution_costs": {
            "offline_replay_seconds": round(float(offline_replay_seconds), 6),
            "real_execution_seconds": round(float(real_execution_seconds), 6),
            "real_execution_samples": real_execution_samples,
        },
        "sample_results": normalized_results,
    }
