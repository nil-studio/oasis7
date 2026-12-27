#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

target=${1:-}
case "$target" in
  runtime|build|browser|rust-build|rust-wasm-build|codeql-rust|api-runtime|rust-ordinary-builder|rust-viewer|rust-full-regression|rust-release-web) ;;
  *) echo "usage: $0 runtime|build|browser|rust-build|rust-wasm-build|codeql-rust|api-runtime|rust-ordinary-builder|rust-viewer|rust-full-regression|rust-release-web" >&2; exit 2 ;;
esac

cleanup_dirs=()
cleanup() {
  if (( ${#cleanup_dirs[@]} )); then
    rm -rf -- "${cleanup_dirs[@]}"
  fi
}
trap cleanup EXIT

base=ubuntu:24.04
digest=$(docker buildx imagetools inspect "$base" --format "{{json .Manifest}}" | jq -er .digest)
[[ "$digest" =~ ^sha256:[0-9a-f]{64}$ ]]
image="oasis7-ci-${target}:candidate"
node_base=node:26-bookworm-slim
node_digest=$(docker buildx imagetools inspect "$node_base" --format "{{json .Manifest}}" | jq -er .digest)
[[ "$node_digest" =~ ^sha256:[0-9a-f]{64}$ ]] || {
  echo "Invalid Node base digest" >&2
  exit 1
}

oasis7_ci_version=$(sed -n 's/^version = "\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)"$/\1/p' ../../tools/oasis7-ci/Cargo.toml)
[[ "$oasis7_ci_version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || {
  echo "Invalid oasis7-ci Cargo.toml version" >&2
  exit 1
}
oasis7_ci_rust_toolchain=$(sed -n 's/^channel = "\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)"$/\1/p' ../../rust-toolchain.toml)
[[ "$oasis7_ci_rust_toolchain" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || {
  echo "Invalid rust-toolchain.toml channel" >&2
  exit 1
}
oasis7_ci_rust_base="rust:${oasis7_ci_rust_toolchain}-bookworm"
oasis7_ci_rust_digest=$(docker buildx imagetools inspect "$oasis7_ci_rust_base" --format "{{json .Manifest}}" | jq -er .digest)
[[ "$oasis7_ci_rust_digest" =~ ^sha256:[0-9a-f]{64}$ ]] || {
  echo "Invalid oasis7-ci Rust base digest" >&2
  exit 1
}
oasis7_ci_context=$(mktemp -d)
cleanup_dirs+=("$oasis7_ci_context")
mkdir -p "$oasis7_ci_context/governance/ci_launcher" "$oasis7_ci_context/governance/ci_admission" "$oasis7_ci_context/source"
cp ../../scripts/governance/ci_launcher/oasis7_ci_launcher.py "$oasis7_ci_context/governance/ci_launcher/oasis7_ci_launcher.py"
cp ../../scripts/governance/ci_admission/release_admission.py "$oasis7_ci_context/governance/ci_admission/release_admission.py"
cp ../../tools/oasis7-ci/{Cargo.toml,Cargo.lock} "$oasis7_ci_context/source/"
cp -R ../../tools/oasis7-ci/src "$oasis7_ci_context/source/src"
for optional_file in build.rs README.md LICENSE LICENSE-MIT LICENSE-APACHE; do
  if [[ -f "../../tools/oasis7-ci/$optional_file" ]]; then
    cp "../../tools/oasis7-ci/$optional_file" "$oasis7_ci_context/source/$optional_file"
  fi
done
chmod -R a+rX "$oasis7_ci_context"

options=(--build-arg "NODE_BASE=${node_base}@${node_digest}"
         --label "org.oasis7.ci.node-base.digest=$node_digest"
         --build-context "oasis7-ci-source=$oasis7_ci_context"
         --build-arg "OASIS7_CI_VERSION=$oasis7_ci_version"
         --build-arg "OASIS7_CI_RUST_TOOLCHAIN=$oasis7_ci_rust_toolchain"
         --build-arg "OASIS7_CI_RUST_BASE=${oasis7_ci_rust_base}@${oasis7_ci_rust_digest}"
         --label "org.oasis7.ci.oasis7-ci.version=$oasis7_ci_version"
         --label "org.oasis7.ci.oasis7-ci-rust-base.digest=$oasis7_ci_rust_digest")
if [[ "$target" == browser ]]; then
  options+=(--build-context browser-tools=../../scripts/ci-browser-tools)
fi
if [[ "$target" == rust-viewer || "$target" == rust-release-web ]]; then
  viewer_context=$(mktemp -d)
  cleanup_dirs+=("$viewer_context")
  mkdir -p "$viewer_context/scripts/ci-browser-tools"
  cp ../../scripts/{ci-browser-deps.py,ci_process_runner.py,ci-apt-install.py,ci-apt-dns.py} "$viewer_context/scripts/"
  cp ../../scripts/ci-browser-tools/{package.json,package-lock.json} "$viewer_context/scripts/ci-browser-tools/"
  options+=(--build-context "viewer-browser=$viewer_context")
fi
if [[ "$target" == rust-full-regression || "$target" == rust-release-web ]]; then
  web_node_base=node:26-bookworm-slim
  web_node_digest=$(docker buildx imagetools inspect "$web_node_base" --format "{{json .Manifest}}" | jq -er .digest)
  [[ "$web_node_digest" =~ ^sha256:[0-9a-f]{64}$ ]]
  options+=(--build-arg "WEB_NODE_BASE=${web_node_base}@${web_node_digest}"
            --label "org.oasis7.ci.web-node-base.digest=$web_node_digest")
fi
if [[ "$target" == rust-build || "$target" == rust-wasm-build || "$target" == rust-ordinary-builder || "$target" == rust-viewer || "$target" == rust-full-regression || "$target" == rust-release-web ]]; then
  workflow=../../.github/workflows/rust.yml
  stable=$(sed -n 's/^  RUST_TOOLCHAIN: //p' "$workflow")
  nightly=$(sed -n 's/^  OASIS7_WASM_TOOLCHAIN: //p' "$workflow")
  wasm_target=$(sed -n 's/^  OASIS7_WASM_TARGET: //p' "$workflow")
  [[ "$stable" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
  [[ "$nightly" =~ ^nightly-[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]]
  [[ "$wasm_target" == wasm32-unknown-unknown ]]
  options+=(--build-arg "RUST_TOOLCHAIN=$stable" --build-arg "WASM_TOOLCHAIN=$nightly"
            --build-arg "WASM_TARGET=$wasm_target")
elif [[ "$target" == codeql-rust ]]; then
  stable=$(sed -n "s/^      RUSTUP_TOOLCHAIN: '\([0-9]*\.[0-9]*\.[0-9]*\)'$/\1/p" ../../.github/workflows/codeql.yml)
  [[ "$stable" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
  options+=(--build-arg "CODEQL_RUST_TOOLCHAIN=$stable")
fi
if [[ "$target" == rust-build || "$target" == rust-wasm-build || "$target" == codeql-rust || "$target" == rust-ordinary-builder || "$target" == rust-viewer || "$target" == rust-full-regression || "$target" == rust-release-web ]]; then
  rust_base="rust:${stable}-bookworm"
  rust_digest=$(docker buildx imagetools inspect "$rust_base" --format "{{json .Manifest}}" | jq -er .digest)
  [[ "$rust_digest" =~ ^sha256:[0-9a-f]{64}$ ]] || {
    echo "Invalid Rust base digest" >&2
    exit 1
  }
  options+=(--build-arg "RUST_BASE=${rust_base}@${rust_digest}"
            --label "org.oasis7.ci.rust-base.digest=$rust_digest")
fi
docker build "${options[@]}" --platform linux/amd64 --target "$target" \
  --build-arg "UBUNTU_BASE=${base}@${digest}" \
  --label "org.opencontainers.image.base.digest=$digest" \
  --label "org.opencontainers.image.revision=$(git rev-parse HEAD)" \
  --label "org.opencontainers.image.source=https://github.com/nil-studio/oasis7" \
  --tag "$image" .
abi_probe=$(cd ../.. && pwd)/scripts/ci-release-web-image.py
compile_abi_digest=$(docker run --rm --platform linux/amd64 --network none --user 1001:1001 \
  --env HOME=/tmp --mount "type=bind,src=$abi_probe,dst=/abi-probe.py,readonly" \
  --entrypoint /usr/bin/python3 "$image" -I /abi-probe.py --print-compile-abi)
[[ "$compile_abi_digest" =~ ^sha256:[0-9a-f]{64}$ ]] || {
  echo "Invalid Compilation ABI digest for $target: $compile_abi_digest" >&2
  exit 1
}
printf 'FROM %s\nLABEL org.oasis7.ci.compile-abi.digest=%s\n' "$image" "$compile_abi_digest" \
  | docker build --platform linux/amd64 --tag "$image" -
test "$(docker image inspect --format '{{index .Config.Labels "org.oasis7.ci.compile-abi.digest"}}' "$image")" = "$compile_abi_digest"
echo "Measured $target compile_abi_digest=$compile_abi_digest"
docker run --rm --platform linux/amd64 "$image" bash -ec '
  git --version
  gdb --version
  file --version
  zstd --version
  smoke=$(mktemp -d)
  printf "cache archive smoke\n" >"$smoke/input"
  tar --posix --zstd -cf "$smoke/cache.tar.zst" -C "$smoke" input
  mkdir "$smoke/restored"
  tar --zstd -xf "$smoke/cache.tar.zst" -C "$smoke/restored"
  cmp "$smoke/input" "$smoke/restored/input"
  rm -rf "$smoke"
  ldconfig -p | grep libwayland-client.so.0
  dpkg-query -W
'
# Verify the inherited executable without runner toolcache or network access.
docker run --rm --platform linux/amd64 --network none --user 1001:1001 \
  --env HOME=/tmp "$image" bash -ec '
    test "$(command -v node)" = /usr/local/bin/node
    node --version
    smoke=$(mktemp --suffix=.ts)
    trap "rm -- \"$smoke\"" EXIT
    cat > "$smoke" <<EOF
const expectedMajor: number = 26;
if (Number(process.versions.node.split(".")[0]) !== expectedMajor || process.getuid() !== 1001) {
  process.exit(1);
}
EOF
    node "$smoke"
  '

# Verify read-only pre-baked oasis7-ci binary, manifest parity, and zero-cargo prebuilt resolution.
docker run --rm --platform linux/amd64 --network none --user 1001:1001 \
  --env HOME=/tmp --env "OASIS7_CI_EXPECTED_VERSION=$oasis7_ci_version" \
  --mount "type=bind,src=$oasis7_ci_context,dst=/oasis7-ci-proof,readonly" \
  "$image" bash -euo pipefail -c '
    test "$(id -u):$(id -g)" = 1001:1001
    root=/opt/oasis7-ci
    ver_dir="$root/$OASIS7_CI_EXPECTED_VERSION"
    bin="$ver_dir/bin/oasis7-ci"
    manifest="$ver_dir/RELEASE_MANIFEST.json"
    for p in "$root" "$ver_dir" "$ver_dir/bin" "$bin"; do
      test -e "$p"
      test ! -L "$p"
      test ! -w "$p"
      test "$(stat -c "%u:%g:%a" "$p")" = "0:0:755"
    done
    test -f "$bin"
    test -x "$bin"
    test -f "$manifest"
    test ! -L "$manifest"
    test ! -w "$manifest"
    test "$(stat -c "%u:%g:%a" "$manifest")" = "0:0:444"
    test "$("$bin" --version)" = "oasis7-ci $OASIS7_CI_EXPECTED_VERSION"
    "$bin" --help >/dev/null
    jq -e --arg v "$OASIS7_CI_EXPECTED_VERSION" \
      ".carrier_kind == \"rust-cli-v1\" and .ci_version == \$v and (.source_tree_sha256 | test(\"^[0-9a-f]{64}$\")) and (.linux_x86_64_bin_sha256 | test(\"^[0-9a-f]{64}$\"))" \
      "$manifest" >/dev/null
    expected_bin_sha=$(jq -er .linux_x86_64_bin_sha256 "$manifest")
    source_tree_sha=$(jq -er .source_tree_sha256 "$manifest")
    actual_bin_sha=$(sha256sum "$bin" | cut -d" " -f1)
    test "$actual_bin_sha" = "$expected_bin_sha"
    scratch=$(mktemp -d)
    trap "rm -rf -- \"$scratch\"" EXIT
    python3 -I - "$scratch" "$expected_bin_sha" "$source_tree_sha" "$bin" "$manifest" <<\PY
import importlib.util
from pathlib import Path
import shutil
import sys

scratch_dir, bin_sha, expected_tree_sha, expected_bin, manifest_path = sys.argv[1:]
scratch = Path(scratch_dir)
proof = Path("/oasis7-ci-proof")

spec = importlib.util.spec_from_file_location("launcher", proof / "governance" / "ci_launcher" / "oasis7_ci_launcher.py")
launcher = importlib.util.module_from_spec(spec)
sys.modules["launcher"] = launcher
spec.loader.exec_module(launcher)

bundle_dir = scratch / "bundle"
shutil.copytree(proof / "source", bundle_dir, symlinks=False)
(bundle_dir / ".cargo").mkdir(parents=True, exist_ok=True)
(bundle_dir / ".cargo/config.toml").write_text(launcher._OFFLINE_CARGO_CONFIG_TOML, encoding="utf-8")
(bundle_dir / "vendor").mkdir(parents=True, exist_ok=True)
launcher._materialize_offline_anchor_crate(bundle_dir / "vendor")
shutil.copy2(manifest_path, bundle_dir / "RELEASE_MANIFEST.json")

verified = launcher.verify_frozen_rust_bundle(bundle_dir)
assert verified["source_tree_sha256"] == expected_tree_sha, (
    verified["source_tree_sha256"],
    expected_tree_sha,
)

res = launcher.resolve_or_bootstrap_binary(
    bundle_dir,
    cache_root=scratch / "unused_cache",
    prebuilt_bin_dir=Path("/opt/oasis7-ci"),
    rustc_bin="/nonexistent/rustc",
    cargo_bin="/nonexistent/cargo",
    verify_manifest_bin_sha=True,
)
assert res.cache_hit is True and res.resolution_source == "prebuilt", res
assert str(res.binary_path) == expected_bin, res.binary_path
assert res.binary_sha256 == bin_sha, res.binary_sha256
PY
    printf "Verified pre-baked oasis7-ci %s: source_tree_sha256=%s linux_x86_64_bin_sha256=%s\n" \
      "$OASIS7_CI_EXPECTED_VERSION" "$source_tree_sha" "$actual_bin_sha"
  '

if [[ "$target" == runtime ]]; then
  docker run --rm --platform linux/amd64 --network none --user 65534:65534 \
    "$image" bash -ec 'jq -e ".ready == true" <<< "{\"ready\":true}" >/dev/null
    if command -v npm >/dev/null; then
      echo "npm belongs to the browser image" >&2
      exit 1
    fi
  '
fi

if [[ "$target" == build ]]; then
  docker run --rm --platform linux/amd64 "$image" bash -ec '
    gcc --version
    pkg-config --exists wayland-client x11 alsa libudev openssl
    ps -o pid= -p "$$"
  '
fi

if [[ "$target" == build || "$target" == rust-build || "$target" == rust-wasm-build ]]; then
  docker run --rm --platform linux/amd64 --network none --user 65534:65534 \
    "$image" bash -ec '
      report=$(mktemp)
      trap "rm -- \"$report\"" EXIT
      LC_ALL=C /usr/bin/time -v -o "$report" /usr/bin/true
      grep -Eq "Maximum resident set size \(kbytes\): [0-9]+$" "$report"
      grep -Eq "Exit status: 0$" "$report"
    '
fi

if [[ "$target" == browser ]]; then
  docker run --rm --platform linux/amd64 --network none --user 65534:65534 \
    --env HOME=/tmp "$image" node -e '
      (async () => {
        const {chromium} = require(process.env.OASIS7_PLAYWRIGHT_MODULE);
        const browser = await chromium.launch({headless: true});
        try {
          const page = await browser.newPage();
          await page.setContent("<title>CI browser smoke</title>");
          if (await page.title() !== "CI browser smoke") throw new Error("Unexpected browser result");
          console.log(browser.version());
        } finally {
          await browser.close();
        }
      })().catch(error => { console.error(error); process.exitCode = 1; });
    '
fi

if [[ "$target" == rust-build || "$target" == rust-wasm-build ]]; then
  docker run --rm --platform linux/amd64 --network none --user 65534:65534 \
    --env HOME=/tmp "$image" bash -ec '
      /usr/local/bin/git --no-lazy-fetch --no-replace-objects --no-pager --no-optional-locks --version
      test -x "$(/usr/local/bin/git --exec-path)/git-remote-https"
      rustc +"$RUST_TOOLCHAIN" -vV
      rustc +"$OASIS7_WASM_TOOLCHAIN" -vV
      cargo +"$RUST_TOOLCHAIN" clippy --version
      rustfmt +"$RUST_TOOLCHAIN" --version
      node -e "if (!process.version.startsWith(\"v26.\")) process.exit(1)"
      jq -e ".ready == true" <<< "{\"ready\":true}" >/dev/null
      python3 - <<PY
import socket
import subprocess

with socket.socket() as listener:
    listener.bind(("127.0.0.1", 0))
    listener.listen()
    port = listener.getsockname()[1]
    subprocess.run(
        ["lsof", "-nP", f"-iTCP:{port}", "-sTCP:LISTEN"],
        check=True,
        stdout=subprocess.DEVNULL,
    )
PY
      test "$(ruby -ryaml -rjson -e "puts JSON.generate(YAML.safe_load(File.read(%q{/dev/stdin})))" <<< "ready: true")" = "{\"ready\":true}"
      rustup component list --installed --toolchain "$OASIS7_WASM_TOOLCHAIN" | grep -Fx rust-src
      printf "pub fn smoke() {}\n" >/tmp/smoke.rs
      for toolchain in "$RUST_TOOLCHAIN" "$OASIS7_WASM_TOOLCHAIN"; do
        rustc +"$toolchain" --target wasm32-unknown-unknown --crate-type lib /tmp/smoke.rs -o /tmp/smoke.rlib
      done
    '
fi

if [[ "$target" == rust-wasm-build ]]; then
  docker run --rm --platform linux/amd64 --network none --user 65534:65534 \
    --env HOME=/tmp "$image" bash -ec '
      clang --print-targets | grep -w wasm32
      printf "int smoke(void) { return 42; }\n" >/tmp/wasm-smoke.c
      clang --target=wasm32-unknown-unknown -c /tmp/wasm-smoke.c -o /tmp/wasm-smoke.o
      llvm-ar rcs /tmp/wasm-smoke.a /tmp/wasm-smoke.o
      test "$(llvm-ar t /tmp/wasm-smoke.a)" = wasm-smoke.o
    '
fi

if [[ "$target" == codeql-rust ]]; then
  repository=$(git rev-parse --show-toplevel)
  docker run --rm --platform linux/amd64 --network none --user 1001:1001 \
    --env HOME=/tmp --env "CODEQL_EXPECTED_RUST=$stable" \
    --mount "type=bind,src=$repository/scripts/security,dst=/codeql-check,readonly" \
    "$image" bash -ec '
      test "$(id -u)" = 1001
      test "$(rustc --version | cut -d" " -f2)" = "$CODEQL_EXPECTED_RUST"
      test "$(cargo --version | cut -d" " -f2)" = "$CODEQL_EXPECTED_RUST"
      test "$(rustup toolchain list | wc -l)" = 1
      scratch=$(mktemp -d)
      trap "rm -rf -- \"$scratch\"" EXIT
      printf "fn main() {}\n" > "$scratch/probe.rs"
      rustc --crate-name probe "$scratch/probe.rs" -o "$scratch/probe"
      "$scratch/probe"
      # Exercise the CMake entry point required by aws-lc-fips-sys offline.
      cmake --version
      mkdir "$scratch/cmake-probe"
      printf "cmake_minimum_required(VERSION 3.16)\nproject(native_probe C)\nadd_executable(native_probe probe.c)\n" >"$scratch/cmake-probe/CMakeLists.txt"
      printf "int main(void) { return 0; }\n" >"$scratch/cmake-probe/probe.c"
      cmake -S "$scratch/cmake-probe" -B "$scratch/cmake-build"
      cmake --build "$scratch/cmake-build"
      "$scratch/cmake-build/native_probe"
      # Verify the Go host toolchain required by native build scripts offline.
      go version
      printf "package main\nfunc main() {}\n" >"$scratch/go-probe.go"
      GOCACHE="$scratch/go-cache" GOTOOLCHAIN=local GO111MODULE=off GOPROXY=off \
        GOSUMDB=off go build -o "$scratch/go-probe" "$scratch/go-probe.go"
      "$scratch/go-probe"
      PYTHONPATH=/codeql-check python3 -B - <<PY
import importlib.util
import subprocess

spec = importlib.util.spec_from_file_location("native", "/codeql-check/codeql-rust-cargo-check.py")
native = importlib.util.module_from_spec(spec)
spec.loader.exec_module(native)
subprocess.run(["dpkg-query", "-W", *native.NATIVE_PACKAGES], check=True)
subprocess.run(["pkg-config", "--print-errors", "--modversion", *native.NATIVE_MODULES], check=True)
PY
    '
  docker image inspect --format 'CodeQL Rust image local bytes: {{.Size}}' "$image"
fi

if [[ "$target" == api-runtime ]]; then
  docker run --rm --platform linux/amd64 --network none --user 1001:1001 \
    --env HOME=/tmp --env GH_PROMPT_DISABLED=1 --env GH_NO_UPDATE_NOTIFIER=1 \
    "$image" bash -ec '
      test "$(id -u)" = 1001
      test "$(command -v gh)" = /usr/local/bin/gh
      test ! -w /usr/local/bin/gh
      version=$(gh --version)
      grep -Eq "^gh version 2[.]105[.]0( |$)" <<< "$version"
      gh api --help >/dev/null
    '
fi

if [[ "$target" == rust-ordinary-builder || "$target" == rust-full-regression ]]; then
  docker run --rm --platform linux/amd64 --network none --user 1001:1001 \
    --env HOME=/tmp "$image" bash -ec '
      test "$(id -u)" = 1001
      test ! -S /var/run/docker.sock
      ! command -v dockerd
      test "$(command -v docker)" = /usr/local/bin/docker
      plugin=/usr/local/libexec/docker/cli-plugins/docker-buildx
      test -x "$plugin"
      test ! -w /usr/local/bin/docker
      test ! -w "$plugin"
      version=$(docker --version)
      printf "%s\n" "$version"
      grep -Eq "^Docker version 28[.]5[.]2, build " <<< "$version"
      version=$(docker buildx version)
      printf "%s\n" "$version"
      grep -Eq "^github[.]com/docker/buildx v0[.]29[.]1( |$)" <<< "$version"
    '
fi

if [[ "$target" == rust-full-regression ]]; then
  docker run --rm --platform linux/amd64 --network none --user 1001:1001 \
    --tmpfs /__w:uid=1001,gid=1001,mode=0700 --env HOME=/tmp "$image" bash -ec '
      export PATH=/opt/oasis7-node26/bin:$PATH
      test "$(id -u):$(id -g)" = 1001:1001
      test "$(command -v node)" = /opt/oasis7-node26/bin/node
      node -e "if (!process.version.startsWith(\"v26.\")) process.exit(1)"
      npm --version
      npx --version
      test ! -w /.cache
      test -w /.cache/oasis7

      scratch=$(mktemp -d)
      runner="$scratch/host/runner"
      writer="$runner/work/oasis7/oasis7"
      reader=/__w/oasis7/oasis7
      mkdir -p "$writer" "$reader" "$runner/.cache/oasis7"
      printf "tool cache smoke\n" > "$runner/.cache/oasis7/wasm-tool"
      printf "../../../.cache/oasis7/wasm-tool\n" > "$scratch/cache-paths"
      tar --posix --zstd -cf "$scratch/cache.tar.zst" -P -C "$writer" --files-from "$scratch/cache-paths"
      tar --zstd -xf "$scratch/cache.tar.zst" -P -C "$reader"
      cmp "$runner/.cache/oasis7/wasm-tool" /.cache/oasis7/wasm-tool

      pkg-config --exists wayland-client wayland-protocols xkbcommon x11 xi xcursor xrandr alsa libudev
      printf "pub fn smoke() {}\n" > "$scratch/smoke.rs"
      for toolchain in "$RUST_TOOLCHAIN" "$OASIS7_WASM_TOOLCHAIN"; do
        rustc +"$toolchain" --target wasm32-unknown-unknown --crate-type lib "$scratch/smoke.rs" -o "$scratch/smoke.rlib"
      done
    '
fi

if [[ "$target" == rust-full-regression ]]; then
  docker run --rm --platform linux/amd64 --network none --user 1001:1001 \
    --env HOME=/tmp "$image" bash -euo pipefail -c '
      clang --print-targets | grep -w wasm32
      llvm-ar --version
      python3 -m venv /tmp/doc-governance-venv
      /tmp/doc-governance-venv/bin/python -m pip --version
    '
fi

if [[ "$target" == rust-viewer ]]; then
  docker run --rm --init --platform linux/amd64 --network none --user 1001:1001 \
    --env HOME=/tmp "$image" bash -euo pipefail -c '
      work="$(mktemp -d)"
      test -w /.cache/oasis7
      test ! -w /.cache
      npm --version
      npx --version
      rustc +"$RUST_TOOLCHAIN" --version
      rustup target list --installed --toolchain "$RUST_TOOLCHAIN" | grep -Fx wasm32-unknown-unknown
      python3 /opt/oasis7-viewer-browser/scripts/ci-browser-deps.py activate --prebuilt --browser agent \
        --work-dir "$work" --github-env "$work/browser.env"
      set -a
      source "$work/browser.env"
      set +a
      node -e "
        const {chromium} = require(process.env.OASIS7_PLAYWRIGHT_MODULE);
        (async () => {
          const browser = await chromium.launch({headless: true, executablePath: process.env.AGENT_BROWSER_EXECUTABLE_PATH});
          try {
            const page = await browser.newPage();
            await page.setContent(\"<title>Viewer Chrome smoke</title>\");
            if (await page.title() !== \"Viewer Chrome smoke\") throw Error(\"Unexpected renderer result\");
          } finally {
            await browser.close();
          }
        })().catch(error => { console.error(error); process.exitCode = 1; });
      "
    '
fi


if [[ "$target" == rust-release-web ]]; then
  docker run --rm --init --platform linux/amd64 --network none --user 1001:1001 \
    --env HOME=/tmp "$image" bash -euo pipefail -c '
      export PATH=/opt/oasis7-node26/bin:$PATH
      test "$(id -u):$(id -g)" = 1001:1001
      node -e "if (!process.version.startsWith(\"v26.\")) process.exit(1)"
      npm --version
      npx --version
      nc -h 2>&1 | grep -F "OpenBSD netcat"
      command -v Xvfb
      xauth -V
      pkg-config --exists wayland-client wayland-protocols xkbcommon x11 xi xcursor xrandr xinerama alsa libudev
      work=$(mktemp -d)
      printf "pub fn smoke() {}\n" > "$work/smoke.rs"
      rustc +"$RUST_TOOLCHAIN" --target wasm32-unknown-unknown --crate-type lib "$work/smoke.rs" -o "$work/smoke.rlib"
      # Browser tooling uses the Node26 contract; the release CLI
      # and actual headed Playwright invocation below use Node26.
      PATH="/usr/local/bin:$PATH" python3 /opt/oasis7-viewer-browser/scripts/ci-browser-deps.py activate --prebuilt --browser agent \
        --work-dir "$work/browser" --github-env "$work/browser.env"
      set -a
      source "$work/browser.env"
      set +a
      xvfb-run -a node -e "
        const {chromium} = require(process.env.OASIS7_PLAYWRIGHT_MODULE);
        (async () => {
          const browser = await chromium.launch({headless: false, executablePath: process.env.AGENT_BROWSER_EXECUTABLE_PATH});
          try {
            const page = await browser.newPage();
            await page.setContent(\"<title>Release headed smoke</title>\");
            if (await page.title() !== \"Release headed smoke\") throw Error(\"Unexpected renderer result\");
          } finally { await browser.close(); }
        })().catch(error => { console.error(error); process.exitCode = 1; });
      "
    '
fi
