#!/usr/bin/env python3
"""Route verified package sources to the fixed canonical WASM job environment."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import re
import stat
import subprocess
import tomllib

IMAGE = ('ghcr.io/nil-studio/oasis7/ci-rust-ordinary-builder@sha256:'
         '714b3f428097659c56639b37083269f04a67f1dcbde56cdcef501a7b18d3c7a8')
CHECKOUT = Path('/home/runner/work/oasis7/oasis7')
SHA = re.compile(r'[0-9a-f]{40}')
TOOLCHAIN = dict(channel='1.96.0', components=['rustfmt', 'clippy'],
                 targets=['wasm32-unknown-unknown'])
ARTIFACTS = 'crates/oasis7_runtime/src/world/artifacts/'
COUNTS = {'m1': 10, 'm4': 22, 'm5': 5}


def json_object(data):
    def unique(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise ValueError('duplicate sync evidence field')
            result[key] = value
        return result
    return json.loads(data, object_pairs_hook=unique)


def hashes(data):
    result = {}
    for line in data.decode().splitlines():
        fields = line.split()
        if not fields:
            continue
        if fields[0] in result:
            raise ValueError('duplicate approved module')
        platforms = {}
        for field in fields[1:]:
            platform, value = field.split('=', 1)
            if platform in platforms or not re.fullmatch('[0-9a-f]{64}', value):
                raise ValueError('invalid approved platform hash')
            platforms[platform] = value
        result[fields[0]] = platforms['linux-x86_64']
    return result


def source_contract(source):
    """Qualification routing only; the existing native checker verifies freshness."""
    if not SHA.fullmatch(source):
        raise ValueError('invalid planned source')
    channel = compiler_channel(source)
    raw = regular_blob(source, ARTIFACTS + 'builtin_wasm_candidate_baseline.v1.json')
    baseline = json_object(raw)
    for key, value in {'descriptor_schema_version': 1, 'purpose': 'candidate-build',
                       'source_input_rule_version': 2, 'receipt_schema_version': 4,
                       'identity_schema_version': 2, 'target': 'wasm32-unknown-unknown',
                       'profile': 'release'}.items():
        if type(baseline.get(key)) is not type(value) or baseline[key] != value:
            raise ValueError('unsupported current-source baseline protocol')
    for key, value in {'wasm_toolchain': 'nightly-2025-12-11',
                       'wasm_target': 'wasm32-unknown-unknown', 'wasm_build_std': '1',
                       'wasm_build_std_components': 'std,panic_abort',
                       'container_platform': 'linux-x86_64'}.items():
        if baseline.get('build_recipe', {}).get(key) != value:
            raise ValueError('unsupported canonical compiler recipe')
    driver = regular_blob(source, 'scripts/ci-m1-wasm-summary.sh')
    if b'--candidate-baseline-check "$repo_root" "$metadata_dir" "$module_set"' not in driver:
        raise ValueError('source lacks the mandatory native candidate checker')
    if set(baseline['module_sets']) != set(COUNTS):
        raise ValueError('incomplete current-source module sets')
    approved, members, frozen, entries = {}, {}, {}, {}
    for group, count in COUNTS.items():
        ids = regular_blob(source, ARTIFACTS + group + '_builtin_module_ids.txt').decode().splitlines()
        if len(ids) != len(set(ids)) or len(ids) != count:
            raise ValueError('incorrect current-source module membership')
        members[group] = ids
        record = baseline['module_sets'][group]
        if type(record['module_count']) is not int or record['module_count'] != count:
            raise ValueError('incorrect baseline module count')
        for kind, suffix in (('hash', 'sha256'), ('identity', 'identity.json')):
            name = f'{group}_builtin_modules.source-rule2-candidate.{suffix}'
            if (record[kind + '_file'] != name or hashlib.sha256(regular_blob(source, ARTIFACTS + name)).hexdigest()
                    != record[kind + '_sha256']):
                raise ValueError('candidate file differs from its descriptor')
            legacy = f'{group}_builtin_modules.{suffix}'
            frozen[legacy] = hashlib.sha256(regular_blob(source, ARTIFACTS + legacy)).hexdigest()
        candidate = json_object(regular_blob(source, ARTIFACTS + record['identity_file']))
        if (candidate.get('purpose') != 'candidate-build'
                or candidate.get('build_recipe') != baseline['build_recipe']
                or len(candidate['modules']) != count
                or {entry['module_id'] for entry in candidate['modules']} != set(ids)):
            raise ValueError('candidate identity purpose, recipe or membership differs')
        entries.update({entry['module_id']: entry for entry in candidate['modules']})
        values = hashes(regular_blob(source, ARTIFACTS + group + '_builtin_modules.sha256'))
        if set(values) != set(ids):
            raise ValueError('legacy release membership differs')
        approved.update(values)
    if frozen != baseline['frozen_release_sha256']:
        raise ValueError('frozen historical release bytes differ')
    if set(baseline['generation_executions']) != set(approved):
        raise ValueError('generation membership differs')
    # Read the actual shared Runtime version and independent Cargo package version.
    versions = regular_blob(source, 'crates/oasis7_wasm_store/src/lib.rs').decode()
    expected = {'M1_AGENT_DEFAULT_MODULE_VERSION': '0.1.0', 'M1_POWER_MODULE_VERSION': '0.1.0',
                'M1_STORAGE_POWER_MODULE_VERSION': '0.2.0', 'M4_ECONOMY_MODULE_VERSION': '0.1.0',
                'M5_GAMEPLAY_MODULE_VERSION': '0.1.0'}
    actual = {}
    for name, value in expected.items():
        found = re.findall(r'^pub const ' + name + r': &str = "([^"\n]+)";$', versions, re.M)
        if found != [value]:
            raise ValueError('unsupported active Runtime module version: ' + name)
        actual[name] = found[0]
    package = tomllib.loads(regular_blob(source,
        'crates/oasis7_builtin_wasm_modules/m1_power_storage/Cargo.toml').decode())['package']
    if (package['name'] != 'oasis7_builtin_wasm_m1_power_storage'
            or package['version'] != actual['M1_STORAGE_POWER_MODULE_VERSION']):
        raise ValueError('Storage Cargo and Runtime versions differ')
    selector = regular_blob(source, 'crates/oasis7_runtime/src/m1_builtin_wasm_artifact.rs').decode()
    prefix = """fn hash_manifest_for_module(module_id: &str) -> Option<Vec<&'static str>> {
    let manifest = if module_id == super::M1_STORAGE_POWER_MODULE_ID {
        M1_STORAGE_V2_HASH_MANIFEST
    } else {
        M1_BUILTIN_HASH_MANIFEST
    };
    for line in manifest.lines() {"""
    if prefix not in selector:
        raise ValueError('unknown Runtime active artifact selector')
    identity_selector = """pub(crate) fn m1_builtin_module_artifact_identity(
    module_id: &str,
    wasm_hash: &str,
) -> Result<ModuleArtifactIdentity, WorldError> {
    let current_storage_hash = storage_power_v2_hash_matches(wasm_hash);
    let (manifest, filename) =
        if module_id == super::M1_STORAGE_POWER_MODULE_ID && current_storage_hash {
            (
                M1_STORAGE_V2_IDENTITY_MANIFEST,
                "m1_storage_power_v0_2_0.identity.json",
            )
        } else {
            (
                M1_BUILTIN_IDENTITY_MANIFEST,
                "m1_builtin_modules.identity.json",
            )
        };
    super::builtin_wasm_identity_manifest::module_artifact_identity_from_manifest(
        manifest, filename, module_id, wasm_hash,
    )
}"""
    if selector.count(identity_selector) != 1:
        raise ValueError('unknown Runtime current/legacy identity selection')
    name = 'm1_storage_power_v' + package['version'].replace('.', '_')
    for const, suffix in (('HASH', 'sha256'), ('IDENTITY', 'identity.json')):
        expected_include = (f'const M1_STORAGE_V2_{const}_MANIFEST: &str =\n'
                            f'    include_str!("world/artifacts/{name}.{suffix}");')
        if expected_include not in selector:
            raise ValueError('Runtime version-specific artifact include differs')
    version_hash = hashes(regular_blob(source, ARTIFACTS + name + '.sha256'))
    identity = json_object(regular_blob(source, ARTIFACTS + name + '.identity.json'))
    if (type(identity.get('schema_version')) is not int or identity['schema_version'] != 2
            or set(version_hash) != {'m1.power.storage'} or len(identity['modules']) != 1
            or identity['modules'][0]['module_id'] != 'm1.power.storage'
            or hashes(('m1.power.storage ' + ' '.join(identity['modules'][0]['hash_tokens'])).encode()) != version_hash
            or identity.get('purpose') is not None):
        raise ValueError('approved Storage release identity differs')
    approved.update(version_hash)
    return dict(baseline_sha256=hashlib.sha256(raw).hexdigest(), members=members,
                approved=approved, frozen=frozen, storage_version=package['version'],
                entries=entries, build_recipe=baseline['build_recipe'], compiler_channel=channel)


def git(*args):
    return subprocess.check_output(['git', '--no-pager', *args], timeout=15, stderr=subprocess.DEVNULL)


def regular_blob(source, path):
    rows = git('ls-tree', source, '--', path).decode().splitlines()
    if len(rows) != 1 or rows[0].split('\t')[-1] != path or not rows[0].startswith(('100644 blob ', '100755 blob ')):
        raise ValueError('missing or nonregular package source input: ' + path)
    return git('show', f'{source}:{path}')


def eligible(env):
    if any(env.get(key) != value for key, value in {
        'GITHUB_REPOSITORY': 'nil-studio/oasis7', 'RUNNER_ENVIRONMENT': 'github-hosted',
        'RUNNER_OS': 'Linux', 'RUNNER_ARCH': 'X64',
    }.items()):
        return False
    sha = env.get('GITHUB_SHA', '')
    if not SHA.fullmatch(sha) or env.get('GITHUB_WORKFLOW_SHA') != sha:
        return False
    workflow = env.get('GITHUB_WORKFLOW_REF', '')
    if env.get('GITHUB_EVENT_NAME') == 'workflow_dispatch':
        return env.get('GITHUB_REF') == 'refs/heads/main' and workflow in {
            f'nil-studio/oasis7/.github/workflows/{name}-packages.yml@refs/heads/main'
            for name in ('release', 'mainnet')}
    ref = env.get('GITHUB_REF', '')
    return (env.get('GITHUB_EVENT_NAME') == 'push' and ref.startswith('refs/tags/')
            and workflow == 'nil-studio/oasis7/.github/workflows/release-packages.yml@' + ref)


def compiler_channel(source):
    config = tomllib.loads(regular_blob(source, 'rust-toolchain.toml').decode()).get('toolchain', {})
    if (git('ls-tree', source, '--', 'rust-toolchain').strip()
            or set(config) != set(TOOLCHAIN)
            or config.get('components') != TOOLCHAIN['components']
            or config.get('targets') != TOOLCHAIN['targets']
            or not isinstance(config.get('channel'), str)
            or not re.fullmatch(r'1\.[0-9]+\.[0-9]+', config['channel'])):
        raise ValueError('unsupported planned compiler contract')
    return config['channel']


def compatible(source):
    if not SHA.fullmatch(source):
        return False
    try:
        if compiler_channel(source) != TOOLCHAIN['channel']:
            return False
        for module in (1, 4, 5):
            regular_blob(source, f'scripts/sync-m{module}-builtin-wasm-artifacts.sh')
        return True
    except (OSError, ValueError, UnicodeError, subprocess.SubprocessError):
        return False


def selected(source, env):
    # Source qualification does not promote a historical product into outer-root authority.
    return (eligible(env) and source == env.get('GITHUB_WORKFLOW_SHA') and compatible(source))


def preflight(source):
    if (not selected(source, os.environ)
            or os.environ.get('GITHUB_JOB') != 'release_gate_runtime_sync'):
        raise ValueError('runtime sync requires the trusted hosted package job and fixed image')
    environment_preflight(source)


def environment_preflight(source):
    """Check capabilities; this component check does not grant package authority."""
    if (not compatible(source) or 'OASIS7_WASM_BUILD_IN_CONTAINER' in os.environ
            or (os.getuid(), os.getgid()) != (0, 0)):
        raise ValueError('runtime sync requires the fixed trusted-root compiler environment')
    source_contract(source)
    workspace = Path(os.environ['GITHUB_WORKSPACE'])
    if not workspace.samefile(CHECKOUT) or git('rev-parse', 'HEAD').decode().strip() != source:
        raise ValueError('runtime sync requires the exact physical planned checkout')
    release = platform.freedesktop_os_release()
    if release.get('ID') != 'ubuntu' or release.get('VERSION_ID') != '24.04':
        raise ValueError('runtime sync requires Ubuntu 24.04')
    # Import only the executing workflow's saved helper, never historical product glue.
    helper = Path(__file__).with_name('ci-test-artifacts.py')
    workflow = os.environ['GITHUB_WORKFLOW_SHA']
    for path in (Path(__file__), helper, Path(__file__).with_name('package-runtime-sync-check.sh')):
        if path.is_symlink() or path.read_bytes() != regular_blob(workflow, 'scripts/' + path.name):
            raise ValueError('runtime sync tools differ from the executing workflow')
    spec = importlib.util.spec_from_file_location('runtime_sync_tools', helper)
    tools = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(tools)
    docker = tools.ordinary_docker_preflight()
    if (docker['client_version'] != '28.5.2' or docker['buildx_version'] != 'v0.29.1'
            or tuple(map(int, docker['server_api'].split('.'))) < (1, 48)):
        raise ValueError('runtime sync requires the pinned Docker clients and compatible server API')
    for command, expected in (
        (['rustc', '--version'], 'rustc 1.96.0 '),
        (['rustup', 'target', 'list', '--toolchain', '1.96.0', '--installed'], 'wasm32-unknown-unknown'),
        (['rustup', 'target', 'list', '--toolchain', 'nightly-2025-12-11', '--installed'], 'wasm32-unknown-unknown'),
        (['rustup', 'component', 'list', '--toolchain', 'nightly-2025-12-11', '--installed'], 'rust-src'),
    ):
        result = subprocess.check_output(command, text=True, timeout=15,
                                         env=dict(os.environ, RUSTUP_AUTO_INSTALL='0'))
        if expected not in result:
            raise ValueError('runtime sync fixed toolchain is incomplete')
    if any(os.environ.get(key) != value for key, value in {
        'RUST_TOOLCHAIN': '1.96.0', 'OASIS7_WASM_TOOLCHAIN': 'nightly-2025-12-11',
        'OASIS7_WASM_TARGET': 'wasm32-unknown-unknown', 'OASIS7_WASM_BUILD_STD': '1',
        'OASIS7_WASM_BUILD_STD_COMPONENTS': 'std,panic_abort',
    }.items()):
        raise ValueError('runtime sync compiler environment differs from its fixed image')
    startup = Path(os.environ['RUNNER_TEMP']) / 'runtime-sync-cwd.bash'
    with startup.open('x') as handle:
        handle.write('cd -- /home/runner/work/oasis7/oasis7 || exit 1\n')
    startup.chmod(0o600)
    with open(os.environ['GITHUB_ENV'], 'a') as output:
        output.write(f'BASH_ENV={startup}\n')
    print(json.dumps(dict(image=IMAGE, source=source, canonical_checkout=str(CHECKOUT),
                          same_directory=True, docker=docker)))


def read_report(path):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), 'rb') as handle:
        info = os.fstat(handle.fileno())
        if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= 8 * 1024 * 1024:
            raise ValueError('invalid current-source summary file')
        data = handle.read(8 * 1024 * 1024 + 1)
        if len(data) != info.st_size:
            raise ValueError('current-source summary changed or exceeded its bound')
    return json_object(data)


def run_current_checks(source):
    if not SHA.fullmatch(source) or git('rev-parse', 'HEAD').decode().strip() != source:
        raise ValueError('runtime sync execution requires its exact checkout')
    os.chdir(git('rev-parse', '--show-toplevel').decode().strip())
    for directory in (Path('.tmp'), Path('.tmp/release_gate_runtime_sync')):
        directory.mkdir(exist_ok=True)
        if not stat.S_ISDIR(directory.lstat().st_mode):
            raise ValueError('runtime sync output must be a physical directory')
    logfile = Path('.tmp/release_gate_runtime_sync/runtime-sync-checks.log')
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_NONBLOCK
    with os.fdopen(os.open(logfile, flags, 0o600), 'wb') as handle:
        # tee writes the already opened regular inode, never reopens a mutable
        # output leaf. Preserve the original live output and pipeline exit code.
        wrapper = Path(__file__).with_name('package-runtime-sync-check.sh')
        process = subprocess.run(['bash', '-e', '-o', 'pipefail', '-c',
            'bash "$1" "$2" | tee "/dev/fd/$3"', 'runtime-sync-log', str(wrapper), source,
            str(handle.fileno())], pass_fds=(handle.fileno(),))
    return process.returncode if process.returncode >= 0 else 128 - process.returncode


def report(source, output, metadata):
    if git('rev-parse', 'HEAD').decode().strip() != source:
        raise ValueError('current-source report has the wrong checkout')
    git('diff', '--quiet', '--no-ext-diff', '--no-textconv', source, '--')
    contract = source_contract(source)
    modules = {}
    for group, expected in contract['members'].items():
        summary = read_report(output / (group + '-summary.json'))
        if (summary.get('purpose') != 'candidate-build'
                or summary.get('baseline_sha256') != contract['baseline_sha256']
                or type(summary.get('module_count')) is not int
                or summary['module_count'] != len(expected)
                or summary.get('canonical_platform') != 'linux-x86_64'
                or summary.get('identity_build_recipe') != contract['build_recipe']
                or set(summary.get('identity_hashes', {})) != set(expected)
                or set(summary.get('module_hashes', {})) != set(expected)
                or set(summary.get('receipt_evidence', {})) != set(expected)):
            raise ValueError('incomplete or wrong-purpose current-source evidence')
        for module in expected:
            digest = summary['module_hashes'][module]
            receipt = summary['receipt_evidence'][module]
            entry = contract['entries'][module]
            if (digest != contract['approved'][module] or receipt.get('wasm_hash') != digest
                    or receipt.get('purpose') != 'candidate-build'
                    or type(receipt.get('build_manifest_schema_version')) is not int
                    or receipt['build_manifest_schema_version'] != 3
                    or receipt.get('source_input_rule_version') != 2
                    or summary['identity_hashes'][module] != entry['identity_hash']
                    or receipt.get('builder_recipe') != contract['build_recipe']['builder_recipe']
                    or any(receipt.get(key) != entry[key] for key in
                           ('source_inputs', 'source_hash', 'build_manifest_hash'))):
                raise ValueError('fresh candidate bytes do not match approved active release: ' + module)
            modules[module] = digest
    if len(modules) != 37:
        raise ValueError('current-source report must cover all 37 modules')
    result = dict(schema_version=1, purpose='current-source-freshness', source=source,
                  evidence_purpose='candidate-build', baseline_sha256=contract['baseline_sha256'],
                  module_count=37, module_hashes=modules, metadata_dir=str(metadata),
                  native_candidate_checks=['m1', 'm4', 'm5'],
                  legacy_integrity=True, frozen_release_sha256=contract['frozen'],
                  storage_version=contract['storage_version'], compiler_channel=contract['compiler_channel'],
                  approved_active_hashes_match=True,
                  release_identity_generated=False, historical_rebuild='not-run',
                  runtime_identity_lookup_owner='release_gate_runtime_core')
    destination = output / 'current-source-freshness.json'
    with destination.open('x') as handle:
        json.dump(result, handle, sort_keys=True, indent=2)
        handle.write('\n')
    if os.environ.get('GITHUB_OUTPUT'):
        with open(os.environ['GITHUB_OUTPUT'], 'a') as handle:
            handle.write('purpose=current-source-freshness\nmodule_count=37\nlegacy_integrity=true\nrelease_identity_generated=false\n')
    print(json.dumps({key: result[key] for key in
                      ('purpose', 'source', 'module_count', 'legacy_integrity',
                       'approved_active_hashes_match', 'release_identity_generated')}, sort_keys=True))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', choices=('select', 'preflight', 'report', 'run'))
    parser.add_argument('source')
    parser.add_argument('--output', type=Path)
    parser.add_argument('--metadata', type=Path)
    args = parser.parse_args()
    if args.operation == 'select':
        contract = source_contract(args.source)  # Unsupported history must not pass a host fallback.
        enabled = selected(args.source, os.environ)
        with open(os.environ['GITHUB_OUTPUT'], 'a') as output:
            output.write('compatible=' + str(enabled).lower() + '\ntoolchain=' + contract['compiler_channel'] + '\n')
    elif args.operation == 'preflight':
        preflight(args.source)
    elif args.operation == 'run':
        raise SystemExit(run_current_checks(args.source))
    else:
        if args.output is None or args.metadata is None:
            parser.error('report requires its actual output and metadata directories')
        report(args.source, args.output, args.metadata)


if __name__ == '__main__':
    main()
