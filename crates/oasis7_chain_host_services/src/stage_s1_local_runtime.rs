//! One Linux local writer, from explicit provisioning or complete WAL replay
//! through the final synchronous HTTPS request. No chain-node sidecar.
use super::{FactoryHost, FactoryPages, local_gateway::LocalGateway};
use crate::LocalServerError;
use ed25519_dalek::SigningKey;
use oasis7_cas::{LocalCasStore, verified_retention::VerifiedAssetScope};
use oasis7_client_api::world_service::WorldIdentity;
use oasis7_distfs::incremental_page_store::{IncrementalPageStore, PageCompression, PageIoBudget};
use oasis7_formal_protocol::{
    incremental_execution::TransactionLimits, incremental_value::ValueIoBudget,
};
use oasis7_proto::{
    memory_budget::{MemoryBudget, MemoryClass},
    orthogonal_intent::world_wire_id,
};
use oasis7_runtime::{
    stage_s1::{anchored_writer::AnchorRecoveryWork, sequencer::LocalFlockSequencer},
    stage_s1_batch::FactoryProfile,
};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_service::orthogonal_blob_data_http::NativeTlsProfile;
use oasis7_world_state::control_page_cbor::{ControlPageContext, StageS1OriginalLimits};
use std::{
    fs,
    net::TcpListener,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

#[path = "stage_s1_local_assets.rs"]
pub(in crate::stage_s1_intent_classification) mod assets;
#[path = "stage_s1_local_genesis.rs"]
mod genesis;
#[path = "stage_s1_local_worker.rs"]
mod worker;
pub use super::local_gateway::GatewayError;
pub use genesis::stage_s1_local_identity;

/// The only constructor validates and seals the original image. No path
/// crossing or second open between browser enrollment and writer ownership.
pub struct LocalWorker {
    image: fs::File,
    digest: [u8; 32],
}
impl LocalWorker {
    pub fn open(path: &Path, digest: [u8; 32]) -> Result<Self, String> {
        Ok(Self {
            image: worker::open(path, digest)?,
            digest,
        })
    }
}

/// Caller owns installation pins, private service material, the bound socket
/// and the lifetime of the launcher's parent pipe. Creation is explicit.
pub struct StageS1Local<'a> {
    pub root: &'a Path,
    pub world: &'a WorldIdentity,
    pub owner: [u8; 32],
    pub signer: &'a SigningKey,
    pub worker: &'a LocalWorker,
    pub listener: TcpListener,
    pub tls: &'a NativeTlsProfile,
    pub authority: &'a str,
    pub assets_browser: &'a [(&'a str, &'a [u8])],
    pub create: bool,
}

fn writer(root: &Path, create: bool) -> Result<(PathBuf, LocalFlockSequencer), LocalServerError> {
    let io = |err: std::io::Error| format!("local writer directory: {err}");
    if !root.is_absolute() || root.canonicalize().map_err(io)? != root {
        return Err("local root must be a canonical absolute path".into());
    }
    let base = root.join("stage-s1");
    let path = base.join("writer");
    if create {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&base)
            .map_err(io)?;
    } else {
        // LocalFlockSequencer can initialize an absent directory. A recovery
        // request must never use that capability, even after a torn creation.
        for dir in [
            &base,
            &path,
            &path.join("wal"),
            &base.join("pages"),
            &base.join("cas"),
        ] {
            if !dir.symlink_metadata().map_err(io)?.is_dir() {
                return Err("local writer directory invalid".into());
            }
        }
        if !path
            .join("BINDING")
            .symlink_metadata()
            .map_err(io)?
            .is_file()
        {
            return Err("local writer binding missing".into());
        }
    }
    let lock = LocalFlockSequencer::acquire(&path).map_err(|error| {
        match error
            .get_ref()
            .and_then(|err| err.downcast_ref::<fs::TryLockError>())
        {
            Some(fs::TryLockError::WouldBlock) => {
                LocalServerError::WorldWriterLock(error.to_string())
            }
            _ => LocalServerError::Other(format!("local writer fence: {error}")),
        }
    })?;
    Ok((base, lock))
}

fn pages(directory: &Path, memory: &MemoryBudget, create: bool) -> Result<FactoryPages, String> {
    let path = directory.join("pages");
    let store = if create {
        IncrementalPageStore::create(&path, memory.clone(), PageCompression::Raw)
    } else {
        IncrementalPageStore::open(
            &path,
            memory.clone(),
            PageCompression::Raw,
            MemoryClass::Ordinary,
        )
    }
    .map_err(|err| format!("local pages: {err:?}"))?;
    let allowance = PageIoBudget {
        reads_remaining: 32_000_000,
        read_bytes_remaining: 64 << 30,
        writes_remaining: 8_000_000,
        write_bytes_remaining: 16 << 30,
    };
    Ok(FactoryPages {
        store: Arc::new(store),
        reads: allowance.clone(),
        writes: allowance,
    })
}

fn profile<'a>(executable: &'a fs::File, cancelled: &'a AtomicBool) -> FactoryProfile<'a> {
    const MAX: usize = 8 << 20;
    FactoryProfile {
        transaction: TransactionLimits {
            max_reads: 4096,
            max_writes: 1024,
            max_facts: 64,
            max_pending_node_bytes: 16 << 20,
        },
        original: StageS1OriginalLimits {
            payload_bytes: MAX,
            metadata_bytes: MAX,
            event_bytes: MAX,
        },
        maximum_owned: MAX,
        executable: WorkerExecutableV1::SealedFd(executable),
        worker: WorkerLimitsV1 {
            address_space_bytes: 512 << 20,
            max_request_bytes: MAX as u64,
            max_output_bytes: MAX as u64,
            wall_time_ms: 3000,
        },
        cancelled,
    }
}

/// The callback is the ready boundary. It can dispatch HTTPS connections
/// while the verified owner, worker lease and WAL fence are all live.
pub fn run_stage_s1_local<T>(
    config: StageS1Local<'_>,
    run: impl FnOnce(&mut dyn FnMut() -> Result<(), GatewayError>) -> T,
) -> Result<T, LocalServerError> {
    let address = config.listener.local_addr().map_err(|e| e.to_string())?;
    if !address.ip().is_loopback()
        || address.port() == 443
        || address.to_string() != config.authority
    {
        return Err("local gateway requires the exact bound loopback authority".into());
    }
    let (identity, world) = genesis::prepare(
        &config.world.world_id,
        config.owner,
        config.signer.verifying_key().to_bytes(),
        config.worker.digest,
    )?;
    if &identity != config.world {
        return Err("local genesis differs from installation pins".into());
    }
    let cancelled = AtomicBool::new(false);
    let factory = || profile(&config.worker.image, &cancelled);
    let (base, lock) = writer(config.root, config.create)?;
    // A worker invocation reserves its entire 512 MiB address allowance
    // plus output before dispatch. Leave room for the retained paged state.
    let memory = MemoryBudget::new(1 << 30, 64 << 20)?;
    let mut values = ValueIoBudget {
        nodes_remaining: 16_000_000,
        read_bytes_remaining: 64 << 30,
        write_bytes_remaining: 16 << 30,
    };
    let mut ctx = ControlPageContext::new(
        &memory,
        &mut values,
        CanonicalCborWorkV1 {
            visits_remaining: 16_000_000_000,
            bytes_remaining: 256 << 30,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        },
        256_000_000,
        || false,
    )
    .map_err(|error| format!("local control budget: {error:?}"))?;
    let mut work = AnchorRecoveryWork {
        metadata_ops: 16_000_000,
        frames: 1_000_000,
        bytes: 16 << 30,
    };
    let wal = base.join("writer/wal");
    let pages = pages(&base, &memory, config.create)?;
    let store = LocalCasStore::new(base.join("cas"));
    let mut host = if config.create {
        let id = world_wire_id(&identity.world_id, &identity.genesis_digest);
        drop(
            VerifiedAssetScope::create_new(store.clone(), &memory, id)
                .map_err(|e| format!("local asset creation: {e:?}"))?,
        );
        FactoryHost::create(&wal, &lock, world, pages, &mut ctx)
    } else {
        FactoryHost::recover(&wal, &lock, world, pages, &mut work, factory, &mut ctx)
    }
    .map_err(|e| format!("local factory startup: {e:?}"))?;
    let (assets, _reservation) =
        assets::collect(&mut host, &mut work, factory().original, &mut ctx)?;
    let gateway = LocalGateway {
        world: &identity,
        store,
        assets,
        listener: config.listener,
        assets_browser: config.assets_browser,
        tls: config.tls,
        authority: config.authority,
        signer: config.signer,
        timeout: Duration::from_secs(12),
    };
    let result = host
        .with_local_gateway(factory, gateway, &mut work, &mut ctx, run)
        .map_err(|e| LocalServerError::Other(format!("local gateway startup: {e:?}")))?;
    if !host.owner.writer.is_poisoned() && !ctx.is_poisoned() {
        host.checkpoint_local(&mut work, factory().original, &mut ctx)
            .map_err(|e| LocalServerError::Other(format!("local shutdown checkpoint: {e}")))?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::PrivatePkcs8KeyDer;
    use sha2::{Digest, Sha256};

    #[test]
    fn local_writer_is_exclusive_and_reopens_without_first_use_fallback() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("o7-local-s1-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let service = SigningKey::from_bytes(&[22; 32]);
        let owner = SigningKey::from_bytes(&[23; 32]).verifying_key().to_bytes();
        let worker = root.join("worker");
        fs::write(&worker, b"sealed during boot; no guest dispatched").unwrap();
        let worker_digest: [u8; 32] = Sha256::digest(fs::read(&worker).unwrap()).into();
        let world = stage_s1_local_identity(
            "local",
            owner,
            service.verifying_key().to_bytes(),
            worker_digest,
        )
        .unwrap();
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
        let cert = rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let tls = NativeTlsProfile::new(
            vec![cert.der().clone()],
            PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            vec![b"h2".to_vec(), b"http/1.1".to_vec()],
        )
        .unwrap();
        let start = |create| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let authority = listener.local_addr().unwrap().to_string();
            let config = StageS1Local {
                root: &root,
                world: &world,
                owner,
                signer: &service,
                worker: &LocalWorker::open(&worker, worker_digest).unwrap(),
                listener,
                tls: &tls,
                authority: &authority,
                assets_browser: &[("/", b"<html></html>")],
                create,
            };
            run_stage_s1_local(config, |serve| {
                assert_eq!(serve(), Err(GatewayError::Connection(408)));
                assert!(matches!(
                    writer(&root, false),
                    Err(LocalServerError::WorldWriterLock(_))
                ));
                if !create {
                    let lock = root.join("stage-s1/writer/LOCK");
                    let displaced = lock.with_extension("moved");
                    fs::rename(&lock, &displaced).unwrap();
                    let _peer = std::net::TcpStream::connect(&authority).unwrap();
                    assert_eq!(serve(), Err(GatewayError::Unavailable));
                    fs::rename(displaced, lock).unwrap();
                }
            })
        };
        assert!(start(false).is_err());
        assert!(!root.join("stage-s1").exists());
        start(true).unwrap();
        assert!(start(true).is_err());
        start(false).unwrap();
        fs::remove_dir_all(root.join("stage-s1/cas")).unwrap();
        assert!(start(false).is_err());
        assert!(!root.join("stage-s1/cas").exists());
        fs::remove_dir_all(root).unwrap();
    }
}
