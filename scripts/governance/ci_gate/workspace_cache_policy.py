"""Declarative workspace-cache family, admission, and writer policy for oasis7-ci workspace-cache."""
from __future__ import annotations

import json
import sys
from typing import Any


WORKSPACE_CACHE_POLICY: dict[str, Any] = {
    "schema_version": 1,
    "main_ref": "refs/heads/main",
    "cache_schema": 2,
    "ordinary_restore_contract": 2,
    "dependency_rotation_headroom_bytes": 5 * (1024 ** 3) // 2,
    "workflows": [
        ".github/workflows/rust.yml",
        ".github/workflows/rust-full.yml",
    ],
    "ordinary_extra_workflows": [
        ".github/workflows/ordinary-cache.yml",
    ],
    "dependency_reserve_workflows": [
        ".github/workflows/rust.yml",
        ".github/workflows/rust-full.yml",
        ".github/workflows/ordinary-cache.yml",
        ".github/workflows/rust-cache.yml",
    ],
    "ordinary_retry_job": "ordinary-cache-retry",
    "writers": {
        "ordinary": "oasis7-test-build-trusted",
        "formal": "formal-test-build-trusted",
        "formal-debug": "formal-debug-build-trusted",
        "formal-endpoint": "formal-endpoint-build-trusted",
    },
    "versions": {
        "ordinary": "v2",
        "formal": "v3",
        "formal-debug": "v1",
        "formal-endpoint": "v1",
        "ecs": "v2",
    },
    "families": {
        "formal": {
            "max_upload_bytes": 1024 ** 3,
            "staging_bytes": 8 * (1024 ** 3),
            "keep_generations": 2,
        },
        "formal-debug": {
            "max_upload_bytes": 768 * (1024 ** 2),
            "staging_bytes": 6 * (1024 ** 3),
            "keep_generations": 2,
        },
        "formal-endpoint": {
            "max_upload_bytes": 256 * (1024 ** 2),
            "staging_bytes": 2 * (1024 ** 3),
            "keep_generations": 2,
        },
        "ordinary": {
            "max_upload_bytes": 5 * (1024 ** 3) // 4,
            "staging_bytes": 11 * (1024 ** 3),
            "keep_generations": 2,
        },
        "ecs": {
            "max_upload_bytes": 3 * (1024 ** 3) // 2,
            "staging_bytes": 6 * (1024 ** 3),
            "keep_generations": 2,
            "migration_generations": 4,
        },
    },
    "pre_writer_jobs": [
        "periodic-admission",
        "main-fast-admission",
        "select",
    ],
    "active_writer_pipeline_jobs": [
        "oasis7-test-build-trusted",
        "ordinary-dependency-warmup",
        "cache-bootstrap-maintenance",
        "cache-maintenance",
        "ordinary-cache-retry",
    ],
    "formal_trusted_writer_jobs": [
        "formal-debug-build-trusted",
        "formal-endpoint-build-trusted",
    ],
    "component_profile_prefixes": {
        "native": "ci-rust-build-components-",
        "net": "ci-rust-wasm-build-",
        "support": "ci-rust-package-runtime-",
        "viewer": "ci-rust-viewer-",
    },
    "dependency_writer_prefixes": {
        "ordinary-dependency-warmup": "ci-ordinary-image-",
        "web-wasm-cache": "ci-rust-release-web-",
        "windows-qualification-cache": "ci-rust-windows-",
        "formal-debug-build-trusted": "ci-formal-debug-",
        "formal-endpoint-build-trusted": "ci-formal-endpoint-",
    },
}


def dump_workspace_cache_policy_json() -> str:
    return json.dumps(WORKSPACE_CACHE_POLICY, indent=2, sort_keys=True) + "\n"


if __name__ == "__main__":
    sys.stdout.write(dump_workspace_cache_policy_json())
