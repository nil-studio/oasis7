#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/oasis7-native-packaging-contract.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

bundle="$TMP_DIR/bundle"
mkdir -p \
  "$bundle/bin" \
  "$bundle/web"
printf '<!doctype html><script type="module" src="./viewer.js"></script>\n' >"$bundle/web/index.html"
printf 'console.log("canonical viewer");\n' >"$bundle/web/viewer.js"
printf 'import "./viewer.js";\n' >"$bundle/web/software_safe.js"
printf 'contract fixture\n' >"$bundle/README.txt"
printf '{"schema":1}\n' >"$bundle/.oasis7-bundle-manifest.json"
for launcher in run-client.sh run-web-launcher.sh run-game.sh run-chain-runtime.sh; do
  printf '#!/usr/bin/env bash\nexit 0\n' >"$bundle/$launcher"
  chmod +x "$bundle/$launcher"
done
for binary in oasis7_game_launcher oasis7_web_launcher oasis7_viewer_live oasis7_local_server oasis7_chain_runtime; do
  printf '#!/usr/bin/env bash\nexit 0\n' >"$bundle/bin/$binary"
  chmod +x "$bundle/bin/$binary"
done

"$ROOT_DIR/scripts/validate-release-platform-entrypoints.sh" \
  --platform linux-x64 \
  --bundle-dir "$bundle" >"$TMP_DIR/validate.stdout"
grep -Fq "Release bundle entrypoints validated" "$TMP_DIR/validate.stdout"

# Validate the opt-in canonical-only package independently of legacy aliases.
canonical_bundle="$TMP_DIR/canonical-bundle"
cp -R "$bundle" "$canonical_bundle"
mkdir -p "$canonical_bundle/web/browser-game-client" "$canonical_bundle/web/pixel-world-bridge"
cp "$canonical_bundle/web/index.html" "$canonical_bundle/web/viewer.html"
for css in viewer_base.css viewer_base_tokens.css viewer_base_layout.css viewer_base_components.css \
  viewer_terminal_shell.css viewer_terminal_shell_base.css viewer_terminal_shell_panels.css; do
  printf '/* canonical %s */\n' "$css" > "$canonical_bundle/web/$css"
done
printf 'claim\n' > "$canonical_bundle/web/viewer_first_agent_claim_evidence.html"
printf 'icon\n' > "$canonical_bundle/web/favicon.ico"
printf 'bridge\n' > "$canonical_bundle/web/pixel-world-bridge/pixel_world_bridge.js"
printf 'client\n' > "$canonical_bundle/web/browser-game-client/oasis7_browser_game_client.js"
printf 'wasm\n' > "$canonical_bundle/web/browser-game-client/oasis7_browser_game_client_bg.wasm"
rm -f "$canonical_bundle/web/software_safe.js"
"$ROOT_DIR/scripts/validate-release-platform-entrypoints.sh" --platform linux-x64 \
  --bundle-dir "$canonical_bundle" --canonical-only > "$TMP_DIR/canonical-ok.log"
if "$ROOT_DIR/scripts/validate-release-platform-entrypoints.sh" --platform linux-x64 \
  --bundle-dir "$canonical_bundle" >/dev/null 2>&1; then
  echo "legacy platform check accepted canonical-only bundle" >&2; exit 1
fi
printf 'stale\n' > "$canonical_bundle/web/software_safe.js"
if "$ROOT_DIR/scripts/validate-release-platform-entrypoints.sh" --platform linux-x64 \
  --bundle-dir "$canonical_bundle" --canonical-only >/dev/null 2>&1; then
  echo "canonical-only platform check accepted a legacy alias" >&2; exit 1
fi
rm -f "$canonical_bundle/web/software_safe.js"
rm "$canonical_bundle/web/browser-game-client/oasis7_browser_game_client_bg.wasm"
if "$ROOT_DIR/scripts/validate-release-platform-entrypoints.sh" --platform linux-x64 \
  --bundle-dir "$canonical_bundle" --canonical-only >/dev/null 2>&1; then
  echo "canonical-only platform check accepted missing client WASM" >&2; exit 1
fi

# Exercise the real installer entrypoint and pre-packaging validator. The
# portable dpkg-deb test double captures the actual staged tree; it is not
# native installer or public candidate evidence.
printf 'wasm\n' > "$canonical_bundle/web/browser-game-client/oasis7_browser_game_client_bg.wasm"
mkdir -p "$TMP_DIR/packager-bin"
cat > "$TMP_DIR/packager-bin/dpkg-deb" <<'PACKAGER'
#!/usr/bin/env bash
set -euo pipefail
[[ $# == 4 && "$1" == --build && "$2" == --root-owner-group ]]
tar -cf "$4" -C "$3" .
PACKAGER
chmod +x "$TMP_DIR/packager-bin/dpkg-deb"
installer_out="$TMP_DIR/canonical-installers"
installer_asset="$installer_out/oasis7-linux-x64.deb"
installer() {
  PATH="$TMP_DIR/packager-bin:$PATH" "$ROOT_DIR/scripts/package-native-installer.sh" \
    --platform linux-x64 --bundle-dir "$canonical_bundle" \
    --out-dir "$installer_out" --asset-name oasis7-linux-x64.deb --version v1.2.3 "$@"
}
installer --canonical-only > "$TMP_DIR/installer-ok.log"
grep -Fq 'Release bundle entrypoints validated' "$TMP_DIR/installer-ok.log"
mkdir -p "$TMP_DIR/installer-extracted"
tar -xf "$installer_asset" -C "$TMP_DIR/installer-extracted"
cmp "$canonical_bundle/web/viewer.js" "$TMP_DIR/installer-extracted/opt/oasis7/web/viewer.js"
cmp "$canonical_bundle/web/browser-game-client/oasis7_browser_game_client_bg.wasm" \
  "$TMP_DIR/installer-extracted/opt/oasis7/web/browser-game-client/oasis7_browser_game_client_bg.wasm"
for legacy in software_safe.html software_safe.js software_safe_first_agent_claim_evidence.html; do
  for suffix in '' .gz .br; do
    test ! -e "$TMP_DIR/installer-extracted/opt/oasis7/web/$legacy$suffix"
  done
done
cp "$installer_asset" "$TMP_DIR/expected-installer"
reject_installer() {
  if installer "$@" > "$TMP_DIR/installer-fail.log" 2>&1; then
    echo "installer accepted invalid canonical-only invocation: $*" >&2; exit 1
  fi
  cmp "$installer_asset" "$TMP_DIR/expected-installer"
}
# The legacy default must not silently reinterpret a canonical-only bundle.
reject_installer
reject_installer --canonical-only --canonical-only
grep -Fq 'duplicate --canonical-only' "$TMP_DIR/installer-fail.log"
printf 'stale\n' > "$canonical_bundle/web/software_safe.js.br"
reject_installer --canonical-only
grep -Fq 'software_safe.js.br' "$TMP_DIR/installer-fail.log"
rm "$canonical_bundle/web/software_safe.js.br"
rm "$canonical_bundle/web/browser-game-client/oasis7_browser_game_client_bg.wasm"
reject_installer --canonical-only
grep -Fq 'oasis7_browser_game_client_bg.wasm' "$TMP_DIR/installer-fail.log"
printf 'wasm\n' > "$canonical_bundle/web/browser-game-client/oasis7_browser_game_client_bg.wasm"
installer --canonical-only > "$TMP_DIR/installer-restored.log"
echo 'native installer canonical-only staging contract: OK'

set +e
rm "$bundle/run-game.sh"
"$ROOT_DIR/scripts/validate-release-platform-entrypoints.sh" \
  --platform linux-x64 \
  --bundle-dir "$bundle" >"$TMP_DIR/validate-missing.stdout" 2>"$TMP_DIR/validate-missing.stderr"
missing_status=$?
set -e
test "$missing_status" -ne 0
grep -Fq "run-game.sh" "$TMP_DIR/validate-missing.stderr"
printf '#!/usr/bin/env bash\nexit 0\n' >"$bundle/run-game.sh"
chmod +x "$bundle/run-game.sh"

dry_run_output="$($ROOT_DIR/scripts/package-native-installer.sh \
  --platform linux-x64 \
  --bundle-dir "$bundle" \
  --out-dir "$TMP_DIR/out" \
  --asset-name oasis7-linux-x64.deb \
  --version v1.2.3 \
  --dry-run)"
grep -Fq "dpkg-deb --build" <<<"$dry_run_output"
grep -Fq "oasis7-linux-x64.deb" <<<"$dry_run_output"
if grep -Eiq '(^|[[:space:];|&()])(cargo|rustup)([[:space:]]|$)' <<<"$dry_run_output"; then
  echo "native packaging dry-run unexpectedly invokes Rust tooling" >&2
  exit 1
fi

set +e
"$ROOT_DIR/scripts/package-native-installer.sh" \
  --platform linux-x64 \
  --bundle-dir "$bundle" \
  --out-dir "$TMP_DIR/out" \
  --asset-name oasis7-linux-x64.tar.gz \
  --version v1.2.3 \
  --dry-run >"$TMP_DIR/asset.stdout" 2>"$TMP_DIR/asset.stderr"
asset_status=$?
set -e
test "$asset_status" -ne 0
grep -Fq "linux-x64 asset must end with .AppImage or .deb" "$TMP_DIR/asset.stderr"

python3 "$ROOT_DIR/scripts/tests/package-native-stage-local-server-probe.test.py"

echo "native-packaging-contract.test: OK"
