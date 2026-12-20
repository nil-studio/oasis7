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
        "digest": "sha256:5376f1b544b1572a53b8c2e37f870d05134f2d073c603d15f3aa94debbc882e1",
        "image_source": "b3e45ebe600d07520c6bdbc615350f3d7ef27ae2",
        "publication_run_id": 50621810978,
    },
    "build": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-build",
        "digest": "sha256:8d780f0988c02272b22854e1c2cf77709a11c4f9b8ea7531309c746ad0716dec",
        "image_source": "b3e45ebe600d07520c6bdbc615350f3d7ef27ae2",
        "publication_run_id": 50621810978,
    },
    "browser": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-browser",
        "digest": "sha256:62f5e24537103ec4fccb7d0b8584028fce0c17d10455be20c2cf069b470ae6da",
        "image_source": "b3e45ebe600d07520c6bdbc615350f3d7ef27ae2",
        "publication_run_id": 50621810978,
    },
    "rust-build": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-build",
        "digest": "sha256:d9d7a3209b98e2c30d57a34b25c9df524717c3eb8d6b22fd9715611995940c0c",
        "image_source": "b3e45ebe600d07520c6bdbc615350f3d7ef27ae2",
        "publication_run_id": 50621810978,
    },
    "rust-wasm-build": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-wasm-build",
        "digest": "sha256:32088e5f8fb0f1f3619c17276f992ca51dd23dc2b6e9fe3b6fd816122d499bcb",
        "image_source": "b3e45ebe600d07520c6bdbc615350f3d7ef27ae2",
        "publication_run_id": 50621810978,
    },
    "codeql-rust": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-codeql-rust",
        "digest": "sha256:a32cb79da929e5ed89dbd934a9c4565856f47c74b0268ef360efd70c511bc9f4",
        "image_source": "b3e45ebe600d07520c6bdbc615350f3d7ef27ae2",
        "publication_run_id": 50621810978,
    },
    "api-runtime": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-api-runtime",
        "digest": "sha256:107d82686c26d3c715e47fac5f7af58cc1a5ed4cec782cda797d1418af6ddf72",
        "image_source": "b3e45ebe600d07520c6bdbc615350f3d7ef27ae2",
        "publication_run_id": 50621810978,
    },
    "rust-ordinary-builder": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-ordinary-builder",
        "digest": "sha256:ec707b5b4b78e77e3e04e199aba71887330910776da56b642f498e85be5d25e3",
        "image_source": "b3e45ebe600d07520c6bdbc615350f3d7ef27ae2",
        "publication_run_id": 50621810978,
    },
    "rust-viewer": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-viewer",
        "digest": "sha256:f3cef145db52fb0ef0f1341413091c98007b3d498ece2c8d7a9006907f88b76e",
        "image_source": "b3e45ebe600d07520c6bdbc615350f3d7ef27ae2",
        "publication_run_id": 50621810978,
    },
    "rust-full-regression": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-full-regression",
        "digest": "sha256:208280010b30a8700cf439cd75240c82baded41ea03ea64b7775e1fed77f6762",
        "image_source": "b3e45ebe600d07520c6bdbc615350f3d7ef27ae2",
        "publication_run_id": 50621810978,
    },
    "rust-release-web": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-release-web",
        "digest": "sha256:a353a9ff408443b74e75d899b9f7ecd4b4ff478ddf6ef29b9d2d7b388f666d1f",
        "image_source": "b3e45ebe600d07520c6bdbc615350f3d7ef27ae2",
        "publication_run_id": 50621810978,
    },
    "ecs-oss-publisher": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-ecs-oss-publisher",
        "digest": "sha256:c6c9d59e68c10d4b2a6005ae187b7d46aeb75209705c7b76b0de7b7930bc48ec",
        "image_source": "b3e45ebe600d07520c6bdbc615350f3d7ef27ae2",
        "publication_run_id": 50621810978,
    },
    "rust-package-runtime": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-rust-package-runtime",
        "digest": "sha256:6189a66e4726a72874f542c8096df518e9c84421e1a4288c3103bf55a94752ea",
        "image_source": "b3e45ebe600d07520c6bdbc615350f3d7ef27ae2",
        "publication_run_id": 50621810978,
    },
    "workspace-support-fixture": {
        "repository": "ghcr.io/nil-studio/oasis7/ci-workspace-support-fixture",
        "digest": "sha256:3d79b8bfd4d33f4b1c24dc3b82b6238e29827c60dfa50f3740f1c45e2624e6b9",
        "image_source": "b3e45ebe600d07520c6bdbc615350f3d7ef27ae2",
        "publication_run_id": 50621810978,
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
