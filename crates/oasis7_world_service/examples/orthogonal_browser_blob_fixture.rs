//! Protocol fixture: one actual canonical World/CAS owner, never a Host/WAL implementation.
mod fixture_world {
    use ed25519_dalek::SigningKey;
    use oasis7_proto::orthogonal_intent::{SessionDelegationCert, world_wire_id};
    use oasis7_runtime::{
        Action, CapabilityAuthorizationEvent, ChainResourceDerivationContext, World,
    };

    pub(super) fn registered_world(scope: u64, expiry: u64) -> (World, SessionDelegationCert) {
        let master = SigningKey::from_bytes(&[7; 32]);
        let mut world = World::new();
        world.submit_action(Action::RegisterAgent {
            agent_id: "owner".into(),
            pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
        });
        world.step().unwrap();
        let mut state = world.state().clone();
        state.starter_oc_claims.insert(
            "owner".into(),
            oasis7_world_state::gameplay_state::StarterOcClaimState {
                agent_id: "owner".into(),
                player_id: "player".into(),
                public_key: Some(hex::encode(master.verifying_key().to_bytes())),
                ..Default::default()
            },
        );
        let world = World::new_with_state(state);
        let snapshot = world.snapshot_with_chain_resource_context(
            ChainResourceDerivationContext {
                world_id: "world",
                chain_id: "test",
                genesis_ref: Some("genesis"),
                created_at_height: 0,
                manifest_height: 0,
                commit_block_hash: None,
                tick: 0,
            },
            "fixture",
            "fixture",
        );
        let mut world = World::from_snapshot(snapshot, world.journal().clone()).unwrap();
        world
            .install_capability_agent_identity("owner", "player", 1)
            .unwrap();
        let mut cert = SessionDelegationCert {
            world_id: world_wire_id("world", "genesis"),
            actor_id: master.verifying_key().to_bytes(),
            session_pubkey: SigningKey::from_bytes(&[8; 32]).verifying_key().to_bytes(),
            session_epoch: 0,
            issued_at_tick: 0,
            expires_at_tick: expiry,
            allowed_scope_mask: scope,
            max_quota_spend: 10,
            master_signature: [0; 64],
        };
        cert.sign(&master).unwrap();
        let snapshot = world.snapshot();
        let mut journal = world.journal().clone();
        journal.append(oasis7_runtime::WorldEvent {
            id: snapshot.last_event_id + 1,
            time: snapshot.state.time,
            caused_by: None,
            body: oasis7_runtime::WorldEventBody::CapabilityAuthorization(
                CapabilityAuthorizationEvent::SessionDelegationRegistered {
                    certificate_bytes: cert.encode(),
                    host_tick: 1,
                },
            ),
        });
        world = World::from_snapshot(snapshot, journal).unwrap();
        (world, cert)
    }
}
use ed25519_dalek::SigningKey;
use oasis7_cas::{LocalCasStore, verified_retention::INDEX_BYTES};
use oasis7_client_api::world_service::WorldIdentity;
use oasis7_client_storage::operation_store::orthogonal_outbox::OutboxPartition;
use oasis7_proto::{
    memory_budget::MemoryBudget,
    orthogonal_intent::{SCOPE_BLOB_UPLOAD, SCOPE_PROJECTION_READ},
};
use oasis7_runtime::World;
use oasis7_world_service::{
    orthogonal_auth::WorldAuthority,
    orthogonal_blob::{BlobProvider, CurrentWorld, TransferPool},
    orthogonal_blob_data_http::{BlobDataHttp, HTTP_DATA_ADMISSION_BYTES},
};
use serde::Deserialize;
use std::{
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    root: PathBuf,
    origin: String,
    size: u32,
    seed: u8,
}
struct Current(Mutex<World>);
impl CurrentWorld for Current {
    fn with_current<T>(
        &self,
        read: impl FnOnce(&WorldAuthority<'_>) -> oasis7_world_service::orthogonal_blob::Result<T>,
    ) -> oasis7_world_service::orthogonal_blob::Result<T> {
        let world = self.0.lock().unwrap();
        let authority = WorldAuthority::at_host_tick(&world, 2).unwrap();
        read(&authority)
    }
}
fn offline() -> bool {
    let Some(mode) = std::env::args().nth(1) else {
        return false;
    };
    let mut input = String::new();
    std::io::stdin()
        .take(16385)
        .read_to_string(&mut input)
        .unwrap();
    assert!(input.len() <= 16384);
    let value: serde_json::Value = serde_json::from_str(&input).unwrap();
    let route = value["route"].as_str().unwrap();
    let secret = hex::encode([31; 32]);
    if mode == "resign" {
        if value["metadata"].as_bool().unwrap_or(false) {
            let old: oasis7_client_api::world_service::SignedServiceResponse<
                oasis7_client_api::orthogonal_blob_read::ReadMetadata,
            > = serde_json::from_value(value["reply"].clone()).unwrap();
            println!(
                "{}",
                serde_json::to_string(
                    &oasis7_client_api::world_service::sign_service_response(
                        route,
                        old.request_digest,
                        old.payload,
                        &secret
                    )
                    .unwrap()
                )
                .unwrap()
            );
        } else {
            let old: oasis7_client_api::world_service::SignedServiceResponse<
                oasis7_client_api::orthogonal_blob_upload::StorageReply,
            > = serde_json::from_value(value["reply"].clone()).unwrap();
            println!(
                "{}",
                serde_json::to_string(
                    &oasis7_client_api::world_service::sign_service_response(
                        route,
                        old.request_digest,
                        old.payload,
                        &secret
                    )
                    .unwrap()
                )
                .unwrap()
            );
        }
    } else {
        panic!("unknown fixture mode");
    }
    true
}
fn main() {
    if offline() {
        return;
    }

    let mut input = String::new();
    std::io::stdin()
        .take(4097)
        .read_to_string(&mut input)
        .unwrap();
    assert!(input.len() <= 4096);
    let config: Config = serde_json::from_str(&input).unwrap();
    assert!((1..=16 * 1024 * 1024).contains(&config.size));
    let path = config.root.join("source.bin");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    let mut hash = blake3::Hasher::new();
    let mut left = config.size as usize;
    let mut index = 0_u8;
    while left > 0 {
        let bytes = [config.seed.wrapping_add(index); 65536];
        let n = left.min(bytes.len());
        file.write_all(&bytes[..n]).unwrap();
        hash.update(&bytes[..n]);
        left -= n;
        index = index.wrapping_add(1);
    }
    file.sync_all().unwrap();
    drop(file);
    let (world, cert) =
        fixture_world::registered_world(SCOPE_BLOB_UPLOAD | SCOPE_PROJECTION_READ, 10000);
    let current = Current(Mutex::new(world));
    let identity = current.with_current(|a| Ok(a.identity().clone())).unwrap();
    let budget = MemoryBudget::new(
        INDEX_BYTES + 8 * 1024 * 1024 + 14 * 1024 * 1024 + HTTP_DATA_ADMISSION_BYTES,
        14 * 1024 * 1024,
    )
    .unwrap();
    let provider = BlobProvider::create_new(
        LocalCasStore::new(config.root.join("cas")),
        TransferPool::new(budget),
        identity.clone(),
    )
    .unwrap();
    let signer = SigningKey::from_bytes(&[31; 32]);
    let key = hex::encode(signer.verifying_key().to_bytes());
    let service = BlobDataHttp::new(
        &provider,
        &current,
        &signer,
        key.clone(),
        vec![config.origin],
        Duration::from_secs(10),
    )
    .unwrap();
    let partition = OutboxPartition::new(
        WorldIdentity {
            world_id: identity.world_id,
            genesis_digest: identity.genesis_digest,
        },
        key,
        cert.actor_id,
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    println!(
        "{}",
        serde_json::json!({"endpoint":format!("http://{}",listener.local_addr().unwrap()),"partition":partition,"certificate":hex::encode(cert.encode()),"session":hex::encode(cert.session_pubkey),"path":path,"cid":hash.finalize().to_hex().to_string(),"byteLength":config.size})
    );
    std::io::stdout().flush().unwrap();
    // Parent owns a bounded process deadline and kills this isolated fixture after each bank.
    std::thread::scope(|scope| {
        let until = Instant::now() + Duration::from_secs(120);
        let mut accepted = 0;
        while Instant::now() < until && accepted < 96 {
            match listener.accept() {
                Ok((mut socket, _)) => {
                    accepted += 1;
                    let service = &service;
                    scope.spawn(move || {
                        let _ = service.serve_connection(&mut socket);
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(e) => panic!("{e}"),
            }
        }
    });
}
