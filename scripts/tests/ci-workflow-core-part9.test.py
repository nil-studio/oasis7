#!/usr/bin/env python3
"""Self-contained core workflow candidate full, browser/codegen/security, bindgen cache, and auxiliary workflow contract tests (part 9)."""
import os
from pathlib import Path
import re
import subprocess
import tempfile
import sys
import unittest

ROOT = Path(__file__).resolve().parents[2]
RAW_WORKFLOW = (ROOT / '.github/workflows/rust.yml').read_text()


def workflow_jobs(workflow):
    jobs = dict(re.findall(r'^  ([a-z][a-z0-9_-]*):\n(.*?)(?=^  [a-z][a-z0-9_-]*:|\Z)',
                          workflow.split('\njobs:\n', 1)[1], re.M | re.S))
    anchors = {}
    for job in jobs.values():
        match = re.search(r'^    steps: &([a-z0-9-]+)\n(.*)', job, re.M | re.S)
        if match:
            assert match[1] not in anchors, 'duplicate step sequence anchor'
            anchors[match[1]] = match[2]
    jobs = {name: re.sub(r'^    steps: &[a-z0-9-]+\n', '    steps:\n',
                        re.sub(r'^    steps: \*([a-z0-9-]+)\n',
                               lambda match: '    steps:\n' + anchors[match[1]], job, flags=re.M), flags=re.M)
            for name, job in jobs.items()}
    # Resolve individual step aliases as well as complete step sequences. Keep
    # the old observation alias opaque: contracts inspect that step separately.
    definitions = re.findall(
        r'^      - &([a-z0-9-]+)\n(.*?)(?=^      - |^\S|^  [a-z]|\Z)',
        workflow, re.M | re.S)
    step_anchors = dict(definitions)
    assert len(step_anchors) == len(definitions), 'duplicate step anchor'
    assert not set(step_anchors).intersection(anchors), 'ambiguous step anchor'
    known_steps = set(step_anchors)
    step_anchors.pop('engineering-job-observation', None)
    for name, body in step_anchors.items():
        assert body.startswith('        '), f'invalid step anchor {name}'
        step_anchors[name] = '      - ' + body.removeprefix('        ')
    for name, job in jobs.items():
        for alias in re.findall(r'^      - \*([a-z0-9-]+)\n', job, re.M):
            assert alias in known_steps, f'undefined step alias {alias}'
        job = re.sub(r'^      - &([a-z0-9-]+)\n(.*?)(?=^      - |\Z)',
                     lambda match: step_anchors.get(match[1], match[0]), job, flags=re.M | re.S)
        jobs[name] = re.sub(r'^      - \*([a-z0-9-]+)\n',
                           lambda match: step_anchors.get(match[1], match[0]), job, flags=re.M)
    for name, job in list(jobs.items()):
        m = re.search(r'^    uses:\s*\./(\.github/workflows/_reusable-rust-[^\s]+\.yml)\s*$', job, re.M)
        if m and (ROOT / m.group(1)).is_file():
            callee = workflow_jobs(workflow_contract_view((ROOT / m.group(1)).read_text()))
            inner = callee[name] if name in callee else next(iter(callee.values()))
            for k, v in re.findall(r'^      ([a-z0-9_]+):\s*\$\{\{\s*(.*?)\s*\}\}\s*$', job, re.M):
                inner = inner.replace('inputs.' + k, v)
            inner = re.sub(r'^    if:\s*inputs\.role == .*\n', '', inner, flags=re.M)
            jobs[name] = re.sub(r'^    uses:\s*\S+.*', '', job, flags=re.M | re.S).rstrip() + '\n' + inner
    return jobs


def workflow_contract_view(workflow):
    """Use each job's actual steps for both positive contracts and mutations."""
    header = workflow.split('\njobs:\n', 1)[0]
    return header + '\njobs:\n' + ''.join(
        '  ' + name + ':\n' + body.rstrip('\n') + '\n\n'
        for name, body in workflow_jobs(workflow).items())


WORKFLOW = workflow_contract_view(RAW_WORKFLOW)
FULL_RAW_WORKFLOW = (ROOT / ".github/workflows/rust-full.yml").read_text() if (ROOT / ".github/workflows/rust-full.yml").is_file() else RAW_WORKFLOW
FULL_WORKFLOW = workflow_contract_view(FULL_RAW_WORKFLOW)
FULL_JOBS = workflow_jobs(FULL_WORKFLOW)
JOBS = FULL_JOBS | workflow_jobs(WORKFLOW)

TRUSTED_SOURCE_WRITERS = (
    'oasis7-test-build-trusted', 'formal-debug-build-trusted',
    'formal-endpoint-build-trusted', 'full-regression',
)


def validate_mold_checkout_reuse(tools, setup, source):
    def inputs(step):
        fields = re.findall(r'^          ([a-z][a-z-]*): (.*)$', step, re.M)
        assert len(fields) == len(dict(fields)), 'duplicate checkout input'
        return dict(fields)

    def guards(step):
        return re.findall(r'^        if: (.+)$', step, re.M)

    first, selected = inputs(tools), inputs(source)
    assert set(selected) <= {'ref', 'fetch-depth', 'persist-credentials'}
    assert selected.get('persist-credentials') == 'false'
    ref = selected['ref'].removeprefix('${{').removesuffix('}}').strip()
    assert ref in ('needs.select.outputs.tested_sha', 'github.sha')
    depth = selected.get('fetch-depth', '1')
    assert depth in ('0', '1')
    different = f"{ref} == '' || github.workflow_sha != {ref}"
    sparse = "${{ (" + different + ") && '.github/actions/setup-linux-mold' || '' }}"
    first_depth = (depth if depth == '1' else "${{ " +
                   f"{ref} != '' && github.workflow_sha == {ref} && '0' || '1'" + " }}")
    assert first == {'ref': '${{ github.workflow_sha }}', 'persist-credentials': 'false',
                     'fetch-depth': first_depth, 'sparse-checkout': sparse}
    platform = guards(tools)
    assert platform == guards(setup) and platform in ([], ["runner.os == 'Linux'"])
    fallback = ("runner.os != 'Linux' || " if platform else '') + different
    assert guards(source) == ["${{ " + fallback + " }}"], 'only the identical nonempty source may skip checkout'


def workspace_support_image_matrix(job):
    pair = "matrix.execution == 'signer-context-image'" in job
    protocol = "matrix.execution == 'signer-protocol-image'" in job
    split_seed = "matrix.execution == 'image-action-seed'" in job
    assert not protocol or pair
    container_job = job
    if pair:
        image_condition = "matrix.execution == 'signer-context-image'"
        if protocol:
            image_condition = "(" + image_condition + " || matrix.execution == 'signer-protocol-image')"
        pair_match = re.search(
            re.escape(image_condition) + r" && "
            r"'ghcr\.io/nil-studio/oasis7/ci-rust-build@sha256:[0-9a-f]{64}' \|\| ",
            job,
        )
        assert pair_match
        container_job = job.replace(pair_match.group(0), '', 1)
    image_cond_re = (
        r"\(matrix\.execution == 'image' \|\| matrix\.execution == 'image-action-seed' \|\| matrix\.execution == 'image-rest'\)"
        if split_seed else r"matrix\.execution == 'image'"
    )
    container = re.search(
        r"^    container:\n      image: \$\{\{ (?:matrix\.execution == 'signer-image' && "
        r"'ghcr\.io/nil-studio/oasis7/ci-rust-build@sha256:([0-9a-f]{64})' \|\| )?" + image_cond_re + r" && "
        r"'ghcr\.io/nil-studio/oasis7/ci-rust-build@sha256:([0-9a-f]{64})' \|\| '' \}\}$",
        container_job, re.M)
    if not container:
        return None
    expected_matrix = (
        "        execution: ${{ fromJSON(needs.select.outputs.workspace_support_host != 'false' "
        "&& '[\"host\",\"image\"]' || '[\"image\"]') }}\n")
    if split_seed:
        expected_matrix = expected_matrix.replace(
            'fromJSON(',
            "fromJSON(needs.select.outputs.workspace_support_split_action_seed == 'true' "
            "&& (needs.select.outputs.workspace_support_host != 'false' "
            "&& '[\"host\",\"image-action-seed\",\"image-rest\"]' || '[\"image-action-seed\",\"image-rest\"]') || ",
        )
    if container[1]:
        expected_matrix = expected_matrix.replace(
            'fromJSON(', 'fromJSON(needs.select.outputs.workspace_support_signer_only == \'true\' '
            "&& '[\"signer-image\"]' || ")
    if pair:
        assert container[1]
        expected_matrix = expected_matrix.replace(
            'fromJSON(', "fromJSON(needs.select.outputs.workspace_support_signer_context == 'true' "
            "&& '[\"signer-context-image\"]' || ",
        )
    if protocol:
        expected_matrix = expected_matrix.replace(
            'fromJSON(', "fromJSON(needs.select.outputs.workspace_support_signer_protocol == 'true' "
            "&& '[\"signer-protocol-image\"]' || ",
        )
    assert expected_matrix in job and '      fail-fast: false\n' in job
    assert '--support-execution "$SUPPORT_EXECUTION"' in job
    assert '          SUPPORT_EXECUTION: ${{ matrix.execution }}\n' in job
    steps = re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
    apt = [step for step in steps if 'scripts/ci-apt-install.py' in step]
    assert len(apt) == 1 and "        if: matrix.execution == 'host'\n" in apt[0]
    caches = [step for step in steps if 'Swatinem/rust-cache@' in step]
    rust_build_abi = '55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e'
    keys = {'host': 'ci-shared-native-trusted-v4',
            'image': ('ci-rust-build-' + container[2], 'ci-rust-build-' + rust_build_abi)}
    if container[1]:
        keys['signer-image'] = (
            'ci-rust-build-' + container[1],
            'ci-rust-build-components-' + container[1],
            'ci-rust-build-' + rust_build_abi,
            'ci-rust-build-components-' + rust_build_abi,
        )
    assert len(caches) == len(keys)
    matched_image_key = None
    for mode, key in keys.items():
        expected_if = (
            "        if: matrix.execution == 'image' || matrix.execution == 'image-action-seed' || matrix.execution == 'image-rest'\n"
            if (mode == 'image' and split_seed) else f"        if: matrix.execution == '{mode}'\n"
        )
        matching = [step for step in caches if expected_if in step]
        assert len(matching) == 1
        allowed = key if isinstance(key, tuple) else (key,)
        hit = next((item for item in allowed if f'          shared-key: {item}\n' in matching[0]), None)
        assert hit is not None
        if mode == 'image':
            matched_image_key = hit
        assert '          save-if: false\n' in matching[0]
        assert '          add-rust-environment-hash-key: true\n' in matching[0]
    return matched_image_key


def rust_image_cache_namespace(name, job):
    if name not in ('node', 'consensus', 'distfs', 'rust-baseline', 'pixel-world-bridge', 'net', 'scenario-regression', 'launcher-web', 'custody-native-contracts', 'custody-native', 'custody-wasm-production', 'workspace-support-other', 'cargo-tooling-contracts') or '    container:' not in job:
        return None
    if name == 'workspace-support-other' and (matrix := workspace_support_image_matrix(job)):
        return matrix
    target = {'net': 'rust-wasm-build', 'custody-wasm-production': 'rust-custody-wasm'}.get(name, 'rust-build')
    image = re.search(r'^    container:\n      image: ghcr\.io/nil-studio/oasis7/ci-' + target
                      + r'@sha256:([0-9a-f]{64})$', job, re.M)
    assert image, f'Rust cache readers require the pinned {target} image'
    assert '          save-if: false\n' in job, 'Rust image consumers may only read cache'
    prefix = 'ci-rust-build-components-' if name in ('node', 'consensus', 'distfs') else f'ci-{target}-'
    abi_hex = {
        'rust-build': '55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'rust-wasm-build': '7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
    }.get(target)
    for h in ({image.group(1), abi_hex} - {None}):
        if f'shared-key: {prefix}{h}\n' in job:
            return f'{prefix}{h}'
    return f'{prefix}{image.group(1)}'


def selected_source_steps(name):
    """Normalize only the equivalent first checkout of admitted main writers."""
    steps = JOBS[name].split('    steps:\n', 1)[1]
    checkouts = [step for step in re.findall(r'^      - .*?(?=^      - |\Z)', steps, re.M | re.S)
                 if re.search(r'^\s+(?:- )?uses: actions/checkout@', step, re.M)]
    if 'uses: ./.github/actions/setup-linux-mold' in steps:
        assert len(checkouts) == 2, 'workflow tools and one selected checkout are required'
        assert '          ref: ${{ github.workflow_sha }}\n' in checkouts[0], 'linker tools must use the workflow revision'
        if '          sparse-checkout: .github/actions/setup-linux-mold\n' not in checkouts[0]:
            setup = next(step for step in re.findall(r'^      - .*?(?=^      - |\Z)', steps, re.M | re.S)
                         if 'uses: ./.github/actions/setup-linux-mold' in step)
            validate_mold_checkout_reuse(checkouts[0], setup, checkouts[-1])
        else:
            assert not re.findall(r'^        if: .*workflow_sha', checkouts[-1], re.M), (
                'sparse mold checkout cannot replace the selected source')
    else:
        assert len(checkouts) == 1, 'one selected checkout is required'
    if name in TRUSTED_SOURCE_WRITERS:
        assert steps.startswith(checkouts[0]), 'writer checkout must be first'
    checkout = checkouts[-1]
    refs = re.findall(r'^          ref: (.*)$', checkout, re.M)
    tested = '${{ needs.select.outputs.tested_sha }}'
    allowed = (tested, '${{ github.sha }}') if name in TRUSTED_SOURCE_WRITERS else (tested,)
    assert len(refs) == 1 and refs[0] in allowed, 'checkout must use the selected or proven identical source'
    # Do not normalize any other checkout setting, later step, or candidate ref.
    if refs[0] == '${{ github.sha }}':
        for step in checkouts:
            steps = steps.replace(step, step.replace('github.sha', 'needs.select.outputs.tested_sha'), 1)
    return steps


def validate_publish_login_order(job):
    login = '      - name: Log in to GHCR and prepare image publisher\n'
    logout = '      - name: Log out of GHCR\n        if: always()\n        run: docker logout ghcr.io\n'
    assert job.count(login) == job.count(logout) == 1
    pushes = list(re.finditer(r'^        run: bash "\$RUNNER_TEMP/publish-ci-image.sh" [a-z-]+$', job, re.M))
    assert pushes and all(job.index(login) < push.start() < job.index(logout) for push in pushes)



def validate_private_image_build_routes(job, package_runtime, fixture_service=False):
    allowed = ["matrix.target == 'ecs-oss-publisher'"]
    if package_runtime:
        allowed.append("matrix.target == 'rust-package-runtime'")
    if fixture_service:
        assert package_runtime
        allowed.append("matrix.target == 'workspace-support-fixture'")
    expression = ' || '.join(allowed)
    token = '${{ ' + ('(' + expression + ')' if len(allowed) > 1 else expression) + " && github.token || '' }}"
    assert re.findall(r'^          GHCR_TOKEN: (.+)$', job, re.M) == [token]
    route = '          if [[ "$TARGET" == ecs-oss-publisher ]]; then\n            ./docker/ci-base/ecs-oss/build.sh\n'
    if package_runtime:
        route += '          elif [[ "$TARGET" == rust-package-runtime ]]; then\n            ./docker/ci-base/package-runtime/build.sh\n'
    if fixture_service:
        route += '          elif [[ "$TARGET" == workspace-support-fixture ]]; then\n            ./docker/ci-base/workspace-support-fixture/build.sh\n'
    route += '          else\n            ./docker/ci-base/build.sh "$TARGET"\n          fi'
    assert job.count(route) == 1


def validate_package_runtime_leaf(leaf, build):
    assert ('FROM ghcr.io/nil-studio/oasis7/ci-rust-full-regression@sha256:'
            '7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd AS runtime-base\n') in leaf
    assert 'FROM runtime-base AS rust-package-runtime\n' in leaf
    assert 'apt-get install -y --no-install-recommends netcat-openbsd' in leaf
    assert 'RUN --network=none python3 /opt/package-runtime-build/prepare.py install-python' in leaf
    assert 'RUN cargo fetch --locked --manifest-path /tmp/package-worker-source/Cargo.toml' in leaf
    assert 'RUN --network=none cargo install --locked --offline --path /tmp/package-worker-source --root /opt/oasis7-worker' in leaf
    assert 'COPY --from=python-tools /opt/oasis7-package-python /opt/oasis7-package-python' in leaf
    assert '--network none --user 1001:1001' in build
    assert 'python3 /opt/oasis7-package-proof/smoke.py' in build
    for forbidden in ('GHCR_TOKEN', 'docker.sock', 'dockerd', '--privileged'):
        assert forbidden not in leaf
    assert '--privileged' not in build


def validate_fixture_service_leaf(leaf, build):
    assert leaf.startswith('FROM ghcr.io/nil-studio/oasis7/ci-rust-full-regression@sha256:'
                           '7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd\n')
    for required in (
            'COPY docker/ci-base/workspace-support-fixture/service.py /opt/oasis7-support-fixture/service.py',
            'COPY crates/oasis7_game_client/tests/fixtures/dev_test_local_linux.py /opt/oasis7-support-fixture/fixture.py',
            'apt-get install -y --no-install-recommends libseccomp2',
            'USER 0:1001\n',
            'ENTRYPOINT ["/usr/bin/python3", "-I", "/opt/oasis7-support-fixture/service.py"]'):
        assert required in leaf
    for required in (
            '--file docker/ci-base/workspace-support-fixture/Dockerfile',
            '--read-only --init --network none --user 0:1001',
            '--cap-drop ALL --cap-add KILL --cap-add SETUID --cap-add SETGID',
            '--security-opt no-new-privileges',
            '--tmpfs /tmp:rw,exec,nosuid,nodev --tmpfs /run:rw,noexec,nosuid,nodev',
            'type=bind,src=$PWD/docker/ci-base/workspace-support-fixture,dst=/proof,readonly',
            '/proof/service-test.py -v', "grep -Eq '^Ran 3 tests in '",
            "grep -Fxq 'OK'", "grep -Eq 'skipped=|\\.\\.\\. skipped '"):
        assert required in build, required
    for forbidden in ('GHCR_TOKEN', 'docker.sock', 'dockerd', '--privileged'):
        assert forbidden not in leaf
    for forbidden in ('--privileged', 'docker.sock', 'dst=/workspace', 'dst=/home', '--cap-add SYS_ADMIN'):
        assert forbidden not in build

def validate_prebaked_oasis7_ci_base(dockerfile, build):
    copy_line = 'COPY --from=oasis7-ci-tools --chown=0:0 /opt/oasis7-ci /opt/oasis7-ci\n'
    for required in (
            'ARG OASIS7_CI_RUST_BASE=rust:1.96.0-bookworm',
            'FROM ${OASIS7_CI_RUST_BASE} AS oasis7-ci-rust-tools\n',
            'FROM ${UBUNTU_BASE} AS oasis7-ci-tools\n',
            'ENV RUSTUP_AUTO_INSTALL=0\n',
            'COPY --from=oasis7-ci-source . /tmp/oasis7-ci-input/\n',
            'RUN --network=none bash -euo pipefail -c',
            'launcher=/tmp/oasis7-ci-input/governance/ci_launcher/oasis7_ci_launcher.py;',
            'python3 -I "$launcher" package',
            '--measure-host-binary',
            '--prebuilt-bin-dir /opt/oasis7-ci',
            '--verify-manifest-bin-sha',
            'install -m 0755 "$bin_path" "/opt/oasis7-ci/$OASIS7_CI_VERSION/bin/oasis7-ci"',
            'install -m 0444 /tmp/oasis7-ci-bundle/RELEASE_MANIFEST.json "/opt/oasis7-ci/$OASIS7_CI_VERSION/RELEASE_MANIFEST.json"',
            copy_line):
        assert required in dockerfile, required
    if 'FROM ${UBUNTU_BASE} AS runtime-base\n' in dockerfile:
        assert 'FROM ${UBUNTU_BASE} AS runtime-base\nCOPY --from=node-tools /usr/local/bin/node /usr/local/bin/node\n' in dockerfile
        assert copy_line not in dockerfile.split('FROM ${UBUNTU_BASE} AS runtime-base\n', 1)[1].split('\nFROM ', 1)[0]
        leaf_targets = (
            'runtime', 'build', 'browser', 'rust-build', 'rust-wasm-build',
            'codeql-rust', 'api-runtime', 'rust-ordinary-builder',
            'rust-viewer', 'rust-full-regression', 'rust-release-web',
        )
        for tgt in leaf_targets:
            stage_match = re.search(rf'(?ms)^FROM [^\n]+ AS {re.escape(tgt)}\n(.*?)(?=^FROM |\Z)', dockerfile)
            assert stage_match and copy_line in stage_match.group(1), f'target stage {tgt} missing leaf {copy_line.strip()}'
    else:
        assert (
            'FROM ${UBUNTU_BASE} AS runtime\n'
            'COPY --from=node-tools /usr/local/bin/node /usr/local/bin/node\n'
            + copy_line
        ) in dockerfile
    for required in (
            '--build-context "oasis7-ci-source=$oasis7_ci_context"',
            '--build-arg "OASIS7_CI_RUST_BASE=${oasis7_ci_rust_base}@${oasis7_ci_rust_digest}"',
            '--build-arg "OASIS7_CI_VERSION=$oasis7_ci_version"',
            'cp ../../scripts/governance/ci_launcher/oasis7_ci_launcher.py "$oasis7_ci_context/governance/ci_launcher/oasis7_ci_launcher.py"',
            'cp ../../scripts/governance/ci_admission/release_admission.py "$oasis7_ci_context/governance/ci_admission/release_admission.py"',
            'cp ../../tools/oasis7-ci/{Cargo.toml,Cargo.lock} "$oasis7_ci_context/source/"',
            'cp -R ../../tools/oasis7-ci/src "$oasis7_ci_context/source/src"',
            'type=bind,src=$oasis7_ci_context,dst=/oasis7-ci-proof,readonly',
            'proof / "governance" / "ci_launcher" / "oasis7_ci_launcher.py"',
            'test "$(stat -c "%u:%g:%a" "$p")" = "0:0:755"',
            'test "$(stat -c "%u:%g:%a" "$manifest")" = "0:0:444"',
            'prebuilt_bin_dir=Path("/opt/oasis7-ci")',
            'verify_manifest_bin_sha=True'):
        assert required in build, required
    assert 'cp -R ../../tools/oasis7-ci ' not in build
    assert 'tools/oasis7-ci/target' not in build
    assert dockerfile.count('--verify-manifest-bin-sha') == 2
    assert '--privileged' not in dockerfile
    assert '--privileged' not in build
    smoke = build.split(
        '# Verify read-only pre-baked oasis7-ci binary, manifest parity, and zero-cargo prebuilt resolution.\n',
        1,
    )[1].split('\nif [[ "$target" == runtime ]]; then\n', 1)[0]
    assert '--network none --user 1001:1001' in smoke
    assert '--user 0:' not in smoke


class WorkflowCorePart9(unittest.TestCase):
    def assert_full_container_handoff(self, writer, candidate, producer):
        pin = '7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd'
        self.assertIn(f'ci-rust-full-regression@sha256:{pin}', writer)
        self.assertIn('    timeout-minutes: 210', writer)
        self.assertIn("--user 1001:1001 --init", writer)
        for forbidden in ('--group-add', '--privileged', 'docker run', 'docker info'):
            self.assertNotIn(forbidden, writer)
        self.assertIn("channel.connect('/var/run/docker.sock')", writer)
        self.assertIn("needs.full-regression-provider.result == 'success'", writer)
        physical_cwd = '          cd -- /home/runner/work/oasis7/oasis7\n'
        for title in ('Verify fixed trusted full-regression tools and physical aliases', 'Run full test tier'):
            step = writer.split(f'      - name: {title}\n', 1)[1].split('      - ', 1)[0]
            self.assertIn(physical_cwd, step)
            self.assertIn('test "$(pwd -P)" = /home/runner/work/oasis7/oasis7', step)
            self.assertIn("""test "$(stat -c '%d:%i' "$PWD")" = "$(stat -c '%d:%i' "$GITHUB_WORKSPACE")" """.strip(), step)
        self.assertIn('artifact-ids: ${{ needs.full-regression-provider.outputs.artifact-id }}', writer)
        self.assertIn('run-id: ${{ github.run_id }}', writer)
        self.assertIn('OASIS7_TRUSTED_FULL_PROVIDER_ATTEMPT: ${{ needs.full-regression-provider.outputs.attempt }}', writer)
        self.assertIn('OASIS7_TRUSTED_FULL_PROVIDER_SHA256: ${{ needs.full-regression-provider.outputs.digest }}', writer)
        self.assertIn("github.workflow_sha == github.sha", producer)
        self.assertIn('needs.select.outputs.source_sha == github.sha', producer)
        self.assertNotIn('inputs.source_ref', producer)
        self.assertEqual(writer.count('source-sha: ${{ needs.select.outputs.source_sha }}'),
                         writer.count('uses: ./.github/actions/full-regression-cache'))
        self.assertIn('run: bash scripts/ci-full-provider-producer.sh "$SOURCE_SHA"', producer)
        self.assertIn('path: target/full-provider-transport', producer)
        self.assertIn('name: full-regression-provider-${{ github.run_attempt }}', producer)
        self.assertIn('    cache-mode: none', producer)
        if '    container:' in producer:
            self.assertIn(f'ci-rust-full-regression@sha256:{pin}', producer)
            self.assertIn('options: --user 0:0 --init', producer)
            for forbidden in ('--privileged', '--group-add', 'docker.sock:', 'GHCR_TOKEN:', 'docker run'):
                self.assertNotIn(forbidden, producer)
            launcher = (ROOT / 'scripts/ci-full-provider-producer.sh').read_text()
            self.assertIn('verify_provider_job "${1:?expected trusted source}"', launcher)
            self.assertIn('env -i SOCKET_GID="$gid" PATH=', launcher)
            self.assertIn('GIT_OPTIONAL_LOCKS=0', launcher)
            self.assertIn('local provider_target="$provider_manifest_parent/target"', launcher)
            if 'full-regression-builtins' in JOBS:
                self.assertIn('required_targets=("$provider_target")', launcher)
                self.assertIn('for entry in "$root/target" "$root/.tmp" "${required_targets[@]}"; do', launcher)
                self.assertIn('install -d -m 0755 -o 1001 -g 1001 "$entry"', launcher)
            else:
                self.assertIn('for entry in target .tmp "$provider_target"; do', launcher)
                self.assertIn('install -d -m 0755 -o 1001 -g 1001 "$provider_target"', launcher)
            self.assertIn('test ! -w "$PWD"', launcher)
            self.assertIn('test ! -w "$PWD/.git"', launcher)
            self.assertIn('chown 0:0 "$root" "$root/.git"', launcher)
            self.assertIn('git config --global --add safe.directory "$PWD"', launcher)
            self.assertIn('status["NoNewPrivs"].strip()', launcher)
            self.assertIn('setpriv --reuid 1001 --regid 1001 --groups "$gid"', launcher)
            for capability in ('--inh-caps=-all', '--ambient-caps=-all', '--bounding-set=-all', '--no-new-privs'):
                self.assertIn(capability, launcher)
            for forbidden in ('chown -R', 'chmod 777', 'docker run'):
                self.assertNotIn(forbidden, launcher)
            source = 'a' * 40
            authority = dict(os.environ, GITHUB_ACTIONS='true', GITHUB_REPOSITORY='nil-studio/oasis7',
                             GITHUB_REF='refs/heads/main',
                             GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/rust.yml@refs/heads/main',
                             GITHUB_JOB='full-regression-provider', GITHUB_SHA=source, GITHUB_WORKFLOW_SHA=source,
                             GITHUB_EVENT_NAME='schedule', RUNNER_ENVIRONMENT='github-hosted',
                             RUNNER_OS='Linux', RUNNER_ARCH='X64')
            command = ['bash', '-c', 'source "$1"; verify_provider_job "$2"', 'provider-auth',
                       str(ROOT / 'scripts/ci-full-provider-producer.sh')]
            self.assertEqual(subprocess.run(command + [source], env=authority, check=False).returncode, 0)
            for key, value in [('GITHUB_EVENT_NAME', 'pull_request'), ('GITHUB_REF', 'refs/heads/other'),
                               ('GITHUB_JOB', 'full-regression'), ('GITHUB_WORKFLOW_SHA', 'b' * 40)]:
                with self.subTest(key=key):
                    denied = subprocess.run(command + [source], env=authority | {key: value}, check=False)
                    self.assertNotEqual(denied.returncode, 0)
            self.assertNotEqual(subprocess.run(command + ['b' * 40], env=authority,
                                               check=False).returncode, 0)
            if 'full-regression-builtins' in JOBS:
                builtin = JOBS['full-regression-builtins']
                for token in (
                        "timeout-minutes: 35", f'ci-rust-full-regression@sha256:{pin}',
                        "options: --user 0:0 --init", "cache-mode: none",
                        "needs.select.outputs.trusted_source == 'true'", "github.workflow_sha == github.sha",
                        "needs.select.outputs.source_sha == github.sha",
                        'run: bash scripts/ci-full-provider-producer.sh "$SOURCE_SHA" builtins',
                        'path: target/full-builtins-transport', 'full-regression-builtins-${{ github.run_attempt }}'):
                    self.assertIn(token, builtin)
                for token in ('--privileged', '--group-add', 'docker.sock:', 'GHCR_TOKEN:'):
                    self.assertNotIn(token, builtin)
                self.assertIn("needs.full-regression-builtins.result == 'success'", writer)
                self.assertIn('artifact-ids: ${{ needs.full-regression-builtins.outputs.artifact-id }}', writer)
                self.assertLess(writer.index('Hydrate canonical builtin WASM without a daemon'),
                                writer.index('Run full test tier'))
                builtin_command = ['bash', '-c', 'source "$1"; verify_provider_job "$2" builtins',
                                   'builtin-auth', command[-1]]
                self.assertNotEqual(subprocess.run(builtin_command + [source], env=authority,
                                                   check=False).returncode, 0)
                builtin_authority = authority | {'GITHUB_JOB': 'full-regression-builtins'}
                self.assertEqual(subprocess.run(builtin_command + [source], env=builtin_authority,
                                                check=False).returncode, 0)
                for key, value in [('GITHUB_EVENT_NAME', 'pull_request'), ('GITHUB_REF', 'refs/heads/other'),
                                   ('GITHUB_WORKFLOW_SHA', 'b' * 40), ('GITHUB_SHA', 'b' * 40)]:
                    self.assertNotEqual(subprocess.run(builtin_command + [source],
                                                       env=builtin_authority | {key: value},
                                                       check=False).returncode, 0)
                self.assertNotEqual(subprocess.run(builtin_command + ['b' * 40], env=builtin_authority,
                                                   check=False).returncode, 0)
        else:
            self.assertIn('Pull the fixed image for the canonical Provider', producer)
        full_abi = '7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163'
        self.assertIn(f'shared-key: ci-rust-full-regression-{full_abi}-native-v1', writer)
        self.assertIn(f'shared-key: ci-rust-full-regression-{full_abi}-native-v1', candidate)
        self.assertIn('save-if: false', candidate)
        self.assertTrue(
            'shard:\n          - core\n          - support\n          - wasmtime' in writer
            or 'shard:\n          - core\n          - core-runtime\n          - support\n          - wasmtime' in writer
        )
        self.assertIn('fail-fast: false', writer)
        self.assertIn("job.status == 'success' && matrix.shard == 'core'", writer)
        self.assertIn("steps.full-cache-tools.outputs.guard_ready == 'true'", writer)
        self.assertIn('name: rust-governance-report-${{ matrix.shard }}-', writer)
        for job in (writer, candidate):
            self.assertIn('./scripts/ci-tests.sh full-extended', job)
            self.assertIn('./scripts/ci-rust-governance-report.sh --out-dir output/rust-governance', job)
            self.assertIn('name: rust-governance-report', job)
            self.assertNotIn('cache-native', job)
            self.assertNotIn('dependency-cache-tools', job)
        self.assertIn(f'ci-rust-full-regression@sha256:{pin}', candidate)
        self.assertIn('--user 1001:1001 --init', candidate)
        self.assertIn('candidate-full-regression-provider', candidate)
        self.assertIn('candidate-full-regression-builtins', candidate)
        self.assertIn('OASIS7_FULL_PROVIDER_CANDIDATE=1', candidate)
        self.assertIn('ci-trusted-full-builtins.py consume --candidate', candidate)
        candidate_steps = re.findall(r'^      - .*?(?=^      - |\Z)', candidate, re.M | re.S)
        candidate_cache = [step for step in candidate_steps if 'INPUT_AUTHORITY: candidate-read' in step]
        self.assertEqual(len(candidate_cache), 1)
        for token in ('INPUT_OPERATION: restore', 'INPUT_ROLE: wasm-bindgen',
                      'INPUT_SOURCE-SHA: ${{ needs.select.outputs.source_sha }}',
                      'uses: ./target/ci-candidate-cache-policy',
                      'PATH: /usr/bin:/bin:/usr/sbin:/sbin', "NODE_OPTIONS: ''", "NODE_PATH: ''"):
            self.assertIn(token, candidate_cache[0])
        self.assertNotIn('uses: ./.github/actions/full-regression-cache', candidate)
        self.assertNotIn('operation: save', candidate)
        self.assertNotIn('cache-mode: write', candidate)
        if 'candidate-full-regression-provider' in JOBS:
            cand_provider = JOBS['candidate-full-regression-provider']
            cand_builtins = JOBS['candidate-full-regression-builtins']
            for cjob, kind in ((cand_provider, 'candidate-provider'), (cand_builtins, 'candidate-builtins')):
                self.assertIn(f'ci-rust-full-regression@sha256:{pin}', cjob)
                self.assertIn('options: --user 0:0 --init', cjob)
                self.assertIn('cache-mode: none', cjob)
                self.assertIn('ref: ${{ needs.select.outputs.tested_sha }}', cjob)
                self.assertIn(f'bash scripts/ci-full-provider-producer.sh "$SOURCE_SHA" {kind}', cjob)
                for forbidden in ('--privileged', '--group-add', 'docker.sock:', 'GHCR_TOKEN:', 'docker run'):
                    self.assertNotIn(forbidden, cjob)
        steps = re.findall(r'^      - .*?(?=^      - |\Z)', writer, re.M | re.S)
        role_steps = [step for step in steps if 'uses: ./.github/actions/full-regression-cache' in step]
        self.assertEqual([(re.search(r'operation: (.+)', step)[1], re.search(r'role: (.+)', step)[1])
                          for step in role_steps], [('restore', 'npm'), ('restore', 'wasm-bindgen'),
                          ('save', 'wasm-bindgen'), ('restore', 'trunk'), ('save', 'sentinel')])
        self.assertIn("hashFiles('crates/oasis7_viewer/package-lock.json')", role_steps[0])
        self.assertIn('cache-hit: ${{ steps.bindgen-cache.outputs.cache-hit }}', role_steps[2])
        self.assertIn('prepare-outcome: ${{ steps.prepare-bindgen.outcome }}', role_steps[2])
        self.assertIn("steps.prepare-bindgen.outcome == 'success'", role_steps[2])
        self.assertIn("hashFiles('scripts/install-ci-trunk.sh')", role_steps[3])
        self.assertIn('key: oasis7-cache-permission-sentinel-trusted-v2', role_steps[4])
        for before, after in [('Verify the canonical Provider selection', 'Download only the canonical Provider'),
                              ('Download only the canonical Provider', 'Run full test tier'),
                              ('Cache pinned Trunk release archive', 'Install verified pinned Trunk'),
                              ('Install verified pinned Trunk', 'Run full test tier'),
                              ('Save trusted cache sentinel', 'Run full test tier')]:
            self.assertLess(writer.index(before), writer.index(after))

    def test_trusted_full_shards_partition_the_original_dispatch(self):
        driver = (ROOT / 'scripts/ci-tests.sh').read_text()
        dispatch = re.search(r'^run_full_extended_tier_tests\(\) \{\n.*?^\}', driver, re.M | re.S)[0]
        commands = ['run_oasis7_full_tier_tests', 'run_workspace_support_full_feature_tests',
                    'run_oasis7_llm_baseline_fixture_smoke', 'run_oasis7_production_mock_guard',
                    'run_oasis7_test_tier_with_viewer']
        def invoke(shard, job='full-regression', fail='', split=None):
            stubs = '\n'.join(name+'() { echo '+name+'; return '+('73' if name == fail else '0')+'; }'
                              for name in commands)
            env = dict(os.environ, GITHUB_JOB=job, tier='full-extended', OASIS7_FULL_SHARD=shard)
            if split is None:
                env.pop('OASIS7_FULL_CORE_SPLIT', None)
            else:
                env['OASIS7_FULL_CORE_SPLIT'] = split
            return subprocess.run(['bash', '-euc', stubs+'\n'+dispatch+'\nrun_full_extended_tier_tests'],
                                  env=env,
                                  capture_output=True, text=True)
        for shard, expected in [('core', commands[:1]), ('core-runtime', commands[:1]), ('support', commands[1:2]), ('wasmtime', commands[2:])]:
            result = invoke(shard)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.splitlines(), expected)
            self.assertEqual(invoke(shard, fail=expected[0]).returncode, 73)
            cand_res = invoke(shard, 'candidate-full-regression', split='1')
            self.assertEqual(cand_res.returncode, 0, cand_res.stderr)
            self.assertEqual(cand_res.stdout.splitlines(), expected)
        self.assertEqual(invoke('core', 'candidate-full-regression').stdout.splitlines(), commands)
        self.assertNotEqual(invoke('missing').returncode, 0)
        self.assertNotEqual(invoke('missing', 'candidate-full-regression', split='1').returncode, 0)

    def test_full_metrics_keep_failure_and_suite_time(self):
        # Other Full callers also execute the checked-in driver directly.
        self.assertTrue((ROOT / 'scripts/ci-tests.sh').stat().st_mode & 0o100,
                        'scripts/ci-tests.sh must be committed executable')
        command = 'python3 scripts/ci-full-metrics.py bash ./scripts/ci-tests.sh full-extended'
        self.assertIn('CI_VERBOSE=1 ' + command + '\n', JOBS['full-regression'])
        with tempfile.TemporaryDirectory() as tmp:
            report = Path(tmp) / 'summary'
            driver = Path(tmp) / 'scripts/ci-tests.sh'
            driver.parent.mkdir()
            driver.write_text('[[ "$#" == 1 && "$1" == full-extended ]] || exit 64\n'
                              'echo Running /tmp/deps/sample-abc\n'
                              'echo "test result: ok. finished in 12.34s"\nexit 73\n')
            driver.chmod(0o644)
            result = subprocess.run([sys.executable, str(ROOT / 'scripts/ci-full-metrics.py'),
                                     *command.split()[2:]], cwd=tmp,
                env=dict(os.environ, GITHUB_STEP_SUMMARY=str(report), OASIS7_FULL_SHARD='core'),
                capture_output=True, text=True)
            self.assertEqual(result.returncode, 73, result.stderr)
            self.assertIn('sample-abc` 12.34s', report.read_text())
            self.assertIn('test result: ok', result.stdout)

    def test_candidate_full_preserves_full_setup_and_execution(self):
        # Both lanes run the same full validation. Only the trusted main lane
        # additionally saves its existing tool caches and sentinel.
        if 'full-regression-provider' in JOBS:
            self.assert_full_container_handoff(JOBS['full-regression'], JOBS['candidate-full-regression'],
                                               JOBS['full-regression-provider'])
            return
        writer = selected_source_steps('full-regression')
        candidate = selected_source_steps('candidate-full-regression')
        for job in (writer, candidate):
            self.assertNotIn('cache-native', job)
            self.assertNotIn('dependency-cache-tools', job)
        caches = []
        for job in (writer, candidate):
            matches = [step for step in re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
                       if 'uses: Swatinem/rust-cache@' in step]
            self.assertEqual(len(matches), 1)
            caches.append(matches[0])
        image = re.search(r'(?m)^          image=ghcr[.]io/nil-studio/oasis7/ci-rust-full-regression@sha256:([0-9a-f]{64})$', writer)
        if image:
            launcher = (ROOT / 'scripts/ci-trusted-full-regression.py').read_text()
            self.assertIn(image[1], launcher)
            self.assertIn("['./scripts/ci-tests.sh', 'full-extended']", launcher)
            self.assertIn("['npm', 'ci', '--prefix', 'crates/oasis7_viewer']", launcher)
            self.assertIn("['./scripts/ci-rust-governance-report.sh', '--out-dir', 'output/rust-governance']", launcher)
            self.assertIn('save-if: false', caches[0])
            matched_fb_hex = next(
                (h for h in (image[1], '7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163')
                 if f'shared-key: ci-rust-full-regression-{h}-native-v1' in caches[0]),
                None,
            )
            self.assertIsNotNone(matched_fb_hex)
            self.assertNotIn('name: Install system deps', writer)
            self.assertIn('name: Install system deps', candidate)
            writer = writer.replace(caches[0], caches[0].replace(
                f'ci-rust-full-regression-{matched_fb_hex}-native-v1', 'ci-shared-native-trusted-v4'), 1)
            caches[0] = caches[0].replace(f'ci-rust-full-regression-{matched_fb_hex}-native-v1', 'ci-shared-native-trusted-v4')
            writer = re.sub(r'      - name: Pull the fixed trusted full regression image\n.*?(?=      - name: Install viewer web dependencies in the fixed image)',
                            '', writer, flags=re.S)
            writer = writer.replace('Install viewer web dependencies in the fixed image', 'Install viewer web dependencies')
            writer = writer.replace('python3 scripts/ci-trusted-full-regression.py npm "$GITHUB_SHA"',
                                    'npm ci --prefix crates/oasis7_viewer')
            for label in ('Install system deps', 'Install product-document Markdown parser'):
                candidate = re.sub(r'      - name: ' + label + r'\n.*?(?=      - name:)', '', candidate, flags=re.S)
            writer = writer.replace('python3 scripts/ci-trusted-full-regression.py full "$SOURCE_SHA"',
                                    'CI_VERBOSE=1 ./scripts/ci-tests.sh full-extended')
            writer = writer.replace('python3 scripts/ci-trusted-full-regression.py governance "$GITHUB_SHA"',
                                    './scripts/ci-rust-governance-report.sh --out-dir output/rust-governance')
        # Action input order is immaterial; compare every setting before
        # comparing the remaining compiler setup, tests and diagnostics.
        self.assertEqual(sorted(caches[0].splitlines()), sorted(caches[1].splitlines()))
        writer = writer.replace(caches[0], '', 1)
        candidate = candidate.replace(caches[1], '', 1)
        candidate = re.sub(r'      - name: Record exact candidate identity\n.*?(?=      - name: Resolve)', '', candidate, flags=re.S)
        writer = re.sub(r'      - name: Prepare trusted cache sentinel\n.*?(?=      - (?:name: Run full|uses: actions/download-artifact))', '', writer, flags=re.S)
        writer = re.sub(r'      - name: Save prepared wasm-bindgen tool cache\n.*?(?=      - name:)', '', writer, flags=re.S)
        candidate = candidate.replace('actions/cache/restore@55cc8345863c7cc4c66a329aec7e433d2d1c52a9 # v6.1.0',
                                      'actions/cache@55cc8345863c7cc4c66a329aec7e433d2d1c52a9 # v6.1.0')
        self.assertEqual(candidate.strip(), writer.strip())

    def test_pinned_trunk_helper_failure_and_success_paths(self):
        # The protected baseline already executes this suite during migration.
        subprocess.run(['bash',str(ROOT/'scripts/tests/install-ci-trunk.test.sh')],cwd=ROOT,check=True)

    def test_viewer_security_smoke_uses_installed_browser_after_formal_build(self):
        job = JOBS['viewer-js-required']
        self.assertIn('uses: ./.github/actions/setup-ci-browser', job)
        self.assertIn('browser: agent', job)
        self.assertIn("node-version: '26'", job)
        self.assertNotIn('cache-mode: write', job)
        group = re.search(r'^    viewer_js_required\) (.*?) ;;$',
                          (ROOT / 'scripts/ci-tests.sh').read_text(), re.M).group(1)
        self.assertLess(group.index('run_oasis7_viewer_software_safe_build'),
                        group.index('viewer-auth-browser-security-smoke.mjs'))

    def test_signed_read_codegen_runs_in_support_and_full(self):
        job = JOBS['workspace-support-other']
        self.assertIn('actions/setup-node@8fccf151e3ba8038c300f83b40c8fd1e94f9c5ce', job)
        self.assertIn("node-version: '26'", job)
        driver = (ROOT / 'scripts/ci-tests.sh').read_text()
        function = driver.split('run_signed_read_protocol_contract_tests() {', 1)[1].split('\n}', 1)[0]
        self.assertIn('protocol_codegen/generate.py check', function)
        self.assertNotIn('generate.py write', function)
        self.assertIn('--ignore-scripts', function)
        self.assertIn('npm test --prefix crates/oasis7_agent_api/protocol_conformance', function)
        self.assertIn('PYTHON="$ci_python"', function)
        support = driver.split('run_oasis7_workspace_support_crate_tests() {', 1)[1].split('\n}', 1)[0]
        self.assertIn('run_signed_read_protocol_contract_tests', support)
        self.assertIn('oasis7_agent_api) run_signed_read_protocol_contract_tests;', driver)
        for full in ('run_full_support_tier_tests', 'run_full_required_superset'):
            self.assertIn('run_oasis7_workspace_support_crate_tests',
                          driver.split(full + '() {', 1)[1].split('\n}', 1)[0])

    def test_additive_security_steps_preserve_candidate_groups(self):
        for name in ('net', 'viewer-js-required', 'viewer-performance-report', 'workflow-governance'):
            if name == 'viewer-performance-report' and name not in JOBS:
                continue
            self.assertEqual(JOBS[name].count('name: Execute selected group'), 1)
            self.assertIn(f'bash ./scripts/ci-tests.sh required --group "{name.replace(chr(45), chr(95))}"', JOBS[name])
        if 'viewer-performance-report' in JOBS:
            performance = JOBS['viewer-performance-report']
            self.assertIn('uses: ./.github/actions/setup-ci-browser', performance)
            self.assertIn('browser: agent', performance)
            self.assertIn("node-version: '26'", performance)
            self.assertLess(performance.index('Install pinned performance browser'), performance.index('Execute selected group'))
        driver = (ROOT / 'scripts/ci-tests.sh').read_text()
        for job, forbidden in [('net', 'Verify pinned network source'),
                               ('viewer-js-required', 'Verify browser authentication security'),
                               ('viewer-performance-report', 'Build performance test artifact')]:
            if job == 'viewer-performance-report' and job not in JOBS:
                continue
            self.assertNotIn(forbidden, JOBS[job])
        net = JOBS['net']
        compiler_step = ('Verify the preinstalled WASM C compiler' if rust_image_cache_namespace('net', net)
                         else 'Install WASM C compiler')
        self.assertLess(net.index(compiler_step), net.index('Execute selected group'))
        for check in ('scripts/tests/libp2p-security-source.test.py',
                      'CC_wasm32_unknown_unknown=clang', 'AR_wasm32_unknown_unknown=llvm-ar',
                      'cargo check -p oasis7_net --no-default-features --target wasm32-unknown-unknown --locked',
                      'cargo check -p oasis7_node --features libp2p --target wasm32-unknown-unknown --locked'):
            self.assertIn(check, driver)
        governance = JOBS['workflow-governance']
        self.assertGreater(governance.index('Verify new source archive'), governance.index('Execute selected group'))
        for test in ('package-source-plan.test.py', 'safe-git-archive.test.py', 'cache-permission-probe.test.cjs'):
            self.assertIn(test, governance)
        self.assertNotIn('run: python3 scripts/ci-workflow.test.py', governance)
        self.assertNotIn('run: python3 scripts/tests/ci-workflow.test.py', governance) # already in candidate dispatcher

    def test_bindgen_cache_has_exact_identity_and_single_trusted_writer(self):
        identities = []
        for name in ('viewer-js-required', 'viewer-performance-report', 'full-regression'):
            if name == 'viewer-performance-report' and name not in JOBS:
                continue
            job = JOBS[name]
            self.assertIn('source scripts/wasm-bindgen-cli-common.sh', job)
            container_writer = name == 'full-regression' and 'full-regression-provider' in JOBS
            if container_writer:
                restore = job.split('name: Restore exact wasm-bindgen tool cache', 1)[1].split('      - ', 1)[0]
                for token in ('uses: ./.github/actions/full-regression-cache', 'operation: restore', 'role: wasm-bindgen',
                              'raw-path: ${{ steps.bindgen-meta.outputs.root }}',
                              'bindgen-version: ${{ steps.bindgen-meta.outputs.version }}'):
                    self.assertIn(token, restore)
            else:
                self.assertIn('uses: actions/cache/restore@caa296126883cff596d87d8935842f9db880ef25', job)
            self.assertIn('--ensure-cache --print-bin', job)
            self.assertIn('test -x "$bindgen_bin"', job)
            self.assertIn('test "$("$bindgen_bin" --version)" = "wasm-bindgen $WASM_BINDGEN_LOCK_VERSION"', job)
            self.assertLess(job.index('Swatinem/rust-cache@'), job.index('id: bindgen-meta'))
            prepare = job.split('id: prepare-bindgen', 1)[1].split('      - ', 1)[0]
            self.assertIn('set -euo pipefail', prepare)
            hot, cold = prepare.split('          else\n', 1)
            self.assertNotIn('--ensure-cache', hot)
            self.assertIn('--ensure-cache', cold)
            self.assertIn('WASM_BINDGEN_BIN=%s', prepare)
            identity = re.search(r'          key: (wasm-bindgen-cli-v1-.*)', job).group(1)
            identities.append(identity)
            self.assertIn("hashFiles('scripts/ensure-wasm-bindgen-cli.sh', 'scripts/wasm-bindgen-cli-common.sh')", identity)
            self.assertIn('path: ${{ steps.bindgen-meta.outputs.root }}', job)
            if name != 'full-regression':
                self.assertNotIn('actions/cache/save@', job)
            else:
                save = job.split('name: Save prepared wasm-bindgen tool cache', 1)[1].split('      - ', 1)[0]
                for condition in ('success()', "github.ref == 'refs/heads/main'", "steps.bindgen-cache.outputs.cache-hit != 'true'", "steps.prepare-bindgen.outcome == 'success'"):
                    self.assertIn(condition, save)
                self.assertIn('key: ' + identity, save)
                self.assertLess(job.index('Save prepared wasm-bindgen'), job.index('Run full test tier'))
        self.assertEqual(len(set(identities)), 1)
        if 'launcher-web' in JOBS:
            self.assertNotIn('bindgen-meta', JOBS['launcher-web'])

    def test_pr_auxiliary_workflows_scope_triggers_and_skip_drafts(self):
        ci_base = (ROOT / '.github/workflows/ci-base-images.yml').read_text()
        ci_base_pr = ci_base.split('  pull_request:\n', 1)[1].split('  workflow_dispatch:\n', 1)[0]
        self.assertNotIn('.github/workflows/rust.yml', ci_base_pr)
        self.assertIn(
            "if: (github.event_name == 'pull_request' && !github.event.pull_request.draft) || github.ref == 'refs/heads/main'",
            ci_base,
        )
        ci_base_jobs = workflow_jobs(ci_base)
        self.assertEqual(set(ci_base_jobs), {'build', 'publish'})
        targets = ['runtime', 'build', 'browser', 'rust-build', 'rust-wasm-build']
        dockerfile = (ROOT / 'docker/ci-base/Dockerfile').read_text()
        base_build = (ROOT / 'docker/ci-base/build.sh').read_text()
        validate_prebaked_oasis7_ci_base(dockerfile, base_build)
        for invalid_df, invalid_bs in (
                (dockerfile.replace('RUN --network=none bash', 'RUN bash', 1), base_build),
                (dockerfile.replace('--verify-manifest-bin-sha', '', 1), base_build),
                (dockerfile.replace('COPY --from=oasis7-ci-tools --chown=0:0 /opt/oasis7-ci /opt/oasis7-ci\n', ''), base_build),
                (dockerfile, base_build.replace('type=bind,src=$oasis7_ci_context,dst=/oasis7-ci-proof,readonly', 'type=bind,src=$PWD,dst=/workspace')),
                (dockerfile, base_build.replace('--network none --user 1001:1001', '--network none --user 0:0')),
                (dockerfile, base_build.replace(
                    'cp ../../scripts/governance/ci_admission/release_admission.py "$oasis7_ci_context/governance/ci_admission/release_admission.py"\n', '')),
                (dockerfile, base_build + '\n--privileged\n')):
            with self.assertRaises(AssertionError):
                validate_prebaked_oasis7_ci_base(invalid_df, invalid_bs)
        if re.search(r'^FROM build(?:-base)? AS codeql-rust$', dockerfile, re.M):
            targets.append('codeql-rust')
        if re.search(r'^FROM runtime(?:-base)? AS api-runtime$', dockerfile, re.M):
            targets.append('api-runtime')
        if re.search(r'^FROM rust-build(?:-base)? AS rust-ordinary-builder$', dockerfile, re.M):
            targets.append('rust-ordinary-builder')
            self.assertRegex(dockerfile, r'(?m)^FROM docker:[0-9]+[.][0-9]+[.][0-9]+-cli@sha256:[0-9a-f]{64} AS docker-cli-tools$')
        # Retired leaf must not reappear; surviving images retain Node26/tools.
        node_stage = 'web-node-tools'
        node_arg = 'WEB_NODE_BASE'
        self.assertIn(f'ARG {node_arg}=node:26-bookworm-slim', dockerfile)
        self.assertIn('FROM ${' + node_arg + '} AS ' + node_stage + '\n', dockerfile)
        full_parent = 'rust-build-base' if 'FROM rust-build-base AS rust-full-regression\n' in dockerfile else 'rust-build'
        self.assertNotIn('rust-custody-wasm', dockerfile)
        self.assertNotIn('rust-custody-wasm', ci_base)
        self.assertNotIn('rust-custody-wasm', (ROOT / 'docker/ci-base/build.sh').read_text())
        self.assertNotIn('custody-node-tools', dockerfile)
        tool_leaf = dockerfile.split(f'FROM {full_parent} AS rust-full-regression\n', 1)[1].split('\nFROM ', 1)[0]
        for tool in ('/usr/local/bin/node /opt/oasis7-node26/bin/node',
                     '/usr/local/lib/node_modules/npm /opt/oasis7-node26/lib/node_modules/npm'):
            self.assertIn(f'COPY --from={node_stage} {tool}', tool_leaf)
        self.assertIn('install -d -m 0700 -o 1001 -g 1001 /.cache/oasis7', tool_leaf)
        self.assertIn('ln -s ../lib/node_modules/npm/bin/npm-cli.js /opt/oasis7-node26/bin/npm', tool_leaf)
        self.assertIn('ln -s ../lib/node_modules/npm/bin/npx-cli.js /opt/oasis7-node26/bin/npx', tool_leaf)
        if re.search(r'^FROM rust-build(?:-base)? AS rust-viewer(?:-base)?$', dockerfile, re.M):
            targets.append('rust-viewer')
            self.assertIn('activate --prebuilt --browser agent', (ROOT / 'docker/ci-base/build.sh').read_text())
            self.assertIn('COPY --from=viewer-browser . /opt/oasis7-viewer-browser/', dockerfile)
        self.assertIn(f'FROM {full_parent} AS rust-full-regression\n', dockerfile)
        targets.append('rust-full-regression')
        full_leaf = dockerfile.split(f'FROM {full_parent} AS rust-full-regression\n', 1)[1].split('\nFROM ', 1)[0]
        self.assertIn('apt-get install -y --no-install-recommends clang llvm', full_leaf)
        self.assertRegex(full_leaf, r'COPY --from=(?:rust-ordinary-builder|docker-cli-tools)(?: --chown=0:0 --chmod=0755)? /usr/local/bin/docker /usr/local/bin/docker')
        self.assertRegex(full_leaf, r'COPY --from=(?:rust-ordinary-builder|docker-cli-tools)(?: --chown=0:0 --chmod=0755)? /usr/local/libexec/docker/cli-plugins/docker-buildx /usr/local/libexec/docker/cli-plugins/docker-buildx')
        self.assertNotIn('dockerd', full_leaf)
        viewer_parent = 'rust-viewer-base' if 'FROM rust-viewer-base AS rust-release-web\n' in dockerfile else 'rust-viewer'
        if re.search(rf'^FROM {viewer_parent} AS rust-release-web$', dockerfile, re.M):
            targets.append('rust-release-web')
            leaf = dockerfile.split(f'FROM {viewer_parent} AS rust-release-web\n', 1)[1].split('\nFROM ', 1)[0]
            self.assertIn(f'COPY --from={node_stage} /usr/local/bin/node /opt/oasis7-node26/bin/node', leaf)
            self.assertIn('netcat-openbsd xvfb xauth', leaf)
            smoke = (ROOT / 'docker/ci-base/build.sh').read_text().split('if [[ "$target" == rust-release-web ]]; then', 1)[1]
            self.assertIn('--network none --user 1001:1001', smoke)
            self.assertIn('export PATH=/opt/oasis7-node26/bin:$PATH', smoke)
            self.assertIn('PATH="/usr/local/bin:$PATH" python3 /opt/oasis7-viewer-browser/scripts/ci-browser-deps.py activate', smoke)
            self.assertIn('xvfb-run -a node', smoke)
            self.assertIn('headless: false', smoke)
            self.assertIn('--target wasm32-unknown-unknown --crate-type lib', smoke)
            self.assertNotIn('docker.sock', leaf)
        package_leaf = ROOT / 'docker/ci-base/package-runtime/Dockerfile'
        service_leaf = ROOT / 'docker/ci-base/workspace-support-fixture/Dockerfile'
        oss_leaf = ROOT / 'docker/ci-base/ecs-oss/Dockerfile'
        if oss_leaf.is_file():
            leaf = oss_leaf.read_text()
            self.assertIn('FROM ghcr.io/nil-studio/oasis7/ci-api-runtime@sha256:22cdee05602a0f58638c251466f9d16fdc0641567fb7a0a5a4eceef669c695e6 AS api-base\n', leaf)
            self.assertIn('FROM api-base AS ecs-oss-publisher\n', leaf)
            self.assertIn('RUN --network=none python3 /opt/oss-build/prepare.py install /tmp/oss-distributions\n', leaf)
            self.assertIn('COPY --from=sdk-builder /opt/oasis7-oss /opt/oasis7-oss\n', leaf)
            oss_build = (ROOT / 'docker/ci-base/ecs-oss/build.sh').read_text()
            self.assertIn('--network none --user 1001:1001', oss_build)
            self.assertIn('python3 /opt/oasis7-oss-proof/smoke.py', oss_build)
            self.assertNotIn('GHCR_TOKEN', leaf)
            self.assertIn('    permissions:\n      contents: read\n      packages: read\n', ci_base_jobs['build'])
            validate_private_image_build_routes(ci_base_jobs['build'], package_leaf.is_file(), service_leaf.is_file())
            targets.append('ecs-oss-publisher')
        if package_leaf.is_file():
            leaf = package_leaf.read_text()
            package_build = (ROOT / 'docker/ci-base/package-runtime/build.sh').read_text()
            validate_package_runtime_leaf(leaf, package_build)
            for invalid_leaf, invalid_build in (
                    (leaf.replace('7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd', '0' * 64), package_build),
                    (leaf.replace('RUN --network=none python3', 'RUN python3'), package_build),
                    (leaf.replace('--locked --offline', '--locked'), package_build),
                    (leaf, package_build.replace('--user 1001:1001', '--user 0:0')),
                    (leaf, package_build + '\n--privileged\n')):
                with self.assertRaises(AssertionError):
                    validate_package_runtime_leaf(invalid_leaf, invalid_build)
            with self.assertRaises(AssertionError):
                validate_private_image_build_routes(ci_base_jobs['build'].replace(
                    "(matrix.target == 'ecs-oss-publisher' || matrix.target == 'rust-package-runtime') && ", ''), True)
            targets.append('rust-package-runtime')
        if service_leaf.is_file():
            self.assertTrue(package_leaf.is_file())
            leaf = service_leaf.read_text()
            service_build = (ROOT / 'docker/ci-base/workspace-support-fixture/build.sh').read_text()
            validate_fixture_service_leaf(leaf, service_build)
            for invalid_leaf, invalid_build in (
                    (leaf.replace('7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd', '0' * 64), service_build),
                    (leaf.replace('USER 0:1001', 'USER 0:0'), service_build),
                    (leaf, service_build.replace('--network none', '--network bridge')),
                    (leaf, service_build.replace('--cap-drop ALL', '--privileged')),
                    (leaf, service_build.replace("grep -Fxq 'OK'", 'true'))):
                with self.assertRaises(AssertionError):
                    validate_fixture_service_leaf(invalid_leaf, invalid_build)
            with self.assertRaises(AssertionError):
                validate_private_image_build_routes(ci_base_jobs['build'].replace(
                    " || matrix.target == 'workspace-support-fixture'", ''), True, True)
            targets.append('workspace-support-fixture')
        self.assertIn(f"target: [{', '.join(targets)}]\n", ci_base_jobs['build'])
        publish_job = ci_base_jobs['publish']
        publish_header = publish_job.split('    steps:', 1)[0]
        groups = 'base, specialized, app-wasm' if 'rust-viewer' in targets else 'base, specialized'
        if 'rust-release-web' in targets:
            groups += ', release-web'
        if 'ecs-oss-publisher' in targets:
            groups += ', ecs-oss'
        if 'rust-package-runtime' in targets:
            groups += ', package-runtime'
        if 'workspace-support-fixture' in targets:
            groups += ', workspace-support-fixture'
        self.assertIn(f'    strategy:\n      matrix:\n        group: [{groups}]\n', publish_header)
        self.assertIn('timeout-minutes: 10\n', publish_header)
        self.assertIn("if: github.event_name != 'pull_request' && github.ref == 'refs/heads/main'\n", publish_header)
        self.assertIn('needs: build\n', publish_header)
        self.assertIn('packages: write\n', publish_header)
        self.assertIn('rm -f "ci-${target}.tar"\n', publish_job)
        self.assertIn('docker rmi "$ref" "oasis7-ci-${target}:candidate"\n', publish_job)
        self.assertNotIn('if [[ "$target" == "browser" ]]', publish_job)
        expected_groups = (
            ('base', {'runtime', 'build', 'browser', 'rust-build', 'rust-wasm-build'}),
            ('specialized', {'codeql-rust', 'api-runtime', 'rust-ordinary-builder', 'rust-full-regression'}),
            ('app-wasm' if 'rust-viewer' in targets else 'specialized', {'rust-viewer'}),
            ('release-web', {'rust-release-web'}),
            ('ecs-oss', {'ecs-oss-publisher'}),
            ('package-runtime', {'rust-package-runtime'}),
            ('workspace-support-fixture', {'workspace-support-fixture'}),
        )
        by_target = {target: group for group, members in expected_groups for target in members}
        routes = [(by_target[target], target) for target in targets]
        downloads = re.findall(
            r"^      - uses: actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333\n"
            r"        if: matrix.group == '([a-z-]+)'\n        with:\n          name: ci-image-([a-z-]+)$",
            publish_job, re.M,
        )
        pushes = re.findall(
            r"^      - name: Publish verified [^\n]+\n        if: matrix.group == '([a-z-]+)'\n"
            r'        run: bash "\$RUNNER_TEMP/publish-ci-image.sh" ([a-z-]+)$',
            publish_job, re.M,
        )
        self.assertEqual(downloads, routes)
        self.assertEqual(pushes, routes)
        self.assertEqual(re.findall(r'^          name: ci-image-([a-z-]+)$', publish_job, re.M), targets)
        self.assertEqual(publish_job.count('run: bash "$RUNNER_TEMP/publish-ci-image.sh"'), len(targets))
        validate_publish_login_order(publish_job)
        logout = '      - name: Log out of GHCR\n        if: always()\n        run: docker logout ghcr.io\n'
        early_logout = publish_job.replace(logout, '')
        last_publish = early_logout.rfind('      - name: Publish verified ')
        with self.assertRaises(AssertionError):
            validate_publish_login_order(early_logout[:last_publish] + logout + early_logout[last_publish:])
        self.assertIn('      - name: Log out of GHCR\n        if: always()\n        run: docker logout ghcr.io\n', publish_job)

        wasm_wf = (ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text()
        wasm_pr = wasm_wf.split('  pull_request:\n', 1)[1].split('  workflow_dispatch:\n', 1)[0]
        wf_paths = re.findall(r'^      - (.+)$', wasm_pr, re.M)
        self.assertTrue(wf_paths)
        self.assertIn(
            "if: github.event_name != 'pull_request' || !github.event.pull_request.draft",
            wasm_wf,
        )
        planner = (ROOT / 'scripts/plan-wasm-determinism-scope.sh').read_text()
        classify_body = planner.split('classify_changed_path() {', 1)[1].split('\n}', 1)[0]
        # Extract every pattern branch from classify_changed_path() and ensure the workflow paths cover it.
        raw_patterns = re.findall(r'^\s+([^\s#][^\n]*?)(?:\|\\|\))', classify_body, re.M)
        planner_patterns = []
        for line in raw_patterns:
            for item in line.split('|'):
                item = item.strip()
                if item and item != 'case "$path" in':
                    planner_patterns.append(item)
        self.assertTrue(planner_patterns)
        for pattern in planner_patterns:
            # Strip trailing /* or /** to compare directory prefixes cleanly against workflow globs.
            normalized = pattern
            if normalized in (
                'crates/oasis7_wasm_build',
                'crates/oasis7_wasm_build/*',
                'crates/oasis7_wasm_build/**/*',
            ):
                normalized = 'crates/oasis7_wasm_build/**'
            elif normalized in (
                'crates/oasis7_wasm_sdk',
                'crates/oasis7_wasm_sdk/*',
                'crates/oasis7_wasm_sdk/**/*',
            ):
                normalized = 'crates/oasis7_wasm_sdk/**'
            elif normalized in (
                'crates/oasis7_wasm_abi',
                'crates/oasis7_wasm_abi/*',
                'crates/oasis7_wasm_abi/**/*',
            ):
                normalized = 'crates/oasis7_wasm_abi/**'
            elif normalized == 'docker/wasm-builder/*':
                normalized = 'docker/wasm-builder/**'
            elif normalized in ('tools/wasm_build_suite/*', 'tools/wasm_build_suite/**/*'):
                normalized = 'tools/wasm_build_suite/**'
            self.assertIn(normalized, wf_paths, f'wasm-determinism-gate.yml paths missing {pattern}')

    def test_network_wasm_tools_precede_group_execution(self):
        net = JOBS['net']
        compiler_step = ('Verify the preinstalled WASM C compiler' if rust_image_cache_namespace('net', net)
                         else 'Install WASM C compiler')
        self.assertLess(net.index(compiler_step), net.index('Execute selected group'))
        self.assertLess(net.index('llvm-ar --version'), net.index('Execute selected group'))
        writer = JOBS['full-regression']
        if 'full-regression-provider' in JOBS:
            self.assertIn('rustup target list --installed --toolchain "$RUST_TOOLCHAIN" | grep -Fx wasm32-unknown-unknown', writer)
            self.assertIn('RUSTUP_AUTO_INSTALL: "0"', writer)
            for tool in ('clang --print-targets | grep -w wasm32', 'llvm-ar --version'):
                self.assertLess(writer.index(tool), writer.index('Run full test tier'))
            return
        self.assertIn('rustup target add wasm32-unknown-unknown', writer)
        if 'scripts/ci-trusted-full-regression.py full "$SOURCE_SHA"' in writer:
            launcher = (ROOT / 'scripts/ci-trusted-full-regression.py').read_text()
            dockerfile = (ROOT / 'docker/ci-base/Dockerfile').read_text()
            self.assertRegex(dockerfile, r'(?m)^FROM rust-build(?:-base)? AS rust-full-regression$')
            self.assertIn('apt-get install -y --no-install-recommends clang llvm', dockerfile)
            for tool in ('clang --print-targets | grep -w wasm32', 'llvm-ar --version'):
                self.assertLess(launcher.index(tool), launcher.index("['./scripts/ci-tests.sh', 'full-extended']"))
        else:
            self.assertIn('            clang \\', writer)
            self.assertIn('            llvm \\', writer)
            for tool in ('clang --print-targets | grep -w wasm32', 'llvm-ar --version'):
                self.assertLess(writer.index(tool), writer.index('Run full test tier'))


if __name__ == '__main__':
    unittest.main()
