#!/usr/bin/env python3
"""Self-contained core workflow candidate-graph, gate, formal-diagnostics, and custody-bundle contract tests (part 14)."""
import itertools
import json
from pathlib import Path
import re
import sys
import unittest

ROOT = Path(__file__).resolve().parents[2]
# Direct/local runs must resolve the same sibling Python modules as CI authority.
sys.path.insert(0, str(ROOT / 'scripts'))
RAW_WORKFLOW = (ROOT / '.github/workflows/rust.yml').read_text()
CONFIG = json.loads((ROOT / 'scripts/ci-required-scope.json').read_text())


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


def without_optional_dependency_cache_install(workflow, config=None):
    if config is None:
        config = CONFIG
    workflow = workflow_contract_view(workflow)
    # Only these exact optional installers and diagnostics uploads may fail.
    # Removing a writer condition, renaming the command or swallowing any build,
    # required artifact, merge or test failure is never exempt.
    for base, suffix in itertools.product(('formal-debug-build', 'formal-endpoint-build'), ('', '-trusted')):
        name = base + suffix
        job = re.search(r'^  ' + name + r':\n.*?(?=^  [a-z][a-z0-9-]*:|\Z)', workflow, re.M | re.S)
        if not job:
            continue
        condition = (
            '        if: >-\n'
            f"          github.job == '{base}-trusted' && github.ref == 'refs/heads/main' &&\n"
            "          github.workflow_sha == github.sha && needs.select.outputs.trusted_source == 'true' &&\n"
            "          (github.event_name == 'schedule' || (github.event_name == 'workflow_dispatch' && inputs.run_mode == 'full'))\n")
        installer = ('      - name: Install dependency cache admission\n'
                     '        id: dependency-cache-tools\n' + condition +
                     '        continue-on-error: true\n'
                     '        run: python3 scripts/ci-rust-cache-admission.py install\n')
        if suffix == '-trusted' and ('RUST_FORMAL_BUILD_IMAGE:' in job[0] or 'OASIS7_FORMAL_BUILD_IMAGE:' in job[0]):
            installer = installer.replace('run: python3 scripts/ci-rust-cache-admission.py install\n',
                                          'run: /usr/bin/python3 scripts/ci-rust-cache-admission.py install-release\n')
        component = base.removesuffix('-build')
        diagnostics = (f'      - name: Upload {component} build diagnostics\n'
                       '        if: always()\n'
                       '        continue-on-error: true\n'
                       '        uses: actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9 # v7.0.2\n'
                       '        with:\n'
                       f'          name: {component}-build-diagnostics-${{{{ github.sha }}}}-${{{{ github.run_attempt }}}}\n'
                       f'          path: ${{{{ runner.temp }}}}/{component}-build-diagnostics\n'
                       '          if-no-files-found: warn\n'
                       '          retention-days: 2\n')
        workflow = (workflow[:job.start()] + job[0].replace(installer, '', 1).replace(diagnostics, '', 1)
                    + workflow[job.end():])
    if '      - &engineering-job-observation\n' in workflow:
        import engineering_telemetry as bindings
        import hashlib
        policy = config.get('engineering_job_observation', {})
        expected = dict(schema_version=1, workflow_path='.github/workflows/rust.yml',
                        step_name=bindings.STEP, step_anchor='engineering-job-observation',
                        timeout_minutes=1, failure_mode='nonblocking',
                        emitter_sha256=hashlib.sha256(bindings.EMITTER.encode()).hexdigest())
        step = re.search(r'^      - &engineering-job-observation\n.*?(?=^      - |^  [a-z][a-z0-9-]*:|\Z)',
                         workflow, re.M | re.S)
        if policy == expected and step and step[0].rstrip('\n') == bindings.workflow_step().rstrip('\n'):
            workflow = workflow[:step.start()] + workflow[step.end():]
        if policy == expected:
            inline_step = bindings.workflow_step().replace('&engineering-job-observation\n        ', '', 1).rstrip('\n')
            workflow = workflow.replace(inline_step + '\n', '').replace(inline_step, '')
    return workflow


def validate_custody_tools(node):
    if re.search(r'^    container:', node, re.M):
        if (not re.search(r'^    container:\n      image: ghcr\.io/nil-studio/oasis7/ci-build@sha256:[0-9a-f]{64}$',
                          node, re.M)
                or 'gdb --version && gcc --version && pkg-config --version' not in node
                or 'scripts/ci-apt-install.py' in node or 'apt-get ' in node):
            raise ValueError('custody image requires a pinned digest and preinstalled GDB tools')
    elif '-- gdb gcc pkg-config' not in node:
        raise ValueError('custody host runner requires GDB tools')


def validate_workerd_capture(node, summary):
    validate_custody_tools(node)
    run = next((line for line in node.splitlines() if 'ci-custody-platform.py run ' in line), '')
    validate = next((line for line in summary.splitlines() if 'ci-custody-platform.py validate ' in line), '')
    if '--capture-workerd-faults' not in run or '--capture-workerd-faults' not in validate:
        raise ValueError('client-abuse capture must be produced and consumed by the selected run')
    steps = re.findall(r'^      - .*?(?=^      - |\Z)', node, re.M | re.S)
    contracts = [step for step in steps if 'ci-custody-workerd-gdb-contracts.py' in step]
    if (len(contracts) != 1 or 'if: matrix.shard == 0' not in contracts[0]
            or "OASIS7_REQUIRE_GDB_TESTS: '1'" not in contracts[0]
            or '--failfast GdbContracts' not in contracts[0]
            or 'continue-on-error' in contracts[0]):
        raise ValueError('standard GDB process contracts must actually run on the hosted consumer')
    uploads = [step for step in steps if 'name: custody-workerd-fault-' in step]
    if (len(uploads) != 1 or 'if: always()' not in uploads[0]
            or not re.search(r'^        timeout-minutes: 5$', uploads[0], re.M)
            or 'continue-on-error' in uploads[0]
            or 'name: custody-workerd-fault-${{ github.run_id }}-${{ github.run_attempt }}-${{ matrix.shard }}' not in uploads[0]
            or 'overwrite:' in uploads[0]
            or '/workerd-fault/records.jsonl' not in uploads[0]
            or '/workerd-fault/report.json' not in uploads[0]
            or '/workerd-fault-attempt-1/records.jsonl' not in uploads[0]
            or '/workerd-fault-attempt-1/report.json' not in uploads[0]
            or '/client-abuse.integration.test.mjs.log' not in uploads[0]
            or '/client-abuse.integration.test.mjs.attempt-1.log' not in uploads[0]):
        raise ValueError('workerd failure evidence must survive later attempts')


def windows_gate_dependencies(jobs, gate):
    required = set()
    def section(name):
        marker = re.escape(name)
        match = re.search(r'^[ ]*# ' + marker + r'/v1\n(.*?)^[ ]*# ' + marker + r'-end$', gate, re.M | re.S)
        if match is None:
            raise ValueError('missing independent Windows gate section')
        return match[1]
    if 'windows-local-wal' in jobs:
        native = jobs['windows-local-wal']
        wal_gate = section('windows-wal-gate')
        if (not re.search(r'^    needs: \[select, fast-preflight\]$', native, re.M)
                or not re.search(r'^    runs-on: windows-2022$', native, re.M)
                or "always() && !cancelled() && needs.select.result == 'success' && (needs.fast-preflight.result == 'success' || needs.fast-preflight.result == 'skipped') && (needs.select.outputs.run_windows_wal == 'true' || needs.select.outputs.run_windows_cas == 'true' || needs.select.outputs.run_windows_private_fs == 'true')" not in native
                or 'cargo test "${args[@]}" "$filter" -- --test-threads=1' not in native
                or 'cargo clippy "${args[@]}" --tests --no-deps -- -D warnings' not in native):
            raise ValueError('Windows qualification requires the actual native consumer')
        if ("wal = needs.pop('windows-local-wal')" not in wal_gate
                or "wal.get('result') != ('success' if selected_native else 'skipped')" not in wal_gate
                or "outputs.get('tested-sha') != needs['select']['outputs']['tested_sha']" not in wal_gate
                or "re.fullmatch('[1-9][0-9]*', outputs.get('cases', ''))" not in wal_gate):
            raise ValueError('Windows qualification must be independently verified before legacy validation')
        required.add('windows-local-wal')
    if 'windows-client-libraries' in jobs:
        client = jobs['windows-client-libraries']
        client_gate = section('windows-client-gate')
        if (not re.search(r'^    needs: \[select, fast-preflight\]$', client, re.M)
                or not re.search(r'^    runs-on: windows-2022$', client, re.M)
                or "always() && !cancelled() && needs.select.result == 'success' && (needs.fast-preflight.result == 'success' || needs.fast-preflight.result == 'skipped') && needs.select.outputs.run_windows_client == 'true'" not in client
                or 'cargo test "${args[@]}" -- --list' not in client
                or 'cargo test "${args[@]}" -- --test-threads=1' not in client
                or 'cargo clippy -p oasis7_client_storage -p oasis7_game_client_formal_verifier -p oasis7_game_client_formal -p oasis7_game_client_identity -p oasis7_game_client_sdk -p oasis7_game_client --lib --tests --locked --no-deps -- -D warnings' not in client
                or 'cargo clippy -p oasis7_client_cli --test orthogonal_native_sender --bin oasis7_pure_api_client --locked --no-deps -- -D warnings' not in client
                or 'args=(-p "$package" --test orthogonal_native_sender --locked)' not in client
                or "client = needs.pop('windows-client-libraries')" not in client_gate
                or "client.get('result') != ('success' if client_selected == 'true' else 'skipped')" not in client_gate):
            raise ValueError('Windows client qualification requires its real independently checked libraries')
        required.add('windows-client-libraries')
    return required


def validate_candidate_graph(workflow, config):
    jobs = workflow_jobs(workflow)
    jobs = (FULL_JOBS | jobs) if 'required-gate' in jobs else (workflow_jobs(WORKFLOW) | jobs)
    gate = jobs['required-gate']
    dependencies = re.search(r'    needs: \[(.*)\]', gate).group(1).split(', ')
    expected = {'select', *(g.replace('_', '-') for g in config['groups'])}
    retired_zombie_jobs = {
        'command-center', 'consensus', 'viewer-performance-report', 'pixel-world-bridge',
        'codex-agent-config-validation', 'compile-metrics', 'site-quality',
        'doc-checker-contracts', 'cargo-tooling-contracts', 'windows-rollout',
        'macos-package-contract', 'launcher-web', 'operational-contracts',
        'packaging-contracts', 'workspace-support',
    }
    expected -= {job for job in retired_zombie_jobs if job not in jobs}
    if config.get('workspace_support_direct_gate_version') in (1, 2, 3):
        expected.add('workspace-support-other')
    if 'rust-architecture' in jobs or '--rust-baseline-phase checks' in jobs['rust-baseline']:
        if ('rust-architecture' not in jobs or '--rust-baseline-phase checks' not in jobs['rust-baseline']
                or '${{ steps.rust-architecture-handoff.outputs.legacy-needs }}' not in gate):
            raise ValueError('gate dependencies must cover the Rust architecture split')
        expected.add('rust-architecture')
    expected.update(windows_gate_dependencies(jobs, gate))
    if set(dependencies) != expected or len(dependencies) != len(expected):
        raise ValueError('gate dependencies must exactly cover candidate groups')
    if 'always()' not in gate or 'continue-on-error:' in without_optional_dependency_cache_install(workflow, config):
        raise ValueError('failure propagation must remain intact')
    fleet = jobs['fleet-health']
    subcontract_fleet_os = (
        'os: ${{ (fromJSON(needs.select.outputs.plan).fleet_health_subcontracts_version == 1 && '
        'fromJSON(needs.select.outputs.plan).scope != \'full\' && '
        'fromJSON(needs.select.outputs.plan).scope != \'explicit-full\' && '
        'needs.select.outputs.fleet_health_oses != \'\' && '
        'join(fromJSON(needs.select.outputs.fleet_health_oses), \',\') != \'\') && '
        'fromJSON(needs.select.outputs.fleet_health_oses) || '
        '((needs.select.outputs.run_fleet_health == \'true\' || '
        'fromJSON(needs.select.outputs.plan).scope == \'full\' || '
        'fromJSON(needs.select.outputs.plan).scope == \'explicit-full\' || '
        '(fromJSON(needs.select.outputs.plan).contract_job_consolidation_version != 3 && '
        'fromJSON(needs.select.outputs.plan).contract_job_consolidation_version != 4 && '
        'fromJSON(needs.select.outputs.plan).contract_job_consolidation_version != 5 && '
        'fromJSON(needs.select.outputs.plan).contract_job_consolidation_version != 6)) && '
        'fromJSON(\'["ubuntu-24.04","windows-2022"]\') || fromJSON(\'["windows-2022"]\')) }}'
    )
    if (subcontract_fleet_os not in fleet
            or 'runs-on: ${{ matrix.os }}' not in fleet
            or 'fail-fast: false' not in fleet or 'include:' in fleet or 'exclude:' in fleet
            or not re.search(r"if:\s*(?:>-\s*)?runner\.os != 'Windows'", fleet)
            or '--host-smoke' not in fleet
            or 'p2p-public-testnet-package-rollout.test.sh' not in fleet):
        raise ValueError('fleet must run subcontract-sliced hosts when selected, Windows rollout when consolidated, and POSIX cleanup smoke')
    for group in config['groups']:
        job_name = group.replace('_', '-')
        if job_name in retired_zombie_jobs and job_name not in jobs:
            if config.get('contract_job_consolidation_version') in (1, 2, 3, 4, 5, 6) and group in config.get('group_jobs', {}):
                host_job = jobs[config['group_jobs'][group]]
                expected_output = (
                    'needs.select.outputs.run_oasis7_required'
                    if group in ('consensus', 'node') and config.get('native_domain_consolidation_version') == 1
                    else f'needs.select.outputs.run_{group}'
                )
                if expected_output not in host_job.split('    steps:', 1)[0]:
                    raise ValueError(f'host job missing run_{group} for retired consolidated group')
                if group in ('operational_contracts', 'packaging_contracts') and f'required --group "{group}"' not in host_job:
                    raise ValueError(f'host job missing execution for {group}')
            continue
        job = jobs[job_name]
        if group == 'workspace_support':
            if 'workspace-support' in jobs:
                summary = jobs['workspace-support']
                expected_support = ['select', 'workspace-support-legacy', 'workspace-support-other']
                dependencies = re.search(r'    needs: \[(.*)\]', summary).group(1).split(', ')
                if dependencies != expected_support or 'always()' not in summary:
                    raise ValueError('support summary must retain select, legacy, and other dependencies')
                legacy = jobs['workspace-support-legacy']
                header = legacy.split('    steps:', 1)[0]
                if ('fail-fast: false' not in header or 'max-parallel: 2' not in header
                        or 'partition: ${{ fromJSON(needs.select.outputs.workspace_support_partitions) }}' not in header
                        or 'include:' in header or 'exclude:' in header
                        or "workspace_support_partitions: ${{ steps.select.outputs.workspace_support_partitions || '[\"all\"]' }}" not in jobs['select']
                        or 'custody_execution_version != 1' not in header
                        or (config.get('workspace_support_direct_gate_version') in (1, 2)
                            and ('workspace_support_direct_gate_version != 1' not in header
                                 or (config.get('workspace_support_direct_gate_version') == 2
                                     and 'workspace_support_direct_gate_version != 2' not in header)))
                        or '--support-partition "$SUPPORT_PARTITION"' not in legacy):
                    raise ValueError('support legacy must retain every trusted partition and old BASE fallback')
                if config.get('workspace_support_direct_gate_version') == 2 and 'workspace_support_direct_gate_version != 2' not in summary:
                    raise ValueError('direct gate v2 must bypass support summary')
            if ('    needs: [select, fast-preflight]' not in jobs['workspace-support-other']
                    or 'SUPPORT_PARTITION: other' not in jobs['workspace-support-other']
                    or (config.get('workspace_support_direct_gate_version') in (1, 2, 3)
                        and ('workspace_support_direct_gate_version == 1' not in jobs['workspace-support-other']
                             or (config.get('workspace_support_direct_gate_version') in (2, 3)
                                 and 'workspace_support_direct_gate_version == 2' not in jobs['workspace-support-other'])
                             or (config.get('workspace_support_direct_gate_version') == 3
                                 and 'workspace_support_direct_gate_version == 3' not in jobs['workspace-support-other'])))):
                raise ValueError('other support must remain independent of custody builds')
            continue
        if group == 'formal_process':
            if ('always()' not in job or ('ci-formal-plan.py" --selected' not in job and 'execute-lane formal-plan' not in job)
                    or "needs.select.outputs.run_formal_process == 'true'" not in job):
                raise ValueError('formal aggregation must execute when selected or failed and validate results')
            continue
        if config.get('contract_job_consolidation_version') in (1, 2, 3, 4, 5, 6) and group in config.get('group_jobs', {}):
            host_job = jobs[config['group_jobs'][group]]
            if group == 'command_center' and config.get('command_center_offline_version') == 1:
                version_guard = 'fromJSON(needs.select.outputs.plan).command_center_offline_version != 1'
                if version_guard not in job or f'needs.select.outputs.run_{group}' not in host_job:
                    raise ValueError('consolidated contract group must gate legacy job and bind its select output on host job')
            elif group in ('consensus', 'node') and config.get('native_domain_consolidation_version') == 1:
                if group == 'node':
                    version_guard = 'fromJSON(needs.select.outputs.plan).native_domain_consolidation_version != 1'
                    if version_guard not in job:
                        raise ValueError('consolidated contract group must gate legacy job and bind its select output on host job')
                if 'needs.select.outputs.run_oasis7_required' not in host_job:
                    raise ValueError('consolidated contract group must gate legacy job and bind its select output on host job')
            else:
                version_guard = f"fromJSON(needs.select.outputs.plan).contract_job_consolidation_version != {config['contract_job_consolidation_version']}"
                if version_guard not in job or f'needs.select.outputs.run_{group}' not in host_job:
                    raise ValueError('consolidated contract group must gate legacy job and bind its select output on host job')
        if ("needs.select.result == 'success'" not in job
                or "fromJSON(needs.select.outputs.plan).scope == 'full'" not in job):
            raise ValueError('group requires successful select and full migration fallback')
        if group not in ('fleet_health', 'oasis7_required', 'workspace_support') and 'strategy:' in job:
            raise ValueError('ordinary groups must not have singleton matrices')
        if group == 'oasis7_required':
            strategy = ('    strategy:\n      fail-fast: false\n      matrix:\n'
                        '        partition: ${{ fromJSON(needs.select.outputs.ordinary_partitions) }}\n')
            header = job.split('    steps:', 1)[0]
            if (strategy not in header or 'include:' in header or 'exclude:' in header
                    or "ordinary_partitions: ${{ steps.select.outputs.ordinary_partitions || '[\"all\"]' }}" not in jobs['select']
                    or 'ORDINARY_PARTITION: ${{ matrix.partition }}' not in job
                    or '--ordinary-partition "$ORDINARY_PARTITION"' not in job):
                raise ValueError('ordinary matrix must preserve the complete trusted partition inventory and legacy all fallback')
        if group == 'command_center' and 'uses: ./.github/workflows/command-center.yml' not in job:
            raise ValueError('Command Center checks must execute through the reusable workflow')
        if 'ci-authority' in job and group != 'workflow_governance':
            raise ValueError('execution must use candidate checkout')
        if group == 'workflow_governance' and (
                ('python3 "$RUNNER_TEMP/ci-authority/ci-python-control-contracts.py" run' not in job
                 and '"$RUNNER_TEMP/ci-authority/trusted_baseline_contracts.py"' not in job)
                or 'bash ./scripts/ci-tests.sh required --group "workflow_governance"' not in job):
            raise ValueError('trusted Python assertions and candidate governance must both execute')
        if group in ('operational_contracts', 'packaging_contracts'):
            if f'needs.select.outputs.run_{group}' not in job:
                raise ValueError(f'{group} must bind its exact select output run_{group}')
            if f'bash ./scripts/ci-tests.sh required --group "{group}"' not in job:
                raise ValueError(f'{group} must execute its exact driver group {group}')
    return True


class WorkflowCorePart14(unittest.TestCase):
    def test_formal_build_diagnostics_are_optional_without_hiding_required_failures(self):
        for component, suffix in itertools.product(('debug', 'endpoint'), ('', '-trusted')):
            job = JOBS[f'formal-{component}-build{suffix}']
            build = job.split(f'      - name: Build and archive formal-{component} component\n', 1)[1].split('      - ', 1)[0]
            self.assertIn(f'--build-diagnostics "$RUNNER_TEMP/formal-{component}-build-diagnostics"', build)
            self.assertNotIn('continue-on-error:', build)
            self.assertNotIn('|| true', build)
            upload = job.split(f'      - name: Upload formal-{component} build diagnostics\n', 1)[1].split('      - ', 1)[0]
            self.assertIn('        if: always()\n', upload)
            self.assertIn('        continue-on-error: true\n', upload)
            self.assertIn(f'          path: ${{{{ runner.temp }}}}/formal-{component}-build-diagnostics\n', upload)
            self.assertIn(f'          name: formal-{component}-build-diagnostics-${{{{ github.sha }}}}-${{{{ github.run_attempt }}}}\n', upload)
            self.assertIn('          if-no-files-found: warn\n', upload)
        self.assertTrue(validate_candidate_graph(WORKFLOW, CONFIG))
        mutations = (
            (WORKFLOW, WORKFLOW.replace('      - name: Build and archive formal-debug component\n',
                             '      - name: Build and archive formal-debug component\n        continue-on-error: true\n', 1)),
            (FULL_WORKFLOW, FULL_WORKFLOW.replace('      - name: Merge and pack formal process dependencies\n',
                             '      - name: Merge and pack formal process dependencies\n        continue-on-error: true\n', 1)),
            (WORKFLOW, WORKFLOW.replace('      - name: Upload formal-debug build diagnostics\n        if: always()\n',
                             '      - name: Upload formal-debug build diagnostics\n        if: success()\n', 1)),
            (WORKFLOW, WORKFLOW.replace('          path: ${{ runner.temp }}/formal-debug-build-diagnostics\n',
                             '          path: ${{ runner.temp }}/formal-debug-tests.tar.gz\n', 1)),
        )
        for base_workflow, workflow in mutations:
            self.assertNotEqual(workflow, base_workflow, 'failure-propagation mutation did not change the workflow')
            with self.assertRaisesRegex(ValueError, 'failure propagation'):
                validate_candidate_graph(workflow, CONFIG)

    def test_gate_is_last_and_all_groups_are_dependencies(self):
        gate = JOBS['required-gate']
        dependencies = re.search(r'    needs: \[(.*)\]', gate).group(1).split(', ')
        expected_gate = {'select', *(g.replace('_', '-') for g in CONFIG['groups'])}
        retired_zombie_jobs = {
            'command-center', 'consensus', 'viewer-performance-report', 'pixel-world-bridge',
            'codex-agent-config-validation', 'compile-metrics', 'site-quality',
            'doc-checker-contracts', 'cargo-tooling-contracts', 'windows-rollout',
            'macos-package-contract', 'launcher-web', 'operational-contracts',
            'packaging-contracts', 'workspace-support',
        }
        expected_gate -= {job for job in retired_zombie_jobs if job not in JOBS}
        if CONFIG.get('workspace_support_direct_gate_version') in (1, 2, 3):
            expected_gate.add('workspace-support-other')
        if 'rust-architecture' in JOBS:
            expected_gate.add('rust-architecture')
        expected_gate.update(windows_gate_dependencies(JOBS, gate))
        self.assertEqual(set(dependencies), expected_gate)
        self.assertIn('always()', gate)
        self.assertTrue('ci-required-result.py' in gate or 'verify-gate' in gate)
        for group in CONFIG['groups']:
            job_name = group.replace('_', '-')
            if job_name in retired_zombie_jobs and job_name not in JOBS:
                continue
            job = JOBS[job_name]
            if group == 'formal_process':
                self.assertIn('always()', job)
                self.assertIn('needs: [select, formal-test-build, formal-test-build-trusted, formal-process-tests]', job)
                continue
            if group == 'workspace_support':
                self.assertTrue(validate_candidate_graph(WORKFLOW, CONFIG))
                continue
            preflight_groups = {
                'rust_baseline', 'node', 'distfs', 'net', 'launcher_web', 'scenario_regression',
                'viewer_js_required', 'fleet_health',
            }
            allowed = (
                ('needs: [select, oasis7-test-build-candidate, oasis7-test-build-trusted]',
                 'needs: [select, fast-preflight, oasis7-test-build-candidate, oasis7-test-build-trusted]')
                if group == 'oasis7_required'
                else (('needs: [select, fast-preflight]',)
                      if group in preflight_groups else ('needs: select',))
            )
            self.assertTrue(any(dep in job for dep in allowed), (group, allowed))
            self.assertIn(f"needs.select.outputs.run_{group} == 'true'", job)
            self.assertIn("needs.select.result == 'success'", job)
            self.assertIn("fromJSON(needs.select.outputs.plan).scope == 'full'", job)
            if group not in ('fleet_health', 'oasis7_required', 'workspace_support'):
                self.assertNotIn('strategy:', job)
            if group != 'workflow_governance':
                self.assertNotIn('ci-authority', job)
        self.assertNotIn('needs: required-gate', WORKFLOW)
        self.assertNotIn('continue-on-error:', without_optional_dependency_cache_install(WORKFLOW))
        self.assertNotIn('paths-ignore:', WORKFLOW)

    def test_candidate_graph_rejects_missing_dependencies_platforms_and_failure_swallowing(self):
        self.assertTrue(validate_candidate_graph(WORKFLOW, CONFIG))
        mutations = [(WORKFLOW, WORKFLOW.replace(', fleet-health', '', 1)),
                     (WORKFLOW, WORKFLOW.replace('["ubuntu-24.04","windows-2022"]', '["ubuntu-24.04"]')),
                     (WORKFLOW, WORKFLOW.replace('    runs-on: ${{ matrix.os }}', '    runs-on: windows-2022')),
                     (WORKFLOW, WORKFLOW.replace('      fail-fast: false', '      continue-on-error: true')),
                     (WORKFLOW, WORKFLOW.replace('scripts/ci-rust-cache-admission.py install', 'scripts/ci-tests.sh full')),
                     (WORKFLOW, WORKFLOW.replace("          github.job == 'formal-debug-build-trusted' && github.ref",
                                      "          github.job != 'formal-debug-build-trusted' && github.ref", 1)),
                     (FULL_WORKFLOW, FULL_WORKFLOW.replace('      - name: Run full test tier\n',
                                      '      - name: Run full test tier\n        continue-on-error: true\n', 1)),
                     (WORKFLOW, WORKFLOW.replace(' --host-smoke', '')),
                     (WORKFLOW, WORKFLOW.replace('    if: always()', '    if: success()')),
                     (WORKFLOW, WORKFLOW.replace("fromJSON(needs.select.outputs.plan).scope == 'full'", 'false')),
                     (WORKFLOW, WORKFLOW.replace('needs.select.outputs.run_operational_contracts', 'needs.select.outputs.run_other_contracts', 1)),
                     (WORKFLOW, WORKFLOW.replace('needs.select.outputs.run_packaging_contracts', 'needs.select.outputs.run_other_contracts')),
                     (WORKFLOW, WORKFLOW.replace('required --group "operational_contracts"', 'required --group "other_contracts"', 1)),
                     (WORKFLOW, WORKFLOW.replace('required --group "packaging_contracts"', 'required --group "other_contracts"'))]
        self.assertEqual(windows_gate_dependencies({}, ''), set())
        if 'windows-local-wal' in JOBS:
            mutations.extend((WORKFLOW, WORKFLOW.replace(before, after, 1)) for before, after in (
                (', windows-local-wal', ''),
                (', windows-local-wal', ', windows-local-wal, unrelated-extra'),
                ('  windows-local-wal:\n', '  unrelated-extra:\n'),
                ("wal = needs.pop('windows-local-wal')", "wal = needs['windows-local-wal']"),
                ("wal.get('result') != ('success' if selected_native else 'skipped')", "False"),
                ("outputs.get('tested-sha') != needs['select']['outputs']['tested_sha']", "False"),
                ("re.fullmatch('[1-9][0-9]*', outputs.get('cases', ''))", "True"),
            ))
            native = JOBS['windows-local-wal']
            mutations.extend((WORKFLOW, WORKFLOW.replace(native, native.replace(before, after, 1), 1))
                             for before, after in (('runs-on: windows-2022', 'runs-on: ubuntu-24.04'),
                                                   ('always() && !cancelled() && ', '')))
        if 'windows-client-libraries' in JOBS:
            mutations.extend((WORKFLOW, WORKFLOW.replace(before, after, 1)) for before, after in (
                (', windows-client-libraries]', ']'),
                (', windows-client-libraries]', ', windows-client-libraries, unrelated-extra]'),
                ('  windows-client-libraries:\n', '  unrelated-extra:\n'),
                ("client = needs.pop('windows-client-libraries')", "client = needs['windows-client-libraries']"),
                ("client.get('result') != ('success' if client_selected == 'true' else 'skipped')", 'False'),
            ))
            client = JOBS['windows-client-libraries']
            mutations.extend((WORKFLOW, WORKFLOW.replace(client, client.replace(before, after, 1), 1))
                             for before, after in (('runs-on: windows-2022', 'runs-on: ubuntu-24.04'),
                                                   ('always() && !cancelled() && ', ''),
                                                   ('needs: [select, fast-preflight]', 'needs: select')))
        for base_workflow, workflow in mutations:
            self.assertNotEqual(workflow, base_workflow, 'mutation must exercise the current workflow')
            with self.subTest(workflow=workflow[-100:]), self.assertRaises(ValueError):
                validate_candidate_graph(workflow, CONFIG)
        new_config = dict(CONFIG, groups=[*CONFIG['groups'], 'new_group'])
        with self.assertRaises(ValueError):
            validate_candidate_graph(WORKFLOW, new_config)


def validate_postgres_service(workflow):
    job = workflow_jobs(workflow)['distfs']
    service = re.search(r'^    services:\n(.*?)^    defaults:', job, re.M | re.S)
    if service is None:
        raise ValueError('PostgreSQL service missing')
    expected = ('postgres:17.12-trixie@sha256:'
                '97fb53376be3e4fb1a8a61421daa69dcc3bf2fa39bda3259f5245f9a455af1a9')
    if (f'image: {expected}\n' not in service[1]
            or 'POSTGRES_HOST_AUTH_METHOD: trust' not in service[1]
            or 'pg_isready -U postgres -d postgres' not in service[1]
            or re.search(r'ports:|volumes:|privileged|network.host|docker.sock', service[1])):
        raise ValueError('PostgreSQL service identity or isolation changed')
    steps = re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
    runners = [step for step in steps if 'name: Run trusted PostgreSQL acceptance' in step]
    if len(runners) != 1 or re.search(r'^\s+(if|continue-on-error):', runners[0], re.M):
        raise ValueError('PostgreSQL required runner missing or bypassed')
    step = runners[0]
    for required in (
        'set -euo pipefail', 'selection="$RUNNER_TEMP/selection.json"',
        "policy = json.load(open(sys.argv[1]))['policy_sha']",
        'git show "$policy:scripts/ci_process_runner.py" > "$authority/ci_process_runner.py"',
        'if git cat-file -e "$policy:scripts/ci-postgres.py" 2>/dev/null; then',
        'git show "$policy:scripts/ci-postgres.py" > "$authority/ci-postgres.py"',
        'cp scripts/ci-postgres.py "$authority/ci-postgres.py"',
        'python3 "$authority/ci-postgres.py" --repo-root "$GITHUB_WORKSPACE" --plan "$selection"',
    ):
        if required not in step:
            raise ValueError('PostgreSQL trusted source execution changed')


class PostgresServiceContract(unittest.TestCase):
    def test_real_service_and_policy_bound_runner_are_mandatory(self):
        postgres_tests = {'scripts/ci-postgres.test.py',
                          'scripts/tests/ci-postgres.test.py'}
        self.assertEqual(len(set(CONFIG['workflow_governance_python_tests']) & postgres_tests), 1)
        validate_postgres_service(RAW_WORKFLOW)
        mutations = [
            ('    services:\n      postgres:', '    missing-services:\n      postgres:'),
            ('image: postgres:17.12-trixie@sha256:', 'image: postgres:latest@sha256:'),
            ('          POSTGRES_DB: postgres', '          POSTGRES_DB: postgres\n        ports: [5432:5432]'),
            ('      - name: Run trusted PostgreSQL acceptance', '      - name: Run trusted PostgreSQL acceptance\n        if: false'),
            ('git show "$policy:scripts/ci-postgres.py"', 'git show "HEAD:scripts/ci-postgres.py"'),
            ('python3 "$authority/ci-postgres.py" --repo-root', 'true # --repo-root'),
        ]
        for before, after in mutations:
            with self.subTest(before=before), self.assertRaisesRegex(ValueError, 'PostgreSQL'):
                self.assertIn(before, RAW_WORKFLOW)
                validate_postgres_service(RAW_WORKFLOW.replace(before, after))



# Pin only the trusted feature-policy execution contract. Candidate workflow
# changes must not disable it, substitute candidate authority or swallow errors.
# A deliberate migration first evolves the fixed trusted BASE contract.
FEATURE_GATE_STEP = "      - name: Enforce trusted workspace Cargo Feature policy\n        env:\n          POLICY_SHA: ${{ needs.select.outputs.policy_sha }}\n          TESTED_SHA: ${{ needs.select.outputs.tested_sha }}\n        run: |\n          set -euo pipefail\n          [[ \"$POLICY_SHA\" =~ ^[0-9a-f]{40}$ ]]\n          [[ \"$TESTED_SHA\" =~ ^[0-9a-f]{40}$ ]]\n          authority=\"$(mktemp -d \"$RUNNER_TEMP/feature-policy.XXXXXX\")\"\n          trap 'rm -rf -- \"$authority\"' EXIT\n          git show \"${POLICY_SHA}:scripts/cargo-dev-architecture.json\" >\"$authority/rules.json\"\n          if python3 -I -c 'import json,sys; sys.exit(0 if \"feature_policy\" in json.load(open(sys.argv[1])) else 1)' \"$authority/rules.json\"; then\n            git show \"${POLICY_SHA}:scripts/cargo-dev-architecture.py\" >\"$authority/checker.py\"\n          else\n            # One-time bootstrap; the checker rejects all Cargo input changes\n            # and requires the seeded active facts to exactly match Cargo.\n            cp scripts/cargo-dev-architecture.py \"$authority/checker.py\"\n          fi\n          python3 -I \"$authority/checker.py\" --repo-root \"$GITHUB_WORKSPACE\" --check-feature-policy --plan-file \"$RUNNER_TEMP/selection.json\"\n"


NATIVE_FEATURE_GATE_STEP = "      - name: Enforce trusted workspace Cargo Feature policy\n        env:\n          POLICY_SHA: ${{ needs.select.outputs.policy_sha }}\n          TESTED_SHA: ${{ needs.select.outputs.tested_sha }}\n        run: |\n          set -euo pipefail\n          [[ \"$POLICY_SHA\" =~ ^[0-9a-f]{40}$ ]]\n          [[ \"$TESTED_SHA\" =~ ^[0-9a-f]{40}$ ]]\n          git cat-file -e \"${POLICY_SHA}:scripts/cargo-dev-architecture.json\"\n          oasis7_ci_bin=\"${OASIS7_CI_BIN:-/opt/oasis7-ci/1.2.0/bin/oasis7-ci}\"\n          [[ -x \"$oasis7_ci_bin\" ]]\n          \"$oasis7_ci_bin\" check-graph --repo-root \"$GITHUB_WORKSPACE\" --check-feature-policy --architecture-rules scripts/cargo-dev-architecture.json --plan-file \"$RUNNER_TEMP/selection.json\"\n"


NATIVE_FEATURE_GATE_STEP_RE = re.compile(
    re.escape(NATIVE_FEATURE_GATE_STEP).replace(
        re.escape('/opt/oasis7-ci/1.2.0/bin/oasis7-ci'),
        r'/opt/oasis7-ci/[0-9]+\.[0-9]+\.[0-9]+/bin/oasis7-ci',
    )
)


def _matched_feature_gate_step(architecture):
    if FEATURE_GATE_STEP in architecture:
        return FEATURE_GATE_STEP
    m = NATIVE_FEATURE_GATE_STEP_RE.search(architecture)
    return m.group(0) if m else None


def validate_trusted_feature_gate(workflow):
    jobs = workflow_jobs(workflow)
    architecture = jobs.get('rust-architecture', '')
    matched_step = _matched_feature_gate_step(architecture)
    if (architecture.count('      - name: Enforce trusted workspace Cargo Feature policy\n') != 1
            or matched_step is None
            or architecture.index(matched_step) > architecture.index('      - name: Execute selected architecture profiles')
            or "needs.select.outputs.run_rust_architecture == 'true'" not in architecture
            or 'continue-on-error:' in architecture
            or not re.search(r'^    needs: \[select, fast-preflight\]$', architecture, re.M)):
        raise ValueError('trusted workspace Feature gate is missing or bypassable')
    gate = jobs.get('explicit-full-gate' if 'explicit-full-gate' in jobs else 'required-gate', '')
    if ("architecture = needs.pop('rust-architecture')" not in gate
            or "architecture['result'] != expected_result" not in gate):
        raise ValueError('required gate must consume the architecture result')


class TrustedWorkspaceFeatureGateTests(unittest.TestCase):
    def test_rust_cache_preparation_reads_the_trusted_policy_in_isolated_python(self):
        for jobs in (workflow_jobs(WORKFLOW), FULL_JOBS):
            for name in ('rust-baseline', 'rust-architecture'):
                with self.subTest(job=name):
                    job = jobs[name]
                    trusted = 'git show "${POLICY_SHA}:scripts/ci-rust-cache-toolchains.py" |'
                    self.assertIn('POLICY_SHA: ${{ needs.select.outputs.policy_sha }}', job)
                    self.assertIn(trusted, job)
                    self.assertIn('python3 -I - "$RUST_TOOLCHAIN" "$OASIS7_WASM_TOOLCHAIN"', job)
                    self.assertLess(job.index(trusted), job.index('uses: Swatinem/rust-cache@'))

    def test_trusted_workspace_feature_gate_cannot_be_removed_or_bypassed(self):
        for filename in ('rust.yml', 'rust-full.yml'):
            with self.subTest(workflow=filename):
                raw = (ROOT / '.github/workflows' / filename).read_text()
                validate_trusted_feature_gate(raw)
                active_step = _matched_feature_gate_step(workflow_jobs(raw)['rust-architecture'])
                self.assertIsNotNone(active_step)
                authority_line = ('git show "${POLICY_SHA}:scripts/cargo-dev-architecture.py"'
                                  if active_step == FEATURE_GATE_STEP
                                  else 'git cat-file -e "${POLICY_SHA}:scripts/cargo-dev-architecture.json"')
                untrusted_line = authority_line.replace('git show "${POLICY_SHA}:', 'cat ').replace('git cat-file -e "${POLICY_SHA}:', 'test -f ')
                for changed in (
                        raw.replace(active_step, '', 1),
                        raw.replace(active_step,
                                    active_step.replace('        env:\n',
                                                        '        if: false\n        env:\n', 1), 1),
                        raw.replace(active_step,
                                    active_step.replace('        env:\n',
                                                        '        continue-on-error: true\n        env:\n', 1), 1),
                        raw.replace(active_step,
                                    active_step.replace(authority_line, untrusted_line), 1)):
                    self.assertNotEqual(raw, changed)
                    with self.assertRaises(ValueError):
                        validate_trusted_feature_gate(changed)


if __name__ == '__main__':
    unittest.main()
