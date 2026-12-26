#!/usr/bin/env python3
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parents[2]
helper = root / 'scripts/package-native-stage.py'
with tempfile.TemporaryDirectory() as temporary:
    stage = Path(temporary) / 'stage'
    for sub, names in [('bin', ['oasis7_game_launcher',
        'oasis7_local_server', 'oasis7_chain_runtime', 'oasis7-wasm-worker', 'provision-local-gateway.py']),
        ('ops/bin', ['oasis7_world_repair_rebuild', 'oasis7_governance_registry_import',
        'oasis7_governance_registry_audit', 'service-readback'])]:
        (stage / sub).mkdir(parents=True)
        for name in names:
            (stage / sub / name).write_bytes(b'fixture binary')
            (stage / sub / name).chmod(0o755)
    args = [str(stage), str(root), 'packaging', 'native', 'linux-x64', '1', 'managed']
    def invoke(mode, arguments=args, succeeds=True):
        result = subprocess.run(['python3', str(helper), mode, *arguments], capture_output=True)
        assert (result.returncode == 0) == succeeds, result.stderr.decode()
    invoke('write')
    invoke('verify')
    for name in ['oasis7_viewer_live', 'oasis7_viewer_live.exe', 'oasis7_web_launcher', 'oasis7_web_launcher.exe',
                 'oasis7_service_gateway', 'oasis7_service_gateway.exe']:
        retired = stage / 'bin' / name
        retired.symlink_to('missing')
        invoke('write', succeeds=False)
        invoke('verify', succeeds=False)
        retired.unlink()
    for index, replacement in [(2, 'dev'), (3, 'other-target'), (4, 'windows-x64'), (5, '0'), (6, 'combined')]:
        changed = args.copy()
        changed[index] = replacement
        invoke('verify', changed, False)
    worker = stage / 'bin/oasis7_session_worker'
    combined = args[:-1] + ['combined']
    worker.write_bytes(b'worker')
    worker.chmod(0o755)
    invoke('write', succeeds=False)
    invoke('verify', succeeds=False)
    invoke('write', combined)
    invoke('verify', combined)
    for mode in (0o644, 0o777):
        worker.chmod(mode)
        invoke('verify', combined, False)
        invoke('write', combined, False)
    worker.chmod(0o755)
    legacy = stage / 'bin/oasis7_service_gateway'
    legacy.write_bytes(b'retired')
    invoke('verify', combined, False)
    invoke('write', combined, False)
    legacy.unlink()
    worker.write_bytes(b'tampered')
    invoke('verify', combined, False)
    worker.unlink()
    invoke('verify', combined, False)
    worker.symlink_to('oasis7_local_server')
    invoke('write', combined, False)
    worker.unlink()
    invoke('write')
    receipt = stage / 'native-build.json'
    original = receipt.read_text()
    receipt.write_text(original.replace(subprocess.check_output(['git', '-C', str(root), 'rev-parse', 'HEAD'], text=True).strip(), '0' * 40))
    invoke('verify', succeeds=False)
    receipt.write_text(original)
    binary = stage / 'bin/oasis7_local_server'
    binary.write_bytes(b'tampered')
    invoke('verify', succeeds=False)
    binary.write_bytes(b'fixture binary')
    binary.chmod(0o644)
    invoke('verify', succeeds=False)
    binary.chmod(0o755)
    binary.unlink()
    invoke('verify', succeeds=False)
    other = stage / 'other'
    other.write_bytes(b'fixture binary')
    binary.symlink_to(other)
    invoke('verify', succeeds=False)
print('ok: native stage rejects retired entrypoints, wrong build identity, tamper, mode, missing and symlink')
