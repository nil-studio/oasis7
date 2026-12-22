#!/usr/bin/env python3
"""Provision one new, private Linux gateway from a trusted local installation."""

import argparse
import hashlib
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import tempfile


def digest(path, limit):
    if path.is_symlink() or not path.is_file() or not 0 < path.stat().st_size <= limit:
        raise ValueError(f"invalid installation file: {path}")
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def provision(args):
    host, port = args.bind.rsplit(":", 1)
    ip = ipaddress.ip_address(host.strip("[]"))
    if (host not in ("127.0.0.1", "[::1]") or not 0 < int(port) <= 65535
            or int(port) == 443 or str(int(port)) != port):
        raise ValueError("expected 127.0.0.1 or [::1] and a stable port other than 443")
    for name in (args.world_id, args.node_id):
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,63}", name):
            raise ValueError("invalid node or world id")
    client = args.viewer_static_dir / "browser-game-client"
    manifest = dict(
        world_id=args.world_id, node_id=args.node_id, bind=args.bind,
        service_seed=secrets.token_hex(32),
        worker_sha256=digest(args.worker, 256 << 20),
        module_sha256=digest(client / "oasis7_browser_game_client.js", 1 << 20),
        wasm_sha256=digest(client / "oasis7_browser_game_client_bg.wasm", 16 << 20),
    )
    root = args.world_dir.absolute()
    root.mkdir(mode=0o700)
    # A per-installation CA signs just one loopback leaf. Discard its signing
    # key before publishing the configuration. Never mutate OS/browser trust.
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        def openssl(*command):
            subprocess.run(["openssl", *command], cwd=tmp, check=True, timeout=10)

        openssl("req", "-new", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes",
                "-subj", "/CN=oasis7 local " + secrets.token_hex(8),
                "-days", "3650", "-addext", "basicConstraints=critical,CA:TRUE,pathlen:0",
                "-addext", "keyUsage=critical,keyCertSign", "-keyout", "ca.key",
                "-out", root / "local-ca.pem")
        openssl("req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-subj", "/CN=localhost",
                "-keyout", "leaf.key", "-out", "leaf.csr")
        (Path(tmp) / "extensions").write_text(
            f"subjectAltName=IP:{ip}\nbasicConstraints=critical,CA:FALSE\n"
            "keyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\n")
        openssl("x509", "-req", "-in", "leaf.csr", "-CA", root / "local-ca.pem",
                "-CAkey", "ca.key", "-set_serial", "1", "-days", "365",
                "-extfile", "extensions", "-outform", "DER", "-out", root / "tls.der")
        openssl("pkcs8", "-topk8", "-nocrypt", "-in", "leaf.key", "-outform", "DER",
                "-out", root / "tls-key.der")
    (root / "uninitialized").touch(mode=0o600, exist_ok=False)
    with open(root / "gateway.json", "x", opener=lambda path, flags: os.open(path, flags, 0o600)) as f:
        json.dump(manifest, f)
    print(f"Private configuration: {root / 'gateway.json'}")
    print(f"Review and trust {root / 'local-ca.pem'} in the dedicated browser profile before launch.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("world-dir", "worker", "viewer-static-dir"):
        parser.add_argument("--" + option, type=Path, required=True)
    parser.add_argument("--world-id", required=True)
    parser.add_argument("--node-id", required=True)
    parser.add_argument("--bind", default="127.0.0.1:4173")
    provision(parser.parse_args())
