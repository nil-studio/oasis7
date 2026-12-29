#!/usr/bin/env python3
"""Self-contained core workflow operational, telemetry, toolchain, and wasm matrix contract tests (part 4)."""
import hashlib
import itertools
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import textwrap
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
JOBS = workflow_jobs(WORKFLOW)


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


def validate_candidate_graph(workflow, config):
    jobs = workflow_jobs(workflow)
    gate = jobs['required-gate']
    dependencies = re.search(r'    needs: \[(.*)\]', gate).group(1).split(', ')
    expected = {'select', *(g.replace('_', '-') for g in config['groups'])}
    if config.get('workspace_support_direct_gate_version') in (1, 2):
        expected.add('workspace-support-other')
    if config.get('workspace_support_direct_gate_version') == 2:
        expected.update(('custody-native-contracts', 'custody-native', 'custody-wasm-production', 'custody-node'))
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
        job = jobs[group.replace('_', '-')]
        if group == 'workspace_support':
            summary = jobs['workspace-support']
            expected_support = ['select', 'workspace-support-legacy', 'workspace-support-other',
                                'custody-native-contracts', 'custody-native',
                                'custody-wasm-production', 'custody-node']
            dependencies = re.search(r'    needs: \[(.*)\]', summary).group(1).split(', ')
            if (dependencies != expected_support or 'always()' not in summary
                    or 'ci-custody-platform.py validate' not in summary
                    or 'pattern: custody-node-${{ github.run_id }}-*' not in summary):
                raise ValueError('support summary must validate every selected producer and complete Node inventory')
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
            node = jobs['custody-node']
            validate_workerd_capture(node, summary)
            if ('fail-fast: false' not in node or 'max-parallel: 4' not in node
                    or 'custody_node_shards' not in node or 'exclude:' in node or 'include:' in node
                    or 'ci-custody-platform.py restore' not in node or 'ci-custody-platform.py run' not in node
                    or 'if: matrix.shard == 0' not in node or 'npm run test:types' not in node
                    or 'needs: [select, custody-native, custody-wasm-production]' not in node
                    or 'name: ${{ needs.custody-wasm-production.outputs.approval_artifact }}' not in node):
                raise ValueError('custody must run the complete trusted file shards and TypeScript consumer')
            proof = jobs['custody-native-contracts']
            if ('    needs: [select, fast-preflight]\n' not in proof or 'custody_execution_version == 1' not in proof
                    or 'verify.sh --stage native-contracts' not in proof
                    or 'RUSTUP_TOOLCHAIN: ${{ env.RUST_TOOLCHAIN }}' not in proof
                    or 'custody-native-contracts' in node):
                raise ValueError('native proof must remain required without blocking artifact consumers')
            if config.get('custody_policy_tests_version') == 1:
                policy_step = next((step for step in re.findall(r'^      - .*?(?=^      - |\Z)', proof, re.M | re.S)
                                    if 'name: Execute complete custody policy targets' in step), '')
                if ('if: fromJSON(needs.select.outputs.plan).custody_policy_tests_version == 1' not in policy_step
                        or 'ci-custody-platform.py policy-tests --plan "$RUNNER_TEMP/selection.json"' not in policy_step
                        or 'CUSTODY_SELECTION_SHA256: ${{ fromJSON(needs.select.outputs.plan).selection_sha256 }}' not in policy_step
                        or any('OASIS7_SUPPORT_' + key.upper() + ': ${{ needs.select.outputs.' + key + ' }}' not in policy_step
                               for key in ('source_sha', 'tested_sha', 'policy_sha'))
                        or 'name: ${{ needs.select.outputs.selection_artifact }}' not in proof
                        or 'path: ${{ runner.temp }}' not in proof):
                    raise ValueError('custody policy changes must execute the complete native target expansion')
            wasm_step = next((step for step in re.findall(r'^      - .*?(?=^      - |\Z)', proof, re.M | re.S)
                              if 'name: Execute complete custody WASM compile proofs' in step), '')
            if ('if: fromJSON(needs.select.outputs.plan).custody_compile_proof_version == 1' not in wasm_step
                    or 'CUSTODY_COMPONENT: wasm-contracts' not in wasm_step
                    or 'ci-custody-platform.py stage' not in wasm_step
                    or 'verify.sh --stage "$stage"' not in wasm_step
                    or 'run_worker_wasm_compile_profiles' not in wasm_step
                    or 'CUSTODY_SELECTION_SHA256: ${{ fromJSON(needs.select.outputs.plan).selection_sha256 }}' not in wasm_step
                    or 'actions/upload-artifact' in proof
                    or 'custody-wasm-contracts' in jobs
                    or 'custody-wasm-approval' in jobs):
                raise ValueError('WASM proof must preserve selected compile checks without blocking Node consumers')
            for component in ('native', 'wasm-production'):
                producer = jobs['custody-' + component]
                if ('    needs: [select, fast-preflight]' not in producer
                        or 'custody_execution_version == 1' not in producer
                        or 'CUSTODY_COMPONENT: ' + component not in producer
                        or 'verify.sh --stage "$stage"' not in producer
                        or 'ci-custody-platform.py stage' not in producer
                        or 'CUSTODY_SELECTION_SHA256: ${{ fromJSON(needs.select.outputs.plan).selection_sha256 }}' not in producer
                        or 'run_worker_wasm_compile_profiles' not in producer
                        or 'ci-custody-platform.py pack' not in producer):
                    raise ValueError('custody producer must preserve every verification stage')
                uploads = [step for step in re.findall(r'^      - .*?(?=^      - |\Z)', producer, re.M | re.S)
                           if 'uses: actions/upload-artifact@' in step]
                expected_bundles = ([('steps.bundle.outputs.artifact', 'custody-bundle')]
                                    if component == 'native'
                                    else [('steps.bundle.outputs.artifact', 'custody-bundle'),
                                          ('steps.approval-bundle.outputs.artifact', 'custody-approval-bundle')])
                if component == 'wasm-production' and (
                        producer.count('CUSTODY_COMPONENT: wasm-approval') != 2
                        or 'approval_artifact: ${{ steps.approval-bundle.outputs.artifact }}' not in producer):
                    raise ValueError('custody WASM producer must build and pack both production and approval components')
                if len(uploads) != len(expected_bundles):
                    raise ValueError('custody upload must preserve every manifest file from the isolated bundle')
                for upload, (artifact_expr, bundle_dir) in zip(uploads, expected_bundles):
                    if (f'\n          name: ${{{{ {artifact_expr} }}}}\n' not in upload
                            or f'\n          path: ${{{{ runner.temp }}}}/{bundle_dir}\n' not in upload
                            or '\n          include-hidden-files: true\n' not in upload
                            or '\n          compression-level: 0\n' not in upload
                            or '\n          if-no-files-found: error\n' not in upload
                            or '\n          retention-days: 7\n' not in upload):
                        raise ValueError('custody upload must preserve every manifest file from the isolated bundle')
            if ('    needs: [select, fast-preflight]' not in jobs['workspace-support-other']
                    or 'SUPPORT_PARTITION: other' not in jobs['workspace-support-other']
                    or (config.get('workspace_support_direct_gate_version') in (1, 2)
                        and ('workspace_support_direct_gate_version == 1' not in jobs['workspace-support-other']
                             or (config.get('workspace_support_direct_gate_version') == 2
                                 and 'workspace_support_direct_gate_version == 2' not in jobs['workspace-support-other'])))):
                raise ValueError('other support must remain independent of custody builds')
            if (config.get('workspace_support_direct_gate_version') == 2
                    and ('workspace_support_direct_gate_version != 2' not in summary
                         or 'ci-custody-platform.py" validate' not in jobs['required-gate'])):
                raise ValueError('direct gate v2 must bypass support summary and validate custody in required-gate')
            continue
        if group == 'formal_process':
            if ('always()' not in job or ('ci-formal-plan.py" --selected' not in job and 'execute-lane formal-plan' not in job)
                    or "needs.select.outputs.run_formal_process == 'true'" not in job):
                raise ValueError('formal aggregation must execute when selected or failed and validate results')
            continue
        if config.get('contract_job_consolidation_version') in (1, 2, 3, 4, 5) and group in config.get('group_jobs', {}):
            host_job = jobs[config['group_jobs'][group]]
            if group == 'command_center' and config.get('command_center_offline_version') == 1:
                version_guard = 'fromJSON(needs.select.outputs.plan).command_center_offline_version != 1'
            else:
                version_guard = f"fromJSON(needs.select.outputs.plan).contract_job_consolidation_version != {config['contract_job_consolidation_version']}"
            if (version_guard not in job
                    or f'needs.select.outputs.run_{group}' not in host_job):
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


class WorkflowCorePart4(unittest.TestCase):
    def test_local_cargo_contract_regressions_execute_and_propagate_failures(self):
        driver = (ROOT / 'scripts/ci-tests.sh').read_text()
        names = ('run_packaging_artifact_contract_tests', 'run_packaging_contract_tests',
                 'run_operational_identity_contract_tests', 'run_operational_node_contract_tests',
                 'run_operational_contract_tests')
        functions = '\n'.join(re.search(r'^' + name + r'\(\) \{\n.*?^\}', driver, re.M | re.S).group()
                              for name in names)
        setup = 'set -euo pipefail\nrun_provider_remote_https_smoke() { :; }\n'
        setup += 'run() { echo "$*"; if [[ -n "$FAIL_TEST" && "$*" == *"$FAIL_TEST"* ]]; then return 37; fi; }\n'
        calls = '\nrun_operational_contract_tests\nrun_packaging_contract_tests\necho contracts-complete\n'
        tests = ('traffic-monitor-summary.test.sh', 'build-wasm-module.test.sh')
        for failing in ('', *tests):
            result = subprocess.run(['bash', '-c', setup + functions + calls], text=True,
                                    capture_output=True, env=dict(os.environ, FAIL_TEST=failing))
            if failing:
                self.assertEqual(result.returncode, 37, result.stdout + result.stderr)
                self.assertNotIn('contracts-complete', result.stdout)
            else:
                self.assertEqual(result.returncode, 0, result.stderr)
                for test in tests:
                    self.assertEqual(result.stdout.count('./scripts/tests/' + test), 1, result.stdout)

    def test_operational_contracts_parallel_pool_and_adapter_shards(self):
        driver = (ROOT / 'scripts/ci-tests.sh').read_text()
        names = ('run_operational_identity_contract_tests', 'run_operational_node_contract_tests',
                 'run_operational_contract_tests')
        functions = '\n'.join(re.search(r'^' + name + r'\(\) \{\n.*?^\}', driver, re.M | re.S).group()
                              for name in names)
        with tempfile.TemporaryDirectory() as temporary:
            active_dir = Path(temporary) / 'active'
            active_dir.mkdir()
            max_seen = Path(temporary) / 'max_seen'
            setup = (
                'set -euo pipefail\n'
                'run_provider_remote_https_smoke() { run ./scripts/smoke-a.test.sh; }\n'
                f'run() {{\n'
                f'  local marker="{active_dir}/$$.$BASHPID"\n'
                f'  : >"$marker"\n'
                f'  local count\n'
                f'  count=$(ls -1 "{active_dir}" | wc -l)\n'
                f'  printf "%s\\n" "$count" >>"{max_seen}"\n'
                f'  sleep 0.05\n'
                f'  rm -f "$marker"\n'
                f'  echo "OUT:$*"\n'
                f'  echo "ERR:$*" >&2\n'
                f'  if [[ -n "${{FAIL_TEST:-}}" && "$*" == *"$FAIL_TEST"* ]]; then return 41; fi\n'
                f'}}\n'
            )
            ok = subprocess.run(
                ['bash', '-c', setup + functions + '\nrun_operational_contract_tests\n'],
                text=True, capture_output=True,
                env=dict(os.environ, OASIS7_OPERATIONAL_CONTRACT_JOBS='4', FAIL_TEST=''),
            )
            self.assertEqual(ok.returncode, 0, ok.stderr)
            peaks = [int(line.strip()) for line in max_seen.read_text().splitlines() if line.strip()]
            self.assertGreaterEqual(max(peaks), 2)
            adapter_subsuites = sorted(
                (ROOT / 'scripts/tests').glob('p2p-public-testnet-full-network-clean-room-adapter*.test.py')
            )
            self.assertGreaterEqual(len(adapter_subsuites), 2)
            for subsuite in adapter_subsuites:
                self.assertIn(
                    f'OUT:python3 ./scripts/tests/{subsuite.name}',
                    ok.stdout,
                )
            self.assertNotIn('--shard', ok.stdout)
            self.assertIn('OUT:./scripts/smoke-a.test.sh', ok.stdout)
            self.assertIn('ERR:./scripts/smoke-a.test.sh', ok.stderr)

            failed = subprocess.run(
                ['bash', '-c', setup + functions + '\nrun_operational_contract_tests\necho never\n'],
                text=True, capture_output=True,
                env=dict(os.environ, OASIS7_OPERATIONAL_CONTRACT_JOBS='4',
                         FAIL_TEST='traffic-monitor-summary.test.sh'),
            )
            self.assertEqual(failed.returncode, 41, failed.stdout + failed.stderr)
            self.assertNotIn('never', failed.stdout)

            max_seen.write_text('')
            serial = subprocess.run(
                ['bash', '-c', setup + functions + '\nrun_operational_contract_tests\n'],
                text=True, capture_output=True,
                env={k: v for k, v in dict(os.environ, OASIS7_LOCAL_CHECK='1', FAIL_TEST='').items()
                     if k != 'OASIS7_OPERATIONAL_CONTRACT_JOBS'},
            )
            self.assertEqual(serial.returncode, 0, serial.stderr)
            serial_peaks = [int(line.strip()) for line in max_seen.read_text().splitlines() if line.strip()]
            self.assertEqual(max(serial_peaks), 1)

        import importlib.util

        def _flatten(suite):
            cases = []
            for item in suite:
                if isinstance(item, unittest.TestSuite):
                    cases.extend(_flatten(item))
                else:
                    cases.append(item)
            return cases

        discovered_ids: list[str] = []
        subsuite_loader = unittest.TestLoader()
        for idx, subsuite in enumerate(adapter_subsuites):
            mod_name = f'clean_room_adapter_subsuite_mod_{idx}'
            spec = importlib.util.spec_from_file_location(mod_name, subsuite)
            mod = importlib.util.module_from_spec(spec)
            sys.modules[mod_name] = mod
            try:
                spec.loader.exec_module(mod)
                loaded = subsuite_loader.loadTestsFromModule(mod)
                cases = _flatten(loaded)
            finally:
                sys.modules.pop(mod_name, None)
            self.assertTrue(cases, f'no tests discovered in {subsuite.name}')
            self.assertFalse(
                any(case.__class__.__name__ == '_FailedTest' for case in cases),
                f'failed test discovery in {subsuite.name}',
            )
            for case in cases:
                discovered_ids.append(case.id().removeprefix(f'{mod_name}.'))
        self.assertEqual(len(discovered_ids), len(set(discovered_ids)), 'duplicate test ids across adapter subsuites')

    def test_doc_checker_and_compile_metrics_contracts_use_parallel_pool(self):
        driver = (ROOT / 'scripts/ci-tests.sh').read_text()
        names = (
            'run_parallel_contract_commands',
            'run_doc_checker_contract_tests',
            'run_procedural_doc_contract',
            'run_system_design_traceability_tests',
            'run_compile_metrics_contract_tests',
        )
        functions = '\n'.join(re.search(r'^' + name + r'\(\) \{\n.*?^\}', driver, re.M | re.S).group()
                              for name in names)
        with tempfile.TemporaryDirectory() as temporary:
            active_dir = Path(temporary) / 'active'
            active_dir.mkdir()
            max_seen = Path(temporary) / 'max_seen'
            setup = (
                'set -euo pipefail\n'
                'repo_root="."\n'
                f'run() {{\n'
                f'  local marker="{active_dir}/$$.$BASHPID"\n'
                f'  : >"$marker"\n'
                f'  local count\n'
                f'  count=$(ls -1 "{active_dir}" | wc -l)\n'
                f'  printf "%s\\n" "$count" >>"{max_seen}"\n'
                f'  sleep 0.05\n'
                f'  rm -f "$marker"\n'
                f'  echo "OUT:$*"\n'
                f'  echo "ERR:$*" >&2\n'
                f'  if [[ -n "${{FAIL_TEST:-}}" && "$*" == *"$FAIL_TEST"* ]]; then return 41; fi\n'
                f'}}\n'
            )
            ok_doc = subprocess.run(
                ['bash', '-c', setup + functions + '\nrun_doc_checker_contract_tests\n'],
                text=True, capture_output=True,
                env=dict(os.environ, OASIS7_DOC_CHECKER_CONTRACT_JOBS='4', OASIS7_LOCAL_CHECK='0', FAIL_TEST=''),
            )
            self.assertEqual(ok_doc.returncode, 0, ok_doc.stderr)
            doc_peaks = [int(line.strip()) for line in max_seen.read_text().splitlines() if line.strip()]
            self.assertGreaterEqual(max(doc_peaks), 2)
            for script in (
                'doc-governance-check.test.sh',
                'product-doc-governance-check.test.py',
                'product-doc-content-check.test.py',
                'system-design-traceability-check.test.py',
                'resolve-product-doc-ci-range.test.py',
            ):
                self.assertIn(script, ok_doc.stdout)
                self.assertIn(script, ok_doc.stderr)

            failed_doc = subprocess.run(
                ['bash', '-c', setup + functions + '\nrun_doc_checker_contract_tests\necho never\n'],
                text=True, capture_output=True,
                env=dict(os.environ, OASIS7_DOC_CHECKER_CONTRACT_JOBS='4', OASIS7_LOCAL_CHECK='0',
                         FAIL_TEST='doc-core-content-check.test.py'),
            )
            self.assertEqual(failed_doc.returncode, 41, failed_doc.stdout + failed_doc.stderr)
            self.assertNotIn('never', failed_doc.stdout)

            max_seen.write_text('')
            ok_metrics = subprocess.run(
                ['bash', '-c', setup + functions + '\nrun_compile_metrics_contract_tests\n'],
                text=True, capture_output=True,
                env=dict(os.environ, OASIS7_COMPILE_METRICS_CONTRACT_JOBS='3', OASIS7_LOCAL_CHECK='0', FAIL_TEST=''),
            )
            self.assertEqual(ok_metrics.returncode, 0, ok_metrics.stderr)
            metrics_peaks = [int(line.strip()) for line in max_seen.read_text().splitlines() if line.strip()]
            self.assertGreaterEqual(max(metrics_peaks), 2)
            for script in ('ci-compile-metrics-contract.test.sh', 'ci-ecs-cache.test.py'):
                self.assertIn(script, ok_metrics.stdout)

            max_seen.write_text('')
            serial = subprocess.run(
                ['bash', '-c', setup + functions + '\nrun_doc_checker_contract_tests\nrun_compile_metrics_contract_tests\n'],
                text=True, capture_output=True,
                env={k: v for k, v in dict(os.environ, OASIS7_LOCAL_CHECK='1', FAIL_TEST='').items()
                     if k not in ('OASIS7_DOC_CHECKER_CONTRACT_JOBS', 'OASIS7_COMPILE_METRICS_CONTRACT_JOBS')},
            )
            self.assertEqual(serial.returncode, 0, serial.stderr)
            serial_peaks = [int(line.strip()) for line in max_seen.read_text().splitlines() if line.strip()]
            self.assertEqual(max(serial_peaks), 1)
            self.assertIn('product-doc-governance-check.test.py', serial.stdout)

    def test_engineering_observation_policy_is_exact_and_never_exempts_required_steps(self):
        import engineering_telemetry as bindings
        from unittest.mock import patch
        self.assertNotIn('continue-on-error:', without_optional_dependency_cache_install(WORKFLOW))
        changed = dict(CONFIG)
        changed['engineering_job_observation'] = dict(CONFIG['engineering_job_observation'], emitter_sha256='0' * 64)
        with patch.dict(globals(), CONFIG=changed):
            self.assertIn('continue-on-error:', without_optional_dependency_cache_install(WORKFLOW))
        absent = {key: value for key, value in CONFIG.items() if key != 'engineering_job_observation'}
        for policy in (absent, changed):
            with self.assertRaises(ValueError):
                validate_candidate_graph(WORKFLOW, policy)
        for mutation in (bindings.workflow_step().replace('timeout-minutes: 1', 'timeout-minutes: 10'),
                         bindings.workflow_step().replace('PY_OBSERVATION\n', 'PY_OBSERVATION\n          false\n')):
            self.assertIn('continue-on-error:', without_optional_dependency_cache_install(WORKFLOW.replace(bindings.workflow_step(), mutation)))
        required = WORKFLOW.replace('      - name: Validate all expected results\n',
                                    '      - name: Validate all expected results\n        continue-on-error: true\n')
        with self.assertRaises(ValueError):validate_candidate_graph(required,CONFIG)

    def test_engineering_telemetry_entry_requires_complete_nonempty_suites(self):
        driver = (ROOT / 'scripts/ci-tests.sh').read_text()
        function = re.search(r'^run_engineering_telemetry_contract_tests\(\) \{\n.*?^\}', driver, re.M | re.S)
        self.assertIsNotNone(function)
        governance = re.search(r'^run_workflow_governance_remaining_contract_tests\(\) \{\n.*?^\}', driver, re.M | re.S)
        self.assertIsNotNone(governance)
        self.assertEqual(governance.group().count('  run_engineering_telemetry_contract_tests'), 1)
        paths = (
            'scripts/engineering_telemetry.py',
            'scripts/engineering_telemetry_adapters.py',
            'scripts/tests/fixtures/engineering-telemetry/input.json',
            'scripts/tests/test_engineering_telemetry.py',
            'scripts/tests/test_engineering_telemetry_adapters.py',
        )
        cases = [('absent', None), ('complete', None), ('all-skipped', None),
                 ('some-skipped', None)]
        cases += [(kind, path) for kind in ('missing', 'directory', 'symlink') for path in paths]
        cases += [(kind, path) for kind in ('empty', 'failing', 'skipped') for path in paths[-2:]]
        for kind, changed in cases:
            with self.subTest(kind=kind, path=changed), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                (root / 'scripts' / 'tests').mkdir(parents=True)
                for archive in ('package-source-plan.test.py', 'safe-git-archive.test.py'):
                    (root / 'scripts' / 'tests' / archive).write_text('pass\n')
                if kind != 'absent':
                    for path in paths:
                        target = root / path
                        target.parent.mkdir(parents=True, exist_ok=True)
                        if path == changed and kind == 'missing':
                            continue
                        if path == changed and kind == 'directory':
                            target.mkdir()
                            continue
                        if path == changed and kind == 'symlink':
                            target.symlink_to(root / 'missing-target')
                            continue
                        content = '# synthetic telemetry input\n'
                        if path in paths[-2:] and not (path == changed and kind == 'empty'):
                            content = ("import unittest\nfrom pathlib import Path\n"
                                       "class Contract(unittest.TestCase):\n"
                                       "    def test_runs(self):\n"
                                       "        Path(%r).write_text('once')\n"
                                       "        self.assertTrue(%r)\n" %
                                       (target.name + '.ran', not (path == changed and kind == 'failing')))
                            if kind == 'all-skipped' or (kind == 'skipped' and path == changed):
                                content = content.replace('    def test_runs', '    @unittest.skip("fixture only")\n    def test_runs')
                            if kind == 'some-skipped':
                                content += ('    @unittest.skip("platform unavailable")\n'
                                            '    def test_platform_specific(self): pass\n')
                        target.write_text(content)
                shell = ('set -euo pipefail\nrun() { "$@"; }\n'
                         'run_workflow_governance_baseline_contract_tests() { echo governance-baseline; }\n'
                         'run_workflow_governance_operational_contract_tests() { echo governance-operational; }\n'
                         + function.group() + '\n' + governance.group()
                         + '\nrun_workflow_governance_remaining_contract_tests\n')
                result = subprocess.run(['bash', '-c', shell], cwd=root, capture_output=True, text=True)
                if kind in ('absent', 'complete', 'some-skipped'):
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(result.stdout.splitlines()[-2:],
                                     ['governance-baseline', 'governance-operational'])
                else:
                    self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertNotIn('governance-baseline', result.stdout)
                    self.assertNotIn('governance-operational', result.stdout)
                if kind == 'absent':
                    self.assertIn('not introduced', result.stdout)
                if kind in ('complete', 'failing'):
                    for path in paths[-2:]:
                        self.assertTrue((root / (Path(path).name + '.ran')).is_file(), result.stderr)
                    self.assertIn('Ran 2 tests', result.stderr)
                if kind == 'empty':
                    self.assertIn('no tests in', result.stderr)
                if kind == 'some-skipped':
                    self.assertIn('skipped=2', result.stderr)
                if kind in ('skipped', 'all-skipped'):
                    for path in ((changed,) if changed else paths[-2:]):
                        self.assertIn('no passing tests in ' + Path(path).name, result.stderr)

    def test_local_signer_and_new_contracts_are_connected_once(self):
        fleet = JOBS['fleet-health']
        self.assertRegex(fleet, r"if:\s*(?:>-\s*)?runner\.os == 'macOS'")
        self.assertIn('TMPDIR: /private/tmp', fleet)
        self.assertIn('python3 scripts/ci-local-signer-tests.py --require-darwin', fleet)
        self.assertLess(fleet.index('rustup default "$RUST_TOOLCHAIN"'),
                        fleet.index('python3 scripts/ci-local-signer-tests.py --require-darwin'))
        driver = (ROOT / 'scripts/ci-tests.sh').read_text()
        packaging = driver.split('run_packaging_contract_tests() {', 1)[1].split('\n}', 1)[0]
        self.assertEqual(packaging.count('run python3 ./scripts/ci-local-signer-tests.py'), 1)
        governance = driver.split('run_workflow_governance_baseline_contract_tests() {', 1)[1].split('\n}', 1)[0]
        for test in ('plan-wasm-determinism-scope.test.sh', 'ensure-wasm-bindgen-cli.test.sh'):
            self.assertEqual(governance.count(test), 1)
        signer_tests = {'scripts/ci-local-signer-tests.test.py',
                        'scripts/tests/ci-local-signer-tests.test.py'}
        self.assertEqual(len(set(CONFIG['workflow_governance_python_tests']) & signer_tests), 1)

    def test_stable_install_is_minimal_with_required_components(self):
        self.assertNotIn('--profile default', WORKFLOW)
        for name, job in JOBS.items():
            if 'rustup toolchain install' in job:
                if name in ('formal-test-build', 'formal-test-build-trusted'):
                    # Merge needs the real compiler identity but cannot run
                    # build/lint commands. Existing jobs retain their checks.
                    self.assertIn('rustup toolchain install "$RUST_TOOLCHAIN" --profile minimal\n', job)
                    self.assertIn('rustup default "$RUST_TOOLCHAIN"', job)
                    self.assertIn('ci-rust-cache-toolchains.py "$RUST_TOOLCHAIN"\n', job)
                    self.assertIn('ci-test-artifacts.py merge-formal ', job)
                    self.assertNotRegex(job, r'cargo (?:build|test|check|clippy|fmt)\b')
                    self.assertNotIn('ci-test-artifacts.py build ', job)
                else:
                    self.assertRegex(job, r'rustup toolchain install .*RUST_TOOLCHAIN.* --profile minimal --component rustfmt --component clippy')

    def test_wasm_dynamic_matrix_and_job_failure_boundaries(self):
        workflow = (ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text()
        jobs = dict(re.findall(r'^  ([a-z][a-z0-9-]*):\n(.*?)(?=^  [a-z][a-z0-9-]*:|\Z)', workflow.split('\njobs:\n', 1)[1], re.M | re.S))
        expression = '${{ fromJSON(needs.plan-wasm-determinism-scope.outputs.selected_module_sets_json) }}'
        self.assertIn('selected_module_sets_json: ${{ steps.scope.outputs.selected_module_sets_json }}', jobs['plan-wasm-determinism-scope'])
        self.assertNotIn('verify-wasm-determinism', jobs)
        job = jobs['collect-wasm-summaries']
        self.assertIn('    name: verify-wasm-determinism (${{ matrix.module_set }})\n', job)
        self.assertIn('module_set: ' + expression, job)
        guard = job.split('    if: >-', 1)[1].split('    strategy:', 1)[0]
        self.assertIn("needs.plan-wasm-determinism-scope.result == 'success'", guard)
        self.assertIn("outputs.scope == 'partial'", guard)
        self.assertIn("outputs.scope == 'all'", guard)
        self.assertIn('fail-fast: false', job)
        self.assertNotIn('Scope note', job)
        self.assertNotIn('outputs.run_m', job)
        isolated = '      - name: Collect and verify canonical candidate evidence\n' in job
        required_steps = [
            'Upload ${{ matrix.module_set }} summary artifact',
            'Upload ${{ matrix.module_set }} release evidence report',
        ]
        if isolated:
            driver = (ROOT / 'scripts/ci-wasm-collector.sh').read_text()
            phases = ['./scripts/ci-m1-wasm-summary.sh',
                      './scripts/stage-wasm-summary-imports.sh',
                      './scripts/wasm-release-evidence-report.sh']
            self.assertEqual(sorted(driver.index(phase) for phase in phases),
                             [driver.index(phase) for phase in phases])
            self.assertIn('set -euo pipefail', driver)
            self.assertIn('--required-runners linux-x86_64', driver)
            self.assertIn('--expected-runners linux-x86_64,darwin-arm64', driver)
            self.assertIn('.stable_gate_passed', job)
            self.assertIn('if: always() && steps.candidate.outputs.collected == \'true\'', job)
            self.assertEqual(job.count('exec /opt/oasis7-wasm-collector-shell'), 1)
        else:
            required_steps += [
                'Stage ${{ matrix.module_set }} summaries for evidence verify',
                'Verify ${{ matrix.module_set }} multi-runner summaries and write evidence report',
            ]
        for required_step in required_steps:
            self.assertIn('      - name: ' + required_step + '\n', job)
        execution = re.sub(r'^      - name: Preserve failed candidate build evidence\n.*?(?=^      - |\Z)',
                           '', job, flags=re.M | re.S)
        if isolated:
            execution = execution.replace('        if: always() && steps.candidate.outputs.collected == \'true\'\n', '')
        self.assertNotIn('        if:', execution)
        self.assertEqual(job.count('if-no-files-found: error'), 2)
        evidence = re.search(r'^      - name: Preserve failed candidate build evidence\n.*?(?=^      - |\Z)',
                             job, re.M | re.S).group()
        self.assertIn('        if: failure()\n', evidence)
        self.assertIn('uses: actions/upload-artifact@', evidence)
        self.assertIn('include-hidden-files: true', evidence)
        self.assertIn('if-no-files-found: warn', evidence)
        self.assertNotIn('        run:', evidence)
        self.assertEqual(re.findall(r'^            (.+)$', evidence, re.M), [
            '.tmp/builtin-wasm-sync-modules/*.wasm',
            '.tmp/builtin-wasm-sync-modules/*.metadata.json',
            '.tmp/builtin-wasm-sync-modules/*.build-receipt.json',
        ])
        self.assertNotIn('continue-on-error:', workflow)
        planner_job = jobs['plan-wasm-determinism-scope']
        self.assertIn('git cat-file -e "${trusted_ref}^{commit}"', planner_job)
        self.assertIn('git cat-file -e "${trusted_ref}:scripts/plan-wasm-determinism-scope.sh"', planner_job)
        self.assertIn('git show "${trusted_ref}:scripts/plan-wasm-determinism-scope.sh" > "$trusted_planner"', planner_job)
        self.assertIn('GIT_DIR="${repo_git_dir}" bash "$trusted_planner"', planner_job)
        self.assertNotIn('./scripts/plan-wasm-determinism-scope.sh', planner_job)
        self.assertNotIn('base_ref="${{ github.event.pull_request.base.sha }}"', planner_job)
        wasm_digest = re.search(r'ci-rust-full-regression@(sha256:[0-9a-f]{64})', job)
        full_digest = re.search(r'ci-rust-full-regression@(sha256:[0-9a-f]{64})', (ROOT / '.github/workflows/rust-full.yml').read_text())
        self.assertIsNotNone(wasm_digest)
        self.assertIsNotNone(full_digest)
        self.assertEqual(wasm_digest.group(1), full_digest.group(1))
        for filename in ('wasm-determinism-gate.yml', 'ci-base-images.yml'):
            workflow = (ROOT / '.github/workflows' / filename).read_text()
            self.assertNotRegex(workflow, r'(?m)^  push:')
            self.assertIn("group: ${{ github.workflow }}-${{ github.event_name == 'pull_request' && format('pr-{0}', github.event.pull_request.number) || format('run-{0}', github.run_id) }}", workflow)
            self.assertIn("cancel-in-progress: ${{ github.event_name == 'pull_request' }}", workflow)
            self.assertIn('types: [opened, synchronize, reopened, ready_for_review]', workflow)


class RulePlanShortTests(unittest.TestCase):
    def test_short_probe_is_opt_in_and_keeps_measurement_isolated(self):
        raw = (ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text()
        job = workflow_jobs(raw)['rule-plan-short']
        guard, steps = job.split('    steps:', 1)
        self.assertIn("github.event_name == 'workflow_dispatch' && inputs.rule_plan_short", guard)
        self.assertIn("github.event.action == 'ready_for_review'", guard)
        self.assertIn("github.event.pull_request.head.repo.full_name == github.repository", guard)
        self.assertIn("contains(github.event.pull_request.body, '[run-rule-plan-short]')", guard)
        self.assertIn("persist-credentials: false", steps)
        self.assertIn("github.event.pull_request.head.sha || github.sha", steps)
        self.assertIn("--steady-ticks 16 --long-steady-ticks 64", steps)
        measure = steps.index('Measure only the benchmark process tree')
        self.assertLess(steps.rindex('cargo build'), measure)
        self.assertLess(measure, steps.index('sudo systemd-run', measure))
        self.assertLess(steps.index('sudo systemd-run'), steps.index('summarize-rule-plan-bench'))
        self.assertIn('OASIS7_WORKER_CGROUP_PEAK_PATH=', steps)
        self.assertIn('if: always()', steps)

    def load_probe(self, job, step='Verify build-pinned AOT coverage', marker='env, ref = cases'):
        code = textwrap.dedent(job.split(step)[1].split("python3 - <<'PY'")[1].split('          PY')[0])
        compile(code, step, "exec")
        scope = {}
        exec(code.split(marker)[0], scope)
        return scope

    def test_serial_worker_profile_requires_nested_times_and_complete_coverage(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[profile-rule-plan-worker]')", job)
        self.assertIn('if [[ "$NATIVE_TAIL" == true || "$COMPARE_REQUESTED" == true ]]', job)
        self.assertIn('--features wasmtime --example rule_plan_profile_worker', job)
        self.assertIn('--features wasmtime --bin oasis7-wasm-worker', job)
        self.assertIn('sha256sum "$worker" target/release/', job)
        self.assertIn('OASIS7_WASM_WORKER_TEST_BIN=$PWD/$BENCH_WORKER', job)
        self.assertEqual(job.count('--setenv=OASIS7_BENCH_CHILD_TRACE=1'), 3)
        check = self.load_probe(job, 'Check serial worker intervals', 'worker = Path(')["check_tick"]
        child = dict(read_ns=1, decode_ns=1, engine_ns=1, vm_ns=6, compile_ns=4,
                     instantiate_ns=1, entry_ns=1, output_ns=1, request_ns=1, spawn_ns=2,
                     exit_wait_ns=8, verify_ns=1)
        tick = dict(calls=1, prepare_ns=3, wait_and_verify_ns=9, serial_stages=[child])
        check(tick, True)
        check(dict(tick, serial_stages=[]), False)
        with self.assertRaises(SystemExit):
            check(tick, False)
        for bad in (dict(tick, calls=2), dict(tick, wait_and_verify_ns=10),
                    dict(tick, serial_stages=[dict(child, compile_ns=5)]),
                    dict(tick, serial_stages=[dict(child, read_ns=2)])):
            with self.assertRaises(SystemExit):
                check(bad, True)

    def test_aot_requires_a_build_pin_and_exactly_one_path_per_call(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-rule-plan-aot]')", job)
        self.assertIn('if [[ "$AOT_WORKER" == true && "$PROFILE_WORKER" == true ]]', job)
        self.assertLess(job.index('--prepare-wear'), job.index('OASIS7_BENCH_BUILD_PIN="$pin"'))
        self.assertLess(job.index('build pin mismatch'), job.index('sudo systemd-run'))
        self.assertNotIn('--setenv=OASIS7_BENCH_BUILD_', job)
        self.assertIn('if [[ "${name#floor-}" == candidate* ]]; then opts+=("$warm")', job)
        check = self.load_probe(job)["check_calls"]
        def tick(load, compile_time):
            return dict(calls=1, spawns=1, serial_stages=[dict(
                compile_ns=compile_time, load_ns=load, engine_ns=5, vm_ns=6, instantiate_ns=1, entry_ns=1)])
        self.assertEqual(check(tick(0, 4), False), 1)
        self.assertEqual(check(tick(5, 0), True), 1)
        for bad in (tick(6, 0), tick(1, 1), tick(0, 0), tick(0, 1), dict(tick(1, 0), spawns=0)):
            with self.assertRaises(ValueError):
                check(bad, True)
        with self.assertRaises(ValueError):
            check(tick(1, 0), False)

    def test_advancing_rounds_pair_untraced_totals_and_reject_mixed_intervals(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        compare = self.load_probe(job)["paired_rounds"]
        def sample(tick, end):
            progress = dict(route="route", first_height=1, last_height=2, first_tick=1, last_tick=2,
                            active_rows=2, submit_ns=[1,1], gc_ns=[0,2], end_to_end_ns=[end,end])
            return dict(samples_ns=[tick,tick], total_wall_ns=2*end, steady_state_ticks=2,
                        wear_progress=progress, state_root_after="root", fuel_used_total=1,
                        pending_fifo_backlog_before=1, pending_fifo_backlog_after=1)
        group = {arm:{"k":sample(10,20)} for arm in ("base","base1","base2")}
        group.update(candidate1={"k":sample(8,16)}, candidate2={"k":sample(9,18)})
        result = compare(group,"k")
        self.assertEqual(result["interval"], "end_to_end")
        self.assertEqual(result["candidate"]["p95_ns"], 18)
        self.assertEqual(result["pair_p95"], [16/20-1,18/20-1])
        self.assertTrue(result["screen_pass"])
        self.assertAlmostEqual(result["p99"],-0.1)
        self.assertAlmostEqual(result["throughput"],80/68-1)
        group["candidate2"]["k"] = sample(9,21)
        self.assertFalse(compare(group,"k")["screen_pass"])
        row = group["candidate1"]["k"]
        for bad in (dict(host_ticks=[]), dict(state_root_after="other"), dict(samples_ns=[8]),
                    dict(wear_progress=dict(row["wear_progress"], gc_ns=[0])),
                    dict(wear_progress=dict(row["wear_progress"], end_to_end_ns=[16,10])),
                    dict(wear_progress=dict(row["wear_progress"], submit_ns=[-1,1]))):
            group["candidate1"]["k"] = dict(row, **bad)
            with self.assertRaises(ValueError):
                compare(group,"k")
        group["candidate1"]["k"] = row
        del row["wear_progress"]
        with self.assertRaises(ValueError):
            compare(group,"k")
        for arm in group.values():
            arm["k"].pop("wear_progress", None)
        self.assertEqual(compare(group,"k")["interval"], "tick")
        self.assertEqual(compare(group,"k")["candidate"]["p95_ns"], 9)

    def test_advancing_boundary_checks_batches_debits_and_whole_rounds(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("[compare-advancing-boundary]", job)
        self.assertIn('--setenv=OASIS7_BENCH_ADVANCING_BOUNDARY=1', job)
        check = self.load_probe(job)["check_boundary"]
        progress = dict(route="paged_governed", requested_ticks=64, first_height=7, last_height=135,
                        first_tick=2, last_tick=66, active_rows=[8]*64, submit_ns=[1]*64,
                        gc_ns=([0]*31+[2])*2, end_to_end_ns=[13]*64)
        tick = dict(calls=2, spawns=2, request_bytes=42)
        h = dict(prefix_root="root", batches=2, checked_batches=2, direct_charge=True,
                 canonical_request_bytes=42, evidence_digest=[0]*32)
        row = dict(scenario_id="edge", row_count=257, batch_rows=256, node_count=1, subscriber_fanout=0,
                   mode="wasm_synonymous_1mod", state_progression="advancing_committed_state",
                   pending_fifo_backlog_before=1, pending_fifo_backlog_after=0, samples_ns=[10]*64,
                   wear_progress=progress, worker_ticks=[tick]*64, host_ticks=[h]*64)
        check(row,257,1,True,True)
        graph = dict(row)
        del graph["wear_progress"]
        clock = dict(progress,route=row["mode"],active_rows=[257]*64,gc_ns=[0]*63+[2])
        graph["graph_progress"] = clock
        check(graph,257,1,False,True)
        for bad in (row,dict(graph,wear_progress=progress),dict(graph,graph_progress=dict(clock,active_rows=[256]*64)),
                    dict(graph,graph_progress=dict(clock,gc_ns=progress["gc_ns"]))):
            with self.assertRaises(ValueError):
                check(bad,257,1,False,True)
        for bad in (dict(row_count=256), dict(batch_rows=257), dict(pending_fifo_backlog_after=1),
                    dict(worker_ticks=[tick]*63+[dict(tick,calls=1,spawns=1)]),
                    dict(host_ticks=[h]*63+[dict(h,direct_charge=False)]),
                    dict(host_ticks=[dict(h,checked_batches=1)]*64),
                    dict(wear_progress=dict(progress,gc_ns=[0]*64)),
                    dict(wear_progress=dict(progress,submit_ns=[0]*64)),
                    dict(wear_progress=dict(progress,last_height=134)),
                    dict(wear_progress=dict(progress,end_to_end_ns=[11]*64))):
            with self.assertRaises(ValueError):
                check(dict(row,**bad),257,1,True,True)

    def test_frame_samples_require_paired_releases_and_actual_reservation_route(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        check = self.load_probe(job)["check_frames"]
        h = dict(frame_calls=258, preparation_reserves=264, artifact_reserves=250, batches=1,
                 indexed_reservations=267, sampled_frames=2, sampled_frame_releases=2,
                 preparation_work_calls=3000, sampled_work_calls=2, direct_charge=True,
                 sampled_frame_reserve_ns=187, sampled_frame_release_ns=71, sampled_clock_ns=20,
                 paired_reserve=True)
        check(h,True,"paired")
        check(dict(h,frame_calls=257,sampled_frames=1,sampled_frame_releases=1,
                   paired_reserve=False),False,"split")
        for bad in (dict(frame_calls=249),dict(frame_calls=265),dict(sampled_frames=1),
                    dict(sampled_frame_releases=1),dict(sampled_work_calls=0),dict(sampled_clock_ns=-1),
                    dict(indexed_reservations=1),dict(direct_charge=False),dict(paired_reserve=False)):
            with self.assertRaises(ValueError):
                check(dict(h,**bad),True,"bad")

    def test_direct_sizing_keeps_debits_fixed_and_checks_the_measured_arm(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        scope = self.load_probe(job)
        check = scope["check_sizing_arm"]
        scope["direct_sizing"] = True
        for candidate in (False, True):
            h = dict(batches=2, direct_charge=True, fast_sizing=candidate)
            check(h,candidate,"ok")
            for bad in (dict(h,direct_charge=False),dict(h,fast_sizing=not candidate),
                        dict(h,batches=0),dict(batches=1,direct_charge=True)):
                with self.assertRaises(ValueError):
                    check(bad,candidate,"bad")
        scope["direct_sizing"] = False
        with self.assertRaises(ValueError):
            check(h,True,"unexpected")
        block = job[job.index("            local arm=stream"):job.index('            if [[ "$BOUND_SOURCE" == true ]]; then')]
        for sizing,charge in (("true","true"),("true","false"),("false","true")):
            for name in ("base","base1","candidate1","candidate2","base2","candidate"):
                flags = subprocess.check_output(["bash","-c",
                    'measure() { local name=$1; shift\n' + block + '\n printf "%s\\n" "$@"; }\nmeasure "$1"',"_",name],
                    text=True,env=dict(os.environ,SIZING=sizing,CHARGE=charge,RESERVE="false",ADAPTER="false")).splitlines()
                expected = []
                if sizing == "true":
                    expected.append("--setenv=OASIS7_BENCH_REQUEST_SIZING=" +
                                    ("fast" if name.startswith("candidate") else "stream"))
                if charge == "true":
                    expected.append("--setenv=OASIS7_BENCH_PROTECTED_CHARGE=" +
                                    ("direct" if sizing == "true" or name.startswith("candidate") else "view"))
                self.assertEqual(flags,expected)

    def test_debit_runs_pin_widths_and_check_actual_dispatch_and_per_tick_reuse(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("[compare-debit-runs]", job)
        block = job[job.index("            local arm=stream"):job.index('            if [[ "$BOUND_SOURCE" == true ]]; then')]
        for name in ("base","base1","candidate1","candidate2","base2","candidate"):
            flags = subprocess.check_output(["bash","-ec",
                'measure() { local name=$1; shift\n' + block + '\n printf "%s\\n" "$@"; }\nmeasure "$1"',"_",name],
                text=True,env=dict(os.environ,SIZING="true",CHARGE="true",RESERVE="false",
                                   ADAPTER="false",DEBIT_RUN="true")).splitlines()
            arm = "grouped" if name.startswith("candidate") else "scalar"
            self.assertEqual(flags, ["--setenv=OASIS7_BENCH_DEBIT_RUN="+arm,
                "--setenv=OASIS7_BENCH_REQUEST_SIZING=fast","--setenv=OASIS7_BENCH_PROTECTED_CHARGE=direct"])
        scope = self.load_probe(job)
        scope.update(debit_run=True, direct_sizing=True)
        check = scope["check_debit_run"]
        row = dict(scenario_id="two batches",node_count=4,row_count=256,batch_rows=128)
        for arm in (False,True):
            h = dict(batches=8,direct_charge=True,fast_sizing=True,grouped_debits=arm,
                     frame_calls=808,sampled_frames=4,sampled_frame_releases=4,
                     preparation_work_calls=9000,sampled_work_calls=8,artifact_bytes=800,
                     debit_coverage=[1608,4,400])
            scope["check_sizing_arm"](h,arm,"fast")
            check(h,arm,row)
            with self.assertRaises(ValueError):
                scope["check_sizing_arm"](dict(h,fast_sizing=False),arm,"stream")
            for bad in (dict(grouped_debits=not arm),dict(debit_coverage=[1607,4,400]),
                        dict(debit_coverage=[1608,0,0]),dict(debit_coverage=[1608,4,399]),
                        dict(sampled_frame_releases=3),dict(sampled_work_calls=7),dict(batches=0)):
                with self.assertRaises(ValueError):
                    check(dict(h,**bad),arm,row)
        scope["debit_run"]=False
        with self.assertRaises(ValueError):
            check(h,True,row)

    def test_debit_floors_keep_grouped_dispatch_and_verify_both_routes(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("[compare-debit-floors]", job)
        self.assertIn("protected_charge_run_matches_individual_admissions ... ok", job)
        block = job[job.index("            local arm=stream"):job.index('            if [[ "$BOUND_SOURCE" == true ]]; then')]
        scope = self.load_probe(job)
        scope.update(debit_run=True, debit_floors=True, direct_sizing=True)
        check = scope["check_debit_run"]
        row = dict(scenario_id="cross batch",node_count=1,row_count=257,batch_rows=256)
        for name in ("base","base1","candidate1","candidate2","base2","candidate"):
            flags = subprocess.check_output(["bash","-ec",
                'measure() { local name=$1; shift\n' + block + '\n printf "%s\\n" "$@"; }\nmeasure "$1"',"_",name],
                text=True,env=dict(os.environ,SIZING="true",CHARGE="true",RESERVE="false",
                                   ADAPTER="false",DEBIT_RUN="true",DEBIT_FLOORS="true")).splitlines()
            candidate = name.startswith("candidate")
            arm = "reuse" if candidate else "checked"
            self.assertEqual(flags, ["--setenv=OASIS7_BENCH_DEBIT_RUN="+arm,
                "--setenv=OASIS7_BENCH_REQUEST_SIZING=fast","--setenv=OASIS7_BENCH_PROTECTED_CHARGE=direct"])
            h = dict(batches=2,grouped_debits=True,frame_calls=204,sampled_frames=1,
                     sampled_frame_releases=1,preparation_work_calls=2000,sampled_work_calls=1,
                     artifact_bytes=200,debit_coverage=[402,1,100])
            check(dict(h,reused_floor=candidate),candidate,row)
            for bad in (h,dict(h,reused_floor=not candidate),dict(h,reused_floor=candidate,grouped_debits=False),
                        dict(h,reused_floor=candidate,batches=0)):
                with self.assertRaises(ValueError):
                    check(bad,candidate,row)
        scope["debit_floors"] = False
        with self.assertRaises(ValueError):
            check(dict(h,reused_floor=True),True,row)

    def test_grouped_frame_admission_pins_floor_and_reports_short_runs(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        block = job[job.index("            local arm=stream"):job.index('            if [[ "$BOUND_SOURCE" == true ]]; then')]
        scope = self.load_probe(job)
        scope.update(reserve=True, debit_run=True, debit_floors=True, direct_sizing=True)
        row = dict(scenario_id="second batch",node_count=1,row_count=257,batch_rows=256)
        for name in ("base","base1","candidate1","candidate2","base2","candidate"):
            flags = subprocess.check_output(["bash","-ec",
                'measure() { local name=$1; shift\n' + block + '\n printf "%s\\n" "$@"; }\nmeasure "$1"',"_",name],
                text=True,env=dict(os.environ,SIZING="true",CHARGE="true",RESERVE="true",
                                   ADAPTER="false",DEBIT_RUN="true",DEBIT_FLOORS="true")).splitlines()
            paired = name.startswith("candidate")
            self.assertEqual(flags, ["--setenv=OASIS7_BENCH_DEBIT_RUN=reuse",
                "--setenv=OASIS7_BENCH_REQUEST_SIZING=fast",
                "--setenv=OASIS7_BENCH_PROTECTED_RESERVE="+("paired" if paired else "split"),
                "--setenv=OASIS7_BENCH_PROTECTED_CHARGE=direct"])
            h = dict(batches=2,grouped_debits=True,reused_floor=True,frame_calls=204,sampled_frames=1,
                     indexed_reservations=210,paired_reserve=paired,direct_charge=True,artifact_reserves=202,
                     preparation_reserves=206,sampled_frame_releases=1,preparation_work_calls=3000,
                     sampled_work_calls=2,artifact_bytes=200,debit_coverage=[402,1,100],artifact_work_calls=1816,
                     sampled_work_ns=72,sampled_frame_reserve_ns=112,sampled_frame_release_ns=38,sampled_clock_ns=22)
            scope["check_debit_run"](h,paired,row)
            scope["check_frames"](h,paired,"frames")
            self.assertEqual(scope["frame_profile"]([h,h]),dict(array_runs=4,runs_2=400,runs_4=200,
                             runs_8=200,work_ns=36,admission_ns=112,release_ns=38,clock_ns=22))
            with self.assertRaises(ValueError):
                scope["check_debit_run"](dict(h,reused_floor=False),paired,row)
            with self.assertRaises(ValueError):
                scope["check_frames"](dict(h,paired_reserve=not paired),paired,"frames")
            for bad in (dict(artifact_work_calls=1817),dict(sampled_work_calls=0),dict(debit_coverage=[400,1,100])):
                with self.assertRaises(ValueError):
                    scope["frame_profile"]([dict(h,**bad)])

    def test_callback_crossover_checks_order_width_and_replay(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-callback-crossover]')",job)
        self.assertIn("contains(github.event.pull_request.body, '[compare-artifact-meter]')",job)
        probe = self.load_probe(job)
        env = dict(os.environ,FRAME_OWNERSHIP="false",ARTIFACT_METER="false",CALLBACK_CROSSOVER="true",REQUEST_DIGEST="false",PREPARATION_STACK="false",
                   ARTIFACT_REPLAY="true",REQUEST_SAMPLING="true",RUN_SAMPLING="true",POOL_HINT="false",
                   TIERED="false",FIXED_RUN="false",RESERVE="true",ADAPTER="false",CHARGE="true",
                   SIZING="true",DEBIT_FLOORS="true",DEBIT_RUN="true",BOUND_SOURCE="false")
        guard = job[job.index('          if [[ "${ARTIFACT_METER:-false}"'):job.index('          if [[ "$TIERED"')]
        for bad in (dict(FRAME_OWNERSHIP="true"),dict(ARTIFACT_METER="true",CALLBACK_CROSSOVER="false"),dict(ARTIFACT_REPLAY="false"),dict(PREPARATION_STACK="true"),dict(REQUEST_DIGEST="true")):
            self.assertNotEqual(subprocess.run(["bash","-ec",guard],env={**env,**bad},capture_output=True).returncode,0)
        block = job[job.index("            local arm=stream"):job.index("            local position=last")]
        cmd = guard+'measure() { local name=$1; shift\n'+block+'\n printf "%s\\n" "$@"\n}\nmeasure "$1"'
        slots = ("local","captured","shared","edge_local","edge_captured","edge_shared")
        orders = []
        for name,seq in zip(("base","base1","candidate2","measurements","base2","candidate1"),
                            ("015243","120354","231405","342510","453021","504132"),strict=True):
            first = len(orders)<3
            rows = [slots[int(i)] for i in seq]
            lines = ["charge-callback-bytes="+("0" if first else "8")]
            lines += [v for tag in rows for v in ("callback-slot="+tag,"charge-callback-bytes="+("0" if tag.endswith("local") else "8"))]
            lines.append("charge-callback-bytes="+("8" if first else "0"))
            self.assertEqual(probe["callback_order"](name,lines),rows)
            orders.append(rows)
            for bad in (lines[:-1],lines+lines[:1],[l.replace("=8","=0") for l in lines],
                        [l.replace("captured","shared") for l in lines]):
                with self.assertRaises(ValueError):
                    probe["callback_order"](name,bad)
            arm = "candidate" if name=="measurements" else name
            args = subprocess.run(["bash","-euc",cmd,"_",arm],env=env,capture_output=True,text=True,check=True)
            self.assertEqual([x for x in args.stdout.splitlines() if x.startswith("--setenv")],
                             ["--setenv=OASIS7_BENCH_"+x for x in ("DEBIT_RUN=artifact-replay","REQUEST_SIZING=fast",
                              "PROTECTED_RESERVE=paired","PROTECTED_CHARGE=direct","CALLBACK_CROSSOVER="+arm)])
            mode = "groups" if arm.startswith("base") else "sequence"
            enabled = subprocess.run(["bash","-euc",cmd,"_",arm],env=dict(env,ARTIFACT_METER="true"),
                                     capture_output=True,text=True,check=True)
            self.assertEqual(enabled.stdout,args.stdout+"--setenv=OASIS7_BENCH_ARTIFACT_METER="+mode+"\n")
            control = subprocess.run(["bash","-euc",cmd,"_",arm],
                                     env=dict(env,ARTIFACT_METER="true",FRAME_OWNERSHIP="true"),
                                     capture_output=True,text=True,check=True)
            frame = "owned-sequence" if arm.startswith("base") else "sequence"
            self.assertEqual(control.stdout,args.stdout+"--setenv=OASIS7_BENCH_ARTIFACT_METER="+frame+"\n")
            probe["frame_control"] = True
            self.assertEqual(probe["check_sequence"](name,[f"artifact-meter={frame} calls=2 bytes=7"]),(2,7))
            with self.assertRaises(ValueError):
                probe["check_sequence"](name,["artifact-meter=groups calls=2 bytes=7"])
            probe["frame_control"] = False
            line = f"artifact-meter={mode} calls=2 bytes=7"
            self.assertEqual(probe["check_sequence"](name,[line]),(2,7))
            other = "groups" if mode=="sequence" else "sequence"
            for bad in ([],[line,line],[line.replace(mode,other)],[line.replace("=7","=0")],[line+"x"]):
                with self.assertRaises(ValueError):
                    probe["check_sequence"](name,bad)
        self.assertEqual(len({pair for order in orders for pair in zip(order,order[1:])}),30)
        for left,right in zip(orders[:3],orders[3:],strict=True):
            self.assertEqual(left,right[::-1])

    def test_frame_comparison_separates_subscriptions_from_rule_batches(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-frame-ownership]')",job)
        count = self.load_probe(job)["call_inventory"]
        row = dict(scenario_id="edge",row_count=257,batch_rows=256,node_count=4,subscriber_fanout=2,
                   steady_state_ticks=1,host_ticks=[dict(batches=8)],worker_ticks=[dict(calls=10,spawns=10)],
                   worker_calls=10)
        self.assertEqual(count([row])["edge"],dict(ticks=1,rule_batches=8,subscriptions=2,calls=10))
        for bad in (dict(row_count=256),dict(subscriber_fanout=1),dict(worker_calls=8),
                    dict(worker_ticks=[]),dict(host_ticks=[dict(batches=10)])):
            with self.assertRaises(ValueError):
                count([dict(row,**bad)])

    def test_worker_digest_changes_only_the_write_schedule(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-worker-request-digest]')",job)
        self.assertEqual(job.count("OASIS7_BENCH_REQUEST_DIGEST_BUILD=1"),1)
        guard = job[job.index('          if [[ "${REQUEST_DIGEST:-false}"'):job.index('          if [[ "$TIERED"')]
        env = dict(os.environ,REQUEST_DIGEST="true",PREPARATION_STACK="false",ARTIFACT_REPLAY="true",
                   REQUEST_SAMPLING="true",RUN_SAMPLING="true",POOL_HINT="false",TIERED="false",FIXED_RUN="false",
                   RESERVE="true",ADAPTER="false",CHARGE="true",SIZING="true",DEBIT_FLOORS="true",DEBIT_RUN="true",
                   BOUND_SOURCE="false")
        for bad in (dict(ARTIFACT_REPLAY="false"),dict(PREPARATION_STACK="true"),dict(POOL_HINT="true")):
            self.assertNotEqual(subprocess.run(["bash","-ec",guard],env={**env,**bad},capture_output=True).returncode,0)
        block = job[job.index("            local arm=stream"):job.index("            local position=last")]
        verify = job[job.index('            if [[ "${PREPARATION_STACK:-false}" == true ||'):].split('          }')[0]
        cmd = guard+'measure() { local name=$1; shift\n'+block+'\n printf "%s\\n" "$@"\n'+verify+'\n}\nmeasure "$1"'
        with tempfile.TemporaryDirectory() as d:
            log = Path(d)/"arm.txt"
            for name in ("base","base1","candidate1","candidate2","base2","candidate"):
                observed = name in ("candidate","base")
                proof = ("request-sizing=fast\nprotected-reserve=paired\nprotected-charge=direct\ndebit-run=artifact-replay\n")
                proof += ("request-sampling traced=true plain=false\nartifact-replay calls=3 elements=7 plain=false\n"
                          "request-width-hits=1 reused-bytes=2 work-runs=17\n" if observed else
                          "request-sampling traced=false plain=true\nartifact-replay calls=0 elements=0 plain=true\n")
                def run(data):
                    log.write_text(data)
                    return subprocess.run(["bash","-euc",cmd,"_",name],env={**env,"log":str(log)},capture_output=True,text=True)
                result = run(proof)
                self.assertEqual(result.returncode,0,(name,result.stderr))
                flags = ["DEBIT_RUN=artifact-replay","REQUEST_SIZING=fast","PROTECTED_RESERVE=paired","PROTECTED_CHARGE=direct",
                         "REQUEST_DIGEST="+("each" if name.startswith("base") else "buffered")]
                self.assertEqual([x for x in result.stdout.splitlines() if x.startswith("--setenv")],
                                 ["--setenv=OASIS7_BENCH_"+x for x in flags])
                self.assertNotEqual(run(proof.replace("artifact-replay calls=","missing calls=")).returncode,0)
        check = self.load_probe(job)["check_digest"]
        h = dict(batches=2,canonical_request_bytes=19)
        t = dict(calls=2,logical_bytes=19,file_bytes=19,source_bytes=0)
        for mode in (True,False):
            d = dict(buffered=mode,segments=13,updates=2 if mode else 13,bytes=19)
            self.assertEqual(check(dict(transport=dict(t,digest=d)),h,mode),(13,d["updates"]))
            for bad in (dict(digest=dict(d,bytes=18)),dict(digest=dict(d,buffered=not mode)),dict(calls=1),
                        dict(digest=dict(d,updates=13 if mode else 2)),dict(source_bytes=1),dict(file_bytes=20)):
                with self.assertRaises(ValueError):
                    check(dict(transport={**t,"digest":d,**bad}),h,mode)

    def test_preparation_stack_keeps_only_the_candidate_grouped(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-preparation-stack]')", job)
        guard = job[job.index('          if [[ "${PREPARATION_STACK:-false}"'):job.index('          if [[ "$TIERED"')]
        env = dict(os.environ,PREPARATION_STACK="true",ARTIFACT_REPLAY="true",FIXED_RUN="false",
                   REQUEST_SAMPLING="true",RUN_SAMPLING="true",POOL_HINT="false",TIERED="false",
                   RESERVE="true",ADAPTER="false",CHARGE="true",SIZING="true",DEBIT_FLOORS="true",DEBIT_RUN="true")
        for flag in ("ARTIFACT_REPLAY","REQUEST_SAMPLING","DEBIT_FLOORS","RESERVE"):
            self.assertNotEqual(subprocess.run(["bash","-ec",guard],env={**env,flag:"false"},capture_output=True).returncode,0)
        block = job[job.index("            local arm=stream"):job.index('            if [[ "$BOUND_SOURCE" == true ]]; then')]
        verify = job[job.index('            if [[ "${PREPARATION_STACK:-false}" == true ||'):].split('          }')[0]
        cmd = guard+'measure() { local name=$1; shift\n'+block+'\n printf "%s\\n" "$@"\n'+verify+'\n}\nmeasure "$1"'
        with tempfile.TemporaryDirectory() as d:
            log = Path(d)/"arm.txt"
            for name in ("base","base1","candidate1","candidate2","base2","candidate"):
                replay = name.startswith("candidate")
                proof = ""
                if replay:
                    proof = ("debit-run=artifact-replay\nrequest-sampling traced=true plain=false\n"
                             "artifact-replay calls=3 elements=7 plain=false\nrequest-width-hits=1 reused-bytes=2 work-runs=17\n"
                             if name == "candidate" else "debit-run=artifact-replay\nrequest-sampling traced=false plain=true\n"
                             "artifact-replay calls=0 elements=0 plain=true\n")
                def check(data):
                    selection = ("request-sizing=fast\nprotected-charge=direct\nprotected-reserve=paired\n" if replay else
                                 "request-sizing=stream\nprotected-charge=view\nprotected-reserve=split\n")
                    log.write_text(selection + data)
                    return subprocess.run(["bash","-euc",cmd,"_",name],env={**env,"log":str(log)},capture_output=True,text=True)
                result = check(proof)
                self.assertEqual(result.returncode,0,(name,result.stderr))
                flags = ["DEBIT_RUN=artifact-replay","REQUEST_SIZING=fast","PROTECTED_RESERVE=paired","PROTECTED_CHARGE=direct"] if replay else [
                         "REQUEST_SIZING=stream","PROTECTED_RESERVE=split","PROTECTED_CHARGE=view"]
                self.assertEqual([a for a in result.stdout.splitlines() if a.startswith("--setenv")],
                                 ["--setenv=OASIS7_BENCH_"+a for a in flags])
                self.assertNotEqual(check("" if replay else "debit-run=scalar").returncode,0)
                for stray in ("debit-run=scalar","request-sizing=stream","protected-charge=view","protected-reserve=split"):
                    self.assertNotEqual(check(proof+stray).returncode,0)
        scope = self.load_probe(job)
        scope.update(stack=True,debit_run=True,debit_floors=True,reserve=True,run_sampling=True,direct_sizing=True)
        base = dict(batches=2,artifact_bytes=7,frame_calls=9,sampled_frames=1,sampled_frame_releases=1,
                    preparation_work_calls=65,sampled_work_calls=0,artifact_reserves=9,preparation_reserves=12,
                    indexed_reservations=11,fast_sizing=False,paired_reserve=False,direct_charge=False,
                    sampled_frame_reserve_ns=8,sampled_frame_release_ns=2,sampled_clock_ns=1)
        after = dict(base,fast_sizing=True,paired_reserve=True,direct_charge=True,grouped_debits=True,
                     reused_floor=True,debit_coverage=[16,0,0])
        def validate(left,right):
            for h,candidate in ((left,False),(right,True)):
                scope["check_frames"](h,candidate,"test")
                scope["check_sizing_arm"](h,candidate,"test")
                scope["check_debit_run"](h,candidate,dict(scenario_id="test",row_count=1,node_count=2,batch_rows=256))
            scope["check_host_counters"](right,left,"test",cross=True)
        validate(base,after)
        for bad in (dict(indexed_reservations=10),dict(preparation_work_calls=66),dict(direct_charge=False),
                    dict(paired_reserve=False),dict(fast_sizing=False),dict(debit_coverage=[17,0,0])):
            with self.assertRaises(ValueError):
                validate(base,dict(after,**bad))
        with self.assertRaises(ValueError):
            validate(dict(base,grouped_debits=False),after)

    def test_stack_worker_profile_rejects_overlapping_or_incomplete_stages(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        profile = self.load_probe(job)["worker_preparation"]
        def compute(**changes):
            tick = dict(prepare_ns=11,wait_and_verify_ns=3,calls=2,serial_stages=[dict(request_ns=2,spawn_ns=3)]*2)
            tick.update(changes)
            row = dict(worker_ticks=[tick]*64,samples_ns=[15]*64,parallel_worker_spawns=0)
            return profile({name:{"key":row} for name in ("base","measurements","base1","base2","candidate1","candidate2")},"key")
        result = compute()
        self.assertEqual(result["base"],dict(prepare=11,wait=3,other_tick=1,request=4,spawn=6,other_prepare=1))
        self.assertEqual(result["candidate2"],dict(prepare=11,wait=3,other_tick=1))
        for bad in (dict(calls=3),dict(prepare_ns=9),dict(wait_and_verify_ns=5)):
            with self.assertRaises(ValueError):
                compute(**bad)

    def test_fixed_run_requires_request_sampling_and_matching_executed_groups(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-fixed-run]')", job)
        guard = job[job.index('          if [[ "${FIXED_RUN:-false}"'):job.index('          if [[ "$TIERED"')]
        env = dict(os.environ,FIXED_RUN="true",REQUEST_SAMPLING="true",POOL_HINT="false",RUN_SAMPLING="true",
                   TIERED="false",SIZING="true",CHARGE="true",RESERVE="true",ADAPTER="false",DEBIT_RUN="true",DEBIT_FLOORS="true")
        for flag in ("REQUEST_SAMPLING","RUN_SAMPLING","RESERVE","DEBIT_FLOORS","TIERED","POOL_HINT"):
            other = "false" if env[flag] == "true" else "true"
            self.assertNotEqual(subprocess.run(["bash","-ec",guard],env={**env,flag:other},capture_output=True).returncode,0)
        self.check_replay_processes(job,guard,env,"fixed-run","groups=17","groups=0")

    def test_artifact_replay_requires_request_sampling_and_exact_coverage(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-artifact-replay]')", job)
        guard = job[job.index('          if [[ "${ARTIFACT_REPLAY:-false}"'):job.index('          if [[ "$TIERED"')]
        env = dict(os.environ,ARTIFACT_REPLAY="true",FIXED_RUN="false",REQUEST_SAMPLING="true",POOL_HINT="false",RUN_SAMPLING="true",
                   TIERED="false",SIZING="true",CHARGE="true",RESERVE="true",ADAPTER="false",DEBIT_RUN="true",DEBIT_FLOORS="true")
        for flag in ("REQUEST_SAMPLING","RUN_SAMPLING","RESERVE","DEBIT_FLOORS","TIERED","POOL_HINT","FIXED_RUN"):
            other = "false" if env[flag] == "true" else "true"
            self.assertNotEqual(subprocess.run(["bash","-ec",guard],env={**env,flag:other},capture_output=True).returncode,0)
        self.check_replay_processes(job,guard,env,"artifact-replay","calls=3 elements=7","calls=0 elements=0")
        check = self.load_probe(job)["check_artifact_replay"]
        ticks = [dict(batches=1,artifact_bytes=3),dict(batches=2,artifact_bytes=4)]
        proof = "artifact-replay calls=3 elements=7 plain=true"
        check([proof],iter(ticks))
        for bad in ([],[proof,proof],[proof.replace("3 elements=7","5 elements=6")],[proof+" extra"]):
            with self.assertRaises(ValueError):
                check(bad,ticks)

    def check_replay_processes(self,job,guard,env,mode,traced,plain):
        block = job[job.index("            local arm=stream"):job.index('            if [[ "$BOUND_SOURCE" == true ]]; then')]
        verify = job.split('grep -Fx "debit-run=$dispatch" "$log"; fi')[1].split('          }')[0]
        cmd = guard+'measure() { local name=$1; shift\n'+block+'\n printf "%s\\n" "$@"\n'+verify+'\n}\nmeasure "$1"'
        with tempfile.TemporaryDirectory() as d:
            log = Path(d)/"arm.txt"
            for name in ("base","base1","candidate1","candidate2","base2","candidate"):
                candidate = name.startswith("candidate")
                trace = name in ("base","candidate")
                stamp = "request-sampling traced=true plain=false" if trace else "request-sampling traced=false plain=true"
                proof = f"{mode} {traced} plain=false" if trace else f"{mode} {plain} plain=true"
                def check(marker,evidence):
                    log.write_text(f"{marker}\n{evidence}\nrequest-width-hits=2 reused-bytes=16 work-runs=17\n")
                    return subprocess.run(["bash","-ec",cmd,"_",name],env={**env,"log":str(log)},capture_output=True,text=True)
                good = check(stamp,proof if candidate else "")
                self.assertEqual(good.returncode,0,(name,good.stderr))
                self.assertEqual(good.stdout.splitlines(),[
                    "--setenv=OASIS7_BENCH_DEBIT_RUN="+(mode if candidate else "request-sampling"),
                    "--setenv=OASIS7_BENCH_REQUEST_SIZING=fast","--setenv=OASIS7_BENCH_PROTECTED_RESERVE=paired",
                    "--setenv=OASIS7_BENCH_PROTECTED_CHARGE=direct"])
                for bad in ("",stamp.replace("request-","run-"),stamp+"\npool-hint groups=0 changes=0 plain=true"):
                    self.assertNotEqual(check(bad,proof if candidate else "").returncode,0)
                self.assertNotEqual(check(stamp,"" if candidate else proof).returncode,0)
                if candidate:
                    self.assertNotEqual(check(stamp,proof.replace("=","=9",1)).returncode,0)

                    if mode == "artifact-replay":
                        if trace:
                            mixed = proof.replace("plain=false","plain=true")
                            self.assertNotEqual(check(stamp,mixed).returncode,0)
                            self.assertEqual(check(stamp.replace("plain=false","plain=true"),mixed).returncode,0)
                        for bad in (proof+"\n"+proof,proof+"\nfixed-run groups=0 plain=true",proof.replace("elements=","elements=9")):
                            self.assertNotEqual(check(stamp,bad).returncode,0)

    def test_request_sampling_requires_distinct_observers_and_identical_debit_modes(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-request-sampling]')", job)
        guard = job[job.index('          if [[ "${REQUEST_SAMPLING:-false}"'):job.index('          if [[ "$TIERED"')]
        env = dict(os.environ,REQUEST_SAMPLING="true",POOL_HINT="false",RUN_SAMPLING="true",TIERED="false",
                   SIZING="true",CHARGE="true",RESERVE="true",ADAPTER="false",DEBIT_RUN="true",DEBIT_FLOORS="true")
        for flag in ("RUN_SAMPLING","RESERVE","DEBIT_FLOORS","TIERED","POOL_HINT"):
            other = "false" if env[flag] == "true" else "true"
            self.assertNotEqual(subprocess.run(["bash","-ec",guard],env={**env,flag:other},capture_output=True).returncode,0)
        block = job[job.index("            local arm=stream"):job.index('            if [[ "$BOUND_SOURCE" == true ]]; then')]
        verify = job.split('grep -Fx "debit-run=$dispatch" "$log"; fi')[1].split('          }')[0]
        cmd = guard+'measure() { local name=$1; shift\n'+block+'\n printf "%s\\n" "$@"\n'+verify+'\n}\nmeasure "$1"'
        with tempfile.TemporaryDirectory() as d:
            log = Path(d)/"arm.txt"
            for name in ("base","base1","candidate1","candidate2","base2","candidate"):
                mode,wrong = ("request-sampling","run-sampling") if name.startswith("candidate") else ("run-sampling","request-sampling")
                states = (" traced=true plain=false"," traced=false plain=true")
                stamp,invalid = states if name in ("base","candidate") else states[::-1]
                def check(marker):
                    log.write_text(marker+"\n")
                    return subprocess.run(["bash","-ec",cmd,"_",name],env={**env,"log":str(log)},capture_output=True,text=True)
                good = check(mode+stamp)
                self.assertEqual(good.returncode,0,(name,good.stderr))
                self.assertEqual(good.stdout.splitlines(),[
                    "--setenv=OASIS7_BENCH_DEBIT_RUN="+mode,
                    "--setenv=OASIS7_BENCH_REQUEST_SIZING=fast","--setenv=OASIS7_BENCH_PROTECTED_RESERVE=paired",
                    "--setenv=OASIS7_BENCH_PROTECTED_CHARGE=direct"])
                for bad in ("",wrong+stamp,mode+invalid,mode+stamp+"\n"+wrong+stamp):
                    self.assertNotEqual(check(bad).returncode,0,(name,bad))

    def test_pool_hint_requires_matching_groups_and_capture_on_both_sides(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-pool-hint]')", job)
        guard = job[job.index('          if [[ "$POOL_HINT"'):job.index('          if [[ "$TIERED"')]
        env = dict(os.environ,POOL_HINT="true",RUN_SAMPLING="true",TIERED="false",SIZING="true",CHARGE="true",
                   RESERVE="true",ADAPTER="false",DEBIT_RUN="true",DEBIT_FLOORS="true")
        for flag in ("RUN_SAMPLING","RESERVE","DEBIT_FLOORS"):
            self.assertNotEqual(subprocess.run(["bash","-ec",guard],env={**env,flag:"false"},capture_output=True).returncode,0)
        block = job[job.index("            local arm=stream"):job.index('            if [[ "$BOUND_SOURCE" == true ]]; then')]
        verify = job.split('grep -Fx "debit-run=$dispatch" "$log"; fi')[1].split('          }')[0]
        cmd = guard+'measure() { local name=$1; shift\n'+block+'\n printf "%s\\n" "$@"\n'+verify+'\n}\nmeasure "$1"'
        with tempfile.TemporaryDirectory() as d:
            log = Path(d)/"arm.txt"
            for name in ("base","base1","candidate1","candidate2","base2","candidate"):
                hint = name.startswith("candidate")
                trace = name in ("base","candidate")
                stamp = "run-sampling traced=true plain=false" if trace else "run-sampling traced=false plain=true"
                proof = "pool-hint groups=17 changes=2 plain=false" if trace else "pool-hint groups=0 changes=0 plain=true"
                def check(marker, evidence):
                    log.write_text(f"{marker}\n{evidence}\nrequest-width-hits=2 reused-bytes=16 work-runs=17\n")
                    return subprocess.run(["bash","-ec",cmd,"_",name],env={**env,"log":str(log)},capture_output=True,text=True)
                good = check(stamp,proof if hint else "")
                self.assertEqual(good.returncode,0,(name,good.stderr))
                self.assertEqual(good.stdout.splitlines(),[
                    "--setenv=OASIS7_BENCH_DEBIT_RUN="+("pool-hint" if hint else "run-sampling"),
                    "--setenv=OASIS7_BENCH_REQUEST_SIZING=fast","--setenv=OASIS7_BENCH_PROTECTED_RESERVE=paired",
                    "--setenv=OASIS7_BENCH_PROTECTED_CHARGE=direct"])
                self.assertNotEqual(check("",proof if hint else "").returncode,0)
                self.assertNotEqual(check(stamp,"" if hint else proof).returncode,0)
                if hint:
                    self.assertNotEqual(check(stamp,proof.replace("groups=","groups=9")).returncode,0)

    def test_run_sampling_pins_debits_and_checks_actual_capture_state(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-run-sampling]')", job)
        check = self.load_probe(job)["check_host_counters"]
        idle = dict(batches=0, plan_ns=1)
        check(dict(idle,plan_ns=2),idle,"idle")
        with self.assertRaises(ValueError):
            check(dict(idle,direct_charge=True),idle,"idle")
        guard = job[job.index('          if [[ "$RUN_SAMPLING"'):job.index('          if [[ "$TIERED"')]
        env = dict(os.environ,RUN_SAMPLING="true",TIERED="false",SIZING="true",CHARGE="true",RESERVE="true",
                   ADAPTER="false",DEBIT_RUN="true",DEBIT_FLOORS="true")
        for flag,value in (("RESERVE","false"),("DEBIT_FLOORS","false"),("TIERED","true")):
            self.assertNotEqual(subprocess.run(["bash","-ec",guard],env={**env,flag:value},capture_output=True).returncode,0)
        block = job[job.index("            local arm=stream"):job.index('            if [[ "$BOUND_SOURCE" == true ]]; then')]
        verify = job.split('grep -Fx "debit-run=$dispatch" "$log"; fi')[1].split('          }')[0]
        for name in ("base","base1","candidate1","candidate2","base2","candidate"):
            flags = subprocess.check_output(["bash","-ec",guard+'measure() { local name=$1; shift\n' +
                block + '\n printf "%s\\n" "$@"; }\nmeasure "$1"',"_",name],text=True,env=env).splitlines()
            candidate = name.startswith("candidate")
            self.assertEqual(flags, ["--setenv=OASIS7_BENCH_DEBIT_RUN="+("run-sampling" if candidate else "reuse"),
                "--setenv=OASIS7_BENCH_REQUEST_SIZING=fast","--setenv=OASIS7_BENCH_PROTECTED_RESERVE=paired",
                "--setenv=OASIS7_BENCH_PROTECTED_CHARGE=direct"])
            for log,valid in (("",not candidate),("run-sampling traced=true plain=false",name=="candidate"),
                              ("run-sampling traced=true plain=true",name=="candidate"),
                              ("run-sampling traced=false plain=true",candidate and name!="candidate"),
                              ("run-sampling traced=false plain=false",False)):
                ret = subprocess.run(["bash","-ec",'check() { local log=/dev/stdin\n'+verify+'\n}\ncheck'],
                                     input=log,text=True,env={**env,"name":name})
                self.assertEqual(ret.returncode==0,valid,(name,log))

    def test_tiered_floors_pin_paired_admission_and_count_short_runs(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-tiered-floors]')", job)
        guard = job[job.index('          if [[ "$TIERED"'):job.index('          if [[ "$DEBIT_FLOORS"')]
        env = dict(os.environ,TIERED="true",SIZING="true",CHARGE="true",RESERVE="true",
                   ADAPTER="false",DEBIT_RUN="true",DEBIT_FLOORS="true")
        for flag in ("RESERVE","DEBIT_FLOORS"):
            self.assertNotEqual(subprocess.run(["bash","-ec",guard],env={**env,flag:"false"},capture_output=True).returncode,0)
        block = job[job.index("            local arm=stream"):job.index('            if [[ "$BOUND_SOURCE" == true ]]; then')]
        scope = self.load_probe(job)
        scope.update(reserve=True, debit_run=True, debit_floors=True, tiered=True)
        row = dict(scenario_id="tiered",node_count=1,row_count=257,batch_rows=256)
        for name in ("base","base1","candidate1","candidate2","base2","candidate"):
            flags = subprocess.check_output(["bash","-ec",guard+'measure() { local name=$1; shift\n' +
                block + '\n printf "%s\\n" "$@"; }\nmeasure "$1"',"_",name],text=True,env=env).splitlines()
            candidate = name.startswith("candidate")
            self.assertEqual(flags, ["--setenv=OASIS7_BENCH_DEBIT_RUN="+("tiered" if candidate else "reuse"),
                "--setenv=OASIS7_BENCH_REQUEST_SIZING=fast","--setenv=OASIS7_BENCH_PROTECTED_RESERVE=paired",
                "--setenv=OASIS7_BENCH_PROTECTED_CHARGE=direct"])
            h = dict(batches=2,grouped_debits=True,reused_floor=True,frame_calls=204,sampled_frames=1,
                     indexed_reservations=210,paired_reserve=True,direct_charge=True,artifact_reserves=202,
                     preparation_reserves=206,sampled_frame_releases=1,preparation_work_calls=3000,
                     sampled_work_calls=2,artifact_bytes=200,debit_coverage=[402,1,100],
                     sampled_frame_reserve_ns=112,sampled_frame_release_ns=38,sampled_clock_ns=22)
            if candidate:
                h["checked_short_runs"] = 200
            scope["check_debit_run"](h,candidate,row)
            scope["check_frames"](h,candidate,"tiered")
            for bad in (dict(h,checked_short_runs=199),dict(h,checked_short_runs=200.0),dict(h,reused_floor=False)):
                with self.assertRaises(ValueError):
                    scope["check_debit_run"](bad,candidate,row)
            with self.assertRaises(ValueError):
                scope["check_debit_run"](h,not candidate,row)
            with self.assertRaises(ValueError):
                scope["check_frames"](dict(h,paired_reserve=False),candidate,"tiered")

    def test_preparation_adapter_requires_direct_debits_and_observed_arm(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        scope = self.load_probe(job)
        check = scope["check_adapter"]
        scope["adapter"] = True
        base = dict(batches=1, direct_charge=True, preparation_work_calls=9, inline_adapter=False)
        check(base, "base", "scoped")
        check(dict(base, inline_adapter=True), "candidate", "inline")
        check(dict(batches=0), "candidate", "empty")
        for bad in (base, dict(batches=1), dict(base, inline_adapter=True, direct_charge=False),
                    dict(base, inline_adapter=True, preparation_work_calls=0), dict(base, batches=0)):
            with self.assertRaises(ValueError):
                check(bad, "candidate", "wrong arm")
        scope["adapter"] = False
        with self.assertRaises(ValueError):
            check(base, "base", "unexpected arm")

    def test_artifact_counts_and_nested_intervals_fail_closed(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        check = self.load_probe(job)["check_artifact"]
        tick = dict(batches=2, artifact_fields=2, artifact_bytes=8, artifact_work_calls=88,
                    artifact_reserves=10, preparation_work_calls=100, preparation_reserves=15,
                    envelope_ns=6, template_artifact_ns=5, request_sizing_ns=10, request_artifact_ns=9)
        check(tick, "two batches", 1)
        check(dict(tick, batches=0, artifact_fields=0, artifact_bytes=0, artifact_work_calls=0,
                   artifact_reserves=0, request_sizing_ns=0, request_artifact_ns=0), "template only", 1)
        for bad in (dict(artifact_fields=1), dict(artifact_reserves=9), dict(artifact_work_calls=89),
                    dict(artifact_work_calls=68), dict(artifact_work_calls=108, preparation_work_calls=120),
                    dict(preparation_work_calls=87), dict(preparation_reserves=9), dict(artifact_fields=2.0),
                    dict(request_artifact_ns=0), dict(request_artifact_ns=11),
                    dict(template_artifact_ns=0), dict(template_artifact_ns=7),
                    dict(template_artifact_ns=0, envelope_ns=0)):
            with self.assertRaises(ValueError):
                check(dict(tick, **bad), "bad artifact sample", 1)

    def test_catalog_counts_only_usage_workers_and_fails_closed(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-rule-plan-catalog]')", job)
        self.assertLess(job.index('--prepare-catalog'), job.index('OASIS7_BENCH_CATALOG_PINS='))
        self.assertNotIn('--setenv=OASIS7_BENCH_CATALOG_PINS', job)
        self.assertIn('--verify-catalog', job)
        scope = self.load_probe(job)
        check = scope['check_graph']
        from collections import Counter
        host = Counter(runner_ns=10, prepare_call_ns=6, request_sizing_ns=4, block_ns=7, backoff_ns=5, schedule_ns=18)
        worker = dict(prepare_ns=3, wait_and_verify_ns=50)
        parts = scope["partition"](host, worker, 20, True, 0)
        self.assertEqual((parts["poll"], parts["outside"], parts["runner_other"]), (2, 2, 1))
        for bad in (dict(request_sizing_ns=7), dict(backoff_ns=8), dict(schedule_ns=16), dict(plan_ns=3)):
            with self.assertRaises(ValueError):
                scope["partition"](Counter({**host, **bad}), worker, 20, True, 0)
        stage = dict(load_ns=1, compile_ns=0, engine_ns=2, vm_ns=2, instantiate_ns=1, entry_ns=1)
        t = dict(calls=5, spawns=5, request_bytes=5, response_bytes=2, parallel_stages=[stage]*4)
        row = dict(scenario_id='case', mode='wasm_parallel_4mod', steady_state_ticks=1,
                   workload_shape='diamond', state_progression='fixed', node_count=4, group_count=1,
                   row_count=256, batch_rows=256, subscriber_fanout=1, samples_ns=[25],
                   worker_ticks=[t], worker_calls=5, worker_spawns=5, parallel_worker_spawns=4,
                   request_wire_bytes=5, response_wire_bytes=2)
        self.assertEqual(check(row, row, True, True)['parallel'], 4)
        for bad in (dict(t, parallel_stages=[]), dict(t, parallel_stages=[stage]*5),
                    dict(t, response_bytes=3), dict(t, serial_stages=[stage]),
                    dict(t, parallel_stages=[dict(stage, load_ns=0, compile_ns=1)]*4)):
            with self.assertRaises(ValueError):
                check(dict(row, worker_ticks=[bad]), row, True, True)
        with self.assertRaises(ValueError):
            check(row, row, False, True)
        self.assertEqual(scope['metrics']([dict(samples_ns=list(range(1,33)), total_wall_ns=528)])['p95_ns'], 31)

    def test_zero_floor_only_changes_the_disposable_host_in_a_balanced_matrix(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-rule-plan-host]')", job)
        self.assertIn('if [[ "$HOST_FLOOR" == true && "$AOT_WORKER" != true ]]', job)
        self.assertIn("if: env.HOST_FLOOR == 'true'", job)
        self.assertIn('git checkout-index --all --prefix="$probe/"', job)
        self.assertIn('if [[ "$name" == floor-* ]]; then binary="$floor"; fi', job)
        self.assertIn('sha256sum -c "$out/floor-sources.sha256"', job)
        self.assertIn('sha256sum -c "$out/floor.sha256"', job)
        step = job.split('Build the disposable read-only floor probe')[1]
        code = textwrap.dedent(step.split("""python3 - "$probe/$src" <<'PY'""")[1].split('          PY')[0])
        with tempfile.TemporaryDirectory() as tmp:
            copy = Path(tmp) / 'memory_budget.rs'
            source = ROOT / 'crates/oasis7_proto/src/memory_budget.rs'
            original = source.read_bytes() if source.is_file() else b'drift'
            copy.write_bytes(original)
            command = [sys.executable, '-c', code, str(copy)]
            # A later unrelated budget edit must disable only this opt-in experiment.
            if hashlib.sha256(original).hexdigest() in code:
                self.assertEqual(subprocess.run(command, capture_output=True).returncode, 0)
                self.assertIn(b'if used > admission_limit', copy.read_bytes())
                self.assertNotIn(b'fetch_sub(0, Ordering::AcqRel)', copy.read_bytes())
            self.assertNotEqual(subprocess.run(command, capture_output=True).returncode, 0)
        block = job[job.index('            warm='):].split('            sha256sum -c "$out/binaries.sha256"')[0]
        mock = """
            set -eu
            candidate=original
            RUNNER_TEMP=/tmp
            out=unused
            measure() { echo "$1" "$2" "${@:5}"; }
            sha256sum() { :; }
        """
        for enabled in ('true', 'false'):
            result = subprocess.run(['bash', '-c', mock + block], text=True, capture_output=True,
                                    env={**os.environ, 'HOST_FLOOR': enabled, 'CATALOG': 'false'}, check=True)
            arms = ['base', 'floor-base', 'candidate', 'floor-candidate'] if enabled == 'true' else ['base', 'candidate']
            order = [a+'1' for a in arms] + [a+'2' for a in reversed(arms)]
            plain = [line.split() for line in result.stdout.splitlines() if 'NO_HOST_TRACE' in line]
            self.assertEqual([row[0] for row in plain], order)
            for name, binary, *flags in plain:
                self.assertEqual(binary == 'original', not name.startswith('floor-'))
                self.assertEqual('--setenv=OASIS7_BENCH_WEAR_AOT=1' in flags, 'candidate' in name)

        for sizing, charge in itertools.product(("true","false"), repeat=2):
            env = {**os.environ, 'HOST_FLOOR': 'false', 'CATALOG': 'true', 'SIZING': sizing, 'CHARGE': charge}
            result = subprocess.run(['bash', '-c', mock + block], text=True, capture_output=True, env=env, check=True)
            lines = result.stdout.splitlines()
            self.assertEqual([line.split()[0] for line in lines], ['base','base1','candidate1','candidate2','base2','candidate'])
            for i, line in enumerate(lines):
                arm = 'aot' if 'true' in (sizing, charge) or 'candidate' in line else 'jit'
                self.assertEqual([a for a in line.split() if 'CATALOG_ARM=' in a], ['--setenv=OASIS7_BENCH_CATALOG_ARM='+arm])
                self.assertEqual('CHILD_TRACE=1' in line, i in (0, 5))

    def test_rule_plan_control_requires_extra_opt_in_and_uses_the_same_worker(self):
        raw = (ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text()
        job = workflow_jobs(raw)['rule-plan-short']
        opt_in = "github.event_name == 'pull_request' && contains(github.event.pull_request.body, '[compare-rule-plan-base]')"
        self.assertEqual(job.count(opt_in), 2)
        self.assertIn("      - crates/oasis7_runtime/src/world/paid_rule_plan_evidence.rs", raw)
        self.assertIn("git checkout-index --all", job)
        page = "crates/oasis7_world_state_control/src/control_page_protected.rs"
        self.assertIn("/"+page,job)
        self.assertIn("page="+page,job)
        self.assertIn('"$page"',job.split("sources=(")[1].split(")")[0])
        self.assertIn('test "$(git -C rule-plan-base rev-parse HEAD)" = "$BASE_SHA"', job)
        self.assertIn('if [[ "$COMPARE" == true ]]', job)
        self.assertIn('base1 candidate1 candidate2 base2', job)
        self.assertIn('--setenv=OASIS7_BENCH_NO_HOST_TRACE=1', job)
        setup, measure = job.split('Measure only the benchmark process tree')
        self.assertEqual(setup.count('OASIS7_WASM_WORKER_TEST_BIN=$PWD/$worker'), 1)
        self.assertEqual(measure.count('OASIS7_WASM_WORKER_TEST_BIN='), 1)
        self.assertIn('assert len(a["evidence_digest"]) == 32', job)
        self.assertIn('assert "host_ticks" not in s', job)

    def test_matched_report_uses_raw_probe_off_ticks_and_wall_time(self):
        raw = (ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text()
        step = workflow_jobs(raw)['rule-plan-short'].split('Compare complete serial samples')[1]
        code = textwrap.dedent(step.split("python3 - <<'PY'\n")[1].split('\n          PY')[0])
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            summary = root / 'step.md'

            def run(host='false'):
                return subprocess.run([sys.executable, '-c', code], cwd=root, capture_output=True,
                                      env={**os.environ, 'HOST_FLOOR': host, 'GITHUB_STEP_SUMMARY': str(summary)}, text=True)

            for name in ('base', 'measurements', 'base1', 'base2', 'candidate1', 'candidate2'):
                cases = []
                candidate = name.startswith('candidate')
                for rows in (None, 0, 1, 255, 256, 257, 512, 4096):
                    for mode in ('native_v0', 'wasm_1mod'):
                        advancing = rows is None
                        prefix = 'advancing_64t_' if advancing else ''
                        count = 64 if advancing else 16
                        size = 256 if advancing else rows
                        s = dict(scenario_id=f'{prefix}f8_factory_wear_r{size}_{mode}',
                                 workload_shape='factory_wear_v1_f8_candidate',
                                 row_count=size, batch_rows=256, steady_state_ticks=count,
                                 samples_ns=[105_000_000 if candidate else 100_000_000] * count,
                                 cold_start_ns=110 if candidate else 100, total_wall_ns=count * 200_000_000,
                                 rss=dict(exact_tree_peak=True, cgroup_memory_peak_bytes=1000),
                                 worker_ticks=[dict(calls=0, spawns=0, request_bytes=0, response_bytes=0)] * count,
                                 state_root_after=[0]*32, fuel_used_total=0, request_wire_bytes=0,
                                 response_wire_bytes=0, worker_calls=0, worker_spawns=0, pending_fifo_backlog_after=0)
                        if name in ('base', 'measurements'):
                            s['host_ticks'] = [dict(prefix_root=[1], evidence_digest=[1]*32)] * count
                        if advancing:
                            values = [95_000_000 if candidate else 100_000_000] * count
                            if name == 'candidate2' and mode == 'wasm_1mod':
                                values[-3:] = [180_000_000] * 3
                                s['total_wall_ns'] *= 2
                            s['wear_progress'] = dict(requested_ticks=count, first_tick=0, last_tick=count,
                                                      first_height=0, last_height=count*2, active_rows=[8]*count,
                                                      route=mode, end_to_end_ns=values)
                        if name == 'candidate1' and rows == 257 and mode == 'native_v0':
                            # Rank 31 of 32 sees the second-largest sample, not the mean of two maxima.
                            s['samples_ns'][-2:] = [106_000_000, 180_000_000]
                            s['cold_start_ns'] = 111
                        cases.append(s)
                cases.extend(dict(scenario_id=str(i), workload_shape='other') for i in range(66-len(cases)))
                path = root / f'{name}.json'
                path.write_text(json.dumps(dict(environment={}, scenarios=cases)))
            result = run()
            self.assertEqual(result.returncode, 0, result.stderr)
            report = (root / 'paired.md').read_text()
            self.assertEqual(summary.read_text(), report)
            self.assertIn('advancing 256 wasm_1mod | 128 | 100.000 → 95.000 | -5.00%', report)
            self.assertIn('100.000 → 180.000 | 5.000 → 3.333', report)
            self.assertIn('fixed 257 native_v0 | 32 | 100.000 → 106.000', report)
            self.assertIn('fixed 257 native_v0 p95 regression', report)
            self.assertIn('fixed 257 native_v0 cold start regression', report)
            self.assertIn('wasm_1mod p99 regression', report)
            self.assertIn('wasm_1mod throughput fell', report)
            self.assertEqual(result.stdout.count('::warning::'), 4)
            self.assertNotEqual(run('true').returncode, 0)
            for source in ('base', 'measurements', 'base1', 'base2', 'candidate1', 'candidate2'):
                target = 'aot' if source == 'measurements' else source
                (root / f'floor-{target}.json').write_bytes((root / f'{source}.json').read_bytes())
            paired = run('true')
            self.assertEqual(paired.returncode, 0, paired.stderr)
            full = (root / 'paired.md').read_text()
            self.assertEqual(full.count('original → read-only zero floor'), 2)
            self.assertIn('advancing 256 wasm_1mod | 128 | 95.000 → 95.000', full)
            drift = root / 'floor-aot.json'
            data = json.loads(drift.read_text())
            data['scenarios'][1]['host_ticks'][0]['evidence_digest'][0] = 0
            drift.write_text(json.dumps(data))
            self.assertNotEqual(run('true').returncode, 0)
            # One reversed pair still needs a warning even when the pooled p95 meets the target.
            cases[1]['wear_progress']['end_to_end_ns'][-4] = 180_000_000
            path.write_text(json.dumps(dict(environment={}, scenarios=cases)))
            changed = run()
            self.assertEqual(changed.returncode, 0, changed.stderr)
            self.assertIn('both pairs faster', changed.stdout)
            cases[0]['wear_progress']['end_to_end_ns'].pop()
            path.write_text(json.dumps(dict(environment={}, scenarios=cases)))
            self.assertNotEqual(run().returncode, 0)

    def test_native_tail_is_opt_in_balanced_and_rejects_incomplete_samples(self):
        raw = (ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text()
        job = workflow_jobs(raw)['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[native-tail-10431]')", job)
        self.assertIn('6a5821fc3dfac9e037892301b695306f831ffebb', job)
        self.assertIn('test "$COMPARE" == true', job)
        self.assertIn('sequence=ABBA', job)
        self.assertIn('sequence=BAAB', job)
        self.assertIn("contains(github.event.pull_request.body, '[native-floor-tail]')", job)
        self.assertIn("if: env.NATIVE_TAIL != 'true' && env.FLOOR_TAIL != 'true'", job)
        self.assertIn("if: env.HOST_FLOOR == 'true' || env.FLOOR_TAIL == 'true'", job)
        self.assertIn('Use [native-floor-tail] only with [run-rule-plan-short]', job)
        start = job.index('          if [[ "$NATIVE_TAIL" == true || "$FLOOR_TAIL" == true ]]')
        script = job[start:job.index('            exit 0', start)] + '          fi'
        mock = """
            set -eu
            candidate=original
            out=unused
            RUNNER_TEMP=/tmp
            measure() { echo "$1" "$2" "${args[@]}" "${@:5}"; }
            sha256sum() { :; }
        """
        runs = subprocess.run(['bash', '-c', mock+script], text=True, check=True, capture_output=True,
                              env={**os.environ, 'NATIVE_TAIL':'false', 'FLOOR_TAIL':'true'})
        lines = runs.stdout.splitlines()
        self.assertEqual(len(lines), 48)
        for index, line in enumerate(lines):
            name, binary, option, block, flag, ticks, *extra = line.split()
            trace = 'off' if index < 24 else 'on'
            arm = ('BAAB' if index // 4 % 2 else 'ABBA')[index % 4]
            self.assertEqual(name, f'{trace}-{index//4%6}-{index%4}-{arm}')
            self.assertEqual(binary == 'original', arm == 'A')
            self.assertEqual((option, block, flag, ticks), ('--native-floor-order', str(index//4%6), '--steady-ticks', '96'))
            self.assertEqual(bool(extra), trace == 'off')
        step = job.split('Report NativeV0 tail')[1]
        code = textwrap.dedent(step.split("python3 - <<'PY'\n")[1].split('\n          PY')[0])
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            summary = root / 'step.md'
            def run(floor='false'):
                return subprocess.run([sys.executable, '-c', code], cwd=root, capture_output=True,
                                      env={**os.environ, 'FLOOR_TAIL':floor, 'GITHUB_STEP_SUMMARY': str(summary)}, text=True)

            (root / 'binaries.sha256').write_text('worker  bench')
            for trace in ('off', 'on'):
                for block, order in enumerate(((255,256,257), (257,256,255), (256,257,255),
                                               (255,257,256), (257,255,256), (256,255,257))):
                    for pos, arm in enumerate('BAAB' if block % 2 else 'ABBA'):
                        results = []
                        for rows in order:
                            dt = (106 if rows == 256 else 105) if arm == 'B' else 100
                            s = dict(scenario_id=f'f8_factory_wear_r{rows}_native_v0',
                                     state_progression='fixed_snapshot_shadow_tick', mode='native_v0',
                                     row_count=rows, batch_rows=256, steady_state_ticks=96,
                                     samples_ns=[dt*1000000]*96, state_root_after=str(rows),
                                     worker_calls=0, worker_spawns=0, pending_fifo_backlog_before=1,
                                     pending_fifo_backlog_after=0, rss=dict(exact_tree_peak=True,
                                                                           cgroup_memory_peak_bytes=100))
                            if trace == 'on':
                                s['host_ticks'] = [dict(prefix_root=str(rows), fifo_ns=1, settle_ns=2, output_ns=3)]*96
                            results.append(dict(scenario=s, thread_cpu_ns=[99000000]*96,
                                                before_fifo_ns=[1]*96 if trace == 'on' else []))
                        path = root / f'{trace}-{block}-{pos}-{arm}.json'
                        data = dict(schema='oasis7.rule_plan.native_tail.v1', worker_sha256='worker',
                                    artifact_digests={'wear':'abc'}, results=results)
                        path.write_text(json.dumps(data))
            result = run()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.count('::warning::'), 1)
            self.assertIn('256', result.stdout)
            self.assertIn('100.000 → 106.000', summary.read_text())
            self.assertEqual((root / 'native-tail.md').read_text(), summary.read_text())
            results[0]['thread_cpu_ns'].pop()
            path.write_text(json.dumps(data))
            self.assertNotEqual(run().returncode, 0)
            results[0]['thread_cpu_ns'].append(1)
            results[0]['scenario']['state_root_after'] = 'wrong'
            path.write_text(json.dumps(data))
            self.assertNotEqual(run().returncode, 0)
            for path in root.glob('*.json'):
                data = json.loads(path.read_text())
                data['schema'] = 'oasis7.rule_plan.native_floor_tail.v1'
                for result in data['results']:
                    result['thread_events'] = [[0,1,2,0]]*96
                    scenario = result['scenario']
                    rows = 4096 if scenario['row_count'] == 255 else scenario['row_count']
                    scenario.update(row_count=rows, state_root_after=str(rows),
                                    scenario_id=f'f8_factory_wear_r{rows}_native_v0')
                    for tick in scenario.get('host_ticks', []):
                        tick['prefix_root'] = str(rows)
                path.write_text(json.dumps(data))
            self.assertEqual(run('true').returncode, 0)
            self.assertIn('4096', (root/'native-tail.md').read_text())
            for bad in ([[0]*4]*95, [[0]*3]*96, [[0,0,-1,0]]*96):
                data['results'][0]['thread_events'] = bad
                path.write_text(json.dumps(data))
                self.assertNotEqual(run('true').returncode, 0)


if __name__ == '__main__':
    unittest.main()
