//! One installed, pinned local service. The launcher's stdout pipe never
//! carries private signing keys. Browser enrollment precedes writer creation.
use ed25519_dalek::SigningKey;
use oasis7_chain_http_host::{
    GatewayError, LocalServerError, LocalWorker, StageS1Local, run_stage_s1_local,
    stage_s1_local_identity,
};
use oasis7_runtime_world_host::bootstrap::FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID as AGENT;
use oasis7_world_service::orthogonal_blob_data_http::NativeTlsProfile;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
use zeroize::Zeroizing;

const PLAYER: &str = "local-player";
static STOP: AtomicBool = AtomicBool::new(false);
macro_rules! web {
    ($file:literal) => {
        include_bytes!(concat!(
            "../../../../oasis7_viewer/software_safe_src/",
            $file
        ))
        .as_slice()
    };
}
#[path = "enrollment.rs"]
mod enrollment;
const IDENTITY: &[u8] = web!("browser_game_identity.js");
const CONFIG: &[u8] = web!("local_gateway_config.js");

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Installation {
    world_id: String,
    node_id: String,
    bind: SocketAddr,
    service_seed: String,
    worker_sha256: String,
    module_sha256: String,
    wasm_sha256: String,
}

fn read(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    bounded(&regular(path)?, limit)
}
fn regular(path: &Path) -> Result<File, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("open {}: {e}", path.display()))?;
    if !file.metadata().map_err(storage)?.is_file() {
        return Err("expected regular file".into());
    }
    Ok(file)
}
fn bounded(file: &File, limit: u64) -> Result<Vec<u8>, String> {
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || !(1..=limit).contains(&meta.len()) {
        return Err("invalid local file".into());
    }
    let mut data = Vec::with_capacity(meta.len() as usize);
    file.take(meta.len() + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() as u64 != meta.len() {
        return Err("changing local file".into());
    }
    Ok(data)
}

fn key(hex: &str) -> Result<[u8; 32], String> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(hex, &mut bytes).map_err(|_| "invalid key or digest")?;
    Ok(bytes)
}

fn pinned(path: &Path, limit: u64, expected: &str) -> Result<Vec<u8>, String> {
    let data = read(path, limit)?;
    if <[u8; 32]>::from(Sha256::digest(&data)) != key(expected)? {
        return Err("browser module digest mismatch".into());
    }
    Ok(data)
}

fn publish(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    File::open(path.parent().unwrap())?.sync_all()
}

fn storage(e: io::Error) -> String {
    format!("local gateway I/O: {e}")
}

pub(super) fn run(args: &[String]) -> Result<(), LocalServerError> {
    if !matches!(args.len(), 10..=13)
        || args[0] != "--world-dir"
        || args[2] != "--node-id"
        || args[4] != "--node-config"
        || args[6] != "--bind"
        || args[8] != "--viewer-static-dir"
    {
        return Err("usage: oasis7_local_server [--profile=local] --world-dir DIR --node-id ID --node-config DIR/gateway.json --bind IP:PORT --viewer-static-dir WEB [--managed] [--world-id ID]".into());
    }
    let root = Path::new(&args[1]);
    let config = Path::new(&args[5]);
    let managed = args.get(10).is_some_and(|v| v == "--managed");
    let extra = &args[10 + usize::from(managed)..];
    let meta = root.symlink_metadata().map_err(storage)?;
    // SAFETY: geteuid has no arguments or preconditions.
    if !meta.is_dir()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
        || !root.is_absolute()
        || root.canonicalize().map_err(storage)? != root
        || config != root.join("gateway.json")
    {
        return Err("require a dedicated private gateway directory and its configuration".into());
    }
    let lock = regular(config)?;
    lock.try_lock()
        .map_err(|e| LocalServerError::WorldWriterLock(e.to_string()))?;
    let raw = Zeroizing::new(bounded(&lock, 8192)?);
    let mut pin: Installation =
        serde_json::from_slice(&raw).map_err(|_| "invalid gateway installation")?;
    if args[3] != pin.node_id
        || args[7] != pin.bind.to_string()
        || !(extra.is_empty()
            || (extra.len() == 2 && extra[0] == "--world-id" && extra[1] == pin.world_id))
        || !matches!(pin.bind.ip().to_string().as_str(), "127.0.0.1" | "::1")
        || matches!(pin.bind.port(), 0 | 443)
    {
        return Err("local gateway installation pin mismatch".into());
    }
    let secret = Zeroizing::new(std::mem::take(&mut pin.service_seed));
    let signer = SigningKey::from_bytes(&Zeroizing::new(key(&secret)?));
    let service = signer.verifying_key().to_bytes();
    let worker = std::env::current_exe()
        .map_err(storage)?
        .with_file_name("oasis7-wasm-worker");
    let worker_digest = key(&pin.worker_sha256)?;
    let client = Path::new(&args[9]).join("browser-game-client");
    let worker = LocalWorker::open(&worker, worker_digest)?;
    let module = pinned(
        &client.join("oasis7_browser_game_client.js"),
        1 << 20,
        &pin.module_sha256,
    )?;
    let wasm = pinned(
        &client.join("oasis7_browser_game_client_bg.wasm"),
        16 << 20,
        &pin.wasm_sha256,
    )?;
    let leaf = CertificateDer::from(read(&root.join("tls.der"), 8192)?);
    let private = PrivatePkcs8KeyDer::from(read(&root.join("tls-key.der"), 4096)?);
    let tls = NativeTlsProfile::new(
        vec![leaf.clone()],
        private.clone_key().into(),
        vec![b"h2".to_vec(), b"http/1.1".to_vec()],
    )
    .map_err(|_| "invalid gateway TLS identity")?;
    let listener = TcpListener::bind(pin.bind).map_err(storage)?;
    listener.set_nonblocking(true).map_err(storage)?;
    ctrlc::set_handler(|| STOP.store(true, Ordering::Release)).map_err(|e| e.to_string())?;
    if managed {
        thread::Builder::new()
            .name("gateway-parent".into())
            .spawn(|| {
                let _ = io::stdin().read(&mut [0; 1]);
                STOP.store(true, Ordering::Release);
            })
            .map_err(storage)?;
    }
    let owner_path = root.join("owner");
    // The installer gives exclusive permission to create once. If a
    // process dies after enrollment but before mkdir, retry the same owner.
    // A missing committed directory never grants permission to reseed.
    let pending = root.join("uninitialized");
    let creating = pending.try_exists().map_err(storage)?;
    let create = creating && !root.join("stage-s1").try_exists().map_err(storage)?;
    let authority = pin.bind.to_string();
    let owner = if !owner_path.try_exists().map_err(storage)? {
        if !create {
            return Err("existing world lacks owner pin".into());
        }
        let config=json!({"worldId":pin.world_id,"enroll":true,"servicePublicKey":hex::encode(service),"agentId":AGENT,"playerId":PLAYER}).to_string();
        enrollment::bind(&listener, leaf, private, root, &authority, &config, managed)?
    } else {
        read(&owner_path, 32)?
            .try_into()
            .map_err(|_| "invalid owner pin")?
    };
    let world = stage_s1_local_identity(&pin.world_id, owner, service, worker_digest)?;
    let public=json!({"world":world,"servicePublicKey":hex::encode(service),"ownerPublicKey":hex::encode(owner),"agentId":AGENT,"playerId":PLAYER}).to_string();
    let browser: &[(&str, &[u8])] = &[
        ("/", web!("local_gateway.html")),
        ("/local_gateway.css", web!("local_gateway.css")),
        ("/local_gateway.js", web!("local_gateway.js")),
        ("/local-config.json", public.as_bytes()),
        ("/local_gateway_config.js", CONFIG),
        ("/browser_game_identity.js", IDENTITY),
        (
            "/browser_game_protocol.js",
            web!("browser_game_protocol.js"),
        ),
        (
            "/orthogonal_browser_session.js",
            web!("orthogonal_browser_session.js"),
        ),
        (
            "/orthogonal_browser_control.js",
            web!("orthogonal_browser_control.js"),
        ),
        (
            "/orthogonal_browser_client.js",
            web!("orthogonal_browser_client.js"),
        ),
        (
            "/orthogonal_browser_outbox.js",
            web!("orthogonal_browser_outbox.js"),
        ),
        (
            "/browser-game-client/oasis7_browser_game_client.js",
            &module,
        ),
        (
            "/browser-game-client/oasis7_browser_game_client_bg.wasm",
            &wasm,
        ),
    ];
    run_stage_s1_local(
        StageS1Local {
            root,
            world: &world,
            owner,
            signer: &signer,
            worker: &worker,
            listener,
            tls: &tls,
            authority: &authority,
            assets_browser: browser,
            create,
        },
        |serve| {
            if STOP.load(Ordering::Acquire) {
                return Err(LocalServerError::from("gateway cancelled"));
            }
            if creating {
                fs::remove_file(&pending).map_err(storage)?;
                File::open(root)
                    .and_then(|f| f.sync_all())
                    .map_err(storage)?;
            }
            if managed {
                println!("READY")
            } else {
                println!("Ready at https://{authority}/")
            }
            while !STOP.load(Ordering::Acquire) {
                match serve() {
                    Ok(()) => (),
                    Err(GatewayError::Connection(_)) => thread::sleep(Duration::from_millis(15)),
                    Err(GatewayError::Unavailable) => {
                        return Err(LocalServerError::from(
                            "gateway listener or writer unavailable",
                        ));
                    }
                }
            }
            Ok(())
        },
    )?
}
