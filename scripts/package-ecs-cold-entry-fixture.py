"""Concrete isolated actual-binary DevLocal fixture for package-ecs-cold-entry-smoke."""
import http.client
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import ssl
import time
from urllib.parse import urlsplit


def write(root, name, value):
    path = root / name
    with path.open("x") as output:
        json.dump(value, output)
    os.chmod(path, 0o600)
    return str(path)


def port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def launcher_transport_args(identity_http_port, runtime_tcp_port, runtime_websocket_port):
    """Identity HTTP uses viewer-port; web-bind belongs to runtime WebSocket."""
    ports = (identity_http_port, runtime_tcp_port, runtime_websocket_port)
    if len(set(ports)) != 3 or any(not isinstance(value, int) or not 1 <= value <= 65535 for value in ports):
        raise ValueError("distinct actual fixture transport ports required")
    return ["--live-bind", "127.0.0.1:" + str(runtime_tcp_port),
            "--web-bind", "127.0.0.1:" + str(runtime_websocket_port),
            "--viewer-host", "127.0.0.1", "--viewer-port", str(identity_http_port)]


def hosted_startup_isolation(root):
    """Independent fixture-only legacy issuer; never a participant policy key."""
    issuer = root / "hosted-registration-issuer.key"
    with issuer.open("xb") as output:
        output.write(secrets.token_bytes(32))
    os.chmod(issuer, 0o600)
    return {
        "OASIS7_HOSTED_REGISTRATION_ISSUER_PRIVATE_KEY": issuer.read_bytes().hex(),
        "OASIS7_HOSTED_REGISTRATION_REPLAY_LEDGER_PATH": str(root / "hosted-registration-replay.json"),
        "OASIS7_HOSTED_PLAYER_SESSION_LEDGER_PATH": str(root / "hosted-player-sessions.json"),
    }



def private_goal_storage_environment(root):
    """Provision one private encrypted-store namespace, never reuse or overwrite."""
    root = Path(root).resolve(strict=True)
    directory = root / "private-goal-store"
    keyfile = root / "private-goal-key.bin"
    directory.mkdir(mode=0o700)
    descriptor = os.open(keyfile, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(descriptor, "wb") as output:
        output.write(secrets.token_bytes(32))
        output.flush()
        os.fsync(output.fileno())
    return {"OASIS7_PRIVATE_GOAL_DIR": str(directory),
            "OASIS7_PRIVATE_GOAL_KEY_FILE": str(keyfile)}


def _origin(value):
    if not isinstance(value, str) or not value or any(ord(c) <= 32 or ord(c) >= 127 for c in value):
        raise ValueError("fixture origin must be an ASCII HTTPS origin")
    try:
        parsed = urlsplit(value)
        port_number = parsed.port
    except ValueError as error:
        raise ValueError("fixture origin port invalid") from error
    host = parsed.hostname
    if (parsed.scheme != "https" or not host or parsed.path or parsed.query or parsed.fragment
            or parsed.username is not None or parsed.password is not None
            or (port_number is not None and (not 1 <= port_number <= 65535 or port_number == 443))
            or value != "https://" + parsed.netloc
            or ":" in host or host != host.lower() or len(host) > 253
            or all(c in "0123456789." for c in host)
            or any(not label or len(label) > 63 or label.startswith("-") or label.endswith("-")
                   or any(c not in "abcdefghijklmnopqrstuvwxyz0123456789-" for c in label)
                   for label in host.split("."))
            or parsed.netloc != host + (":" + str(port_number) if port_number is not None else "")):
        raise ValueError("fixture origin must contain only a canonical HTTPS DNS host and optional port")
    return parsed


def authority_binding(smoke, *, public_origin=None, rp_id=None, bootstrap_tls_port=None):
    """Resolve immutable public authority separately from the loopback TLS socket."""
    local = _origin(smoke.variables["origin"])
    if local.hostname != "localhost":
        raise ValueError("fixture bootstrap TLS certificate is for localhost")
    origin = smoke.variables["origin"] if public_origin is None else public_origin
    authority = _origin(origin)
    expected_rp = authority.hostname
    rp = expected_rp if rp_id is None else rp_id
    if rp != expected_rp or (public_origin is None and rp != "localhost"):
        raise ValueError("fixture RP must exactly match the authority origin host")
    selected_port = (local.port or 443) if bootstrap_tls_port is None else bootstrap_tls_port
    if type(selected_port) is not int or not 1 <= selected_port <= 65535:
        raise ValueError("fixture bootstrap TLS port invalid")
    return {"origin": origin, "rp_id": rp, "bootstrap_tls_host": "localhost",
            "bootstrap_tls_port": selected_port}


def claim_authority(root, binding):
    """A fresh root has one setup attempt; never rebind an initialized authority."""
    if any((root / name).exists() or (root / name).is_symlink()
           for name in ("preview", "node-keys", "identity.sqlite", "authorization.json")):
        raise RuntimeError("fixture setup requires a fresh authority root")
    try:
        descriptor = os.open(root / "fixture-authority.json", os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    except FileExistsError as error:
        raise RuntimeError("fixture authority already claimed; preserve its binding") from error
    with os.fdopen(descriptor, "w") as output:
        json.dump(binding, output)
        output.flush()
        os.fsync(output.fileno())


def wait_identity_bootstrap(smoke, binding):
    """Probe the trusted local TLS leaf; preserve the public Host without redirects."""
    context = ssl.create_default_context(cafile=str(smoke.root / "root.crt"))
    for _ in range(60):
        connection = None
        try:
            connection = http.client.HTTPSConnection(binding["bootstrap_tls_host"], binding["bootstrap_tls_port"],
                context=context, timeout=2)
            connection.request("GET", "/api/public/hosted-account/v2/capabilities",
                               headers={"Host": urlsplit(binding["origin"]).netloc})
            response = connection.getresponse()
            if response.status == 200 and json.loads(response.read(65537))["ok"] is True:
                return
        except (OSError, ValueError, KeyError, http.client.HTTPException):
            pass
        finally:
            if connection:
                connection.close()
        time.sleep(min(0.25, smoke.remaining()))
    raise RuntimeError("actual identity database bootstrap did not become ready")


def static_dir(bundle, root):
    # API-only smoke uses a separate empty static root. Never mask missing Web
    # files in a bundle that promises a Viewer, or add bytes to the sealed tree.
    manifest = json.loads((bundle / "manifest.json").read_text())
    if "web" in manifest.get("components", ["web"]):
        if not (bundle / "web-dist/index.html").is_file():
            raise RuntimeError("packaged Viewer unavailable")
        return bundle / "web-dist"
    external = root / "external-web"
    external.mkdir()
    return external


def fixture(smoke, bundle, probe_binary, *, public_origin=None, rp_id=None, bootstrap_tls_port=None):
    root = smoke.root
    bundle = Path(bundle).resolve()
    chain = str(bundle / "bin/oasis7_chain_runtime")
    launcher = str(bundle / "bin/oasis7_game_launcher")
    client = str(bundle / "bin/oasis7_game_client")
    for binary in (chain, launcher, client, probe_binary, str(bundle / "bin/oasis7_local_server")):
        if not Path(binary).is_file():
            raise RuntimeError("built actual fixture binary unavailable")
    binding = authority_binding(smoke, public_origin=public_origin, rp_id=rp_id,
                                bootstrap_tls_port=bootstrap_tls_port)
    claim_authority(root, binding)
    identity_http_port = smoke.fixture["identity_upstream"][1]
    ports = {identity_http_port, binding["bootstrap_tls_port"]}
    allocated = []
    while len(allocated) < 3:
        candidate = port()
        if candidate not in ports:
            ports.add(candidate)
            allocated.append(candidate)
    chain_port, runtime_tcp_port, runtime_websocket_port = allocated
    world_root = root / "preview"
    keys = root / "node-keys"
    keys.mkdir(mode=0o700)
    def command(argv):
        phases = {"provision-identity", "initialize-preview-world", "devlocal-participant", "--identity-snapshot-export"}
        if len(argv) > 1 and argv[1] in phases:
            smoke.stage = "fixture_" + argv[1].lstrip("-").replace("-", "_")
            if argv[1] == "devlocal-participant" and len(argv) > 2 and argv[2] in {"inspect-head", "prepare", "finalize"}:
                smoke.stage += "_" + argv[2].replace("-", "_")
        else:
            smoke.stage = "fixture_tls_key_generation"
        if smoke.command(argv)[0]:
            raise RuntimeError("actual fixture setup command failed; inspect private process log")
    command([chain, "provision-identity", "--config-dir", str(keys), "--node-id", "cold-entry-smoke"])
    command([chain, "initialize-preview-world", "--root", str(world_root), "--world-id", "cold-entry-smoke",
             "--node-id", "cold-entry-smoke", "--key-dir", str(keys), "--genesis-nonce", secrets.token_hex(32),
             "--status-bind", "127.0.0.1:" + str(chain_port)])
    public = json.loads((world_root / "viewer.public.json").read_text())
    world, service = public["world"], public["service_public_key"]
    namespace = {"service_id": "cold-entry-smoke", "environment_id": "isolated-test", "instance_epoch": "1"}
    origin = binding["origin"]
    identity_db = root / "identity.sqlite"
    environment = {
        "OASIS7_HOSTED_IDENTITY_V2_ENABLED": "1", "OASIS7_HOSTED_ACCOUNT_REGISTRATION_ENABLED": "1",
        "OASIS7_HOSTED_MACHINE_REGISTRATION_ENABLED": "1", "OASIS7_HOSTED_ACCOUNT_STORE_BACKEND": "file",
        "OASIS7_HOSTED_WEBAUTHN_RP_ID": binding["rp_id"], "OASIS7_HOSTED_WEBAUTHN_ORIGINS": origin,
        "OASIS7_HOSTED_IDENTITY_SQLITE_PATH": str(identity_db), "OASIS7_HOSTED_IDENTITY_SESSION_KEY": secrets.token_hex(32),
        "OASIS7_HOSTED_IDENTITY_SERVICE_ID": namespace["service_id"], "OASIS7_HOSTED_IDENTITY_ENVIRONMENT": namespace["environment_id"],
        "OASIS7_HOSTED_IDENTITY_INSTANCE_EPOCH": "1", "OASIS7_HOSTED_WORLD_IDENTITY_SCOPE": "cold-entry-fixture-scope",
        "OASIS7_HOSTED_IDENTITY_TRUST_LOOPBACK_PROXY": "1", "OASIS7_HOSTED_PARTICIPANT_ENTRY_ENABLED": "0",
        "OASIS7_LOCAL_SERVER_BIN": str(bundle / "bin/oasis7_local_server"),
    }
    environment.update(hosted_startup_isolation(root))
    smoke.env.update(environment)
    if binding["rp_id"] != "localhost" and smoke.env.get("SSL_CERT_FILE") == str(root / "root.crt"):
        smoke.env.pop("SSL_CERT_FILE")
    # Reuse genuine initializer-produced consumer credentials without printing.
    import shlex
    for line in (world_root / "private/viewer.env").read_text().splitlines():
        if line.strip() and not line.lstrip().startswith("#"):
            key, raw = line.removeprefix("export ").split("=", 1)
            smoke.env[key] = shlex.split(raw)[0] if shlex.split(raw) else ""
    # Private goals and task contexts use the formal opt-in store. Keep these
    # sibling paths outside preview world/records/CAS, and reuse the same key
    # for the bootstrap and authorized real-service starts.
    smoke.env.update(private_goal_storage_environment(root))
    chain_args = [chain, "--node-id", "cold-entry-smoke", "--world-id", world["world_id"],
        "--config", str(keys / "node-keypair.toml"), "--runtime-root", str(world_root / "node"),
        "--execution-world-dir", str(world_root / "world"), "--execution-records-dir", str(world_root / "records"),
        "--storage-root", str(world_root / "store"), "--execution-bridge-state", str(world_root / "state.json"),
        "--replication-root", str(world_root / "runtime-replication"), "--status-bind", "127.0.0.1:" + str(chain_port),
        "--storage-profile", "dev_local", "--node-role", "sequencer", "--p2p-user-mode", "private_safe",
        "--chain-local-standalone-test", "--node-validator", "cold-entry-smoke:100",
        "--replication-network-listen", "/ip4/127.0.0.1/tcp/0"]
    launcher_args = [launcher, "--deployment-mode", "hosted_public_join", "--chain-disable",
        "--chain-world-id", world["world_id"], "--chain-status-bind", "127.0.0.1:" + str(chain_port),
        "--chain-execution-world-dir", str(world_root / "world"), "--chain-link-policy", "enforcing",
        "--viewer-static-dir", str(static_dir(bundle, root)), "--no-auto-play", "--no-open-browser"]
    launcher_args += launcher_transport_args(identity_http_port, runtime_tcp_port, runtime_websocket_port)
    smoke.stage = "fixture_identity_database_bootstrap"
    original_servers = [smoke.command(chain_args, start=True), smoke.command(launcher_args, start=True)]
    wait_identity_bootstrap(smoke, binding)
    for process in reversed(original_servers):
        try:
            os.killpg(process.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        process.wait(timeout=5)
    key_public = []
    for role in ("issuer", "operator"):
        command(["openssl", "genpkey", "-algorithm", "Ed25519", "-out", str(root / (role + ".pem"))])
        command(["openssl", "pkey", "-in", str(root / (role + ".pem")), "-outform", "DER", "-out", str(root / (role + ".der"))])
        command(["openssl", "pkey", "-in", str(root / (role + ".pem")), "-pubout", "-outform", "DER", "-out", str(root / (role + ".pub"))])
        seed = (root / (role + ".der")).read_bytes()[-32:]
        (root / (role + ".key")).write_bytes(seed)
        os.chmod(root / (role + ".key"), 0o600)
        key_public.append((root / (role + ".pub")).read_bytes()[-32:].hex())
    issuer, operator = key_public
    config = {"world": world, "world_directory": str(world_root / "world"), "origin_root": str(world_root),
        "execution_records_directory": str(world_root / "records"), "storage_root": str(world_root / "store"),
        "node_id": "cold-entry-smoke", "node_key_directory": str(keys), "service_public_key": service,
        "operator_public_key": operator, "identity_namespace": namespace, "world_identity_scope": "cold-entry-fixture-scope"}
    source = write(root, "tool-source.json", config)
    head = root / "canonical-head.json"
    command([chain, "devlocal-participant", "inspect-head", "--config", source, "--output", str(head)])
    config["expected_head"] = json.loads(head.read_text())
    tool = write(root, "tool.json", config)
    command([chain, "devlocal-participant", "prepare", "--config", tool, "--output", str(root / "prepared.json")])
    export = write(root, "export-request.json", {"identity_namespace": {"identity_service_id": namespace["service_id"], "environment_id": namespace["environment_id"]},
        "rp_config": {"rp_id": binding["rp_id"], "allowed_origins": [origin], "version": 1, "identity_instance_epoch": 1}})
    command([launcher, "--identity-snapshot-export", str(identity_db), export, str(root / "snapshot.json")])
    policy = write(root, "policy.json", {"api_rev": 1, "world_id": world["world_id"], "genesis_digest": world["genesis_digest"],
        "identity_namespace": namespace, "issuer_public_key": issuer, "generation": 1, "enabled": True,
        "max_grant_ticks": 256, "max_participants": 10, "registry_complete": True})
    entries = write(root, "entries.json", [])
    command([chain, "devlocal-participant", "finalize", "--config", tool, "--prepared", str(root / "prepared.json"),
        "--identity-snapshot", str(root / "snapshot.json"), "--policy", policy, "--entries", entries,
        "--issuer-key", str(root / "issuer.key"), "--operator-key", str(root / "operator.key"), "--output", str(root / "authorization.json")])
    # cli_participant_authority::validate rejects every explicit replication
    # listener, including loopback, once local operator authority is enabled.
    # Keep the original bootstrap startup unchanged; the authorized startup is
    # the isolated single-node path and carries no replication listen argument.
    listen_index = chain_args.index("--replication-network-listen")
    del chain_args[listen_index:listen_index + 2]
    chain_args += ["--devlocal-participant-origin-root", str(world_root), "--devlocal-participant-operator-public-key", operator,
                   "--devlocal-participant-policy-file", str(root / "authorization.json")]
    smoke.env.update({"OASIS7_HOSTED_PARTICIPANT_ENTRY_ENABLED": "1", "OASIS7_HOSTED_OWNER_CONTROL_ENABLED": "1",
        "OASIS7_HOSTED_EXECUTOR_CONTROL_ENABLED": "1", "OASIS7_HOSTED_PARTICIPANT_ENTRY_TRUST": json.dumps({"endpoint": "http://127.0.0.1:" + str(chain_port), "service_public_key": service, "world": world}),
        "OASIS7_HOSTED_PARTICIPANT_ISSUER_PRIVATE_KEY": (root / "issuer.key").read_bytes().hex()})
    identity = {"endpoint": origin, "identity_service_id": namespace["service_id"], "environment_id": namespace["environment_id"],
        "audience": origin, "state_directory": str(root / "login-vault")}
    smoke.variables["origin"] = origin
    return {"client_binary": client, "setup_commands": [], "server_commands": [chain_args, launcher_args],
        "restart_committed_chain": True,
        "initial_prepared": str(root / "prepared.json"), "canonical_probe": [probe_binary, str(root / "orchestration"), str(root / "executor-config/executor.json")],
        "binding_response_path": "/api/public/hosted-account/v2/entry-owner/control", "plan_template": {"owner_approved": True,
        "entry": {"identity": identity, "identity_instance_epoch": "1", "world": world, "trusted_world_service_key": service, "owner_state_directory": str(root / "owner-vault")},
        "orchestration_directory": str(root / "orchestration"), "executor_vault_directory": str(root / "executor-vault"),
        "executor_state_directory": str(root / "executor-state"), "executor_config_directory": str(root / "executor-config"),
        "display_name": "Actual cold entry fixture", "starter": "claim", "executor_id": "smoke-executor",
        "delegation_generation": "1", "delegation_nonce": "1", "goal": {"goal_text": "Move once and verify the canonical result", "soft_constraints": []}}}
