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
printf '{"schema":1,"serverMode":"managed"}\n' >"$bundle/.oasis7-bundle-manifest.json"
for launcher in run-client.sh run-web-launcher.sh run-game.sh run-chain-runtime.sh; do
  printf '#!/usr/bin/env bash\nexit 0\n' >"$bundle/$launcher"
  chmod +x "$bundle/$launcher"
done
for binary in oasis7_game_launcher oasis7_web_launcher oasis7_local_server oasis7_chain_runtime oasis7-wasm-worker provision-local-gateway.py; do
  printf '#!/usr/bin/env bash\nexit 0\n' >"$bundle/bin/$binary"
  chmod +x "$bundle/bin/$binary"
done

"$ROOT_DIR/scripts/validate-release-platform-entrypoints.sh" \
  --platform linux-x64 \
  --bundle-dir "$bundle" >"$TMP_DIR/validate.stdout"
grep -Fq "Release bundle entrypoints validated" "$TMP_DIR/validate.stdout"
for name in oasis7_service_gateway oasis7_service_gateway.exe; do
  cp "$bundle/bin/oasis7_local_server" "$bundle/bin/$name"
  if "$ROOT_DIR/scripts/validate-release-platform-entrypoints.sh" \
    --platform linux-x64 --bundle-dir "$bundle" >"$TMP_DIR/gateway.log" 2>&1; then
    echo "managed release accepted $name" >&2; exit 1
  fi
  grep -Fq "unexpected service gateway: $name" "$TMP_DIR/gateway.log"
  rm "$bundle/bin/$name"
done
for retired in oasis7_viewer_live oasis7_viewer_live.exe; do
  ln -s missing "$bundle/bin/$retired"
  if "$ROOT_DIR/scripts/validate-release-platform-entrypoints.sh" \
    --platform linux-x64 --bundle-dir "$bundle" >"$TMP_DIR/retired.log" 2>&1; then
    echo "release validator accepted retired entrypoint $retired" >&2; exit 1
  fi
  grep -Fq "retired native entrypoint: $retired" "$TMP_DIR/retired.log"
  rm "$bundle/bin/$retired"
done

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

# Exercise the real bundle and installer generators. The native executables
# are test doubles; this is an entrypoint contract, not candidate play evidence.
printf 'wasm\n' > "$canonical_bundle/web/browser-game-client/oasis7_browser_game_client_bg.wasm"
native_stage="$TMP_DIR/native-stage"
mkdir -p "$native_stage"
cp -R "$canonical_bundle/bin" "$native_stage/bin"
for binary in oasis7_game_launcher oasis7_web_launcher oasis7_chain_runtime; do
  cat > "$native_stage/bin/$binary" <<'BUNDLE_BINARY'
#!/bin/sh
printf '<%s>\n' "${0##*/}" "${OASIS7_CHAIN_STORAGE_PROFILE:?}" \
  "${OASIS7_CHAIN_RUNTIME_BIN:-}" "${OASIS7_LOCAL_SERVER_BIN:-}" \
  "${OASIS7_GAME_LAUNCHER_BIN:-}" "${OASIS7_GAME_STATIC_DIR:-}" "$@"
BUNDLE_BINARY
done
target=x86_64-unknown-linux-gnu
generated="$TMP_DIR/generated-bundle"
python3 "$ROOT_DIR/scripts/package-native-stage.py" write "$native_stage" "$ROOT_DIR" packaging "$target" linux-x64 0 managed
"$ROOT_DIR/scripts/build-game-launcher-bundle.sh" \
  --profile packaging --target-triple "$target" --out-dir "$generated" \
  --native-binaries "$native_stage" --canonical-only \
  --web-dist "$canonical_bundle/web" --web-launcher-dist "$canonical_bundle/web" > "$TMP_DIR/bundle.log"

# A host without dpkg-deb still tests the same staged tree via a tar capture.
packager_path="$PATH"
if ! command -v dpkg-deb >/dev/null; then
  mkdir -p "$TMP_DIR/packager-bin"
  cat > "$TMP_DIR/packager-bin/dpkg-deb" <<'PACKAGER'
#!/usr/bin/env bash
set -euo pipefail
[[ $# == 4 && "$1" == --build && "$2" == --root-owner-group ]]
tar -cf "$4" -C "$3" .
PACKAGER
  chmod +x "$TMP_DIR/packager-bin/dpkg-deb"
  packager_path="$TMP_DIR/packager-bin:$PATH"
fi
installer_out="$TMP_DIR/canonical-installers"
installer_asset="$installer_out/oasis7-linux-x64.deb"
installer() {
  local bundle_input="$1"
  shift
  PATH="$packager_path" "$ROOT_DIR/scripts/package-native-installer.sh" \
    --platform linux-x64 --bundle-dir "$bundle_input" \
    --out-dir "$installer_out" --asset-name oasis7-linux-x64.deb --version v1.2.3 "$@"
}

installer "$generated" --canonical-only > "$TMP_DIR/installer-ok.log"
grep -Fq 'Release bundle entrypoints validated' "$TMP_DIR/installer-ok.log"
extracted="$TMP_DIR/installed package"
mkdir -p "$extracted"
if [[ "$packager_path" == "$PATH" ]]; then
  dpkg-deb -x "$installer_asset" "$extracted"
else
  tar -xf "$installer_asset" -C "$extracted"
fi
# Test usr/bin and Debian's merged-usr /bin alias from a different cwd.
ln -s usr/bin "$extracted/bin"
install_root="$(cd "$extracted/opt/oasis7" && pwd -P)"
chain="$install_root/bin/oasis7_chain_runtime"
local_server="$install_root/bin/oasis7_local_server"
game="$install_root/bin/oasis7_game_launcher"
web="$install_root/web"
profile='profile fixture'
for cli_dir in "$extracted/usr/bin" "$extracted/bin"; do
  for entrypoint in client game web-launcher chain-runtime; do
    case "$entrypoint" in
      game|client)
        expected=(oasis7_game_launcher "$profile" '' "$local_server" '' '' --viewer-static-dir "$web")
        ;;
      web-launcher)
        expected=(oasis7_web_launcher "$profile" "$chain" '' "$game" "$web" --chain-storage-profile "$profile")
        ;;
      chain-runtime)
        expected=(oasis7_chain_runtime "$profile" '' '' '' '' --storage-profile "$profile")
        ;;
    esac
    printf '<%s>\n' "${expected[@]}" 'two words' '' '*' > "$TMP_DIR/entrypoint-expected"
    (
      cd "$TMP_DIR"
      unset OASIS7_CHAIN_RUNTIME_BIN OASIS7_LOCAL_SERVER_BIN OASIS7_GAME_LAUNCHER_BIN OASIS7_GAME_STATIC_DIR
      export PATH="$cli_dir:$PATH" OASIS7_CHAIN_STORAGE_PROFILE="$profile"
      test "$(command -v "oasis7-$entrypoint")" = "$cli_dir/oasis7-$entrypoint"
      "oasis7-$entrypoint" 'two words' '' '*'
    ) > "$TMP_DIR/entrypoint-actual"
    cmp "$TMP_DIR/entrypoint-expected" "$TMP_DIR/entrypoint-actual"
  done
done
cmp "$canonical_bundle/web/viewer.js" "$extracted/opt/oasis7/web/viewer.js"
cmp "$canonical_bundle/web/browser-game-client/oasis7_browser_game_client_bg.wasm" \
  "$extracted/opt/oasis7/web/browser-game-client/oasis7_browser_game_client_bg.wasm"
for legacy in software_safe.html software_safe.js software_safe_first_agent_claim_evidence.html; do
  for suffix in '' .gz .br; do
    test ! -e "$extracted/opt/oasis7/web/$legacy$suffix"
  done
done
cp "$installer_asset" "$TMP_DIR/expected-installer"
reject_installer() {
  if installer "$canonical_bundle" "$@" > "$TMP_DIR/installer-fail.log" 2>&1; then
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
installer "$canonical_bundle" --canonical-only > "$TMP_DIR/installer-restored.log"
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
