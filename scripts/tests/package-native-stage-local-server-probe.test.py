#!/usr/bin/env python3
"""Use synthetic executables to check the opt-in consumer, not native qualification."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import textwrap

PROBE = Path(__file__).resolve().parents[1] / 'package-local-server-process-probe.py'
REPO = PROBE.parents[1]
FIXTURE = r'''
import json
import os
from pathlib import Path
import socket
import sys

args = sys.argv
value = lambda flag: args[args.index(flag) + 1]
world = ('stage-s1-local-process-probe', 'a' * 64)
config = {'world': {'world_id': world[0], 'genesis_digest': world[1]},
          'service_public_key': 'b' * 64}
if Path(args[0]).name == 'oasis7_chain_runtime':
    if args[1] == 'provision-identity':
        Path(value('--config-dir'), 'node-keypair.toml').touch()
    else:
        directory = Path(value('--root'))
        directory.mkdir()
        (directory / 'viewer.public.json').write_text(json.dumps(config))
    sys.exit(0)

if args[1:] == ['--profile=viewer', '--help']:
    sys.exit(64)
assert args[1] == '--profile=node'
mode = os.environ.get('O7_PROBE_FIXTURE_MODE')
directory = Path(value('--world-dir'))
lock = directory / 'held'
try:
    lock.touch(exist_ok=False)
except FileExistsError:
    sys.exit(73 if mode == 'wrong-exit' else 75)
try:
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        listener.listen(2)
        port = listener.getsockname()[1]
        frame = {'type': 'LocalServerReadyFrame', 'world_id': world[0],
                 'endpoint': f'http://127.0.0.1:{port}', **config}
        if mode == 'wrong-world':
            frame['world']['genesis_digest'] = 'c' * 64
        if mode == 'oversize':
            frame['endpoint'] = 'x' * 4096
        print(json.dumps(frame), flush=True)
        sys.stdin.read()
        if mode == 'shutdown':
            sys.exit(74)
finally:
    lock.unlink()
'''


GAME_HELP = 'Usage: oasis7_game_launcher [options]\nfixture help\n'
GAME_HELP_BYTES = GAME_HELP.encode()
HELP_FIXTURE = (
    'import os, sys\n'
    'from pathlib import Path\n'
    'bundle = Path(sys.argv[0]).resolve().parents[1]\n'
    'if sys.argv[1:] == ["--help"]:\n'
    '    assert "OASIS7_CHAIN_RUNTIME_BIN" not in os.environ\n'
    'else:\n'
    '    assert sys.argv[1:] == ["--viewer-static-dir", str(bundle / "web"), "--help"]\n'
    '    assert "OASIS7_CHAIN_RUNTIME_BIN" not in os.environ\n'
    '    assert os.environ["OASIS7_LOCAL_SERVER_BIN"] == str(bundle / "bin/oasis7_local_server")\n'
    '    assert (bundle / "web").is_dir()\n'
    'assert Path.cwd() == Path(os.environ["HOME"]).parent\n'
    'assert os.environ["HOME"] == os.environ["TMPDIR"]\n'
    'assert "UNTRUSTED_LAUNCHER_ENV" not in os.environ\n'
    f'sys.stdout.write({GAME_HELP!r})\n'
)


def emitted_launcher_scripts():
    """Use the exact Debian public commands and nested bundle wrapper templates."""
    package = (REPO / 'scripts/package-native-installer.sh').read_text()
    public, tail = package.split("cat <<'DEB_COMMAND'\n", 1)[1].split('\nDEB_COMMAND\n', 1)
    printf_line = tail.splitlines()[0].strip()
    prefix, suffix = "printf '", "' \"$entrypoint\""
    assert printf_line.startswith(prefix) and printf_line.endswith(suffix)
    public_exec = printf_line.removeprefix(prefix).removesuffix(suffix)
    bundle = (REPO / 'scripts/build-game-launcher-bundle.sh').read_text()

    def bundle_script(name):
        start = f"cat > '$OUT_DIR/run-{name}.sh' <<'LAUNCH'\n"
        script = bundle.split(start, 1)[1].split('\nLAUNCH"', 1)[0]
        return (script.replace(r'\"', '"').replace(r'\$', '$')
                .replace('$CHAIN_BIN_NAME', 'oasis7_chain_runtime')
                .replace('$LOCAL_SERVER_BIN_NAME', 'oasis7_local_server')
                .replace('$LAUNCHER_BIN_NAME', 'oasis7_game_launcher') + '\n')

    names = ('game', 'client')
    return (
        {'oasis7-' + name: public + '\n' + (public_exec % name).replace(r'\n', '\n') for name in names},
        {'run-' + name + '.sh': bundle_script(name) for name in names},
    )


def install_fixtures(bundle):
    bin_dir = bundle / 'bin'
    bin_dir.mkdir(parents=True)
    for name in ['oasis7_local_server', 'oasis7_chain_runtime']:
        p = bin_dir / name
        p.write_text('#!' + sys.executable + '\n' + FIXTURE)
        p.chmod(0o755)
    return hashlib.sha256((bin_dir / 'oasis7_local_server').read_bytes()).hexdigest()


GATEWAY = r'''
import http.server
import json
import os
from pathlib import Path
import select
import signal
import ssl
import subprocess
import sys

world = Path(os.environ["OASIS7_LOCAL_WORLD_DIR"])
assert Path(os.environ["OASIS7_LOCAL_NODE_CONFIG"]) == world / "gateway.json"
assert not any(k.startswith("OASIS7_WORLD_SERVICE_") for k in os.environ)
config = json.loads((world / "gateway.json").read_text())
port = int(config["bind"].split(":")[1])
origin = "https://" + config["bind"]
if sys.argv[1] != "serve":
    assert "--no-open-browser" in sys.argv
    assert sys.argv[sys.argv.index("--viewer-port")+1] == str(port)
    assert "--live-bind" not in sys.argv and "--web-bind" not in sys.argv
    with subprocess.Popen([sys.executable, __file__, "serve"], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as child:
        if child.stdout.readline() != b"READY\n":
            sys.exit(child.wait())
        signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
        print(f"Launcher stack is ready.\n- URL: {origin}/\n- oasis7_local_server pid: {child.pid}", flush=True)
        signal.pause()
    sys.exit(0)

owner = world / "owner"
token = "d" * 64
service = "c" * 64

class Gateway(http.server.BaseHTTPRequestHandler):
    def reply(self, body, kind):
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Content-Type", kind)
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/":
            return self.reply(b"fixture", "text/html")
        assert self.path == "/local-config.json"
        if owner.exists():
            public = dict(world=dict(world_id=config["world_id"], genesis_digest="digest"),
                          ownerPublicKey=owner.read_text(), servicePublicKey=service)
        else:
            public = dict(worldId=config["world_id"], enroll=True, servicePublicKey=service)
        self.reply(json.dumps(public).encode(), "application/json")

    def do_POST(self):
        assert self.path == "/local-owner" and self.headers["Origin"] == origin
        assert self.headers["Content-Type"] == "text/plain" and self.headers["Content-Length"] == "129"
        provided, key = self.rfile.read(129).decode().split(":")
        assert provided == token and not owner.exists() and len(bytes.fromhex(key)) == 32
        owner.write_text(key)
        self.reply(b"OK", "text/plain")
        print("READY", flush=True)

try:
    listener = http.server.HTTPServer(("127.0.0.1", port), Gateway)
except OSError:
    sys.exit(75)
for kind, name in (("x509", "tls"), ("pkey", "tls-key")):
    subprocess.run(["openssl", kind, "-inform", "DER", "-in", world / (name + ".der"),
                    "-out", world / (name + ".pem")], check=True)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.minimum_version = ssl.TLSVersion.TLSv1_3
context.set_alpn_protocols(["http/1.1"])
context.load_cert_chain(world / "tls.pem", world / "tls-key.pem")
listener.socket = context.wrap_socket(listener.socket, server_side=True)
if owner.exists():
    print("READY", flush=True)
else:
    os.umask(0o077)
    # Publish the complete private URL before the launcher probe can read it.
    pending = world / "enroll.pending"
    pending.write_text(origin + "/#" + token)
    pending.replace(world / "enroll.url")
while True:
    ready = select.select([listener, sys.stdin], [], [])[0]
    if sys.stdin in ready:
        break
    listener.handle_request()
'''


GAME_FIXTURE = ('#!' + sys.executable + '\nimport sys\nif "--help" in sys.argv:\n'
                + textwrap.indent(HELP_FIXTURE, '    ')
                + '    sys.exit(0)\n' + GATEWAY)


def run_gateway_case(bundle, command, run):
    client = bundle / 'web/browser-game-client'
    client.mkdir(parents=True)
    for name in ['oasis7_browser_game_client.js', 'oasis7_browser_game_client_bg.wasm']:
        (client / name).write_bytes(b'fixture')
    launcher = bundle / 'bin/oasis7_game_launcher'
    launcher.write_text('#!' + sys.executable + '\n' + GATEWAY)
    launcher.chmod(0o755)
    worker = bundle / 'bin/oasis7-wasm-worker'
    worker.write_bytes(b'worker')
    worker.chmod(0o755)
    launcher_digest = hashlib.sha256(launcher.read_bytes()).hexdigest()
    worker_digest = hashlib.sha256(worker.read_bytes()).hexdigest()
    args = [*command, '--launcher-sha256', launcher_digest, '--worker-sha256', worker_digest]
    denied = run('ok', [*args[:-1], '0' * 64])
    assert denied.returncode == 1 and 'SHA-256 mismatch: oasis7-wasm-worker' in denied.stderr, denied
    passed = run('ok', args)
    assert passed.returncode == 0, passed.stderr
    receipt = json.loads(passed.stdout)
    assert receipt['game_launcher_sha256'] == launcher_digest
    assert receipt['worker_sha256'] == worker_digest
    assert receipt['launcher_duplicate_writer_exit'] == 75
    assert receipt['launcher_verified_tls_gateway_bindings'] == 3
    assert receipt['launcher_children_reaped_after_signal_and_parent_death']
    assert receipt['launcher_reopened_after_parent_death']


def run_cases(bundle):
    digest = install_fixtures(bundle)
    bin_dir = bundle / 'bin'
    command = [sys.executable, str(PROBE), '--bundle-dir', str(bundle),
               '--local-server-sha256', digest, '--chain-runtime-sha256', digest]

    def run(mode, args=None):
        return subprocess.run(args or command, capture_output=True, text=True, timeout=20,
                              env={**os.environ, 'O7_PROBE_FIXTURE_MODE': mode}, check=False)

    positive = run('ok')
    assert positive.returncode == 0, positive.stderr
    receipt = json.loads(positive.stdout)
    assert receipt['scope'] == 'bundle-local-server-lifecycle-only'
    assert receipt['duplicate_writer_exit'] == 75
    assert receipt['reopened_same_world_and_service'] is True
    assert receipt['local_server_sha256'] == digest
    assert receipt['clean_stdin_shutdowns'] == 2
    for mode, message in [('wrong-exit', 'did not exit with 75'),
                          ('wrong-world', 'does not match the initialized world'),
                          ('oversize', 'ready frame too large'),
                          ('shutdown', 'did not stop local server cleanly')]:
        result = run(mode)
        assert result.returncode == 1 and not result.stdout and message in result.stderr, result
    result = run('ok', [*command[:-1], '0' * 64])
    assert result.returncode == 1 and 'SHA-256 mismatch: oasis7_chain_runtime' in result.stderr, result
    if sys.platform == 'linux' and shutil.which('openssl'):
        run_gateway_case(bundle, command, run)
    linked = bin_dir / 'oasis7_local_server'
    saved = linked.with_suffix('.saved')
    linked.rename(saved)
    linked.symlink_to(saved)
    result = run('ok')
    assert result.returncode == 1 and 'missing regular executable: oasis7_local_server' in result.stderr, result


def workflow_probe():
    yaml = (REPO / '.github/workflows/testnet-packages.yml').read_text()
    assert yaml.split('      probe_linux_deb:\n', 1)[1].split('\npermissions:', 1)[0].endswith(
        '        type: boolean\n        default: false\n'
    )
    markers = [
        'Admit opt-in Linux installer lifecycle evidence',
        'Require complete CI for the exact package source',
        'Package native installer',
        'Verify isolated local-server lifecycle from the Linux .deb',
        'Generate checksums',
        'Verify staged installer upload inventory',
        'Upload testnet package artifacts',
    ]
    positions = [yaml.index('      - name: ' + name + '\n') for name in markers]
    assert positions == sorted(positions)
    admission = yaml[positions[0]:positions[1]]
    assert 'git merge-base --is-ancestor "$SOURCE_SHA" "$GITHUB_WORKFLOW_SHA"' in admission
    assert '"$GITHUB_REF" != refs/heads/main' in admission
    assert 'git show "$GITHUB_WORKFLOW_SHA:$checker" | sha256sum' in admission
    assert '[[ "$trusted" == "$selected" ]]' in admission
    step = yaml[positions[3]:positions[4]].split('\n      - name:', 1)[0]
    assert "if: inputs.probe_linux_deb && matrix.platform == 'linux-x64'" in step
    assert "PROVISIONER_SHA256: ${{ needs.plan.outputs.probeProvisionerSha256 }}" in step
    assert 'git show "$GITHUB_WORKFLOW_SHA:$provisioner" | sha256sum' in admission
    assert "CHECKER_SHA256: ${{ needs.plan.outputs.probeCheckerSha256 }}" in step
    for start, end in list(zip(positions[4:], positions[5:])) + [(positions[-1], len(yaml))]:
        assert 'linux-x64-local-server-probe.json' in yaml[start:end]
        assert 'linux-x64-launcher-alias-probe.json' in yaml[start:end]
    return textwrap.dedent(step.split('        run: |\n', 1)[1])


def run_deb_cases(temporary, step):
    assets = temporary / 'output/testnet-packages/assets'
    assets.mkdir(parents=True)
    native = temporary / 'output/native-stage/native-build.json'
    native.parent.mkdir()
    assembly = assets / 'linux-x64-bundle-manifest.json'
    client_sha = hashlib.sha256(b'client').hexdigest()
    assembly_text = json.dumps({'serverMode': 'managed', 'assets': {
        'browserGameClientJsSha256': client_sha, 'browserGameClientWasmSha256': client_sha}})
    provisioner = PROBE.with_name('package-provision-local-gateway.py').read_bytes()
    provisioner_sha = hashlib.sha256(provisioner).hexdigest()
    worker_sha = hashlib.sha256(b'worker').hexdigest()
    assembly.write_text(assembly_text)
    deb = assets / 'oasis7-linux-x64.deb'
    source = 'a' * 40
    workflow_sha = 'b' * 40
    source_plan = assets / 'linux-x64-SOURCEPLAN.json'
    info = assets / 'linux-x64-BUILDINFO'
    plan = {'checkoutSha': source, 'workflowSha': workflow_sha, 'eventSha': workflow_sha,
            'repository': 'nil-studio/oasis7', 'resolvedRef': source}
    source_plan.write_text(json.dumps(plan))
    fields = {'workflow': 'Testnet Packages', 'repository': plan['repository'], 'commit': source,
              'run_id': '123', 'run_number': '7', 'requested_ref': source,
              'build_profile': 'packaging', 'package_scope': 'linux_only', 'platform': 'linux-x64',
              'target_triple': 'native', 'runner_os': 'Linux',
              'package_version': '0.0.0+testnet.7.' + source[:12],
              'web_delivery_mode': 'canonical-only', 'published': 'false'}
    info_text = ''.join(f'{key}={value}\n' for key, value in fields.items())
    info.write_text(info_text)
    checker = temporary / 'scripts' / PROBE.name
    checker.parent.mkdir()
    checker.write_bytes(PROBE.read_bytes())
    trusted_checker = hashlib.sha256(PROBE.read_bytes()).hexdigest()

    alias_scripts, bundle_scripts = emitted_launcher_scripts()

    def build(embedded_info, alias_overrides=None, wrapper_overrides=None, *, combined=False, extra_worker=None):
        pkg = temporary / 'deb'
        control = pkg / 'DEBIAN/control'
        control.parent.mkdir(parents=True)
        control.parent.chmod(0o755)  # dpkg-deb also checks this under a private umask.
        control.write_text('Package: oasis7-test-fixture\nVersion: 0.0.1\nArchitecture: all\n'
                           'Maintainer: Tests <tests@example.invalid>\nDescription: Synthetic test\n')
        bundle = pkg / 'opt/oasis7'
        digest = install_fixtures(bundle)
        if extra_worker:
            (bundle / 'bin' / extra_worker).write_bytes(b'unexpected worker')
        if combined:
            (bundle / 'bin/oasis7_local_server').write_bytes(b'#!/bin/sh\nexit 0\n')
        launcher = bundle / 'bin/oasis7_game_launcher'
        launcher.write_text(GAME_FIXTURE)
        launcher.chmod(0o755)
        (bundle / 'bin/provision-local-gateway.py').write_bytes(provisioner)
        worker = bundle / 'bin/oasis7-wasm-worker'
        worker.write_bytes(b'worker')
        worker.chmod(0o755)
        client = bundle / 'web/browser-game-client'
        client.mkdir(parents=True)
        for filename in ('oasis7_browser_game_client.js', 'oasis7_browser_game_client_bg.wasm'):
            (client / filename).write_bytes(b'client')
        for name, script in {**bundle_scripts, **(wrapper_overrides or {})}.items():
            wrapper = bundle / name
            wrapper.write_text(script)
            wrapper.chmod(0o755)
        commands = pkg / 'usr/bin'
        commands.mkdir(parents=True)
        for name, expected in alias_scripts.items():
            script = (alias_overrides or {}).get(name, expected)
            if script is not None:
                command = commands / name
                command.write_text(script)
                command.chmod(0o755)
        shutil.copyfile(assembly, bundle / '.oasis7-bundle-manifest.json')
        if embedded_info is not None:
            (bundle / 'BUILDINFO').write_text(embedded_info)
        subprocess.run(['dpkg-deb', '--build', '--root-owner-group', pkg, deb],
                       check=True, capture_output=True, timeout=20)
        # The only executable fixture is inside the .deb; no staged-bundle test can pass.
        shutil.rmtree(pkg)
        return digest

    digest = build(info_text)
    stage = {'schema': 1, 'source': source, 'profile': 'packaging', 'target': 'native',
             'platform': 'linux-x64', 'files': {f'bin/{p}': {'sha256': digest} for p in (
                 'oasis7_local_server', 'oasis7_chain_runtime')}}
    stage['server_mode'] = 'managed'
    stage['files']['bin/provision-local-gateway.py'] = {'sha256': provisioner_sha}
    stage['files']['bin/oasis7-wasm-worker'] = {'sha256': worker_sha}
    launcher_sha = hashlib.sha256(GAME_FIXTURE.encode()).hexdigest()
    stage['files']['bin/oasis7_game_launcher'] = {'sha256': launcher_sha}
    receipt_path = assets / 'linux-x64-local-server-probe.json'
    launcher_receipt_path = assets / 'linux-x64-launcher-alias-probe.json'
    runner_tmp = temporary / 'runner'
    runner_tmp.mkdir()

    def run(checker_digest=trusted_checker):
        native.write_text(json.dumps(stage))
        return subprocess.run(['bash', '-e', '-c', step], cwd=REPO, capture_output=True,
                              text=True, check=False, timeout=30, env={
                                  **os.environ, 'GITHUB_WORKSPACE': str(temporary),
                                  'RUNNER_TEMP': str(runner_tmp), 'SOURCE_SHA': source,
                                  'PROVISIONER_SHA256': provisioner_sha,
                                  'CHECKER_SHA256': checker_digest, 'PACKAGE_VERSION': fields['package_version'],
                                  'GITHUB_WORKFLOW_SHA': workflow_sha, 'GITHUB_SHA': workflow_sha,
                                  'GITHUB_REPOSITORY': plan['repository'], 'GITHUB_RUN_NUMBER': '7',
                                  'GITHUB_RUN_ID': '123', 'GITHUB_RUN_ATTEMPT': '2',
                                  'UNTRUSTED_LAUNCHER_ENV': 'should not reach the child',
                              })

    def reject(message, checker_digest=trusted_checker):
        rejected = run(checker_digest)
        assert rejected.returncode != 0 and message in rejected.stderr, rejected
        assert not receipt_path.exists() and not launcher_receipt_path.exists()
        assert not list(runner_tmp.iterdir())
        return rejected

    passed = run()
    assert passed.returncode == 0, passed.stderr
    receipt = json.loads(receipt_path.read_text())
    assert receipt['source'] == source and receipt['run_attempt'] == '2'
    assert receipt['workflow_sha'] == workflow_sha and receipt['checker_sha256'] == trusted_checker
    assert receipt['package_sha256'] == hashlib.sha256(deb.read_bytes()).hexdigest()
    assert receipt['assembly_manifest_sha256'] == hashlib.sha256(assembly.read_bytes()).hexdigest()
    assert receipt['native_build_manifest_sha256'] == hashlib.sha256(native.read_bytes()).hexdigest()
    assert receipt['outer_source_plan_sha256'] == hashlib.sha256(source_plan.read_bytes()).hexdigest()
    assert receipt['buildinfo_sha256'] == hashlib.sha256(info.read_bytes()).hexdigest()
    assert receipt['viewer_profile_exit'] == 64
    assert receipt['provisioner_sha256'] == provisioner_sha
    assert receipt['probe']['worker_sha256'] == worker_sha
    assert receipt['probe']['launcher_verified_tls_gateway_bindings'] == 3
    assert receipt['probe']['duplicate_writer_exit'] == 75
    assert receipt['probe']['reopened_same_world_and_service'] is True
    assert receipt.keys() == {
        'schema', 'source', 'workflow_sha', 'run_id', 'run_attempt', 'package_sha256',
        'assembly_manifest_sha256', 'native_build_manifest_sha256', 'outer_source_plan_sha256',
        'buildinfo_sha256', 'checker_sha256', 'provisioner_sha256', 'viewer_profile_exit', 'probe',
    }
    launcher_receipt = json.loads(launcher_receipt_path.read_text())
    assert launcher_receipt == {
        **{key: receipt[key] for key in ('schema', 'source', 'workflow_sha', 'run_id',
                                        'run_attempt', 'package_sha256', 'native_build_manifest_sha256')},
        'probe': {
            'scope': 'extracted-linux-launcher-help-only', 'launcher_sha256': launcher_sha,
            'help_sha256': hashlib.sha256(GAME_HELP_BYTES).hexdigest(),
            'alias_sha256': {name: hashlib.sha256(script.encode()).hexdigest()
                             for name, script in alias_scripts.items()},
        },
    }
    receipt_path.unlink()
    launcher_receipt_path.unlink()
    for unexpected in ('oasis7_session_worker', 'oasis7_session_worker.exe',
                       'oasis7_service_gateway', 'oasis7_service_gateway.exe'):
        build(info_text, extra_worker=unexpected)
        reject('managed Linux installer contains a session worker')
    build(info_text, combined=True)
    stage['files']['bin/oasis7_local_server']['sha256'] = hashlib.sha256(b'#!/bin/sh\nexit 0\n').hexdigest()
    reject('managed Linux installer did not reject the Viewer profile')
    stage['files']['bin/oasis7_local_server']['sha256'] = digest
    build(info_text)
    stage['server_mode'] = 'combined'
    reject('Linux probe requires a managed server')
    stage['server_mode'] = 'managed'
    stage['files']['bin/provision-local-gateway.py']['sha256'] = '0' * 64
    reject('installed gateway provisioner differs')
    stage['files']['bin/provision-local-gateway.py']['sha256'] = provisioner_sha
    stage['files']['bin/oasis7-wasm-worker']['sha256'] = '0' * 64
    reject('SHA-256 mismatch: oasis7-wasm-worker')
    stage['files']['bin/oasis7-wasm-worker']['sha256'] = worker_sha
    del stage['files']['bin/oasis7_game_launcher']
    reject('invalid native stage member digest')
    stage['files']['bin/oasis7_game_launcher'] = {'sha256': '0' * 64}
    reject('extracted game launcher SHA-256 does not match native stage')
    stage['files']['bin/oasis7_game_launcher']['sha256'] = launcher_sha
    build(info_text, {'oasis7-game': None})
    reject('missing, empty or linked probe input: oasis7-game')
    build(info_text, wrapper_overrides={'run-client.sh': '#!/bin/sh\nexit 0\n'})
    reject('Linux launcher help failed: oasis7-client')
    build(info_text, {'oasis7-game': '#!/bin/sh\nprintf "Usage: oasis7_game_launcher [options]\\nwrong\\n"\n'})
    reject('Linux launcher alias help differs from bundled launcher: oasis7-game')
    build(info_text, {'oasis7-client': '#!' + sys.executable + '\nprint("x" * 65537)\n'})
    reject('Linux launcher help exceeded output limit: oasis7-client')
    build(info_text)
    stage['source'] = 'b' * 40
    reject('native stage identity')
    stage['source'] = source
    assembly.write_text(assembly_text + "\n")
    reject('does not match official assembly')
    assembly.write_text(assembly_text)
    stage['files']['bin/oasis7_local_server']['sha256'] = '0' * 64
    reject('SHA-256 mismatch: oasis7_local_server')
    stage['files']['bin/oasis7_local_server']['sha256'] = digest
    build(info_text.replace('commit=' + source, 'commit=' + workflow_sha))
    reject('embedded BUILDINFO does not match')
    build(None)
    reject('missing, empty or linked probe input: BUILDINFO')
    build(info_text)
    info.write_text(info_text.replace('published=false', 'published=true'))
    reject('outer BUILDINFO does not match')
    info.write_text(info_text)
    source_plan.write_text(json.dumps({**plan, 'checkoutSha': workflow_sha}))
    reject('outer SOURCEPLAN does not match')
    source_plan.unlink()
    reject('missing, empty or linked probe input: linux-x64-SOURCEPLAN.json')
    source_plan.write_text(json.dumps(plan))
    checker.write_text('raise SystemExit("mismatched checker executed")\n')
    rejected = reject('checker bytes do not match trusted workflow policy')
    assert 'mismatched checker executed' not in rejected.stderr
    # Even an exit-zero checker supplied by the synthetic trusted policy must give typed evidence.
    valid = receipt['probe']
    for bad in ({}, {**valid, 'launcher_verified_tls_gateway_bindings': True}, {**valid, 'ready': 1}, {**valid, 'scope': 'formal-s1'},
                {**valid, 'chain_runtime_sha256': '0' * 64}):
        checker.write_text(f'print({json.dumps(bad)!r})\n')
        reject('invalid typed Linux installer probe receipt',
               hashlib.sha256(checker.read_bytes()).hexdigest())


step = workflow_probe()
if sys.platform in ('linux', 'darwin'):
    with tempfile.TemporaryDirectory() as temporary:
        run_cases(Path(temporary))
    print('ok: synthetic local-server probe verifies bytes, lifecycle and refusals (no native bundle evidence)')
if sys.platform == 'linux' and shutil.which('dpkg-deb'):
    with tempfile.TemporaryDirectory() as temporary:
        run_deb_cases(Path(temporary), step)
    print('ok: synthetic .deb tests exact Testnet extraction and evidence binding (no native bundle evidence)')
