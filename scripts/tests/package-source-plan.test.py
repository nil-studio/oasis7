#!/usr/bin/env python3
import importlib.util
import os
from pathlib import Path
import subprocess
import json
import sys
import tempfile
spec = importlib.util.spec_from_file_location("source_plan", Path(__file__).resolve().parents[1] / "package-source-plan.py")
plan = importlib.util.module_from_spec(spec)
spec.loader.exec_module(plan)
with tempfile.TemporaryDirectory() as temporary:
    root=Path(temporary)
    def git(*args): return subprocess.check_output(["git", *args],text=True).strip()
    old=os.getcwd()
    os.chdir(root)
    try:
        git("init", "-q")
        (root / "a").write_text("fixture")
        git("add", ".")
        git("-c", "user.name=Test", "-c", "user.email=test@example.test", "commit", "-qm", "fixture")
        sha=git("rev-parse", "HEAD")
        git("update-ref", "refs/remotes/origin/main", sha)
        git("tag", "v1.2.3")
        git("-c", "user.name=Test", "-c", "user.email=test@example.test", "tag", "-am", "annotated", "v1.2.4")
        for ref in ("v1.2.3", "refs/tags/v1.2.4"):
            result=plan.resolve(ref, True)
            assert result["checkoutSha"]==sha
        git("update-ref", "refs/remotes/origin/v1.2.3", sha)
        try: plan.resolve("v1.2.3")
        except ValueError: pass
        else: raise AssertionError("ambiguous ref accepted")
        assert plan.resolve("refs/heads/main")["checkoutSha"]==sha
        assert plan.resolve(sha)["checkoutSha"]==sha
        strange="literal$(touch${IFS}pwned)"
        git("update-ref", "refs/remotes/origin/" + strange, sha)
        assert plan.resolve(strange)["checkoutSha"] == sha
        assert not (root / "pwned").exists()
        for bad in ("v1.2.3\nextra=x", "v1.2.3;touch pwn", "--help", "v1abc", "refs/tags/v1.2.3\x00"):
            try: plan.resolve(bad, True)
            except ValueError: pass
            else: raise AssertionError(bad)
        # Image routing is separate from the immutable source/qualification plan.
        cli_env = dict(os.environ, REQUESTED_REF="v1.2.3", GITHUB_SHA=sha,
                       GITHUB_WORKFLOW_SHA=sha, GITHUB_REPOSITORY="nil-studio/oasis7")
        outputs = []
        for image_args in ([], ["--release-web-image-source", sha]):
            output = root / ("image-output" if image_args else "legacy-output")
            subprocess.run([sys.executable, plan.__file__, "--release", *image_args],
                           env=cli_env | {"GITHUB_OUTPUT": str(output)}, check=True)
            outputs.append(dict(line.split("=", 1) for line in output.read_text().splitlines()))
        assert outputs[0]["sourcePlan"] == outputs[1]["sourcePlan"]
        assert outputs[0]["checkoutSha"] == outputs[1]["checkoutSha"] == sha
        assert "webImageCompatible" not in outputs[0]
        assert outputs[1]["webImageCompatible"] == "false"  # Historic tree lacks the image tool inputs.
        assert json.loads(outputs[1]["sourcePlan"])["resolvedRef"] == "refs/tags/v1.2.3"
        git("checkout", "-q", "--orphan", "outside-protected-history")
        git("-c", "user.name=Test", "-c", "user.email=test@example.test", "commit", "-qm", "outside")
        git("tag", "v9.9.9")
        try: plan.resolve("v9.9.9", True)
        except ValueError: pass
        else: raise AssertionError("release outside protected history accepted")
    finally: os.chdir(old)
print("ok: immutable source plan tags, commits, branches, ambiguity, input injection")

import re
repo = Path(__file__).resolve().parents[2]
def reject_duplicate_workflow_keys(text):
    # Repository workflow mappings use plain scalar keys and block scalars.
    # Unlike safe_load, retain every mapping entry and reject repeated keys.
    scopes = {}
    scalar_indent = None
    for number, line in enumerate(text.splitlines(), 1):
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        indent = len(line) - len(line.lstrip())
        if scalar_indent is not None:
            if indent > scalar_indent:
                continue
            scalar_indent = None
        content = line.lstrip()
        for depth in list(scopes):
            if depth > indent:
                del scopes[depth]
        if content.startswith("- "):
            scopes.pop(indent + 2, None)
            content = content[2:]
            indent += 2
        match = re.match(r"([A-Za-z_][A-Za-z0-9_-]*):(?:\s|$)", content)
        if not match:
            continue
        key = match.group(1).lower()
        keys = scopes.setdefault(indent, {})
        assert key not in keys, f"duplicate YAML key {key} at {number}; first at {keys.get(key)}"
        keys[key] = number
        if re.match(r"[|>][+-]?[0-9]?$", content[match.end():].strip()):
            scalar_indent = indent

try:
    reject_duplicate_workflow_keys("with:\n  save-if: false\n  save-if: false\n")
except AssertionError:
    pass
else:
    raise AssertionError("duplicate mapping entry accepted")

for path in (repo / ".github/workflows").glob("*.yml"):
    workflow = path.read_text()
    reject_duplicate_workflow_keys(workflow)
    assert "\npermissions:\n" in workflow, path
    for action in re.findall(r"uses: ([^\s]+)", workflow):
        if not action.startswith("./"):
            assert re.fullmatch(r"[\w/-]+@[0-9a-f]{40}", action), (path, action)
for name in ("testnet-packages", "release-packages"):
    workflow = (repo / ".github/workflows" / (name + ".yml")).read_text()
    blocks = re.split(r"(?=^  [\w-]+:\n)", workflow, flags=re.M)
    for block in blocks:
        if "ref: ${{ needs.plan.outputs.checkoutSha }}" in block:
            assert "Verify planned source HEAD" in block
            assert "persist-credentials: false" in block
            assert "plan" in re.search(r"    needs:[^\n]*(?:\n      - [^\n]+)*", block)[0]
    assert ("SOURCE_PLAN: ${{ needs.plan.outputs.sourcePlan }}" in workflow
            or "source_plan: ${{ needs.plan.outputs.sourcePlan }}" in workflow)
    assert ("trusted-v2" in workflow
            or ("uses: ./.github/workflows/_reusable-package-native.yml" in workflow
                and "trusted-v2" in (repo / ".github/workflows/_reusable-package-native.yml").read_text()))
    if name != "release-packages":
        assert "cache-mode: read" in workflow
        for cache in re.findall(r"uses: Swatinem/rust-cache@[^\n]+\n(.*?)(?=      - |\Z)", workflow, re.S):
            image_cache = re.search(r"shared-key: oasis7-package-native-linux-x64-\$\{\{ inputs\.build_profile \}\}-image-([0-9a-f]{64})", cache)
            if name == "testnet-packages" and image_cache:
                image = "ghcr.io/nil-studio/oasis7/ci-rust-build@sha256:" + image_cache[1]
                assert f"RUST_PACKAGE_NATIVE_IMAGE: {image}" in cache
                assert "OASIS7_DEPENDENCY_CACHE_FAMILY: testnet-linux-image" in cache
                assert "NODE_OPTIONS: ${{ steps.dependency-cache-tools.outputs.node_options }}" in cache
                assert "save-if: ${{ job.status == 'success' && steps.dependency-cache-tools.outputs.guard_ready == 'true' && github.job == 'package-native-trusted' && steps.linux-package-cache-write.outputs.save == 'true' }}" in cache
            elif name == "testnet-packages" and "shared-key: oasis7-package-native-" in cache:
                assert "save-if: ${{ job.status == 'success' && github.job == 'package-native-trusted' && steps.linux-package-cache-write.outputs.save == 'true' }}" in cache
            else:
                assert "save-if: false" in cache
for workflow in ("release", "testnet"):
    native_yaml = (repo / ".github/workflows" / (workflow + "-packages.yml")).read_text()
    native = re.search(r"(?ms)^  package-native:\n.*?(?=^  [a-z][a-z0-9_-]+:|\Z)", native_yaml)[0]
    reusable_native_caller = "uses: ./.github/workflows/_reusable-package-native.yml" in native
    if reusable_native_caller:
        reusable_native = (repo / ".github/workflows/_reusable-package-native.yml").read_text()
        native_body = reusable_native.split("  package-native:\n", 1)[1].split("\n  package-native-trusted:\n", 1)[0]
    else:
        native_body = native
    image = re.search(r"ghcr\.io/nil-studio/oasis7/ci-rust-build@sha256:([0-9a-f]{64})", native_body)
    if image:
        os_ref = "inputs.os" if reusable_native_caller else "matrix.os"
        assert f"image: ${{{{ {os_ref} == 'ubuntu-24.04' && '" + image[0] + "' || '' }}" in native_body
        assert native_body.count("options: --user 1001:1001 --init") == 1
        assert "packages: read" in native_body and "timeout-minutes: 180" in native_body
        assert "sudo apt-get " not in native_body and "        volumes:" not in native_body
        assert "name: Install pinned Rust toolchain\n        if: runner.os != 'Linux'" in native_body
        assert "RUST_PACKAGE_NATIVE_IMAGE: " + image[0] in native_body
        assert "INPUT_SHARED-KEY" not in native_body
        if workflow != "mainnet":
            assert "steps.dependency-cache-tools.outputs.guard_ready" in native_body
        if workflow == "release":
            assert (f"shared-key: oasis7-package-native-linux-x64-packaging-image-{image[1]}" in native
                    or f"linux_cache_shared_key: oasis7-package-native-linux-x64-packaging-image-{image[1]}" in native)
            assert "OASIS7_DEPENDENCY_CACHE_FAMILY: release-linux-image" in native_body or "linux_cache_family: release-linux-image" in native
            assert "dpkg-deb --version" in native_body
        elif workflow == "testnet":
            if not reusable_native_caller:
                assert "container: &testnet-native-container" in native
                trusted = re.search(r"(?ms)^  package-native-trusted:\n.*?(?=^  [a-z][a-z0-9_-]+:|\Z)", native_yaml)[0]
                assert "container: *testnet-native-container" in trusted
                assert "steps: *testnet-native-steps" in trusted
                assert "cache-mode: write" in trusted and "timeout-minutes: 180" in trusted

release = (repo / ".github/workflows/release-packages.yml").read_text()
assert 'test "$object" = "$PLANNED_SHA"' in release
assert "cache-mode: none" in release
assert 'while [[ "$kind" == tag ]]' in release
print("ok: every current workflow action pinned, package SHA consumers and cache policies")

# Execute the trusted workflow publication check against a fake GitHub API.
import json
import shutil
check = re.search(r"      - name: Verify release tag still matches plan\n(.*?)(?=      - name: Publish GitHub release)", release, re.S)[1]
script = check.split("        run: |\n", 1)[1]
script = "\n".join(line[10:] for line in script.splitlines())
with tempfile.TemporaryDirectory() as temporary:
    root=Path(temporary)
    tool=root / "gh"
    tool.write_text("#!/usr/bin/env python3\nimport json,os,sys\nkind=os.environ['MOCK_KIND']\nsha=os.environ['MOCK_SHA']\nprint(json.dumps({'object': {'type': 'commit' if '/git/tags/' in sys.argv[2] else kind, 'sha': sha if kind == 'commit' or '/git/tags/' in sys.argv[2] else 'b'*40}}))\n")
    tool.chmod(0o755)
    # The doc-checker runner does not necessarily ship jq. Exercise the
    # workflow's exact jq argument contract against a strict local fixture
    # rather than allowing a missing system package to mask release checks.
    jq = root / "jq"
    jq.write_text("""#!/usr/bin/env python3
import json,sys
args=sys.argv[1:]
if len(args)==2 and args[0]=='-r' and args[1] in ('.object.sha','.object.type'):
    value=json.load(sys.stdin)['object'][args[1].split('.')[-1]]
    if not isinstance(value,str): sys.exit(2)
    print(value)
elif len(args)==6 and args[:3]==['-e','--arg','sha'] and args[4]=='.checkoutSha == $sha':
    with open(args[5],encoding='utf-8') as source:
        actual=json.load(source).get('checkoutSha')
    print('true' if actual==args[3] else 'false')
    sys.exit(0 if actual==args[3] else 1)
else:
    sys.exit(2)
""")
    jq.chmod(0o755)
    (root / "output/release/assets").mkdir(parents=True)
    for platform in ("linux-x64", "macos-x64", "windows-x64"):
        (root / "output/release/assets" / (platform+"-SOURCEPLAN.json")).write_text(json.dumps({"checkoutSha": "a"*40}))
        (root / "output/release/assets" / (platform+"-BUILDINFO")).write_text("commit=" + "a"*40 + "\n")
    for kind in ("commit", "tag"):
        for moved in (False, True):
            environment=dict(os.environ, PATH=str(root)+os.pathsep+os.environ['PATH'],
                PLANNED_REF="refs/tags/v1.2.3", PLANNED_SHA="a"*40,
                GITHUB_REPOSITORY="example/repo", GITHUB_OUTPUT=str(root / "github-output"),
                MOCK_KIND=kind, MOCK_SHA=("c" if moved else "a")*40)
            result=subprocess.run(["bash", "-c", script], env=environment, cwd=root, capture_output=True, text=True)
            assert (result.returncode == 0) != moved, (kind, moved, result.stderr)
    (root / "output/release/assets/linux-x64-SOURCEPLAN.json").write_text(json.dumps({"checkoutSha": "c"*40}))
    environment["MOCK_SHA"]="a"*40
    assert subprocess.run(["bash", "-c", script], env=environment, cwd=root, capture_output=True).returncode != 0
print("ok: publication rejects lightweight/annotated tag drift and mixed artifact SHA")


# Exercise the actual Testnet staging/checksum blocks and artifact path selection.
import glob
# Windows hosted runners use Bash >= 4 (mapfile); macOS system Bash is 3.2.
workflow_bash = next((candidate for candidate in (shutil.which("bash"), "/opt/homebrew/bin/bash", "/usr/local/bin/bash")
                      if candidate and Path(candidate).is_file() and
                      subprocess.run([candidate, "-c", '(( BASH_VERSINFO[0] >= 4 ))'], capture_output=True).returncode == 0), None)
assert workflow_bash, "Testnet checksum fixture requires Bash >= 4, as used by the Windows runner"
testnet = (repo / ".github/workflows/testnet-packages.yml").read_text()
def workflow_run(name):
    block = re.search(r"      - name: " + re.escape(name) + r"\n(.*?)(?=      - name: |\Z)", testnet, re.S)[1]
    return "\n".join(line[10:] for line in block.split("        run: |\n", 1)[1].splitlines())

def render(text, platform, asset):
    return text.replace("${{ matrix.platform }}", platform).replace("${{ matrix.asset_name }}", asset)

upload = testnet.split("      - name: Upload testnet package artifacts\n", 1)[1]
paths = upload.split("          path: |\n", 1)[1].split("          if-no-files-found:", 1)[0]
for platform, asset in (("linux-x64", "oasis7-linux-x64.deb"),
                        ("macos-x64", "oasis7-macos-x64.dmg"),
                        ("windows-x64", "oasis7-windows-x64.exe")):
    for missing in (False, True):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            assets = root / "output/testnet-packages/assets"
            assets.mkdir(parents=True)
            sourceplan = platform + "-SOURCEPLAN.json"
            files = [asset, platform + "-BUILDINFO", platform + "-bundle-manifest.json",
                     platform + "-entrypoint-validation.log", "oasis7-" + platform + "-ops-tools.tar.gz"]
            for name in files:
                (assets / name).write_text("fixture\n")
            if not missing:
                (assets / sourceplan).write_text(json.dumps({"checkoutSha": "a" * 40}))
            if platform == "windows-x64":
                # Stub only the unrelated governed-world producer; execute the real move loop.
                tools = root / "tools"
                tools.mkdir()
                stub = tools / "python3"
                stub.write_text("#!/bin/bash\nset -eu\nwhile [[ $# -gt 0 ]]; do if [[ $1 == --out-dir ]]; then closure=$2; break; fi; shift; done\nmkdir -p \"$closure/generated-world\" \"$closure/doc/testing/evidence\"\nfor kind in bundle genesis manifest; do touch \"$closure/public-testnet-governed-bootstrap-$kind-2026-06-06.windows.json\"; done\ntouch \"$closure/public-testnet-governed-bootstrap-bootstrap-peers-2026-06-06.windows.txt\"\n")
                stub.chmod(0o755)
                environment = dict(os.environ, PATH=str(tools) + os.pathsep + os.environ["PATH"])
                staged = subprocess.run([workflow_bash, "-c", workflow_run("Stage Windows governed deployment closure")], cwd=root, env=environment, capture_output=True, text=True)
                if missing:
                    assert staged.returncode != 0, "missing Windows SOURCEPLAN accepted"
                    continue
                assert staged.returncode == 0, staged.stderr
            result = subprocess.run([workflow_bash, "-c", render(workflow_run("Generate checksums"), platform, asset)], cwd=root, capture_output=True, text=True)
            if missing:
                assert result.returncode != 0, "missing " + platform + " SOURCEPLAN accepted"
                continue
            assert result.returncode == 0, result.stderr
            checksum_root = assets / "windows-governed-closure" if platform == "windows-x64" else assets
            sums = (checksum_root / (platform + "-SHA256SUMS")).read_text()
            assert sourceplan in sums, platform + " SOURCEPLAN not checksummed"
            checked = subprocess.run(["shasum", "-a", "256", "-c", platform + "-SHA256SUMS"], cwd=checksum_root, capture_output=True, text=True)
            assert checked.returncode == 0, checked.stderr
            selected = {file.resolve() for pattern in render(paths, platform, asset).splitlines()
                        for file in map(Path, glob.glob(str(root / pattern.strip()), recursive=True)) if file.is_file()}
            assert (checksum_root / sourceplan).resolve() in selected, platform + " SOURCEPLAN not uploaded"
            (checksum_root / sourceplan).write_text("tampered")
            assert subprocess.run(["shasum", "-a", "256", "-c", platform + "-SHA256SUMS"], cwd=checksum_root, capture_output=True).returncode != 0
print("ok: Testnet SOURCEPLAN final upload selection, missing-file rejection and checksum integrity on all native platforms")

# Exercise the exact checksum shell used by each migrated Linux package
# consumer, and compare the manifest bytes with the legacy Perl verifier.
installer = testnet.split("  package-installers:\n", 1)[1]
fixed_installer = "name: Verify the Linux packaging runtime" in installer
if fixed_installer:
    image = "ghcr.io/nil-studio/oasis7/ci-runtime@sha256:3984caa42d82963f93af752bf79e3a07838f2c94279cfbb2deeb08f715cd62c9"
    assert "image: ${{ matrix.os == 'ubuntu-24.04' && '" + image + "' || '' }}" in installer
    assert "options: --user 1001:1001 --init" in installer
    assert "timeout-minutes: 90" in installer
    assert "name: Install pinned Rust toolchain\n        if: runner.os != 'Linux'" in installer
    assert "sudo apt-get" not in installer
    assert "--native-binaries" in installer and "--web-dist" in installer
    assert "volumes:" not in installer and "actions: write" not in installer

for name, body, migrated in (
    ("Testnet", installer, fixed_installer),
):
    if not migrated:
        continue
    block = body.split("      - name: Write BUILDINFO\n", 1)[1].split("      - name:", 1)[0]
    checksum_run = block.split('            cd "${bundle}"\n', 1)[1].rsplit("          fi", 1)[0]
    with tempfile.TemporaryDirectory() as temporary:
        bundle = Path(temporary)
        (bundle / "bin").mkdir()
        payloads = ("BUILDINFO", "bin/launcher with spaces", "bin/runtime")
        for file in payloads:
            (bundle / file).write_text(f"fixture for {file}\n")
        expected = subprocess.check_output(["shasum", "-a", "256", *payloads], cwd=bundle)
        subprocess.run([workflow_bash, "-e", "-o", "pipefail", "-c", checksum_run], cwd=bundle, check=True)
        assert (bundle / "SHA256SUMS").read_bytes() == expected
        subprocess.run(["shasum", "-a", "256", "-c", "SHA256SUMS"], cwd=bundle, check=True,
                       capture_output=True)
        (bundle / "bin/runtime").write_text("tampered\n")
        assert subprocess.run(["sha256sum", "-c", "SHA256SUMS"], cwd=bundle,
                              capture_output=True).returncode != 0
    print(f"ok: {name} Linux checksum shell preserves bytes and rejects tampered payload")


soak_selector = repo / "scripts/package-release-soak-image.py"
if soak_selector.is_file():
    with tempfile.TemporaryDirectory() as directory:
        checkout = Path(directory)
        def soak_git(*args):
            return subprocess.check_output(["git", *args], cwd=checkout, text=True).strip()

        def commit_fixture():
            soak_git("add", "rust-toolchain.toml", "scripts")
            soak_git("-c", "user.name=Fixture", "-c", "user.email=test@example.test",
                     "-c", "commit.gpgsign=false", "commit", "-qm", "source")
            return soak_git("rev-parse", "HEAD")

        soak_git("init", "-q")
        (checkout / "scripts").mkdir()
        toolchain = checkout / "rust-toolchain.toml"
        toolchain.write_bytes((repo / toolchain.name).read_bytes())
        for name in ("release-gate.sh", "p2p-longrun-soak.sh", "s10-five-node-game-soak.sh"):
            path = checkout / "scripts" / name
            path.write_text("#!/usr/bin/env bash\n")
            path.chmod(0o755)
        modern = commit_fixture()
        toolchain.write_text(toolchain.read_text().replace("1.96.0", "1.92.0"))
        historical = commit_fixture()
        output = checkout / "github-output"
        env = dict(os.environ, GITHUB_REPOSITORY="nil-studio/oasis7", GITHUB_JOB="plan",
                   GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_REF="refs/heads/main",
                   GITHUB_WORKFLOW_REF="nil-studio/oasis7/.github/workflows/release-packages.yml@refs/heads/main",
                   GITHUB_SHA=historical, GITHUB_WORKFLOW_SHA=historical, GITHUB_OUTPUT=str(output))

        def soak_result(source, expected, **overrides):
            output.write_text("")
            subprocess.run([sys.executable, str(soak_selector), source], cwd=checkout,
                           env=env | overrides, check=True)
            assert output.read_text() == f"compatible={expected}\n", (source, overrides)

        soak_result(modern, "true")
        soak_result(historical, "false")
        soak_result(modern, "false", GITHUB_REF="refs/heads/codex/untrusted")
        soak_result(modern, "false", GITHUB_REPOSITORY="fork/oasis7")
        soak_result(modern, "false", GITHUB_WORKFLOW_SHA=modern)
        soak_result("not-a-sha", "false")
        ref = "refs/tags/v2.0.0"
        tagged = dict(
            GITHUB_REF=ref, GITHUB_EVENT_NAME="push", GITHUB_SHA=modern, GITHUB_WORKFLOW_SHA=modern,
            GITHUB_WORKFLOW_REF=f"nil-studio/oasis7/.github/workflows/release-packages.yml@{ref}")
        soak_result(modern, "true", **tagged)
        soak_result(historical, "false", **tagged)
        (checkout / "scripts/s10-five-node-game-soak.sh").chmod(0o644)
        toolchain.write_bytes((repo / toolchain.name).read_bytes())
        missing_executable = commit_fixture()
        soak_result(missing_executable, "false")
    print("ok: soak image selects the verified Git object and rejects unsafe or incompatible sources")

# The publisher only consumes already-qualified assets. Its image must not
# change source qualification or the final write action/asset selection.
import re

def validate_release_publisher(text):
    job = re.split(r'\n  [a-z][a-z0-9_-]+:\n', text.split('  publish-release:\n', 1)[1], 1)[0]
    header, steps = job.split('    steps:\n', 1)
    assert 'needs: [plan, package-native]\n' in header
    assert ("if: >-\n      always() && !cancelled() && needs.plan.result == 'success' &&\n"
            "      needs.package-native.result == 'success' &&\n"
            "      needs.plan.outputs.readOnly != 'true' && !inputs.canonical_only_web\n") in header
    assert '    cache-mode: none\n' in header and '    timeout-minutes: 10\n' in header
    assert '    runs-on: ubuntu-24.04\n' in header and '    env:' not in header
    image = '    container:' in header
    if image:
        assert ('    permissions:\n      contents: write\n      packages: read\n') in header
        assert header.split('    container:\n',1)[1] == (
            '      image: ghcr.io/nil-studio/oasis7/ci-api-runtime@sha256:ba7c763f7b634b672c6dccef1384bce4daf7abd44a65d613696a748891e3c0ed\n'
            '      credentials:\n        username: ${{ github.actor }}\n        password: ${{ github.token }}\n'
            '      options: --user 1001:1001 --init\n'
            '    defaults:\n      run:\n        shell: bash\n')
        preflight, steps = steps.split('      - name: Download packaged assets\n',1)
        assert preflight.startswith('      - name: Verify the preinstalled publisher tools\n')
        for command in ('test "$(id -u):$(id -g)" = 1001:1001',
                        'test "$(command -v gh)" = /usr/local/bin/gh',
                        "gh --version | grep -E '^gh version 2[.]105[.]0( |$)'",
                        '/usr/local/bin/node -e', 'jq -ne', "sha256sum --version | grep -F 'sha256sum (GNU coreutils)'"):
            assert command in preflight
        assert 'if:' not in preflight and 'continue-on-error:' not in preflight
        steps = '      - name: Download packaged assets\n' + steps
    else:
        assert '    permissions:\n      contents: write\n' in header
        assert '      packages:' not in header
    assert 'id-token:' not in header and 'actions: write' not in header
    assert re.findall(r'^      - name: (.+)$', steps, re.M) == [
        'Download packaged assets', 'Download viewer web delivery', 'Generate checksums',
        'Verify release tag still matches plan', 'Publish GitHub release']
    assert 'uses: actions/checkout@' not in steps
    assert re.findall(r'^        uses: (.+)$', steps, re.M) == [
        'actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333 # v8.0.2',
        'actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333 # v8.0.2',
        'softprops/action-gh-release@8a0cd651e5b2365bd640854a3fa5dfc70e4875f3 # v3']
    assert 'pattern: release-asset-*\n          path: output/release/assets\n          merge-multiple: true' in steps
    assert 'name: release-viewer-web-delivery\n          path: output/release/assets' in steps
    assert 'test "$kind" = commit' in steps and 'test "$object" = "$PLANNED_SHA"' in steps
    assert "'.checkoutSha == $sha'" in steps
    assert 'grep -Fqx "commit=$PLANNED_SHA"' in steps
    assert 'while [[ "$kind" == tag ]]; do' in steps
    assert 'tag_name: ${{ steps.tag.outputs.value }}' in steps
    assert 'generate_release_notes: true' in steps
    assert 'continue-on-error:' not in steps
    files = steps.split('          files: |\n',1)[1].rstrip('\n')
    assert files.splitlines() == ['            output/release/assets/' + name for name in (
        '*-SOURCEPLAN.json', '*-BUILDINFO', 'oasis7-linux-x64.deb', 'oasis7-macos-x64.dmg',
        'oasis7-windows-x64.exe', 'oasis7-linux-x64-ops-tools.tar.gz', 'oasis7-macos-x64-ops-tools.tar.gz',
        'oasis7-windows-x64-ops-tools.tar.gz', 'oasis7-viewer-web-delivery.tar.gz', 'oasis7-checksums.txt')]

publisher_text = (Path(__file__).resolve().parents[2] / '.github/workflows/release-packages.yml').read_text()
validate_release_publisher(publisher_text)
if '    container:' in publisher_text.split('  publish-release:\n',1)[1]:
    for broken in (
            publisher_text.replace('ci-api-runtime@sha256:', 'ci-runtime@sha256:'),
            publisher_text.replace('--user 1001:1001 --init', '--user 0:0 --privileged'),
            publisher_text.replace('      packages: read', '      packages: write'),
            publisher_text.replace('      contents: write', '      contents: read'),
            publisher_text.replace('timeout-minutes: 10', 'timeout-minutes: 11'),
            publisher_text.replace("needs.plan.outputs.readOnly != 'true' && !inputs.canonical_only_web",
                                   "needs.plan.outputs.readOnly != 'true'"),
            publisher_text.replace('test "$object" = "$PLANNED_SHA"', ':'),
            publisher_text.replace('pattern: release-asset-*', 'pattern: *'),
            publisher_text.replace('            output/release/assets/oasis7-checksums.txt\n', '')):
        try: validate_release_publisher(broken)
        except AssertionError: pass
        else: raise AssertionError('publisher source/image/permission/asset drift accepted')
print('ok: publisher fixed API tools preserve original source, checksum and final release boundary')


# Release and Mainnet read one trusted platform inventory, not two drifting
# YAML matrices. Verify the exact historic OS/target/asset tuples and both
# workflow consumers as well as failure on unsupported profile values.
platform_matrix_script = repo / "scripts/package-platform-matrix.py"
expected_matrix = {"include": [
    {"os": "ubuntu-24.04", "platform": "linux-x64",
     "asset_name": "oasis7-linux-x64.deb", "target_triple": "native"},
    {"os": "macos-14", "platform": "macos-x64",
     "asset_name": "oasis7-macos-x64.dmg", "target_triple": "x86_64-apple-darwin"},
    {"os": "windows-2022", "platform": "windows-x64",
     "asset_name": "oasis7-windows-x64.exe", "target_triple": "native"},
]}
for profile in ("release", "mainnet"):
    proc = subprocess.run([sys.executable, str(platform_matrix_script), "--profile", profile],
                          capture_output=True, text=True, check=True)
    assert json.loads(proc.stdout) == expected_matrix, (profile, proc.stdout)
    with tempfile.TemporaryDirectory() as output_dir:
        output = Path(output_dir) / "github-output"
        subprocess.run([sys.executable, str(platform_matrix_script), "--profile", profile,
                        "--github-output", str(output)], check=True)
        lines = output.read_text().splitlines()
        assert len(lines) == 1 and lines[0].startswith("matrix="), lines
        assert json.loads(lines[0].split("=", 1)[1]) == expected_matrix
for invalid in ("", "testnet", "mainnet;touch bad", "publish"):
    assert subprocess.run([sys.executable, str(platform_matrix_script), "--profile", invalid],
                          capture_output=True).returncode != 0
release_workflow = (repo / ".github/workflows/release-packages.yml").read_text()
assert "python3 scripts/package-platform-matrix.py --profile release --github-output" in release_workflow
assert "matrix: ${{ fromJSON(needs.plan.outputs.matrix) }}" in release_workflow
assert "matrix: ${{ steps.platforms.outputs.matrix }}" in release_workflow
print("ok: shared Release/Mainnet platform matrix preserves exact native artifacts")


# Testnet's four original matrix scopes share the same helper but must not
# expand the release/mainnet platform set or weaken source eligibility.
testnet_workflow = (repo / ".github/workflows/testnet-packages.yml").read_text()
assert 'scripts/package-platform-matrix.py --profile testnet --scope "$INPUT_SCOPE" --github-output "$GITHUB_OUTPUT"' in testnet_workflow
expected_scopes = {
    "linux_only": [expected_matrix["include"][0]],
    "linux_macos_x64": expected_matrix["include"][:2],
    "linux_macos_arm64": [
        expected_matrix["include"][0],
        {"os": "macos-14", "platform": "macos-arm64",
         "asset_name": "oasis7-macos-arm64.dmg", "target_triple": "aarch64-apple-darwin"},
    ],
    "all_existing": expected_matrix["include"],
}
for scope, expected in expected_scopes.items():
    cli = [sys.executable, str(platform_matrix_script), "--profile", "testnet", "--scope", scope]
    proc = subprocess.run(cli, capture_output=True, text=True, check=True)
    assert json.loads(proc.stdout) == {"include": expected}, (scope, proc.stdout)
    with tempfile.TemporaryDirectory() as output_dir:
        output = Path(output_dir) / "output"
        subprocess.run(cli + ["--github-output", str(output)], check=True)
        assert json.loads(output.read_text().split("=", 1)[1]) == {"include": expected}
for invalid in ("", "unknown", "linux_macos_arm64; echo wrong"):
    result = subprocess.run([sys.executable, str(platform_matrix_script), "--profile", "testnet",
                             "--scope", invalid], capture_output=True)
    assert result.returncode != 0
for profile in ("release", "mainnet"):
    result = subprocess.run([sys.executable, str(platform_matrix_script), "--profile", profile,
                             "--scope", "linux_only"], capture_output=True)
    assert result.returncode != 0
assert "matrix: ${{ steps.plan.outputs.matrix }}" in testnet_workflow
assert "matrix: ${{ fromJSON(needs.plan.outputs.matrix) }}" in testnet_workflow
print("ok: Testnet scoped matrices share trusted native platform inventory")


# C3c: verify the *actual* Release/Mainnet soak gate command boundary.
# A stub release-gate.sh observes exact arguments, separate from production
# execution. Invalid profiles must fail before any gate invocation.
soak_helper = repo / "scripts/package-release-soak-gate.sh"
release_yaml = (repo / ".github/workflows/release-packages.yml").read_text()
for profile, workflow in (("release", release_yaml),):
    expected_line = "run: bash ./scripts/package-release-soak-gate.sh " + profile
    assert workflow.count(expected_line) == 1, (profile, "missing shared soak gate caller")
    soak_job = workflow.split("  release_gate_soak:\n", 1)[1].split("  release_gate:\n", 1)[0]
    assert expected_line in soak_job and "./scripts/release-gate.sh" not in soak_job
with tempfile.TemporaryDirectory() as temporary:
    fixture_root = Path(temporary)
    (fixture_root / "scripts").mkdir()
    subprocess.run(["cp", str(soak_helper), str(fixture_root / "scripts/package-release-soak-gate.sh")], check=True)
    stub = fixture_root / "scripts/release-gate.sh"
    stub.write_text("#!/usr/bin/env bash\nset -euo pipefail\nprintf '%s\\0' \"$@\" > \"$SOAK_ARGS_LOG\"\nexit \"${SOAK_EXIT:-0}\"\n")
    stub.chmod(0o755)
    output = fixture_root / "argv"
    env = dict(os.environ, SOAK_ARGS_LOG=str(output))
    for profile in ("release", "mainnet"):
        proc = subprocess.run(["bash", str(fixture_root / "scripts/package-release-soak-gate.sh"), profile],
                              cwd=fixture_root, env=env, capture_output=True, text=True)
        assert proc.returncode == 0, (profile, proc.stderr)
        observed = [part.decode() for part in output.read_bytes().split(bytes([0])) if part]
        assert observed == [
            "--out-dir", ".tmp/release_gate_soak",
            "--skip-ci-full", "--skip-ci-full-reason", profile + "-workflow-runtime-shard-runs-ci-full",
            "--skip-sync", "--skip-sync-reason", profile + "-workflow-sync-shards-run-wasm-sync",
            "--skip-web-strict", "--skip-web-strict-reason", profile + "-workflow-web-shard-runs-web-strict",
        ], (profile, observed)
        output.unlink()
    for invalid in ([], ["unknown"], ["release", "--skip-s9"], ["mainnet; touch marker"]):
        proc = subprocess.run(["bash", str(fixture_root / "scripts/package-release-soak-gate.sh"), *invalid],
                              cwd=fixture_root, env=env, capture_output=True, text=True)
        assert proc.returncode != 0 and not output.exists(), (invalid, proc.stderr)
    proc = subprocess.run(["bash", str(fixture_root / "scripts/package-release-soak-gate.sh"), "release"],
                          cwd=fixture_root, env=dict(env, SOAK_EXIT="37"), capture_output=True)
    assert proc.returncode == 37 and output.exists(), "shared soak gate must propagate the real failure"
print("ok: strict soak release gate exact argv is shared without widening profile permissions")


# C3d: preserve Release/Mainnet strict Web gate exact argv and xvfb ownership.
web_gate_helper = repo / "scripts/package-release-web-gate.sh"
for profile, workflow in (("release", release_workflow),):
    expected_call = "run: xvfb-run -a bash ./scripts/package-release-web-gate.sh " + profile
    web_job = workflow.split("  release_gate_web:\n", 1)[1].split("  release_gate_soak:\n", 1)[0]
    assert web_job.count(expected_call) == 1, (profile, "missing xvfb shared Web gate invocation")
    assert "./scripts/release-gate.sh" not in web_job, (profile, "Web gate duplicated in YAML")
    assert "Upload web gate summary" in web_job
with tempfile.TemporaryDirectory() as temporary:
    fixture_root = Path(temporary)
    (fixture_root / "scripts").mkdir()
    subprocess.run(["cp", str(web_gate_helper), str(fixture_root / "scripts/package-release-web-gate.sh")], check=True)
    stub = fixture_root / "scripts/release-gate.sh"
    stub.write_text("#!/usr/bin/env bash\nset -euo pipefail\nprintf '%s\\0' \"$@\" > \"$WEB_GATE_ARGS_LOG\"\nexit \"$WEB_GATE_EXIT\"\n")
    stub.chmod(0o755)
    output = fixture_root / "argv"
    env = dict(os.environ, WEB_GATE_ARGS_LOG=str(output), WEB_GATE_EXIT="0")
    for profile in ("release", "mainnet"):
        proc = subprocess.run(["bash", str(fixture_root / "scripts/package-release-web-gate.sh"), profile],
                              cwd=fixture_root, env=env, capture_output=True, text=True)
        assert proc.returncode == 0, (profile, proc.stderr)
        observed = [part.decode() for part in output.read_bytes().split(bytes([0])) if part]
        assert observed == [
            "--out-dir", ".tmp/release_gate_web",
            "--skip-ci-full", "--skip-ci-full-reason", profile + "-workflow-runtime-shard-runs-ci-full",
            "--skip-sync", "--skip-sync-reason", profile + "-workflow-sync-shards-run-wasm-sync",
            "--skip-s9", "--skip-s9-reason", profile + "-workflow-soak-shard-runs-s9",
            "--skip-s10", "--skip-s10-reason", profile + "-workflow-soak-shard-runs-s10",
            "--web-headed",
        ], (profile, observed)
        output.unlink()
    for invalid in ([], ["unknown"], ["release", "--skip-sync"], ["mainnet; touch marker"]):
        proc = subprocess.run(["bash", str(fixture_root / "scripts/package-release-web-gate.sh"), *invalid],
                              cwd=fixture_root, env=env, capture_output=True, text=True)
        assert proc.returncode != 0 and not output.exists(), (invalid, proc.stderr)
    proc = subprocess.run(["bash", str(fixture_root / "scripts/package-release-web-gate.sh"), "mainnet"],
                          cwd=fixture_root, env=dict(env, WEB_GATE_EXIT="37"), capture_output=True)
    assert proc.returncode == 37 and output.exists(), "Web gate must preserve real failure"
print("ok: strict Release/Mainnet Web gate shares argv and retains xvfb job boundary")


# C3e real workflow-caller and executable failure-contract tests.
aggregate_helper = repo / "scripts/package-release-gate-aggregate.sh"
for profile, yaml in (("release", release_workflow),):
    gate = yaml.split("  release_gate:\n", 1)[1].split("  build-web-dist:\n", 1)[0]
    assert gate.count("run: bash ./scripts/package-release-gate-aggregate.sh") == 1, profile
    assert gate.count("Check out executing workflow's strict gate aggregator") == 1, profile
    assert "ref: ${{ github.workflow_sha }}" in gate
    assert "persist-credentials: false" in gate
    assert "sparse-checkout: scripts/package-release-gate-aggregate.sh" in gate
    assert "sparse-checkout-cone-mode: false" in gate
    assert gate.index("Check out executing workflow's strict gate aggregator") < gate.index("Assert all release gates passed")
    for required in ("    if: always()\n", "    cache-mode: none\n",
                     "      contents: read\n      packages: read\n",
                     "RUNTIME_SYNC_PURPOSE:", "RUNTIME_SYNC_MODULE_COUNT:",
                     "RUNTIME_SYNC_LEGACY_INTEGRITY:", "RUNTIME_SYNC_RELEASE_IDENTITY_GENERATED:"):
        assert required in gate, (profile, required)
    for name in ("release_gate_runtime_core", "release_gate_runtime_support", "release_gate_runtime_sync",
                 "release_gate_web", "release_gate_soak"):
        assert "      - " + name + "\n" in gate, (profile, name)
    assert "one or more release sub-gates failed" not in gate
with tempfile.TemporaryDirectory() as temporary:
    program = Path(temporary) / "aggregate.sh"
    program.write_bytes(aggregate_helper.read_bytes())
    clean = dict(os.environ, RUNTIME_SYNC_PURPOSE="current-source-freshness",
        RUNTIME_SYNC_MODULE_COUNT="37", RUNTIME_SYNC_LEGACY_INTEGRITY="true",
        RUNTIME_SYNC_RELEASE_IDENTITY_GENERATED="false", RUNTIME_CORE_RESULT="success",
        RUNTIME_SUPPORT_RESULT="success", RUNTIME_SYNC_RESULT="success",
        WEB_RESULT="success", SOAK_RESULT="success")
    def run_aggregate(env, *args):
        return subprocess.run(["bash", str(program), *args], env=env, capture_output=True, text=True)
    good = run_aggregate(clean)
    assert good.returncode == 0, good.stderr
    assert good.stdout.splitlines() == [
        "runtime_core: success", "runtime_support: success",
        "runtime_sync: success", "web: success", "soak: success"
    ], good.stdout
    assert run_aggregate(clean, "--skip-soak").returncode != 0
    for key, value in (
        ("RUNTIME_SYNC_PURPOSE", "bad"),
        ("RUNTIME_SYNC_MODULE_COUNT", "36"),
        ("RUNTIME_SYNC_LEGACY_INTEGRITY", "false"),
        ("RUNTIME_SYNC_RELEASE_IDENTITY_GENERATED", "true"),
        ("RUNTIME_CORE_RESULT", "failure"),
        ("RUNTIME_SUPPORT_RESULT", "skipped"),
        ("RUNTIME_SYNC_RESULT", "cancelled"),
        ("WEB_RESULT", "failure"),
        ("SOAK_RESULT", "neutral"),
    ):
        assert run_aggregate(clean | {key: value}).returncode != 0, (key, value)
    for key in ("RUNTIME_SYNC_PURPOSE", "RUNTIME_SYNC_MODULE_COUNT",
                "RUNTIME_SYNC_LEGACY_INTEGRITY", "RUNTIME_SYNC_RELEASE_IDENTITY_GENERATED",
                "RUNTIME_CORE_RESULT", "RUNTIME_SUPPORT_RESULT", "RUNTIME_SYNC_RESULT",
                "WEB_RESULT", "SOAK_RESULT"):
        bad_env = dict(clean)
        del bad_env[key]
        assert run_aggregate(bad_env).returncode != 0, key
print("ok: strict Release/Mainnet gate aggregation preserves all gate results and sync proofs")

with tempfile.TemporaryDirectory() as temporary:
    root = Path(temporary)
    def git(*args): return subprocess.check_output(["git", *args], cwd=root, text=True).strip()
    git("init", "-q")
    (root / "a").write_text("fixture")
    git("add", ".")
    git("-c", "user.name=Test", "-c", "user.email=test@example.test", "commit", "-qm", "fixture")
    sha = git("rev-parse", "HEAD")
    git("update-ref", "refs/remotes/origin/main", sha)
    git("tag", "v1.2.3")
    mode_env = dict(os.environ, REQUESTED_REF="v1.2.3", GITHUB_SHA=sha,
                    GITHUB_WORKFLOW_SHA=sha, GITHUB_REPOSITORY="nil-studio/oasis7",
                    GITHUB_EVENT_NAME="workflow_dispatch")
    readonly_output = root / "readonly-output"
    subprocess.run([sys.executable, str(repo / "scripts/package-source-plan.py"),
                    "--release", "--mode", "mainnet-readonly"],
                   cwd=root, env=mode_env | {"GITHUB_OUTPUT": str(readonly_output)}, check=True)
    readonly_values = dict(line.split("=", 1) for line in readonly_output.read_text().splitlines())
    assert readonly_values["packageMode"] == "mainnet-readonly"
    assert readonly_values["readOnly"] == "true"
    assert json.loads(readonly_values["sourcePlan"])["packageMode"] == "mainnet-readonly"
    assert json.loads(readonly_values["sourcePlan"])["readOnly"] is True
    push_readonly = subprocess.run(
        [sys.executable, str(repo / "scripts/package-source-plan.py"),
         "--release", "--mode", "mainnet-readonly"],
        cwd=root, env=mode_env | {"GITHUB_EVENT_NAME": "push", "GITHUB_OUTPUT": str(root / "push-out")},
        capture_output=True, text=True,
    )
    assert push_readonly.returncode != 0, "push must reject mainnet-readonly mode"
    bad_mode = subprocess.run(
        [sys.executable, str(repo / "scripts/package-source-plan.py"),
         "--release", "--mode", "invalid"],
        cwd=root, env=mode_env | {"GITHUB_OUTPUT": str(root / "bad-out")},
        capture_output=True, text=True,
    )
    assert bad_mode.returncode != 0, "unknown package mode must fail closed"
    release_text = (repo / ".github/workflows/release-packages.yml").read_text()
    # Canonical-only must reach BOTH Web and native artifact consumers,
    # while publisher, index and cache writers remain independently blocked.
    def verify_canonical_native_stage(workflow):
        dispatch = workflow.split("  workflow_dispatch:\n", 1)[1].split("\npermissions:", 1)[0]
        assert ("      canonical_only_web:\n"
                "        description: Stage canonical-only Web and native installers (no public release or index)\n"
                "        type: boolean\n"
                "        default: false\n") in dispatch
        def job(name):
            match = re.search(r"^  " + re.escape(name) +
                              r":\n(.*?)(?=^  [\w-]+:\n|\Z)", workflow, re.M | re.S)
            assert match, name
            return match[1]
        web = job("build-web-dist")
        assert "needs: [plan, release_gate, cache-bootstrap-maintenance]" in web
        assert "needs.release_gate.result == 'success'" in web
        assert "stage_trusted_web_builder: true" in web
        assert "web_builder_profile: release" in web
        assert "canonical_only_web: ${{ inputs.canonical_only_web }}" in web
        assert "web_dist_artifact_name: release-web-dists" in web
        assert "web_delivery_artifact_name: release-viewer-web-delivery" in web
        for name in ("cache-bootstrap-maintenance", "cache-maintenance",
                     "publish-release", "package-index"):
            candidate = job(name)
            predicate = re.search(r"^    if: >-\n(.*?)(?=^    \S)", candidate, re.M | re.S)
            assert predicate and "!inputs.canonical_only_web" in predicate[1], name
        native = job("package-native")
        native_predicate = re.search(r"^    if: >-\n(.*?)(?=^    \S)", native, re.M | re.S)
        assert native_predicate and "!inputs.canonical_only_web" not in native_predicate[1]
        assert "needs.build-web-dist.result == 'success'" in native_predicate[1]
        assert "canonical_only_web: ${{ inputs.canonical_only_web }}" in native
        reusable = (repo / ".github/workflows/_reusable-package-native.yml").read_text()
        assert "      canonical_only_web:\n        required: false\n        type: boolean\n        default: false" in reusable
        prepare = (repo / "scripts/release-prepare-bundle.sh").read_text()
        for content, token in ((reusable, "release-prepare-bundle.sh"),
                               (reusable, "package-native-installer.sh"),
                               (prepare, "build-game-launcher-bundle.sh")):
            assert token in content and "--canonical-only" in content
        assert reusable.count('if [[ "${{ inputs.canonical_only_web }}" == true ]]; then') >= 3
        assert reusable.count('"${canonical_args[@]}"') >= 3
        assert "WEB_MODE_ARGS=()" in prepare
        assert 'if [[ "$CANONICAL_ONLY" == 1 ]]' in prepare
        assert '"${WEB_MODE_ARGS[@]}"' in prepare
        assert subprocess.run(["bash", "-n", str(repo / "scripts/release-prepare-bundle.sh")]).returncode == 0
        assert "contents: write" in job("publish-release")
        assert "needs.plan.outputs.readOnly == 'true'" in job("package-index")
    verify_canonical_native_stage(release_text)
    for previous, changed in (
        ("        default: false\n\npermissions:", "        default: true\n\npermissions:"),
        ("canonical_only_web: ${{ inputs.canonical_only_web }}", "canonical_only_web: true"),
        ("needs.release_gate.result == 'success'", "true"),
        ("!inputs.canonical_only_web", "true"),
    ):
        assert previous in release_text, previous
        try:
            verify_canonical_native_stage(release_text.replace(previous, changed, 1))
        except AssertionError:
            pass
        else:
            raise AssertionError("Release Web-only artifact guard drift not rejected: " + previous)
    assert "- mainnet-readonly" in release_text
    assert "mode: ${{ steps.source.outputs.packageMode }}" in release_text
    assert "readOnly: ${{ steps.source.outputs.readOnly }}" in release_text
    index_job = re.search(r"(?ms)^  package-index:\n.*", release_text)[0]
    assert "contents: read" in index_job and "contents: write" not in index_job
    assert "needs.plan.outputs.readOnly == 'true'" in index_job
    assert "name: mainnet-package-index-${{ needs.plan.outputs.version }}" in index_job
    native_job = re.search(r"(?ms)^  package-native:\n.*?(?=^  [a-z][a-z0-9_-]+:\n|\Z)", release_text)[0]
    if "uses: ./.github/workflows/_reusable-package-native.yml" in native_job:
        native_job = (repo / ".github/workflows/_reusable-package-native.yml").read_text()
    assert "./scripts/validate-release-platform-entrypoints.sh" in native_job
    assert "-entrypoint-validation.log" in native_job
    assert ".oasis7-bundle-manifest.json" in native_job
    assert "-bundle-manifest.json" in native_job
    assert native_job.index("name: Validate bundle entrypoints") < native_job.index("name: Generate mainnet checksums")
    assert native_job.index("name: Stage bundle manifest") < native_job.index("name: Generate mainnet checksums")
    assert native_job.index("name: Generate mainnet checksums") < native_job.index("name: Stage mainnet upload directory")
print("ok: release-packages.yml supports explicit mainnet-readonly mode without expanding permissions")


# C3f: immutable workflow tool staging and real shared Web dist command behavior.
web_dist_helper = repo / "scripts/package-build-web-dists.sh"
reusable_web_workflow = (repo / ".github/workflows/_reusable-package-web-dist.yml").read_text()
reusable_job = reusable_web_workflow.split("  build-web-dist:\n", 1)[1]
trusted_stage = reusable_job.split("      - name: Build web dists from trusted builder\n", 1)[1].split(
    "      - name: Upload web dist artifacts\n", 1)[0]
def validate_trusted_stage(stage):
    assert "if: inputs.mode == 'package-delivery' && inputs.stage_trusted_web_builder" in stage
    assert "web_mode_args=()\n" in stage
    assert 'if [[ "${{ inputs.canonical_only_web }}" == true ]]; then\n' in stage
    assert 'web_mode_args+=(--canonical-only)\n' in stage
    assert 'bash "$RUNNER_TEMP/oasis7-package-build-web-dists.sh" "${{ inputs.web_builder_profile }}" "${web_mode_args[@]}"' in stage
validate_trusted_stage(trusted_stage)
for expected, bad in (
    ('if [[ "${{ inputs.canonical_only_web }}" == true ]]; then', "if true; then"),
    ("web_mode_args+=(--canonical-only)", ":"),
    ('"${web_mode_args[@]}"', ""),
):
    assert expected in trusted_stage
    try:
        validate_trusted_stage(trusted_stage.replace(expected, bad, 1))
    except AssertionError:
        pass
    else:
        raise AssertionError("trusted canonical-only Web mode bypass: " + expected)
for profile, yaml in (("release", release_workflow),):
    job = yaml.split("  build-web-dist:\n", 1)[1].split("  package-native:\n", 1)[0]
    if "uses: ./.github/workflows/_reusable-package-web-dist.yml" in job:
        assert "stage_trusted_web_builder: true" in job
        assert f"web_builder_profile: {profile}" in job
        assert f"web_dist_artifact_name: {profile}-web-dists" in job
        assert f"web_delivery_artifact_name: {profile}-viewer-web-delivery" in job
        assert "checkout_sha: ${{ needs.plan.outputs.checkoutSha }}" in job
        job = reusable_web_workflow.split("  build-web-dist:\n", 1)[1]
        assert job.index("Stage the executing workflow\'s Web dist builder") < job.index("ref: ${{ inputs.checkout_sha }}")
    else:
        assert job.count('run: bash "$RUNNER_TEMP/oasis7-package-build-web-dists.sh" ' + profile) == 1
        assert "ref: ${{ needs.plan.outputs.checkoutSha }}" in job
        assert "name: " + profile + "-web-dists" in job
        assert "name: " + profile + "-viewer-web-delivery" in job
        assert job.index("Stage the executing workflow\'s Web dist builder") < job.index("ref: ${{ needs.plan.outputs.checkoutSha }}")
    assert job.count("Stage the executing workflow\'s Web dist builder") == 1
    assert 'WORKFLOW_TOOLS_SHA: ${{ github.workflow_sha }}' in job
    assert 'test "$(git rev-parse HEAD)" = "$WORKFLOW_TOOLS_SHA"' in job
    assert 'git show HEAD:scripts/package-build-web-dists.sh > "$helper"' in job
    assert "persist-credentials: false" in job
with tempfile.TemporaryDirectory() as temp:
    work = Path(temp)
    (work / "scripts").mkdir()
    helper = work / "trusted-web-builder.sh"
    helper.write_bytes(web_dist_helper.read_bytes())
    calls = work / "calls"
    for name in ("build-viewer-software-safe", "copy-viewer-web-dist", "package-viewer-web-delivery"):
        stub = work / "scripts" / (name + ".sh")
        stub.write_text('#!/usr/bin/env bash\nset -euo pipefail\nprintf "%s\\0" "$0" "$@" >> "$WEB_BUILDER_CALLS"\nif [[ "$WEB_BUILDER_FAIL" == "${0##*/}" ]]; then exit 37; fi\n')
        stub.chmod(0o755)
    env = dict(os.environ, WEB_BUILDER_CALLS=str(calls), WEB_BUILDER_FAIL="")
    for profile, outdir in (("release", "output/release"), ("mainnet", "output/mainnet-packages")):
        calls.write_bytes(b"")
        result = subprocess.run(["bash", str(helper), profile], cwd=work, env=env, capture_output=True, text=True)
        assert result.returncode == 0, (profile, result.stderr)
        assert (work / outdir / "web-dist").is_dir() and (work / outdir / "viewer-optional-payload").is_dir()
        args = calls.read_bytes().decode().split("\0")
        assert [v for v in args if v.startswith("./scripts/")] == [
            "./scripts/build-viewer-software-safe.sh", "./scripts/copy-viewer-web-dist.sh",
            "./scripts/package-viewer-web-delivery.sh"], (profile, args)
        assert "--web-dist" in args and outdir + "/web-dist" in args
        assert "--out-file" in args and outdir + "/oasis7-viewer-web-delivery.tar.gz" in args
    # Exercise the actual trusted helper in opt-in mode for both packaging profiles.
    for profile in ("release", "mainnet"):
        calls.write_bytes(b"")
        result = subprocess.run(
            ["bash", str(helper), profile, "--canonical-only"],
            cwd=work, env=env, capture_output=True, text=True,
        )
        assert result.returncode == 0, (profile, result.stderr)
        args = calls.read_bytes().decode().split("\0")
        assert args.count("--canonical-only") == 3, (profile, args)
        assert [v for v in args if v.startswith("./scripts/")] == [
            "./scripts/build-viewer-software-safe.sh",
            "./scripts/copy-viewer-web-dist.sh",
            "./scripts/package-viewer-web-delivery.sh",
        ], (profile, args)
    for invalid in ([], ["testnet"], ["release", "--unexpected"], ["mainnet; touch injected"]):
        calls.write_bytes(b"")
        result = subprocess.run(["bash", str(helper), *invalid], cwd=work, env=env, capture_output=True)
        assert result.returncode != 0 and calls.read_bytes() == b"", (invalid, result.stderr)
    for failing in ("build-viewer-software-safe.sh", "copy-viewer-web-dist.sh", "package-viewer-web-delivery.sh"):
        result = subprocess.run(["bash", str(helper), "mainnet"], cwd=work,
                                env=dict(env, WEB_BUILDER_FAIL=failing), capture_output=True)
        assert result.returncode == 37, (failing, result.stderr)
print("ok: trusted Release/Mainnet Web dist shared builder preserves output identities")
