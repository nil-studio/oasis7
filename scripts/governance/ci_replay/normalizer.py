"""Test-side legacy planner format normalizer for R4 replay verification.

Keeps production planners free of stale compatibility branches while normalizing
legacy Python v0.x outputs (and pass-through canonical v1 outputs) into the
language-neutral PlannerReplayOutputV1 contract.
"""

from __future__ import annotations

from collections.abc import Mapping, Sequence
import json
from typing import Any

CANONICAL_OUTPUT_SCHEMA_VERSION = 1
VALID_SCOPES = frozenset({"targeted", "full", "explicit-full"})
VALID_STATUSES = frozenset({"ok", "rejected", "incomplete_coverage"})


class NormalizationError(ValueError):
    """Raised internally when a planner output fails structural validation."""


def _incomplete_output(
    sample_id: str,
    *,
    carrier_kind: str,
    engine_version: str,
    failure_reason: str,
) -> dict[str, Any]:
    return {
        "schema_version": CANONICAL_OUTPUT_SCHEMA_VERSION,
        "sample_id": sample_id,
        "carrier_kind": carrier_kind,
        "engine_version": engine_version,
        "status": "incomplete_coverage",
        "failure_reason": failure_reason,
        "rejected": False,
        "rejection_reason": None,
        "scope": None,
        "groups": [],
        "selected_packages": [],
        "required_wasm_packages": [],
        "affected_packages": [],
        "ordinary_execution_mode": None,
        "ordinary_partitions": [],
        "ordinary_fast_targets": [],
        "candidate_container_eligible": None,
        "build_container_eligible": None,
        "host_docker_targets": [],
        "host_docker_partitions": [],
        "required_host_docker_wasm_fixtures": [],
        "deferred_host_docker_wasm_fixtures": [],
        "workspace_support_profiles": [],
        "workspace_support_host_profiles": [],
        "workspace_support_image_profiles": [],
        "architecture_mode": None,
        "architecture_packages": [],
        "test_policy_changed": False,
        "test_policy_paths": [],
        "compile_unit_evidence": [],
        "cache_identities": [],
        "zero_yaml_drift": True,
        "source_sha": "",
        "tested_sha": "",
        "policy_sha": "",
    }


def _require_str_list(value: object, label: str) -> list[str]:
    if not isinstance(value, list) or any(not isinstance(item, str) or not item.strip() for item in value):
        raise NormalizationError(f"{label} must be a list of non-empty strings")
    return sorted({item.strip() for item in value})


def _optional_str_list(value: object, label: str) -> list[str]:
    if value is None:
        return []
    return _require_str_list(value, label)


def _optional_bool(value: object, label: str, *, default: bool | None = None) -> bool | None:
    if value is None:
        return default
    if type(value) is not bool:
        raise NormalizationError(f"{label} must be a boolean")
    return value


def _normalize_target_identity(item: object, label: str) -> str:
    if isinstance(item, str):
        stripped = item.strip()
        if not stripped:
            raise NormalizationError(f"{label} entry must be a non-empty string")
        return stripped
    if isinstance(item, Mapping):
        pkg = item.get("package")
        if not isinstance(pkg, str) or not pkg.strip():
            raise NormalizationError(f"{label} target object requires non-empty 'package'")
        pkg = pkg.strip()
        kind = item.get("target_kind")
        if isinstance(kind, list):
            if not kind or any(not isinstance(k, str) or not k.strip() for k in kind):
                raise NormalizationError(f"{label} target_kind list is invalid")
            kind_str = "-".join(k.strip() for k in kind)
        elif isinstance(kind, str) and kind.strip():
            kind_str = kind.strip()
        elif kind is None:
            kind_str = ""
        else:
            raise NormalizationError(f"{label} target_kind has invalid type")
        name = item.get("target_name") if item.get("target_name") is not None else item.get("target")
        if name is not None and (not isinstance(name, str) or not name.strip()):
            raise NormalizationError(f"{label} target_name has invalid type")
        name_str = name.strip() if isinstance(name, str) else ""
        if kind_str and name_str:
            return f"{pkg}:{kind_str}:{name_str}"
        if kind_str:
            return f"{pkg}:{kind_str}"
        return pkg
    raise NormalizationError(f"{label} entry must be a string or target object")


def _normalize_target_list(value: object, label: str) -> list[str]:
    if value is None:
        return []
    if not isinstance(value, list):
        raise NormalizationError(f"{label} must be a list")
    return sorted({_normalize_target_identity(item, label) for item in value})


def _normalize_fast_targets(value: object) -> list[dict[str, Any]]:
    if value is None:
        return []
    if not isinstance(value, list):
        raise NormalizationError("ordinary_fast_targets must be a list")
    normalized: list[dict[str, Any]] = []
    for item in value:
        if isinstance(item, str):
            stripped = item.strip()
            if not stripped:
                raise NormalizationError("ordinary_fast_targets string entry cannot be empty")
            normalized.append({"package": stripped, "target_kind": "", "target_name": ""})
        elif isinstance(item, Mapping):
            pkg = item.get("package")
            if not isinstance(pkg, str) or not pkg.strip():
                raise NormalizationError("ordinary_fast_targets object requires non-empty 'package'")
            entry = dict(item)
            entry["package"] = pkg.strip()
            if "features" in entry and entry["features"] is not None:
                entry["features"] = _require_str_list(entry["features"], "ordinary_fast_targets.features")
            if "cases" in entry and entry["cases"] is not None:
                entry["cases"] = _require_str_list(entry["cases"], "ordinary_fast_targets.cases")
            normalized.append(entry)
        else:
            raise NormalizationError("ordinary_fast_targets entries must be objects or strings")
    normalized.sort(
        key=lambda row: (
            str(row.get("package", "")),
            str(row.get("target_kind", "")),
            str(row.get("target_name", "")),
            json.dumps(row, sort_keys=True, separators=(",", ":")),
        )
    )
    return normalized


def _normalize_compile_unit_evidence(value: object) -> list[dict[str, Any]]:
    if value is None:
        return []
    if not isinstance(value, list):
        raise NormalizationError("compile_unit_evidence must be a list")
    normalized: list[dict[str, Any]] = []
    for entry in value:
        if not isinstance(entry, Mapping):
            raise NormalizationError("compile_unit_evidence entries must be JSON objects")
        copied = dict(entry)
        if "features" in copied and isinstance(copied["features"], list):
            if any(not isinstance(f, str) for f in copied["features"]):
                raise NormalizationError("compile_unit_evidence.features must contain strings")
            copied["features"] = sorted(copied["features"])
        normalized.append(copied)
    normalized.sort(key=lambda row: json.dumps(row, sort_keys=True, separators=(",", ":")))
    return normalized


def _normalize_cache_identities(value: object) -> list[Any]:
    if value is None:
        return []
    if not isinstance(value, list):
        raise NormalizationError("cache_identities must be a list")
    normalized: list[Any] = []
    for item in value:
        if isinstance(item, str):
            if not item.strip():
                raise NormalizationError("cache_identities string entry cannot be empty")
            normalized.append(item.strip())
        elif isinstance(item, Mapping):
            normalized.append(dict(item))
        else:
            raise NormalizationError("cache_identities entries must be strings or objects")
    normalized.sort(
        key=lambda item: item if isinstance(item, str) else json.dumps(item, sort_keys=True, separators=(",", ":"))
    )
    return normalized


def _extract_selected_packages(raw: Mapping[str, Any], ord_contract: Mapping[str, Any]) -> list[str]:
    canonical = raw.get("selected_packages")
    contract_pkgs = ord_contract.get("selected_packages")
    legacy_generic = raw.get("ordinary_required_packages")
    legacy_prefixed = raw.get("oasis7_required_packages")

    candidates: list[tuple[str, list[str]]] = []
    for name, val in (
        ("selected_packages", canonical),
        ("ordinary_execution_contract.selected_packages", contract_pkgs),
        ("ordinary_required_packages", legacy_generic),
        ("oasis7_required_packages", legacy_prefixed),
    ):
        if val is not None:
            candidates.append((name, _require_str_list(val, name)))

    if not candidates:
        return []
    first_name, first_set = candidates[0][0], set(candidates[0][1])
    for other_name, other_list in candidates[1:]:
        if set(other_list) != first_set:
            raise NormalizationError(
                f"conflicting selected package inventories between {first_name} and {other_name}"
            )
    return candidates[0][1]


def normalize_replay_output(
    sample_id: str,
    raw: Any,
    *,
    default_carrier_kind: str = "python-v0",
    default_engine_version: str = "0.1.0",
    force_carrier_kind: str | None = None,
) -> dict[str, Any]:
    """Normalize either legacy v0.x planner output or canonical v1 output into PlannerReplayOutputV1."""
    if not isinstance(sample_id, str) or not sample_id.strip():
        sample_id = "<unknown>"
    carrier_kind = force_carrier_kind or (
        raw.get("carrier_kind").strip()
        if isinstance(raw, Mapping) and isinstance(raw.get("carrier_kind"), str) and raw.get("carrier_kind").strip()
        else default_carrier_kind
    )
    engine_version = (
        raw.get("engine_version").strip()
        if isinstance(raw, Mapping) and isinstance(raw.get("engine_version"), str) and raw.get("engine_version").strip()
        else default_engine_version
    )

    if not isinstance(raw, Mapping):
        return _incomplete_output(
            sample_id,
            carrier_kind=carrier_kind,
            engine_version=engine_version,
            failure_reason="unparseable planner output: expected JSON object",
        )

    raw_status = raw.get("status")
    if raw_status == "incomplete_coverage":
        return _incomplete_output(
            sample_id,
            carrier_kind=carrier_kind,
            engine_version=engine_version,
            failure_reason=str(raw.get("failure_reason") or "planner reported incomplete_coverage"),
        )
    if raw_status is not None and raw_status not in VALID_STATUSES:
        return _incomplete_output(
            sample_id,
            carrier_kind=carrier_kind,
            engine_version=engine_version,
            failure_reason=f"malformed planner status: {raw_status!r}",
        )

    if "schema_version" in raw and raw["schema_version"] != CANONICAL_OUTPUT_SCHEMA_VERSION:
        return _incomplete_output(
            sample_id,
            carrier_kind=carrier_kind,
            engine_version=engine_version,
            failure_reason=f"unsupported planner schema_version: {raw['schema_version']!r}",
        )

    try:
        rejected_flag = _optional_bool(raw.get("rejected"), "rejected", default=False)
        is_rejected = (raw_status == "rejected") or bool(rejected_flag)

        scope = raw.get("scope")
        groups_raw = raw.get("groups")

        if is_rejected:
            if scope is not None and (not isinstance(scope, str) or scope not in VALID_SCOPES):
                raise NormalizationError(f"malformed scope on rejected output: {scope!r}")
            groups = _optional_str_list(groups_raw, "groups") if groups_raw is not None else []
        else:
            if not isinstance(scope, str) or scope not in VALID_SCOPES:
                raise NormalizationError(f"malformed or missing scope: {scope!r}")
            if groups_raw is None:
                raise NormalizationError("missing required 'groups' field")
            groups = _require_str_list(groups_raw, "groups")

        ord_contract_raw = raw.get("ordinary_execution_contract")
        if ord_contract_raw is not None and not isinstance(ord_contract_raw, Mapping):
            raise NormalizationError("ordinary_execution_contract must be an object")
        ord_contract: Mapping[str, Any] = ord_contract_raw or {}

        sup_contract_raw = raw.get("workspace_support_execution_contract")
        if sup_contract_raw is not None and not isinstance(sup_contract_raw, Mapping):
            raise NormalizationError("workspace_support_execution_contract must be an object")
        sup_contract: Mapping[str, Any] = sup_contract_raw or {}

        arch_raw = raw.get("architecture")
        if arch_raw is not None and not isinstance(arch_raw, Mapping):
            raise NormalizationError("architecture must be an object")
        arch: Mapping[str, Any] = arch_raw or {}

        selected_packages = _extract_selected_packages(raw, ord_contract)

        wasm_sources = [
            raw.get("required_wasm_packages"),
            ord_contract.get("required_wasm_packages"),
            raw.get("oasis7_required_wasm_packages"),
        ]
        required_wasm_packages: list[str] = []
        for idx, ws in enumerate(wasm_sources):
            if ws is not None:
                required_wasm_packages = _require_str_list(ws, f"required_wasm_packages[{idx}]")
                break

        arch_packages = _optional_str_list(
            raw.get("architecture_packages") if raw.get("architecture_packages") is not None else arch.get("packages"),
            "architecture_packages",
        )
        arch_mode = raw.get("architecture_mode") if raw.get("architecture_mode") is not None else arch.get("mode")
        if arch_mode is not None and (not isinstance(arch_mode, str) or not arch_mode.strip()):
            raise NormalizationError("architecture_mode must be a non-empty string")

        support_profiles_raw = (
            sup_contract.get("selected_profiles")
            if sup_contract.get("selected_profiles") is not None
            else raw.get("workspace_support_profiles")
        )
        workspace_support_profiles = _optional_str_list(support_profiles_raw, "workspace_support_profiles")

        support_host_raw = (
            sup_contract.get("host_profiles")
            if sup_contract.get("host_profiles") is not None
            else raw.get("workspace_support_host_profiles")
        )
        workspace_support_host_profiles = _optional_str_list(support_host_raw, "workspace_support_host_profiles")

        support_image_raw = (
            sup_contract.get("image_profiles")
            if sup_contract.get("image_profiles") is not None
            else raw.get("workspace_support_image_profiles")
        )
        workspace_support_image_profiles = _optional_str_list(support_image_raw, "workspace_support_image_profiles")

        raw_affected = _optional_str_list(raw.get("affected_packages"), "affected_packages")
        affected_packages = sorted(
            set(raw_affected) | set(arch_packages) | set(selected_packages) | set(workspace_support_profiles)
        )

        exec_mode = (
            ord_contract.get("mode")
            if ord_contract.get("mode") is not None
            else raw.get("ordinary_execution_mode")
            if raw.get("ordinary_execution_mode") is not None
            else raw.get("ordinary_execution")
        )
        if exec_mode is None:
            part_ver = raw.get("ordinary_artifact_partition_version")
            if part_ver == 2:
                exec_mode = "artifact-v2"
            elif part_ver == 1:
                exec_mode = "artifact-v1"
        if exec_mode is not None and (not isinstance(exec_mode, str) or not exec_mode.strip()):
            raise NormalizationError("ordinary_execution_mode must be a non-empty string")

        partitions_raw = (
            ord_contract.get("partitions")
            if ord_contract.get("partitions") is not None
            else raw.get("ordinary_partitions")
        )
        ordinary_partitions = _optional_str_list(partitions_raw, "ordinary_partitions")

        fast_targets_raw = (
            raw.get("ordinary_fast_targets")
            if raw.get("ordinary_fast_targets") is not None
            else raw.get("ordinary_full_fast_targets")
        )
        ordinary_fast_targets = _normalize_fast_targets(fast_targets_raw)

        candidate_container_eligible = _optional_bool(
            ord_contract.get("candidate_container_eligible")
            if "candidate_container_eligible" in ord_contract
            else raw.get("candidate_container_eligible"),
            "candidate_container_eligible",
            default=None,
        )
        build_container_eligible = _optional_bool(
            ord_contract.get("build_container_eligible")
            if "build_container_eligible" in ord_contract
            else raw.get("build_container_eligible"),
            "build_container_eligible",
            default=None,
        )

        host_docker_targets_set: set[str] = set()
        host_docker_targets_set.update(_normalize_target_list(raw.get("host_docker_targets"), "host_docker_targets"))
        host_docker_targets_set.update(
            _normalize_target_list(raw.get("ordinary_host_docker_targets"), "ordinary_host_docker_targets")
        )
        env_placement = raw.get("ordinary_environment_placement")
        if env_placement is not None:
            if not isinstance(env_placement, Mapping):
                raise NormalizationError("ordinary_environment_placement must be an object")
            env_targets = env_placement.get("targets", [])
            if not isinstance(env_targets, list):
                raise NormalizationError("ordinary_environment_placement.targets must be a list")
            for row in env_targets:
                if not isinstance(row, Mapping):
                    raise NormalizationError("ordinary_environment_placement.targets entries must be objects")
                req_host = row.get("requires_host")
                if type(req_host) is not bool:
                    raise NormalizationError("ordinary_environment_placement target requires boolean requires_host")
                if req_host:
                    host_docker_targets_set.add(
                        _normalize_target_identity(row, "ordinary_environment_placement.targets")
                    )

        host_docker_partitions = _optional_str_list(
            ord_contract.get("host_docker_partitions")
            if "host_docker_partitions" in ord_contract
            else raw.get("host_docker_partitions"),
            "host_docker_partitions",
        )
        required_fixtures = _optional_str_list(
            ord_contract.get("required_host_docker_wasm_fixtures")
            if "required_host_docker_wasm_fixtures" in ord_contract
            else raw.get("required_host_docker_wasm_fixtures"),
            "required_host_docker_wasm_fixtures",
        )
        deferred_fixtures = _optional_str_list(
            ord_contract.get("deferred_host_docker_wasm_fixtures")
            if "deferred_host_docker_wasm_fixtures" in ord_contract
            else raw.get("deferred_host_docker_wasm_fixtures"),
            "deferred_host_docker_wasm_fixtures",
        )

        test_policy_changed = bool(
            _optional_bool(raw.get("test_policy_changed"), "test_policy_changed", default=False)
        )
        test_policy_paths = _optional_str_list(raw.get("test_policy_paths"), "test_policy_paths")

        evidence_raw = (
            raw.get("compile_unit_evidence")
            if "compile_unit_evidence" in raw
            else ord_contract.get("compile_unit_evidence")
        )
        compile_unit_evidence = _normalize_compile_unit_evidence(evidence_raw)

        cache_raw = (
            raw.get("cache_identities")
            if "cache_identities" in raw
            else ord_contract.get("cache_identities")
        )
        cache_identities = _normalize_cache_identities(cache_raw)

        zero_yaml_drift = bool(
            _optional_bool(raw.get("zero_yaml_drift"), "zero_yaml_drift", default=True)
        )

        source_sha = str(raw.get("source_sha") or arch.get("source") or "")
        tested_sha = str(raw.get("tested_sha") or arch.get("tested") or "")
        policy_sha = str(raw.get("policy_sha") or arch.get("base") or "")

        rejection_reason = None
        if is_rejected:
            rejection_reason = str(raw.get("rejection_reason") or raw.get("failure_reason") or "rejected by planner")

        return {
            "schema_version": CANONICAL_OUTPUT_SCHEMA_VERSION,
            "sample_id": sample_id,
            "carrier_kind": carrier_kind,
            "engine_version": engine_version,
            "status": "rejected" if is_rejected else "ok",
            "failure_reason": None,
            "rejected": is_rejected,
            "rejection_reason": rejection_reason,
            "scope": scope,
            "groups": groups,
            "selected_packages": selected_packages,
            "required_wasm_packages": required_wasm_packages,
            "affected_packages": affected_packages,
            "ordinary_execution_mode": exec_mode,
            "ordinary_partitions": ordinary_partitions,
            "ordinary_fast_targets": ordinary_fast_targets,
            "candidate_container_eligible": candidate_container_eligible,
            "build_container_eligible": build_container_eligible,
            "host_docker_targets": sorted(host_docker_targets_set),
            "host_docker_partitions": host_docker_partitions,
            "required_host_docker_wasm_fixtures": required_fixtures,
            "deferred_host_docker_wasm_fixtures": deferred_fixtures,
            "workspace_support_profiles": workspace_support_profiles,
            "workspace_support_host_profiles": workspace_support_host_profiles,
            "workspace_support_image_profiles": workspace_support_image_profiles,
            "architecture_mode": arch_mode,
            "architecture_packages": arch_packages,
            "test_policy_changed": test_policy_changed,
            "test_policy_paths": test_policy_paths,
            "compile_unit_evidence": compile_unit_evidence,
            "cache_identities": cache_identities,
            "zero_yaml_drift": zero_yaml_drift,
            "source_sha": source_sha,
            "tested_sha": tested_sha,
            "policy_sha": policy_sha,
        }
    except NormalizationError as exc:
        return _incomplete_output(
            sample_id,
            carrier_kind=carrier_kind,
            engine_version=engine_version,
            failure_reason=str(exc),
        )


def normalize_v0_planner_output(
    sample_id: str,
    raw: dict[str, Any],
    *,
    engine_version: str = "0.1.0",
) -> dict[str, Any]:
    """Normalize legacy scripts/plan-rust-required-scope.py output into PlannerReplayOutputV1."""
    return normalize_replay_output(
        sample_id,
        raw,
        default_carrier_kind="python-v0",
        default_engine_version=engine_version,
        force_carrier_kind="python-v0",
    )
