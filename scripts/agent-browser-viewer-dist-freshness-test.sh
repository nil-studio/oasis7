#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/agent-browser-lib.sh"

tmp_repo="$(mktemp -d)"
cleanup() {
  rm -rf "$tmp_repo"
}
trap cleanup EXIT

mkdir -p \
  "$tmp_repo/bin" \
  "$tmp_repo/crates/oasis7_viewer/dist" \
  "$tmp_repo/crates/oasis7_proto/src" \
  "$tmp_repo/crates/oasis7_viewer/dist/pixel-world-bridge/webgl2" \
  "$tmp_repo/crates/oasis7_viewer/dist/browser-game-client"

printf '<!doctype html>old dist\n' > "$tmp_repo/crates/oasis7_viewer/dist/index.html"
printf '<!doctype html>old dist\n' > "$tmp_repo/crates/oasis7_viewer/dist/viewer.html"
printf '<!doctype html>old dist\n' > "$tmp_repo/crates/oasis7_viewer/dist/software_safe.html"
printf 'console.log("dist viewer old");\n' > "$tmp_repo/crates/oasis7_viewer/dist/viewer.js"
printf 'import "./viewer.js";\n' > "$tmp_repo/crates/oasis7_viewer/dist/software_safe.js"
printf '<!doctype html>canonical claim evidence old\n' > "$tmp_repo/crates/oasis7_viewer/dist/viewer_first_agent_claim_evidence.html"
printf '<!doctype html>claim evidence old\n' > "$tmp_repo/crates/oasis7_viewer/dist/software_safe_first_agent_claim_evidence.html"
printf '<!doctype html><script type="module" src="./viewer.js"></script>\n' > "$tmp_repo/crates/oasis7_viewer/viewer.html"
for css_file in viewer_base.css viewer_base_tokens.css viewer_base_layout.css viewer_base_components.css viewer_terminal_shell.css viewer_terminal_shell_base.css viewer_terminal_shell_panels.css; do
  printf '/* canonical %s */\n' "$css_file" > "$tmp_repo/crates/oasis7_viewer/$css_file"
  printf '/* old %s */\n' "$css_file" > "$tmp_repo/crates/oasis7_viewer/dist/$css_file"
done
printf 'export const client = true;\n' > "$tmp_repo/crates/oasis7_viewer/dist/browser-game-client/oasis7_browser_game_client.js"
printf '\0asm\n' > "$tmp_repo/crates/oasis7_viewer/dist/browser-game-client/oasis7_browser_game_client_bg.wasm"
cat > "$tmp_repo/crates/oasis7_viewer/viewer_first_agent_claim_evidence.html" <<'HTML'
<!doctype html>
<html><head><title>viewer first agent claim evidence</title></head><body>
<iframe id="viewer-frame" src="./viewer.html?test_api=1&connect=0" title="viewer first agent claim evidence"></iframe>
<script>const snapshot = { eligible_balance_after: 0, upkeep_runway_epochs: 0 };
document.getElementById("viewer-frame");</script>
</body></html>
HTML
printf '{"name":"oasis7-viewer-ui","scripts":{"build:viewer":"echo ok","build:software-safe":"echo ok"}}\n' > "$tmp_repo/crates/oasis7_viewer/package.json"
printf '{"lockfileVersion":3}\n' > "$tmp_repo/crates/oasis7_viewer/package-lock.json"
printf 'export default {};\n' > "$tmp_repo/crates/oasis7_viewer/vite.software-safe.config.mjs"
mkdir -p \
  "$tmp_repo/crates/oasis7_viewer/scripts" \
  "$tmp_repo/crates/oasis7_viewer/software_safe_src" \
  "$tmp_repo/crates/pixel_world_bridge/src"
printf 'console.log("finalize");\n' > "$tmp_repo/crates/oasis7_viewer/scripts/finalize-software-safe-build.mjs"
printf 'console.log("src");\n' > "$tmp_repo/crates/oasis7_viewer/software_safe_src/main.jsx"
printf 'export function createPixelWorldBridge() { return \"old\"; }\n' > "$tmp_repo/crates/oasis7_viewer/dist/pixel-world-bridge/pixel_world_bridge.js"
printf 'export function createPixelWorldBridge() { return "old-webgl2"; }\n' > "$tmp_repo/crates/oasis7_viewer/dist/pixel-world-bridge/webgl2/pixel_world_bridge.js"
printf 'export function initSync() {}\n' > "$tmp_repo/crates/oasis7_viewer/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen.js"
printf 'wasm\n' > "$tmp_repo/crates/oasis7_viewer/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm"
printf 'icon\n' > "$tmp_repo/crates/oasis7_viewer/favicon.ico"
printf 'icon\n' > "$tmp_repo/crates/oasis7_viewer/dist/favicon.ico"
printf '[package]\nname = "pixel_world_bridge"\nversion = "0.0.0"\n' > "$tmp_repo/crates/pixel_world_bridge/Cargo.toml"
printf 'pub fn ping() {}\n' > "$tmp_repo/crates/pixel_world_bridge/src/lib.rs"
printf '[package]\nname = "oasis7_proto"\nversion = "0.0.0"\n' > "$tmp_repo/crates/oasis7_proto/Cargo.toml"
printf 'pub const VIEWER_PROTOCOL_VERSION: u32 = 1;\n' > "$tmp_repo/crates/oasis7_proto/src/viewer.rs"
printf '# lock\n' > "$tmp_repo/Cargo.lock"
printf '[workspace]\nmembers = []\n' > "$tmp_repo/Cargo.toml"

touch -d '2026-03-17 00:00:00' \
  "$tmp_repo/crates/oasis7_viewer/dist/index.html" \
  "$tmp_repo/crates/oasis7_viewer/dist/viewer.html" \
  "$tmp_repo/crates/oasis7_viewer/dist/software_safe.html" \
  "$tmp_repo/crates/oasis7_viewer/dist/viewer.js" \
  "$tmp_repo/crates/oasis7_viewer/dist/software_safe.js" \
  "$tmp_repo/crates/oasis7_viewer/dist/viewer_first_agent_claim_evidence.html" \
  "$tmp_repo/crates/oasis7_viewer/dist/software_safe_first_agent_claim_evidence.html" \
  "$tmp_repo/crates/oasis7_viewer/dist/pixel-world-bridge/pixel_world_bridge.js" \
  "$tmp_repo/crates/oasis7_viewer/dist/pixel-world-bridge/webgl2/pixel_world_bridge.js" \
  "$tmp_repo/crates/oasis7_viewer/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen.js" \
  "$tmp_repo/crates/oasis7_viewer/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm" \
  "$tmp_repo/crates/oasis7_viewer/dist/favicon.ico" \
  "$tmp_repo/crates/oasis7_viewer/viewer.html" \
  "$tmp_repo/crates/oasis7_viewer/viewer_first_agent_claim_evidence.html" \
  "$tmp_repo/crates/oasis7_viewer/favicon.ico"

cat > "$tmp_repo/bin/npm" <<'NPM'
#!/usr/bin/env bash
set -euo pipefail
if [[ "$1" != "--prefix" || "$3" != "run" || "$4" != "build:software-safe" ]]; then
  echo "unexpected npm args: $*" >&2
  exit 1
fi
printf 'software safe rebuild\n'
cp crates/oasis7_viewer/viewer.html crates/oasis7_viewer/dist/software_safe.html
printf '// Generated canonical Viewer bundle; source truth lives in ./software_safe_src/.\nconsole.log("rebuilt dist viewer");\n' \
  > crates/oasis7_viewer/dist/viewer.js
printf '// Generated compat alias; canonical bundle truth lives in ./viewer.js.\nimport "./viewer.js";\n' \
  > crates/oasis7_viewer/dist/software_safe.js
sed \
  -e 's/<title>viewer first agent claim evidence<\/title>/<title>software_safe compatibility first agent claim evidence<\/title>/' \
  -e 's/id="viewer-frame"/id="software-safe-frame"/' \
  -e 's#./viewer.html?test_api=1\&connect=0#./software_safe.html?test_api=1\&connect=0#' \
  -e 's/title="viewer first agent claim evidence"/title="software_safe compatibility first agent claim evidence"/' \
  -e 's/document.getElementById("viewer-frame")/document.getElementById("software-safe-frame")/' \
  crates/oasis7_viewer/viewer_first_agent_claim_evidence.html \
  > crates/oasis7_viewer/dist/software_safe_first_agent_claim_evidence.html
NPM
chmod +x "$tmp_repo/bin/npm"

resolved_dir="$({ PATH="$tmp_repo/bin:$PATH" resolve_viewer_static_dir_for_web_closure "$tmp_repo" web "$tmp_repo/output/check"; } 2>"$tmp_repo/stderr.log")"
expected_dir="$tmp_repo/output/check/web-dist"

if [[ "$resolved_dir" != "$expected_dir" ]]; then
  echo "expected rebuilt dir '$expected_dir', got '$resolved_dir'" >&2
  exit 1
fi

if [[ ! -f "$expected_dir/index.html" ]]; then
  echo "expected rebuilt dist index at $expected_dir/index.html" >&2
  exit 1
fi
if ! cmp -s "$tmp_repo/crates/oasis7_viewer/viewer.html" "$expected_dir/software_safe.html"; then
  echo "expected rebuilt dist compatibility HTML to come from canonical viewer.html" >&2
  exit 1
fi
if ! cmp -s "$tmp_repo/crates/oasis7_viewer/dist/viewer.js" "$expected_dir/viewer.js"; then
  echo "expected rebuilt dist viewer.js to come from dist/viewer.js" >&2
  exit 1
fi
if ! grep -Fq 'import "./viewer.js";' "$expected_dir/software_safe.js"; then
  echo "expected rebuilt dist compatibility JS to import canonical viewer.js" >&2
  exit 1
fi
if ! grep -Fq 'src="./software_safe.html?test_api=1&connect=0"' \
  "$expected_dir/software_safe_first_agent_claim_evidence.html" \
  || ! grep -Fq 'eligible_balance_after:' "$expected_dir/software_safe_first_agent_claim_evidence.html" \
  || ! grep -Fq 'upkeep_runway_epochs:' "$expected_dir/software_safe_first_agent_claim_evidence.html"; then
  echo "expected rebuilt compatibility evidence page to preserve served route and current claim fields" >&2
  exit 1
fi

if [[ ! -f "$expected_dir/pixel-world-bridge/pixel_world_bridge.js" ]]; then
  echo "expected rebuilt dist pixel world runtime at $expected_dir/pixel-world-bridge/pixel_world_bridge.js" >&2
  exit 1
fi
if [[ ! -f "$expected_dir/pixel-world-bridge/webgl2/pixel_world_bridge.js" ]]; then
  echo "expected rebuilt dist webgl2 pixel world wrapper" >&2
  exit 1
fi
if [[ ! -f "$expected_dir/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm" ]]; then
  echo "expected rebuilt dist webgl2 pixel world wasm" >&2
  exit 1
fi

if [[ ! -f "$expected_dir/.oasis7-viewer-dist-manifest.json" ]]; then
  echo "expected rebuilt dist manifest at $expected_dir/.oasis7-viewer-dist-manifest.json" >&2
  exit 1
fi

if ! grep -Fq 'npm --prefix' "$tmp_repo/stderr.log"; then
  echo "expected freshness helper to trigger viewer rebuild" >&2
  cat "$tmp_repo/stderr.log" >&2
  exit 1
fi

assert_full_dist_contract() {
  local dist_out=$1 viewer_dir="$tmp_repo/crates/oasis7_viewer"
  viewer_web_dist_check_freshness "$tmp_repo" "$dist_out" >/dev/null
  while read -r source_rel dist_rel; do
    cmp -s "$viewer_dir/$source_rel" "$dist_out/$dist_rel" || {
      echo "expected copied contract file '$dist_rel' in $dist_out to match '$source_rel'" >&2
      exit 1
    }
  done < <(viewer_web_dist_contract_pairs)
  for runtime_rel in \
    browser-game-client/oasis7_browser_game_client.js \
    browser-game-client/oasis7_browser_game_client_bg.wasm \
    pixel-world-bridge/pixel_world_bridge.js \
    pixel-world-bridge/webgl2/pixel_world_bridge.js \
    pixel-world-bridge/webgl2/pixel_world_bridge_bindgen.js \
    pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm; do
    cmp -s "$viewer_dir/dist/$runtime_rel" "$dist_out/$runtime_rel" || {
      echo "expected runtime artifact '$runtime_rel' in $dist_out to match generated dist" >&2
      exit 1
    }
  done
}
assert_full_dist_contract "$expected_dir"

assert_canonical_only_dist_contract() {
  local dist_out=$1 viewer_dir="$tmp_repo/crates/oasis7_viewer"
  viewer_web_dist_check_freshness "$tmp_repo" "$dist_out" --canonical-only >/dev/null
  for alias in software_safe.html software_safe.js software_safe_first_agent_claim_evidence.html; do
    if [[ -e "$dist_out/$alias" || -L "$dist_out/$alias" ]]; then
      echo "canonical-only browser dist retains retired route: $alias" >&2
      exit 1
    fi
  done
  for rel in viewer.html viewer.js viewer_base.css viewer_terminal_shell.css \
    viewer_first_agent_claim_evidence.html favicon.ico \
    browser-game-client/oasis7_browser_game_client_bg.wasm \
    pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm; do
    local source="$viewer_dir/$rel"
    if [[ "$rel" == viewer.js || "$rel" == browser-game-client/* || "$rel" == pixel-world-bridge/* ]]; then
      source="$viewer_dir/dist/$rel"
    fi
    cmp -s "$source" "$dist_out/$rel" || {
      echo "canonical-only browser dist lost or changed $rel" >&2
      exit 1
    }
  done
}

# Non-executable copy helper in $tmp_repo/scripts still runs canonical copy contract.
mkdir -p "$tmp_repo/scripts"
cp "$ROOT_DIR/scripts/copy-viewer-web-dist.sh" "$ROOT_DIR/scripts/viewer-web-dist-contract.sh" "$tmp_repo/scripts/"
chmod 0644 "$tmp_repo/scripts/copy-viewer-web-dist.sh" "$tmp_repo/scripts/viewer-web-dist-contract.sh"
nonexec_dir="$({ PATH="$tmp_repo/bin:$PATH" resolve_viewer_static_dir_for_web_closure "$tmp_repo" web "$tmp_repo/output/nonexec"; } 2>"$tmp_repo/nonexec-stderr.log")"
assert_full_dist_contract "$nonexec_dir"
rm -rf "$tmp_repo/scripts"

# Symlinked agent-browser-lib.sh and relative repo_root ("." and subdir) resolve against caller PWD.
mkdir -p "$tmp_repo/symlink-sandbox"
ln -s "$ROOT_DIR/scripts/agent-browser-lib.sh" "$tmp_repo/symlink-sandbox/agent-browser-lib.sh"
symlink_dir="$(PATH="$tmp_repo/bin:$PATH" bash -c 'set -euo pipefail; source "$1"; cd "$2"; resolve_viewer_static_dir_for_web_closure "." web "output/rel-dot"' _ "$tmp_repo/symlink-sandbox/agent-browser-lib.sh" "$tmp_repo" 2>"$tmp_repo/symlink-stderr.log")"
[[ "$symlink_dir" == "./output/rel-dot/web-dist" ]] || { echo "expected './output/rel-dot/web-dist', got '$symlink_dir'" >&2; exit 1; }
assert_full_dist_contract "$tmp_repo/output/rel-dot/web-dist"
rel_sub_dir="$(cd "$(dirname "$tmp_repo")" && PATH="$tmp_repo/bin:$PATH" resolve_viewer_static_dir_for_web_closure "$(basename "$tmp_repo")" web "output/rel-sub" 2>/dev/null)"
[[ "$rel_sub_dir" == "$(basename "$tmp_repo")/output/rel-sub/web-dist" ]] || { echo "unexpected rel-sub dir '$rel_sub_dir'" >&2; exit 1; }
assert_full_dist_contract "$tmp_repo/output/rel-sub/web-dist"

refresh_canonical_dist() {
  rm -rf "$tmp_repo/crates/oasis7_viewer/dist"
  cp -R "$expected_dir" "$tmp_repo/crates/oasis7_viewer/dist"
  viewer_web_dist_write_manifest "$tmp_repo" "$tmp_repo/crates/oasis7_viewer/dist"
}
refresh_canonical_dist
fresh_hit_dir="$({ PATH="$tmp_repo/bin:$PATH" resolve_viewer_static_dir_for_web_closure "$tmp_repo" web "$tmp_repo/output/fresh-hit"; } 2>"$tmp_repo/fresh-hit-stderr.log")"
[[ "$fresh_hit_dir" == "$tmp_repo/crates/oasis7_viewer/dist" ]] || { echo "expected fresh dist cache hit, got '$fresh_hit_dir'" >&2; exit 1; }
! grep -Fq 'npm --prefix' "$tmp_repo/fresh-hit-stderr.log" || { echo "unexpected rebuild on fresh dist" >&2; exit 1; }

# An opt-in consumer copies a fresh compat producer into a separate
# canonical-only output without rebuilding or mutating the active source.
canonical_hit_dir="$({ PATH="$tmp_repo/bin:$PATH" resolve_viewer_static_dir_for_web_closure "$tmp_repo" web "$tmp_repo/output/canonical-hit" --canonical-only; } 2>"$tmp_repo/canonical-hit-stderr.log")"
[[ "$canonical_hit_dir" == "$tmp_repo/output/canonical-hit/web-dist" ]] || {
  echo "unexpected canonical-only browser dist '$canonical_hit_dir'" >&2
  exit 1
}
assert_canonical_only_dist_contract "$canonical_hit_dir"
[[ -f "$tmp_repo/crates/oasis7_viewer/dist/software_safe.html" ]] || {
  echo "canonical-only browser consumer modified its compat source" >&2
  exit 1
}
! grep -Fq 'npm --prefix' "$tmp_repo/canonical-hit-stderr.log" || {
  echo "canonical-only browser dist should reuse a fresh producer" >&2
  exit 1
}
if viewer_web_dist_check_freshness "$tmp_repo" "$canonical_hit_dir" >/dev/null 2>&1; then
  echo "canonical-only browser output passed the legacy compat contract" >&2
  exit 1
fi
if PATH="$tmp_repo/bin:$PATH" resolve_viewer_static_dir_for_web_closure "$tmp_repo" web "$tmp_repo/output/invalid" --invalid >/dev/null 2>&1; then
  echo "unknown Viewer dist mode accepted" >&2
  exit 1
fi

rm -rf "$tmp_repo/crates/oasis7_viewer/dist/pixel-world-bridge"
cat > "$tmp_repo/bin/npm" <<'NPM'
#!/usr/bin/env bash
set -euo pipefail
if [[ "$1" != "--prefix" || "$3" != "run" \
  || ( "$4" != "build:software-safe" && "$4" != "build:viewer:canonical-only" ) ]]; then
  echo "unexpected npm args: $*" >&2
  exit 1
fi
if [[ -n "${SOURCE_MODE_LOG:-}" ]]; then printf '%s\n' "$4" >> "$SOURCE_MODE_LOG"; fi
mkdir -p crates/oasis7_viewer/dist/pixel-world-bridge/webgl2 crates/oasis7_viewer/dist/browser-game-client
printf 'export function createPixelWorldBridge() { return "rebuilt"; }\n' \
  > crates/oasis7_viewer/dist/pixel-world-bridge/pixel_world_bridge.js
printf 'export function createPixelWorldBridge() { return "rebuilt-webgl2"; }\n' \
  > crates/oasis7_viewer/dist/pixel-world-bridge/webgl2/pixel_world_bridge.js
printf 'export function initSync() {}\n' \
  > crates/oasis7_viewer/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen.js
printf 'wasm\n' \
  > crates/oasis7_viewer/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen_bg.wasm
printf 'export const client = true;\n' \
  > crates/oasis7_viewer/dist/browser-game-client/oasis7_browser_game_client.js
printf '\0asm\n' \
  > crates/oasis7_viewer/dist/browser-game-client/oasis7_browser_game_client_bg.wasm
if [[ "$4" == build:viewer:canonical-only ]]; then
  rm -f crates/oasis7_viewer/dist/software_safe.html \
    crates/oasis7_viewer/dist/software_safe.js \
    crates/oasis7_viewer/dist/software_safe_first_agent_claim_evidence.html
fi
printf 'software safe rebuild missing bridge\n'
NPM
chmod +x "$tmp_repo/bin/npm"

resolved_missing_bridge_dir="$({ PATH="$tmp_repo/bin:$PATH" SOURCE_MODE_LOG="$tmp_repo/source-modes" resolve_viewer_static_dir_for_web_closure "$tmp_repo" web "$tmp_repo/output/missing-bridge"; } 2>"$tmp_repo/missing-bridge-stderr.log")"
expected_missing_bridge_dir="$tmp_repo/output/missing-bridge/web-dist"

if [[ "$resolved_missing_bridge_dir" != "$expected_missing_bridge_dir" ]]; then
  echo "expected missing pixel bridge to trigger rebuilt dir '$expected_missing_bridge_dir', got '$resolved_missing_bridge_dir'" >&2
  exit 1
fi
assert_full_dist_contract "$expected_missing_bridge_dir"
# Missing protocol WASM forces a second real rebuild in opt-in mode.
rm -f "$tmp_repo/crates/oasis7_viewer/dist/browser-game-client/oasis7_browser_game_client_bg.wasm"
canonical_rebuilt_dir="$({ PATH="$tmp_repo/bin:$PATH" SOURCE_MODE_LOG="$tmp_repo/source-modes" resolve_viewer_static_dir_for_web_closure "$tmp_repo" web "$tmp_repo/output/canonical-rebuilt" --canonical-only; } 2>"$tmp_repo/canonical-rebuilt-stderr.log")"
[[ "$canonical_rebuilt_dir" == "$tmp_repo/output/canonical-rebuilt/web-dist" ]] || {
  echo "canonical-only stale source failed to rebuild into its own dist" >&2
  exit 1
}
assert_canonical_only_dist_contract "$canonical_rebuilt_dir"
diff -u <(printf '%s\n' build:software-safe build:viewer:canonical-only) "$tmp_repo/source-modes"
for alias in software_safe.html software_safe.js software_safe_first_agent_claim_evidence.html; do
  [[ ! -e "$tmp_repo/crates/oasis7_viewer/dist/$alias" ]] || {
    echo "canonical-only cold source builder kept legacy alias: $alias" >&2; exit 1
  }
done
grep -Fq 'build:viewer:canonical-only' "$tmp_repo/canonical-rebuilt-stderr.log" || {
  echo 'canonical-only browser source rebuild used wrong script' >&2; exit 1
}
grep -Fq 'npm --prefix' "$tmp_repo/canonical-rebuilt-stderr.log" || {
  echo "stale canonical-only browser dist did not rebuild" >&2
  exit 1
}
if ! grep -Fq 'npm --prefix' "$tmp_repo/missing-bridge-stderr.log"; then
  echo "expected missing pixel bridge to trigger viewer rebuild" >&2
  cat "$tmp_repo/missing-bridge-stderr.log" >&2
  exit 1
fi

# Also execute the production wrapper selection path, not merely the fallback
# npm command. A stale canonical-only request must forward the same explicit
# source mode to the existing build-viewer-software-safe.sh helper.
mkdir -p "$tmp_repo/scripts"
cat > "$tmp_repo/scripts/build-viewer-software-safe.sh" <<'WRAPPER'
#!/usr/bin/env bash
set -euo pipefail
[[ $# == 1 && "$1" == --canonical-only ]] || {
  echo "unexpected Viewer wrapper source mode: $*" >&2; exit 43
}
printf '%s\n' "$@" > "$WRAPPER_MODE_LOG"
npm --prefix crates/oasis7_viewer run build:viewer:canonical-only
WRAPPER
chmod +x "$tmp_repo/scripts/build-viewer-software-safe.sh"
rm -f "$tmp_repo/crates/oasis7_viewer/dist/browser-game-client/oasis7_browser_game_client_bg.wasm"
wrapper_canonical_dir="$({ PATH="$tmp_repo/bin:$PATH" WRAPPER_MODE_LOG="$tmp_repo/wrapper-mode" \
  resolve_viewer_static_dir_for_web_closure "$tmp_repo" web "$tmp_repo/output/wrapper-canonical" --canonical-only; } \
  2>"$tmp_repo/wrapper-canonical-stderr.log")"
[[ "$wrapper_canonical_dir" == "$tmp_repo/output/wrapper-canonical/web-dist" ]] || {
  echo "canonical-only wrapper rebuilt unexpected dist: $wrapper_canonical_dir" >&2; exit 1
}
assert_canonical_only_dist_contract "$wrapper_canonical_dir"
diff -u <(printf '%s\n' --canonical-only) "$tmp_repo/wrapper-mode"
rm "$tmp_repo/scripts/build-viewer-software-safe.sh"

for case_spec in \
  "missing-css:rm -f $tmp_repo/crates/oasis7_viewer/dist/viewer_base.css" \
  "missing-client:rm -f $tmp_repo/crates/oasis7_viewer/dist/browser-game-client/oasis7_browser_game_client_bg.wasm" \
  "drifted-size:printf '// truncated\n' > $tmp_repo/crates/oasis7_viewer/dist/pixel-world-bridge/webgl2/pixel_world_bridge_bindgen.js" \
  "split-manifest:printf '{}\n' > $tmp_repo/crates/oasis7_viewer/dist/optional-payloads.json"; do
  case_name="${case_spec%%:*}"
  refresh_canonical_dist
  eval "${case_spec#*:}"
  case_out="$({ PATH="$tmp_repo/bin:$PATH" resolve_viewer_static_dir_for_web_closure "$tmp_repo" web "$tmp_repo/output/$case_name"; } 2>/dev/null)"
  [[ "$case_out" == "$tmp_repo/output/$case_name/web-dist" ]] || { echo "expected rebuild for $case_name, got '$case_out'" >&2; exit 1; }
  assert_full_dist_contract "$case_out"
done

cat > "$tmp_repo/bin/npm" <<'NPM'
#!/usr/bin/env bash
set -euo pipefail
rm -f crates/oasis7_viewer/dist/browser-game-client/oasis7_browser_game_client_bg.wasm
NPM
chmod +x "$tmp_repo/bin/npm"
rm -f "$tmp_repo/crates/oasis7_viewer/dist/.oasis7-viewer-dist-manifest.json"
if PATH="$tmp_repo/bin:$PATH" resolve_viewer_static_dir_for_web_closure "$tmp_repo" web "$tmp_repo/output/incomplete" > /dev/null 2>"$tmp_repo/incomplete-stderr.log"; then
  echo "expected missing browser-game-client WASM to fail dist copy" >&2
  exit 1
fi
grep -Fq "viewer web dist copy failed" "$tmp_repo/incomplete-stderr.log" || { cat "$tmp_repo/incomplete-stderr.log" >&2; exit 1; }

cat > "$tmp_repo/bin/npm" <<'NPM'
#!/usr/bin/env bash
set -euo pipefail
echo "simulated npm failure" >&2
exit 42
NPM
chmod +x "$tmp_repo/bin/npm"

if failing_resolved_dir="$({ PATH="$tmp_repo/bin:$PATH" resolve_viewer_static_dir_for_web_closure "$tmp_repo" web "$tmp_repo/output/failing"; } 2>"$tmp_repo/failing-stderr.log")"; then
  echo "expected freshness helper to fail when viewer rebuild fails, got '$failing_resolved_dir'" >&2
  exit 1
fi
if ! grep -Fq "viewer software-safe build failed" "$tmp_repo/failing-stderr.log"; then
  echo "expected explicit viewer build failure in stderr" >&2
  cat "$tmp_repo/failing-stderr.log" >&2
  exit 1
fi

echo "agent-browser viewer dist freshness tests passed"
