#!/usr/bin/env bash

# Only combined bundles include the supervised session worker.
bundle_playtest_server_mode() {
  if [[ "$(uname -s)" == Linux && ( -n "${OASIS7_LOCAL_WORLD_DIR:-}" || -n "${OASIS7_LOCAL_NODE_CONFIG:-}" ) ]]; then
    printf '%s\n' managed
  else
    printf '%s\n' combined
  fi
}

bundle_manifest_filename() {
  printf '%s\n' '.oasis7-bundle-manifest.json'
}

bundle_manifest_path() {
  local bundle_dir=$1
  printf '%s/%s\n' "$bundle_dir" "$(bundle_manifest_filename)"
}

bundle_source_metadata_json() {
  local repo_root=$1
  python3 - "$repo_root" <<'PY'
from __future__ import annotations

import hashlib
import json
import re
import sys
import tomllib
from pathlib import Path

repo_root = Path(sys.argv[1]).resolve()
base_scope = [
    "Cargo.toml",
    "Cargo.lock",
    "crates/oasis7_chain_entry/Cargo.toml",
    "crates/oasis7_chain_entry/src",
    "crates/oasis7_chain_runtime/Cargo.toml",
    "crates/oasis7_chain_runtime/src",
    "crates/oasis7_chain_execution_bridge/Cargo.toml",
    "crates/oasis7_chain_execution_bridge/src",
    "crates/oasis7_chain_node_lifecycle/Cargo.toml",
    "crates/oasis7_chain_node_lifecycle/src",
    "crates/oasis7_chain_http_host/Cargo.toml",
    "crates/oasis7_chain_http_host/src",
    "crates/oasis7_chain_node_ops/Cargo.toml",
    "crates/oasis7_chain_node_ops/src",
    "crates/oasis7_chain_host_services/Cargo.toml",
    "crates/oasis7_chain_host_services/src"
        "crates/oasis7_chain_live_services/Cargo.toml"
        "crates/oasis7_chain_live_services/src",
    "crates/oasis7_launcher_backend/Cargo.toml",
    "crates/oasis7_launcher_backend/src",
    "crates/oasis7_hosted_access/Cargo.toml",
    "crates/oasis7_hosted_access/src",
    "crates/oasis7_cas/Cargo.toml",
    "crates/oasis7_cas/src",
    "crates/oasis7_formal_bft/Cargo.toml",
    "crates/oasis7_formal_bft/src",
    "crates/oasis7_formal_execution/Cargo.toml",
    "crates/oasis7_formal_execution/src",
    "crates/oasis7_formal_incremental/Cargo.toml",
    "crates/oasis7_formal_incremental/src",
    "crates/oasis7_formal_protocol/Cargo.toml",
    "crates/oasis7_formal_protocol/src",
    "crates/oasis7_client_storage/Cargo.toml",
    "crates/oasis7_client_storage/src",
    "crates/oasis7_world_state/Cargo.toml",
    "crates/oasis7_world_state/src",
    "crates/oasis7_world_state_control/Cargo.toml",
    "crates/oasis7_world_state_control/src",
    "crates/oasis7_world_state_effects/Cargo.toml",
    "crates/oasis7_world_state_effects/src",
    "crates/oasis7_world_state_owned_graph/Cargo.toml",
    "crates/oasis7_world_state_owned_graph/src",
    "crates/oasis7_world_state_records/Cargo.toml",
    "crates/oasis7_world_state_records/src",
    "crates/oasis7_world_state_publications/Cargo.toml",
    "crates/oasis7_world_state_publications/src",
    "crates/oasis7_world_state_rules/Cargo.toml",
    "crates/oasis7_world_state_rules/src",
    "crates/oasis7_world_incremental/Cargo.toml",
    "crates/oasis7_world_incremental/src",
    "crates/oasis7_world_incremental_core/Cargo.toml",
    "crates/oasis7_world_incremental_core/src",
    "crates/oasis7_world_incremental_runtime/Cargo.toml",
    "crates/oasis7_world_incremental_runtime/src",
    "crates/oasis7_world_incremental_domains/Cargo.toml",
    "crates/oasis7_world_incremental_domains/src",
    "crates/oasis7_world_gameplay_projection/Cargo.toml",
    "crates/oasis7_world_gameplay_projection/src",
    "crates/oasis7_world_projection/Cargo.toml",
    "crates/oasis7_world_projection/src",
    "crates/oasis7_runtime/Cargo.toml",
    "crates/oasis7_runtime/src",
    "crates/oasis7_runtime_kernel/Cargo.toml",
    "crates/oasis7_runtime_kernel/src",
    "crates/oasis7_runtime_paged_plan/Cargo.toml",
    "crates/oasis7_runtime_paged_plan/src",
    "crates/oasis7_runtime_paged_domain_steps/Cargo.toml",
    "crates/oasis7_runtime_paged_domain_steps/src",
    "crates/oasis7_world_service/Cargo.toml",
    "crates/oasis7_world_service/src",
    "crates/oasis7_simulator/Cargo.toml",
    "crates/oasis7_simulator/src",
    "crates/oasis7_simulator/scenarios",
    "crates/oasis7_browser_game_client",
    "crates/oasis7_client_api",
    "crates/oasis7_task_read_api",
    "crates/oasis7_client_gateway",
    "crates/oasis7_agent_api",
    "crates/oasis7_wasm_abi",
    "crates/oasis7_game_client_formal_verifier/Cargo.toml",
    "crates/oasis7_game_client_formal_verifier/src",
    "crates/oasis7_game_client_formal/Cargo.toml",
    "crates/oasis7_game_client_formal/src",
    "crates/oasis7_game_client_identity/Cargo.toml",
    "crates/oasis7_game_client_identity/src",
    "crates/oasis7_game_client_sdk/Cargo.toml",
    "crates/oasis7_game_client_sdk/src",
    "crates/oasis7_game_client_dev_test/Cargo.toml",
    "crates/oasis7_game_client_dev_test/src",
    "crates/oasis7_game_client/Cargo.toml",
    "crates/oasis7_game_client/src",
    "crates/oasis7_wasm_materializer/Cargo.toml",
    "crates/oasis7_wasm_materializer/src",
    "crates/oasis7_observability/Cargo.toml",
    "crates/oasis7_observability/src",
    "crates/oasis7_viewer_runtime/Cargo.toml",
    "crates/oasis7_viewer_runtime/src",
    "crates/oasis7_ops_tools/Cargo.toml",
    "crates/oasis7_ops_tools/src",
    "crates/oasis7_provider_tools/Cargo.toml",
    "crates/oasis7_provider_tools/src",
    "crates/oasis7_provider_decision/Cargo.toml",
    "crates/oasis7_provider_decision/src",
    "crates/oasis7_runtime_agent_host/Cargo.toml",
    "crates/oasis7_runtime_agent_host/src",
    "crates/oasis7_runtime_host/Cargo.toml",
    "crates/oasis7_runtime_host/src",
    "crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher.rs",
    "crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher",
    "crates/oasis7_ops_tools/src/bin/oasis7_governance_registry_import.rs",
    "crates/oasis7_ops_tools/src/bin/oasis7_governance_registry_audit.rs",
    "crates/oasis7_proto/Cargo.toml",
    "crates/oasis7_proto/src",
    "crates/oasis7_viewer/viewer.html",
    "crates/oasis7_viewer/viewer_first_agent_claim_evidence.html",
    "crates/oasis7_viewer/package.json",
    "crates/oasis7_viewer/package-lock.json",
    "crates/oasis7_viewer/vite.software-safe.config.mjs",
    "crates/oasis7_viewer/scripts",
    "crates/pixel_world_bridge/Cargo.toml",
    "crates/pixel_world_bridge/src",
    "crates/oasis7_viewer/software_safe_src",
    "crates/oasis7_viewer/favicon.ico",
    "scripts/build-game-launcher-bundle.sh",
    "scripts/package-provision-local-gateway.py",
    "scripts/package-native-stage.py",
    "scripts/copy-viewer-web-dist.sh",
    "scripts/viewer-web-dist-contract.sh",
    "scripts/service-readback",
]


def discover_bundled_cargo_closure_scope(root: Path) -> list[str]:
    root_manifest = root / "Cargo.toml"
    if not root_manifest.is_file():
        return []
    try:
        ws_toml = tomllib.loads(root_manifest.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError):
        return []

    ws_deps = ws_toml.get("workspace", {}).get("dependencies", {})
    ws_members = ws_toml.get("workspace", {}).get("members", [])
    ws_exclude = set(ws_toml.get("workspace", {}).get("exclude", []))

    pkg_by_name: dict[str, tuple[Path, dict]] = {}
    pkg_by_dir: dict[Path, str] = {}
    for pattern in ws_members:
        dirs = sorted(root.glob(pattern)) if any(ch in pattern for ch in "*?[") else [root / pattern]
        for crate_dir in dirs:
            try:
                rel = crate_dir.resolve().relative_to(root).as_posix()
            except ValueError:
                continue
            manifest = crate_dir / "Cargo.toml"
            if rel in ws_exclude or not manifest.is_file():
                continue
            try:
                pkg_toml = tomllib.loads(manifest.read_text(encoding="utf-8"))
            except (OSError, tomllib.TOMLDecodeError):
                continue
            name = pkg_toml.get("package", {}).get("name")
            if isinstance(name, str) and name:
                resolved_dir = crate_dir.resolve()
                pkg_by_name[name] = (resolved_dir, pkg_toml)
                pkg_by_dir[resolved_dir] = name

    bundled_roots = (
        "oasis7_chain_entry",
        "oasis7_chain_runtime",
        "oasis7_chain_execution_bridge",
        "oasis7_chain_node_lifecycle",
        "oasis7_chain_http_host",
        "oasis7_launcher_backend",
        "oasis7_runtime_host",
        "oasis7_ops_tools",
        "oasis7_provider_tools",
        "oasis7_viewer_runtime",
        "oasis7_game_client_formal_verifier",
        "oasis7_game_client_formal",
        "oasis7_game_client_identity",
        "oasis7_game_client_sdk",
        "oasis7_game_client_dev_test",
        "oasis7_game_client",
        "pixel_world_bridge",
        "oasis7_browser_game_client",
    )
    queue = [pkg for pkg in bundled_roots if pkg in pkg_by_name]
    visited: set[str] = set(queue)

    def iter_non_dev_dep_tables(pkg_toml: dict):
        yield pkg_toml.get("dependencies", {})
        yield pkg_toml.get("build-dependencies", {})
        targets = pkg_toml.get("target", {})
        if isinstance(targets, dict):
            for target_tbl in targets.values():
                if isinstance(target_tbl, dict):
                    yield target_tbl.get("dependencies", {})
                    yield target_tbl.get("build-dependencies", {})

    while queue:
        pkg_name = queue.pop(0)
        crate_dir, pkg_toml = pkg_by_name[pkg_name]
        for dep_tbl in iter_non_dev_dep_tables(pkg_toml):
            if not isinstance(dep_tbl, dict):
                continue
            for dep_key, spec in dep_tbl.items():
                if not isinstance(spec, dict):
                    continue
                dep_rel_path = spec.get("path")
                base_dir = crate_dir
                if dep_rel_path is None and spec.get("workspace") is True:
                    ws_key = spec.get("package") or dep_key
                    inh = ws_deps.get(dep_key) if isinstance(ws_deps.get(dep_key), dict) else ws_deps.get(ws_key)
                    if isinstance(inh, dict):
                        dep_rel_path = inh.get("path")
                        base_dir = root
                if not isinstance(dep_rel_path, str):
                    continue
                target_dir = (base_dir / dep_rel_path).resolve()
                target_pkg = pkg_by_dir.get(target_dir)
                if target_pkg and target_pkg not in visited:
                    visited.add(target_pkg)
                    queue.append(target_pkg)

    extra_entries: list[str] = []
    for pkg_name in sorted(visited):
        crate_dir, _ = pkg_by_name[pkg_name]
        rel_dir = crate_dir.relative_to(root).as_posix()
        extra_entries.append(f"{rel_dir}/Cargo.toml")
        extra_entries.append(f"{rel_dir}/src")
        if (crate_dir / "build.rs").is_file():
            extra_entries.append(f"{rel_dir}/build.rs")
    return extra_entries


seen_scope: set[str] = set()
scope: list[str] = []
for item in [*base_scope, *discover_bundled_cargo_closure_scope(repo_root)]:
    if item not in seen_scope:
        seen_scope.add(item)
        scope.append(item)

skip_dir_parts = {"node_modules", "target", ".git", "__pycache__"}
files: list[Path] = []
for entry in scope:
    path = repo_root / entry
    if path.is_dir():
        files.extend(
            sorted(
                candidate
                for candidate in path.rglob("*")
                if candidate.is_file()
                and not any(part in skip_dir_parts for part in candidate.relative_to(path).parts)
            )
        )
    elif path.is_file():
        files.append(path)

unique_files = sorted({candidate.resolve() for candidate in files})
hasher = hashlib.sha256()
latest_mtime_ns = 0
latest_rel = ""
for candidate in unique_files:
    rel = candidate.relative_to(repo_root).as_posix()
    hasher.update(rel.encode("utf-8"))
    hasher.update(b"\0")
    hasher.update(candidate.read_bytes())
    hasher.update(b"\0")
    stat = candidate.stat()
    if stat.st_mtime_ns >= latest_mtime_ns:
        latest_mtime_ns = stat.st_mtime_ns
        latest_rel = rel

viewer_proto = (repo_root / "crates/oasis7_proto/src/viewer.rs").read_text(encoding="utf-8")
match = re.search(r"pub const VIEWER_PROTOCOL_VERSION: u32 = (\d+);", viewer_proto)
viewer_protocol_version = int(match.group(1)) if match else None

print(json.dumps(
    {
        "sourceFingerprint": hasher.hexdigest(),
        "sourceFileCount": len(unique_files),
        "sourceLatestPath": latest_rel,
        "sourceLatestMtimeNs": latest_mtime_ns,
        "viewerProtocolVersion": viewer_protocol_version,
        "sourceScope": scope,
    },
    ensure_ascii=False,
))
PY
}

bundle_write_manifest() {
  local repo_root=$1
  local bundle_dir=$2
  local build_profile=${3:-}
  local target_triple=${4:-}
  local metadata_json manifest_path
  metadata_json=$(bundle_source_metadata_json "$repo_root")
  manifest_path=$(bundle_manifest_path "$bundle_dir")
  python3 - "$metadata_json" "$bundle_dir" "$manifest_path" "$build_profile" "$target_triple" "${5:-}" <<'PY'
from __future__ import annotations

import hashlib
import json
import time
import sys
from pathlib import Path

source_metadata = json.loads(sys.argv[1])
bundle_dir = Path(sys.argv[2]).resolve()
manifest_path = Path(sys.argv[3]).resolve()
build_profile = sys.argv[4].strip()
target_triple = sys.argv[5].strip()


def hash_first(pattern: str) -> tuple[str | None, str | None]:
    matches = sorted(bundle_dir.glob(pattern))
    if not matches:
        return None, None
    candidate = matches[0]
    digest = hashlib.sha256(candidate.read_bytes()).hexdigest()
    return candidate.relative_to(bundle_dir).as_posix(), digest

def hash_exact(rel_path: str) -> tuple[str | None, str | None]:
    candidate = bundle_dir / rel_path
    if not candidate.is_file():
        return None, None
    digest = hashlib.sha256(candidate.read_bytes()).hexdigest()
    return candidate.relative_to(bundle_dir).as_posix(), digest

viewer_index_path, viewer_index_sha256 = hash_exact("web/index.html")
viewer_js_path, viewer_js_sha256 = hash_exact("web/viewer.js")
viewer_wasm_path, viewer_wasm_sha256 = hash_first("web/*.wasm")
pixel_world_runtime_module_path, pixel_world_runtime_module_sha256 = hash_exact(
    "web/pixel-world-bridge/pixel_world_bridge.js"
)
pixel_world_webgl2_runtime_module_path, pixel_world_webgl2_runtime_module_sha256 = hash_exact(
    "web/pixel-world-bridge/webgl2/pixel_world_bridge.js"
)
pixel_world_webgl2_bindgen_js_path, pixel_world_webgl2_bindgen_js_sha256 = hash_exact(
    "web/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen.js"
)
pixel_world_webgl2_bindgen_wasm_path, pixel_world_webgl2_bindgen_wasm_sha256 = hash_exact(
    "web/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm"
)
browser_game_js_path, browser_game_js_sha256 = hash_exact("web/browser-game-client/oasis7_browser_game_client.js")
browser_game_wasm_path, browser_game_wasm_sha256 = hash_exact("web/browser-game-client/oasis7_browser_game_client_bg.wasm")

manifest = {
    "bundleSchemaVersion": 1,
    "generatedAtUnixMs": int(time.time() * 1000),
    **source_metadata,
    "assets": {
        "browserGameClientJsPath": browser_game_js_path,
        "browserGameClientJsSha256": browser_game_js_sha256,
        "browserGameClientWasmPath": browser_game_wasm_path,
        "browserGameClientWasmSha256": browser_game_wasm_sha256,
        "viewerIndexPath": viewer_index_path,
        "viewerIndexSha256": viewer_index_sha256,
        "viewerJsPath": viewer_js_path,
        "viewerJsSha256": viewer_js_sha256,
        "viewerWasmPath": viewer_wasm_path,
        "viewerWasmSha256": viewer_wasm_sha256,
        "pixelWorldRuntimeModulePath": pixel_world_runtime_module_path,
        "pixelWorldRuntimeModuleSha256": pixel_world_runtime_module_sha256,
        "pixelWorldWebgl2RuntimeModulePath": pixel_world_webgl2_runtime_module_path,
        "pixelWorldWebgl2RuntimeModuleSha256": pixel_world_webgl2_runtime_module_sha256,
        "pixelWorldWebgl2BindgenJsPath": pixel_world_webgl2_bindgen_js_path,
        "pixelWorldWebgl2BindgenJsSha256": pixel_world_webgl2_bindgen_js_sha256,
        "pixelWorldWebgl2BindgenWasmPath": pixel_world_webgl2_bindgen_wasm_path,
        "pixelWorldWebgl2BindgenWasmSha256": pixel_world_webgl2_bindgen_wasm_sha256,
    },
}
for retired in ("oasis7_service_gateway", "oasis7_service_gateway.exe"):
    path = bundle_dir / "bin" / retired
    if path.exists() or path.is_symlink():
        raise SystemExit(f"retired service gateway: {retired}")
if sys.argv[6]:
    manifest["serverMode"] = sys.argv[6]
    workers = [bundle_dir / "bin" / name for name in ("oasis7_session_worker", "oasis7_session_worker.exe")]
    installed = [path for path in workers if path.exists() or path.is_symlink()]
    if len(installed) != int(sys.argv[6] == "combined"):
        raise SystemExit("session worker does not match bundle server mode")
    for worker in installed:
        if ((bundle_dir / "bin").is_symlink() or worker.is_symlink() or not worker.is_file()
                or not worker.stat().st_size or (worker.suffix != ".exe" and
                (not worker.stat().st_mode & 0o100 or worker.stat().st_mode & 0o7022))):
            raise SystemExit("expected a regular session worker")
        manifest["assets"]["sessionWorkerPath"] = worker.relative_to(bundle_dir).as_posix()
        with worker.open("rb") as stream:
            manifest["assets"]["sessionWorkerSha256"] = hashlib.file_digest(stream, "sha256").hexdigest()
if build_profile:
    manifest["buildProfile"] = build_profile
if target_triple:
    manifest["targetTriple"] = target_triple
manifest_path.write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
PY
}

bundle_check_freshness() {
  local repo_root=$1
  local bundle_dir=$2
  local requested_profile=${3:-}
  local requested_target_triple=${4:-}
  local manifest_path current_json
  manifest_path=$(bundle_manifest_path "$bundle_dir")
  if [[ ! -f "$manifest_path" ]]; then
    echo "bundle freshness manifest missing: $manifest_path" >&2
    return 1
  fi
  current_json=$(bundle_source_metadata_json "$repo_root")
  python3 - "$manifest_path" "$current_json" "$requested_profile" "$requested_target_triple" "${5:-}" <<'PY'
from __future__ import annotations

import hashlib
import json
import sys
from pathlib import Path

manifest_path = Path(sys.argv[1])
bundle_dir = manifest_path.parent
manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
current = json.loads(sys.argv[2])
requested_profile = sys.argv[3].strip()
requested_target_triple = sys.argv[4].strip()
errors: list[str] = []
if manifest.get("sourceFingerprint") != current.get("sourceFingerprint"):
    errors.append(
        "source fingerprint drift "
        f"(bundle latest={manifest.get('sourceLatestPath')}, current latest={current.get('sourceLatestPath')})"
    )
if manifest.get("viewerProtocolVersion") != current.get("viewerProtocolVersion"):
    errors.append(
        "viewer protocol version drift "
        f"(bundle={manifest.get('viewerProtocolVersion')}, current={current.get('viewerProtocolVersion')})"
    )
if requested_profile and manifest.get("buildProfile") != requested_profile:
    errors.append(
        "bundle profile drift "
        f"(bundle={manifest.get('buildProfile')}, requested={requested_profile})"
    )
if requested_target_triple and manifest.get("targetTriple") != requested_target_triple:
    errors.append(
        "bundle target drift "
        f"(bundle={manifest.get('targetTriple')}, requested={requested_target_triple})"
    )
if sys.argv[5] and manifest.get("serverMode") != sys.argv[5]:
    errors.append(f"bundle server mode drift (bundle={manifest.get('serverMode')}, requested={sys.argv[5]})")
assets = manifest.get("assets") or {}
if "serviceGatewayPath" in assets or "serviceGatewaySha256" in assets:
    raise SystemExit("retired service gateway metadata")
for retired in ("oasis7_service_gateway", "oasis7_service_gateway.exe"):
    path = bundle_dir / "bin" / retired
    if path.exists() or path.is_symlink():
        raise SystemExit(f"retired service gateway: {retired}")
if manifest.get("serverMode"):
    expected_worker = assets.get("sessionWorkerPath")
    candidates = ("bin/oasis7_session_worker", "bin/oasis7_session_worker.exe")
    if manifest["serverMode"] == "combined":
        if expected_worker not in candidates or (bundle_dir / "bin").is_symlink():
            raise SystemExit("invalid combined bundle session worker path")
    elif manifest["serverMode"] != "managed" or expected_worker or assets.get("sessionWorkerSha256"):
        raise SystemExit("invalid bundle server mode or unexpected session worker metadata")
    for name in candidates:
        path = bundle_dir / name
        expected = manifest["serverMode"] == "combined" and expected_worker == name
        if path.is_symlink() or path.exists() != expected:
            raise SystemExit(f"unexpected or missing session worker: {name}")
        if expected and not name.endswith(".exe") and (not path.stat().st_mode & 0o100 or path.stat().st_mode & 0o7022):
            raise SystemExit(f"session worker not executable: {name}")
for name, expected in {
    "browserGameClientJsPath": "web/browser-game-client/oasis7_browser_game_client.js",
    "browserGameClientWasmPath": "web/browser-game-client/oasis7_browser_game_client_bg.wasm",
}.items():
    if assets.get(name) != expected:
        errors.append(f"bundle asset drift: required protocol asset {expected} missing from manifest")
for path_key, rel_path in sorted(assets.items()):
    if not path_key.endswith("Path") or not rel_path:
        continue
    sha_key = path_key[:-4] + "Sha256"
    expected_sha = assets.get(sha_key)
    if not expected_sha:
        errors.append(f"bundle asset drift: {rel_path} missing manifest {sha_key}")
        continue
    asset_path = bundle_dir / rel_path
    if not asset_path.is_file():
        errors.append(f"bundle asset drift: {rel_path} missing")
        continue
    with asset_path.open("rb") as stream:
        actual_sha = hashlib.file_digest(stream, "sha256").hexdigest()
    if actual_sha != expected_sha:
        errors.append(
            f"bundle asset drift: {rel_path} sha256 mismatch "
            f"(bundle={expected_sha}, current={actual_sha})"
        )
if errors:
    print("bundle is stale relative to current workspace: " + "; ".join(errors))
    sys.exit(1)
print("bundle freshness ok")
PY
}
