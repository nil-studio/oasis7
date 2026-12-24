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
        "digest": "sha256:2388d9ef5326df44188b8029a4068492b06e20ac4779864c0267abf9e2a5de79",
        "image_source": "b6d1b45f278472a09b3983b965f023e0be267916",
        "publication_run_id": 51506482500,
    },
    "build": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-build",
        "digest": "sha256:a459566d7c8d2d71c4e59110b00533bfce5f277fc15b8359c75dfcc4d1371b55",
        "image_source": "b6d1b45f278472a09b3983b965f023e0be267916",
        "publication_run_id": 51506482500,
    },
    "browser": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-browser",
        "digest": "sha256:ed8d06b8046a865ab394896a87168060d7a78199d8671fe8d147ef30712cfd9d",
        "image_source": "b6d1b45f278472a09b3983b965f023e0be267916",
        "publication_run_id": 51506482500,
    },
    "rust-build": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-build",
        "digest": "sha256:fced7e1dabc5eeb56c2081c0c87c0238fe2932fe9f9521aaa21f4dcf0cc371c6",
        "image_source": "b6d1b45f278472a09b3983b965f023e0be267916",
        "publication_run_id": 51506482500,
    },
    "rust-wasm-build": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-wasm-build",
        "digest": "sha256:7a841159e04a7cfe22f4bda5aee95048101b73a179d3ffbdcb6e93036f0249f8",
        "image_source": "b6d1b45f278472a09b3983b965f023e0be267916",
        "publication_run_id": 51506482500,
    },
    "codeql-rust": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-codeql-rust",
        "digest": "sha256:9a0967dca7095c21819b0905c20b1f351913a9dbfe281bba0dc3e2446557cbd1",
        "image_source": "b6d1b45f278472a09b3983b965f023e0be267916",
        "publication_run_id": 51506482500,
    },
    "api-runtime": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-api-runtime",
        "digest": "sha256:2d7a70a4aac0123a4a380849fd13ac39e20ae26534c7a5bbae66278e7e455ad8",
        "image_source": "b6d1b45f278472a09b3983b965f023e0be267916",
        "publication_run_id": 51506482500,
    },
    "rust-ordinary-builder": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-ordinary-builder",
        "digest": "sha256:8f50f38fae1b23ac9f29cdca04375dfabb053f237d7904c02ecf3bf3e252463f",
        "image_source": "b6d1b45f278472a09b3983b965f023e0be267916",
        "publication_run_id": 51506482500,
    },
    "rust-viewer": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-viewer",
        "digest": "sha256:4e13025c92570a2d32bd217dc28285dd8d8b37b370c14c373ffae6b19de1c3fe",
        "image_source": "b6d1b45f278472a09b3983b965f023e0be267916",
        "publication_run_id": 51506482500,
    },
    "rust-full-regression": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-full-regression",
        "digest": "sha256:2a86cc1409166de7dc2a62d174262ba9bd780df7b743b4288a3be46ab35ed0dc",
        "image_source": "b6d1b45f278472a09b3983b965f023e0be267916",
        "publication_run_id": 51506482500,
    },
    "rust-release-web": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-release-web",
        "digest": "sha256:5a58ad02d1380e0156f59a2482e3bc22cdea90628ef5c9b3cbd929938447d704",
        "image_source": "b6d1b45f278472a09b3983b965f023e0be267916",
        "publication_run_id": 51506482500,
    },
    "ecs-oss-publisher": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-ecs-oss-publisher",
        "digest": "sha256:df4e4a2f81093c0b2c8cdfb06108d0da212ae005436f6a90cc3d3cf2d0a5ba70",
        "image_source": "b6d1b45f278472a09b3983b965f023e0be267916",
        "publication_run_id": 51506482500,
    },
    "rust-package-runtime": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-package-runtime",
        "digest": "sha256:f3d8bab34732c380492310397d23b5743ebc75cf20f22bca6cc85f20747044ab",
        "image_source": "b6d1b45f278472a09b3983b965f023e0be267916",
        "publication_run_id": 51506482500,
    },
    "workspace-support-fixture": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-workspace-support-fixture",
        "digest": "sha256:bfed64e9d2234bca7ff8da973bfd7fa500c2a667f14df5cfa5c40cd8e6797ac9",
        "image_source": "b6d1b45f278472a09b3983b965f023e0be267916",
        "publication_run_id": 51506482500,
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
