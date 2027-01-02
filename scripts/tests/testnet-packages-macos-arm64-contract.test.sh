#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORKFLOW="$ROOT_DIR/.github/workflows/testnet-packages.yml"

python3 - "$WORKFLOW" "$ROOT_DIR/scripts/package-platform-matrix.py" <<'PY'
from pathlib import Path
import json
import re
import subprocess
import sys

workflow = Path(sys.argv[1]).read_text(encoding="utf-8")
matrix_script = Path(sys.argv[2])
assert "INPUT_SCOPE: ${{ inputs.package_scope }}" in workflow, "package scope must enter shell through env"
assert 'scripts/package-platform-matrix.py --profile testnet --scope "$INPUT_SCOPE" --github-output "$GITHUB_OUTPUT"' in workflow
assert "matrix: ${{ steps.plan.outputs.matrix }}" in workflow
assert "matrix: ${{ fromJSON(needs.plan.outputs.matrix) }}" in workflow


def scope_entries(scope: str) -> list[dict[str, str]]:
    result = subprocess.run([sys.executable, str(matrix_script), "--profile", "testnet", "--scope", scope],
                            capture_output=True, text=True, check=True)
    return json.loads(result.stdout)["include"]


linux = {"os": "ubuntu-24.04", "platform": "linux-x64",
         "asset_name": "oasis7-linux-x64.deb", "target_triple": "native"}
mac_x64 = {"os": "macos-14", "platform": "macos-x64",
           "asset_name": "oasis7-macos-x64.dmg", "target_triple": "x86_64-apple-darwin"}
mac_arm64 = {"os": "macos-14", "platform": "macos-arm64",
             "asset_name": "oasis7-macos-arm64.dmg", "target_triple": "aarch64-apple-darwin"}
windows = {"os": "windows-2022", "platform": "windows-x64",
           "asset_name": "oasis7-windows-x64.exe", "target_triple": "native"}
assert scope_entries("linux_only") == [linux]
assert scope_entries("linux_macos_x64") == [linux, mac_x64]
assert scope_entries("all_existing") == [linux, mac_x64, windows]
assert scope_entries("linux_macos_arm64") == [linux, mac_arm64]
for invalid in ("", "linux_macos_arm64; echo unsafe", "linux_windows", "ALL"):
    result = subprocess.run([sys.executable, str(matrix_script), "--profile", "testnet", "--scope", invalid],
                            capture_output=True, text=True)
    assert result.returncode != 0, "unknown Testnet scope accepted"
for profile in ("release", "mainnet"):
    result = subprocess.run([sys.executable, str(matrix_script), "--profile", profile,
                             "--scope", "linux_only"], capture_output=True)
    assert result.returncode != 0, "Testnet scope accepted for publishing workflow"


validation = re.search(
    r"^      - name: Validate bundle entrypoints\n(?P<body>.*?)(?=^      - name: |\Z)",
    workflow,
    re.MULTILINE | re.DOTALL,
)
assert validation, "missing bundle entrypoint validation step"
validation_body = validation.group("body")
assert "canonical_only_web" not in workflow
assert "--canonical-only" not in validation_body
assert "./scripts/validate-release-platform-entrypoints.sh \\\n" in validation_body, (
    "Testnet Packages must invoke the shared canonical release entrypoint validator directly"
)
PY

# Use real Mach-O headers and real file(1), not a mocked classification string.
# Keep the bundle path named macos-arm64 so file(1)'s filename prefix cannot
# satisfy the expected architecture for the wrong payload.
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/oasis7-package-arm64.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT
bundle="$TMP_DIR/macos-arm64"
python3 - "$bundle" <<'PY'
import struct
import sys
from pathlib import Path

bundle = Path(sys.argv[1])
for rel, contents in {
    "web/index.html": '<script src="./viewer.js"></script>',
    "web/viewer.html": '<script src="./viewer.js"></script>',
    "web/viewer.js": "/* viewer */",
    "web/viewer_first_agent_claim_evidence.html": "claim",
    "web/viewer_base.css": "/* css */",
    "web/viewer_base_tokens.css": "/* css */",
    "web/viewer_base_visual_fixtures.css": "/* css */",
    "web/viewer_base_shell_surfaces.css": "/* css */",
    "web/viewer_base_cards.css": "/* css */",
    "web/viewer_base_layout.css": "/* css */",
    "web/viewer_base_stage_controls.css": "/* css */",
    "web/viewer_base_components.css": "/* css */",
    "web/viewer_base_overlays.css": "/* css */",
    "web/viewer_terminal_shell.css": "/* css */",
    "web/viewer_terminal_shell_base.css": "/* css */",
    "web/viewer_terminal_shell_panels.css": "/* css */",
    "web/favicon.ico": "icon",
    "web/pixel-world-bridge/pixel_world_bridge.js": "bridge",
    "web/browser-game-client/oasis7_browser_game_client.js": "client",
    "web/browser-game-client/oasis7_browser_game_client_bg.wasm": "wasm",
    "web-launcher/index.html": '<html></html>',
    "README.txt": "entrypoint fixture",
    ".oasis7-bundle-manifest.json": '{"serverMode":"combined"}',
    "oasis7 Client Launcher.app/Contents/Info.plist": "",
}.items():
    path = bundle / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(contents, encoding="utf-8")
for rel in (
    "run-client.sh", "run-game.sh", "run-chain-runtime.sh",
    "bin/oasis7_client_launcher", "bin/oasis7_game_launcher",
    "bin/oasis7_local_server", "bin/oasis7_session_worker", "bin/oasis7_chain_runtime",
    "oasis7 Client Launcher.app/Contents/MacOS/oasis7-client-launcher",
):
    path = bundle / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.touch()
    path.chmod(0o755)
for name, cpu, subtype in (("arm64", 0x0100000C, 0), ("x64", 0x01000007, 3)):
    # mach_header_64, with MH_EXECUTE and no load commands; never executed.
    (bundle / f"{name}.header").write_bytes(
        struct.pack("<8I", 0xFEEDFACF, cpu, subtype, 2, 0, 0, 0, 0)
    )

arm = (bundle / "arm64.header").read_bytes()
x64 = (bundle / "x64.header").read_bytes()
fat32 = struct.pack(">7I", 0xCAFEBABE, 1, 0x0100000C, 0, 32, len(arm), 2)
fat64 = struct.pack(">4I2Q2I", 0xCAFEBABF, 1, 0x0100000C, 0, 40, len(arm), 3, 0)
for name, data in {
    "fat32": fat32.ljust(32, b"\0") + arm,
    "fat64": fat64 + arm,
    "short-thin": arm[:8],
    "short-table": struct.pack(">3I", 0xCAFEBABE, 1, 0x0100000C),
    "short-slice": fat32.ljust(32, b"\0") + arm[:-1],
    "wrong-slice": fat32.ljust(32, b"\0") + x64,
}.items():
    (bundle / f"{name}.header").write_bytes(data)
PY
validator="$ROOT_DIR/scripts/validate-release-platform-entrypoints.sh"
: > "$bundle/empty.header"
for entrypoint in oasis7_chain_runtime oasis7_local_server oasis7_session_worker; do
  cat "$bundle/arm64.header" > "$bundle/bin/$entrypoint"
done

# Exercise the Python fallback without exposing file(1) in the child PATH.
fallback_path="$TMP_DIR/fallback-bin"
mkdir -p "$fallback_path"
for command in dirname grep cmp find python3; do
  ln -s "$(command -v "$command")" "$fallback_path/$command"
done
run_fallback() {
  PATH="$fallback_path" "$BASH" "$validator" --platform macos-arm64 --bundle-dir "$bundle" "$@"
}
check_entrypoint_architecture() {
  local mode="$1"
  shift
  local entrypoint role fixture
  "$validator" --platform macos-arm64 --bundle-dir "$bundle" "$@"
  for entrypoint in oasis7_chain_runtime oasis7_local_server oasis7_session_worker; do
    case "$entrypoint" in
      oasis7_chain_runtime) role="runtime" ;;
      oasis7_local_server) role="local server" ;;
      oasis7_session_worker) role="session worker" ;;
    esac
    # Change only this executable. Its companion remains valid ARM64 so
    # a failure must come from the entrypoint under test.
    for fixture in x64 empty; do
      cat "$bundle/$fixture.header" > "$bundle/bin/$entrypoint"
      if "$validator" --platform macos-arm64 --bundle-dir "$bundle" "$@" > "$TMP_DIR/wrong-arch.log" 2>&1; then
        echo "error: $mode validator accepted $fixture $role in the macos-arm64 bundle" >&2
        exit 1
      fi
      grep -Fq "macos-arm64 $role is not Mach-O arm64" "$TMP_DIR/wrong-arch.log"
    done
    for fixture in arm64 fat32 fat64; do
      cat "$bundle/$fixture.header" > "$bundle/bin/$entrypoint"
      run_fallback "$@"
    done
    for fixture in x64 empty short-thin short-table short-slice wrong-slice; do
      cat "$bundle/$fixture.header" > "$bundle/bin/$entrypoint"
      if run_fallback "$@" > "$TMP_DIR/fallback.log" 2>&1; then
        echo "error: $mode Python fallback accepted $fixture $role in the macos-arm64 bundle" >&2
        exit 1
      fi
      grep -Fq "macos-arm64 $role is not Mach-O arm64" "$TMP_DIR/fallback.log"
    done
    cat "$bundle/arm64.header" > "$bundle/bin/$entrypoint"
  done
}
check_entrypoint_architecture default-canonical
if "$validator" --platform macos-arm64 --bundle-dir "$bundle" --canonical-only >/dev/null 2>&1; then
  echo "error: validator accepted retired --canonical-only flag" >&2
  exit 1
fi
for stale_alias in software_safe.js software_safe.js.br; do
  printf 'stale alias\n' > "$bundle/web/$stale_alias"
  if run_fallback >"$TMP_DIR/canonical-alias.log" 2>&1; then
    echo "error: macos-arm64 validator accepted retired alias $stale_alias" >&2
    exit 1
  fi
  grep -Fq "canonical-only release bundle contains retired alias: $stale_alias" "$TMP_DIR/canonical-alias.log"
  rm "$bundle/web/$stale_alias"
done
run_fallback
echo "ok: macOS matrix contract and actual arm64 entrypoint validation (canonical-only default)"
