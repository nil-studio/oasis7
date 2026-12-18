#!/usr/bin/env python3
"""Observe existing Preview services and signed world reads for deployment health."""
import argparse
import contextlib
import json
import re
from pathlib import Path
import subprocess
import sys
import time
import urllib.parse
import urllib.request
import urllib.error
from ecs_preview_update import binding, digest, load_config, module, preflight, trusted_path


def verify_web_bytes(path, expected, actual, identity):
    if path.suffix != ".html":
        if actual != expected:
            raise ValueError("public Web bytes do not match selected release")
        return
    # static_http.rs injects this one data node into HTML. Compare the entire
    # remaining document; never discard arbitrary scripts or versioned assets.
    pattern = rb'<script id="oasis7-viewer-runtime-config" type="application/json">([^<]*)</script>'
    matches = list(re.finditer(pattern, actual))
    if len(matches) != 1:
        raise ValueError("public HTML runtime configuration must be unique")
    runtime = json.loads(matches[0].group(1))
    if runtime.get("deploymentMode") != "hosted_public_join":
        raise ValueError("public HTML deployment mode mismatch")
    from urllib.parse import urlsplit
    endpoint = urlsplit(runtime.get("viewerWsEndpoint", ""))
    if endpoint.scheme != "wss" or not endpoint.hostname or endpoint.username or endpoint.password or endpoint.fragment:
        raise ValueError("public HTML runtime endpoint is not secure")
    browser = runtime.get("browserGameClient")
    if browser is not None and (browser.get("servicePublicKey") != identity.get("service_public_key") or browser.get("world") != {"world_id": identity.get("world_id"), "genesis_digest": identity.get("genesis_hash")}):
        raise ValueError("public HTML browser world trust differs from original identity")
    if "orthogonalContinue" in runtime:
        # Continue bypasses the participant proxy. Its public pins must still
        # match this deployment and may never supply a route or private upstream.
        service = identity.get("service_public_key")
        world = {"world_id": identity.get("world_id"), "genesis_digest": identity.get("genesis_hash")}
        if (not isinstance(service, str) or not re.fullmatch(r"[0-9a-f]{64}", service)
                or not all(isinstance(value, str) and value.strip() for value in world.values())
                or runtime["orthogonalContinue"] != {"servicePublicKey": service, "world": world}):
            raise ValueError("public HTML Continue trust differs from original identity")
    if path.name == "index.html":
        marker = expected.find(b".well-known/trunk/ws")
        if marker >= 0:
            start = expected.rfind(b"<script", 0, marker)
            end = expected.find(b"</script>", marker)
            if start >= 0 and end >= 0:
                expected = expected[:start] + expected[end + len(b"</script>"):]
    if re.sub(pattern, b"", actual) != expected:
        raise ValueError("public HTML bytes differ beyond the launcher runtime data node")


def public_web_resource(path):
    # These are package metadata, generated declarations, transport sidecars
    # and dedicated self-test pages; the public proxy deliberately excludes them.
    return ("skills" not in path.parts and path.name != ".oasis7-viewer-dist-manifest.json"
            and not path.name.endswith((".d.ts", ".gz"))
            and path.name not in {"viewer_first_agent_claim_evidence.html",
                                  "software_safe_first_agent_claim_evidence.html"})



CANONICAL_VIEWER_ASSETS = (
    "index.html", "viewer.html", "viewer.js", "viewer_first_agent_claim_evidence.html",
    "viewer_base.css", "viewer_base_tokens.css", "viewer_base_layout.css",
    "viewer_base_components.css", "viewer_terminal_shell.css",
    "viewer_terminal_shell_base.css", "viewer_terminal_shell_panels.css",
    "favicon.ico", "pixel-world-bridge/pixel_world_bridge.js",
    "browser-game-client/oasis7_browser_game_client.js",
    "browser-game-client/oasis7_browser_game_client_bg.wasm",
)
RETIRED_VIEWER_ROUTES = (
    "software_safe.html", "software_safe.js",
    "software_safe_first_agent_claim_evidence.html",
)


def verify_canonical_only_web(web, fetch):
    """Fail closed if local bytes or the served release still advertise old routes."""
    for name in CANONICAL_VIEWER_ASSETS:
        path = web / name
        if path.is_symlink() or not path.is_file():
            raise ValueError("canonical-only preview missing Viewer asset: " + name)
    # Reused releases can contain precompressed aliases even when the original
    # route has been removed. Check both local bytes and explicit public URLs.
    retired_paths = tuple(name + suffix for name in RETIRED_VIEWER_ROUTES
                          for suffix in ("", ".gz", ".br"))
    for name in retired_paths:
        path = web / name
        if path.is_symlink() or path.exists():
            raise ValueError("canonical-only preview retains local legacy route: " + name)
    for name in retired_paths:
        try:
            fetch("/" + name)
        except urllib.error.HTTPError as error:
            if error.code in (404, 410):
                continue
            raise ValueError(f"canonical-only preview legacy URL {name} returned HTTP {error.code}") from error
        raise ValueError("canonical-only preview still serves legacy URL: " + name)


def verify_canonical_public_root(web, fetch, identity):
    """The public origin root must serve this exact Viewer, not another site."""
    index = web / "index.html"
    if index.is_symlink() or not index.is_file():
        raise ValueError("canonical-only preview root index is not a regular file")
    # The selected server may inject only its identity-bound runtime node.
    # The no-redirect opener used by verify() rejects a root 301/302 handoff.
    verify_web_bytes(index, index.read_bytes(), fetch("/"), identity)


def verify_public_web_snapshot(web, fetch, identity, *, canonical_only):
    """Verify the exact chosen public Web resources at this observation instant."""
    if canonical_only:
        verify_canonical_only_web(web, fetch)
        verify_canonical_public_root(web, fetch, identity)
    for path in sorted(web.rglob("*")):
        if path.is_file() and public_web_resource(path.relative_to(web)):
            url = "/" + urllib.parse.quote(path.relative_to(web).as_posix(), safe="/")
            verify_web_bytes(path, path.read_bytes(), fetch(url), identity)


def signed_sample(client, device, identity):
    result = subprocess.run([str(client), "--config", str(device), "capabilities"],
                            check=True, timeout=15, text=True, capture_output=True)
    value = json.loads(result.stdout)
    tick = value.get("logical_tick")
    if value.get("api_revision") != 1 or type(tick) is not int or tick < 0:
        raise ValueError("signed client did not return a verified canonical world tick")
    return {"timestamp": time.monotonic(), "world_tick": tick,
            "identity": identity, "signed_world": True}


def descendants(pid):
    result = {pid}
    # Read parent identity from /proc stat without splitting the process name.
    parents = {}
    for path in Path("/proc").glob("[0-9]*/stat"):
        try:
            fields = path.read_text().rsplit(")", 1)[1].split()
            parents[int(path.parent.name)] = int(fields[1])
        except (OSError, ValueError, IndexError):
            continue
    while True:
        extra = {child for child, parent in parents.items() if parent in result}
        if extra <= result:
            return result
        result |= extra


def verify_viewer_child(player, pid, proc=Path("/proc")):
    viewer_hash = digest(player / "bin/oasis7_local_server")
    for child in descendants(pid) - {pid}:
        process = proc / str(child)
        try:
            with (process / "cmdline").open("rb") as command:
                argv = command.read(8192).split(b"\0", 2)
            if len(argv) == 3 and argv[1] == b"--profile=viewer" and digest(process / "exe") == viewer_hash:
                return
        except FileNotFoundError:
            continue
    raise ValueError("running Viewer profile child bytes do not match the player release")


def verify(request, config, device, *, canonical_only=False):
    trusted_path(device)
    original = json.loads(device.read_text())
    identity = {"world_id": original["world_id"], "genesis_hash": original["genesis_digest"],
                "service_public_key": original["service_public_key"], "identity": original["agent_id"]}
    if request.get("identity") != identity or identity != config["world_identity"]:
        raise ValueError("configured signed device does not match the original world/read identity")
    if request.get("mode") == "rollback-safety":
        # We cannot infer write compatibility from process/API availability.
        return {"nonce": request["nonce"], "identity": identity, "chain_write_status": "unknown"}
    preflight(config)
    components = {k: binding(v["path"]) for k, v in config["components"].items()}
    if components != request.get("components"):
        raise ValueError("actual component bytes differ from the deployment request")
    player = Path(components["player"]["release"])
    pid = int(subprocess.check_output(["systemctl", "show", config["components"]["player"]["service"], "-p", "MainPID", "--value"], text=True, timeout=3))
    verify_viewer_child(player, pid)
    skills = module("package-ecs-skills")
    origin = skills.public_origin(config["skill"]["origin"])
    opener = urllib.request.build_opener(skills.NoRedirect())
    def fetch(path):
        with opener.open(origin + path, timeout=15) as response:
            return response.read()
    admission = json.loads(fetch("/api/public/player-session/admission"))
    if admission.get("ok") is not True or admission.get("deployment_mode") != "hosted_public_join" or admission.get("admission", {}).get("runtime_probe_status") != "ok":
        raise ValueError("public admission/API verification failed")
    # Verify exact public Web bytes, including versioned assets. No URL, command,
    # credentials or allowlist is accepted from the remote release manifest.
    web = Path(components["web"]["path"])
    verify_public_web_snapshot(web, fetch, identity, canonical_only=canonical_only)
    _, public = skills.checked_release(player, components["player"]["source_sha"])
    skills.verify(public, origin)
    client = player / "bin/oasis7_game_client"
    samples = [signed_sample(client, device, identity)]
    started = samples[0]["timestamp"]
    for offset in (20, 40, 60):
        time.sleep(max(0, started + offset - time.monotonic()))
        samples.append(signed_sample(client, device, identity))
    # Capture final bytes and process state too; a concurrent exit/change cannot
    # inherit the initial successful observations.
    preflight(config)
    if {k: binding(v["path"]) for k, v in config["components"].items()} != components:
        raise ValueError("components changed during the health observation")
    if canonical_only:
        # A Preview proxy/CDN may change during the 60-second signed-world
        # observation. Reject stale initial HTTP evidence before reporting
        # healthy: recheck root identity, all public assets and retired URLs.
        verify_public_web_snapshot(web, fetch, identity, canonical_only=True)
    return {"nonce": request["nonce"], "identity": identity, "components": components,
            "checks": dict.fromkeys(("api", "web", "skill", "signed_world"), True),
            "samples": samples, "chain_write_status": "unknown"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--device", required=True, type=Path)
    parser.add_argument("--canonical-only", action="store_true",
                        help="opt-in: verify complete canonical assets and public legacy URL absence")
    args = parser.parse_args()
    with contextlib.redirect_stdout(sys.stderr):
        evidence = verify(json.load(sys.stdin), load_config(args.config), args.device,
                          canonical_only=args.canonical_only)
    print(json.dumps(evidence))


if __name__ == "__main__":
    main()
