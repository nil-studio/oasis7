#!/usr/bin/env python3
"""Language-neutral JSON replay & obligation-audit schemas (v1) for dual-corpus gating."""

from __future__ import annotations

import copy
import json
import math
from typing import Any

SCHEMA_VERSION = 1

ALLOWED_CORPUS_KINDS = frozenset({"curated", "rolling"})
ALLOWED_PROFILES = frozenset({"pr-fast", "main-fast", "periodic-full", "candidate-full"})
ALLOWED_CARRIER_KINDS = frozenset({"python-v0", "rust-cli-v1"})
ALLOWED_REPLAY_STATUSES = frozenset({"ok", "incomplete_coverage", "error"})
ALLOWED_REPLAY_SCOPES = frozenset({"targeted", "full"})

_REPLAY_INPUT_REQUIRED_KEYS = frozenset(
    {
        "schema_version",
        "sample_id",
        "corpus_kind",
        "base_sha",
        "head_sha",
        "changed_paths",
        "profile",
        "expected_obligations",
        "metadata",
    }
)
_REPLAY_INPUT_ALLOWED_KEYS = _REPLAY_INPUT_REQUIRED_KEYS | frozenset({"pr_number"})

_COMPILE_UNIT_REQUIRED_STR_KEYS = (
    "package",
    "target_kind",
    "target_name",
    "compile_context",
    "execution_mode",
    "profile",
    "input_fingerprint",
)
_COMPILE_UNIT_REQUIRED_KEYS = frozenset(
    {
        *_COMPILE_UNIT_REQUIRED_STR_KEYS,
        "default_features",
        "features",
    }
)
_COMPILE_UNIT_ALLOWED_KEYS = _COMPILE_UNIT_REQUIRED_KEYS | frozenset({"satisfied_by"})

_REPLAY_OUTPUT_REQUIRED_KEYS = frozenset(
    {
        "schema_version",
        "carrier_kind",
        "engine_version",
        "sample_id",
        "status",
        "scope",
        "groups",
        "ordinary_execution",
        "selected_packages",
        "host_docker_targets",
        "compile_unit_evidence",
        "cache_identities",
    }
)
_REPLAY_OUTPUT_ALLOWED_KEYS = _REPLAY_OUTPUT_REQUIRED_KEYS | frozenset({"failure_reason"})

_AUDIT_REPORT_KEYS = frozenset(
    {
        "schema_version",
        "baseline_carrier",
        "candidate_carrier",
        "total_samples",
        "passed_samples",
        "incomplete_coverage_samples",
        "failed_samples",
        "coverage_regressions",
        "execution_costs",
    }
)
_EXECUTION_COST_KEYS = frozenset(
    {
        "offline_replay_seconds",
        "real_execution_seconds",
        "real_execution_samples",
    }
)


def _reject_nonfinite(token: str) -> Any:
    raise ValueError(f"non-finite JSON constant is not allowed: {token}")


def _validate_json_value(value: Any, trail: str) -> Any:
    if value is None or type(value) is bool or type(value) is int:
        return value
    if type(value) is float:
        if not math.isfinite(value):
            raise ValueError(f"{trail}: non-finite float value {value!r} is not allowed")
        return value
    if isinstance(value, str):
        return value
    if isinstance(value, list):
        return [_validate_json_value(item, f"{trail}[{idx}]") for idx, item in enumerate(value)]
    if isinstance(value, dict):
        out: dict[str, Any] = {}
        for key, item in value.items():
            if not isinstance(key, str):
                raise ValueError(f"{trail}: JSON object keys must be strings, got {type(key).__name__}")
            out[key] = _validate_json_value(item, f"{trail}.{key}")
        return out
    raise ValueError(f"{trail}: unsupported non-JSON value of type {type(value).__name__}")


def canonical_json_dumps(obj: Any) -> str:
    """Serialize obj as deterministic canonical JSON, rejecting NaN/Infinity."""
    _validate_json_value(obj, "$")
    return json.dumps(
        obj,
        sort_keys=True,
        separators=(",", ":"),
        allow_nan=False,
        ensure_ascii=False,
    )


def canonical_json_loads(raw: str | bytes) -> Any:
    """Parse JSON string/bytes while rejecting NaN/Infinity/-Infinity."""
    if isinstance(raw, bytes):
        raw = raw.decode("utf-8")
    return json.loads(raw, parse_constant=_reject_nonfinite)


def _require_non_empty_str(obj: dict[str, Any], key: str, model: str) -> str:
    val = obj.get(key)
    if not isinstance(val, str) or not val.strip():
        raise ValueError(f"{model}.{key} must be a non-empty string")
    return val


def _require_str_list(obj: dict[str, Any], key: str, model: str, *, allow_duplicates: bool = False) -> list[str]:
    val = obj.get(key)
    if not isinstance(val, list):
        raise ValueError(f"{model}.{key} must be a list of non-empty strings")
    result: list[str] = []
    for idx, item in enumerate(val):
        if not isinstance(item, str) or not item.strip() or "\x00" in item:
            raise ValueError(f"{model}.{key}[{idx}] must be a non-empty string")
        result.append(item)
    if not allow_duplicates and len(set(result)) != len(result):
        raise ValueError(f"{model}.{key} must not contain duplicate entries")
    return result


def _require_nonneg_int(obj: dict[str, Any], key: str, model: str) -> int:
    val = obj.get(key)
    if type(val) is not int or val < 0:
        raise ValueError(f"{model}.{key} must be a non-negative integer")
    return val


def _require_nonneg_float(obj: dict[str, Any], key: str, model: str) -> float:
    val = obj.get(key)
    if type(val) not in (int, float) or not math.isfinite(val) or val < 0:
        raise ValueError(f"{model}.{key} must be a finite non-negative number")
    return float(val)


def _check_dict_keys(
    payload: Any,
    *,
    model: str,
    required: frozenset[str],
    allowed: frozenset[str],
) -> None:
    if not isinstance(payload, dict):
        raise ValueError(f"{model} must be a JSON object")
    missing = sorted(required - set(payload.keys()))
    if missing:
        raise ValueError(f"{model} missing required keys: {', '.join(missing)}")
    extra = sorted(set(payload.keys()) - allowed)
    if extra:
        raise ValueError(f"{model} has unexpected keys: {', '.join(extra)}")


def validate_replay_input(payload: dict[str, Any]) -> dict[str, Any]:
    """Validate and normalize PlannerReplayInputV1."""
    model = "PlannerReplayInputV1"
    _check_dict_keys(
        payload,
        model=model,
        required=_REPLAY_INPUT_REQUIRED_KEYS,
        allowed=_REPLAY_INPUT_ALLOWED_KEYS,
    )

    schema_version = payload["schema_version"]
    if type(schema_version) is not int or schema_version != SCHEMA_VERSION:
        raise ValueError(f"{model}.schema_version must equal {SCHEMA_VERSION}")

    sample_id = _require_non_empty_str(payload, "sample_id", model)
    corpus_kind = _require_non_empty_str(payload, "corpus_kind", model)
    if corpus_kind not in ALLOWED_CORPUS_KINDS:
        raise ValueError(f"{model}.corpus_kind must be one of {sorted(ALLOWED_CORPUS_KINDS)}")

    pr_number = payload.get("pr_number", None)
    if pr_number is not None and (type(pr_number) is not int or pr_number <= 0):
        raise ValueError(f"{model}.pr_number must be null or a positive integer")

    base_sha = _require_non_empty_str(payload, "base_sha", model)
    head_sha = _require_non_empty_str(payload, "head_sha", model)
    if any(ch.isspace() for ch in base_sha) or any(ch.isspace() for ch in head_sha):
        raise ValueError(f"{model} base_sha and head_sha must not contain whitespace")

    changed_paths = _require_str_list(payload, "changed_paths", model, allow_duplicates=False)
    for idx, rel in enumerate(changed_paths):
        if "\n" in rel or "\r" in rel:
            raise ValueError(f"{model}.changed_paths[{idx}] must not contain newlines")

    profile = _require_non_empty_str(payload, "profile", model)
    if profile not in ALLOWED_PROFILES:
        raise ValueError(f"{model}.profile must be one of {sorted(ALLOWED_PROFILES)}")

    expected_obligations = payload["expected_obligations"]
    if not isinstance(expected_obligations, dict):
        raise ValueError(f"{model}.expected_obligations must be a JSON object")
    expected_obligations = _validate_json_value(copy.deepcopy(expected_obligations), f"{model}.expected_obligations")

    metadata = payload["metadata"]
    if not isinstance(metadata, dict):
        raise ValueError(f"{model}.metadata must be a JSON object")
    metadata = _validate_json_value(copy.deepcopy(metadata), f"{model}.metadata")

    return {
        "schema_version": SCHEMA_VERSION,
        "sample_id": sample_id,
        "corpus_kind": corpus_kind,
        "pr_number": pr_number,
        "base_sha": base_sha,
        "head_sha": head_sha,
        "changed_paths": changed_paths,
        "profile": profile,
        "expected_obligations": expected_obligations,
        "metadata": metadata,
    }


def validate_compile_unit_evidence(item: dict[str, Any]) -> dict[str, Any]:
    """Validate and normalize CompileUnitEvidenceV1 (fail-closed on incomplete identity)."""
    model = "CompileUnitEvidenceV1"
    _check_dict_keys(
        item,
        model=model,
        required=_COMPILE_UNIT_REQUIRED_KEYS,
        allowed=_COMPILE_UNIT_ALLOWED_KEYS,
    )

    satisfied_by = item.get("satisfied_by", None)
    if satisfied_by is not None and (not isinstance(satisfied_by, str) or not satisfied_by.strip()):
        raise ValueError(f"{model}.satisfied_by must be null or a non-empty string")

    ident: dict[str, str] = {}
    for key in _COMPILE_UNIT_REQUIRED_STR_KEYS:
        val = item.get(key)
        if not isinstance(val, str) or not val.strip():
            if satisfied_by is not None:
                raise ValueError(
                    f"{model}.{key} must be strictly non-empty when satisfied_by={satisfied_by!r} is set"
                )
            raise ValueError(f"{model}.{key} must be a non-empty string")
        ident[key] = val

    default_features = item["default_features"]
    if type(default_features) is not bool:
        raise ValueError(f"{model}.default_features must be a boolean")

    features = sorted(set(_require_str_list(item, "features", model, allow_duplicates=True)))

    return {
        "package": ident["package"],
        "target_kind": ident["target_kind"],
        "target_name": ident["target_name"],
        "compile_context": ident["compile_context"],
        "execution_mode": ident["execution_mode"],
        "profile": ident["profile"],
        "default_features": default_features,
        "features": features,
        "input_fingerprint": ident["input_fingerprint"],
        "satisfied_by": satisfied_by,
    }


def validate_replay_output(payload: dict[str, Any]) -> dict[str, Any]:
    """Validate and normalize PlannerReplayOutputV1."""
    model = "PlannerReplayOutputV1"
    _check_dict_keys(
        payload,
        model=model,
        required=_REPLAY_OUTPUT_REQUIRED_KEYS,
        allowed=_REPLAY_OUTPUT_ALLOWED_KEYS,
    )

    schema_version = payload["schema_version"]
    if type(schema_version) is not int or schema_version != SCHEMA_VERSION:
        raise ValueError(f"{model}.schema_version must equal {SCHEMA_VERSION}")

    carrier_kind = _require_non_empty_str(payload, "carrier_kind", model)
    if carrier_kind not in ALLOWED_CARRIER_KINDS:
        raise ValueError(f"{model}.carrier_kind must be one of {sorted(ALLOWED_CARRIER_KINDS)}")

    engine_version = _require_non_empty_str(payload, "engine_version", model)
    sample_id = _require_non_empty_str(payload, "sample_id", model)

    status = _require_non_empty_str(payload, "status", model)
    if status not in ALLOWED_REPLAY_STATUSES:
        raise ValueError(f"{model}.status must be one of {sorted(ALLOWED_REPLAY_STATUSES)}")

    scope = _require_non_empty_str(payload, "scope", model)
    if scope not in ALLOWED_REPLAY_SCOPES:
        raise ValueError(f"{model}.scope must be one of {sorted(ALLOWED_REPLAY_SCOPES)}")

    groups = sorted(_require_str_list(payload, "groups", model, allow_duplicates=False))

    ordinary_execution = payload["ordinary_execution"]
    if ordinary_execution is not None:
        if isinstance(ordinary_execution, str):
            if not ordinary_execution.strip():
                raise ValueError(f"{model}.ordinary_execution string must be non-empty")
        elif isinstance(ordinary_execution, dict):
            ordinary_execution = _validate_json_value(
                copy.deepcopy(ordinary_execution),
                f"{model}.ordinary_execution",
            )
        else:
            raise ValueError(f"{model}.ordinary_execution must be null, a non-empty string, or a JSON object")

    selected_packages = sorted(_require_str_list(payload, "selected_packages", model, allow_duplicates=False))
    host_docker_targets = sorted(_require_str_list(payload, "host_docker_targets", model, allow_duplicates=False))

    raw_evidence = payload["compile_unit_evidence"]
    if not isinstance(raw_evidence, list):
        raise ValueError(f"{model}.compile_unit_evidence must be a list")
    compile_unit_evidence = [validate_compile_unit_evidence(item) for item in raw_evidence]

    raw_cache = payload["cache_identities"]
    if not isinstance(raw_cache, list):
        raise ValueError(f"{model}.cache_identities must be a list")
    cache_identities: list[dict[str, Any]] = []
    for idx, entry in enumerate(raw_cache):
        if not isinstance(entry, dict) or not entry:
            raise ValueError(f"{model}.cache_identities[{idx}] must be a non-empty JSON object")
        cache_identities.append(_validate_json_value(copy.deepcopy(entry), f"{model}.cache_identities[{idx}]"))

    failure_reason = payload.get("failure_reason", None)
    if failure_reason is not None and (not isinstance(failure_reason, str) or not failure_reason.strip()):
        raise ValueError(f"{model}.failure_reason must be null or a non-empty string")
    if status in {"incomplete_coverage", "error"} and failure_reason is None:
        raise ValueError(f"{model}.failure_reason is required when status={status!r}")
    if status == "ok" and failure_reason is not None:
        raise ValueError(f"{model}.failure_reason must be null when status='ok'")

    return {
        "schema_version": SCHEMA_VERSION,
        "carrier_kind": carrier_kind,
        "engine_version": engine_version,
        "sample_id": sample_id,
        "status": status,
        "scope": scope,
        "groups": groups,
        "ordinary_execution": ordinary_execution,
        "selected_packages": selected_packages,
        "host_docker_targets": host_docker_targets,
        "compile_unit_evidence": compile_unit_evidence,
        "cache_identities": cache_identities,
        "failure_reason": failure_reason,
    }


def validate_audit_report(payload: dict[str, Any]) -> dict[str, Any]:
    """Validate and normalize ObligationAuditReportV1."""
    model = "ObligationAuditReportV1"
    _check_dict_keys(
        payload,
        model=model,
        required=_AUDIT_REPORT_KEYS,
        allowed=_AUDIT_REPORT_KEYS,
    )

    schema_version = payload["schema_version"]
    if type(schema_version) is not int or schema_version != SCHEMA_VERSION:
        raise ValueError(f"{model}.schema_version must equal {SCHEMA_VERSION}")

    baseline_carrier = _require_non_empty_str(payload, "baseline_carrier", model)
    if baseline_carrier not in ALLOWED_CARRIER_KINDS:
        raise ValueError(f"{model}.baseline_carrier must be one of {sorted(ALLOWED_CARRIER_KINDS)}")

    candidate_carrier = _require_non_empty_str(payload, "candidate_carrier", model)
    if candidate_carrier not in ALLOWED_CARRIER_KINDS:
        raise ValueError(f"{model}.candidate_carrier must be one of {sorted(ALLOWED_CARRIER_KINDS)}")

    total_samples = _require_nonneg_int(payload, "total_samples", model)
    passed_samples = _require_nonneg_int(payload, "passed_samples", model)
    incomplete_coverage_samples = _require_nonneg_int(payload, "incomplete_coverage_samples", model)
    failed_samples = _require_nonneg_int(payload, "failed_samples", model)

    if passed_samples + incomplete_coverage_samples + failed_samples != total_samples:
        raise ValueError(
            f"{model} sample counts must sum to total_samples "
            f"({passed_samples} + {incomplete_coverage_samples} + {failed_samples} != {total_samples})"
        )

    raw_regressions = payload["coverage_regressions"]
    if not isinstance(raw_regressions, list):
        raise ValueError(f"{model}.coverage_regressions must be a list")
    coverage_regressions: list[dict[str, Any]] = []
    for idx, reg in enumerate(raw_regressions):
        if not isinstance(reg, dict) or not reg:
            raise ValueError(f"{model}.coverage_regressions[{idx}] must be a non-empty JSON object")
        coverage_regressions.append(
            _validate_json_value(copy.deepcopy(reg), f"{model}.coverage_regressions[{idx}]")
        )
    if coverage_regressions and failed_samples == 0:
        raise ValueError(f"{model}.coverage_regressions cannot be non-empty when failed_samples == 0")

    raw_costs = payload["execution_costs"]
    _check_dict_keys(
        raw_costs,
        model=f"{model}.execution_costs",
        required=_EXECUTION_COST_KEYS,
        allowed=_EXECUTION_COST_KEYS,
    )
    execution_costs = {
        "offline_replay_seconds": _require_nonneg_float(
            raw_costs, "offline_replay_seconds", f"{model}.execution_costs"
        ),
        "real_execution_seconds": _require_nonneg_float(
            raw_costs, "real_execution_seconds", f"{model}.execution_costs"
        ),
        "real_execution_samples": _require_nonneg_int(
            raw_costs, "real_execution_samples", f"{model}.execution_costs"
        ),
    }

    return {
        "schema_version": SCHEMA_VERSION,
        "baseline_carrier": baseline_carrier,
        "candidate_carrier": candidate_carrier,
        "total_samples": total_samples,
        "passed_samples": passed_samples,
        "incomplete_coverage_samples": incomplete_coverage_samples,
        "failed_samples": failed_samples,
        "coverage_regressions": coverage_regressions,
        "execution_costs": execution_costs,
    }
