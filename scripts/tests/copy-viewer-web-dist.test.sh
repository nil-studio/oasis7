#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
source "$ROOT_DIR/scripts/viewer-web-dist-contract.sh"
TMPDIR="$(mktemp -d)"
cleanup() {
  rm -rf "$TMPDIR"
}
trap cleanup EXIT

viewer_root="$TMPDIR/viewer"
dist_dir="$TMPDIR/dist"
optional_payload_dir="$TMPDIR/optional-payload"
mkdir -p "$viewer_root/dist/pixel-world-bridge/webgl2"
mkdir -p "$viewer_root/dist/browser-game-client"
printf 'export const protocol = true;\n' > "$viewer_root/dist/browser-game-client/oasis7_browser_game_client.js"
printf '\0asm\n' > "$viewer_root/dist/browser-game-client/oasis7_browser_game_client_bg.wasm"

printf '<!doctype html><link rel="stylesheet" href="./viewer_base.css"><link rel="stylesheet" href="./viewer_terminal_shell.css"><script type="module" src="./viewer.js"></script>\n' > "$viewer_root/viewer.html"
printf ':root { color-scheme: dark; }\n' > "$viewer_root/viewer_base.css"
printf ':root { --bg: #000; }\n' > "$viewer_root/viewer_base_tokens.css"
printf '.layout { display: grid; }\n' > "$viewer_root/viewer_base_layout.css"
printf '.component { display: block; }\n' > "$viewer_root/viewer_base_components.css"
printf '.shell { grid-template-columns: minmax(0, 1fr); }\n' > "$viewer_root/viewer_terminal_shell.css"
printf '.shell-base { display: grid; }\n' > "$viewer_root/viewer_terminal_shell_base.css"
printf '.shell-panels { display: flex; }\n' > "$viewer_root/viewer_terminal_shell_panels.css"
printf 'console.log("canonical bundle");\n' > "$viewer_root/dist/viewer.js"
cp "$ROOT_DIR/crates/oasis7_viewer/viewer_first_agent_claim_evidence.html" \
  "$viewer_root/viewer_first_agent_claim_evidence.html"
node "$ROOT_DIR/crates/oasis7_viewer/scripts/viewer-compat-aliases.mjs" "$viewer_root" "$viewer_root/dist"
printf 'icon\n' > "$viewer_root/favicon.ico"
printf 'export const bridge = true;\n' > "$viewer_root/dist/pixel-world-bridge/pixel_world_bridge.js"
printf 'export const webgl2Bridge = true;\n' > "$viewer_root/dist/pixel-world-bridge/webgl2/pixel_world_bridge.js"
printf 'export function init() {}\n' > "$viewer_root/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen.js"
printf '\0asm\n' > "$viewer_root/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm"

"$ROOT_DIR/scripts/copy-viewer-web-dist.sh" \
  --viewer-root "$viewer_root" \
  --dist-dir "$dist_dir" \
  --optional-payload-dir "$optional_payload_dir"

failures=0
expect_cmp() {
  local source=$1
  local copied=$2
  if ! cmp "$source" "$copied"; then
    echo "expected copied asset to match: $copied" >&2
    failures=1
  fi
}

expect_cmp "$viewer_root/dist/browser-game-client/oasis7_browser_game_client.js" "$dist_dir/browser-game-client/oasis7_browser_game_client.js"
expect_cmp "$viewer_root/dist/browser-game-client/oasis7_browser_game_client_bg.wasm" "$dist_dir/browser-game-client/oasis7_browser_game_client_bg.wasm"
expect_cmp "$viewer_root/dist/viewer.js" "$dist_dir/viewer.js"
expect_cmp "$viewer_root/dist/software_safe.js" "$dist_dir/software_safe.js"
expect_cmp "$viewer_root/viewer.html" "$dist_dir/index.html"
expect_cmp "$viewer_root/viewer.html" "$dist_dir/viewer.html"
expect_cmp "$viewer_root/dist/software_safe.html" "$dist_dir/software_safe.html"
expect_cmp "$viewer_root/viewer_base.css" "$dist_dir/viewer_base.css"
expect_cmp "$viewer_root/viewer_base_tokens.css" "$dist_dir/viewer_base_tokens.css"
expect_cmp "$viewer_root/viewer_base_layout.css" "$dist_dir/viewer_base_layout.css"
expect_cmp "$viewer_root/viewer_base_components.css" "$dist_dir/viewer_base_components.css"
expect_cmp "$viewer_root/viewer_terminal_shell.css" "$dist_dir/viewer_terminal_shell.css"
expect_cmp "$viewer_root/viewer_terminal_shell_base.css" "$dist_dir/viewer_terminal_shell_base.css"
expect_cmp "$viewer_root/viewer_terminal_shell_panels.css" "$dist_dir/viewer_terminal_shell_panels.css"
expect_cmp "$viewer_root/viewer_first_agent_claim_evidence.html" "$dist_dir/viewer_first_agent_claim_evidence.html"
expect_cmp "$viewer_root/dist/software_safe_first_agent_claim_evidence.html" "$dist_dir/software_safe_first_agent_claim_evidence.html"
if [[ -e "$viewer_root/software_safe.html" || -e "$viewer_root/software_safe.js" \
  || -e "$viewer_root/software_safe_first_agent_claim_evidence.html" ]]; then
  echo "generated compatibility aliases must not be required in the viewer source root" >&2
  exit 1
fi
expect_cmp "$viewer_root/favicon.ico" "$dist_dir/favicon.ico"
expect_cmp "$viewer_root/dist/pixel-world-bridge/pixel_world_bridge.js" "$dist_dir/pixel-world-bridge/pixel_world_bridge.js"
expect_cmp "$viewer_root/dist/pixel-world-bridge/webgl2/pixel_world_bridge.js" "$dist_dir/pixel-world-bridge/webgl2/pixel_world_bridge.js"
expect_cmp "$viewer_root/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen.js" "$dist_dir/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen.js"
if [[ -e "$dist_dir/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm" ]]; then
  echo "optional pixel-world WASM must not be copied into the primary viewer dist" >&2
  exit 1
fi
cmp "$viewer_root/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm" \
  "$optional_payload_dir/pixel_world_bridge_bindgen_bg.wasm"
python3 - "$dist_dir/optional-payloads.json" <<'PY'
import json
import sys
from pathlib import Path

manifest = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
payload = manifest["pixel_world_bridge_bindgen_bg.wasm"]
assert payload == {
    "available": False,
    "reason": "separate_artifact",
}, payload
PY

configured_dist_dir="$TMPDIR/configured-dist"
configured_optional_payload_dir="$TMPDIR/configured-optional-payload"
configured_public_path="../viewer-optional-payload/pixel_world_bridge_bindgen_bg.wasm"
mkdir -p "$configured_optional_payload_dir"
"$ROOT_DIR/scripts/copy-viewer-web-dist.sh" \
  --viewer-root "$viewer_root" \
  --dist-dir "$configured_dist_dir" \
  --optional-payload-dir "$configured_optional_payload_dir" \
  --optional-payload-public-path "$configured_public_path"
python3 - "$configured_dist_dir/optional-payloads.json" "$configured_optional_payload_dir/pixel_world_bridge_bindgen_bg.wasm" "$configured_public_path" <<'PY'
import hashlib
import json
import sys
from pathlib import Path

manifest = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
payload = manifest["pixel_world_bridge_bindgen_bg.wasm"]
content = Path(sys.argv[2]).read_bytes()
assert payload == {
    "available": True,
    "path": sys.argv[3],
    "sha256": hashlib.sha256(content).hexdigest(),
    "size_bytes": len(content),
    "delivery": "separate_artifact",
    "provenance": "viewer-web-build",
}, payload
PY

public_delivery_dir="$TMPDIR/public-delivery"
public_dist_dir="$public_delivery_dir/web-dist"
public_optional_payload_dir="$public_delivery_dir/viewer-optional-payload"
public_archive="$TMPDIR/oasis7-viewer-web-delivery.tar.gz"
mkdir -p "$public_optional_payload_dir"
"$ROOT_DIR/scripts/copy-viewer-web-dist.sh" \
  --viewer-root "$viewer_root" \
  --dist-dir "$public_dist_dir" \
  --optional-payload-dir "$public_optional_payload_dir"
python3 - "$public_dist_dir/optional-payloads.json" "$public_optional_payload_dir/pixel_world_bridge_bindgen_bg.wasm" <<'PY'
import json
import sys
from pathlib import Path

manifest = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
payload = manifest["pixel_world_bridge_bindgen_bg.wasm"]
assert payload == {
    "available": False,
    "reason": "separate_artifact",
}, payload
PY
package_fixture="$TMPDIR/package-source"
mkdir -p "$package_fixture/scripts" "$package_fixture/crates/oasis7_viewer/software_safe_src"
cp "$ROOT_DIR/scripts/package-viewer-web-delivery.sh" "$ROOT_DIR/scripts/viewer-web-dist-contract.sh" "$package_fixture/scripts/"
source_mtime_path="$package_fixture/crates/oasis7_viewer/software_safe_src/pixel_world_runtime_module_wasm.test.js"
cp "$ROOT_DIR/crates/oasis7_viewer/software_safe_src/pixel_world_runtime_module_wasm.test.js" "$source_mtime_path"
package_helper="$package_fixture/scripts/package-viewer-web-delivery.sh"
"$package_helper" \
  --web-dist "$public_dist_dir" \
  --optional-payload-dir "$public_optional_payload_dir" \
  --out-file "$public_archive"
printf 'AppleDouble sidecar that must never enter the delivery archive\n' \
  > "$public_dist_dir/._viewer-sidecar"
printf 'AppleDouble payload sidecar that must never enter the delivery archive\n' \
  > "$public_optional_payload_dir/._payload-sidecar"
python3 - "$public_dist_dir/viewer.js" "$public_optional_payload_dir/pixel_world_bridge_bindgen_bg.wasm" <<'PY'
import os
import sys

for raw_path in sys.argv[1:]:
    try:
        os.setxattr(raw_path, b"user.oasis7_test_provenance", b"must-not-be-archived")
    except (AttributeError, OSError):
        pass
PY
public_archive_repeat="$TMPDIR/oasis7-viewer-web-delivery-repeat.tar.gz"
python3 - "$public_dist_dir/viewer.js" "$public_optional_payload_dir/pixel_world_bridge_bindgen_bg.wasm" "$source_mtime_path" "$package_helper" "$public_dist_dir" "$public_optional_payload_dir" "$public_archive_repeat" <<'PY'
import os
import subprocess
import sys

for raw_path in sys.argv[1:3]:
    os.utime(raw_path, ns=(1_700_000_000_123_456_789, 1_700_000_000_123_456_789))
source_path = sys.argv[3]
helper_path = sys.argv[4]
source_stat = os.stat(source_path)
os.utime(source_path, ns=(source_stat.st_atime_ns, 1_700_000_100_987_654_321))
try:
    subprocess.run([
        helper_path,
        "--web-dist", sys.argv[5],
        "--optional-payload-dir", sys.argv[6],
        "--out-file", sys.argv[7],
    ], check=True)
finally:
    os.utime(source_path, ns=(source_stat.st_atime_ns, source_stat.st_mtime_ns))
PY
python3 - "$public_archive" "$public_archive_repeat" "$public_dist_dir" <<'PY'
import json
import hashlib
import sys
import tarfile
from pathlib import Path

first_path = Path(sys.argv[1])
second_path = Path(sys.argv[2])
web_dist = Path(sys.argv[3])
first_bytes = first_path.read_bytes()
second_bytes = second_path.read_bytes()
assert first_bytes == second_bytes, (
    hashlib.sha256(first_bytes).hexdigest(),
    hashlib.sha256(second_bytes).hexdigest(),
)
assert first_bytes[4:8] == b"\0\0\0\0", "gzip mtime must be zero"
assert b"SCHILY.xattr" not in first_bytes
assert b"LIBARCHIVE.xattr" not in first_bytes
assert b"com.apple.provenance" not in first_bytes

expected = {
    path.relative_to(web_dist).as_posix()
    for path in web_dist.rglob("*")
    if path.is_file() and not any(part.startswith("._") for part in path.relative_to(web_dist).parts)
}
expected.update(name + ".gz" for name in list(expected) if name.endswith((".js", ".css")))
payload_hash = hashlib.sha256(b"\0asm\n").hexdigest()
expected.add(f"viewer-optional-payload/{payload_hash}.wasm")
expected.add(f"viewer-optional-payload/{payload_hash}.wasm.gz")
with tarfile.open(first_path, "r:gz") as archive:
    members = archive.getmembers()
    names = [member.name for member in members]
    assert names == sorted(names), names
    assert set(names) == expected, (set(names) ^ expected)
    for member in members:
        assert not any(part.startswith("._") for part in Path(member.name).parts), member.name
        assert member.pax_headers == {}, member.pax_headers
        assert member.uid == 0 and member.gid == 0, member
        assert member.uname == "" and member.gname == "", member
        assert member.mtime == 0 and member.mode == 0o644, member
        if member.name == ".oasis7-viewer-dist-manifest.json":
            delivery_manifest = json.load(archive.extractfile(member))
            assert "sourceLatestPath" not in delivery_manifest, delivery_manifest
            assert "sourceLatestMtimeNs" not in delivery_manifest, delivery_manifest
PY
extract_dir="$TMPDIR/public-delivery-extracted"
mkdir -p "$extract_dir"
tar -xzf "$public_archive" -C "$extract_dir"
python3 - "$extract_dir/optional-payloads.json" "$extract_dir" <<'PY'
import json
import hashlib
import sys
from pathlib import Path

manifest = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
payload = manifest["pixel_world_bridge_bindgen_bg.wasm"]
resolved = (Path(sys.argv[1]).parent / payload["path"]).resolve()
content = resolved.read_bytes()
assert payload["available"] is True, payload
assert payload["path"] == f"viewer-optional-payload/{hashlib.sha256(content).hexdigest()}.wasm"
import gzip
assert gzip.decompress(Path(str(resolved) + ".gz").read_bytes()) == content
assert payload["encodings"]["gzip"]["size_bytes"] == Path(str(resolved) + ".gz").stat().st_size
assert payload["sha256"] == hashlib.sha256(content).hexdigest(), payload
assert payload["size_bytes"] == len(content), payload
assert payload["delivery"] == "separate_artifact", payload
assert payload["provenance"] == "viewer-web-build", payload
assert resolved == (Path(sys.argv[2]) / payload["path"]).resolve()
assert resolved.is_file(), resolved
assert not (Path(sys.argv[2]) / "pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm").exists()
PY

missing_viewer_root="$TMPDIR/missing-viewer"
missing_dist_dir="$TMPDIR/missing-dist"
missing_optional_payload_dir="$TMPDIR/missing-optional-payload"
cp -R "$viewer_root" "$missing_viewer_root"
rm "$missing_viewer_root/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm"
mkdir -p "$missing_optional_payload_dir"
printf 'stale bytes from another build\n' \
  > "$missing_optional_payload_dir/pixel_world_bridge_bindgen_bg.wasm"

"$ROOT_DIR/scripts/copy-viewer-web-dist.sh" \
  --viewer-root "$missing_viewer_root" \
  --dist-dir "$missing_dist_dir" \
  --optional-payload-dir "$missing_optional_payload_dir"

if [[ -e "$missing_optional_payload_dir/pixel_world_bridge_bindgen_bg.wasm" ]]; then
  echo "missing optional pixel-world WASM must not create a staged payload" >&2
  exit 1
fi
python3 - "$missing_dist_dir/optional-payloads.json" <<'PY'
import json
import sys
from pathlib import Path

manifest = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
payload = manifest["pixel_world_bridge_bindgen_bg.wasm"]
assert payload["available"] is False, payload
assert payload["reason"] == "source_missing", payload
assert "path" not in payload, payload
PY

in_place_dir="$TMPDIR/in-place-viewer"
in_place_optional_payload_dir="$TMPDIR/in-place-optional-payload"
cp -R "$viewer_root" "$in_place_dir"

for pass in first second; do
  "$ROOT_DIR/scripts/copy-viewer-web-dist.sh" \
    --viewer-root "$in_place_dir" \
    --dist-dir "$in_place_dir" \
    --optional-payload-dir "$in_place_optional_payload_dir"

  if [[ ! -e "$in_place_dir/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm" ]]; then
    echo "in-place split pass '$pass' removed canonical source WASM" >&2
    exit 1
  fi
  cmp "$viewer_root/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm" \
    "$in_place_optional_payload_dir/pixel_world_bridge_bindgen_bg.wasm"
  python3 - "$in_place_dir/optional-payloads.json" <<'PY'
import json
import sys
from pathlib import Path

manifest = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
assert manifest == {
    "pixel_world_bridge_bindgen_bg.wasm": {
        "available": False,
        "reason": "separate_artifact",
    }
}, manifest
PY
done

rm "$in_place_dir/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm"
printf 'stale bytes from another build\n' \
  > "$in_place_optional_payload_dir/pixel_world_bridge_bindgen_bg.wasm"
"$ROOT_DIR/scripts/copy-viewer-web-dist.sh" \
  --viewer-root "$in_place_dir" \
  --dist-dir "$in_place_dir" \
  --optional-payload-dir "$in_place_optional_payload_dir"
if [[ -e "$in_place_optional_payload_dir/pixel_world_bridge_bindgen_bg.wasm" ]]; then
  echo "stale staged optional WASM must be removed when source is missing" >&2
  exit 1
fi
python3 - "$in_place_dir/optional-payloads.json" <<'PY'
import json
import sys
from pathlib import Path

manifest = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
payload = manifest["pixel_world_bridge_bindgen_bg.wasm"]
assert payload == {"available": False, "reason": "source_missing"}, payload
PY

# Drain complete producer output: grep -q can cause SIGPIPE under pipefail.
for css_file in viewer_base.css viewer_base_tokens.css viewer_base_layout.css viewer_base_components.css viewer_terminal_shell.css viewer_terminal_shell_base.css viewer_terminal_shell_panels.css; do
  if ! viewer_web_dist_contract_pairs | grep -Fx "${css_file} ${css_file}" >/dev/null; then
    echo "viewer dist contract must include ${css_file}" >&2
    failures=1
  fi
  if ! viewer_web_dist_required_files | grep -Fx "${css_file}" >/dev/null; then
    echo "viewer dist required files must include ${css_file}" >&2
    failures=1
  fi
done

fingerprint_repo="$TMPDIR/fingerprint-repo"
mkdir -p "$fingerprint_repo/crates/oasis7_viewer"
printf ':root { color-scheme: dark; }\n' > "$fingerprint_repo/crates/oasis7_viewer/viewer_base.css"
printf '.shell { grid-template-columns: minmax(0, 1fr); }\n' > "$fingerprint_repo/crates/oasis7_viewer/viewer_terminal_shell.css"
before_fingerprint="$(viewer_web_dist_source_metadata_json "$fingerprint_repo" | python3 -c 'import json,sys; print(json.load(sys.stdin)["sourceFingerprint"])')"
printf '\n.shell { overflow-wrap: anywhere; }\n' >> "$fingerprint_repo/crates/oasis7_viewer/viewer_terminal_shell.css"
after_fingerprint="$(viewer_web_dist_source_metadata_json "$fingerprint_repo" | python3 -c 'import json,sys; print(json.load(sys.stdin)["sourceFingerprint"])')"
if [[ "$before_fingerprint" == "$after_fingerprint" ]]; then
  echo "viewer dist freshness fingerprint must include viewer_terminal_shell.css" >&2
  failures=1
fi
printf '\nbody { margin: 0; }\n' >> "$fingerprint_repo/crates/oasis7_viewer/viewer_base.css"
after_base_fingerprint="$(viewer_web_dist_source_metadata_json "$fingerprint_repo" | python3 -c 'import json,sys; print(json.load(sys.stdin)["sourceFingerprint"])')"
if [[ "$after_fingerprint" == "$after_base_fingerprint" ]]; then
  echo "viewer dist freshness fingerprint must include viewer_base.css" >&2
  failures=1
fi

if ((failures)); then
  exit 1
fi


# Protocol artifacts are mandatory and must never silently disappear from releases.
missing_protocol_root="$TMPDIR/missing-protocol-viewer"
cp -R "$viewer_root" "$missing_protocol_root"
rm "$missing_protocol_root/dist/browser-game-client/oasis7_browser_game_client_bg.wasm"
if "$ROOT_DIR/scripts/copy-viewer-web-dist.sh" --viewer-root "$missing_protocol_root" --dist-dir "$TMPDIR/missing-protocol-dist" --optional-payload-dir "$optional_payload_dir" > /dev/null 2>&1; then
  echo "missing browser Game Client protocol must fail delivery" >&2
  exit 1
fi

echo "copy-viewer-web-dist.test: OK"

# Isolated generated bytes must win over stale tracked bundles, while static
# sources continue to come from the actual Viewer input directory.
isolated_generated="$TMPDIR/isolated-generated"
cp -R "$viewer_root/dist" "$isolated_generated"
printf 'console.log("current isolated bundle");\n' > "$isolated_generated/viewer.js"
"$ROOT_DIR/scripts/copy-viewer-web-dist.sh" --viewer-root "$viewer_root" \
  --generated-dist-dir "$isolated_generated" --dist-dir "$TMPDIR/isolated-delivery"
expect_cmp "$isolated_generated/viewer.js" "$TMPDIR/isolated-delivery/viewer.js"
expect_cmp "$viewer_root/viewer.html" "$TMPDIR/isolated-delivery/viewer.html"
[[ "$(cat "$viewer_root/dist/viewer.js")" == 'console.log("canonical bundle");' ]]
"$ROOT_DIR/scripts/copy-viewer-web-dist.sh" --viewer-root "$viewer_root" \
  --generated-dist-dir "$isolated_generated" --dist-dir "$isolated_generated"
expect_cmp "$isolated_generated/viewer.js" "$TMPDIR/isolated-delivery/viewer.js"
rm "$isolated_generated/browser-game-client/oasis7_browser_game_client_bg.wasm"
if "$ROOT_DIR/scripts/copy-viewer-web-dist.sh" --viewer-root "$viewer_root" \
  --generated-dist-dir "$isolated_generated" --dist-dir "$TMPDIR/missing-isolated" >/dev/null 2>&1; then
  echo 'isolated build must not fall back to stale canonical WASM' >&2
  exit 1
fi

scoped_repo="$TMPDIR/scoped-repo"
mkdir -p "$scoped_repo/crates"
cp -R "$viewer_root" "$scoped_repo/crates/oasis7_viewer"
(cd "$TMPDIR" && "$ROOT_DIR/scripts/copy-viewer-web-dist.sh" --repo-root "./scoped-repo" --dist-dir "output/scoped-dist")
expect_cmp "$scoped_repo/crates/oasis7_viewer/viewer_base.css" "$scoped_repo/output/scoped-dist/viewer_base.css"
expect_cmp "$scoped_repo/crates/oasis7_viewer/dist/browser-game-client/oasis7_browser_game_client_bg.wasm" \
  "$scoped_repo/output/scoped-dist/browser-game-client/oasis7_browser_game_client_bg.wasm"
viewer_web_dist_check_freshness "$scoped_repo" "$scoped_repo/output/scoped-dist" >/dev/null
printf '// size drift\n' > "$scoped_repo/output/scoped-dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen.js"
if viewer_web_dist_check_freshness "$scoped_repo" "$scoped_repo/output/scoped-dist" >/dev/null 2>&1; then
  echo 'viewer_web_dist_check_freshness must reject distFiles byte-size drift' >&2
  exit 1
fi

# A canonical-only delivery must remove all three stale alias outputs even
# when they were present in a reused destination, without losing canonical assets.
canonical_only_dir="$TMPDIR/canonical-only-dist"
cp -R "$dist_dir" "$canonical_only_dir"
# Old precompressed artifacts may survive a prior copy into the same directory.
printf 'stale gzip alias\n' > "$canonical_only_dir/software_safe.js.gz"
printf 'stale brotli alias\n' > "$canonical_only_dir/software_safe_first_agent_claim_evidence.html.br"
"$ROOT_DIR/scripts/copy-viewer-web-dist.sh" --viewer-root "$viewer_root" \
  --dist-dir "$canonical_only_dir" --canonical-only --optional-payload-dir "$optional_payload_dir"
for alias in software_safe.html software_safe.js software_safe_first_agent_claim_evidence.html; do
  for suffix in "" .gz .br; do
    [[ ! -e "$canonical_only_dir/$alias$suffix" && ! -L "$canonical_only_dir/$alias$suffix" ]] || {
      echo "retired generated alias still present after canonical-only delivery: $alias$suffix" >&2
      exit 1
    }
  done
  if viewer_web_dist_required_files --canonical-only | grep -Fx "$alias" >/dev/null; then
    echo "retired generated alias remains a canonical required file: $alias" >&2
    exit 1
  fi
done
expect_cmp "$viewer_root/viewer.html" "$canonical_only_dir/viewer.html"
expect_cmp "$viewer_root/dist/viewer.js" "$canonical_only_dir/viewer.js"
expect_cmp "$viewer_root/viewer_base.css" "$canonical_only_dir/viewer_base.css"
expect_cmp "$viewer_root/dist/browser-game-client/oasis7_browser_game_client_bg.wasm" \
  "$canonical_only_dir/browser-game-client/oasis7_browser_game_client_bg.wasm"
viewer_web_dist_check_freshness "$ROOT_DIR" "$canonical_only_dir" --canonical-only >/dev/null
# The canonical-only inventory must be exact, not merely a valid subset of
# the served dist. Unexpected legacy sidecars and unlisted symlinks cannot
# inherit a valid manifest from an earlier clean build.
printf 'unlisted stale web resource\n' > "$canonical_only_dir/stale-viewer-sidecar.js"
if viewer_web_dist_check_freshness "$ROOT_DIR" "$canonical_only_dir" --canonical-only >/dev/null 2>&1; then
  echo 'canonical-only freshness accepted an unlisted resource' >&2; exit 1
fi
rm "$canonical_only_dir/stale-viewer-sidecar.js"
ln -s missing-stale-resource "$canonical_only_dir/stale-viewer-sidecar.js"
if viewer_web_dist_check_freshness "$ROOT_DIR" "$canonical_only_dir" --canonical-only >/dev/null 2>&1; then
  echo 'canonical-only freshness accepted an unlisted dangling symlink' >&2; exit 1
fi
rm "$canonical_only_dir/stale-viewer-sidecar.js"
viewer_web_dist_check_freshness "$ROOT_DIR" "$canonical_only_dir" --canonical-only >/dev/null
# Unknown modes must not bypass the required-file iterator via process
# substitution and accidentally accept a manifest-valid canonical-only dist.
for invalid_mode in canonical-only --bogus "compat --canonical-only"; do
  if viewer_web_dist_check_freshness "$ROOT_DIR" "$canonical_only_dir" "$invalid_mode" >/dev/null 2>&1; then
    echo "viewer freshness accepted invalid mode: $invalid_mode" >&2
    exit 1
  fi
done
if viewer_web_dist_check_freshness "$ROOT_DIR" "$canonical_only_dir" >/dev/null 2>&1; then
  echo "compatibility contract must reject a canonical-only dist" >&2
  exit 1
fi
# Exercise the production archive consumer with a fresh canonical-only copy.
canonical_archive="$TMPDIR/canonical-only-delivery.tar.gz"
canonical_package=("$ROOT_DIR/scripts/package-viewer-web-delivery.sh" --canonical-only
  --web-dist "$canonical_only_dir" --optional-payload-dir "$optional_payload_dir")
"${canonical_package[@]}" --out-file "$canonical_archive"
python3 - "$canonical_archive" <<'PY'
import gzip
import hashlib
import json
import sys
import tarfile

with tarfile.open(sys.argv[1], "r:gz") as archive:
    names = set(archive.getnames())
    manifest = json.load(archive.extractfile(".oasis7-viewer-dist-manifest.json"))
    assert set(manifest["distFiles"]) == names - {".oasis7-viewer-dist-manifest.json"}
    assert {"index.html", "viewer.html", "viewer.js", "viewer.js.gz",
            "viewer_base.css", "viewer_base.css.gz",
            "viewer_first_agent_claim_evidence.html",
            "pixel-world-bridge/pixel_world_bridge.js",
            "browser-game-client/oasis7_browser_game_client_bg.wasm"} <= names
    assert not any(name.startswith("software_safe") for name in names)
    payload = json.load(archive.extractfile("optional-payloads.json"))["pixel_world_bridge_bindgen_bg.wasm"]
    raw = archive.extractfile(payload["path"]).read()
    assert payload["sha256"] == hashlib.sha256(raw).hexdigest()
    assert payload["size_bytes"] == len(raw)
    assert gzip.decompress(archive.extractfile(payload["encodings"]["gzip"]["path"]).read()) == raw
PY
assert_canonical_package_rejected() {
  local rejected_archive="$TMPDIR/rejected-canonical-delivery.tar.gz"
  if "${canonical_package[@]}" --out-file "$rejected_archive" "$@" >/dev/null 2>&1; then
    echo "canonical-only delivery unexpectedly accepted invalid input" >&2
    exit 1
  fi
  [[ ! -e "$rejected_archive" ]]
}
assert_canonical_package_rejected --canonical-only
for alias in software_safe.html software_safe.js software_safe_first_agent_claim_evidence.html; do
  for suffix in "" .gz .br; do
    printf 'retired alias\n' > "$canonical_only_dir/$alias$suffix"
    assert_canonical_package_rejected
    rm "$canonical_only_dir/$alias$suffix"
  done
done
missing_wasm="$canonical_only_dir/browser-game-client/oasis7_browser_game_client_bg.wasm"
mv "$missing_wasm" "$TMPDIR/missing-canonical.wasm"
assert_canonical_package_rejected
mv "$TMPDIR/missing-canonical.wasm" "$missing_wasm"
viewer_web_dist_check_freshness "$ROOT_DIR" "$canonical_only_dir" --canonical-only >/dev/null

printf 'stale alias\n' > "$canonical_only_dir/software_safe.html"
if viewer_web_dist_check_freshness "$ROOT_DIR" "$canonical_only_dir" --canonical-only >/dev/null 2>&1; then
  echo "canonical-only freshness must reject old generated alias reappearing" >&2
  exit 1
fi
rm "$canonical_only_dir/software_safe.html"
for stale in software_safe.html.gz software_safe.js.br software_safe_first_agent_claim_evidence.html.gz; do
  printf 'stale compressed alias\n' > "$canonical_only_dir/$stale"
  if viewer_web_dist_check_freshness "$ROOT_DIR" "$canonical_only_dir" --canonical-only >/dev/null 2>&1; then
    echo "canonical-only freshness accepted old compressed alias: $stale" >&2
    exit 1
  fi
  rm "$canonical_only_dir/$stale"
done
# Even a broken legacy link must not be treated as an absent old route.
ln -s missing-legacy-source "$canonical_only_dir/software_safe.js.br"
if viewer_web_dist_check_freshness "$ROOT_DIR" "$canonical_only_dir" --canonical-only >/dev/null 2>&1; then
  echo "canonical-only freshness accepted broken alias symlink" >&2
  exit 1
fi
rm "$canonical_only_dir/software_safe.js.br"
"$ROOT_DIR/scripts/copy-viewer-web-dist.sh" --viewer-root "$viewer_root" \
  --dist-dir "$canonical_only_dir" --optional-payload-dir "$optional_payload_dir"
expect_cmp "$viewer_root/dist/software_safe.html" "$canonical_only_dir/software_safe.html"
viewer_web_dist_check_freshness "$ROOT_DIR" "$canonical_only_dir" >/dev/null

# The production build wrapper must forward the opt-in mode into the already
# tested copy contract without changing the default compatibility build.
# Exercise the fast/fresh branch with a scoped stub, not an expensive WASM build.
wrapper_root="$TMPDIR/viewer-wrapper-fixture"
mkdir -p "$wrapper_root/scripts" \
  "$wrapper_root/crates/oasis7_viewer/dist/pixel-world-bridge/webgl2"
cp "$ROOT_DIR/scripts/build-viewer-software-safe.sh" "$wrapper_root/scripts/"
cat > "$wrapper_root/scripts/viewer-web-dist-contract.sh" <<'SH'
viewer_web_dist_check_freshness() {
  printf '%s\n' "${3:-compat}" >> "$FRESHNESS_MODE_LOG"
  case "${FAKE_FRESHNESS_MODE:-}" in
    compat) [[ $# == 2 ]] ;;
    canonical) [[ $# == 3 && "$3" == --canonical-only ]] ;;
    none) return 1 ;;
    *) return 2 ;;
  esac
}
SH
printf 'viewer_dependency_preflight() { return 0; }\n' > "$wrapper_root/scripts/viewer-dependency-preflight.sh"
printf '#!/usr/bin/env bash\nprintf "%%s\\n" "$@" > "$COPY_ARGS_LOG"\n' \
  > "$wrapper_root/scripts/copy-viewer-web-dist.sh"
chmod +x "$wrapper_root/scripts/copy-viewer-web-dist.sh"
: > "$wrapper_root/crates/oasis7_viewer/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm"
OASIS7_LOCAL_CHECK=0 OASIS7_FORCE_VIEWER_SOFTWARE_SAFE_BUILD=0 \
FAKE_FRESHNESS_MODE=compat FRESHNESS_MODE_LOG="$TMPDIR/default-freshness-modes" \
COPY_ARGS_LOG="$TMPDIR/default-copy-args" "$wrapper_root/scripts/build-viewer-software-safe.sh" >/dev/null
diff -u <(printf 'compat\n') "$TMPDIR/default-freshness-modes"
if grep -Fxq -- '--canonical-only' "$TMPDIR/default-copy-args"; then
  echo 'default Viewer wrapper unexpectedly switched to canonical-only' >&2; exit 1
fi
OASIS7_LOCAL_CHECK=0 OASIS7_FORCE_VIEWER_SOFTWARE_SAFE_BUILD=0 \
FAKE_FRESHNESS_MODE=canonical FRESHNESS_MODE_LOG="$TMPDIR/canonical-freshness-modes" \
COPY_ARGS_LOG="$TMPDIR/canonical-copy-args" "$wrapper_root/scripts/build-viewer-software-safe.sh" \
  --canonical-only --optional-payload-dir "$TMPDIR/optional" >/dev/null
diff -u <(printf '%s\n' --canonical-only) "$TMPDIR/canonical-freshness-modes"
grep -Fxq -- '--canonical-only' "$TMPDIR/canonical-copy-args"
grep -Fxq -- '--optional-payload-dir' "$TMPDIR/canonical-copy-args"
grep -Fxq -- "$TMPDIR/optional" "$TMPDIR/canonical-copy-args"
# A fresh legacy source is valid input to a canonical-only consumer. It strips
# aliases and rewrites the manifest, without recomputing the WASM build.
OASIS7_LOCAL_CHECK=0 OASIS7_FORCE_VIEWER_SOFTWARE_SAFE_BUILD=0 \
FAKE_FRESHNESS_MODE=compat FRESHNESS_MODE_LOG="$TMPDIR/compat-to-canonical-modes" \
COPY_ARGS_LOG="$TMPDIR/compat-to-canonical-copy-args" "$wrapper_root/scripts/build-viewer-software-safe.sh" \
  --canonical-only >/dev/null
diff -u <(printf '%s\n' --canonical-only compat) "$TMPDIR/compat-to-canonical-modes"
grep -Fxq -- '--canonical-only' "$TMPDIR/compat-to-canonical-copy-args"
# Default compat must never silently reuse canonical-only output.
if OASIS7_LOCAL_CHECK=0 OASIS7_FORCE_VIEWER_SOFTWARE_SAFE_BUILD=0 \
  FAKE_FRESHNESS_MODE=canonical FRESHNESS_MODE_LOG="$TMPDIR/canonical-to-compat-modes" \
  COPY_ARGS_LOG="$TMPDIR/canonical-to-compat-copy-args" \
  "$wrapper_root/scripts/build-viewer-software-safe.sh" >/dev/null 2>&1; then
  echo 'default wrapper incorrectly reused a canonical-only dist' >&2; exit 1
fi
diff -u <(printf 'compat\n') "$TMPDIR/canonical-to-compat-modes"
[[ ! -e "$TMPDIR/canonical-to-compat-copy-args" ]]
if OASIS7_LOCAL_CHECK=0 OASIS7_FORCE_VIEWER_SOFTWARE_SAFE_BUILD=0 COPY_ARGS_LOG="$TMPDIR/duplicate-copy-args" \
  "$wrapper_root/scripts/build-viewer-software-safe.sh" --canonical-only --canonical-only \
  >/dev/null 2>&1; then
  echo 'Viewer wrapper accepted duplicate canonical-only flags' >&2; exit 1
fi

# A forced/cold build must select the source mode before the copy consumer.
# Stub only the external build command; execute the actual production wrapper.
mkdir -p "$wrapper_root/bin"
cat > "$wrapper_root/scripts/ensure-wasm-bindgen-cli.sh" <<'SH'
#!/usr/bin/env bash
printf '/fixture/wasm-bindgen\n'
SH
cat > "$wrapper_root/bin/npm" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$@" > "$NPM_ARGS_LOG"
printf '%s\n' "$WASM_BINDGEN_BIN" > "$BINDGEN_LOG"
if [[ "${FAIL_BUILD:-0}" == 1 ]]; then exit 23; fi
SH
chmod +x "$wrapper_root/scripts/ensure-wasm-bindgen-cli.sh" "$wrapper_root/bin/npm"
for mode in default canonical; do
  args=()
  build_script=build:software-safe
  if [[ "$mode" == canonical ]]; then
    args+=(--canonical-only)
    build_script=build:viewer:canonical-only
  fi
  PATH="$wrapper_root/bin:$PATH" OASIS7_LOCAL_CHECK=0 OASIS7_FORCE_VIEWER_SOFTWARE_SAFE_BUILD=1 \
    OASIS7_VIEWER_OPTIONAL_PAYLOAD_DIR= FAKE_FRESHNESS_MODE=none \
    NPM_ARGS_LOG="$TMPDIR/$mode-build-npm" BINDGEN_LOG="$TMPDIR/$mode-build-bindgen" \
    COPY_ARGS_LOG="$TMPDIR/$mode-build-copy" \
    "$wrapper_root/scripts/build-viewer-software-safe.sh" "${args[@]}" >/dev/null
  diff -u <(printf '%s\n' --prefix crates/oasis7_viewer run "$build_script") "$TMPDIR/$mode-build-npm"
  diff -u <(printf '/fixture/wasm-bindgen\n') "$TMPDIR/$mode-build-bindgen"
  diff -u <(printf '%s\n' --dist-dir "$wrapper_root/crates/oasis7_viewer/dist" "${args[@]}") "$TMPDIR/$mode-build-copy"
done
if PATH="$wrapper_root/bin:$PATH" OASIS7_LOCAL_CHECK=0 OASIS7_FORCE_VIEWER_SOFTWARE_SAFE_BUILD=1 \
  FAIL_BUILD=1 NPM_ARGS_LOG="$TMPDIR/failed-build-npm" BINDGEN_LOG="$TMPDIR/failed-build-bindgen" \
  COPY_ARGS_LOG="$TMPDIR/failed-build-copy" \
  "$wrapper_root/scripts/build-viewer-software-safe.sh" --canonical-only >/dev/null 2>&1; then
  echo 'canonical source build failure was swallowed' >&2; exit 1
fi
[[ ! -e "$TMPDIR/failed-build-copy" ]]
echo 'Viewer wrapper source build mode forwarding: OK'

# The trusted workflow helper runs against the selected business checkout.
# Exercise its real argument forwarding and failure propagation for both profiles.
delivery_root="$TMPDIR/release-web-builder-fixture"
mkdir -p "$delivery_root/scripts"
for consumer in build-viewer-software-safe.sh copy-viewer-web-dist.sh package-viewer-web-delivery.sh; do
  cat > "$delivery_root/scripts/$consumer" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
consumer="${0##*/}"
printf "%s\n" "$@" > "$DELIVERY_LOG/$consumer"
if [[ "${FAIL_CONSUMER:-}" == "$consumer" ]]; then exit 23; fi
SH
  chmod +x "$delivery_root/scripts/$consumer"
done
delivery_helper="$ROOT_DIR/scripts/package-build-web-dists.sh"
for profile in release mainnet; do
  output_dir=output/release
  if [[ "$profile" == mainnet ]]; then output_dir=output/mainnet-packages; fi
  for mode in default canonical; do
    log="$TMPDIR/$profile-$mode-delivery-log"
    mkdir -p "$log"
    args=()
    if [[ "$mode" == canonical ]]; then args+=(--canonical-only); fi
    (cd "$delivery_root" && DELIVERY_LOG="$log" bash "$delivery_helper" "$profile" "${args[@]}")
    diff -u <(printf "%s\n" --optional-payload-dir "$output_dir/viewer-optional-payload" "${args[@]}") "$log/build-viewer-software-safe.sh"
    diff -u <(printf "%s\n" --dist-dir "$output_dir/web-dist" --optional-payload-dir "$output_dir/viewer-optional-payload" "${args[@]}") "$log/copy-viewer-web-dist.sh"
    diff -u <(printf "%s\n" --web-dist "$output_dir/web-dist" --optional-payload-dir "$output_dir/viewer-optional-payload" --out-file "$output_dir/oasis7-viewer-web-delivery.tar.gz" "${args[@]}") "$log/package-viewer-web-delivery.sh"
    [[ -d "$delivery_root/$output_dir/web-dist" && -d "$delivery_root/$output_dir/viewer-optional-payload" ]]
  done
done
log="$TMPDIR/invalid-delivery-log"
mkdir -p "$log"
for invalid in --unknown mainnet; do
  if (cd "$delivery_root" && DELIVERY_LOG="$log" bash "$delivery_helper" release "$invalid") >/dev/null 2>&1; then
    echo "release Web helper accepted invalid argument: $invalid" >&2; exit 1
  fi
done
if (cd "$delivery_root" && DELIVERY_LOG="$log" bash "$delivery_helper" release --canonical-only --canonical-only) >/dev/null 2>&1; then
  echo "release Web helper accepted duplicate mode" >&2; exit 1
fi
[[ -z "$(ls -A "$log")" ]]
if (cd "$delivery_root" && DELIVERY_LOG="$log" FAIL_CONSUMER=build-viewer-software-safe.sh bash "$delivery_helper" release --canonical-only); then
  echo "release Web helper continued after source consumer failure" >&2; exit 1
else
  [[ $? == 23 ]]
fi
[[ -f "$log/build-viewer-software-safe.sh" && ! -e "$log/copy-viewer-web-dist.sh" && ! -e "$log/package-viewer-web-delivery.sh" ]]
echo "release/mainnet Web builder forwarding: OK"

((failures == 0))
echo "copy-viewer-web-dist isolated outputs: OK"
