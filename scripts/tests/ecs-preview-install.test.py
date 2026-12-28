#!/usr/bin/env python3
"""Installer unit wiring and independent health evidence negative cases."""
import copy
import contextlib
import io
import json
import re
import shutil
import sys
import tempfile
from types import SimpleNamespace
import subprocess
from unittest.mock import patch
import importlib.util
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
# Direct/local runs must resolve the same sibling Python modules as CI authority.
sys.path.insert(0, str(ROOT / 'scripts'))
from ecs_preview_health import validate_evidence

spec = importlib.util.spec_from_file_location("install", Path(__file__).resolve().parents[1] / "ecs-preview-install.py")
installer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(installer)


class InstallTests(unittest.TestCase):
    def test_timer_is_independent_60_second_oneshot_without_world_initialization(self):
        units = installer.units(Path("/opt/updater/abc"), Path("/etc/oasis7/updater.json"), Path("/opt/venv/bin/python"))
        service = units["oasis7-preview-update.service"]
        timer = units["oasis7-preview-update.timer"]
        self.assertIn("Type=oneshot", service)
        self.assertIn("--config /etc/oasis7/updater.json tick", service)
        self.assertIn("OnUnitInactiveSec=60s", timer)
        self.assertNotIn("PartOf=", service)
        self.assertNotIn("initialize", service)

    def test_installed_file_set_loads_and_authorizes_player_policy_without_repository_imports(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            installed = root / "installed"; installed.mkdir()
            for name in installer.FILES:
                shutil.copy2(Path(__file__).resolve().parents[1] / name, installed / name)
            contracts = {"program_contract": "player-v1", "persistence_contract": "data-v1", "identity_contract": "identity-v1"}
            policy = {"schema_version": 1, "permissions": [], "player_policy": {"schema_version": 1, "contracts": contracts, "migration_free": True, "evidence": "isolated administrator fixture"}}
            (root / "policy.json").write_text(json.dumps(policy))
            identities = ["a" * 40 + "/11-1", "b" * 40 + "/12-1"]
            bindings = []
            for identity in identities:
                release = root / "releases" / identity; release.mkdir(parents=True)
                bindings.append({name: {"path": str(release / name), "release": str(release), "source_sha": identity.split("/")[0], "sha256": "c" * 64} for name in ("chain", "player", "web", "skill")})
            bindings[1]["chain"] = bindings[0]["chain"].copy()
            def manifest(identity):
                return {"schema_version": 1, "release_id": identity, "source_sha": identity.split("/")[0], "archive_key": "preview/releases/" + identity + "/bundle.tar.gz", "archive_sha256": "d" * 64, "platform": "linux-x64", "components": ["player"], "compatibility": contracts}
            request = {"config": {"releases_dir": str(root / "releases"), "prefix": "preview", "compatibility_file": str(root / "policy.json")}, "before": bindings[0], "after": bindings[1], "manifest": manifest(identities[1]), "previous": manifest(identities[0])}
            (root / "request.json").write_text(json.dumps(request))
            program = """
import importlib.util, json, pathlib, sys
location, request = pathlib.Path(sys.argv[1]), json.loads(pathlib.Path(sys.argv[2]).read_text())
spec = importlib.util.spec_from_file_location('installed_updater', location / 'ecs_preview_update.py')
u = importlib.util.module_from_spec(spec); spec.loader.exec_module(u)
updater = u.Updater.__new__(u.Updater); updater.c = request['config']
class Store:
    def get(self, key):
        assert key == 'preview/releases/' + request['previous']['release_id'] + '/manifest.json'
        return json.dumps(request['previous']).encode()
updater.store = Store()
assert updater.permit(request['before'], request['after'], request['manifest'])['rollback_allowed'] is False
assert str(location) not in sys.path
print('installed player policy passed')
"""
            result = subprocess.run([sys.executable, "-I", "-c", program, str(installed), str(root / "request.json")], cwd=root, check=True, capture_output=True, text=True)
            self.assertEqual(result.stdout.strip(), "installed player policy passed")

    def test_lock_parent_created_private_only_below_trusted_ancestor(self):
        import ecs_preview_update as updater
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            lock = root / "private" / "updater" / "deploy.lock"
            # Temporary roots are not root-owned on developer machines.
            def trust(path):
                if path.stat().st_mode & 0o022:
                    raise ValueError("untrusted writable directory")
            with patch.object(updater, "trusted_path", side_effect=trust):
                installer.prepare_lock_parent(lock)
                self.assertEqual(lock.parent.stat().st_mode & 0o777, 0o700)
                self.assertEqual(lock.parent.parent.stat().st_mode & 0o777, 0o700)
                sticky = root / "shared"
                sticky.mkdir()
                sticky.chmod(0o1777)
                with self.assertRaises(ValueError):
                    installer.prepare_lock_parent(sticky / "child" / "deploy.lock")
                self.assertFalse((sticky / "child").exists())
                self.assertEqual(sticky.stat().st_mode & 0o7777, 0o1777)

    def test_systemd_command_injection_paths_rejected(self):
        for path in ("relative", "/tmp/a b", "/tmp/a%h", "/tmp/a\nExecStart=/bad"):
            with self.subTest(path=path), self.assertRaises(ValueError):
                installer.units(Path(path), Path("/etc/updater.json"), Path("/usr/bin/python3"))

    def test_installer_source_trust_rejects_untrusted_extraction_dirs(self):
        fake = Path("/opt/oasis7-preview/releases/r1/deployment/ecs-preview-install.py")
        sibling = fake.with_name("ecs_preview_update.py")
        def stat_for(bad=None, uid=0, mode=0o100644):
            def lstat(self_path):
                return SimpleNamespace(st_uid=uid if self_path == bad else 0,
                                       st_mode=mode if self_path == bad else 0o040755)
            return lstat
        for target in (fake, sibling, fake.parent, Path("/opt")):
            for uid, mode in ((1000, 0o100644), (0, 0o100664), (0, 0o041777), (0, 0o120777)):
                with self.subTest(target=target, uid=uid, mode=mode), \
                     patch.object(Path, "lstat", stat_for(target, uid, mode)):
                    with self.assertRaisesRegex(ValueError, "installer source path must be root-owned"):
                        installer.verify_installer_source_trust(fake)
        with patch.object(Path, "lstat", stat_for()):
            installer.verify_installer_source_trust(fake)

    def test_upgrade_syncs_verifier_configures_log_groups_zones_activates_and_rolls_back(self):
        import ecs_preview_update as updater
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            dest, unit_dir, nginx_root = root / "opt-updater", root / "systemd", root / "nginx"
            old_ver = dest / ("0" * 64)
            for d in (old_ver, unit_dir, nginx_root / "snippets", nginx_root / "conf.d", root / "releases/r1/bin", root / "components", root / "proc/4242"):
                d.mkdir(parents=True, exist_ok=True)
            (old_ver / "ecs-preview-verify.py").write_text("# old verifier\n")
            include = nginx_root / "snippets/oasis7-skills.conf"
            include.write_text("# existing skill include\n")
            release = root / "releases/r1"
            (release / "bin/oasis7_game_launcher").write_bytes(b"launcher-bin")
            (release / "manifest.json").write_text(json.dumps({"source": "a" * 40}))
            player_link = root / "components/player"
            player_link.symlink_to(release / "bin/oasis7_game_launcher")
            proc = root / "proc"
            (proc / "4242/status").write_text("Name:\tlauncher\nGid:\t1000\t1000\t1000\t1000\nGroups:\t1000\n")
            python_bin, config_path = Path(sys.executable), root / "updater.json"
            conf = json.loads((ROOT / "scripts/ecs-preview-config.example.json").read_text())
            conf.update(releases_dir=str(root / "releases"), state_dir=str(root / "state"),
                        lock_path=str(root / "state/deploy.lock"), compatibility_file=str(root / "compat.json"),
                        verifier_command=[str(python_bin), str(old_ver / "ecs-preview-verify.py"), "--config", str(config_path)])
            conf["components"]["player"]["path"] = str(player_link)
            conf["skill"]["nginx_include"] = str(include)
            config_path.write_text(json.dumps(conf, indent=2) + "\n")
            config_path.chmod(0o600)
            old_service = "# Oasis7 Preview compatible release updater\n[Service]\nExecStart=/old\n"
            old_timer = "# Poll Oasis7 Preview release channel\n[Timer]\nOnBootSec=60s\n"
            (unit_dir / "oasis7-preview-update.service").write_text(old_service)
            (unit_dir / "oasis7-preview-update.timer").write_text(old_timer)

            commands, fail_mode = [], [None]
            def runner(cmd, **kwargs):
                commands.append((list(cmd), dict(kwargs)))
                if cmd[:3] == ["systemctl", "is-active", "--quiet"]:
                    return subprocess.CompletedProcess(cmd, 0, stdout="")
                if cmd[:2] == ["systemctl", "show"]:
                    if fail_mode[0] == "show":
                        raise subprocess.CalledProcessError(1, cmd)
                    return subprocess.CompletedProcess(cmd, 0, stdout="4242\n")
                if cmd == ["nginx", "-T"]:
                    dump = f"http {{ include {nginx_root / 'conf.d'}/*.conf; server {{ include {include}; }} }}\n"
                    return subprocess.CompletedProcess(cmd, 0, stdout=dump)
                if len(cmd) >= 3 and cmd[2] == "activate":
                    if fail_mode[0] == "activate":
                        raise subprocess.CalledProcessError(1, cmd)
                    include.write_text("limit_req zone=oasis7_ops_logs_req burst=2 nodelay;\n")
                    return subprocess.CompletedProcess(cmd, 0, stdout="activated\n")
                if cmd == ["systemctl", "start", "oasis7-preview-update.timer"] and fail_mode[0] == "timer_start":
                    fail_mode[0] = None  # fail main start; allow rollback recovery start
                    raise subprocess.CalledProcessError(1, cmd)
                return subprocess.CompletedProcess(cmd, 0, stdout="")

            with patch.object(updater, "trusted_path"), \
                 patch.object(updater, "preflight"), \
                 patch.object(installer, "discover_readonly_log_groups", return_value=(["systemd-journal", "adm"], {101, 4})):
                with self.assertRaisesRegex(ValueError, "updater units already exist"):
                    installer.install_locked(copy.deepcopy(conf), config_path, dest, unit_dir, python_bin, False,
                                             upgrade=False, proc=proc, runner=runner)

                bad_conf = copy.deepcopy(conf)
                bad_conf["skill"]["nginx_include"] = str(nginx_root / "snippets/../oasis7-skills.conf")
                with self.assertRaisesRegex(ValueError, "normalized absolute path"):
                    installer.install_locked(bad_conf, config_path, dest, unit_dir, python_bin, False,
                                             upgrade=True, proc=proc, runner=runner)

                (unit_dir / "oasis7-preview-update.service").write_text("[Unit]\nDescription=Unrelated custom service\n")
                with self.assertRaisesRegex(ValueError, "non-Oasis7 unit"):
                    installer.install_locked(copy.deepcopy(conf), config_path, dest, unit_dir, python_bin, False,
                                             upgrade=True, proc=proc, runner=runner)
                (unit_dir / "oasis7-preview-update.service").write_text(old_service)

                # systemctl show failure before drop-in creation leaves no partial .d directory.
                fail_mode[0] = "show"
                with self.assertRaises(subprocess.CalledProcessError):
                    installer.install_locked(copy.deepcopy(conf), config_path, dest, unit_dir, python_bin, False,
                                             upgrade=True, proc=proc, runner=runner)
                self.assertFalse((unit_dir / "oasis7-preview-player.service.d").exists())

                # Post-activate failure rolls back BOTH oasis7-skills.conf and conf.d zones and reloads Nginx.
                original_config_bytes = config_path.read_bytes()
                for mode in ("activate", "timer_start"):
                    commands.clear()
                    fail_mode[0] = mode
                    with self.subTest(fail_mode=mode), self.assertRaises(subprocess.CalledProcessError):
                        installer.install_locked(copy.deepcopy(conf), config_path, dest, unit_dir, python_bin, False,
                                                 upgrade=True, lock_fd=9, proc=proc, runner=runner)
                    self.assertEqual(include.read_text(), "# existing skill include\n")
                    self.assertFalse((nginx_root / "conf.d/oasis7-ops-logs-zones.conf").exists())
                    self.assertEqual((unit_dir / "oasis7-preview-update.service").read_text(), old_service)
                    self.assertEqual(config_path.read_bytes(), original_config_bytes)
                    self.assertEqual(config_path.stat().st_mode & 0o777, 0o600)
                    self.assertFalse((unit_dir / "oasis7-preview-player.service.d").exists())
                    cmd_list = [c for c, _ in commands]
                    self.assertIn(["systemctl", "reload", "nginx"], cmd_list)
                    self.assertIn(["systemctl", "start", "oasis7-preview-update.timer"], cmd_list)

                # Successful upgrade configures drop-in, zones, verifier_command, restarts only player, and activates.
                commands.clear()
                fail_mode[0] = None
                version = installer.install_locked(copy.deepcopy(conf), config_path, dest, unit_dir, python_bin, False,
                                                   upgrade=True, lock_fd=9, proc=proc, runner=runner)
                updated_conf = json.loads(config_path.read_text())
                self.assertEqual(updated_conf["verifier_command"][1], str(version / "ecs-preview-verify.py"))
                self.assertEqual(config_path.stat().st_mode & 0o777, 0o600)
                self.assertTrue(config_path.with_name("updater.json.previous").is_file())
                dropin = unit_dir / "oasis7-preview-player.service.d/oasis7-log-download.conf"
                self.assertIn("SupplementaryGroups=systemd-journal adm\n", dropin.read_text())
                zones = nginx_root / "conf.d/oasis7-ops-logs-zones.conf"
                self.assertIn("zone=oasis7_ops_logs_req:1m", zones.read_text())
                self.assertIn("zone=oasis7_ops_logs_conn:1m", zones.read_text())
                cmd_list = [c for c, _ in commands]
                self.assertIn(["systemctl", "stop", "oasis7-preview-update.timer"], cmd_list)
                self.assertIn(["systemctl", "restart", "oasis7-preview-player.service"], cmd_list)
                self.assertNotIn(["systemctl", "restart", "oasis7-preview-chain.service"], cmd_list)
                activate_calls = [(c, kw) for c, kw in commands if len(c) >= 3 and c[2] == "activate"]
                self.assertEqual(len(activate_calls), 1)
                self.assertEqual(activate_calls[0][1].get("pass_fds"), (9,))
                self.assertIn(["systemctl", "start", "oasis7-preview-update.timer"], cmd_list)

                # Re-running when process already holds supplementary GIDs skips player restart.
                (proc / "4242/status").write_text("Name:\tlauncher\nGid:\t1000\t1000\nGroups:\t4 101 1000\n")
                commands.clear()
                installer.install_locked(copy.deepcopy(updated_conf), config_path, dest, unit_dir, python_bin, False,
                                         upgrade=True, lock_fd=9, proc=proc, runner=runner)
                self.assertNotIn(["systemctl", "restart", "oasis7-preview-player.service"], [c for c, _ in commands])


class EvidenceTests(unittest.TestCase):
    def setUp(self):
        self.identity = {"world_id": "original", "genesis_hash": "genesis", "service_public_key": "key", "identity": "reader"}
        self.components = {"player": {"source_sha": "a" * 40, "sha256": "b" * 64, "path": "/release/bin/player"}}
        self.evidence = {"identity": self.identity, "components": self.components,
            "checks": dict.fromkeys(("api", "web", "skill", "signed_world"), True),
            "samples": [{"timestamp": i * 20, "world_tick": 10 + i, "identity": self.identity, "signed_world": True} for i in range(4)],
            "chain_write_status": "compatible"}

    def validate(self, evidence):
        return validate_evidence(evidence, self.identity, self.components)

    def test_complete_signed_world_window(self):
        self.assertIs(self.validate(self.evidence), self.evidence)

    def test_snapshot_http_active_or_stale_evidence_cannot_pass(self):
        mutations = [lambda e: e.update(samples=e["samples"][:3]),
            lambda e: e["samples"][-1].update(timestamp=59),
            lambda e: e["samples"][-1].update(world_tick=12),
            lambda e: e["samples"][1].update(identity={"world_id": "new"}),
            lambda e: e["samples"][2].update(signed_world=False),
            lambda e: e["checks"].update(api=False),
            lambda e: e.update(components={}),
            lambda e: e.update(identity={}),
            lambda e: e.update(chain_write_status="safe"),
            lambda e: e["samples"][-1].update(timestamp=float("inf"))]
        for mutation in mutations:
            evidence = copy.deepcopy(self.evidence)
            mutation(evidence)
            with self.subTest(mutation=mutation), self.assertRaises(ValueError):
                self.validate(evidence)


class SignedVerifierTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        spec = importlib.util.spec_from_file_location("verify", Path(__file__).resolve().parents[1] / "ecs-preview-verify.py")
        cls.verifier = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cls.verifier)

    def test_running_viewer_requires_the_selected_binary_and_viewer_role(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            executable = root / "bin/oasis7_session_worker"
            executable.parent.mkdir()
            executable.write_bytes(b"approved server")
            proc = root / "proc"
            process = proc / "2"
            process.mkdir(parents=True)
            child = process / "exe"
            child.write_bytes(executable.read_bytes())
            with patch.object(self.verifier, "descendants", return_value={1, 2, 3}):
                for profile in (b"--profile=local", b"--profile=node", b"diagnose", b"connect", b"--profile=viewer"):
                    (process / "cmdline").write_bytes(b"session-worker\0" + profile + b"\0")
                    with self.assertRaisesRegex(ValueError, "session worker child"):
                        self.verifier.verify_viewer_child(root, 1, proc)
                (process / "cmdline").write_bytes(b"session-worker\0--supervised\0--bind\0localhost\0")
                self.verifier.verify_viewer_child(root, 1, proc)
                child.write_bytes(b"foreign server")
                with self.assertRaisesRegex(ValueError, "session worker child"):
                    self.verifier.verify_viewer_child(root, 1, proc)

    def test_cli_stdout_is_json_even_when_real_skill_helper_logs(self):
        skills = self.verifier.module("package-ecs-skills")
        def verification(*args, **kwargs):
            self.assertEqual(kwargs, {})
            # The real helper emits a success diagnostic even with no resources.
            skills.verify({}, "https://preview.invalid")
            return {"nonce": "fresh", "checks": {"skill": True}}
        stdout, stderr = io.StringIO(), io.StringIO()
        with patch.object(sys, "argv", ["verify", "--config", "/config", "--device", "/device"]), patch.object(sys, "stdin", io.StringIO("{}")), patch.object(self.verifier, "load_config", return_value={}), patch.object(self.verifier, "verify", side_effect=verification), contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            self.verifier.main()
        self.assertEqual(json.loads(stdout.getvalue()), {"nonce": "fresh", "checks": {"skill": True}})
        self.assertIn("Public Skill", stderr.getvalue())

    def test_real_verifier_reaches_http_web_skill_and_observation_consumers(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            web = root / "web-dist"
            web.mkdir()
            (web / "asset with space.js").write_bytes(b"release bytes")
            for internal in (".oasis7-viewer-dist-manifest.json", "module.d.ts", "asset with space.js.gz", "viewer_first_agent_claim_evidence.html"):
                (web / internal).write_bytes(b"not a public URL")
            device = root / "device.json"
            identity = {"world_id": "world", "genesis_hash": "genesis", "service_public_key": "key", "identity": "reader"}
            device.write_text(json.dumps({"world_id": "world", "genesis_digest": "genesis", "service_public_key": "key", "agent_id": "reader"}))
            components = {"player": {"release": str(root), "source_sha": "a" * 40}, "web": {"path": str(web)}}
            config = {"world_identity": identity, "components": {"player": {"path": "player", "service": "player.service"}, "web": {"path": "web"}}, "skill": {"origin": "https://preview.invalid"}}
            skills = self.verifier.module("package-ecs-skills")
            helper = SimpleNamespace(public_origin=skills.public_origin, NoRedirect=skills.NoRedirect,
                checked_release=lambda *args: (None, {}), verify=skills.verify)
            fetched = []
            def fetch(url, **kwargs):
                fetched.append(url)
                if url.endswith("/admission"):
                    return io.BytesIO(b'{"ok":true,"deployment_mode":"hosted_public_join","admission":{"runtime_probe_status":"ok"}}')
                self.assertEqual(url, "https://preview.invalid/asset%20with%20space.js")
                return io.BytesIO(b"release bytes")
            samples = [{"timestamp": n * 20, "world_tick": n + 10, "identity": identity, "signed_world": True} for n in range(4)]
            with patch.object(self.verifier, "trusted_path"), patch.object(self.verifier, "preflight") as preflight, patch.object(self.verifier, "binding", side_effect=lambda path: components[path]), patch.object(self.verifier.subprocess, "check_output", return_value="123"), patch.object(self.verifier, "verify_viewer_child"), patch.object(self.verifier, "module", return_value=helper), patch.object(self.verifier.urllib.request, "build_opener", return_value=SimpleNamespace(open=fetch)), patch.object(self.verifier, "signed_sample", side_effect=samples), patch.object(self.verifier.time, "sleep"), patch.object(self.verifier.time, "monotonic", return_value=0), patch.object(self.verifier, "verify_canonical_only_web") as canonical_routes, patch.object(self.verifier, "verify_canonical_public_root") as canonical_root:
                evidence = self.verifier.verify({"nonce": "fresh", "identity": identity, "components": components}, config, device)
            self.assertEqual(canonical_routes.call_count, 2)
            self.assertEqual(canonical_root.call_count, 2)
            self.assertEqual(fetched, ["https://preview.invalid/api/public/player-session/admission", "https://preview.invalid/asset%20with%20space.js", "https://preview.invalid/asset%20with%20space.js"])
            self.assertEqual(evidence["samples"], samples)
            self.assertTrue(all(evidence["checks"].values()))
            self.assertEqual(preflight.call_count, 2)


    def test_canonical_only_health_rechecks_public_web_after_signed_window(self):
        import urllib.error
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            web = root / "web"
            web.mkdir()
            (web / "viewer.js").write_bytes(b"selected bundle")
            device = root / "device.json"
            identity = {"world_id": "world", "genesis_hash": "genesis",
                        "service_public_key": "key", "identity": "reader"}
            device.write_text(json.dumps({"world_id": "world", "genesis_digest": "genesis",
                                          "service_public_key": "key", "agent_id": "reader"}))
            components = {"player": {"release": str(root), "source_sha": "a" * 40},
                          "web": {"path": str(web)}}
            config = {"world_identity": identity, "components": {
                "player": {"path": "player", "service": "player.service"},
                "web": {"path": "web"}}, "skill": {"origin": "https://preview.invalid"}}
            skills = self.verifier.module("package-ecs-skills")
            helper = SimpleNamespace(public_origin=skills.public_origin,
                                     NoRedirect=skills.NoRedirect,
                                     checked_release=lambda *args: (None, {}),
                                     verify=lambda *args: None)
            samples = [{"timestamp": n * 20, "world_tick": n + 10, "identity": identity,
                        "signed_world": True} for n in range(4)]

            for changed in ("asset", "root", "legacy"):
                with self.subTest(changed=changed):
                    fetched = []
                    def fetch(url, **kwargs):
                        fetched.append(url)
                        if url.endswith("/admission"):
                            return io.BytesIO(b'{"ok":true,"deployment_mode":"hosted_public_join","admission":{"runtime_probe_status":"ok"}}')
                        self.assertEqual(url, "https://preview.invalid/viewer.js")
                        asset_request = sum(p.endswith("/viewer.js") for p in fetched)
                        return io.BytesIO(b"drifted" if changed == "asset" and asset_request == 2
                                          else b"selected bundle")

                    def canonical_routes(web, fetch):
                        if changed == "legacy" and canonical_routes.calls == 1:
                            raise urllib.error.HTTPError("/software_safe.html", 200,
                                                         "legacy URL appeared", None, None)
                        canonical_routes.calls += 1
                    canonical_routes.calls = 0

                    def canonical_root(web, fetch, identity):
                        if changed == "root" and canonical_root.calls == 1:
                            raise ValueError("public root changed during health observation")
                        canonical_root.calls += 1
                    canonical_root.calls = 0

                    with patch.object(self.verifier, "trusted_path"), \
                         patch.object(self.verifier, "preflight") as preflight, \
                         patch.object(self.verifier, "binding", side_effect=lambda path: components[path]), \
                         patch.object(self.verifier.subprocess, "check_output", return_value="123"), \
                         patch.object(self.verifier, "verify_viewer_child"), \
                         patch.object(self.verifier, "module", return_value=helper), \
                         patch.object(self.verifier.urllib.request, "build_opener", return_value=SimpleNamespace(open=fetch)), \
                         patch.object(self.verifier, "signed_sample", side_effect=samples) as sample, \
                         patch.object(self.verifier.time, "sleep"), \
                         patch.object(self.verifier.time, "monotonic", return_value=0), \
                         patch.object(self.verifier, "verify_canonical_only_web", side_effect=canonical_routes), \
                         patch.object(self.verifier, "verify_canonical_public_root", side_effect=canonical_root):
                        with self.assertRaises((ValueError, urllib.error.HTTPError)):
                            self.verifier.verify({"nonce": "fresh", "identity": identity,
                                                  "components": components}, config, device)
                    self.assertEqual(sample.call_count, 4)
                    self.assertEqual(preflight.call_count, 2)
                    self.assertEqual(canonical_routes.calls, 2 if changed == "asset" else
                                     2 if changed == "root" else 1)
                    self.assertEqual([p for p in fetched if p.endswith("/viewer.js")],
                                     ["https://preview.invalid/viewer.js"] *
                                     (2 if changed == "asset" else 1 if changed == "root" else 1))

    def test_canonical_only_public_root_must_be_same_selected_viewer(self):
        import urllib.error
        identity = {"world_id": "world", "genesis_hash": "genesis", "service_public_key": "key"}
        runtime = {
            "deploymentMode": "hosted_public_join",
            "viewerWsEndpoint": "wss://preview.invalid/runtime",
            "browserGameClient": {
                "servicePublicKey": "key",
                "world": {"world_id": "world", "genesis_digest": "genesis"},
            },
        }
        source = b'<html><body><script src="./viewer.js"></script></body></html>'
        node = (b'<script id="oasis7-viewer-runtime-config" type="application/json">'
                + json.dumps(runtime).encode() + b'</script>')
        served = source.replace(b'</body>', node + b'</body>')
        with tempfile.TemporaryDirectory() as temp:
            web = Path(temp)
            (web / "index.html").write_bytes(source)
            urls = []

            def correct(url):
                urls.append(url)
                self.assertEqual(url, "/")
                return served

            self.verifier.verify_canonical_public_root(web, correct, identity)
            self.assertEqual(urls, ["/"])

            for name, response in (
                ("marketing site", b"<html>marketing</html>"),
                ("different Viewer bundle", served.replace(b"viewer.js", b"other.js")),
                ("no runtime identity", source),
            ):
                with self.subTest(name=name), self.assertRaises(ValueError):
                    self.verifier.verify_canonical_public_root(web, lambda path: response, identity)

            def redirect(url):
                raise urllib.error.HTTPError(url, 302, "legacy redirect", None, None)

            with self.assertRaises(urllib.error.HTTPError) as redirected:
                self.verifier.verify_canonical_public_root(web, redirect, identity)
            self.assertEqual(redirected.exception.code, 302)
            (web / "index.html").unlink()
            (web / "index.html").symlink_to(web / "missing")
            with self.assertRaisesRegex(ValueError, "root index is not a regular file"):
                self.verifier.verify_canonical_public_root(web, correct, identity)

    def test_canonical_only_preview_requires_assets_and_public_legacy_route_absence(self):
        import urllib.error
        with tempfile.TemporaryDirectory() as temp:
            web = Path(temp)
            for name in self.verifier.CANONICAL_VIEWER_ASSETS:
                path = web / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b"canonical")
            urls = []
            def not_found(path):
                urls.append(path)
                raise urllib.error.HTTPError(path, 404, "Not Found", None, None)

            retired = [name + suffix for name in (
                "software_safe.html", "software_safe.js",
                "software_safe_first_agent_claim_evidence.html",
            ) for suffix in ("", ".gz", ".br")]
            self.verifier.verify_canonical_only_web(web, not_found)
            self.assertEqual(urls, ["/" + name for name in retired])

            def gone(path):
                raise urllib.error.HTTPError(path, 410, "Gone", None, None)

            self.verifier.verify_canonical_only_web(web, gone)
            for name in retired:
                for status in (200, 302, 403, 500):
                    with self.subTest(remote_alias=name, remote_status=status), self.assertRaisesRegex(ValueError, re.escape(name)):
                        def response(path):
                            if path != "/" + name:
                                return not_found(path)
                            if status == 200:
                                return b"stale alias"
                            raise urllib.error.HTTPError(path, status, "blocked", None, None)
                        self.verifier.verify_canonical_only_web(web, response)
                with self.subTest(local_alias=name):
                    stale = web / name
                    stale.write_bytes(b"stale")
                    with self.assertRaisesRegex(ValueError, "retains local legacy route"):
                        self.verifier.verify_canonical_only_web(web, not_found)
                    stale.unlink()
                    stale.symlink_to(web / "missing-target")
                    with self.assertRaisesRegex(ValueError, "retains local legacy route"):
                        self.verifier.verify_canonical_only_web(web, not_found)
                    stale.unlink()
            missing = web / "browser-game-client/oasis7_browser_game_client_bg.wasm"
            missing.unlink()
            with self.assertRaisesRegex(ValueError, "missing Viewer asset"):
                self.verifier.verify_canonical_only_web(web, not_found)

    def test_canonical_only_preview_switch_is_explicit(self):
        stdout = io.StringIO()
        with (
            patch.object(sys, "argv", ["verify", "--config", "/config", "--device", "/device"]),
            patch.object(sys, "stdin", io.StringIO("{}")),
            patch.object(self.verifier, "load_config", return_value={}),
            patch.object(self.verifier, "verify", return_value={"checks": {"web": True}}) as verify,
            contextlib.redirect_stdout(stdout),
        ):
            self.verifier.main()
        self.assertEqual(json.loads(stdout.getvalue()), {"checks": {"web": True}})
        self.assertEqual(verify.call_count, 1)
        with (
            patch.object(sys, "argv", ["verify", "--config", "/config", "--device", "/device",
                                      "--canonical-only"]),
            patch.object(sys, "stderr", io.StringIO()),
            self.assertRaises(SystemExit),
        ):
            self.verifier.main()

    def test_uses_real_signed_capabilities_entry_and_requires_tick(self):
        result = subprocess.CompletedProcess([], 0, '{"api_revision":1,"logical_tick":19}')
        with patch.object(self.verifier.subprocess, "run", return_value=result) as run:
            sample = self.verifier.signed_sample(Path("/release/bin/oasis7_game_client"), Path("/etc/device.json"), {"world_id": "original"})
        self.assertEqual(run.call_args.args[0], ["/release/bin/oasis7_game_client", "--config", "/etc/device.json", "capabilities"])
        self.assertEqual(sample["world_tick"], 19)
        self.assertTrue(run.call_args.kwargs["check"])
        for body in ('{}', '{"api_revision":1,"logical_tick":true}', '{"api_revision":2,"logical_tick":1}'):
            with patch.object(self.verifier.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, body)), self.assertRaises(ValueError):
                self.verifier.signed_sample(Path("/client"), Path("/device"), {})

    def test_public_html_allows_only_the_real_launcher_runtime_injection(self):
        source = b"<html><head></head><body>version A</body></html>"
        node = b'<script id="oasis7-viewer-runtime-config" type="application/json">{"deploymentMode":"hosted_public_join","viewerWsEndpoint":"wss://preview.invalid/runtime"}</script>'
        public = source.replace(b"</head>", node + b"</head>")
        self.verifier.verify_web_bytes(Path("index.html"), source, public, {})
        for bad in (source, public.replace(b"version A", b"version B"), public + node, public.replace(b"hosted_public_join", b"trusted_local_only")):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                self.verifier.verify_web_bytes(Path("index.html"), source, bad, {})
        with self.assertRaises(ValueError):
            self.verifier.verify_web_bytes(Path("client.js"), b"old", b"new", {})

    def test_continue_public_pins_are_exact_and_match_original_identity(self):
        identity = {"service_public_key": "ab" * 32, "world_id": "world", "genesis_hash": "root"}
        pins = {"servicePublicKey": "ab" * 32, "world": {"world_id": "world", "genesis_digest": "root"}}

        def verify(value, original=identity):
            runtime = {"deploymentMode": "hosted_public_join", "viewerWsEndpoint": "wss://public.example/ws",
                       "orthogonalContinue": value}
            node = b'<script id="oasis7-viewer-runtime-config" type="application/json">' + json.dumps(runtime).encode() + b'</script>'
            self.verifier.verify_web_bytes(Path("viewer.html"), b"<head></head>", b"<head>" + node + b"</head>", original)

        verify(pins)
        for bad in (None, {}, dict(pins, servicePublicKey="bc" * 32),
                    dict(pins, world=dict(pins["world"], world_id="other")),
                    dict(pins, world=dict(pins["world"], genesis_digest="other")),
                    dict(pins, endpoint="http://127.0.0.1:5180")):
            with self.subTest(pins=bad), self.assertRaisesRegex(ValueError, "Continue trust"):
                verify(bad)
        with self.assertRaisesRegex(ValueError, "Continue trust"):
            verify(pins, {})

    def test_signature_client_failure_cannot_be_turned_into_health(self):
        with patch.object(self.verifier.subprocess, "run", side_effect=subprocess.CalledProcessError(1, ["client"])), self.assertRaises(subprocess.CalledProcessError):
            self.verifier.signed_sample(Path("/client"), Path("/device"), {})


if __name__ == "__main__":
    unittest.main()
