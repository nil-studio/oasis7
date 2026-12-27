#!/usr/bin/env python3
"""Admit trusted Rust dependency caches at their actual upload boundary.

Trace refs: O7-REQ-d9292810-5229-417f-9fc8-262ee04759c7.
Only the pinned Swatinem action receives the Linux tar adapter or Release
Node preload in its step-local environment. Its GitHub cache provider creates
the complete archive before reserving or uploading it; a denied checkpoint
makes that optional save stop. Neither
the upstream action nor its cache identity is modified. This is an observed
capacity check, not a cross-job reservation. Upstream pin changes require a
review of the createTar -> reserve -> upload ordering and argv contract.
"""
import argparse
import time
from datetime import datetime, timezone
import importlib.util
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile


sys.dont_write_bytecode = True
_spec = importlib.util.spec_from_file_location('dependency_maintenance',
    Path(__file__).resolve().with_name('ci-cache-maintenance.py'))
maintenance = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(maintenance)
policy = maintenance.policy
_img_spec = importlib.util.spec_from_file_location('release_web_image_manifest',
    Path(__file__).resolve().with_name('ci-release-web-image.py'))
image_manifest = importlib.util.module_from_spec(_img_spec)
_img_spec.loader.exec_module(image_manifest)
PUBLISHED_CI_BASE_IMAGES = image_manifest.PUBLISHED_CI_BASE_IMAGES
ACTION_REVISION = 'd1527c8f67ef9af357290475d4af4b0fab8f12e0'
DENIED = 78
ORDINARY_IMAGE_REPOSITORY = 'ghcr.io/nil-studio/oasis7/ci-rust-ordinary-builder'

FAMILY_IMAGE_TARGETS = {
    'ordinary-image': 'rust-ordinary-builder',
    'rust-image-native': 'rust-build',
    'rust-image-components': 'rust-build',
    'rust-image-net': 'rust-wasm-build',
    'rust-image-support': 'rust-package-runtime',
    'rust-image-viewer': 'rust-viewer',
    'full-regression': 'rust-full-regression',
    'formal-debug-image': 'rust-build',
    'formal-endpoint-image': 'rust-build',
    'ecs-image': 'rust-build',
    'release-web-image': 'rust-release-web',
    'release-linux-image': 'rust-build',
    'hosted-login-release': 'rust-build',
    'testnet-linux-image': 'rust-build',
}


def expected_published_image(target: str) -> str:
    meta = PUBLISHED_CI_BASE_IMAGES[target]
    return f"{meta['repository']}@{meta['digest']}"


def expected_compile_abi_digest(target: str) -> str:
    return PUBLISHED_CI_BASE_IMAGES[target]['compile_abi_digest']


FAMILIES = {
    'ordinary-image': ('ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
                       '.github/workflows/rust.yml', 'oasis7-test-build-trusted'),
    'rust-image-native': ('ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
                          '.github/workflows/rust-cache.yml',
                          'rust-image-native-cache'),
    'rust-image-components': ('ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
                             '.github/workflows/rust-cache.yml', 'rust-image-component-cache'),
    'rust-image-net': ('ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
                      '.github/workflows/rust-cache.yml', 'rust-image-component-cache'),
    'rust-image-support': ('ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
                           '.github/workflows/rust-cache.yml', 'rust-image-component-cache'),
    'rust-image-viewer': ('ci-rust-viewer-ab5aea13d7826812d51effa260df85bffaae9c57643b128067167f991aa72f55',
                          '.github/workflows/rust-cache.yml', 'rust-image-component-cache'),
    'windows-qualification': ('ci-rust-windows-qualification-v1',
                              '.github/workflows/rust-cache.yml', 'windows-qualification-cache'),
    'shared-native': ('ci-shared-native-trusted-v4', '.github/workflows/rust-cache.yml', 'shared-native-cache'),
    'full-regression': ('ci-rust-full-regression-7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd-native-v1',
                        '.github/workflows/rust-full.yml', 'full-regression'),
    'formal-debug': ('ci-formal-debug-deps-trusted-v1', '.github/workflows/rust.yml', 'formal-debug-build-trusted'),
    'formal-endpoint': ('ci-formal-endpoint-deps-trusted-v1', '.github/workflows/rust.yml', 'formal-endpoint-build-trusted'),
    'formal-debug-image': ('ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
                            '.github/workflows/rust.yml', 'formal-debug-build-trusted'),
    'formal-endpoint-image': ('ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
                            '.github/workflows/rust.yml', 'formal-endpoint-build-trusted'),
    'ecs': ('oasis7-ecs-native-linux-ecs-v2', '.github/workflows/ecs-packages.yml', 'native-trusted'),
    'ecs-image': ('oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
                  '.github/workflows/ecs-packages.yml', 'native-trusted'),
    'release-web-image': ('ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
                          '.github/workflows/rust-cache.yml', 'web-wasm-cache'),
    'release-web': ('release-packages-web-wasm-trusted-v3', '.github/workflows/rust-cache.yml', 'web-wasm-cache'),
    'release-linux': ('oasis7-package-native-Linux-native-packaging-trusted-v2', '.github/workflows/release-packages.yml', 'package-native'),
    'release-linux-image': ('oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
                            '.github/workflows/release-packages.yml', 'package-native'),
    'release-windows': ('release-packages-package-native-Windows-native-trusted-v2', '.github/workflows/release-packages.yml', 'package-native'),
    'release-macos': ('release-packages-package-native-macOS-x86_64-apple-darwin-trusted-v2', '.github/workflows/release-packages.yml', 'package-native'),
    'hosted-login-release': (
        'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        '.github/workflows/hosted-login-linux-build.yml', 'warm-linux-release-deps'),
    'testnet-linux': ('oasis7-package-native-Linux-native-packaging-trusted-v2', '.github/workflows/testnet-packages.yml', 'package-native-trusted'),
    'testnet-linux-image': ('oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
                            '.github/workflows/testnet-packages.yml', 'package-native-trusted'),
}
# ABI-decoupled namespaces already active in Chore-owned workflows (#11170 PR 1/3).
ABI_DECOUPLED_FAMILIES = frozenset((
    'ecs-image', 'release-web-image', 'release-linux-image', 'hosted-login-release', 'testnet-linux-image',
))
COMPONENT_IMAGE_FAMILIES = frozenset(('rust-image-components', 'rust-image-net', 'rust-image-support', 'rust-image-viewer'))
PLATFORMS = {name: (('Linux', 'X64'),) for name in FAMILIES}
PLATFORMS['windows-qualification'] = (('Windows', 'X64'),)
PLATFORMS['release-windows'] = (('Windows', 'X64'),)
PLATFORMS['release-macos'] = (('macOS', 'ARM64'), ('macOS', 'X64'))


class AdmissionError(ValueError):
    """The archive cannot be authorized with the available evidence."""


def regular_file(path):
    value = path.lstat()
    if not stat.S_ISREG(value.st_mode) or value.st_nlink != 1 or value.st_size <= 0:
        raise AdmissionError('cache archive or manifest is not one complete regular file')
    return value


def file_identity(value):
    return value.st_dev, value.st_ino, value.st_size, value.st_mtime_ns, value.st_ctime_ns, value.st_mode


def completed_archive(path, environment):
    """Validate the completed provider archive without assuming a tar executable."""
    path = Path(path)
    runner_temp = Path(environment.get('RUNNER_TEMP', ''))
    workspace = Path(environment.get('GITHUB_WORKSPACE', ''))
    if (not path.is_absolute() or not runner_temp.is_absolute() or not workspace.is_absolute()
            or path.name not in ('cache.tzst', 'cache.tgz')
            or path.parent != path.parent.resolve()
            or path.parent.parent != runner_temp.resolve()
            or path.parent == workspace.resolve()):
        raise AdmissionError('completed cache archive is outside its private runner temp directory')
    regular_file(path)
    if regular_file(path.parent / 'manifest.txt').st_size > 1024 * 1024:
        raise AdmissionError('cache manifest exceeds the bounded pinned-action contract')
    return path


def archive_for_create(args, environment, directory):
    """Accept only the pinned Linux tar contract in its private temp directory."""
    workspace = environment.get('GITHUB_WORKSPACE', '')
    runner_temp = environment.get('RUNNER_TEMP', '')
    if not Path(workspace).is_absolute() or not Path(runner_temp).is_absolute():
        raise AdmissionError('cache archive requires absolute runner workspace and temp paths')
    directory = Path(directory)
    if (directory != directory.resolve() or directory.parent != Path(runner_temp).resolve()
            or directory == Path(workspace).resolve() or not directory.is_dir()):
        raise AdmissionError('cache archive is outside its private runner temp directory')
    for filename, compression in (('cache.tzst', ['--use-compress-program', 'zstdmt']),
                                   ('cache.tgz', ['-z'])):
        expected = ['--posix', '-cf', filename, '--exclude', filename, '-P', '-C', workspace,
                    '--files-from', 'manifest.txt', *compression]
        if args == expected:
            manifest = directory / 'manifest.txt'
            if regular_file(manifest).st_size > 1024 * 1024:
                raise AdmissionError('cache manifest exceeds the bounded pinned-action contract')
            archive = directory / filename
            if archive.exists() or archive.is_symlink():
                raise AdmissionError('cache archive unexpectedly exists before creation')
            return archive
    raise AdmissionError('unknown pinned Rust cache tar creation arguments; upload denied')


def public_family_label(value):
    # Reports also cover failures before writer validation. Return a registered
    # public label, never the raw environment value (including on denial).
    return next((family for family in FAMILIES if family == value), None)


def trusted_writer(environment, api):
    family = environment.get('OASIS7_DEPENDENCY_CACHE_FAMILY')
    if family not in FAMILIES:
        raise AdmissionError('unknown dependency cache writer family')
    namespace, workflow, job = FAMILIES[family]
    sha, event, run_id = (environment.get(name, '') for name in
                         ('GITHUB_SHA', 'GITHUB_EVENT_NAME', 'GITHUB_RUN_ID'))
    formal_image = family in ('formal-debug-image', 'formal-endpoint-image')
    rust_full = formal_image or family == 'full-regression' or family in ('shared-native', 'windows-qualification', 'formal-debug', 'formal-endpoint', 'release-web', 'release-web-image')
    component_image = family in COMPONENT_IMAGE_FAMILIES
    ordinary_image = family == 'ordinary-image'
    if ordinary_image and environment.get('GITHUB_JOB') == 'ordinary-dependency-warmup':
        job = 'ordinary-dependency-warmup'
    image_push_writer = component_image or family in ('rust-image-native', 'release-web-image')
    events = (('push', 'schedule', 'workflow_dispatch') if ordinary_image or image_push_writer else
              ('schedule', 'workflow_dispatch') if rust_full else ('workflow_dispatch',))
    dual_rust_workflows = (
        (ordinary_image or formal_image or family in ('formal-debug', 'formal-endpoint'))
        and event != 'push'
    )
    allowed_workflows = maintenance.RUST_WORKFLOW_PATHS if dual_rust_workflows else (workflow,)
    if ordinary_image and event in ('push', 'schedule') and job == 'oasis7-test-build-trusted':
        allowed_workflows = (*allowed_workflows, '.github/workflows/ordinary-cache.yml')
    matched_workflow = next(
        (wf for wf in allowed_workflows
         if environment.get('GITHUB_WORKFLOW_REF') == f'{api.repository}/{wf}@refs/heads/main'),
        None,
    )
    allowed_shared_keys = {namespace}
    if family == 'formal-endpoint-image':
        allowed_shared_keys.add(
            'ci-formal-endpoint-deps-image-' + expected_compile_abi_digest('rust-build').removeprefix('sha256:')
        )
    elif family == 'full-regression':
        allowed_shared_keys.add(
            'ci-rust-full-regression-'
            + expected_compile_abi_digest('rust-full-regression').removeprefix('sha256:')
            + '-native-v1'
        )
    input_shared_key = environment.get('INPUT_SHARED-KEY')
    if (environment.get('GITHUB_ACTIONS') != 'true'
            or (environment.get('RUNNER_OS'), environment.get('RUNNER_ARCH')) not in PLATFORMS[family]
            or environment.get('GITHUB_REF') != maintenance.MAIN_REF
            or environment.get('GITHUB_REPOSITORY') != api.repository
            or environment.get('GITHUB_WORKFLOW_SHA') != sha
            or environment.get('GITHUB_JOB') != job or event not in events
            or input_shared_key not in allowed_shared_keys
            or matched_workflow is None
            or not re.fullmatch(r'[0-9a-f]{40}', sha) or not re.fullmatch(r'[1-9][0-9]*', run_id)):
        raise AdmissionError('dependency upload requires the current trusted main writer identity')
    if (rust_full or component_image or ordinary_image or family == 'rust-image-native') and event == 'workflow_dispatch':
        modes = (('full', 'image-native') if component_image or family == 'rust-image-native' else ('full',))
        try:
            payload = json.loads(Path(environment.get('GITHUB_EVENT_PATH', '')).read_text())
            mode = payload.get('inputs', {}).get('run_mode')
            selected = mode in modes
        except (OSError, ValueError, AttributeError):
            selected = False
        if not selected:
            raise AdmissionError('manual dependency upload requires run_mode=' + '|'.join(modes))
    package_source = family.startswith('release-') or family in ('testnet-linux', 'testnet-linux-image', 'hosted-login-release')
    if package_source:
        if (environment.get('OASIS7_DEPENDENCY_CACHE_SOURCE_SHA') != sha
                or environment.get('INPUT_CACHE-PROVIDER') != 'github'):
            raise AdmissionError('package dependency upload requires the matching planned main source and GitHub provider')
    if ordinary_image:
        expected_image = expected_published_image('rust-ordinary-builder')
        if (environment.get('ORDINARY_BUILD_IMAGE') != expected_image
                or environment.get('INPUT_CACHE-PROVIDER') != 'github'):
            raise AdmissionError('ordinary dependency upload requires its exact image and GitHub provider')
    if family == 'release-web-image':
        expected_image = expected_published_image('rust-release-web')
        expected_abi = expected_compile_abi_digest('rust-release-web')
        if (environment.get('OASIS7_RELEASE_WEB_IMAGE') != expected_image
                or environment.get('RUST_RELEASE_WEB_COMPILE_ABI') != expected_abi
                or 'RUST_RELEASE_WEB_IMAGE' in environment
                or environment.get('INPUT_CACHE-PROVIDER') != 'github'):
            raise AdmissionError('Web dependency upload requires its exact image, compile ABI, and GitHub provider')
    if family == 'ecs-image':
        expected_image = expected_published_image('rust-build')
        expected_abi = expected_compile_abi_digest('rust-build')
        if (environment.get('OASIS7_ECS_NATIVE_IMAGE') != expected_image
                or environment.get('RUST_ECS_COMPILE_ABI') != expected_abi
                or 'RUST_ECS_NATIVE_IMAGE' in environment
                or environment.get('INPUT_CACHE-PROVIDER') != 'github'):
            raise AdmissionError('ECS dependency upload requires its exact image, compile ABI, and GitHub provider')
    if formal_image:
        expected_image = expected_published_image('rust-build')
        expected_abi = expected_compile_abi_digest('rust-build')
        abi_decoupled_ok = (
            environment.get('OASIS7_FORMAL_BUILD_IMAGE') == expected_image
            and environment.get('RUST_FORMAL_COMPILE_ABI') == expected_abi
            and 'RUST_FORMAL_BUILD_IMAGE' not in environment
        )
        legacy_pre_release_ok = (
            input_shared_key == namespace
            and environment.get('RUST_FORMAL_BUILD_IMAGE') == expected_image
            and 'OASIS7_FORMAL_BUILD_IMAGE' not in environment
            and 'RUST_FORMAL_COMPILE_ABI' not in environment
        )
        if ((not abi_decoupled_ok and not legacy_pre_release_ok)
                or environment.get('INPUT_CACHE-PROVIDER') != 'github'):
            raise AdmissionError('Formal dependency upload requires its exact image and GitHub provider')
    if family in ('release-linux-image', 'testnet-linux-image'):
        expected_image = expected_published_image('rust-build')
        expected_abi = expected_compile_abi_digest('rust-build')
        if (environment.get('OASIS7_PACKAGE_NATIVE_IMAGE') != expected_image
                or environment.get('RUST_PACKAGE_NATIVE_COMPILE_ABI') != expected_abi
                or 'RUST_PACKAGE_NATIVE_IMAGE' in environment):
            raise AdmissionError('native package dependency upload requires its exact image and compile ABI')
    if family == 'full-regression' and (
            environment.get('OASIS7_FULL_SHARD') != 'core'
            or environment.get('INPUT_CACHE-PROVIDER') != 'github'
            or api.repository != 'nil-studio/oasis7'):
        raise AdmissionError('only the trusted Full core shard can write')
    if (component_image or ordinary_image or formal_image or family == 'full-regression'
            or family in ('formal-debug', 'formal-endpoint', 'shared-native', 'windows-qualification', 'rust-image-native', 'ecs-image')
            or package_source):
        try:
            # The plan must still describe the actual checkout after the build.
            git_environment = {key: value for key, value in environment.items()
                               if key not in ('GH_TOKEN', 'GITHUB_TOKEN', 'ACTIONS_RUNTIME_TOKEN', 'NODE_OPTIONS')}
            head = subprocess.check_output(['git', 'rev-parse', 'HEAD'],
                cwd=environment.get('GITHUB_WORKSPACE'), env=git_environment,
                text=True, stderr=subprocess.DEVNULL, timeout=10).strip()
        except (OSError, subprocess.SubprocessError):
            raise AdmissionError('dependency source HEAD could not be verified') from None
        if head != sha:
            raise AdmissionError('dependency source HEAD does not match the trusted main source')
    if family in ('testnet-linux', 'testnet-linux-image'):
        try:
            inputs = json.loads(Path(environment.get('GITHUB_EVENT_PATH', '')).read_text()).get('inputs', {})
            selected = inputs.get('package_scope') == 'linux_only' and inputs.get('build_profile') == 'packaging'
        except (OSError, ValueError, AttributeError):
            selected = False
        if not selected:
            raise AdmissionError('Testnet dependency upload requires the trusted Linux packaging lane')
    if family == 'hosted-login-release':
        try:
            inputs = json.loads(Path(environment.get('GITHUB_EVENT_PATH', '')).read_text()).get('inputs', {})
            selected = inputs.get('run_mode') == 'release-deps' and inputs.get('build_profile') == 'release'
        except (OSError, ValueError, AttributeError):
            selected = False
        if api.repository != 'nil-studio/oasis7' or not selected:
            raise AdmissionError('Hosted Login dependency upload requires the trusted release-deps dispatch')
    run = api.request('GET', f'/actions/runs/{run_id}')
    if (not isinstance(run, dict) or run.get('id') != int(run_id) or run.get('head_sha') != sha
            or run.get('head_branch') != 'main' or run.get('event') != event or run.get('path') != matched_workflow
            or not isinstance(run.get('repository'), dict)
            or run['repository'].get('full_name') != api.repository):
        raise AdmissionError('REST run identity does not match the trusted dependency writer')
    return family


def empty_report(environment):
    return dict(mode='dependency-cache-upload-admission', allowed=False,
                family=public_family_label(environment.get('OASIS7_DEPENDENCY_CACHE_FAMILY')),
                action_revision=ACTION_REVISION, checked_at=datetime.now(timezone.utc).isoformat(),
                archive_bytes=None, projected_repository_bytes=None,
                saved_confirmed=None, reason='upload not authorized')


def full_entry(environment, api):
    config = json.loads(environment.get('STATE_RUST_CACHE_CONFIG', '{}'))
    key = config.get('cacheKey') if isinstance(config, dict) else None
    allowed_full_ns = {
        FAMILIES['full-regression'][0],
        'ci-rust-full-regression-'
        + expected_compile_abi_digest('rust-full-regression').removeprefix('sha256:')
        + '-native-v1',
    }
    if not isinstance(key, str) or not any(
        re.fullmatch(re.escape('v0-rust-' + ns + '-Linux-x64-') + r'[0-9a-f]{8}-[0-9a-f]{8}', key)
        for ns in allowed_full_ns
    ):
        raise AdmissionError('missing exact Full dependency key')
    return next((row for row in api.list_caches() if row['ref'] == maintenance.MAIN_REF
                 and row['key'] == key and row['size_in_bytes'] > 0), None)


def confirm_full(environment, api):
    # Verify availability, not attribution: a concurrent producer can win the reservation.
    for delay in (0, 2, 5):
        time.sleep(delay)
        entry = full_entry(environment, api)
        if entry:
            print(json.dumps(dict(saved_confirmed=True, key=entry['key'], id=entry['id'],
                                  size_in_bytes=entry['size_in_bytes'], created_at=entry['created_at'])))
            return 0
    return 1


def check_archive(archive, environment, api):
    report = empty_report(environment)
    try:
        before = file_identity(regular_file(archive))
        report['archive_bytes'] = before[2]
        report['family'] = public_family_label(trusted_writer(environment, api))
        if report['family'] == 'full-regression' and full_entry(environment, api):
            raise AdmissionError('exact Full dependency cache already present')
        budget = policy.configured_budget(environment.get('OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES'))
        if budget is None:
            raise AdmissionError('verified dependency cache repository budget is missing')
        policy.capacity_context(maintenance, api, budget, report)
        if file_identity(regular_file(archive)) != before:
            raise AdmissionError('cache archive changed during capacity verification')
        projected = report['observed_repository_bytes'] + report['archive_bytes']
        report['projected_repository_bytes'] = projected
        limit = report['effective_repository_budget_bytes']
        slot = policy.ordinary_slot(limit)
        report.update(ordinary_workspace_reserved_bytes=slot, allowed=projected + slot <= limit)
        report['reason'] = ('measured archive fits repository budget' if report['allowed'] else
                            'repository cache capacity gap' if projected > limit else 'ordinary workspace headroom')
    except (ValueError, OSError) as error:
        report['reason'] = str(error) if isinstance(error, ValueError) else 'cache archive or event could not be read'
    return report


def emit_report(report, environment):
    print(json.dumps(report, sort_keys=True), flush=True)
    if not report['allowed']:
        reason = str(report['reason']).replace('%', '%25').replace('\r', '%0D').replace('\n', '%0A')
        print('::warning::Rust dependency cache upload skipped: ' + reason, flush=True)
    summary = environment.get('GITHUB_STEP_SUMMARY')
    if summary:
        # Only fixed labels, controlled enums and numeric fields enter Markdown.
        lines = ['\n## Rust dependency cache upload admission\n',
                 f"Allowed: **{report['allowed']}**. This does not confirm a saved cache.\n",
                 '| Measurement | Bytes |', '| --- | ---: |']
        for label, key in (('Final compressed archive', 'archive_bytes'),
                           ('Observed all-ref inventory', 'observed_repository_bytes'),
                           ('Projected total', 'projected_repository_bytes'),
                           ('Configured budget', 'configured_repository_budget_bytes'),
                           ('Live quota', 'live_repository_limit_bytes'),
                           ('Effective budget', 'effective_repository_budget_bytes')):
            value = report.get(key)
            lines.append(f'| {label} | {value if type(value) is int else "unknown"} |')
        lines.append('\nThis upload check does not reserve capacity against concurrent writers.\n')
        try:
            with Path(summary).open('a') as output:
                output.write('\n'.join(lines))
        except OSError:
            print('::warning::Could not append dependency cache admission summary', flush=True)


def run_tar(args, environment=None, directory=None, *, api=None):
    environment = os.environ if environment is None else environment
    directory = Path.cwd() if directory is None else Path(directory)
    # These are the pinned provider's only read-only tar operations. Unknown
    # operations cannot silently become an unguarded cache creation on upgrade.
    passthrough = args == ['--version'] or (args and args[0] in ('-xf', '-tf'))
    if passthrough:
        return subprocess.run(['/usr/bin/tar', *args], cwd=directory, env=environment).returncode
    report = empty_report(environment)
    try:
        archive = archive_for_create(args, environment, directory)
        result = subprocess.run(['/usr/bin/tar', *args], cwd=directory, env=environment)
        if result.returncode:
            return result.returncode
        if api is None:
            if not environment.get('GH_TOKEN'):
                raise AdmissionError('read-only Actions token missing for dependency cache admission')
            # Start the API's request/time budget after potentially slow packing.
            api = maintenance.GitHubApi(environment.get('GITHUB_REPOSITORY'), environment['GH_TOKEN'])
        report = check_archive(archive, environment, api)
    except (ValueError, OSError) as error:
        report['reason'] = str(error) if isinstance(error, ValueError) else 'cache archiver could not complete'
    emit_report(report, environment)
    return 0 if report['allowed'] else DENIED


def install_adapter(environment):
    runner_temp = Path(environment.get('RUNNER_TEMP', ''))
    source = Path(__file__).resolve()
    original_path = environment.get('PATH', '')
    if (not runner_temp.is_absolute() or not runner_temp.is_dir()
            or not original_path or any(char in original_path + str(runner_temp) for char in '\r\n')
            or not os.access('/usr/bin/tar', os.X_OK) or not os.access(source, os.X_OK)):
        raise AdmissionError('cannot install executable cache adapter in the runner temp directory')
    directory = Path(tempfile.mkdtemp(prefix='rust-cache-tar-', dir=runner_temp))
    (directory / 'tar').symlink_to(source)
    return str(directory) + os.pathsep + original_path


def install_release_guard(environment):
    """Keep the preload confined to one action and its post, including Windows."""
    if environment.get('NODE_OPTIONS'):
        raise AdmissionError('dependency cache guard cannot inherit unknown NODE_OPTIONS')
    source = Path(__file__).resolve()
    preload = source.with_suffix('.cjs')
    hook = source.with_name('ci-rust-cache-admission-hook.cjs')
    for path in (preload, hook):
        regular_file(path)
    python = str(Path(sys.executable).resolve())
    preload_option = str(preload).replace('\\', '/')
    if any(char in preload_option + python for char in '\r\n"'):
        raise AdmissionError('dependency cache guard paths cannot contain quotes or newlines')
    return {'node_options': '--require "' + preload_option + '"', 'python': python, 'guard_ready': 'true'}


def main(argv=None):
    if Path(sys.argv[0]).name == 'tar':
        return run_tar(sys.argv[1:])
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('command', choices=('install', 'install-release', 'check', 'confirm-full'))
    parser.add_argument('--archive')
    args = parser.parse_args(argv)
    if args.command == 'confirm-full':
        api = maintenance.GitHubApi(os.environ['GITHUB_REPOSITORY'], os.environ['GH_TOKEN'])
        return confirm_full(os.environ, api)
    if args.command == 'check':
        report = empty_report(os.environ)
        try:
            path = completed_archive(args.archive or '', os.environ)
            if not os.environ.get('GH_TOKEN'):
                raise AdmissionError('read-only Actions token missing for dependency cache admission')
            api = maintenance.GitHubApi(os.environ.get('GITHUB_REPOSITORY'), os.environ['GH_TOKEN'])
            report = check_archive(path, os.environ, api)
        except (ValueError, OSError) as error:
            report['reason'] = str(error) if isinstance(error, ValueError) else 'completed archive could not be read'
        emit_report(report, os.environ)
        return 0 if report['allowed'] else DENIED
    outputs = (install_release_guard(os.environ) if args.command == 'install-release'
               else {'path': install_adapter(os.environ)})
    with Path(os.environ['GITHUB_OUTPUT']).open('a') as output:
        for name, value in outputs.items():
            output.write(name + '=' + value + '\n')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
