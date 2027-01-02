#!/usr/bin/env bash
set -euo pipefail
# Preserve the failing command identity; the operational CI otherwise stops
# without an error line when one of the test's silent assertions fails.
trap 'printf "launcher bundle fixture failed at line %s: %s\n" "$LINENO" "$BASH_COMMAND" >&2' ERR
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
mkdir -p "$TMP/repo/scripts" "$TMP/repo/crates/oasis7_proto/src" "$TMP/cache/debug" "$TMP/web" "$TMP/launcher"
cp "$ROOT/scripts/"{build-game-launcher-bundle.sh,bundle-freshness-lib.sh,validate-release-platform-entrypoints.sh,package-native-stage.py,package-provision-local-gateway.py} "$TMP/repo/scripts/"
printf 'pub const VIEWER_PROTOCOL_VERSION: u32 = 1;\n' >"$TMP/repo/crates/oasis7_proto/src/viewer.rs"
printf '<!doctype html><script type="module" src="./viewer.js"></script>\n' >"$TMP/web/index.html"
cp "$TMP/web/index.html" "$TMP/web/viewer.html"
mkdir -p "$TMP/web/browser-game-client" "$TMP/web/pixel-world-bridge"
printf 'client\n' > "$TMP/web/browser-game-client/oasis7_browser_game_client.js"
printf 'wasm\n' > "$TMP/web/browser-game-client/oasis7_browser_game_client_bg.wasm"
printf 'bridge\n' > "$TMP/web/pixel-world-bridge/pixel_world_bridge.js"
printf 'export const viewer = true;\n' >"$TMP/web/viewer.js"
for css in viewer_base.css viewer_base_tokens.css viewer_base_visual_fixtures.css viewer_base_shell_surfaces.css viewer_base_cards.css viewer_base_layout.css viewer_base_stage_controls.css viewer_base_components.css viewer_base_overlays.css viewer_terminal_shell.css viewer_terminal_shell_base.css viewer_terminal_shell_panels.css; do
  printf '/* %s */\n' "$css" > "$TMP/web/$css"
done
printf 'claim\n' > "$TMP/web/viewer_first_agent_claim_evidence.html"
printf 'icon\n' > "$TMP/web/favicon.ico"
printf '<!doctype html>\n' >"$TMP/launcher/index.html"
for binary in oasis7_game_launcher oasis7_local_server oasis7_session_worker oasis7-wasm-worker oasis7_chain_runtime oasis7_client_launcher; do
  printf '#!/usr/bin/env bash\nexit 0\n' >"$TMP/cache/debug/$binary"
  chmod +x "$TMP/cache/debug/$binary"
done
# Target has no source-side symlink or ordinary target; only helper resolution
# can find these artifacts. No operator binaries exist in this fixture.
cat >"$TMP/repo/scripts/cargo-dev-lib.sh" <<'LIB'
oasis7_cargo_dev_target_dir() { printf '%s\n' "$TEST_CACHE"; }
oasis7_cargo_dev() { printf '%s\n' "$*" >>"$TEST_CALLS"; }
LIB
TEST_CACHE="$TMP/cache" TEST_CALLS="$TMP/calls" bash "$TMP/repo/scripts/build-game-launcher-bundle.sh" \
  --profile dev --platform linux-x64 --target-triple x86_64-unknown-linux-gnu \
  --out-dir "$TMP/output" --web-dist "$TMP/web" --web-launcher-dist "$TMP/launcher" >"$TMP/log" 2>&1 && {
    echo 'cross-target fixture should require target-specific artifacts' >&2; exit 1;
  }
mkdir -p "$TMP/cache/x86_64-unknown-linux-gnu"
mv "$TMP/cache/debug" "$TMP/cache/x86_64-unknown-linux-gnu/debug"
printf 'stale target\n' >"$TMP/cache/x86_64-unknown-linux-gnu/debug/oasis7_viewer_live"
mkdir -p "$TMP/output/bin"
printf 'stale bundle\n' >"$TMP/output/bin/oasis7_viewer_live"
ln -s missing "$TMP/output/bin/oasis7_viewer_live.exe"
ln -s missing "$TMP/output/bin/oasis7_service_gateway.exe"
printf 'retired' >"$TMP/output/bin/oasis7_service_gateway"
ln -s missing "$TMP/output/bin/oasis7_session_worker.exe"
printf 'stale combined build' >"$TMP/output/bin/oasis7_session_worker"
TEST_CACHE="$TMP/cache" TEST_CALLS="$TMP/calls" bash "$TMP/repo/scripts/build-game-launcher-bundle.sh" \
  --profile dev --platform linux-x64 --target-triple x86_64-unknown-linux-gnu \
  --out-dir "$TMP/output" --web-dist "$TMP/web" --web-launcher-dist "$TMP/launcher" >"$TMP/log" 2>&1 || { cat "$TMP/log" >&2; exit 1; }
test -x "$TMP/output/bin/oasis7_game_launcher"
test -x "$TMP/output/bin/oasis7_local_server"
test -x "$TMP/output/bin/oasis7-wasm-worker"
cmp "$TMP/output/bin/provision-local-gateway.py" "$ROOT/scripts/package-provision-local-gateway.py"
test ! -e "$TMP/output/bin/oasis7_viewer_live"
test ! -L "$TMP/output/bin/oasis7_viewer_live.exe"
test ! -L "$TMP/output/bin/oasis7_service_gateway.exe"
test ! -e "$TMP/output/bin/oasis7_service_gateway"
test ! -L "$TMP/output/bin/oasis7_session_worker.exe"
test ! -e "$TMP/output/bin/oasis7_session_worker"
test -f "$TMP/cache/x86_64-unknown-linux-gnu/debug/oasis7_viewer_live"
grep -Fq 'build --target x86_64-unknown-linux-gnu' "$TMP/calls"
if grep -Fq 'oasis7_viewer_live' "$TMP/calls"; then exit 1; fi
if grep -Eq 'world_repair|registry_import|registry_audit' "$TMP/calls"; then exit 1; fi
# Native compilation can finish without Web inputs. Assembly must consume the exact
# stage without invoking Cargo, and must reject changed bytes/build tuples.
git -C "$TMP/repo" init -q
git -C "$TMP/repo" add scripts crates
git -C "$TMP/repo" -c user.name=fixture -c user.email=fixture@example.invalid commit -qm fixture
TEST_CACHE="$TMP/cache" TEST_CALLS="$TMP/calls" bash "$TMP/repo/scripts/build-game-launcher-bundle.sh" \
  --profile dev --platform linux-x64 --target-triple x86_64-unknown-linux-gnu \
  --out-dir "$TMP/native" --native-only >"$TMP/log" 2>&1 || { cat "$TMP/log" >&2; exit 1; }
test -f "$TMP/native/native-build.json"
if grep -Eq 'oasis7_session_worker|oasis7_runtime_host' "$TMP/calls"; then
  echo "Linux managed build enabled the Viewer host" >&2; exit 1
fi
TEST_CACHE="$TMP/cache" TEST_CALLS="$TMP/combined-calls" bash "$TMP/repo/scripts/build-game-launcher-bundle.sh" \
  --profile dev --platform linux-x64 --target-triple x86_64-unknown-linux-gnu \
  --out-dir "$TMP/combined" --native-only --with-session-worker >"$TMP/log" 2>&1 || { cat "$TMP/log" >&2; exit 1; }
grep -Fq -- '-p oasis7_runtime_host --bin oasis7_session_worker' "$TMP/combined-calls"
test -x "$TMP/combined/bin/oasis7_session_worker"
for mode in native combined; do
  opposite=()
  if [[ "$mode" == native ]]; then opposite+=(--with-session-worker); fi
  if TEST_CACHE="$TMP/cache" TEST_CALLS="$TMP/calls" bash "$TMP/repo/scripts/build-game-launcher-bundle.sh" \
    --profile dev --platform linux-x64 --target-triple x86_64-unknown-linux-gnu \
    --native-binaries "$TMP/$mode" --out-dir "$TMP/rejected-mode" --web-dist "$TMP/web" "${opposite[@]}" >"$TMP/log" 2>&1; then
    echo "native build reused across incompatible server modes" >&2; exit 1
  fi
  grep -Fq 'native build identity or bytes mismatch' "$TMP/log"
done
test ! -f "$TMP/native/web/index.html"
test ! -e "$TMP/native/bin/oasis7_viewer_live"
cp "$TMP/calls" "$TMP/calls-before"
TEST_CACHE="$TMP/cache" TEST_CALLS="$TMP/calls" bash "$TMP/repo/scripts/build-game-launcher-bundle.sh" \
  --profile dev --platform linux-x64 --target-triple x86_64-unknown-linux-gnu \
  --native-binaries "$TMP/native" --out-dir "$TMP/assembled" \
  --web-dist "$TMP/web" --web-launcher-dist "$TMP/launcher" >"$TMP/log" 2>&1 || { cat "$TMP/log" >&2; exit 1; }
cmp "$TMP/calls-before" "$TMP/calls"
source "$TMP/repo/scripts/bundle-freshness-lib.sh"
TEST_CACHE="$TMP/cache" TEST_CALLS="$TMP/calls" bash "$TMP/repo/scripts/build-game-launcher-bundle.sh" \
  --profile dev --platform linux-x64 --target-triple x86_64-unknown-linux-gnu --with-session-worker \
  --native-binaries "$TMP/combined" --out-dir "$TMP/combo" \
  --web-dist "$TMP/web" --web-launcher-dist "$TMP/launcher" >"$TMP/log" 2>&1 || { cat "$TMP/log" >&2; exit 1; }
bundle_check_freshness "$TMP/repo" "$TMP/combo" dev x86_64-unknown-linux-gnu combined
for legacy in oasis7_service_gateway oasis7_service_gateway.exe; do
  ln -s missing "$TMP/combo/bin/$legacy"
  if bundle_check_freshness "$TMP/repo" "$TMP/combo" dev x86_64-unknown-linux-gnu combined >"$TMP/fresh.log" 2>&1; then
    echo "combined bundle reused retired $legacy" >&2; exit 1
  fi
  grep -Fq "retired service gateway: $legacy" "$TMP/fresh.log"
  rm "$TMP/combo/bin/$legacy"
done
worker="$TMP/combo/bin/oasis7_session_worker"
mv "$worker" "$worker.real"
ln -s "$worker.real" "$worker"
if bundle_check_freshness "$TMP/repo" "$TMP/combo" dev x86_64-unknown-linux-gnu combined >/dev/null 2>&1; then
  echo 'combined bundle reused session worker symlink' >&2; exit 1
fi
mv "$worker.real" "$worker"
printf 'tampered' > "$TMP/combo/bin/oasis7_session_worker"
if bundle_check_freshness "$TMP/repo" "$TMP/combo" dev x86_64-unknown-linux-gnu combined >"$TMP/fresh.log"; then
  echo 'combined bundle reused unverified session worker' >&2; exit 1
fi
grep -Fq 'oasis7_session_worker sha256 mismatch' "$TMP/fresh.log"
bundle_check_freshness "$TMP/repo" "$TMP/assembled" dev x86_64-unknown-linux-gnu managed
if bundle_check_freshness "$TMP/repo" "$TMP/assembled" dev x86_64-unknown-linux-gnu combined >"$TMP/fresh.log"; then
  echo 'managed bundle reused for external service' >&2; exit 1
fi
grep -Fq 'server mode drift' "$TMP/fresh.log"
if [[ "$(uname -s)" == Linux ]]; then
  [[ "$(OASIS7_LOCAL_WORLD_DIR=/tmp/world bundle_playtest_server_mode)" == managed ]]
  [[ "$(OASIS7_LOCAL_WORLD_DIR= OASIS7_LOCAL_NODE_CONFIG= bundle_playtest_server_mode)" == combined ]]
fi
cmp "$TMP/native/bin/oasis7_local_server" "$TMP/assembled/bin/oasis7_local_server"
cmp "$TMP/native/bin/provision-local-gateway.py" "$TMP/assembled/bin/provision-local-gateway.py"
mv "$TMP/web/browser-game-client/oasis7_browser_game_client_bg.wasm" "$TMP/saved.wasm"
: > "$TMP/web/browser-game-client/oasis7_browser_game_client_bg.wasm"
if TEST_CACHE="$TMP/cache" TEST_CALLS="$TMP/calls" bash "$TMP/repo/scripts/build-game-launcher-bundle.sh" \
  --profile dev --platform linux-x64 --target-triple x86_64-unknown-linux-gnu \
  --native-binaries "$TMP/native" --out-dir "$TMP/missing-client" --web-dist "$TMP/web" >"$TMP/log" 2>&1; then
  echo "managed bundle accepted empty browser protocol" >&2; exit 1
fi
grep -Fq 'managed gateway needs a regular browser client asset' "$TMP/log"
mv "$TMP/saved.wasm" "$TMP/web/browser-game-client/oasis7_browser_game_client_bg.wasm"
test ! -e "$TMP/assembled/bin/oasis7_viewer_live"
# Existing verified native stage assembles a canonical Viewer without rebuilding
# native binaries; any retired compat alias in prebuilt input must fail by default.
canonical_web="$TMP/canonical-web"
cp -R "$TMP/web" "$canonical_web"
legacy_web="$TMP/legacy-web"
cp -R "$TMP/web" "$legacy_web"
printf 'import "./viewer.js";\n' > "$legacy_web/software_safe.js"
if TEST_CACHE="$TMP/cache" TEST_CALLS="$TMP/calls" bash "$TMP/repo/scripts/build-game-launcher-bundle.sh" \
  --profile dev --platform linux-x64 --target-triple x86_64-unknown-linux-gnu \
  --native-binaries "$TMP/native" --out-dir "$TMP/rejected-canonical" \
  --web-dist "$legacy_web" --web-launcher-dist "$TMP/launcher" >"$TMP/rejected-canonical.log" 2>&1; then
  echo 'default assembly accepted a legacy alias prebuilt dist' >&2; exit 1
fi
# Reused prebuilt input must not bypass the archive's compressed old-route
# policy, including a dangling symlink which -e alone does not detect.
for alias in software_safe.html software_safe.js software_safe_first_agent_claim_evidence.html; do
  for suffix in .gz .br; do
    printf 'stale compressed legacy route\n' > "$canonical_web/$alias$suffix"
    if TEST_CACHE="$TMP/cache" TEST_CALLS="$TMP/calls" bash "$TMP/repo/scripts/build-game-launcher-bundle.sh" \
      --profile dev --platform linux-x64 --target-triple x86_64-unknown-linux-gnu \
      --native-binaries "$TMP/native" --out-dir "$TMP/rejected-precompressed" \
      --web-dist "$canonical_web" --web-launcher-dist "$TMP/launcher" >"$TMP/rejected-precompressed.log" 2>&1; then
      echo "canonical-only bundle accepted compressed legacy route: $alias$suffix" >&2; exit 1
    fi
    rm "$canonical_web/$alias$suffix"
  done
done
ln -s missing-legacy-target "$canonical_web/software_safe.html.br"
if TEST_CACHE="$TMP/cache" TEST_CALLS="$TMP/calls" bash "$TMP/repo/scripts/build-game-launcher-bundle.sh" \
  --profile dev --platform linux-x64 --target-triple x86_64-unknown-linux-gnu \
  --native-binaries "$TMP/native" --out-dir "$TMP/rejected-broken-alias" \
  --web-dist "$canonical_web" --web-launcher-dist "$TMP/launcher" >"$TMP/rejected-broken-alias.log" 2>&1; then
  echo 'canonical-only bundle accepted broken legacy alias symlink' >&2; exit 1
fi
rm "$canonical_web/software_safe.html.br"
TEST_CACHE="$TMP/cache" TEST_CALLS="$TMP/calls" bash "$TMP/repo/scripts/build-game-launcher-bundle.sh" \
  --profile dev --platform linux-x64 --target-triple x86_64-unknown-linux-gnu \
  --native-binaries "$TMP/native" --out-dir "$TMP/canonical-assembled" \
  --web-dist "$canonical_web" --web-launcher-dist "$TMP/launcher" >"$TMP/canonical.log" 2>&1 || {
    cat "$TMP/canonical.log" >&2; exit 1
  }
test ! -e "$TMP/canonical-assembled/web/software_safe.js"
test -f "$TMP/canonical-assembled/web/browser-game-client/oasis7_browser_game_client_bg.wasm"
bash "$TMP/repo/scripts/validate-release-platform-entrypoints.sh" --platform linux-x64 \
  --bundle-dir "$TMP/canonical-assembled" >/dev/null
# Final platform validation independently refuses precompressed old URLs even
# if an alternate assembly path bypasses the prebuilt-input validator.
for stale in software_safe.html.gz software_safe.js.br software_safe_first_agent_claim_evidence.html.gz; do
  printf 'retired route\n' > "$TMP/canonical-assembled/web/$stale"
  if bash "$TMP/repo/scripts/validate-release-platform-entrypoints.sh" --platform linux-x64 \
    --bundle-dir "$TMP/canonical-assembled" >/dev/null 2>&1; then
    echo "release validator accepted compressed legacy route: $stale" >&2; exit 1
  fi
  rm "$TMP/canonical-assembled/web/$stale"
done
# A final platform consumer must not trust a symlink that was added after
# canonical source/copy validation, even if its target exists in the bundle.
for link_target in viewer.js missing-target; do
  ln -s "$link_target" "$TMP/canonical-assembled/web/unlisted-link"
  if bash "$TMP/repo/scripts/validate-release-platform-entrypoints.sh" --platform linux-x64 \
    --bundle-dir "$TMP/canonical-assembled" >"$TMP/symlink.log" 2>&1; then
    echo "release validator accepted unlisted Web symlink: $link_target" >&2; exit 1
  fi
  grep -Fq 'canonical-only release bundle contains Web symlink' "$TMP/symlink.log"
  rm "$TMP/canonical-assembled/web/unlisted-link"
done
# Also reject a replaced canonical asset that resolves to an existing file.
mv "$TMP/canonical-assembled/web/viewer.js" "$TMP/canonical-assembled/web/.viewer.js-real"
ln -s .viewer.js-real "$TMP/canonical-assembled/web/viewer.js"
if bash "$TMP/repo/scripts/validate-release-platform-entrypoints.sh" --platform linux-x64 \
  --bundle-dir "$TMP/canonical-assembled" >"$TMP/canonical-symlink.log" 2>&1; then
  echo 'release validator accepted symlinked canonical viewer.js' >&2; exit 1
fi
grep -Fq 'canonical-only release bundle contains Web symlink' "$TMP/canonical-symlink.log"
rm "$TMP/canonical-assembled/web/viewer.js"
mv "$TMP/canonical-assembled/web/.viewer.js-real" "$TMP/canonical-assembled/web/viewer.js"
bash "$TMP/repo/scripts/validate-release-platform-entrypoints.sh" --platform linux-x64 \
  --bundle-dir "$TMP/canonical-assembled" >/dev/null
if bash "$TMP/repo/scripts/validate-release-platform-entrypoints.sh" --platform linux-x64 --bundle-dir "$TMP/canonical-assembled" --canonical-only >/dev/null 2>&1; then
  echo "release validator accepted retired --canonical-only flag" >&2; exit 1
fi
# The actual launcher assembler must select the canonical source producer when
# no prebuilt Viewer dist is supplied. Dry-run retains the real argv path while
# avoiding the full WASM build; the producer's own invoked build mode is tested
# separately by the Viewer wrapper contract.
mkdir -p "$TMP/dry-run-bin"
# Operational CI has no Node toolchain. Dry-run checks command presence but
# must never actually execute npm; fail explicitly if that invariant changes.
printf '#!/usr/bin/env bash\necho "unexpected npm execution during launcher dry-run" >&2\nexit 99\n' > "$TMP/dry-run-bin/npm"
chmod +x "$TMP/dry-run-bin/npm"
PATH="$TMP/dry-run-bin:$PATH" TEST_CACHE="$TMP/cache" TEST_CALLS="$TMP/calls" bash "$TMP/repo/scripts/build-game-launcher-bundle.sh" \
  --profile dev --platform linux-x64 --target-triple x86_64-unknown-linux-gnu \
  --native-binaries "$TMP/native" --out-dir "$TMP/canonical-dry" \
  --web-launcher-dist "$TMP/launcher" --dry-run >"$TMP/canonical-dry.log" 2>&1 || {
    cat "$TMP/canonical-dry.log" >&2; exit 1
  }
grep -Fq -- "+ $TMP/repo/scripts/build-viewer-software-safe.sh" "$TMP/canonical-dry.log"
grep -Fq -- "+ $TMP/repo/scripts/copy-viewer-web-dist.sh --dist-dir $TMP/canonical-dry/web" "$TMP/canonical-dry.log"
test ! -e "$TMP/canonical-dry"

python3 "$ROOT/scripts/tests/package-native-stage.test.py"
echo 'build-game-launcher-bundle-dev-cache.test: OK'
