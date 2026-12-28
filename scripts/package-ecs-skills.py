#!/usr/bin/env python3
"""Package and publish the game Skill from the same source as an ECS release."""
import argparse
import contextlib
import hashlib
import html
import json
import os
from pathlib import Path
import re
import signal
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

SKILL_ROOT = "skills/oasis7-play"
CANONICAL = "/skills/oasis7-play/"
CLIENT_RELEASE_REPO = "nil-studio/oasis7"
CLIENT_ASSET_LINUX_X64 = "oasis7_game_client-linux-x64"
OPS_LOG_SOURCES_URL = "/api/ops/logs/sources"
OPS_LOG_DOWNLOAD_URL = "/api/ops/logs/download"
LOOPBACK_UPSTREAM_RE = re.compile(r"http://(127\.0\.0\.1|\[::1\]):([1-9][0-9]{0,4})\Z")
VALUE_TAKING_LAUNCHER_FLAGS = frozenset({
    "--deployment-mode", "--scenario", "--generated-world-dir", "--provider-lineage-store",
    "--live-bind", "--web-bind", "--viewer-host", "--viewer-port", "--viewer-static-dir",
    "--agent-decision-source", "--agent-provider-backend", "--agent-provider-contract",
    "--agent-provider-transport", "--agent-provider-url", "--agent-provider-auth-token",
    "--agent-provider-connect-timeout-ms", "--agent-provider-profile", "--agent-execution-lane",
    "--chain-node-id", "--chain-world-id", "--major-world-event-visibility",
    "--log-download-config", "--log-download-rate-per-10m",
    "--log-download-bytes-per-10m-mib", "--log-download-max-raw-mib",
    "--log-download-max-window-secs",
})
RELOAD_VERIFY_SECONDS = 20


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def client_release_tag(source: str) -> str:
    if not isinstance(source, str) or not re.fullmatch(r"[0-9a-f]{40}", source):
        raise ValueError("client release source must be a full 40-char lowercase commit SHA")
    return f"game-client-{source[:12]}"


def client_download_url(source: str, asset: str = CLIENT_ASSET_LINUX_X64) -> str:
    if not isinstance(asset, str) or not re.fullmatch(r"[A-Za-z0-9._-]+", asset):
        raise ValueError("invalid client release asset name")
    return f"https://github.com/{CLIENT_RELEASE_REPO}/releases/download/{client_release_tag(source)}/{asset}"


def source_files(repo, source):
    """Read committed objects, never a dirty checkout or untracked private files."""
    entries = subprocess.check_output(["git", "ls-tree", "-rz", source, "--", SKILL_ROOT], cwd=repo)
    files = {}
    for entry in entries.split(b"\0"):
        if not entry:
            continue
        info, raw_path = entry.split(b"\t", 1)
        mode, kind, oid = info.decode().split()
        name = Path(raw_path.decode()).relative_to(SKILL_ROOT).as_posix()
        if mode != "100644" or kind != "blob" or not re.fullmatch(r"[A-Za-z0-9_./-]+\.md", name):
            raise ValueError("Skill distribution accepts only committed regular Markdown files")
        files[name] = subprocess.check_output(["git", "cat-file", "blob", oid], cwd=repo)
    if not files.get("SKILL.md"):
        raise ValueError("missing committed game Skill")
    # Relative Markdown references must survive publication at the same paths.
    for name, data in files.items():
        for link in re.findall(r"\]\(([^)]+)\)", data.decode("utf-8")):
            parsed = urllib.parse.urlsplit(link)
            if parsed.scheme or parsed.netloc or not parsed.path or parsed.path.startswith("/"):
                continue
            target = os.path.normpath(str(Path(name).parent / urllib.parse.unquote(parsed.path)))
            if target not in files:
                raise ValueError(f"unpublished Skill reference: {name}: {link}")
    return files


def package(repo, source, web, client_downloads=None):
    files = source_files(repo, source)
    root = web / "skills"
    root.mkdir(exist_ok=False)
    target = root / "oasis7-play"
    target.mkdir()
    for name, data in files.items():
        dest = target / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(data)
    manifest = {"schema": 1, "source": source, "canonical_path": CANONICAL + "SKILL.md",
                "files": {name: {"bytes": len(data), "sha256": sha256(data)} for name, data in sorted(files.items())}}
    client_link = ""
    if client_downloads:
        if not isinstance(client_downloads, dict):
            raise ValueError("client_downloads must be a mapping")
        manifest["client_downloads"] = client_downloads
        linux_x64 = client_downloads.get("linux-x64")
        if isinstance(linux_x64, dict) and isinstance(linux_x64.get("url"), str):
            client_link = (
                f'<li><a href="{html.escape(linux_x64["url"], quote=True)}">'
                'Prebuilt game client (linux-x64, GitHub Releases)</a></li>'
            )
    (target / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    links = "".join(f'<li><a href="{CANONICAL}{html.escape(name)}">{html.escape(name)}</a></li>'
                    for name in sorted(files))
    (root / "index.html").write_text('<!doctype html><html lang="en"><meta charset="utf-8">'
        '<title>Oasis7 game Skill</title><h1>Official game Skill</h1>'
        f'<p>Source: {source}</p><ul>{links}<li><a href="{CANONICAL}manifest.json">Version and hashes</a></li>'
        f'{client_link}</ul>'
        '<p>Publication grants no game authority. Follow the Skill and current service capabilities.</p></html>\n')


def release_bytes(path):
    if any(p.is_symlink() for p in (path, *path.parents)) or not path.is_file():
        raise ValueError("missing, symbolic or non-regular release payload")
    return path.read_bytes()


def checked_release(release, expected_source):
    if not re.fullmatch(r"[0-9a-f]{40}", expected_source):
        raise ValueError("expected source must be a full commit SHA")
    release = release.resolve(strict=True)
    manifest = json.loads(release_bytes(release / "manifest.json"))
    if any(manifest.get(k) != v for k, v in {"source": expected_source, "profile": "ecs", "platform": "linux-x64"}.items()):
        raise ValueError("ECS release identity mismatch")
    checksums = {}
    for line in release_bytes(release / "SHA256SUMS").decode().splitlines():
        digest, name = line.split("  ", 1)
        if name in checksums or not re.fullmatch(r"[0-9a-f]{64}", digest):
            raise ValueError("invalid bundle checksums")
        checksums[name] = digest
    root = release / "web-dist/skills"
    skill = json.loads(release_bytes(root / "oasis7-play/manifest.json"))
    if skill.get("schema") != 1 or skill.get("source") != expected_source or skill.get("canonical_path") != CANONICAL + "SKILL.md":
        raise ValueError("Skill source/schema mismatch")
    files = skill["files"]
    if not files.get("SKILL.md"):
        raise ValueError("Skill missing from manifest")
    public = {"/skills/index.html": root / "index.html", CANONICAL + "manifest.json": root / "oasis7-play/manifest.json"}
    for name, info in files.items():
        if not re.fullmatch(r"[A-Za-z0-9_./-]+\.md", name) or any(part in (".", "..") for part in name.split("/")) or name.startswith("/"):
            raise ValueError("unsafe Skill path")
        path = root / "oasis7-play" / name
        data = release_bytes(path)
        if info != {"sha256": sha256(data), "bytes": len(data)}:
            raise ValueError("Skill file mismatch: " + name)
        public[CANONICAL + name] = path
    if "client_downloads" in skill:
        client_downloads = skill["client_downloads"]
        if not isinstance(client_downloads, dict) or set(client_downloads) != {"linux-x64"}:
            raise ValueError("invalid client_downloads metadata")
        entry = client_downloads["linux-x64"]
        if not isinstance(entry, dict) or type(entry.get("bytes")) is not int:
            raise ValueError("invalid client_downloads linux-x64 entry")
        client_data = release_bytes(release / "bin/oasis7_game_client")
        client_sha = sha256(client_data)
        if checksums.get("bin/oasis7_game_client") != client_sha:
            raise ValueError("client binary not bound to bundle checksums")
        expected_entry = {
            "asset": CLIENT_ASSET_LINUX_X64,
            "url": client_download_url(expected_source),
            "bytes": len(client_data),
            "sha256": client_sha,
        }
        if entry != expected_entry:
            raise ValueError("client_downloads metadata mismatch")
    for path in [*public.values(), release / "bin/oasis7_game_launcher"]:
        if checksums.get(path.relative_to(release).as_posix()) != sha256(release_bytes(path)):
            raise ValueError("release payload not bound to bundle checksums")
    return release, public


def validated_ops_logs_upstream(upstream):
    match = LOOPBACK_UPSTREAM_RE.fullmatch(upstream or "")
    if not match or not (1 <= int(match.group(2)) <= 65535):
        raise ValueError("ops logs upstream must be a numeric loopback HTTP origin")
    return upstream


def strip_managed_nginx_file(nginx_dump, include_path):
    targets = {str(include_path)}
    with contextlib.suppress(OSError):
        targets.add(str(include_path.resolve()))
    kept = []
    skip = False
    for line in nginx_dump.splitlines(keepends=True):
        header = re.match(r"^# configuration file (.+):\s*$", line)
        if header:
            candidate = header.group(1).strip()
            try:
                resolved = str(Path(candidate).resolve())
            except OSError:
                resolved = candidate
            skip = candidate in targets or resolved in targets
        if not skip:
            kept.append(line)
    return "".join(kept)


def strip_nginx_comments(text):
    out, quote, escaped, index = [], None, False, 0
    while index < len(text):
        ch = text[index]
        if quote:
            out.append(ch)
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == quote:
                quote = None
        elif ch in ("'", '"'):
            quote = ch
            out.append(ch)
        elif ch == "#":
            newline = text.find("\n", index)
            if newline == -1:
                break
            index = newline
            continue
        else:
            out.append(ch)
        index += 1
    return "".join(out)


def managed_server_scope(raw_outer, include_path):
    targets = {str(include_path)}
    with contextlib.suppress(OSError):
        targets.add(str(include_path.resolve()))
    inc_re = re.compile(r"(?:^|[;\s{])include\s+(?:" + "|".join(re.escape(t) for t in sorted(targets)) + r")\s*;")
    outer = strip_nginx_comments(raw_outer)
    blocks, index, length = [], 0, len(outer)
    while index < length:
        match = re.search(r"\bserver\s*\{", outer[index:])
        if not match:
            break
        brace = index + match.end() - 1
        depth, cursor, quote, escaped = 1, brace + 1, None, False
        while cursor < length and depth > 0:
            ch = outer[cursor]
            if quote:
                if escaped:
                    escaped = False
                elif ch == "\\":
                    escaped = True
                elif ch == quote:
                    quote = None
            elif ch in ("'", '"'):
                quote = ch
            elif ch == "{":
                depth += 1
            elif ch == "}":
                depth -= 1
            cursor += 1
        block = outer[index + match.start():cursor]
        if inc_re.search(block):
            blocks.append(block)
        index = cursor
    if blocks:
        return "\n".join(blocks)
    sections = re.split(r"(?m)^# configuration file .+:\s*$", raw_outer)
    return "\n".join(s for s in (strip_nginx_comments(part) for part in sections) if inc_re.search(s))


def resolve_ops_logs_routing(pid, nginx_dump, include_path):
    raw = Path(f"/proc/{pid}/cmdline").read_bytes()
    tokens = [part.decode("utf-8", errors="surrogateescape") for part in raw.rstrip(b"\0").split(b"\0")] if raw else []
    args = tokens[1:]
    enabled, managed_local, host, port, index = True, False, "127.0.0.1", 4173, 0
    while index < len(args):
        arg = args[index]
        if arg == "--enable-log-download":
            enabled = True
        elif arg == "--disable-log-download":
            enabled = False
        elif arg in ("--chain-node-id", "--chain-world-id"):
            managed_local = True
            index += 1
        elif arg == "--viewer-host":
            if index + 1 >= len(args):
                raise ValueError("running launcher --viewer-host is missing a value")
            host = args[index + 1]
            index += 1
        elif arg == "--viewer-port":
            if index + 1 >= len(args) or not re.fullmatch(r"[0-9]{1,5}", args[index + 1]):
                raise ValueError("running launcher --viewer-port must be an integer in 1..=65535")
            port = int(args[index + 1])
            if not (1 <= port <= 65535):
                raise ValueError("running launcher --viewer-port must be in 1..=65535")
            index += 1
        elif arg in VALUE_TAKING_LAUNCHER_FLAGS:
            index += 1
        index += 1
    if not enabled or managed_local:
        return {"upstream": None, "req_zone": False, "conn_zone": False,
                "verify_public": False, "probe_addr": None}
    if host == "127.0.0.1":
        loopback_host, connect_host = "127.0.0.1", "127.0.0.1"
    elif host in ("::1", "[::1]"):
        loopback_host, connect_host = "[::1]", "::1"
    else:
        raise ValueError("running launcher --viewer-host must bind numeric loopback (127.0.0.1 or ::1)")
    upstream = validated_ops_logs_upstream(f"http://{loopback_host}:{port}")
    probe_addr = (connect_host, port)
    raw_outer = strip_managed_nginx_file(nginx_dump, include_path)
    outer = strip_nginx_comments(raw_outer)
    server_scope = managed_server_scope(raw_outer, include_path)
    has_sources = bool(re.search(r"\blocation\s*=\s*" + re.escape(OPS_LOG_SOURCES_URL) + r"(?=\s|\{)", server_scope))
    has_download = bool(re.search(r"\blocation\s*=\s*" + re.escape(OPS_LOG_DOWNLOAD_URL) + r"(?=\s|\{)", server_scope))
    if has_sources != has_download:
        raise ValueError("outer nginx config defines only one /api/ops/logs/* route; remove partial manual location")
    if has_sources and has_download:
        return {"upstream": None, "req_zone": False, "conn_zone": False,
                "verify_public": True, "probe_addr": probe_addr}
    req_zone = bool(re.search(r"\blimit_req_zone\b[^;]*\bzone=oasis7_ops_logs_req:", outer))
    conn_zone = bool(re.search(r"\blimit_conn_zone\b[^;]*\bzone=oasis7_ops_logs_conn:", outer))
    return {"upstream": upstream, "req_zone": req_zone, "conn_zone": conn_zone,
            "verify_public": True, "probe_addr": probe_addr}


def nginx_config(public, *, ops_logs_upstream=None, ops_logs_req_zone=False, ops_logs_conn_zone=False):
    blocks = ["# Generated by ecs-skill-release.py; exact public files and loopback ops-log routes only.\n"]
    aliases = dict(public)
    for url, path in public.items():
        if url.startswith(CANONICAL + "references/"):
            aliases["/skills/" + url[len(CANONICAL):]] = path
    for url, path in sorted(aliases.items()):
        if not re.fullmatch(r"/[A-Za-z0-9_./-]+", str(path)):
            raise ValueError("release path cannot be represented safely in nginx")
        mime = "application/json" if path.suffix == ".json" else "text/html" if path.suffix == ".html" else "text/markdown"
        blocks.append(f'location = {url} {{\n'
            '  if ($request_method !~ "^(GET|HEAD)$") { return 405; }\n'
            f'  alias {path};\n  types {{ }}\n  default_type {mime};\n'
            '  charset utf-8;\n  autoindex off;\n  expires -1;\n}\n')
    for url, target in {"/skills/": "/skills/index.html", "/skills/oasis7-play/": "/skills/index.html",
                        "/skills/oasis7.md": CANONICAL + "SKILL.md"}.items():
        blocks.append(f'location = {url} {{\n  if ($request_method !~ "^(GET|HEAD)$") {{ return 405; }}\n  return 302 {target};\n}}\n')
    if ops_logs_upstream is not None:
        upstream = validated_ops_logs_upstream(ops_logs_upstream)
        req_directives = ("  limit_req zone=oasis7_ops_logs_req burst=2 nodelay;\n"
                          "  limit_req_status 429;\n") if ops_logs_req_zone else ""
        conn_directives = ("  limit_conn oasis7_ops_logs_conn 1;\n"
                           "  limit_conn_status 429;\n") if ops_logs_conn_zone else ""
        common_headers = (
            f"  proxy_pass {upstream};\n"
            "  proxy_set_header Host $host;\n"
            "  proxy_set_header X-Real-IP $remote_addr;\n"
            '  proxy_set_header X-Forwarded-For "";\n'
            '  proxy_set_header X-Forwarded-Host "";\n'
            "  proxy_set_header X-Forwarded-Proto https;\n"
            "  proxy_cache off;\n"
        )
        blocks.append(
            f"location = {OPS_LOG_SOURCES_URL} {{\n"
            '  if ($request_method != "GET") { return 405; }\n'
            + req_directives + common_headers + "  proxy_read_timeout 15s;\n}\n"
        )
        blocks.append(
            f"location = {OPS_LOG_DOWNLOAD_URL} {{\n"
            '  if ($request_method != "GET") { return 405; }\n'
            + req_directives + conn_directives + "  limit_rate 2m;\n" + common_headers
            + "  proxy_buffering off;\n  proxy_read_timeout 30s;\n  proxy_send_timeout 30s;\n}\n"
        )
    return "".join(blocks).encode()


def public_origin(value):
    u = urllib.parse.urlsplit(value)
    if u.scheme != "https" or not u.hostname or u.username or u.password or u.path not in ("", "/") or u.query or u.fragment:
        raise ValueError("public origin must be an HTTPS origin without credentials or path")
    return value.rstrip("/")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


class PublicSkillMismatch(ValueError):
    pass


@contextlib.contextmanager
def reload_verification_deadline():
    # urllib's timeout covers socket operations, not a slowly streaming body.
    # ECS activation is POSIX/main-thread only; do not steal an existing timer.
    if not hasattr(signal, "setitimer") or signal.getitimer(signal.ITIMER_REAL) != (0.0, 0.0):
        raise ValueError("reload verification requires an unused POSIX wall-clock timer")
    previous = signal.getsignal(signal.SIGALRM)
    def expired(_signum, _frame):
        raise TimeoutError("public Skill reload verification deadline exceeded")
    signal.signal(signal.SIGALRM, expired)
    try:
        signal.setitimer(signal.ITIMER_REAL, RELOAD_VERIFY_SECONDS)
        yield
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
        signal.signal(signal.SIGALRM, previous)


def wait_loopback_upstream(probe_addr, *, deadline=None):
    """Wait for local launcher listener readiness so startup 502s do not burn Nginx limit_req tokens."""
    while True:
        timeout = 2.0
        if deadline is not None:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("local launcher HTTP listener readiness deadline exceeded")
            timeout = min(1.0, remaining)
        try:
            with socket.create_connection(probe_addr, timeout=timeout):
                return
        except OSError as error:
            if deadline is None:
                raise
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("local launcher HTTP listener readiness deadline exceeded") from error
            time.sleep(min(0.25, remaining))


def verify(public, origin, *, after_reload=False, verify_ops_logs=False, ops_logs_probe_addr=None):
    with reload_verification_deadline() if after_reload else contextlib.nullcontext():
        deadline = time.monotonic() + RELOAD_VERIFY_SECONDS if after_reload else None
        verify_public_set(public, origin, deadline=deadline)
        if verify_ops_logs:
            if ops_logs_probe_addr is not None:
                wait_loopback_upstream(ops_logs_probe_addr, deadline=deadline)
            verify_ops_logs_route(origin, deadline=deadline)


def verify_public_set(public, origin, *, after_reload=False, deadline=None):
    origin = public_origin(origin)
    if deadline is None and after_reload:
        deadline = time.monotonic() + RELOAD_VERIFY_SECONDS
    # A reload is asynchronous: old workers can finish requests after systemctl
    # returns. Require one entire matching set within a fixed convergence window.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect)
    expected = {url: release_bytes(path) for url, path in public.items()}
    while True:
        try:
            for url, wanted in expected.items():
                timeout = 15
                if deadline is not None:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        raise TimeoutError("public Skill reload verification deadline exceeded")
                    timeout = min(3, remaining)
                with opener.open(origin + url, timeout=timeout) as response:
                    data = response.read(len(wanted) + 1)
                    if response.url != origin + url or response.status != 200:
                        raise ValueError("unexpected public Skill origin or status: " + url)
                    if data != wanted:
                        raise PublicSkillMismatch("public Skill differs from release: " + url)
            if deadline is not None and time.monotonic() > deadline:
                raise TimeoutError("public Skill reload verification deadline exceeded")
            break
        except (PublicSkillMismatch, urllib.error.HTTPError) as error:
            if deadline is None or (isinstance(error, urllib.error.HTTPError)
                                    and error.code not in (502, 503, 504)):
                raise
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("public Skill reload verification deadline exceeded") from error
            time.sleep(min(0.5, remaining))
    print("Public Skill, references, discovery page and manifest match the release")


def verify_ops_logs_route(origin, *, after_reload=False, deadline=None):
    target = public_origin(origin) + OPS_LOG_SOURCES_URL
    if deadline is None and after_reload:
        deadline = time.monotonic() + RELOAD_VERIFY_SECONDS
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect)
    while True:
        timeout = 15
        if deadline is not None:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("public ops logs reload verification deadline exceeded")
            timeout = min(3, remaining)
        try:
            with opener.open(target, timeout=timeout) as response:
                data = response.read(65537)
                if response.url != target or response.status != 200:
                    raise ValueError("unexpected public ops logs origin or status")
                headers = getattr(response, "headers", None)
                ctype = (headers.get("Content-Type", "") if headers is not None else "application/json")
                if not ctype.lower().startswith("application/json") or len(data) > 65536:
                    raise PublicSkillMismatch("public ops logs route did not return launcher JSON")
                try:
                    payload = json.loads(data.decode("utf-8"))
                except (UnicodeDecodeError, json.JSONDecodeError) as error:
                    raise PublicSkillMismatch("invalid JSON from public ops logs route") from error
                if not isinstance(payload, dict) or payload.get("ok") is not True or not isinstance(payload.get("sources"), list):
                    raise PublicSkillMismatch("unexpected public ops logs sources schema")
            if deadline is not None and time.monotonic() > deadline:
                raise TimeoutError("public ops logs reload verification deadline exceeded")
            break
        except urllib.error.HTTPError as error:
            try:
                body = error.read(4097) if error.fp is not None else b""
            finally:
                if error.fp is not None:
                    error.close()
            ctype = (error.headers.get("Content-Type", "") if error.headers else "").lower()
            if error.code in (401, 429) and ctype.startswith("application/json") and len(body) <= 4096:
                try:
                    payload = json.loads(body.decode("utf-8"))
                except (UnicodeDecodeError, json.JSONDecodeError):
                    payload = None
                if isinstance(payload, dict) and payload.get("ok") is False:
                    # Single-probe recognition avoids consuming the 5-attempt Bearer lockout budget.
                    if error.code == 401 and payload.get("error_code") == "unauthorized":
                        break
                    if (error.code == 429
                            and payload.get("error_code") in ("ip_rate_limited", "ip_locked_out")
                            and isinstance(payload.get("retry_after_secs"), int)):
                        break
            if error.code == 404 and ctype.startswith("text/plain") and body == b"Not Found":
                # Transitional/rollback compatibility with pre-ops-log launcher binaries behind Nginx.
                break
            if deadline is None or error.code not in (404, 429, 502, 503, 504):
                raise
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("public ops logs reload verification deadline exceeded") from error
            time.sleep(min(1.0 if error.code == 429 else 0.5, remaining))
        except PublicSkillMismatch as error:
            if deadline is None:
                raise
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("public ops logs reload verification deadline exceeded") from error
            time.sleep(min(0.5, remaining))
    print("Public ops logs route verified through Nginx")


def atomic_write(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as stream:
        temp = Path(stream.name)
        try:
            stream.write(data)
            stream.flush()
            os.fsync(stream.fileno())
            temp.chmod(0o644)
        except BaseException:
            temp.unlink(missing_ok=True)
            raise
    try:
        os.replace(temp, path)
    finally:
        temp.unlink(missing_ok=True)


def require_root_owned(paths):
    checked = set()
    for path in paths:
        for item in (path, *path.parents):
            if item in checked:
                continue
            checked.add(item)
            stat = item.lstat()
            if item.is_symlink() or stat.st_uid != 0 or stat.st_mode & 0o022:
                raise ValueError("publication path must be root-owned and not group/world writable: " + str(item))


@contextlib.contextmanager
def maintenance_lock(path, inherited_fd=None):
    """Reuse only a descriptor demonstrably holding this exact flock."""
    import fcntl
    import stat
    flags = os.O_RDWR | os.O_CREAT | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(path, flags, 0o600)
    try:
        identity = os.fstat(fd)
        if not stat.S_ISREG(identity.st_mode) or identity.st_nlink != 1:
            raise ValueError("maintenance lock must be a regular single-link file")
        if inherited_fd is None:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            yield fd
        else:
            inherited = os.fstat(inherited_fd)
            if (identity.st_dev, identity.st_ino) != (inherited.st_dev, inherited.st_ino):
                raise ValueError("inherited maintenance lock identity mismatch")
            # A separate open description must be blocked. Acquiring the passed
            # descriptor afterwards proves the conflicting lock belongs to it.
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                pass
            else:
                fcntl.flock(fd, fcntl.LOCK_UN)
                raise ValueError("inherited maintenance lock is not held")
            fcntl.flock(inherited_fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            yield inherited_fd
    finally:
        os.close(fd)


def activate(args, public):
    public_origin(args.origin)
    include = args.nginx_include.absolute()
    require_root_owned([*public.values(), args.release / "bin/oasis7_game_launcher", include])
    # Shared with the ECS operator; acquire before reading the previous config.
    with maintenance_lock(args.lock_file, getattr(args, "lock_fd", None)):
        pid = subprocess.check_output(["systemctl", "show", args.player_service, "-p", "MainPID", "--value"], text=True, timeout=3).strip()
        if not pid.isdigit() or int(pid) <= 0:
            raise ValueError("player service is not running")
        if sha256(Path(f"/proc/{pid}/exe").read_bytes()) != sha256((args.release / "bin/oasis7_game_launcher").read_bytes()):
            raise ValueError("running launcher does not match the selected release")
        if include.is_symlink() or not include.is_file():
            raise ValueError("bootstrap a regular nginx include before activation")
        config = subprocess.check_output(["nginx", "-T"], stderr=subprocess.STDOUT, text=True, timeout=6)
        if not re.search(r"^\s*include\s+" + re.escape(str(include)) + r"\s*;", config, re.M):
            raise ValueError("nginx does not include the managed Skill snippet")
        ops_plan = resolve_ops_logs_routing(pid, config, include)
        before = include.read_bytes()
        backup = include.with_name(include.name + ".previous")
        atomic_write(backup, before)
        try:
            atomic_write(
                include,
                nginx_config(
                    public,
                    ops_logs_upstream=ops_plan["upstream"],
                    ops_logs_req_zone=ops_plan["req_zone"],
                    ops_logs_conn_zone=ops_plan["conn_zone"],
                ),
            )
            subprocess.run(["nginx", "-t"], check=True, timeout=6)
            subprocess.run(["systemctl", "reload", "nginx"], check=True, timeout=6)
            verify(
                public,
                args.origin,
                after_reload=True,
                verify_ops_logs=ops_plan["verify_public"],
                ops_logs_probe_addr=ops_plan["probe_addr"],
            )
        except BaseException:
            atomic_write(include, before)
            subprocess.run(["nginx", "-t"], check=True, timeout=6)
            subprocess.run(["systemctl", "reload", "nginx"], check=True, timeout=6)
            raise
        print("Skill publication activated; previous snippet: " + str(backup))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("verify", "activate"))
    parser.add_argument("--release", type=Path, required=True)
    parser.add_argument("--expected-source", required=True)
    parser.add_argument("--origin", required=True)
    parser.add_argument("--nginx-include", type=Path)
    parser.add_argument("--player-service")
    parser.add_argument("--lock-fd", type=int, help="inherited descriptor holding the exact maintenance lock")
    parser.add_argument("--lock-file", type=Path, default=Path("/var/lib/oasis7-preview-updater/deploy.lock"))
    args = parser.parse_args()
    args.release, public = checked_release(args.release, args.expected_source)
    if args.command == "verify":
        verify(public, args.origin)
    else:
        if not args.nginx_include or not args.player_service:
            parser.error("activate requires --nginx-include and --player-service")
        activate(args, public)


if __name__ == "__main__":
    main()
