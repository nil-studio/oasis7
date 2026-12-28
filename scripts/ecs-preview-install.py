#!/usr/bin/env python3
"""Install or upgrade the Preview updater without creating or replacing game/world state."""
import argparse
import contextlib
import grp
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

FILES = ("ecs-preview-verify.py", "ecs-preview-update.py", "ecs_preview_update.py", "ecs_preview_release.py",
         "ecs_preview_health.py", "ecs_preview_compatibility.py", "package-ecs-skills.py")
LOG_DROPIN_NAME = "oasis7-log-download.conf"
NGINX_ZONES_NAME = "oasis7-ops-logs-zones.conf"
READONLY_LOG_GROUPS = ("systemd-journal", "adm")


def units(destination, config, python, nginx_dir=Path("/etc/nginx/snippets")):
    for value in (destination, config, python, nginx_dir):
        if not str(value).startswith("/") or any(c not in "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_./-" for c in str(value)):
            raise ValueError("systemd paths must be absolute and contain only safe path characters")
    service = f"""[Unit]
Description=Oasis7 Preview compatible release updater
Wants=network-online.target
After=network-online.target

[Service]
Type=oneshot
User=root
UMask=0077
Environment=PYTHONDONTWRITEBYTECODE=1
ExecStart={python} {destination}/ecs-preview-update.py --config {config} tick
TimeoutStartSec=900
NoNewPrivileges=true
PrivateTmp=true
ProtectHome=true
ProtectSystem=full
ReadWritePaths={nginx_dir}
"""
    timer = """[Unit]
Description=Poll Oasis7 Preview release channel

[Timer]
OnBootSec=60s
OnUnitInactiveSec=60s
AccuracySec=1s
Unit=oasis7-preview-update.service

[Install]
WantedBy=timers.target
"""
    return {"oasis7-preview-update.service": service, "oasis7-preview-update.timer": timer}


def atomic_file(path, data, mode=0o644):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as stream:
        temp = Path(stream.name)
        try:
            stream.write(data)
            stream.flush()
            os.fsync(stream.fileno())
            temp.chmod(mode)
        except BaseException:
            temp.unlink(missing_ok=True)
            raise
    try:
        os.replace(temp, path)
    finally:
        temp.unlink(missing_ok=True)
    fd = os.open(path.parent, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def restore_file(path, content, mode=0o644):
    if content is None:
        path.unlink(missing_ok=True)
    else:
        atomic_file(path, content, mode=mode)


def prepare_lock_parent(lock):
    updater = updater_module()
    missing = []
    parent = lock.parent
    while not parent.exists() and not parent.is_symlink():
        missing.append(parent)
        parent = parent.parent
    updater.trusted_path(parent)
    for directory in reversed(missing):
        directory.mkdir(mode=0o700)
        updater.trusted_path(directory)
    updater.trusted_path(lock.parent)


def process_has_gids(pid, required_gids, proc=Path("/proc")):
    if not required_gids:
        return True
    try:
        status = (proc / str(pid) / "status").read_text()
    except (FileNotFoundError, ProcessLookupError):
        return False
    present = set()
    for line in status.splitlines():
        if line.startswith("Gid:"):
            present.update(int(part) for part in line.split()[1:3] if part.isdigit())
        elif line.startswith("Groups:"):
            present.update(int(part) for part in line.split()[1:] if part.isdigit())
    return required_gids <= present


def discover_readonly_log_groups():
    names, gids = [], set()
    for name in READONLY_LOG_GROUPS:
        with contextlib.suppress(KeyError):
            entry = grp.getgrnam(name)
            names.append(name)
            gids.add(entry.gr_gid)
    return names, gids


def configure_player_log_groups(conf, unit_dir, *, proc=Path("/proc"), runner=subprocess.run):
    updater = updater_module()
    player_service = conf["components"]["player"]["service"]
    skill_service = conf["skill"].get("player_service")
    if skill_service and skill_service != player_service:
        raise ValueError("skill.player_service must match components.player.service")
    names, gids = discover_readonly_log_groups()
    if not names:
        return {"dropin": None, "previous": None, "created_dir": None, "needs_restart": False}
    shown = runner(["systemctl", "show", player_service, "-p", "MainPID", "--value"],
                   check=True, capture_output=True, text=True, timeout=10).stdout.strip()
    needs_restart = bool(shown.isdigit() and int(shown) > 0 and not process_has_gids(int(shown), gids, proc=proc))
    dropin_dir = unit_dir / (player_service + ".d")
    created_dir = None
    if dropin_dir.exists() or dropin_dir.is_symlink():
        updater.trusted_path(dropin_dir)
    else:
        dropin_dir.mkdir(mode=0o755)
        try:
            updater.trusted_path(dropin_dir)
        except BaseException:
            dropin_dir.rmdir()
            raise
        created_dir = dropin_dir
    dropin = dropin_dir / LOG_DROPIN_NAME
    try:
        if dropin.exists() or dropin.is_symlink():
            updater.trusted_path(dropin)
            previous = dropin.read_bytes()
        else:
            previous = None
        desired = (
            "# Managed by ecs-preview-install.py; read-only diagnostic log groups only.\n"
            "[Service]\n"
            f"SupplementaryGroups={' '.join(names)}\n"
        ).encode()
        if previous != desired:
            atomic_file(dropin, desired, mode=0o644)
    except BaseException:
        if created_dir is not None and not any(created_dir.iterdir()):
            created_dir.rmdir()
        raise
    return {"dropin": dropin, "previous": previous, "created_dir": created_dir, "needs_restart": needs_restart}


def sync_verifier_command(conf, config_path, destination, version):
    command = list(conf["verifier_command"])
    target_script = str(version / "ecs-preview-verify.py")
    updated = False
    for index, token in enumerate(command):
        candidate = Path(token)
        if candidate.name == "ecs-preview-verify.py" and candidate.parent.parent == destination and token != target_script:
            command[index] = target_script
            updated = True
    if not updated:
        return None
    previous_bytes = config_path.read_bytes()
    mode = config_path.lstat().st_mode & 0o777
    atomic_file(config_path.with_name(config_path.name + ".previous"), previous_bytes, mode=mode)
    conf["verifier_command"] = command
    atomic_file(config_path, (json.dumps(conf, indent=2) + "\n").encode(), mode=mode)
    return previous_bytes, mode


def configure_nginx_ops_log_zones(conf, *, runner=subprocess.run):
    updater = updater_module()
    skills = updater.module("package-ecs-skills")
    include = Path(conf["skill"]["nginx_include"]).absolute()
    conf_d = include.parent.parent / "conf.d"
    if not conf_d.is_dir() or conf_d.is_symlink():
        return None
    try:
        updater.trusted_path(conf_d)
        dumped = runner(["nginx", "-T"], check=True, capture_output=True, text=True, timeout=10).stdout
    except (ValueError, OSError, subprocess.SubprocessError):
        return None
    zone_file = conf_d / NGINX_ZONES_NAME
    if zone_file.exists() or zone_file.is_symlink():
        updater.trusted_path(zone_file)
        previous = zone_file.read_bytes()
    else:
        previous = None
    outer = skills.strip_nginx_comments(
        skills.strip_managed_nginx_file(skills.strip_managed_nginx_file(dumped, include), zone_file)
    )
    if not re.search(r"\binclude\s+" + re.escape(str(conf_d)) + r"/\*\.conf\s*;", outer):
        return None
    lines = ["# Managed by ecs-preview-install.py; edge rate-limit zones for /api/ops/logs/*.\n"]
    if not re.search(r"\blimit_req_zone\b[^;]*\bzone=oasis7_ops_logs_req:", outer):
        lines.append("limit_req_zone $binary_remote_addr zone=oasis7_ops_logs_req:1m rate=6r/m;\n")
    if not re.search(r"\blimit_conn_zone\b[^;]*\bzone=oasis7_ops_logs_conn:", outer):
        lines.append("limit_conn_zone $binary_remote_addr zone=oasis7_ops_logs_conn:1m;\n")
    if len(lines) == 1:
        return None
    desired = "".join(lines).encode()
    if previous == desired:
        return None
    atomic_file(zone_file, desired, mode=0o644)
    try:
        runner(["nginx", "-t"], check=True, capture_output=True, text=True, timeout=10)
    except (OSError, subprocess.SubprocessError):
        restore_file(zone_file, previous)
        return None
    return zone_file, previous


def verify_installer_source_trust(script_path=None):
    import stat
    base = Path(__file__ if script_path is None else script_path)
    checked = set()
    for target in (base, *(base.parent / name for name in FILES)):
        for item in (target, *target.parents):
            if item in checked:
                continue
            checked.add(item)
            info = item.lstat()
            if stat.S_ISLNK(info.st_mode) or info.st_uid != 0 or info.st_mode & 0o022:
                raise ValueError("installer source path must be root-owned and not writable by others: " + str(item))


def updater_module():
    import importlib.util
    import sys
    existing = sys.modules.get("ecs_preview_update")
    if existing is not None:
        return existing
    source = Path(__file__).resolve(strict=True).with_name("ecs_preview_update.py")
    spec = importlib.util.spec_from_file_location("ecs_preview_update", source)
    loaded = importlib.util.module_from_spec(spec)
    sys.modules["ecs_preview_update"] = loaded
    spec.loader.exec_module(loaded)
    return loaded


def install(config, destination, unit_dir, python, enable=False, *,
            upgrade=False, activate=False, no_activate=False, configure_log_groups=True):
    verify_installer_source_trust()
    updater = updater_module()
    config, destination, unit_dir, python = map(Path, (config, destination, unit_dir, python))
    for path in (config, unit_dir, python.resolve(strict=True), python.parent, destination if destination.exists() else destination.parent):
        updater.trusted_path(path)
    if not python.is_file() or not os.access(python, os.X_OK):
        raise ValueError("configured Python interpreter is not executable")
    conf = updater.load_config(config)
    lock = Path(conf["lock_path"])
    prepare_lock_parent(lock)
    with updater.module("package-ecs-skills").maintenance_lock(lock) as lock_fd:
        return install_locked(
            conf, config, destination, unit_dir, python, enable,
            upgrade=upgrade, activate=activate, no_activate=no_activate,
            configure_log_groups=configure_log_groups, lock_fd=lock_fd,
        )


def install_locked(conf, config, destination, unit_dir, python, enable, *,
                   upgrade=False, activate=False, no_activate=False, configure_log_groups=True,
                   lock_fd=None, proc=Path("/proc"), runner=subprocess.run):
    updater = updater_module()
    # Every service and existing component must be understood before installing
    # even an inactive timer. No world initializer or game unit rewrite is called.
    updater.preflight(conf, runner=runner)
    nginx_include = Path(conf["skill"]["nginx_include"])
    if not nginx_include.is_absolute() or ".." in nginx_include.parts:
        raise ValueError("skill.nginx_include must be a normalized absolute path")
    updater.trusted_path(nginx_include if (nginx_include.exists() or nginx_include.is_symlink()) else nginx_include.parent)
    root = Path(__file__).resolve().parent
    digest = hashlib.sha256()
    for name in FILES:
        digest.update(name.encode() + (root / name).read_bytes())
    version = destination / digest.hexdigest()
    rendered = units(version, config, python, nginx_include.parent)
    existing_units = {}
    for name in rendered:
        unit_path = unit_dir / name
        if unit_path.exists() or unit_path.is_symlink():
            if not upgrade:
                raise ValueError("updater units already exist; stop timer and review installation before replacing")
            updater.trusted_path(unit_path)
            content = unit_path.read_bytes()
            if b"Oasis7 Preview" not in content:
                raise ValueError("refusing to overwrite non-Oasis7 unit: " + str(unit_path))
            existing_units[name] = content
        else:
            existing_units[name] = None
    timer_was_active = False
    if upgrade and any(value is not None for value in existing_units.values()):
        timer_was_active = runner(["systemctl", "is-active", "--quiet", "oasis7-preview-update.timer"],
                                  check=False, timeout=15).returncode == 0
        if timer_was_active:
            runner(["systemctl", "stop", "oasis7-preview-update.timer"], check=True, timeout=30)
    destination.mkdir(parents=True, exist_ok=True)
    if not version.exists():
        with tempfile.TemporaryDirectory(prefix=".install-", dir=destination) as temp:
            staged = Path(temp) / "updater"
            staged.mkdir(mode=0o755)
            for name in FILES:
                shutil.copyfile(root / name, staged / name)
                (staged / name).chmod(0o644)
            os.rename(staged, version)
    else:
        for name in FILES:
            if (version / name).read_bytes() != (root / name).read_bytes():
                raise ValueError("installed updater content mismatch")
    previous_config, dropin_state, zone_state = None, None, None
    include_snapshot, nginx_touched, wrote_units = None, False, False
    try:
        if upgrade:
            previous_config = sync_verifier_command(conf, config, destination, version)
        if configure_log_groups:
            dropin_state = configure_player_log_groups(conf, unit_dir, proc=proc, runner=runner)
        wrote_units = True
        for name, content in rendered.items():
            unit_path = unit_dir / name
            if upgrade:
                atomic_file(unit_path, content.encode(), mode=0o644)
            else:
                with unit_path.open("x") as stream:
                    stream.write(content)
                unit_path.chmod(0o644)
        runner(["systemctl", "daemon-reload"], check=True, timeout=30)
        should_activate = False if no_activate else (activate or (upgrade and nginx_include.is_file() and not nginx_include.is_symlink()))
        if dropin_state and dropin_state["needs_restart"] and (upgrade or should_activate):
            runner(["systemctl", "restart", conf["components"]["player"]["service"]], check=True, timeout=60)
        if should_activate:
            if nginx_include.is_symlink() or not nginx_include.is_file():
                raise ValueError("bootstrap a regular nginx include before activation")
            include_snapshot = nginx_include.read_bytes()
            nginx_touched = True
            zone_state = configure_nginx_ops_log_zones(conf, runner=runner)
            player_binding = updater.binding(conf["components"]["player"]["path"])
            activate_cmd = [
                str(python), str(version / "package-ecs-skills.py"), "activate",
                "--release", player_binding["release"],
                "--expected-source", player_binding["source_sha"],
                "--origin", conf["skill"]["origin"],
                "--nginx-include", conf["skill"]["nginx_include"],
                "--player-service", conf["skill"]["player_service"],
                "--lock-file", conf["lock_path"],
            ]
            kwargs = {}
            if lock_fd is not None:
                activate_cmd.extend(["--lock-fd", str(lock_fd)])
                kwargs["pass_fds"] = (lock_fd,)
            runner(activate_cmd, check=True, timeout=60, **kwargs)
        if enable:
            runner(["systemctl", "enable", "--now", "oasis7-preview-update.timer"], check=True, timeout=30)
        elif upgrade and timer_was_active:
            runner(["systemctl", "start", "oasis7-preview-update.timer"], check=True, timeout=30)
    except BaseException:
        if nginx_touched:
            with contextlib.suppress(OSError, subprocess.SubprocessError):
                if include_snapshot is not None:
                    restore_file(nginx_include, include_snapshot)
                if zone_state is not None:
                    restore_file(zone_state[0], zone_state[1])
                runner(["nginx", "-t"], check=False, timeout=10)
                runner(["systemctl", "reload", "nginx"], check=False, timeout=10)
        if wrote_units:
            for name, previous in existing_units.items():
                with contextlib.suppress(OSError):
                    restore_file(unit_dir / name, previous)
        if dropin_state and dropin_state["dropin"] is not None:
            with contextlib.suppress(OSError):
                restore_file(dropin_state["dropin"], dropin_state["previous"])
                if dropin_state["created_dir"] is not None and not any(dropin_state["created_dir"].iterdir()):
                    dropin_state["created_dir"].rmdir()
        if previous_config is not None:
            with contextlib.suppress(OSError):
                restore_file(config, previous_config[0], mode=previous_config[1])
        with contextlib.suppress(OSError, subprocess.SubprocessError):
            runner(["systemctl", "daemon-reload"], check=False, timeout=30)
            if timer_was_active:
                runner(["systemctl", "start", "oasis7-preview-update.timer"], check=False, timeout=30)
        raise
    return version


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--destination", type=Path, default=Path("/opt/oasis7-preview-updater"))
    parser.add_argument("--unit-dir", type=Path, default=Path("/etc/systemd/system"))
    parser.add_argument("--python", type=Path, default=Path("/opt/oasis7-preview-updater-venv/bin/python"))
    parser.add_argument("--enable", action="store_true", help="enable the timer after successful installation")
    parser.add_argument("--upgrade", action="store_true",
                        help="atomically upgrade existing updater units, sync verifier_command, and activate routes")
    parser.add_argument("--activate", action="store_true",
                        help="activate the managed Nginx Skill and ops-log routes under the maintenance lock")
    parser.add_argument("--no-activate", action="store_true",
                        help="skip immediate Nginx activation during --upgrade")
    parser.add_argument("--no-log-groups", action="store_true",
                        help="skip configuring read-only SupplementaryGroups drop-in for the player service")
    args = parser.parse_args()
    if args.activate and args.no_activate:
        parser.error("--activate and --no-activate are mutually exclusive")
    if os.geteuid() != 0:
        parser.error("installation requires root")
    print(install(
        args.config, args.destination, args.unit_dir, args.python, args.enable,
        upgrade=args.upgrade, activate=args.activate, no_activate=args.no_activate,
        configure_log_groups=not args.no_log_groups,
    ))


if __name__ == "__main__":
    main()
