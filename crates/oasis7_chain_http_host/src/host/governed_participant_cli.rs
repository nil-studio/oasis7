//! Production-hardened Stage S1 governed participant policy offline CLI.
//! Enforces `ReleaseSecurityPolicy::production_hardened()` across `inspect-head`,
//! `prepare`, `finalize`, `apply-boundary`, and `apply-store`; never attaches `DevLocalParticipantAuthority`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use oasis7_chain_execution_bridge::execution_bridge::{self as bridge, governed_participant_admin};
use oasis7_chain_node_ops::governed_participant_policy::{
    DEFAULT_GOVERNED_POLICY_PROPOSAL_AUTHOR, GovernedParticipantPolicyBundleV1,
    PreparedGovernedParticipantPolicyV1, assemble_governed_policy,
    is_governed_bundle_already_installed, prepare_governed_policy,
    require_production_hardened_governed_world,
};
use oasis7_client_api::world_service::{
    CommitRef, ExecutionBinding, SignedReadRequest, WorldIdentity,
    participant_identity_snapshot::IdentitySnapshot,
};
use oasis7_client_storage::{private_key_file::read_private_key_file, private_storage};
use oasis7_node::{NodeConfig, NodeRole, NodeRuntime};
use oasis7_proto::storage_profile::{StorageProfile, StorageProfileConfig};
use oasis7_runtime::{ObserverReadLimits, ReleaseSecurityPolicy, World, blake3_hex};
use oasis7_world_state::service_admission::{
    participant::ParticipantEntryPolicyV1, participant_policy::ParticipantMigrationBindingV1,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

#[cfg(test)]
#[path = "governed_participant_cli_tests.rs"]
mod tests;

const MAX_JSON_BYTES: usize = 16 * 1024 * 1024;
const MAX_BUNDLE_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_WORLD_CBOR_BYTES: usize = 64 * 1024 * 1024;

const HELP: &str = "participant-policy inspect-head --config <private-inspect-config> --output <new-private-commit> | prepare --config <private-config> --output <new-private-prestate> | finalize --config <private-config> --prepared <private-prestate> --identity-snapshot <consistent-export> --policy <private-policy> --entries <owner-signed-entries> --issuer-key <private-raw32> --governor-keys <private-governor-key-map> --output <new-private-bundle> | apply-boundary --config <private-config> --bundle <private-bundle> --output-snapshot <new-private-snapshot-cbor> --output-journal <new-private-journal-cbor> | apply-store --config <private-config> --bundle <private-bundle> --node-id <exact-id> --key-dir <existing-0700-node-config> --execution-bridge-state <state-json> --output <new-private-commit>\nOperates strictly under ReleaseSecurityPolicy::production_hardened() and writer-lock exclusion.";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum GovernedPolicyWorldSourceV1 {
    CborBoundary {
        lock_directory: PathBuf,
        snapshot_file: PathBuf,
        journal_file: PathBuf,
    },
    ExecutionStore {
        world_directory: PathBuf,
        execution_records_directory: PathBuf,
        storage_root: PathBuf,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GovernedInspectConfigV1 {
    pub(crate) world: WorldIdentity,
    pub(crate) source: GovernedPolicyWorldSourceV1,
    pub(crate) world_identity_scope: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GovernedPolicyConfigV1 {
    pub(crate) world: WorldIdentity,
    pub(crate) source: GovernedPolicyWorldSourceV1,
    pub(crate) expected_head: CommitRef,
    pub(crate) finality_epoch_id: u64,
    pub(crate) world_identity_scope: String,
    #[serde(default)]
    pub(crate) proposal_author: Option<String>,
}

impl From<&GovernedPolicyConfigV1> for GovernedInspectConfigV1 {
    fn from(cfg: &GovernedPolicyConfigV1) -> Self {
        Self {
            world: cfg.world.clone(),
            source: cfg.source.clone(),
            world_identity_scope: cfg.world_identity_scope.clone(),
        }
    }
}

struct ZeroizedGovernorSeeds(BTreeMap<String, [u8; 32]>);

impl Drop for ZeroizedGovernorSeeds {
    fn drop(&mut self) {
        for seed in self.0.values_mut() {
            seed.fill(0);
            std::hint::black_box(&*seed);
        }
    }
}

struct TempPrivateReplicationDir(PathBuf);

impl TempPrivateReplicationDir {
    fn new(parent: &Path) -> Result<Self, String> {
        canonical(parent)?;
        let mut rnd = [0u8; 16];
        getrandom::fill(&mut rnd).map_err(|_| "governed store staging entropy unavailable")?;
        let dir = parent.join(format!(".governed-apply-rep-{}", hex::encode(rnd)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&dir)
                .map_err(|e| format!("governed store staging directory failed: {e}"))?;
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir(&dir)
                .map_err(|e| format!("governed store staging directory failed: {e}"))?;
        }
        Ok(Self(dir))
    }
}

impl Drop for TempPrivateReplicationDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) fn run<'a>(mut args: impl Iterator<Item = &'a str>) -> Result<(), String> {
    let command = args.next().ok_or(HELP)?;
    let allowed: &[&str] = match command {
        "inspect-head" | "prepare" => &["--config", "--output"],
        "finalize" => &[
            "--config",
            "--prepared",
            "--identity-snapshot",
            "--policy",
            "--entries",
            "--issuer-key",
            "--governor-keys",
            "--output",
        ],
        "apply-boundary" => &[
            "--config",
            "--bundle",
            "--output-snapshot",
            "--output-journal",
        ],
        "apply-store" => &[
            "--config",
            "--bundle",
            "--node-id",
            "--key-dir",
            "--execution-bridge-state",
            "--output",
        ],
        _ => return Err(HELP.into()),
    };
    let collected: Vec<_> = args.collect();
    if collected.len() != allowed.len() * 2 {
        return Err(HELP.into());
    }
    let mut options = BTreeMap::new();
    for pair in collected.chunks_exact(2) {
        if !allowed.contains(&pair[0]) || options.insert(pair[0], pair[1]).is_some() {
            return Err(HELP.into());
        }
    }

    if command == "inspect-head" {
        let config: GovernedInspectConfigV1 = read_private_json(Path::new(options["--config"]))?;
        validate_inspect_config(&config)?;
        let output = Path::new(options["--output"]);
        validate_output_outside_sources(&config.source, output)?;
        let _lock = acquire_source_writer_lock(&config.source)?;
        let (_, commit) = load_production_hardened_world(&config, None)?;
        publish_private_json(output, &commit)?;
        println!(
            "{{\"state\":\"canonical_head_validated\",\"world_written\":false,\"bundle_created\":false}}"
        );
        return Ok(());
    }

    let config: GovernedPolicyConfigV1 = read_private_json(Path::new(options["--config"]))?;
    validate_policy_config(&config)?;
    let inspect_cfg = GovernedInspectConfigV1::from(&config);

    if command == "apply-boundary" {
        let out_snap = Path::new(options["--output-snapshot"]);
        let out_jour = Path::new(options["--output-journal"]);
        validate_output_outside_sources(&config.source, out_snap)?;
        validate_output_outside_sources(&config.source, out_jour)?;
        if out_snap == out_jour {
            return Err("output snapshot and output journal must be distinct paths".into());
        }
        let bundle: GovernedParticipantPolicyBundleV1 =
            read_private_json(Path::new(options["--bundle"]))?;
        if bundle.world != config.world || bundle.expected_head != config.expected_head {
            return Err("governed policy bundle world or head differs from config".into());
        }
        let _lock = acquire_source_writer_lock(&config.source)?;
        let (world, _) = load_production_hardened_world(&inspect_cfg, Some(&config.expected_head))?;
        let staged = governed_participant_admin::stage_governed_policy_candidate(&world, &bundle)?
            .ok_or("governed participant policy bundle is already installed at current head")?;
        publish_cbor_boundary_pair(out_snap, out_jour, &staged)?;
        println!(
            "{{\"state\":\"validated_boundary_published\",\"world_written\":true,\"release_security_policy\":\"production_hardened\"}}"
        );
        return Ok(());
    }

    if command == "apply-store" {
        let output = Path::new(options["--output"]);
        let state_path = Path::new(options["--execution-bridge-state"]);
        let key_dir = Path::new(options["--key-dir"]);
        let node_id = options["--node-id"];
        if node_id.is_empty()
            || node_id.len() > 128
            || !node_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err("apply-store node_id must be a canonical identifier".into());
        }
        canonical(key_dir)?;
        validate_output_outside_sources(&config.source, output)?;
        validate_output_outside_sources(&config.source, state_path)?;
        if output == state_path {
            return Err("apply-store output and execution-bridge-state must be distinct".into());
        }
        if output.symlink_metadata().is_ok() {
            return Err("output exists; original material retained".into());
        }
        match state_path.symlink_metadata() {
            Ok(meta) if !meta.file_type().is_symlink() && meta.is_file() => {}
            Ok(_) => {
                return Err("execution-bridge-state must be a regular non-symlink file".into());
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                return Err("execution-bridge-state metadata unavailable".into());
            }
        }
        let GovernedPolicyWorldSourceV1::ExecutionStore {
            world_directory,
            execution_records_directory,
            storage_root,
        } = &config.source
        else {
            return Err("apply-store requires an execution_store source".into());
        };
        let bundle: GovernedParticipantPolicyBundleV1 =
            read_private_json(Path::new(options["--bundle"]))?;
        if bundle.world != config.world || bundle.expected_head != config.expected_head {
            return Err("governed policy bundle world or head differs from config".into());
        }
        let (node_key, _) =
            super::node_keypair_config::read_existing_node_keypair_in_secure_config_dir(key_dir)?;
        let mut consensus = super::derive_node_consensus_signer_keypair(node_id, &node_key)?;
        zeroize_hex_string(&mut consensus.private_key_hex);
        let _lock = acquire_source_writer_lock(&config.source)?;
        let (world, _) = load_production_hardened_world(&inspect_cfg, Some(&config.expected_head))?;
        let registry = world
            .resolve_governance_effective_finality_signer_registry()
            .map_err(|e| format!("resolve world finality signer registry failed: {e:?}"))?
            .ok_or("apply-store requires a verified World finality signer registry")?;
        if registry.signer_bindings.get(node_id).map(String::as_str)
            != Some(consensus.public_key_hex.as_str())
        {
            return Err(
                "apply-store node_id signer key does not match verified World finality registry"
                    .into(),
            );
        }
        let bootstrap = bridge::derive_service_execution_bootstrap_with_context(
            world_directory,
            execution_records_directory,
            storage_root,
            &config.world.world_id,
            &governed_participant_admin::production_hardened_restore_context()?,
        )?;
        let storage_profile = StorageProfileConfig::for_profile(StorageProfile::ReleaseDefault);
        let driver = bridge::NodeRuntimeExecutionDriver::new_with_local_bootstrap(
            state_path.to_path_buf(),
            world_directory.clone(),
            execution_records_directory.clone(),
            storage_root.clone(),
            &storage_profile,
            bootstrap.clone(),
        )?
        .with_staged_governed_policy_bundle(bundle.clone())?;
        let rep_parent = world_directory
            .parent()
            .ok_or("execution world parent unavailable")?;
        let temp_rep = TempPrivateReplicationDir::new(rep_parent)?;
        let node_cfg = NodeConfig::new(node_id, &config.world.world_id, NodeRole::Sequencer)
            .and_then(|c| c.with_tick_interval(Duration::from_millis(50)))
            .map_err(|_| "governed store node configuration failed")?;
        let pos_cfg = super::governance_registry::node_pos_config_from_world_finality_registry(
            &registry,
            &node_cfg.pos_config,
        );
        let node_cfg = node_cfg
            .with_pos_config(pos_cfg)
            .map_err(|e| format!("governed store finality registry config failed: {e:?}"))?;
        let allowlist = super::build_replication_remote_writer_allowlist(
            node_cfg.pos_config.validator_signer_public_keys.values(),
        );
        let node_cfg = node_cfg.with_replication(super::build_node_replication_config(
            node_id,
            &temp_rep.0,
            &node_key,
            &storage_profile,
            allowlist.as_slice(),
            allowlist.as_slice(),
            false,
        )?);
        let mut node = NodeRuntime::new(node_cfg)
            .with_execution_hook(driver)
            .with_local_execution_bootstrap(bootstrap.clone());
        node.start()
            .map_err(|_| "governed store commit node start failed")?;
        let until = Instant::now() + Duration::from_secs(10);
        let mut committed = false;
        let mut node_err = None;
        while Instant::now() < until {
            let snap = node.snapshot();
            if let Some(err) = snap.last_error {
                node_err = Some(err);
                break;
            }
            if snap.consensus.committed_height > bootstrap.height {
                committed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        node.stop()
            .map_err(|_| "governed store commit node stop failed")?;
        drop(temp_rep);
        if let Some(err) = node_err {
            return Err(format!("governed store commit failed: {err}"));
        }
        if !committed {
            return Err("governed store commit did not complete within ten seconds".into());
        }
        let after = governed_participant_admin::pin_offline_current_production_hardened(
            execution_records_directory,
            storage_root,
            &config.world,
            None,
        )?;
        if after.commit.position <= config.expected_head.position
            || !is_governed_bundle_already_installed(&after.world, &bundle)
        {
            return Err("governed store commit did not persist expected policy bundle".into());
        }
        publish_private_json(output, &after.commit)?;
        println!(
            "{{\"state\":\"validated_store_committed\",\"world_written\":true,\"release_security_policy\":\"production_hardened\"}}"
        );
        return Ok(());
    }

    let output = Path::new(options["--output"]);
    validate_output_outside_sources(&config.source, output)?;
    let _lock = acquire_source_writer_lock(&config.source)?;
    let (world, canonical_commit) =
        load_production_hardened_world(&inspect_cfg, Some(&config.expected_head))?;
    let prepared = prepare_governed_policy(
        &world,
        &config.world,
        &canonical_commit,
        config.finality_epoch_id,
    )?;

    if command == "prepare" {
        publish_private_json(output, &prepared)?;
        println!(
            "{{\"state\":\"validated_prestate_published\",\"world_written\":false,\"canonical_install_required\":true}}"
        );
        return Ok(());
    }

    let expected_prepared: PreparedGovernedParticipantPolicyV1 =
        read_private_json(Path::new(options["--prepared"]))?;
    if prepared != expected_prepared {
        return Err(
            "world changed since prepare; retain originals and collect fresh governed authorization"
                .into(),
        );
    }
    let snapshot: IdentitySnapshot = read_private_json(Path::new(options["--identity-snapshot"]))?;
    let policy: ParticipantEntryPolicyV1 = read_private_json(Path::new(options["--policy"]))?;
    let entries: Vec<SignedReadRequest<ParticipantMigrationBindingV1>> =
        read_private_json(Path::new(options["--entries"]))?;
    let issuer_key = read_private_key_file(Path::new(options["--issuer-key"]))?;
    let governor_key_paths: BTreeMap<String, PathBuf> =
        read_private_json(Path::new(options["--governor-keys"]))?;
    let governor_seeds = load_governor_seeds(&governor_key_paths)?;
    let author = config
        .proposal_author
        .as_deref()
        .unwrap_or(DEFAULT_GOVERNED_POLICY_PROPOSAL_AUTHOR);
    let bundle = assemble_governed_policy(
        &world,
        &prepared,
        &config.world_identity_scope,
        &snapshot,
        policy,
        entries,
        &issuer_key,
        &governor_seeds.0,
        author,
    )?;
    publish_private_json(output, &bundle)?;
    println!(
        "{{\"state\":\"validated_bundle_published\",\"world_written\":false,\"canonical_install_required\":true}}"
    );
    Ok(())
}

fn zeroize_hex_string(value: &mut String) {
    let len = value.len();
    if len > 0 {
        value.replace_range(.., &"0".repeat(len));
        std::hint::black_box(value.as_bytes());
        value.clear();
    }
}

fn decode_and_zeroize_hex_seed(mut private_key_hex: String) -> Result<[u8; 32], String> {
    let decoded = hex::decode(private_key_hex.as_str())
        .map_err(|_| "invalid derived governor private key hex".to_string());
    zeroize_hex_string(&mut private_key_hex);
    let mut bytes = decoded?;
    let result: Result<[u8; 32], String> = bytes
        .as_slice()
        .try_into()
        .map_err(|_| "derived governor private key must be 32 bytes".into());
    bytes.fill(0);
    std::hint::black_box(bytes.as_slice());
    result
}

fn load_governor_seeds(paths: &BTreeMap<String, PathBuf>) -> Result<ZeroizedGovernorSeeds, String> {
    if paths.is_empty() {
        return Err("at least one governor private key path is required".into());
    }
    let mut seeds = ZeroizedGovernorSeeds(BTreeMap::new());
    for (node_id, key_path) in paths {
        if node_id.trim().is_empty() {
            return Err("governor node id must be non-empty".into());
        }
        canonical(key_path)?;
        let seed = if key_path.file_name().and_then(|n| n.to_str()) == Some("node-keypair.toml") {
            let key_dir = key_path
                .parent()
                .ok_or("governor node config parent unavailable")?;
            let (node_key, _) =
                super::node_keypair_config::read_existing_node_keypair_in_secure_config_dir(
                    key_dir,
                )?;
            let derived = super::derive_node_consensus_signer_keypair(node_id, &node_key)?;
            decode_and_zeroize_hex_seed(derived.private_key_hex)?
        } else {
            *read_private_key_file(key_path)?
        };
        seeds.0.insert(node_id.clone(), seed);
    }
    Ok(seeds)
}

fn acquire_source_writer_lock(
    source: &GovernedPolicyWorldSourceV1,
) -> Result<impl std::any::Any, String> {
    let lock_dir = match source {
        GovernedPolicyWorldSourceV1::CborBoundary { lock_directory, .. } => lock_directory,
        GovernedPolicyWorldSourceV1::ExecutionStore {
            world_directory, ..
        } => world_directory,
    };
    super::world_writer_lock::acquire_live_world_writer_lock(lock_dir)
}

fn validate_policy_config(config: &GovernedPolicyConfigV1) -> Result<(), String> {
    validate_inspect_config(&GovernedInspectConfigV1::from(config))?;
    config.expected_head.validate().map_err(|e| e.to_string())?;
    if config.expected_head.world != config.world {
        return Err("trusted canonical head world differs from configured world".into());
    }
    if let Some(author) = &config.proposal_author
        && (author.trim().is_empty() || author.len() > 128)
    {
        return Err("proposal_author must be 1..=128 non-whitespace bytes when provided".into());
    }
    Ok(())
}

fn validate_inspect_config(config: &GovernedInspectConfigV1) -> Result<(), String> {
    config.world.validate().map_err(|e| e.to_string())?;
    if config.world_identity_scope.trim().is_empty() {
        return Err("explicit world_identity_scope required".into());
    }
    match &config.source {
        GovernedPolicyWorldSourceV1::CborBoundary {
            lock_directory,
            snapshot_file,
            journal_file,
        } => {
            canonical(lock_directory)?;
            canonical(snapshot_file)?;
            canonical(journal_file)?;
            if snapshot_file == journal_file {
                return Err("snapshot_file and journal_file must be distinct".into());
            }
        }
        GovernedPolicyWorldSourceV1::ExecutionStore {
            world_directory,
            execution_records_directory,
            storage_root,
        } => {
            for p in [world_directory, execution_records_directory, storage_root] {
                canonical(p)?;
            }
        }
    }
    Ok(())
}

fn validate_output_outside_sources(
    source: &GovernedPolicyWorldSourceV1,
    output: &Path,
) -> Result<(), String> {
    let parent = output.parent().ok_or("offline output parent unavailable")?;
    canonical(parent)?;
    let name = output
        .file_name()
        .ok_or("offline output filename unavailable")?;
    let resolved = parent.join(name);
    if !output.is_absolute() || resolved != output {
        return Err("offline output must have a canonical parent and filename".into());
    }
    let protected_dirs: Vec<PathBuf> = match source {
        GovernedPolicyWorldSourceV1::CborBoundary {
            lock_directory,
            snapshot_file,
            journal_file,
        } => {
            let mut dirs = vec![lock_directory.clone()];
            if let Some(p) = snapshot_file.parent() {
                dirs.push(p.to_path_buf());
            }
            if let Some(p) = journal_file.parent() {
                dirs.push(p.to_path_buf());
            }
            dirs
        }
        GovernedPolicyWorldSourceV1::ExecutionStore {
            world_directory,
            execution_records_directory,
            storage_root,
        } => vec![
            world_directory.clone(),
            execution_records_directory.clone(),
            storage_root.clone(),
        ],
    };
    if protected_dirs
        .iter()
        .any(|dir| resolved.starts_with(dir.as_path()))
    {
        return Err(
            "offline output must remain outside original world, boundary and storage directories"
                .into(),
        );
    }
    Ok(())
}

fn load_production_hardened_world(
    config: &GovernedInspectConfigV1,
    expected_head: Option<&CommitRef>,
) -> Result<(World, CommitRef), String> {
    match &config.source {
        GovernedPolicyWorldSourceV1::ExecutionStore {
            execution_records_directory,
            storage_root,
            ..
        } => {
            let pinned = governed_participant_admin::pin_offline_current_production_hardened(
                execution_records_directory,
                storage_root,
                &config.world,
                expected_head,
            )?;
            Ok((pinned.world, pinned.commit))
        }
        GovernedPolicyWorldSourceV1::CborBoundary {
            snapshot_file,
            journal_file,
            ..
        } => {
            let snapshot_bytes = read_private_raw(snapshot_file, MAX_WORLD_CBOR_BYTES)?;
            let journal_bytes = read_private_raw(journal_file, MAX_WORLD_CBOR_BYTES)?;
            World::validate_offline_cbor_budget(&snapshot_bytes, ObserverReadLimits::default())
                .map_err(|e| format!("governed snapshot CBOR budget failed: {e:?}"))?;
            World::validate_offline_cbor_budget(&journal_bytes, ObserverReadLimits::default())
                .map_err(|e| format!("governed journal CBOR budget failed: {e:?}"))?;
            let snapshot = oasis7_world_state::codec::snapshot_from_cbor(&snapshot_bytes)
                .map_err(|e| format!("governed snapshot CBOR decode failed: {e}"))?;
            let journal = oasis7_world_state::codec::journal_from_cbor(&journal_bytes)
                .map_err(|e| format!("governed journal CBOR decode failed: {e}"))?;
            let world =
                oasis7_runtime_world_host::world::from_snapshot_with_release_security_policy(
                    snapshot,
                    journal,
                    ReleaseSecurityPolicy::production_hardened(),
                )
                .map_err(|e| {
                    format!("governed boundary production_hardened restore failed: {e:?}")
                })?;
            require_production_hardened_governed_world(&world, &config.world)?;
            let commit = derive_cbor_boundary_commit(&world, &config.world)?;
            if let Some(expected) = expected_head
                && &commit != expected
            {
                return Err("CBOR boundary canonical commit differs from expected_head".into());
            }
            Ok((world, commit))
        }
    }
}

fn derive_cbor_boundary_commit(
    world: &World,
    identity: &WorldIdentity,
) -> Result<CommitRef, String> {
    let binding = world
        .current_cognition_runtime_binding()
        .map_err(|e| format!("cognition runtime binding unavailable: {e:?}"))?;
    let manifest_hash = world
        .current_manifest_hash()
        .map_err(|e| format!("world manifest hash unavailable: {e:?}"))?;
    let snap_cbor = oasis7_world_state::codec::snapshot_cbor(&world.snapshot())
        .map_err(|e| format!("world snapshot CBOR encode failed: {e}"))?;
    let jour_cbor = oasis7_world_state::codec::journal_cbor(world.journal())
        .map_err(|e| format!("world journal CBOR encode failed: {e}"))?;
    let position = (world.journal().events.len() as u64)
        .checked_add(1)
        .ok_or("journal position overflow")?;
    let policy_gen = u64::try_from(
        world
            .capability_revocation_state()
            .participants
            .policy_history
            .len(),
    )
    .map_err(|_| "policy history generation overflow")?;
    let commit = CommitRef {
        world: identity.clone(),
        binding: ExecutionBinding {
            provider_world_id: identity.world_id.clone(),
            branch_id: binding.branch_id,
            finality_ref: format!("cbor-boundary-tick-{}", world.state().time),
            reorg_generation: binding.reorg_epoch,
            governing_manifest_ref: manifest_hash,
            authority_generation: 1,
            permission_generation: policy_gen.saturating_add(1),
        },
        position,
        execution_block_hash: format!("blake3:{}", blake3_hex(&jour_cbor)),
        state_root_ref: format!("blake3:{}", blake3_hex(&snap_cbor)),
    };
    commit.validate().map_err(|e| e.to_string())?;
    Ok(commit)
}

fn canonical(path: &Path) -> Result<(), String> {
    if !path.is_absolute()
        || path
            .canonicalize()
            .map_err(|_| "offline input unavailable")?
            != path
    {
        return Err("offline paths must be canonical and absolute, without symlinks".into());
    }
    Ok(())
}

fn read_private_raw(path: &Path, max_bytes: usize) -> Result<Vec<u8>, String> {
    canonical(path)?;
    let dir = private_storage::open_root(path.parent().ok_or("input parent unavailable")?)?;
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("invalid input filename")?;
    private_storage::read_private(&dir, name, max_bytes)
}

fn read_private_json<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let bytes = read_private_raw(path, MAX_JSON_BYTES)?;
    oasis7_agent_api::game::parse_bounded_json(&bytes, MAX_JSON_BYTES)
        .map_err(|_| "invalid bounded offline JSON material".into())
}

fn publish_private_bytes(path: &Path, bytes: &[u8], max_bytes: usize) -> Result<(), String> {
    let parent = path.parent().ok_or("output parent unavailable")?;
    canonical(parent)?;
    if !path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    {
        return Err("output must be a new absolute private path".into());
    }
    if bytes.len() > max_bytes {
        return Err("offline output exceeds byte size limit".into());
    }
    let dir = private_storage::open_root(parent)?;
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("invalid output filename")?;
    if !private_storage::publish_immutable(&dir, name, bytes)? {
        return Err("output exists; original material retained".into());
    }
    Ok(())
}

fn publish_private_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let bytes =
        serde_json::to_vec_pretty(value).map_err(|_| "offline JSON material encoding failed")?;
    publish_private_bytes(path, &bytes, MAX_BUNDLE_OUTPUT_BYTES)
}

fn publish_cbor_boundary_pair(
    output_snapshot: &Path,
    output_journal: &Path,
    world: &World,
) -> Result<(), String> {
    if output_snapshot.symlink_metadata().is_ok() || output_journal.symlink_metadata().is_ok() {
        return Err("output exists; original material retained".into());
    }
    let snap_bytes = oasis7_world_state::codec::snapshot_cbor(&world.snapshot())
        .map_err(|e| format!("encode staged snapshot CBOR failed: {e}"))?;
    let jour_bytes = oasis7_world_state::codec::journal_cbor(world.journal())
        .map_err(|e| format!("encode staged journal CBOR failed: {e}"))?;
    publish_private_bytes(output_snapshot, &snap_bytes, MAX_WORLD_CBOR_BYTES)?;
    if let Err(err) = publish_private_bytes(output_journal, &jour_bytes, MAX_WORLD_CBOR_BYTES) {
        let _ = std::fs::remove_file(output_snapshot);
        return Err(err);
    }
    Ok(())
}
