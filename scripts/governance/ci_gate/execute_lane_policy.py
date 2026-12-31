"""Declarative execute-lane policy for oasis7-ci execute-lane."""
from __future__ import annotations

import json
import sys
from typing import Any

EXECUTE_LANE_POLICY: dict[str, Any] = {
    "schema_version": 1,
    "required_group": "oasis7_required",
    "required_packages_key": "oasis7_required_packages",
    "required_wasm_packages_key": "oasis7_required_wasm_packages",
    "umbrella_root_package": "oasis7",
    "baseline_group": "rust_baseline",
    "distfs_group": "distfs",
    "workspace_support_group": "workspace_support",
    "formal_group": "formal_process",
    "formal_core_groups": [
        "rust_baseline",
        "oasis7_required",
        "consensus",
        "distfs",
        "node",
        "net",
    ],
    "formal_shards": [
        "runtime-protocol",
        "world-history",
        "healthy-set",
        "storage-recovery",
        "lifecycle-cli",
    ],
    "formal_select_job": "select",
    "formal_builder_jobs": [
        "formal-test-build",
        "formal-test-build-trusted",
    ],
    "formal_runner_job": "formal-process-tests",
    "default_baseline_checks": ["standalone_tool_lockfiles"],
    "deferred_formal_binaries": ["execution-bridge-tests", "runtime-tests"],
    "expanded_policy_features": ["wasmtime", "viewer_live_integration"],
}


def dump_execute_lane_policy_json() -> str:
    return json.dumps(EXECUTE_LANE_POLICY, indent=2, sort_keys=True) + "\n"


if __name__ == "__main__":
    sys.stdout.write(dump_execute_lane_policy_json())
