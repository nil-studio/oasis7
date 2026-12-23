#!/usr/bin/env python3
"""Conservative source/tool compatibility for the release Web image.

The executing workflow supplies its frozen image source, never candidate input.
Only a complete matching tool closure admits the image; historical sources keep
using the existing host lane. This does not qualify a release or authorize save.
"""
import argparse
import os
import sys
import shutil
import re
import subprocess
from pathlib import Path


# Frozen image construction/install inputs only. Repository browser callers and
# product-dist contracts execute from the same checked-out product SHA; they are
# not copied into the image and their behavior is covered by the original gate.
TOOL_INPUTS = (
    "rust-toolchain.toml",
    "docker/ci-base/Dockerfile",
    "docker/ci-base/build.sh",
    "docker/ci-base/runtime-packages.txt",
    "docker/ci-base/build-packages.txt",
    "scripts/ci-browser-deps.py",
    "scripts/ci_process_runner.py",
    "scripts/ci-apt-install.py",
    "scripts/ci-apt-dns.py",
    "scripts/ci-browser-tools/package.json",
    "scripts/ci-browser-tools/package-lock.json",
    "scripts/ensure-wasm-bindgen-cli.sh",
    "scripts/wasm-bindgen-cli-common.sh",
)
SHA = re.compile(r"[0-9a-f]{40}")

# Audited single source of truth for published GHCR CI base images consumed by
# workflows, scripts, derived leaf Dockerfiles, and image-bound cache families.
# Candidate PRs editing docker/ci-base/** ahead of publication keep these pins
# unchanged until a main CI Base Images run publishes the new digests.
PUBLISHED_CI_BASE_IMAGES = {
    "runtime": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-runtime",
        "digest": "sha256:d1e01b8ae065e40fcd500ceca50fbb16689b0124a95b60e8176b9379de601bd6",
        "image_source": "15f7efd4116f45b9e6c16b43286a884e149113cc",
        "publication_run_id": 51227070870,
    },
    "build": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-build",
        "digest": "sha256:55cdd9b4bdfb419633d0a40f7e01668580571bd660edc12dfb21c76043037e85",
        "image_source": "15f7efd4116f45b9e6c16b43286a884e149113cc",
        "publication_run_id": 51227070870,
    },
    "browser": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-browser",
        "digest": "sha256:371992a1159a1e28d71987bd714c1871f62128d037de2ebe0db5f3826b906cfd",
        "image_source": "15f7efd4116f45b9e6c16b43286a884e149113cc",
        "publication_run_id": 51227070870,
    },
    "rust-build": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-build",
        "digest": "sha256:b4b25dfd8540e305de232a623a7bd69464db24f54989c6f169e50793627d2594",
        "image_source": "15f7efd4116f45b9e6c16b43286a884e149113cc",
        "publication_run_id": 51227070870,
    },
    "rust-wasm-build": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-wasm-build",
        "digest": "sha256:716c363c299a0c7ff5f3c5368f28f033bbcd4ea68d9dc134f1a1580d664c8623",
        "image_source": "15f7efd4116f45b9e6c16b43286a884e149113cc",
        "publication_run_id": 51227070870,
    },
    "codeql-rust": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-codeql-rust",
        "digest": "sha256:2a85efee06e792dee490e4b63b38ad2f72396662bab5cc046eb7c4a49d59b28a",
        "image_source": "15f7efd4116f45b9e6c16b43286a884e149113cc",
        "publication_run_id": 51227070870,
    },
    "api-runtime": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-api-runtime",
        "digest": "sha256:0cc44289f49301c42cb0842c5cb27c4764bc85a1ee6be38334dfa019b9974219",
        "image_source": "15f7efd4116f45b9e6c16b43286a884e149113cc",
        "publication_run_id": 51227070870,
    },
    "rust-ordinary-builder": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-ordinary-builder",
        "digest": "sha256:7770a165373461eb883e6cc4075018e112bbdeed9328c9f4be64125e9f8404e1",
        "image_source": "15f7efd4116f45b9e6c16b43286a884e149113cc",
        "publication_run_id": 51227070870,
    },
    "rust-viewer": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-viewer",
        "digest": "sha256:ba6be97a2abd42265427dc31f27acbf9e371a4b85737ed905bb1056e1dff8cf6",
        "image_source": "15f7efd4116f45b9e6c16b43286a884e149113cc",
        "publication_run_id": 51227070870,
    },
    "rust-full-regression": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-full-regression",
        "digest": "sha256:6f1f3d81ac63fde2e11572af68f12fbd6c22e75977cb90c345b31bbd3fedc367",
        "image_source": "15f7efd4116f45b9e6c16b43286a884e149113cc",
        "publication_run_id": 51227070870,
    },
    "rust-release-web": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-release-web",
        "digest": "sha256:4cf1cfe044cf59c8823ff36d233e8b3390c9cd9be0fc36e9cc21441baa18c436",
        "image_source": "15f7efd4116f45b9e6c16b43286a884e149113cc",
        "publication_run_id": 51227070870,
    },
    "ecs-oss-publisher": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-ecs-oss-publisher",
        "digest": "sha256:9018e53509deb8056a70cba88a3934b85e25aaad401e58d0e1d8c2e727675fce",
        "image_source": "15f7efd4116f45b9e6c16b43286a884e149113cc",
        "publication_run_id": 51227070870,
    },
    "rust-package-runtime": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-package-runtime",
        "digest": "sha256:7d284330b8393bb840ffe7cfc3af550e7d7d55e2f0649369505eee5242d587ab",
        "image_source": "15f7efd4116f45b9e6c16b43286a884e149113cc",
        "publication_run_id": 51227070870,
    },
    "workspace-support-fixture": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-workspace-support-fixture",
        "digest": "sha256:bb5798a3ce01da7de4179297c4223b0e9e82fadd45c0d9c3d1090131a24e64f1",
        "image_source": "15f7efd4116f45b9e6c16b43286a884e149113cc",
        "publication_run_id": 51227070870,
    },
}


def compatible(root, image_source, source):
    if not all(SHA.fullmatch(value or "") for value in (image_source, source)):
        return False
    def git(*args):
        return subprocess.run(["git", "-c", "safe.directory=" + str(root), "-C", str(root), *args],
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              check=False)
    compiler_inputs = []
    for revision in (image_source, source):
        if git("cat-file", "-e", revision + "^{commit}").returncode:
            return False
        for name in (*TOOL_INPUTS, ".github/workflows/rust.yml"):
            result = git("ls-tree", revision, "--", name)
            # Symlinks, absent files and directories cannot satisfy this tool
            # closure, even if both revisions contain the same invalid entry.
            if result.returncode or not re.fullmatch(
                    rb"100(?:644|755) blob [0-9a-f]{40}\t" + name.encode() + rb"\n",
                    result.stdout):
                return False
        # .github/workflows/rust.yml remains the canonical source for the top-level
        # toolchain env: keys (RUST_TOOLCHAIN, OASIS7_WASM_TOOLCHAIN, OASIS7_WASM_TARGET).
        workflow = git("show", revision + ":.github/workflows/rust.yml")
        if workflow.returncode:
            return False
        values = []
        for key in ("RUST_TOOLCHAIN", "OASIS7_WASM_TOOLCHAIN", "OASIS7_WASM_TARGET"):
            matches = re.findall(rb"(?m)^  " + key.encode() + rb": ([^\n]+)$", workflow.stdout)
            if len(matches) != 1:
                return False
            values.append(matches[0])
        compiler_inputs.append(values)
    if compiler_inputs[0] != compiler_inputs[1]:
        return False
    return git("diff", "--quiet", "--no-ext-diff", "--no-textconv",
               image_source, source, "--", *TOOL_INPUTS).returncode == 0


def preflight(root, source, image_source):
    """Run only from the executing workflow's staged helper, before builds."""
    root = root.resolve(strict=True)
    if (sys.platform != "linux" or sys.version_info[:2] != (3, 12)
            or os.getuid() != 1001 or os.getgid() != 1001
            or not SHA.fullmatch(source or "")
            or root != Path(os.environ["GITHUB_WORKSPACE"]).resolve(strict=True)):
        raise ValueError("unexpected release Web image/source context")
    if os.access("/var/run/docker.sock", os.W_OK):
        raise ValueError("release Web image must not have Docker daemon access")
    release = Path("/etc/os-release").read_text()
    if not re.search(r'(?m)^ID=ubuntu$', release) or not re.search(r'(?m)^VERSION_ID="24[.]04"$', release):
        raise ValueError("release Web image requires Ubuntu24.04")
    def run(command, env=None):
        return subprocess.check_output(command, cwd=root, text=True,
                                       env=env, timeout=60).strip()
    actual = run(["git", "-c", "safe.directory=" + str(root), "rev-parse", "HEAD"])
    if actual != source:
        raise ValueError("release Web source differs from immutable plan")
    if not compatible(root, image_source, source):
        raise ValueError("release Web tool inputs differ from the frozen image source")
    run(["git", "config", "--global", "--add", "safe.directory", str(root)])
    version = os.environ["RUST_TOOLCHAIN"]
    if not re.fullmatch(r"[0-9]+[.][0-9]+[.][0-9]+", version):
        raise ValueError("invalid release compiler version")
    rust_env = dict(os.environ, RUSTUP_AUTO_INSTALL="0")
    if not run(["rustc", "+" + version, "--version"], rust_env).startswith("rustc " + version + " "):
        raise ValueError("release compiler differs from image contract")
    targets = run(["rustup", "target", "list", "--installed", "--toolchain", version], rust_env)
    if "wasm32-unknown-unknown" not in targets.splitlines():
        raise ValueError("preinstalled stable WASM target is missing")
    if not run(["/usr/local/bin/node", "--version"]).startswith("v26."):
        raise ValueError("browser activation requires the inherited Node26")
    node26 = "/opt/oasis7-node26/bin"
    cli_env = dict(os.environ, PATH=node26 + ":" + os.environ["PATH"])
    if not run([node26 + "/node", "--version"]).startswith("v26."):
        raise ValueError("release CLI requires the original Node26")
    run([node26 + "/npm", "--version"], cli_env)
    for tool in ("xvfb-run", "Xvfb", "xauth", "nc", "pkg-config", "zstd"):
        if not shutil.which(tool):
            raise ValueError("release Web image is missing " + tool)
    run(["pkg-config", "--exists", "wayland-client", "wayland-protocols", "xkbcommon",
         "x11", "xi", "xcursor", "xrandr", "xinerama", "alsa", "libudev"])
    # The pinned browser helper checks Node26 before exposing its native CLI.
    browser_env = dict(os.environ, PATH="/usr/local/bin:" + os.environ["PATH"])
    run(["/usr/bin/python3", "/opt/oasis7-viewer-browser/scripts/ci-browser-deps.py",
         "activate", "--prebuilt", "--browser", "agent", "--work-dir",
         str(Path(os.environ["RUNNER_TEMP"]) / "release-web-browser"),
         "--github-env", os.environ["GITHUB_ENV"]], browser_env)
    agent = "/opt/oasis7-viewer-browser/scripts/ci-browser-tools/node_modules/@agent-browser/cli-linux-x64-gnu/bin"
    with Path(os.environ["GITHUB_PATH"]).open("a") as output:
        output.write(node26 + "\n" + agent + "\n")
    print("release_web_image_preflight=passed source=" + source)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", type=Path, default=Path.cwd())
    parser.add_argument("--image-source")
    parser.add_argument("--preflight", action="store_true")
    parser.add_argument("--source", required=True)
    parser.add_argument("--github-output", type=Path)
    args = parser.parse_args()
    if args.preflight:
        preflight(args.repo_root, args.source, args.image_source)
        return
    value = "true" if compatible(args.repo_root, args.image_source, args.source) else "false"
    print("release_web_image_compatible=" + value)
    if args.github_output:
        with args.github_output.open("a") as output:
            output.write("release_web_image_compatible=" + value + "\n")


if __name__ == "__main__":
    main()
