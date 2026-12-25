//! Fresh explicit DevLocal previews. No formal activation or network finality claim.
#[cfg(not(test))]
use super::execution_bridge as bridge;
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
use super::execution_bridge_real_tests::real_execution_bridge as bridge;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use oasis7_node::{NodeConfig, NodeRole, NodeRuntime};
use oasis7_proto::storage_profile::StorageProfileConfig;
use oasis7_runtime::{ChainResourceDerivationContext, ReleaseSecurityPolicy, blake3_hex};
use oasis7_runtime_world_host::bootstrap::bootstrap_formal_release_runtime_world as viewer_bootstrap_formal_release_runtime_world;
use oasis7_world_service::WorldIdentity;
use oasis7_world_service::ordinary_starter::{self, OrdinaryStarterPoolV1};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
#[path = "preview_world_init_archive.rs"]
mod archive;
#[path = "preview_world_init_fs.rs"]
mod files;
#[path = "preview_world_init_origin.rs"]
mod origin;
#[path = "preview_world_init_provider.rs"]
mod provider;
pub(super) use origin::verify_existing_origin;

const SCHEMA: &str = "oasis7.devlocal.preview-world-init/v1";
const GENESIS_DOMAIN: &str = "oasis7.devlocal.preview-genesis/v1";
const CLAIM: &str =
    "fresh_devlocal_technical_preview_not_governed_activation_or_formal_network_finality";
const LEGACY_RECEIPT_SCHEMA: &str = "v1:world_id,node_id,genesis_nonce,genesis_digest,service_public_key,reader_public_key,status_bind,initial_height,commit,artifact_hashes,relative_paths,source_hash,claim,node_scoped_signature";
const PROVIDER_RECEIPT_SCHEMA: &str = "v1:preview-receipt-with-explicit-devlocal-provider-profile";
const ORDINARY_STARTER_RECEIPT_SCHEMA: &str =
    "v1:preview-receipt-with-finite-public-ordinary-starter";
const PROVIDER_AND_ORDINARY_STARTER_RECEIPT_SCHEMA: &str =
    "v1:preview-receipt-with-explicit-devlocal-provider-profile-and-finite-public-ordinary-starter";
const RECEIPT_SCHEMA: &str = "v1:world_id,node_id,genesis_nonce,genesis_digest,service_public_key,reader_public_key,status_bind,initial_height,commit,artifact_hashes,initial_publication_proof_hash,relative_paths,source_hash,claim,node_scoped_signature";
const SIGNATURE_DOMAIN: &[u8] = b"oasis7.devlocal.preview-init-receipt/v1\0";
const STARTER_OC_CLAIM_AMOUNT: u64 = 100_000_000;
fn source_hash() -> String {
    blake3_hex(
        &[
            include_bytes!("preview_world_init.rs").as_slice(),
            include_bytes!("preview_world_init_fs.rs").as_slice(),
            include_bytes!("preview_world_init_archive.rs").as_slice(),
            include_bytes!("preview_world_init_origin.rs").as_slice(),
            include_bytes!("preview_world_init_provider.rs").as_slice(),
            ordinary_starter::initializer_source_bytes(),
            include_bytes!("local_provider_setup.rs").as_slice(),
            include_bytes!("execution_bridge/world_service_read.rs").as_slice(),
        ]
        .concat(),
    )
}

#[derive(Clone)]
struct Options {
    root: PathBuf,
    key_dir: PathBuf,
    world_id: String,
    node_id: String,
    genesis_nonce: String,
    status_bind: SocketAddr,
    provider: Option<provider::Inputs>,
    ordinary_starter: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ordinary_starter: Option<OrdinaryStarterPoolV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<provider::Commitment>,
    schema: String,
    claim: String,
    storage_profile: String,
    world: WorldIdentity,
    node_id: String,
    genesis_nonce: String,
    service_public_key: String,
    reader_public_key: String,
    status_bind: SocketAddr,
    initial_height: u64,
    published_commit: Value,
    genesis_artifact_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    initial_publication_proof_hash: Option<String>,
    consumer_public_config_hash: String,
    initializer_source_hash: String,
    receipt_schema_hash: String,
    relative_paths: Value,
    node_scoped_signature: String,
}
fn receipt_schema_matches(receipt: &Receipt) -> bool {
    let h = |s: &str| receipt.receipt_schema_hash == blake3_hex(s.as_bytes());
    if receipt.ordinary_starter.is_some() && receipt.provider.is_some() {
        h(PROVIDER_AND_ORDINARY_STARTER_RECEIPT_SCHEMA)
    } else if receipt.ordinary_starter.is_some() {
        h(ORDINARY_STARTER_RECEIPT_SCHEMA)
    } else if receipt.provider.is_some() {
        h(PROVIDER_RECEIPT_SCHEMA)
    } else {
        h(RECEIPT_SCHEMA) || h(LEGACY_RECEIPT_SCHEMA)
    }
}
fn receipt_payload(receipt: &Receipt) -> Result<Vec<u8>, String> {
    let mut value = json!(receipt);
    value
        .as_object_mut()
        .ok_or("invalid preview receipt object")?
        .remove("node_scoped_signature");
    Ok([SIGNATURE_DOMAIN, encode(value)?.as_slice()].concat())
}
fn relative_paths() -> Value {
    json!({"world":"world","records":"records","store":"store","execution_state":"state.json","initial_artifact":"genesis/initial-artifact.json","initial_publication_proof":"genesis/initial-publication/manifest.json","viewer_public":"viewer.public.json","viewer_environment":"private/viewer.env"})
}

pub(super) fn run<'a>(args: impl Iterator<Item = &'a str>) -> Result<(), String> {
    let options = parse(args)?;
    let receipt = initialize(&options)?;
    println!(
        "{}",
        serde_json::to_string(&receipt).map_err(|_| "preview receipt serialization failed")?
    );
    Ok(())
}
fn parse<'a>(args: impl Iterator<Item = &'a str>) -> Result<Options, String> {
    let mut values = std::collections::BTreeMap::new();
    let mut args = args.peekable();
    while let Some(name) = args.next() {
        if name == "--help" || name == "-h" {
            return Err(help().into());
        }
        if ![
            "--root",
            "--key-dir",
            "--world-id",
            "--node-id",
            "--genesis-nonce",
            "--status-bind",
            "--profile",
            "--ordinary-starter",
            "--provider-wasm",
            "--provider-metadata",
            "--provider-agent-id",
            "--provider-owner-binding",
            "--provider-finality-block-hash",
            "--provider-allowance",
        ]
        .contains(&name)
        {
            return Err("unknown initialize-preview-world argument".into());
        }
        let value = args
            .next()
            .filter(|v| !v.is_empty())
            .ok_or("missing preview argument value")?;
        if values.insert(name, value).is_some() {
            return Err("duplicate preview argument".into());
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
        provider: provider::parse(&values)?,
        ordinary_starter: match values.get("--ordinary-starter").copied() {
            None => false,
            Some("ordinary-industrial-starter-v1") => true,
            Some(_) => return Err("unsupported ordinary starter profile".into()),
        },
        status_bind: required("--status-bind")?
            .parse()
            .map_err(|_| "invalid preview status bind")?,
    };
    for id in [&options.world_id, &options.node_id] {
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(
                "preview world and node identifiers must be exact canonical identifiers".into(),
            );
        }
    }
    if options.genesis_nonce.len() != 64
        || !options
            .genesis_nonce
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("genesis nonce must be 32-byte lowercase hex; it is an initialization nonce, not a gameplay seed".into());
    }
    if !options.status_bind.ip().is_loopback() || options.status_bind.port() == 0 {
        return Err("preview status bind must be a nonzero loopback socket".into());
    }
    files::normalized(&options.root)?;
    files::normalized(&options.key_dir)?;
    Ok(options)
}
fn help() -> &'static str {
    "Usage: oasis7_chain_runtime initialize-preview-world --root <fresh-absolute-private-root> --world-id <exact-id> --node-id <exact-id> --key-dir <existing-0700-node-config> --genesis-nonce <64-lowercase-hex> --status-bind <loopback-ip:port>\nUses only genuine Runtime and NodeRuntime local commits; no formal activation/finality. Default profile is public-read only; explicit --profile devlocal-provider-v1 requires --provider-wasm, --provider-metadata, --provider-agent-id, --provider-owner-binding, --provider-finality-block-hash and --provider-allowance (1..128). Optional --ordinary-starter ordinary-industrial-starter-v1 publishes 32 finite multi-biome public homestead slots with canonical 5-batch survival materials, power, and finite ecosystem starter OC backing; participant admission must still be configured through its existing authority path, and it may be combined with --profile devlocal-provider-v1. Existing complete matching roots are verified read-only; partial or conflicting roots are rejected."
}
fn canonical(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: std::collections::BTreeMap<_, _> = map.into_iter().collect();
            Value::Object(sorted.into_iter().map(|(k, v)| (k, canonical(v))).collect())
        }
        Value::Array(values) => Value::Array(values.into_iter().map(canonical).collect()),
        other => other,
    }
}
fn encode(value: Value) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&canonical(value))
        .map_err(|_| "canonical preview artifact encoding failed".into())
}
fn key_owner(path: &Path) -> Result<u32, String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(std::fs::metadata(path)
            .map_err(|_| "preview owner metadata unavailable")?
            .uid())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err("preview initializer requires Linux or macOS".into())
    }
}
#[derive(Serialize, Deserialize)]
struct InitialCommitEnvelope {
    version: u8,
    world_id: String,
    node_id: String,
    record: oasis7_distfs::FileReplicationRecord,
    payload: Vec<u8>,
    public_key_hex: Option<String>,
    signature_hex: Option<String>,
}
#[derive(Serialize)]
struct InitialCommitSigningPayload<'a> {
    version: u8,
    world_id: &'a str,
    node_id: &'a str,
    record: &'a oasis7_distfs::FileReplicationRecord,
    payload: &'a [u8],
    public_key_hex: Option<&'a str>,
}
fn verify_signed_initial_commit(
    options: &Options,
    height: u64,
    record_bytes: &[u8],
    envelope_bytes: &[u8],
) -> Result<(), String> {
    let (key, _) = super::node_keypair_config::read_existing_node_keypair_in_secure_config_dir(
        &options.key_dir,
    )?;
    let expected = super::derive_node_consensus_signer_keypair(&options.node_id, &key)?;
    let envelope: InitialCommitEnvelope =
        serde_json::from_slice(envelope_bytes).map_err(|_| "initial consensus envelope invalid")?;
    let message: Value = serde_json::from_slice(&envelope.payload)
        .map_err(|_| "initial consensus commit invalid")?;
    if envelope.version != 1
        || envelope.world_id != options.world_id
        || envelope.node_id != options.node_id
        || message["world_id"] != options.world_id
        || message["node_id"] != options.node_id
        || message["height"] != height
        || envelope.public_key_hex.as_deref() != Some(expected.public_key_hex.as_str())
        || envelope.record.writer_id != expected.public_key_hex
    {
        return Err("initial consensus signer or world binding rejected".into());
    }
    let record: Value =
        serde_json::from_slice(record_bytes).map_err(|_| "initial execution record invalid")?;
    if envelope.record.world_id != options.world_id
        || envelope.record.content_hash != blake3_hex(&envelope.payload)
        || envelope.record.size_bytes != envelope.payload.len() as u64
        || message["execution_block_hash"] != record["execution_block_hash"]
        || message["execution_state_root"] != record["execution_state_root"]
        || message["block_hash"] != record["node_block_hash"]
        || message["action_root"] != record["action_root"]
    {
        return Err("initial signed consensus commit differs from pinned execution record".into());
    }
    let signed = InitialCommitSigningPayload {
        version: envelope.version,
        world_id: &envelope.world_id,
        node_id: &envelope.node_id,
        record: &envelope.record,
        payload: &envelope.payload,
        public_key_hex: envelope.public_key_hex.as_deref(),
    };
    let public: [u8; 32] = hex::decode(&expected.public_key_hex)
        .map_err(|_| "initial consensus key invalid")?
        .try_into()
        .map_err(|_| "initial consensus key invalid")?;
    let signature = Signature::from_slice(
        &hex::decode(
            envelope
                .signature_hex
                .as_deref()
                .ok_or("initial consensus signature missing")?,
        )
        .map_err(|_| "initial consensus signature invalid")?,
    )
    .map_err(|_| "initial consensus signature invalid")?;
    VerifyingKey::from_bytes(&public)
        .map_err(|_| "initial consensus key invalid")?
        .verify_strict(
            &serde_json::to_vec(&signed).map_err(|_| "initial consensus encoding invalid")?,
            &signature,
        )
        .map_err(|_| "initial consensus signature rejected".into())
}
fn preview_node_config(
    options: &Options,
    key: &super::node_keypair_config::NodeKeypairConfig,
    replication_root: &Path,
) -> Result<NodeConfig, String> {
    let mut config = NodeConfig::new(&options.node_id, &options.world_id, NodeRole::Sequencer)
        .and_then(|c| c.with_tick_interval(Duration::from_millis(50)))
        .map_err(|_| "preview node configuration failed")?;
    let bindings = super::build_validator_signer_public_keys(
        &config.pos_config.validators,
        key,
        &std::collections::BTreeMap::new(),
    )?;
    config.pos_config = config
        .pos_config
        .with_validator_signer_public_keys(bindings)
        .map_err(|_| "preview provisioned validator signer binding failed")?;
    let replication = super::build_node_replication_config(
        &options.node_id,
        replication_root,
        key,
        &StorageProfileConfig::default(),
        &[],
        &[],
        false,
    )?;
    Ok(config.with_replication(replication))
}
fn initialize(options: &Options) -> Result<Receipt, String> {
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return Err(
            "preview initialization requires Linux or macOS; no storage was initialized".into(),
        );
    }
    let (node_key, _) =
        super::node_keypair_config::read_existing_node_keypair_in_secure_config_dir(
            &options.key_dir,
        )?;
    let service = super::build_feedback_submit_signer(&options.node_id, &node_key)?;
    let owner = key_owner(&options.key_dir)?;
    files::verify_private(&options.key_dir, true, owner)?;
    files::verify_private(&options.key_dir.join("node-keypair.toml"), false, owner)?;
    if options
        .root
        .try_exists()
        .map_err(|_| "preview root existence check failed")?
    {
        return verify_existing(options, &service.public_key_hex, owner);
    }
    let stage = files::Staging::new(&options.root)?;
    if key_owner(&stage.path)? != owner {
        return Err("preview initializer must run as the node identity owner".into());
    }
    for name in ["world", "records", "store", "private", "genesis"] {
        files::private_dir(&stage.path.join(name))?;
    }
    let (mut world, config) = viewer_bootstrap_formal_release_runtime_world()?;
    let starter_pool = if options.ordinary_starter {
        let claim_slots =
            u64::try_from(ordinary_starter::SLOT_COUNT + usize::from(options.provider.is_some()))
                .map_err(|_| "starter ecosystem pool slot count overflow")?;
        let ecosystem_pool_budget = claim_slots
            .checked_mul(STARTER_OC_CLAIM_AMOUNT)
            .ok_or("starter ecosystem pool total overflow")?;
        world.set_main_token_supply(oasis7_runtime::MainTokenSupplyState {
            total_supply: widen_token_amount(ecosystem_pool_budget),
            circulating_supply: 0,
            total_issued: widen_token_amount(ecosystem_pool_budget),
            total_burned: 0,
        });
        world
            .set_main_token_treasury_balance(
                oasis7_runtime::MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
                widen_token_amount(ecosystem_pool_budget),
            )
            .map_err(|error| format!("preview ecosystem pool funding: {error:?}"))?;
        Some(ordinary_starter::initialize(&mut world)?)
    } else {
        None
    };
    if options.provider.is_some() {
        // This explicit fresh profile selects the same DevLocal policy as
        // canonical W3 creation, before ordinary Runtime module admission.
        world = world.with_release_security_policy(ReleaseSecurityPolicy::default());
    }
    let prepared_provider = options
        .provider
        .as_ref()
        .map(|input| provider::prepare(&mut world, options, input))
        .transpose()?;
    let mut artifact_value = json!({
        "domain":GENESIS_DOMAIN,"world_id":options.world_id,"node_id":options.node_id,
        "genesis_nonce":options.genesis_nonce,"service_public_key":service.public_key_hex,
        "preset":"formal_release_runtime_world","configuration":config,
        "initial_snapshot":world.snapshot(),"initial_journal":world.journal(),
    });
    if let Some(prepared) = &prepared_provider {
        artifact_value["provider"] = json!(prepared.commitment);
    }
    if let Some(pool) = &starter_pool {
        artifact_value["ordinary_starter"] = json!(pool);
    }
    let artifact = encode(artifact_value)?;
    let artifact_hash = blake3_hex(&artifact);
    let identity = WorldIdentity {
        world_id: options.world_id.clone(),
        genesis_digest: format!("blake3:{artifact_hash}"),
    };
    if world.state().time == 0 {
        return Err("canonical preview preset must have a real initial Runtime boundary".into());
    }
    if prepared_provider.is_none() {
        world
            .bind_cognition_runtime(&options.world_id, "main", 0, None, "pending", 0)
            .map_err(|_| "preview Runtime binding failed")?;
    }
    if let Some(pool) = &starter_pool {
        let height = world.state().time;
        let hash = world
            .current_manifest_hash()
            .map_err(|_| "preview manifest unavailable")?;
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
            "devlocal-preview-initialization-v1",
        );
        let restore_policy = if prepared_provider.is_some() {
            ReleaseSecurityPolicy::default()
        } else {
            ReleaseSecurityPolicy::production_hardened()
        };
        world = oasis7_runtime_world_host::world::from_snapshot_with_release_security_policy(
            snapshot,
            world.journal().clone(),
            restore_policy,
        )
        .map_err(|error| format!("ordinary starter bound genesis restore: {error:?}"))?;
        ordinary_starter::publish(&mut world, pool)?;
    }
    let initial_height = world.state().time;
    let manifest_hash = world
        .current_manifest_hash()
        .map_err(|_| "preview manifest unavailable")?;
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
            "devlocal-preview-initialization-v1",
        )
        .map_err(|_| "preview initial world persistence failed")?;
    files::write_new(&stage.path.join("genesis/initial-artifact.json"), &artifact)?;
    files::write_new(
        &stage.path.join("world/world-service-identity.json"),
        &encode(json!(&identity))?,
    )?;
    let local_boundary_hash = blake3_hex(&encode(
        json!({"domain":"oasis7.devlocal.preview-setup-boundary/v1","genesis":identity,"height":initial_height}),
    )?);
    let bootstrap = bridge::derive_local_execution_bootstrap(
        &stage.path.join("world"),
        &stage.path.join("records"),
        &options.world_id,
        initial_height,
        &local_boundary_hash,
        &ReleaseSecurityPolicy::default(),
    )?;
    let driver = bridge::NodeRuntimeExecutionDriver::new_with_local_bootstrap(
        stage.path.join("state.json"),
        stage.path.join("world"),
        stage.path.join("records"),
        stage.path.join("store"),
        &StorageProfileConfig::default(),
        bootstrap.clone(),
    )?;
    let config = preview_node_config(options, &node_key, &stage.path.join("replication"))?;
    let mut node = NodeRuntime::new(config)
        .with_execution_hook(driver)
        .with_local_execution_bootstrap(bootstrap);
    node.start()
        .map_err(|_| "preview local node start failed")?;
    let until = Instant::now() + Duration::from_secs(10);
    let mut committed = false;
    while Instant::now() < until {
        let snapshot = node.snapshot();
        if snapshot.last_error.is_some() {
            break;
        }
        if snapshot.consensus.committed_height > initial_height {
            committed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    node.stop().map_err(|_| "preview local node stop failed")?;
    if !committed {
        return Err("preview real local commit did not complete within ten seconds".into());
    }
    let pinned = bridge::world_service_read::pin(
        &stage.path.join("records"),
        &stage.path.join("store"),
        &identity,
        None,
    )?;
    if pinned.commit.position <= initial_height {
        return Err("preview CAS publication did not advance real commit".into());
    }
    if let Some(prepared) = &prepared_provider {
        provider::verify_initial(&pinned.world, &prepared.commitment)?;
        provider::publish(
            &stage.path,
            options,
            &identity,
            &service.public_key_hex,
            prepared,
        )?;
    }
    let initial_publication_proof_hash =
        archive::publish(&stage.path, options, &identity, &pinned.commit)?;
    let _ = bridge::derive_service_execution_bootstrap(
        &stage.path.join("world"),
        &stage.path.join("records"),
        &stage.path.join("store"),
        &options.world_id,
    )?;
    let mut reader = [0; 32];
    getrandom::fill(&mut reader).map_err(|_| "preview reader entropy unavailable")?;
    let reader_key = ed25519_dalek::SigningKey::from_bytes(&reader);
    let reader_public = hex::encode(reader_key.verifying_key().to_bytes());
    let public_config = encode(
        json!({"schema":"oasis7.devlocal.preview-viewer/v1","endpoint":format!("http://{}",options.status_bind),"world":identity,"scope":"public","service_public_key":service.public_key_hex,"reader_public_key":reader_public,"read_private_key_file":"private/public-reader.key","claim":CLAIM}),
    )?;
    files::write_new(&stage.path.join("private/public-reader.key"), &reader)?;
    let env = format!(
        "OASIS7_WORLD_SERVICE_ENDPOINT=http://{}\nOASIS7_WORLD_SERVICE_PUBLIC_KEY={}\nOASIS7_WORLD_SERVICE_WORLD_ID={}\nOASIS7_WORLD_SERVICE_GENESIS_DIGEST={}\nOASIS7_WORLD_SERVICE_SCOPE=public\nOASIS7_WORLD_SERVICE_READ_PRIVATE_KEY={}\n",
        options.status_bind,
        service.public_key_hex,
        options.world_id,
        identity.genesis_digest,
        hex::encode(reader)
    );
    files::write_new(&stage.path.join("private/viewer.env"), env.as_bytes())?;
    files::write_new(&stage.path.join("viewer.public.json"), &public_config)?;
    let mut receipt = Receipt {
        ordinary_starter: starter_pool,
        provider: prepared_provider.map(|prepared| prepared.commitment),
        schema: SCHEMA.into(),
        claim: CLAIM.into(),
        storage_profile: "dev_local".into(),
        world: identity,
        node_id: options.node_id.clone(),
        genesis_nonce: options.genesis_nonce.clone(),
        service_public_key: service.public_key_hex,
        reader_public_key: reader_public,
        status_bind: options.status_bind,
        initial_height,
        published_commit: json!(pinned.commit),
        genesis_artifact_hash: artifact_hash,
        initial_publication_proof_hash: Some(initial_publication_proof_hash),
        consumer_public_config_hash: blake3_hex(&public_config),
        initializer_source_hash: source_hash(),
        receipt_schema_hash: blake3_hex(
            if options.ordinary_starter && options.provider.is_some() {
                PROVIDER_AND_ORDINARY_STARTER_RECEIPT_SCHEMA
            } else if options.ordinary_starter {
                ORDINARY_STARTER_RECEIPT_SCHEMA
            } else if options.provider.is_some() {
                PROVIDER_RECEIPT_SCHEMA
            } else {
                RECEIPT_SCHEMA
            }
            .as_bytes(),
        ),
        relative_paths: relative_paths(),
        node_scoped_signature: String::new(),
    };
    let private: [u8; 32] = hex::decode(&service.private_key_hex)
        .map_err(|_| "invalid node-scoped preview signer")?
        .try_into()
        .map_err(|_| "invalid node-scoped preview signer")?;
    receipt.node_scoped_signature = hex::encode(
        SigningKey::from_bytes(&private)
            .sign(&receipt_payload(&receipt)?)
            .to_bytes(),
    );
    files::write_new(
        &stage.path.join("initialization-receipt.json"),
        &encode(json!(&receipt))?,
    )?;
    let _ = verify_at(&stage.path, options, &receipt.service_public_key, owner)?;
    stage.publish()?;
    Ok(receipt)
}
fn verify_existing(options: &Options, service_public: &str, owner: u32) -> Result<Receipt, String> {
    verify_at(&options.root, options, service_public, owner)
}
fn verify_at(
    root: &Path,
    options: &Options,
    service_public: &str,
    owner: u32,
) -> Result<Receipt, String> {
    files::normalized(root)?;
    files::verify_private(root, true, owner)?;
    let receipt: Receipt = serde_json::from_slice(&files::read_bounded(
        &root.join("initialization-receipt.json"),
        256 * 1024,
    )?)
    .map_err(|_| "complete preview receipt required; partial root cannot be repaired")?;
    if receipt.schema != SCHEMA
        || receipt.claim != CLAIM
        || receipt.storage_profile != "dev_local"
        || receipt.world.world_id != options.world_id
        || receipt.node_id != options.node_id
        || receipt.genesis_nonce != options.genesis_nonce
        || receipt.status_bind != options.status_bind
        || receipt.service_public_key != service_public
        || !provider::matches_inputs(options.provider.as_ref(), receipt.provider.as_ref())?
        || options.ordinary_starter != receipt.ordinary_starter.is_some()
        || (!receipt_schema_matches(&receipt))
    {
        return Err(
            "existing preview receipt does not match exact requested initialization".into(),
        );
    }
    let public: [u8; 32] = hex::decode(service_public)
        .map_err(|_| "invalid preview service pin")?
        .try_into()
        .map_err(|_| "invalid preview service pin")?;
    let signature = Signature::from_slice(
        &hex::decode(&receipt.node_scoped_signature)
            .map_err(|_| "invalid preview receipt signature")?,
    )
    .map_err(|_| "invalid preview receipt signature")?;
    VerifyingKey::from_bytes(&public)
        .map_err(|_| "invalid preview service pin")?
        .verify_strict(&receipt_payload(&receipt)?, &signature)
        .map_err(|_| "node-scoped preview receipt signature rejected")?;
    let original: oasis7_world_service::CommitRef =
        serde_json::from_value(receipt.published_commit.clone())
            .map_err(|_| "preview original commit invalid")?;
    if receipt.initial_publication_proof_hash.is_none() {
        return Err(
            "existing preview world has no archived initial publication proof; restore from a verified backup; no repair performed".into(),
        );
    }
    archive::verify(root, options, &receipt, &original, owner)?;
    if receipt.initializer_source_hash != source_hash()
        || receipt.relative_paths != relative_paths()
    {
        return Err(
            "existing preview receipt does not match exact initializer source and paths".into(),
        );
    }
    let artifact = files::read_bounded(
        &root.join("genesis/initial-artifact.json"),
        16 * 1024 * 1024,
    )?;
    let value: Value =
        serde_json::from_slice(&artifact).map_err(|_| "preview genesis artifact invalid")?;
    if artifact != encode(value.clone())?
        || blake3_hex(&artifact) != receipt.genesis_artifact_hash
        || receipt.world.genesis_digest != format!("blake3:{}", receipt.genesis_artifact_hash)
        || value["domain"] != GENESIS_DOMAIN
        || value["world_id"] != options.world_id
        || value["node_id"] != options.node_id
        || value["genesis_nonce"] != options.genesis_nonce
        || value["service_public_key"] != service_public
        || value.get("provider")
            != receipt
                .provider
                .as_ref()
                .map(serde_json::to_value)
                .transpose()
                .map_err(|_| "provider commitment encoding failed")?
                .as_ref()
        || value.get("ordinary_starter")
            != receipt
                .ordinary_starter
                .as_ref()
                .map(serde_json::to_value)
                .transpose()
                .map_err(|_| "ordinary starter commitment encoding failed")?
                .as_ref()
    {
        return Err("preview genesis digest or scope mismatch".into());
    }
    let identity = bridge::world_service_read::identity(&root.join("world"), &options.world_id)?;
    if identity != receipt.world {
        return Err("preview identity differs from admitted genesis".into());
    }
    let current = bridge::world_service_read::pin(
        &root.join("records"),
        &root.join("store"),
        &identity,
        None,
    )?;
    if current.commit.position < original.position {
        return Err("preview committed head regressed".into());
    }
    let _ = bridge::derive_service_execution_bootstrap(
        &root.join("world"),
        &root.join("records"),
        &root.join("store"),
        &options.world_id,
    )?;
    files::verify_private(&root.join("private"), true, owner)?;
    files::verify_private(&root.join("private/public-reader.key"), false, owner)?;
    files::verify_private(&root.join("private/viewer.env"), false, owner)?;
    let seed: [u8; 32] = files::read_bounded(&root.join("private/public-reader.key"), 32)?
        .try_into()
        .map_err(|_| "invalid private preview reader")?;
    if hex::encode(
        ed25519_dalek::SigningKey::from_bytes(&seed)
            .verifying_key()
            .to_bytes(),
    ) != receipt.reader_public_key
    {
        return Err("preview reader public pin mismatch".into());
    }
    let public = files::read_bounded(&root.join("viewer.public.json"), 64 * 1024)?;
    let expected_public = encode(
        json!({"schema":"oasis7.devlocal.preview-viewer/v1","endpoint":format!("http://{}",options.status_bind),"world":identity,"scope":"public","service_public_key":service_public,"reader_public_key":receipt.reader_public_key,"read_private_key_file":"private/public-reader.key","claim":CLAIM}),
    )?;
    if blake3_hex(&public) != receipt.consumer_public_config_hash || public != expected_public {
        return Err("preview consumer configuration hash or scope mismatch".into());
    }
    let expected_env = format!(
        "OASIS7_WORLD_SERVICE_ENDPOINT=http://{}\nOASIS7_WORLD_SERVICE_PUBLIC_KEY={}\nOASIS7_WORLD_SERVICE_WORLD_ID={}\nOASIS7_WORLD_SERVICE_GENESIS_DIGEST={}\nOASIS7_WORLD_SERVICE_SCOPE=public\nOASIS7_WORLD_SERVICE_READ_PRIVATE_KEY={}\n",
        options.status_bind,
        service_public,
        options.world_id,
        identity.genesis_digest,
        hex::encode(seed)
    );
    if files::read_bounded(&root.join("private/viewer.env"), 8192)? != expected_env.as_bytes() {
        return Err("private preview consumer configuration mismatch".into());
    }
    if let Some(commitment) = &receipt.provider {
        provider::verify_outputs(root, options, &identity, service_public, commitment, owner)?;
    }
    Ok(receipt)
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[path = "preview_world_init_tests.rs"]
mod tests;

fn widen_token_amount<T: From<u64>>(value: u64) -> T {
    T::from(value)
}
