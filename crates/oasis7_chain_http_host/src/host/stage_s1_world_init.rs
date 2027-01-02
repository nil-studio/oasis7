//! Production-hardened Stage S1 controlled-single-authority execution-store genesis initializer.
//! Unconditionally enforces `StorageProfile::ReleaseDefault` and
//! `ReleaseSecurityPolicy::production_hardened()`; never creates or accepts DevLocal state.

use std::collections::BTreeMap;
#[cfg(unix)]
use std::os::unix::{
    ffi::OsStrExt,
    fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    io::AsRawFd,
};
use std::{
    fs::{self, File, OpenOptions},
    net::SocketAddr,
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use oasis7_chain_execution_bridge::execution_bridge as bridge;
use oasis7_node::{NodeConfig, NodeRole, NodeRuntime};
use oasis7_proto::storage_profile::{StorageProfile, StorageProfileConfig};
use oasis7_runtime::{
    ChainResourceDerivationContext, GovernanceFinalityEpochSnapshot,
    GovernanceFinalitySignerRegistry, MainTokenSupplyState, ReleaseSecurityPolicy, blake3_hex,
};
use oasis7_runtime_world_host::bootstrap::bootstrap_formal_release_runtime_world;
use oasis7_world_service::{
    CommitRef, WorldIdentity,
    ordinary_starter::{self, OrdinaryStarterPoolV1},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[path = "stage_s1_world_init_tests.rs"]
mod tests;

pub(crate) const STAGE_S1_WORLD_INIT_SCHEMA: &str = "oasis7.formal.stage-s1-world-init/v1";
const STAGE_S1_GENESIS_DOMAIN: &str = "oasis7.formal.stage-s1-genesis/v1";
const STAGE_S1_VIEWER_SCHEMA: &str = "oasis7.formal.stage-s1-viewer/v1";
const STAGE_S1_CLAIM: &str = "stage_s1_controlled_single_authority_production_hardened";
const STAGE_S1_RECEIPT_SCHEMA: &str =
    "v1:stage-s1-production-hardened-receipt-with-elastic-ordinary-starter";
const STAGE_S1_SIGNATURE_DOMAIN: &[u8] = b"oasis7.formal.stage-s1-init-receipt/v1\0";
const FINALITY_SLOT_ID: &str = "governance.finality.v1";
const STARTER_OC_CLAIM_AMOUNT: u64 = 100_000_000;
/// Funds 320 frontier rings (10,240 starter slots) in the ecosystem pool so on-demand
/// elastic frontier expansion past Ring 1..4 never starves `ClaimStarterOc`.
const STAGE_S1_ECOSYSTEM_STARTER_CLAIM_BUDGET_SLOTS: u64 = 10_240;

const HELP: &str = "Usage: oasis7_chain_runtime initialize-stage-s1-world --root <fresh-absolute-private-root> --world-id <exact-id> --node-id <exact-id> --key-dir <existing-0700-node-config> --genesis-nonce <64-lowercase-hex> --status-bind <loopback-ip:port>\nInitializes a Stage S1 controlled_single_authority execution store strictly under StorageProfile::ReleaseDefault and ReleaseSecurityPolicy::production_hardened() with a verified World GovernanceFinalitySignerRegistry, Ring 0 + Ring 1 elastic frontier starter pool, and multi-ring ecosystem starter OC backing. Participant admission must be installed through governed participant-policy. Existing matching roots are verified read-only; partial or conflicting roots are rejected.";

#[derive(Clone)]
struct Options {
    root: PathBuf,
    key_dir: PathBuf,
    world_id: String,
    node_id: String,
    genesis_nonce: String,
    status_bind: SocketAddr,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StageS1InitReceipt {
    pub(crate) ordinary_starter: OrdinaryStarterPoolV1,
    pub(crate) schema: String,
    pub(crate) claim: String,
    pub(crate) storage_profile: String,
    pub(crate) release_security_policy: String,
    pub(crate) world: WorldIdentity,
    pub(crate) node_id: String,
    pub(crate) genesis_nonce: String,
    pub(crate) service_public_key: String,
    pub(crate) consensus_public_key: String,
    pub(crate) reader_public_key: String,
    pub(crate) status_bind: SocketAddr,
    pub(crate) initial_height: u64,
    pub(crate) published_commit: Value,
    pub(crate) genesis_artifact_hash: String,
    pub(crate) consumer_public_config_hash: String,
    pub(crate) receipt_schema_hash: String,
    pub(crate) relative_paths: Value,
    pub(crate) node_scoped_signature: String,
}

pub(super) fn run<'a>(args: impl Iterator<Item = &'a str>) -> Result<(), String> {
    let options = parse(args)?;
    let receipt = initialize(&options)?;
    println!(
        "{}",
        serde_json::to_string(&receipt).map_err(|_| "stage s1 receipt serialization failed")?
    );
    Ok(())
}

fn parse<'a>(args: impl Iterator<Item = &'a str>) -> Result<Options, String> {
    let mut values = BTreeMap::new();
    let mut args = args.peekable();
    while let Some(name) = args.next() {
        if name == "--help" || name == "-h" {
            return Err(HELP.into());
        }
        if ![
            "--root",
            "--key-dir",
            "--world-id",
            "--node-id",
            "--genesis-nonce",
            "--status-bind",
        ]
        .contains(&name)
        {
            return Err("unknown initialize-stage-s1-world argument".into());
        }
        let value = args
            .next()
            .filter(|v| !v.is_empty())
            .ok_or("missing stage s1 argument value")?;
        if values.insert(name, value).is_some() {
            return Err("duplicate stage s1 argument".into());
        }
    }
    let required = |key| {
        values
            .get(key)
            .copied()
            .ok_or_else(|| format!("missing {key}"))
    };
    let options = Options {
        root: PathBuf::from(required("--root")?),
        key_dir: PathBuf::from(required("--key-dir")?),
        world_id: required("--world-id")?.into(),
        node_id: required("--node-id")?.into(),
        genesis_nonce: required("--genesis-nonce")?.into(),
        status_bind: required("--status-bind")?
            .parse()
            .map_err(|_| "invalid stage s1 status bind")?,
    };
    for id in [&options.world_id, &options.node_id] {
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err("stage s1 world and node identifiers must be canonical identifiers".into());
        }
    }
    if options.genesis_nonce.len() != 64
        || !options
            .genesis_nonce
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("genesis nonce must be 32-byte lowercase hex".into());
    }
    if !options.status_bind.ip().is_loopback() || options.status_bind.port() == 0 {
        return Err("stage s1 status bind must be a nonzero loopback socket".into());
    }
    normalized(&options.root)?;
    normalized(&options.key_dir)?;
    Ok(options)
}

fn relative_paths() -> Value {
    json!({
        "world": "world",
        "records": "records",
        "store": "store",
        "execution_state": "state.json",
        "initial_artifact": "genesis/initial-artifact.json",
        "viewer_public": "viewer.public.json",
        "viewer_environment": "private/viewer.env"
    })
}

fn canonical_value(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<_, _> = map.into_iter().collect();
            Value::Object(
                sorted
                    .into_iter()
                    .map(|(k, v)| (k, canonical_value(v)))
                    .collect(),
            )
        }
        Value::Array(values) => Value::Array(values.into_iter().map(canonical_value).collect()),
        other => other,
    }
}

fn encode_canonical(value: Value) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&canonical_value(value))
        .map_err(|_| "canonical stage s1 artifact encoding failed".into())
}

fn receipt_payload(receipt: &StageS1InitReceipt) -> Result<Vec<u8>, String> {
    let mut value = json!(receipt);
    value
        .as_object_mut()
        .ok_or("invalid stage s1 receipt object")?
        .remove("node_scoped_signature");
    Ok([
        STAGE_S1_SIGNATURE_DOMAIN,
        encode_canonical(value)?.as_slice(),
    ]
    .concat())
}

fn stage_s1_node_config(
    options: &Options,
    key: &super::node_keypair_config::NodeKeypairConfig,
    world_dir: &Path,
    replication_root: &Path,
    storage_profile: &StorageProfileConfig,
) -> Result<NodeConfig, String> {
    let config = NodeConfig::new(&options.node_id, &options.world_id, NodeRole::Sequencer)
        .and_then(|c| c.with_tick_interval(Duration::from_millis(50)))
        .map_err(|_| "stage s1 node configuration failed")?;
    let config =
        super::governance_registry::apply_world_governance_registry_overrides(config, world_dir)?;
    let allowlist = super::build_replication_remote_writer_allowlist(
        config.pos_config.validator_signer_public_keys.values(),
    );
    let replication = super::build_node_replication_config(
        &options.node_id,
        replication_root,
        key,
        storage_profile,
        allowlist.as_slice(),
        allowlist.as_slice(),
        false,
    )?;
    Ok(config.with_replication(replication))
}

fn initialize(options: &Options) -> Result<StageS1InitReceipt, String> {
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return Err("stage s1 initialization requires Linux or macOS".into());
    }
    let (node_key, _) =
        super::node_keypair_config::read_existing_node_keypair_in_secure_config_dir(
            &options.key_dir,
        )?;
    let mut service = super::build_feedback_submit_signer(&options.node_id, &node_key)?;
    let mut consensus = super::derive_node_consensus_signer_keypair(&options.node_id, &node_key)?;
    consensus
        .private_key_hex
        .replace_range(.., &"0".repeat(consensus.private_key_hex.len()));
    std::hint::black_box(consensus.private_key_hex.as_bytes());
    consensus.private_key_hex.clear();
    let owner = key_owner(&options.key_dir)?;
    verify_private(&options.key_dir, true, owner)?;
    verify_private(&options.key_dir.join("node-keypair.toml"), false, owner)?;
    if options
        .root
        .try_exists()
        .map_err(|_| "stage s1 root existence check failed")?
    {
        service
            .private_key_hex
            .replace_range(.., &"0".repeat(service.private_key_hex.len()));
        std::hint::black_box(service.private_key_hex.as_bytes());
        service.private_key_hex.clear();
        return verify_at(
            &options.root,
            options,
            &service.public_key_hex,
            &consensus.public_key_hex,
            owner,
        );
    }

    let stage = Staging::new(&options.root)?;
    if key_owner(&stage.path)? != owner {
        return Err("stage s1 initializer must run as the node identity owner".into());
    }
    for name in ["world", "records", "store", "private", "genesis"] {
        private_dir(&stage.path.join(name))?;
    }

    let (mut world, config) = bootstrap_formal_release_runtime_world()?;
    if !world.release_security_policy().is_production_hardened() {
        return Err("stage s1 preset did not enforce production_hardened policy".into());
    }
    let ecosystem_pool_budget = STAGE_S1_ECOSYSTEM_STARTER_CLAIM_BUDGET_SLOTS
        .checked_mul(STARTER_OC_CLAIM_AMOUNT)
        .ok_or("stage s1 starter ecosystem pool total overflow")?;
    world.set_main_token_supply(MainTokenSupplyState {
        total_supply: u128::from(ecosystem_pool_budget),
        circulating_supply: 0,
        total_issued: u128::from(ecosystem_pool_budget),
        total_burned: 0,
    });
    world
        .set_main_token_treasury_balance(
            oasis7_runtime::MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
            u128::from(ecosystem_pool_budget),
        )
        .map_err(|e| format!("stage s1 ecosystem pool funding: {e:?}"))?;
    world
        .set_governance_finality_signer_registry(GovernanceFinalitySignerRegistry {
            slot_id: FINALITY_SLOT_ID.into(),
            threshold: 1,
            threshold_bps: 10_000,
            signer_bindings: BTreeMap::from([(
                options.node_id.clone(),
                consensus.public_key_hex.clone(),
            )]),
            validator_stakes: BTreeMap::from([(options.node_id.clone(), 100)]),
        })
        .map_err(|e| format!("stage s1 finality signer registry: {e:?}"))?;
    world
        .set_governance_finality_epoch_snapshot(GovernanceFinalityEpochSnapshot {
            epoch_id: 0,
            threshold: 1,
            min_unique_signers: 1,
            threshold_bps: 10_000,
            signer_node_ids: vec![options.node_id.clone()],
            validator_stakes: BTreeMap::from([(options.node_id.clone(), 100)]),
            ..Default::default()
        })
        .map_err(|e| format!("stage s1 finality epoch snapshot: {e:?}"))?;

    let starter_pool = ordinary_starter::initialize(&mut world)?;
    let artifact = encode_canonical(json!({
        "domain": STAGE_S1_GENESIS_DOMAIN,
        "world_id": options.world_id,
        "node_id": options.node_id,
        "genesis_nonce": options.genesis_nonce,
        "service_public_key": service.public_key_hex,
        "consensus_public_key": consensus.public_key_hex,
        "storage_profile": StorageProfile::ReleaseDefault.as_str(),
        "release_security_policy": "production_hardened",
        "preset": "formal_release_runtime_world",
        "configuration": config,
        "initial_snapshot": world.snapshot(),
        "initial_journal": world.journal(),
        "ordinary_starter": &starter_pool,
    }))?;
    let artifact_hash = blake3_hex(&artifact);
    let identity = WorldIdentity {
        world_id: options.world_id.clone(),
        genesis_digest: format!("blake3:{artifact_hash}"),
    };
    if world.state().time == 0 {
        return Err("stage s1 preset must have a real initial Runtime boundary".into());
    }
    world
        .bind_cognition_runtime(&options.world_id, "main", 0, None, "pending", 0)
        .map_err(|_| "stage s1 Runtime binding failed")?;
    {
        let height = world.state().time;
        let hash = world
            .current_manifest_hash()
            .map_err(|_| "stage s1 manifest unavailable")?;
        let snapshot = world.snapshot_with_chain_resource_context(
            ChainResourceDerivationContext {
                world_id: &options.world_id,
                chain_id: &options.world_id,
                genesis_ref: Some(&identity.genesis_digest),
                created_at_height: height,
                manifest_height: height,
                commit_block_hash: None,
                tick: height,
            },
            hash,
            "stage-s1-world-initialization-v1",
        );
        world = oasis7_runtime_world_host::world::from_snapshot_with_release_security_policy(
            snapshot,
            world.journal().clone(),
            ReleaseSecurityPolicy::production_hardened(),
        )
        .map_err(|e| format!("stage s1 bound genesis restore: {e:?}"))?;
        ordinary_starter::publish(&mut world, &starter_pool)?;
    }

    let initial_height = world.state().time;
    let manifest_hash = world
        .current_manifest_hash()
        .map_err(|_| "stage s1 manifest unavailable")?;
    world
        .save_to_dir_with_chain_resource_context(
            stage.path.join("world"),
            ChainResourceDerivationContext {
                world_id: &options.world_id,
                chain_id: &options.world_id,
                genesis_ref: Some(&identity.genesis_digest),
                created_at_height: initial_height,
                manifest_height: initial_height,
                commit_block_hash: None,
                tick: initial_height,
            },
            manifest_hash,
            "stage-s1-world-initialization-v1",
        )
        .map_err(|_| "stage s1 initial world persistence failed")?;
    write_new(&stage.path.join("genesis/initial-artifact.json"), &artifact)?;
    write_new(
        &stage.path.join("world/world-service-identity.json"),
        &encode_canonical(json!(&identity))?,
    )?;

    let storage_profile = StorageProfileConfig::for_profile(StorageProfile::ReleaseDefault);
    let local_boundary_hash = blake3_hex(&encode_canonical(json!({
        "domain": "oasis7.formal.stage-s1-setup-boundary/v1",
        "genesis": identity,
        "height": initial_height,
    }))?);
    let bootstrap = bridge::derive_local_execution_bootstrap(
        &stage.path.join("world"),
        &stage.path.join("records"),
        &options.world_id,
        initial_height,
        &local_boundary_hash,
        &ReleaseSecurityPolicy::production_hardened(),
    )?;
    let driver = bridge::NodeRuntimeExecutionDriver::new_with_local_bootstrap(
        stage.path.join("state.json"),
        stage.path.join("world"),
        stage.path.join("records"),
        stage.path.join("store"),
        &storage_profile,
        bootstrap.clone(),
    )?;
    let init_rep = stage.path.join(".stage-s1-init-replication");
    private_dir(&init_rep)?;
    let node_cfg = stage_s1_node_config(
        options,
        &node_key,
        &stage.path.join("world"),
        &init_rep,
        &storage_profile,
    )?;
    let mut node = NodeRuntime::new(node_cfg)
        .with_execution_hook(driver)
        .with_local_execution_bootstrap(bootstrap);
    node.start()
        .map_err(|_| "stage s1 local node start failed")?;
    let until = Instant::now() + Duration::from_secs(10);
    let mut committed = false;
    let mut node_err = None;
    while Instant::now() < until {
        let snapshot = node.snapshot();
        if let Some(err) = snapshot.last_error {
            node_err = Some(err);
            break;
        }
        if snapshot.consensus.committed_height > initial_height {
            committed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    node.stop().map_err(|_| "stage s1 local node stop failed")?;
    let _ = fs::remove_dir_all(&init_rep);
    if let Some(err) = node_err {
        return Err(format!("stage s1 genesis commit failed: {err}"));
    }
    if !committed {
        return Err("stage s1 genesis commit did not complete within ten seconds".into());
    }

    let pinned = bridge::governed_participant_admin::pin_offline_current_production_hardened(
        &stage.path.join("records"),
        &stage.path.join("store"),
        &identity,
        None,
    )?;
    if pinned.commit.position <= initial_height {
        return Err("stage s1 CAS publication did not advance real commit".into());
    }
    let _ = bridge::derive_service_execution_bootstrap_with_context(
        &stage.path.join("world"),
        &stage.path.join("records"),
        &stage.path.join("store"),
        &options.world_id,
        &bridge::governed_participant_admin::production_hardened_restore_context()?,
    )?;

    let mut reader = [0u8; 32];
    getrandom::fill(&mut reader).map_err(|_| "stage s1 reader entropy unavailable")?;
    let reader_public = hex::encode(SigningKey::from_bytes(&reader).verifying_key().to_bytes());
    let public_config = encode_canonical(json!({
        "schema": STAGE_S1_VIEWER_SCHEMA,
        "endpoint": format!("http://{}", options.status_bind),
        "world": identity,
        "scope": "public",
        "service_public_key": service.public_key_hex,
        "reader_public_key": reader_public,
        "read_private_key_file": "private/public-reader.key",
        "claim": STAGE_S1_CLAIM,
    }))?;
    write_new(&stage.path.join("private/public-reader.key"), &reader)?;
    let env = format!(
        "OASIS7_WORLD_SERVICE_ENDPOINT=http://{}\nOASIS7_WORLD_SERVICE_PUBLIC_KEY={}\nOASIS7_WORLD_SERVICE_WORLD_ID={}\nOASIS7_WORLD_SERVICE_GENESIS_DIGEST={}\nOASIS7_WORLD_SERVICE_SCOPE=public\nOASIS7_WORLD_SERVICE_READ_PRIVATE_KEY={}\n",
        options.status_bind,
        service.public_key_hex,
        options.world_id,
        identity.genesis_digest,
        hex::encode(reader)
    );
    reader.fill(0);
    std::hint::black_box(&reader);
    write_new(&stage.path.join("private/viewer.env"), env.as_bytes())?;
    write_new(&stage.path.join("viewer.public.json"), &public_config)?;

    let mut private: [u8; 32] = hex::decode(&service.private_key_hex)
        .map_err(|_| "invalid node-scoped stage s1 signer")?
        .try_into()
        .map_err(|_| "invalid node-scoped stage s1 signer")?;
    service
        .private_key_hex
        .replace_range(.., &"0".repeat(service.private_key_hex.len()));
    std::hint::black_box(service.private_key_hex.as_bytes());
    service.private_key_hex.clear();
    let mut receipt = StageS1InitReceipt {
        ordinary_starter: starter_pool,
        schema: STAGE_S1_WORLD_INIT_SCHEMA.into(),
        claim: STAGE_S1_CLAIM.into(),
        storage_profile: StorageProfile::ReleaseDefault.as_str().into(),
        release_security_policy: "production_hardened".into(),
        world: identity,
        node_id: options.node_id.clone(),
        genesis_nonce: options.genesis_nonce.clone(),
        service_public_key: service.public_key_hex,
        consensus_public_key: consensus.public_key_hex,
        reader_public_key: reader_public,
        status_bind: options.status_bind,
        initial_height,
        published_commit: json!(pinned.commit),
        genesis_artifact_hash: artifact_hash,
        consumer_public_config_hash: blake3_hex(&public_config),
        receipt_schema_hash: blake3_hex(STAGE_S1_RECEIPT_SCHEMA.as_bytes()),
        relative_paths: relative_paths(),
        node_scoped_signature: String::new(),
    };
    receipt.node_scoped_signature = hex::encode(
        SigningKey::from_bytes(&private)
            .sign(&receipt_payload(&receipt)?)
            .to_bytes(),
    );
    private.fill(0);
    std::hint::black_box(&private);
    write_new(
        &stage.path.join("initialization-receipt.json"),
        &encode_canonical(json!(&receipt))?,
    )?;
    let _ = verify_at(
        &stage.path,
        options,
        &receipt.service_public_key,
        &receipt.consensus_public_key,
        owner,
    )?;
    stage.publish()?;
    Ok(receipt)
}

fn verify_at(
    root: &Path,
    options: &Options,
    service_public: &str,
    consensus_public: &str,
    owner: u32,
) -> Result<StageS1InitReceipt, String> {
    normalized(root)?;
    verify_private(root, true, owner)?;
    let receipt: StageS1InitReceipt = serde_json::from_slice(&read_bounded(
        &root.join("initialization-receipt.json"),
        256 * 1024,
    )?)
    .map_err(|_| "complete stage s1 receipt required; partial root cannot be repaired")?;
    if receipt.schema != STAGE_S1_WORLD_INIT_SCHEMA
        || receipt.claim != STAGE_S1_CLAIM
        || receipt.storage_profile != StorageProfile::ReleaseDefault.as_str()
        || receipt.release_security_policy != "production_hardened"
        || receipt.world.world_id != options.world_id
        || receipt.node_id != options.node_id
        || receipt.genesis_nonce != options.genesis_nonce
        || receipt.status_bind != options.status_bind
        || receipt.service_public_key != service_public
        || receipt.consensus_public_key != consensus_public
        || receipt.receipt_schema_hash != blake3_hex(STAGE_S1_RECEIPT_SCHEMA.as_bytes())
        || receipt.relative_paths != relative_paths()
    {
        return Err("existing stage s1 receipt does not match requested initialization".into());
    }
    let public: [u8; 32] = hex::decode(service_public)
        .map_err(|_| "invalid stage s1 service pin")?
        .try_into()
        .map_err(|_| "invalid stage s1 service pin")?;
    let signature = Signature::from_slice(
        &hex::decode(&receipt.node_scoped_signature)
            .map_err(|_| "invalid stage s1 receipt signature")?,
    )
    .map_err(|_| "invalid stage s1 receipt signature")?;
    VerifyingKey::from_bytes(&public)
        .map_err(|_| "invalid stage s1 service pin")?
        .verify_strict(&receipt_payload(&receipt)?, &signature)
        .map_err(|_| "node-scoped stage s1 receipt signature rejected")?;

    let original: CommitRef = serde_json::from_value(receipt.published_commit.clone())
        .map_err(|_| "stage s1 original commit invalid")?;
    let artifact = read_bounded(
        &root.join("genesis/initial-artifact.json"),
        16 * 1024 * 1024,
    )?;
    let value: Value =
        serde_json::from_slice(&artifact).map_err(|_| "stage s1 genesis artifact invalid")?;
    if artifact != encode_canonical(value.clone())?
        || blake3_hex(&artifact) != receipt.genesis_artifact_hash
        || receipt.world.genesis_digest != format!("blake3:{}", receipt.genesis_artifact_hash)
        || value["domain"] != STAGE_S1_GENESIS_DOMAIN
        || value["world_id"] != options.world_id
        || value["node_id"] != options.node_id
        || value["genesis_nonce"] != options.genesis_nonce
        || value["service_public_key"] != service_public
        || value["consensus_public_key"] != consensus_public
        || value["storage_profile"] != StorageProfile::ReleaseDefault.as_str()
        || value["release_security_policy"] != "production_hardened"
        || value.get("ordinary_starter") != Some(&json!(&receipt.ordinary_starter))
    {
        return Err("stage s1 genesis digest or scope mismatch".into());
    }
    let identity = bridge::world_service_read::identity(&root.join("world"), &options.world_id)?;
    if identity != receipt.world {
        return Err("stage s1 identity differs from admitted genesis".into());
    }
    let current = bridge::governed_participant_admin::pin_offline_current_production_hardened(
        &root.join("records"),
        &root.join("store"),
        &identity,
        None,
    )?;
    if current.commit.position < original.position {
        return Err("stage s1 committed head regressed".into());
    }
    let registry = current
        .world
        .resolve_governance_effective_finality_signer_registry()
        .map_err(|e| format!("stage s1 finality signer registry invalid: {e:?}"))?
        .ok_or("stage s1 world missing effective finality signer registry")?;
    if registry
        .signer_bindings
        .get(&options.node_id)
        .map(String::as_str)
        != Some(consensus_public)
    {
        return Err("stage s1 world finality signer binding mismatch".into());
    }
    let _ = bridge::derive_service_execution_bootstrap_with_context(
        &root.join("world"),
        &root.join("records"),
        &root.join("store"),
        &options.world_id,
        &bridge::governed_participant_admin::production_hardened_restore_context()?,
    )?;
    verify_private(&root.join("private"), true, owner)?;
    verify_private(&root.join("private/public-reader.key"), false, owner)?;
    verify_private(&root.join("private/viewer.env"), false, owner)?;
    let mut seed: [u8; 32] = read_bounded(&root.join("private/public-reader.key"), 32)?
        .try_into()
        .map_err(|_| "invalid private stage s1 reader")?;
    let expected_reader_pub = hex::encode(SigningKey::from_bytes(&seed).verifying_key().to_bytes());
    let expected_env = format!(
        "OASIS7_WORLD_SERVICE_ENDPOINT=http://{}\nOASIS7_WORLD_SERVICE_PUBLIC_KEY={}\nOASIS7_WORLD_SERVICE_WORLD_ID={}\nOASIS7_WORLD_SERVICE_GENESIS_DIGEST={}\nOASIS7_WORLD_SERVICE_SCOPE=public\nOASIS7_WORLD_SERVICE_READ_PRIVATE_KEY={}\n",
        options.status_bind,
        service_public,
        options.world_id,
        identity.genesis_digest,
        hex::encode(seed)
    );
    seed.fill(0);
    std::hint::black_box(&seed);
    if expected_reader_pub != receipt.reader_public_key {
        return Err("stage s1 reader public pin mismatch".into());
    }
    let public_bytes = read_bounded(&root.join("viewer.public.json"), 64 * 1024)?;
    let expected_public = encode_canonical(json!({
        "schema": STAGE_S1_VIEWER_SCHEMA,
        "endpoint": format!("http://{}", options.status_bind),
        "world": identity,
        "scope": "public",
        "service_public_key": service_public,
        "reader_public_key": receipt.reader_public_key,
        "read_private_key_file": "private/public-reader.key",
        "claim": STAGE_S1_CLAIM,
    }))?;
    if blake3_hex(&public_bytes) != receipt.consumer_public_config_hash
        || public_bytes != expected_public
    {
        return Err("stage s1 consumer configuration hash or scope mismatch".into());
    }
    if read_bounded(&root.join("private/viewer.env"), 8192)? != expected_env.as_bytes() {
        return Err("private stage s1 consumer configuration mismatch".into());
    }
    Ok(receipt)
}

fn key_owner(path: &Path) -> Result<u32, String> {
    #[cfg(unix)]
    {
        Ok(fs::metadata(path)
            .map_err(|_| "stage s1 owner metadata unavailable")?
            .uid())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err("stage s1 initializer requires Linux or macOS".into())
    }
}

fn normalized(path: &Path) -> Result<(), String> {
    if !path.is_absolute()
        || path
            .components()
            .skip(1)
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("stage s1 paths must be absolute and normalized".into());
    }
    let mut cursor = PathBuf::new();
    for part in path.components() {
        cursor.push(part);
        match fs::symlink_metadata(&cursor) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err("stage s1 path symlink rejected".into());
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("stage s1 path metadata unavailable".into()),
        }
    }
    Ok(())
}

fn private_dir(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(path)
            .map_err(|e| format!("private stage s1 directory: {e}"))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err("stage s1 initializer requires Linux or macOS".into())
    }
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    #[cfg(unix)]
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path);
    #[cfg(not(unix))]
    let mut file = OpenOptions::new().write(true).create_new(true).open(path);
    let file = file
        .as_mut()
        .map_err(|_| "stage s1 output already exists or is unavailable")?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| "stage s1 output persistence failed".into())
}

fn read_bounded(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    #[cfg(unix)]
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path);
    #[cfg(not(unix))]
    let file = File::open(path);
    let file = file.map_err(|_| "stage s1 artifact unavailable")?;
    if !file
        .metadata()
        .map_err(|_| "stage s1 artifact metadata unavailable")?
        .is_file()
    {
        return Err("stage s1 artifact must be a regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "stage s1 artifact read failed")?;
    if bytes.len() > max {
        return Err("stage s1 artifact exceeds byte bound".into());
    }
    Ok(bytes)
}

#[cfg(unix)]
fn verify_private(path: &Path, directory: bool, owner: u32) -> Result<(), String> {
    let m = fs::symlink_metadata(path).map_err(|_| "private stage s1 metadata unavailable")?;
    let mode = if directory { 0o700 } else { 0o600 };
    if m.file_type().is_symlink()
        || m.uid() != owner
        || m.mode() & 0o777 != mode
        || (directory && !m.is_dir())
        || (!directory && !m.is_file())
    {
        return Err("private stage s1 type, mode or owner mismatch".into());
    }
    Ok(())
}

#[cfg(not(unix))]
fn verify_private(_: &Path, _: bool, _: u32) -> Result<(), String> {
    Err("stage s1 initializer requires Linux or macOS".into())
}

struct Staging {
    path: PathBuf,
    parent: File,
    destination: PathBuf,
    published: bool,
}

impl Staging {
    fn new(destination: &Path) -> Result<Self, String> {
        if !cfg!(any(target_os = "linux", target_os = "macos")) {
            return Err("exclusive stage s1 publication requires Linux or macOS".into());
        }
        normalized(destination)?;
        let parent_path = destination.parent().ok_or("stage s1 root parent missing")?;
        #[cfg(unix)]
        let parent = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(parent_path);
        #[cfg(not(unix))]
        let parent = File::open(parent_path);
        let parent = parent.map_err(|_| "stage s1 parent directory unavailable")?;
        #[cfg(unix)]
        if parent
            .metadata()
            .map_err(|_| "stage s1 parent metadata unavailable")?
            .mode()
            & 0o022
            != 0
        {
            return Err("stage s1 parent must not be group or world writable".into());
        }
        if destination
            .try_exists()
            .map_err(|_| "stage s1 root existence check failed")?
        {
            return Err("stage s1 root already exists".into());
        }
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| "stage s1 entropy unavailable")?;
        let path = parent_path.join(format!(".stage-s1-init-{}", hex::encode(random)));
        private_dir(&path)?;
        parent
            .sync_all()
            .map_err(|_| "stage s1 parent sync failed")?;
        Ok(Self {
            path,
            parent,
            destination: destination.to_owned(),
            published: false,
        })
    }

    fn publish(mut self) -> Result<(), String> {
        sync_tree(&self.path)?;
        #[cfg(unix)]
        {
            let source = std::ffi::CString::new(self.path.file_name().unwrap().as_bytes())
                .map_err(|_| "invalid staging name")?;
            let target = std::ffi::CString::new(self.destination.file_name().unwrap().as_bytes())
                .map_err(|_| "invalid destination name")?;
            #[cfg(target_os = "linux")]
            let status = unsafe {
                libc::renameat2(
                    self.parent.as_raw_fd(),
                    source.as_ptr(),
                    self.parent.as_raw_fd(),
                    target.as_ptr(),
                    libc::RENAME_NOREPLACE,
                )
            };
            #[cfg(target_os = "macos")]
            let status = unsafe {
                libc::renameatx_np(
                    self.parent.as_raw_fd(),
                    source.as_ptr(),
                    self.parent.as_raw_fd(),
                    target.as_ptr(),
                    libc::RENAME_EXCL,
                )
            };
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let status = -1;
            if status != 0 {
                return Err(
                    "exclusive stage s1 publication failed; existing target preserved".into(),
                );
            }
            self.published = true;
            self.parent
                .sync_all()
                .map_err(|_| "published stage s1 parent sync failed")?;
            Ok(())
        }
        #[cfg(not(unix))]
        Err("exclusive stage s1 publication unavailable".into())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn sync_tree(path: &Path) -> Result<(), String> {
    for entry in fs::read_dir(path).map_err(|_| "stage s1 sync directory unavailable")? {
        let entry = entry.map_err(|_| "stage s1 sync entry unavailable")?;
        let kind = entry
            .file_type()
            .map_err(|_| "stage s1 sync entry type unavailable")?;
        if kind.is_dir() {
            sync_tree(&entry.path())?;
        } else if kind.is_file() {
            File::open(entry.path())
                .and_then(|f| f.sync_all())
                .map_err(|_| "stage s1 artifact sync failed")?;
        } else {
            return Err("stage s1 tree must contain only regular files and directories".into());
        }
    }
    File::open(path)
        .and_then(|f| f.sync_all())
        .map_err(|_| "stage s1 directory sync failed")
}
