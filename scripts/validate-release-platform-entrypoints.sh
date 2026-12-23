#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLATFORM=""
BUNDLE_DIR=""
OPS_BUNDLE_DIR=""
CANONICAL_WEB_ONLY=0

usage() {
  cat <<'USAGE'
Usage: ./scripts/validate-release-platform-entrypoints.sh [options]

Validate that a prepared release bundle exposes platform-native launch entrypoints.

Options:
  --platform <id>      required: linux-x64 | macos-x64 | macos-arm64 | windows-x64
  --bundle-dir <path>  required: prepared bundle directory
  --canonical-only     opt-in: validate canonical Viewer web dist without legacy aliases
  --ops-bundle-dir <path>
                       optional: separately staged operator tools bundle
  -h, --help           show this help
USAGE
}

resolve_abs_path() {
  local input="$1"
  if [[ "$input" == /* ]]; then
    printf '%s\n' "$input"
  else
    printf '%s\n' "$ROOT_DIR/$input"
  fi
}

require_path() {
  local path="$1"
  local expected_type="${2:-exists}"

  case "$expected_type" in
    exists)
      [[ -e "$path" ]] || {
        echo "error: required release bundle path missing: $path" >&2
        exit 1
      }
      ;;
    dir)
      [[ -d "$path" ]] || {
        echo "error: required release bundle directory missing or invalid: $path" >&2
        exit 1
      }
      ;;
    file)
      [[ -f "$path" ]] || {
        echo "error: required release bundle file missing or invalid: $path" >&2
        exit 1
      }
      ;;
    executable)
      [[ -x "$path" ]] || {
        echo "error: required release bundle executable missing or not executable: $path" >&2
        exit 1
      }
      ;;
    *)
      echo "error: invalid require_path expected type: $expected_type" >&2
      exit 1
      ;;
  esac
}

require_macos_arm64() {
  local path="$1"
  local entrypoint="$2"
  local architecture

  if command -v file >/dev/null 2>&1; then
    architecture="$(file -b "$path")"
  else
    architecture="$(python3 - "$path" <<'PY'
import os
import struct
import sys

ARM64 = 0x0100000C
HEADER_SIZE = 32
TABLE_READ_LIMIT = 4096
FAT_FORMATS = {
    0xCAFEBABE: struct.Struct(">5I"),
    0xCAFEBABF: struct.Struct(">IIQQII"),
}


def is_arm64_header(data, slice_size):
    if len(data) < HEADER_SIZE or slice_size < HEADER_SIZE:
        return False
    magic, cpu, _, _, command_count, command_bytes, _, _ = struct.unpack_from("<8I", data)
    return (
        magic == 0xFEEDFACF and cpu == ARM64
        and command_count * 8 <= command_bytes <= slice_size - HEADER_SIZE
    )


def architecture(stream):
    file_size = os.fstat(stream.fileno()).st_size
    data = stream.read(TABLE_READ_LIMIT)
    if is_arm64_header(data, file_size):
        return "Mach-O 64-bit arm64"
    if len(data) < 8:
        return "unsupported or incomplete Mach-O header"
    magic, count = struct.unpack_from(">II", data)
    descriptor = FAT_FORMATS.get(magic)
    if descriptor is None:
        return "unsupported or incomplete Mach-O header"
    # Check that the complete table fits in the bounded read before iteration.
    if not 0 < count <= (len(data) - 8) // descriptor.size:
        return "invalid Mach-O universal architecture table"
    end_of_table = 8 + count * descriptor.size
    has_arm64 = False
    for i in range(count):
        cpu, _, offset, size, *_ = descriptor.unpack_from(data, 8 + i * descriptor.size)
        if offset < end_of_table or not 0 < size <= file_size - offset:
            return "invalid Mach-O universal slice bounds"
        if cpu == ARM64:
            stream.seek(offset)
            if not is_arm64_header(stream.read(min(size, HEADER_SIZE)), size):
                return "invalid Mach-O universal slice header"
            has_arm64 = True
    return "Mach-O universal arm64" if has_arm64 else "unsupported Mach-O universal architecture"


with open(sys.argv[1], "rb") as stream:
    print(architecture(stream))
PY
)"
  fi
  if [[ "$architecture" != *Mach-O*arm64* ]]; then
    echo "error: macos-arm64 $entrypoint is not Mach-O arm64: $architecture" >&2
    exit 1
  fi
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --platform)
      PLATFORM="${2:-}"
      shift 2
      ;;
    --bundle-dir)
      BUNDLE_DIR="${2:-}"
      shift 2
      ;;
    --ops-bundle-dir)
      OPS_BUNDLE_DIR="${2:-}"
      shift 2
      ;;
    --canonical-only)
      CANONICAL_WEB_ONLY=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown option: $1" >&2
      usage
      exit 1
      ;;
  esac
done

case "$PLATFORM" in
  linux-x64|macos-x64|macos-arm64|windows-x64) ;;
  *)
    echo "error: --platform must be one of linux-x64|macos-x64|macos-arm64|windows-x64" >&2
    exit 1
    ;;
esac

[[ -n "$BUNDLE_DIR" ]] || { echo "error: --bundle-dir is required" >&2; exit 1; }
BUNDLE_DIR="$(resolve_abs_path "$BUNDLE_DIR")"
[[ -d "$BUNDLE_DIR" ]] || { echo "error: bundle dir does not exist: $BUNDLE_DIR" >&2; exit 1; }
if [[ -n "$OPS_BUNDLE_DIR" ]]; then
  OPS_BUNDLE_DIR="$(resolve_abs_path "$OPS_BUNDLE_DIR")"
  [[ -d "$OPS_BUNDLE_DIR" ]] || {
    echo "error: ops bundle dir does not exist: $OPS_BUNDLE_DIR" >&2
    exit 1
  }
fi

require_path "$BUNDLE_DIR/bin" dir
require_path "$BUNDLE_DIR/web/index.html" file
require_path "$BUNDLE_DIR/web/viewer.js" file
if [[ "$CANONICAL_WEB_ONLY" != 1 ]]; then
  require_path "$BUNDLE_DIR/web/software_safe.js" file
else
  for required in viewer.html viewer.js viewer_first_agent_claim_evidence.html viewer_base.css viewer_base_tokens.css viewer_base_layout.css viewer_base_components.css viewer_terminal_shell.css viewer_terminal_shell_base.css viewer_terminal_shell_panels.css favicon.ico pixel-world-bridge/pixel_world_bridge.js browser-game-client/oasis7_browser_game_client.js browser-game-client/oasis7_browser_game_client_bg.wasm; do
    require_path "$BUNDLE_DIR/web/$required" file
  done
  # Even a fully canonical-looking entrypoint can be an alias to an
  # unverified file introduced during final platform assembly. Reject all
  # Web symlinks, including valid targets, dangling links and nested links.
  local_web_link="$(find "$BUNDLE_DIR/web" -type l -print -quit)"
  if [[ -n "$local_web_link" ]]; then
    echo "error: canonical-only release bundle contains Web symlink: $local_web_link" >&2
    exit 1
  fi
  for alias in software_safe.html software_safe.js software_safe_first_agent_claim_evidence.html; do
    for suffix in "" .gz .br; do
      if [[ -e "$BUNDLE_DIR/web/$alias$suffix" || -L "$BUNDLE_DIR/web/$alias$suffix" ]]; then
        echo "error: canonical-only release bundle contains retired alias: $alias$suffix" >&2
        exit 1
      fi
    done
  done
fi
require_path "$BUNDLE_DIR/README.txt" file
require_path "$BUNDLE_DIR/.oasis7-bundle-manifest.json" file

if ! grep -Fq 'src="./viewer.js"' "$BUNDLE_DIR/web/index.html"; then
  echo "error: release web entrypoint no longer references canonical viewer.js" >&2
  exit 1
fi
if [[ "$CANONICAL_WEB_ONLY" != 1 ]]; then
if ! grep -Fq 'import "./viewer.js";' "$BUNDLE_DIR/web/software_safe.js"; then
  echo "error: release web compat entrypoint no longer aliases viewer.js" >&2
  exit 1
fi
if cmp -s "$BUNDLE_DIR/web/viewer.js" "$BUNDLE_DIR/web/software_safe.js"; then
  echo "error: release web canonical and compat bundles unexpectedly match byte-for-byte" >&2
  exit 1
fi
fi

for name in oasis7_viewer_live oasis7_viewer_live.exe; do
  if [[ -e "$BUNDLE_DIR/bin/$name" || -L "$BUNDLE_DIR/bin/$name" ]]; then
    echo "error: release bundle contains retired native entrypoint: $name" >&2
    exit 1
  fi
done

server_mode="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["serverMode"])' "$BUNDLE_DIR/.oasis7-bundle-manifest.json")"
case "$PLATFORM:$server_mode" in
  linux-x64:managed) gateway="" ;;
  windows-x64:combined) gateway=oasis7_service_gateway.exe ;;
  *:combined) gateway=oasis7_service_gateway ;;
  *) echo "error: invalid server mode for $PLATFORM: $server_mode" >&2; exit 1 ;;
esac
for name in oasis7_service_gateway oasis7_service_gateway.exe; do
  path="$BUNDLE_DIR/bin/$name"
  if [[ -L "$path" || ( "$gateway" != "$name" && -e "$path" ) ]]; then
    echo "error: unexpected service gateway: $name" >&2
    exit 1
  fi
  if [[ "$gateway" == "$name" ]]; then
    require_path "$path" file
    if [[ "$PLATFORM" != windows-x64 ]]; then require_path "$path" executable; fi
  fi
done

case "$PLATFORM" in
  linux-x64)
    require_path "$BUNDLE_DIR/run-client.sh" executable
    require_path "$BUNDLE_DIR/run-web-launcher.sh" executable
    require_path "$BUNDLE_DIR/run-game.sh" executable
    require_path "$BUNDLE_DIR/run-chain-runtime.sh" executable
    require_path "$BUNDLE_DIR/bin/oasis7_game_launcher" executable
    require_path "$BUNDLE_DIR/bin/oasis7_web_launcher" executable
    require_path "$BUNDLE_DIR/bin/oasis7_local_server" executable
    require_path "$BUNDLE_DIR/bin/oasis7_chain_runtime" executable
    require_path "$BUNDLE_DIR/bin/oasis7-wasm-worker" executable
    require_path "$BUNDLE_DIR/bin/provision-local-gateway.py" file
    ;;
  macos-x64|macos-arm64)
    require_path "$BUNDLE_DIR/run-client.sh" executable
    require_path "$BUNDLE_DIR/run-web-launcher.sh" executable
    require_path "$BUNDLE_DIR/run-game.sh" executable
    require_path "$BUNDLE_DIR/run-chain-runtime.sh" executable
    require_path "$BUNDLE_DIR/bin/oasis7_game_launcher" executable
    require_path "$BUNDLE_DIR/bin/oasis7_web_launcher" executable
    require_path "$BUNDLE_DIR/bin/oasis7_local_server" executable
    require_path "$BUNDLE_DIR/bin/oasis7_chain_runtime" executable
    if [[ "$PLATFORM" == "macos-arm64" ]]; then
      require_macos_arm64 "$BUNDLE_DIR/bin/oasis7_chain_runtime" "runtime"
      require_macos_arm64 "$BUNDLE_DIR/bin/oasis7_local_server" "local server"
      require_macos_arm64 "$BUNDLE_DIR/bin/oasis7_service_gateway" "service gateway"
    fi
    ;;
  windows-x64)
    require_path "$BUNDLE_DIR/bin/oasis7_game_launcher.exe" file
    require_path "$BUNDLE_DIR/bin/oasis7_web_launcher.exe" file
    require_path "$BUNDLE_DIR/bin/oasis7_local_server.exe" file
    require_path "$BUNDLE_DIR/bin/oasis7_chain_runtime.exe" file
    require_path "$BUNDLE_DIR/run-client.cmd" file
    require_path "$BUNDLE_DIR/run-web-launcher.cmd" file
    require_path "$BUNDLE_DIR/run-game.cmd" file
    require_path "$BUNDLE_DIR/run-chain-runtime.cmd" file
    ;;
esac

if [[ -n "$OPS_BUNDLE_DIR" ]]; then
  require_path "$OPS_BUNDLE_DIR/bin" dir
  require_path "$OPS_BUNDLE_DIR/.oasis7-ops-tools-manifest.json" file
  require_path "$OPS_BUNDLE_DIR/SHA256SUMS" file
  case "$PLATFORM" in
    windows-x64)
      require_path "$OPS_BUNDLE_DIR/bin/oasis7_world_repair_rebuild.exe" file
      require_path "$OPS_BUNDLE_DIR/bin/oasis7_governance_registry_import.exe" file
      require_path "$OPS_BUNDLE_DIR/bin/oasis7_governance_registry_audit.exe" file
      ;;
    *)
      require_path "$OPS_BUNDLE_DIR/bin/oasis7_world_repair_rebuild" executable
      require_path "$OPS_BUNDLE_DIR/bin/oasis7_governance_registry_import" executable
      require_path "$OPS_BUNDLE_DIR/bin/oasis7_governance_registry_audit" executable
      if [[ "$PLATFORM" == "linux-x64" ]]; then
        require_path "$OPS_BUNDLE_DIR/bin/service-readback" executable
      fi
      ;;
  esac
fi

echo "Release bundle entrypoints validated: $BUNDLE_DIR ($PLATFORM)"
