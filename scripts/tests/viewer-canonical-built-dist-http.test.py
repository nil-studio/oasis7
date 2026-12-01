#!/usr/bin/env python3
"""Check the real compiled canonical Viewer dist over an actual loopback HTTP server.

Run only after the trusted Viewer release build and explicit canonical-only
copy/manifest conversion; fixture-only HTTP checks cannot replace this test.
"""
from __future__ import annotations

import argparse
import functools
import json
import threading
import urllib.error
import urllib.request
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

CANONICAL_ASSETS = (
    "index.html",
    "viewer.html",
    "viewer.js",
    "viewer_first_agent_claim_evidence.html",
    "viewer_base.css",
    "viewer_base_tokens.css",
    "viewer_terminal_shell.css",
    "favicon.ico",
    "pixel-world-bridge/pixel_world_bridge.js",
    "browser-game-client/oasis7_browser_game_client.js",
    "browser-game-client/oasis7_browser_game_client_bg.wasm",
)
RETIRED_ALIASES = (
    "software_safe.html",
    "software_safe.js",
    "software_safe_first_agent_claim_evidence.html",
)


class SilentHandler(SimpleHTTPRequestHandler):
    def log_message(self, format, *args):  # noqa: A002
        pass


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, msg, headers, newurl):
        return None


def require(condition: bool, reason: str) -> None:
    if not condition:
        raise AssertionError(reason)


def check_dist(dist: Path) -> None:
    require(dist.is_dir(), f"missing compiled Viewer dist: {dist}")
    manifest_file = dist / ".oasis7-viewer-dist-manifest.json"
    manifest = json.loads(manifest_file.read_text(encoding="utf-8"))
    inventory = manifest.get("distFiles")
    require(isinstance(inventory, dict) and bool(inventory),
            "compiled canonical dist has no file inventory")
    paths = [path for path in dist.rglob("*") if path.is_file() or path.is_symlink()]
    symlinks = sorted(path.relative_to(dist).as_posix()
                      for path in paths if path.is_symlink())
    require(not symlinks, f"compiled canonical dist contains symlinks: {symlinks}")
    actual = {path.relative_to(dist).as_posix()
              for path in paths if path != manifest_file}
    require(actual == set(inventory),
            f"canonical inventory differs: extra={sorted(actual - set(inventory))}, "
            f"missing={sorted(set(inventory) - actual)}")

    for name in CANONICAL_ASSETS:
        data = (dist / name).read_bytes()
        require(bool(data), f"compiled canonical asset is empty: {name}")
        require(inventory.get(name, {}).get("size") == len(data),
                f"compiled canonical manifest size mismatch: {name}")
    wasm_name = "browser-game-client/oasis7_browser_game_client_bg.wasm"
    require((dist / wasm_name).read_bytes().startswith(b"\0asm\x01\0\0\0"),
            "real browser game client WASM is not a valid compiled module")
    require(b'./viewer.js' in (dist / "index.html").read_bytes(),
            "canonical index does not reference viewer.js")
    require((dist / "index.html").read_bytes() == (dist / "viewer.html").read_bytes(),
            "compiled index/viewer entrypoints are not the same canonical page")
    claim = (dist / "viewer_first_agent_claim_evidence.html").read_text(encoding="utf-8")
    require('src="./viewer.html?' in claim and "software_safe.html" not in claim,
            "compiled claim fixture points to a retired/other Web entry")

    for alias in RETIRED_ALIASES:
        for suffix in ("", ".gz", ".br"):
            name = alias + suffix
            require(name not in actual and not (dist / name).is_symlink(),
                    f"retired alias remains in compiled dist: {name}")

    opener = urllib.request.build_opener(NoRedirect())
    handler = functools.partial(SilentHandler, directory=str(dist))
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        base_url = f"http://127.0.0.1:{server.server_port}"
        try:
            for name in ("", *CANONICAL_ASSETS):
                expected = (dist / (name or "index.html")).read_bytes()
                with opener.open(base_url + "/" + name, timeout=5) as response:
                    require(response.status == 200,
                            f"canonical HTTP route {name!r} returned {response.status}")
                    require(response.read() == expected,
                            f"canonical HTTP route {name!r} differs from compiled bytes")
            for alias in RETIRED_ALIASES:
                for suffix in ("", ".gz", ".br"):
                    name = alias + suffix
                    try:
                        with opener.open(base_url + "/" + name, timeout=5) as response:
                            raise AssertionError(
                                f"retired compiled Viewer URL served HTTP {response.status}: {name}"
                            )
                    except urllib.error.HTTPError as error:
                        require(error.code == 404,
                                f"retired compiled Viewer URL returned {error.code}: {name}")
        finally:
            server.shutdown()
            worker.join(timeout=5)
    print("viewer canonical compiled dist HTTP smoke: OK "
          "(12 canonical 200 + 9 retired 404, real bytes/WASM/manifest)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dist", type=Path, required=True)
    args = parser.parse_args()
    check_dist(args.dist.resolve())
