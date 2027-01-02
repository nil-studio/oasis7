use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use ed25519_dalek::SigningKey;
use oasis7_agent_api::game::{
    DecimalU64, GAME_PARTICIPANT_ADMISSION_DOMAIN, GAME_PARTICIPANT_REGISTER_DOMAIN,
    GameIdentityNamespaceV1, GameParticipantAdmissionV1, GameParticipantRegisterV1,
};
use oasis7_chain_execution_bridge::execution_bridge as bridge;
use oasis7_client_api::world_service::{
    CommitRef, WorldIdentity,
    participant_identity_snapshot::{
        IdentitySnapshot, SnapshotIdentityNamespace, SnapshotRpConfig,
    },
    sign_read_request,
};
use oasis7_runtime::service_admission::participant::{ParticipantEntryPolicyV1, business_digest};
use serde::Serialize;
use serde_json::{Value, json};

use super::*;
use crate::governed_participant_cli::{
    GovernedInspectConfigV1, GovernedPolicyConfigV1, GovernedPolicyWorldSourceV1,
};

struct TempPrivateRoot(PathBuf);

impl TempPrivateRoot {
    fn new(prefix: &str) -> Self {
        let mut rnd = [0u8; 12];
        getrandom::fill(&mut rnd).expect("rng");
        // keep(raw_temp_dir): Stage S1 Staging::new requires a canonical 0700 parent directory
        let root = std::env::temp_dir()
            .canonicalize()
            .expect("canonical temp_dir")
            .join(format!("o7-stage-s1-init-{prefix}-{}", hex::encode(rnd)));
        fs::create_dir(&root).expect("create temp root");
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).expect("chmod 0700");
        Self(root)
    }

    fn sub(&self, name: &str) -> PathBuf {
        let dir = self.0.join(name);
        fs::create_dir(&dir).expect("create subdir");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("chmod 0700");
        dir
    }
}

impl Drop for TempPrivateRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_priv(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).expect("write");
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
}

fn write_json(path: &Path, val: &impl Serialize) {
    write_priv(path, &serde_json::to_vec_pretty(val).expect("json"));
}

fn pub_hex(seed: &[u8; 32]) -> String {
    hex::encode(SigningKey::from_bytes(seed).verifying_key().to_bytes())
}

fn make_snapshot(service_id: &str, env_id: &str, epoch: u64) -> IdentitySnapshot {
    let mut s = IdentitySnapshot {
        api_rev: 1,
        identity_namespace: SnapshotIdentityNamespace {
            identity_service_id: service_id.into(),
            environment_id: env_id.into(),
        },
        rp_config: SnapshotRpConfig {
            rp_id: "b1.zicui.net".into(),
            allowed_origins: vec!["https://b1.zicui.net".into()],
            version: 1,
            identity_instance_epoch: epoch,
        },
        source_snapshot_epoch: epoch,
        source_watermark: format!("sqlite-content-v1:{epoch}:{}", "a".repeat(64)),
        source_snapshot_digest: String::new(),
        complete: true,
        source_kind: "sqlite_single_read_transaction_v1".into(),
        account_count: 0,
        binding_count: 0,
        accounts: vec![],
        bindings: vec![],
    };
    s.source_snapshot_digest = s.computed_digest().expect("digest");
    s
}

#[test]
fn initialize_stage_s1_world_seals_production_hardened_store_and_commits_governed_policy() {
    let temp = TempPrivateRoot::new("e2e");
    let keys = temp.sub("node-keys");
    let ops = temp.sub("ops");
    let world_root = temp.0.join("stage-s1-world");
    let node_id = "stage-s1-sequencer";
    let world_id = "stage-s1-b1";
    let nonce = "ab".repeat(32);

    crate::identity_provision::run(
        ["--config-dir", keys.to_str().unwrap(), "--node-id", node_id].into_iter(),
    )
    .expect("provision identity");

    run([
        "--root",
        world_root.to_str().unwrap(),
        "--world-id",
        world_id,
        "--node-id",
        node_id,
        "--key-dir",
        keys.to_str().unwrap(),
        "--genesis-nonce",
        nonce.as_str(),
        "--status-bind",
        "127.0.0.1:17319",
    ]
    .into_iter())
    .expect("initialize stage s1 world");

    let receipt_bytes = fs::read(world_root.join("initialization-receipt.json")).unwrap();
    let receipt: StageS1InitReceipt = serde_json::from_slice(&receipt_bytes).unwrap();
    assert_eq!(receipt.schema, STAGE_S1_WORLD_INIT_SCHEMA);
    assert_eq!(receipt.storage_profile, "release_default");
    assert_eq!(receipt.release_security_policy, "production_hardened");
    assert_eq!(receipt.ordinary_starter.slots.len(), 32);

    // Idempotent read-only verification succeeds with identical bytes, and rejects mismatched world_id.
    run([
        "--root",
        world_root.to_str().unwrap(),
        "--world-id",
        world_id,
        "--node-id",
        node_id,
        "--key-dir",
        keys.to_str().unwrap(),
        "--genesis-nonce",
        nonce.as_str(),
        "--status-bind",
        "127.0.0.1:17319",
    ]
    .into_iter())
    .expect("idempotent stage s1 verification");
    assert_eq!(
        fs::read(world_root.join("initialization-receipt.json")).unwrap(),
        receipt_bytes
    );
    assert!(
        run([
            "--root",
            world_root.to_str().unwrap(),
            "--world-id",
            "wrong-world-id",
            "--node-id",
            node_id,
            "--key-dir",
            keys.to_str().unwrap(),
            "--genesis-nonce",
            nonce.as_str(),
            "--status-bind",
            "127.0.0.1:17319",
        ]
        .into_iter())
        .is_err()
    );

    let public_cfg: Value =
        serde_json::from_slice(&fs::read(world_root.join("viewer.public.json")).unwrap()).unwrap();
    let identity: WorldIdentity = serde_json::from_value(public_cfg["world"].clone()).unwrap();
    assert_eq!(identity, receipt.world);

    let pinned_genesis =
        bridge::governed_participant_admin::pin_offline_current_production_hardened(
            &world_root.join("records"),
            &world_root.join("store"),
            &identity,
            None,
        )
        .expect("pin production_hardened store");
    assert!(
        pinned_genesis
            .world
            .release_security_policy()
            .is_production_hardened()
    );
    assert!(
        pinned_genesis
            .world
            .devlocal_participant_authority()
            .is_none()
    );
    assert!(
        pinned_genesis
            .world
            .capability_revocation_state()
            .participants
            .devlocal_policy_history
            .is_empty()
    );
    assert_eq!(
        pinned_genesis
            .world
            .main_token_treasury_balance(oasis7_runtime::MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL),
        u128::from(STAGE_S1_ECOSYSTEM_STARTER_CLAIM_BUDGET_SLOTS * STARTER_OC_CLAIM_AMOUNT)
    );

    // Run full governed participant-policy pipeline against the ExecutionStore using node-keypair.toml!
    let source = GovernedPolicyWorldSourceV1::ExecutionStore {
        world_directory: world_root.join("world"),
        execution_records_directory: world_root.join("records"),
        storage_root: world_root.join("store"),
    };
    let inspect_cfg_path = ops.join("inspect.json");
    let head_path = ops.join("head-1.json");
    write_json(
        &inspect_cfg_path,
        &GovernedInspectConfigV1 {
            world: identity.clone(),
            source: source.clone(),
            world_identity_scope: "stage-s1-b1-scope".into(),
        },
    );
    crate::governed_participant_cli::run(
        [
            "inspect-head",
            "--config",
            inspect_cfg_path.to_str().unwrap(),
            "--output",
            head_path.to_str().unwrap(),
        ]
        .into_iter(),
    )
    .expect("inspect-head on execution_store");
    let head_1: CommitRef = serde_json::from_slice(&fs::read(&head_path).unwrap()).unwrap();

    let policy_cfg_path = ops.join("policy-cfg-1.json");
    let prepared_path = ops.join("prepared-1.json");
    write_json(
        &policy_cfg_path,
        &GovernedPolicyConfigV1 {
            world: identity.clone(),
            source: source.clone(),
            expected_head: head_1.clone(),
            finality_epoch_id: 0,
            world_identity_scope: "stage-s1-b1-scope".into(),
            proposal_author: None,
        },
    );
    crate::governed_participant_cli::run(
        [
            "prepare",
            "--config",
            policy_cfg_path.to_str().unwrap(),
            "--output",
            prepared_path.to_str().unwrap(),
        ]
        .into_iter(),
    )
    .expect("prepare on execution_store");

    let issuer_seed = [73u8; 32];
    let issuer_key_path = ops.join("issuer.key");
    write_priv(&issuer_key_path, &issuer_seed);
    let gov_map_path = ops.join("governors.json");
    write_json(
        &gov_map_path,
        &BTreeMap::from([(node_id.to_string(), keys.join("node-keypair.toml"))]),
    );
    let snap_path = ops.join("identity-snapshot.json");
    write_json(&snap_path, &make_snapshot("stage-s1-id", "b1", 1));
    let entries_path = ops.join("entries.json");
    write_json(&entries_path, &Vec::<Value>::new());
    let policy_1 = ParticipantEntryPolicyV1 {
        api_rev: 1,
        world_id: identity.world_id.clone(),
        genesis_digest: identity.genesis_digest.clone(),
        identity_namespace: GameIdentityNamespaceV1 {
            service_id: "stage-s1-id".into(),
            environment_id: "b1".into(),
            instance_epoch: DecimalU64(1),
        },
        issuer_public_key: pub_hex(&issuer_seed),
        generation: 1,
        max_grant_ticks: 256,
        max_participants: 64,
        registry_complete: true,
        enabled: true,
    };
    let policy_path = ops.join("policy-1.json");
    write_json(&policy_path, &policy_1);
    let bundle_path = ops.join("bundle-1.json");
    crate::governed_participant_cli::run(
        [
            "finalize",
            "--config",
            policy_cfg_path.to_str().unwrap(),
            "--prepared",
            prepared_path.to_str().unwrap(),
            "--identity-snapshot",
            snap_path.to_str().unwrap(),
            "--policy",
            policy_path.to_str().unwrap(),
            "--entries",
            entries_path.to_str().unwrap(),
            "--issuer-key",
            issuer_key_path.to_str().unwrap(),
            "--governor-keys",
            gov_map_path.to_str().unwrap(),
            "--output",
            bundle_path.to_str().unwrap(),
        ]
        .into_iter(),
    )
    .expect("finalize using node-keypair.toml governor");

    // Wrong node_id fails closed without mutating ExecutionStore.
    let bad_commit_out = ops.join("bad-commit.json");
    assert!(
        crate::governed_participant_cli::run(
            [
                "apply-store",
                "--config",
                policy_cfg_path.to_str().unwrap(),
                "--bundle",
                bundle_path.to_str().unwrap(),
                "--node-id",
                "unauthorized-node",
                "--key-dir",
                keys.to_str().unwrap(),
                "--execution-bridge-state",
                world_root.join("state.json").to_str().unwrap(),
                "--output",
                bad_commit_out.to_str().unwrap(),
            ]
            .into_iter(),
        )
        .is_err()
    );

    let committed_head_path = ops.join("committed-head-1.json");
    crate::governed_participant_cli::run(
        [
            "apply-store",
            "--config",
            policy_cfg_path.to_str().unwrap(),
            "--bundle",
            bundle_path.to_str().unwrap(),
            "--node-id",
            node_id,
            "--key-dir",
            keys.to_str().unwrap(),
            "--execution-bridge-state",
            world_root.join("state.json").to_str().unwrap(),
            "--output",
            committed_head_path.to_str().unwrap(),
        ]
        .into_iter(),
    )
    .expect("apply-store commits governed policy into ExecutionStore");
    let head_after_policy: CommitRef =
        serde_json::from_slice(&fs::read(&committed_head_path).unwrap()).unwrap();
    assert!(head_after_policy.position > head_1.position);

    let mut pinned_after =
        bridge::governed_participant_admin::pin_offline_current_production_hardened(
            &world_root.join("records"),
            &world_root.join("store"),
            &identity,
            Some(&head_after_policy),
        )
        .expect("pin store after apply-store");
    assert_eq!(
        pinned_after
            .world
            .capability_revocation_state()
            .participants
            .policy_history
            .len(),
        1
    );
    assert!(
        pinned_after
            .world
            .capability_revocation_state()
            .participants
            .devlocal_policy_history
            .is_empty()
    );
    let policy_view = pinned_after.world.participant_policy_view();
    assert_eq!(policy_view["policy"]["generation"], json!(1));
    assert_eq!(policy_view["policy"]["enabled"], json!(true));

    // Verify Hosted Identity participant admission + forged issuer rejection on the committed Stage S1 World!
    let owner_seed = [81u8; 32];
    let owner_hex = hex::encode(owner_seed);
    let issuer_hex = hex::encode(issuer_seed);
    let register_req = GameParticipantRegisterV1 {
        api_rev: 1,
        world_id: identity.world_id.clone(),
        genesis_digest: identity.genesis_digest.clone(),
        branch_id: head_after_policy.binding.branch_id.clone(),
        reorg_epoch: DecimalU64(head_after_policy.binding.reorg_generation),
        identity_namespace: policy_1.identity_namespace.clone(),
        account_id: "acct-stage-s1-player-1".into(),
        owner_public_key: pub_hex(&owner_seed),
        owner_generation: DecimalU64(1),
        agent_id: "agent-stage-s1-player-1".into(),
        display_name: "Stage S1 Pioneer".into(),
        client_operation_id: "op-stage-s1-reg-1".into(),
        client_nonce: "11".repeat(32),
    };
    let owner_proof = sign_read_request(
        GAME_PARTICIPANT_REGISTER_DOMAIN,
        register_req.clone(),
        &owner_hex,
    )
    .expect("sign owner registration");
    let tick = pinned_after.world.state().time;
    let admission_body = GameParticipantAdmissionV1 {
        api_rev: 1,
        policy_generation: DecimalU64(1),
        world_id: identity.world_id.clone(),
        genesis_digest: identity.genesis_digest.clone(),
        branch_id: head_after_policy.binding.branch_id.clone(),
        reorg_epoch: DecimalU64(head_after_policy.binding.reorg_generation),
        identity_namespace: policy_1.identity_namespace.clone(),
        account_id: register_req.account_id.clone(),
        owner_public_key: register_req.owner_public_key.clone(),
        owner_generation: DecimalU64(1),
        agent_id: register_req.agent_id.clone(),
        business_request_digest: business_digest(&register_req).unwrap(),
        issuer_grant_id: "grant-stage-s1-1".into(),
        valid_from_tick: DecimalU64(tick),
        valid_until_tick: DecimalU64(tick + 64),
    };

    // Forged issuer key fails closed!
    let forged_issuer = hex::encode([99u8; 32]);
    let forged_admission = sign_read_request(
        GAME_PARTICIPANT_ADMISSION_DOMAIN,
        admission_body.clone(),
        &forged_issuer,
    )
    .unwrap();
    assert!(
        oasis7_runtime::service_admission::participant::register_participant(
            &mut pinned_after.world,
            &owner_proof,
            &forged_admission,
            &head_after_policy.binding.branch_id,
            head_after_policy.binding.reorg_generation,
        )
        .is_err()
    );

    // Legitimate governed issuer admission registers cleanly!
    let valid_admission = sign_read_request(
        GAME_PARTICIPANT_ADMISSION_DOMAIN,
        admission_body,
        &issuer_hex,
    )
    .unwrap();
    oasis7_runtime::service_admission::participant::register_participant(
        &mut pinned_after.world,
        &owner_proof,
        &valid_admission,
        &head_after_policy.binding.branch_id,
        head_after_policy.binding.reorg_generation,
    )
    .expect("governed Stage S1 participant registration succeeds");
    assert!(
        pinned_after
            .world
            .state()
            .agents
            .contains_key("agent-stage-s1-player-1")
    );

    // Verify local_server Stage S1 root detection fails closed on DevLocal options, symlinks, and malformed receipts.
    assert_eq!(
        crate::local_server::detect_stage_s1_world_root(&world_root, false).unwrap(),
        true
    );
    assert!(crate::local_server::detect_stage_s1_world_root(&world_root, true).is_err());

    let empty_dir = temp.sub("empty-non-stage-s1");
    assert_eq!(
        crate::local_server::detect_stage_s1_world_root(&empty_dir, false).unwrap(),
        false
    );

    let symlink_dir = temp.sub("symlink-receipt-root");
    std::os::unix::fs::symlink(
        world_root.join("initialization-receipt.json"),
        symlink_dir.join("initialization-receipt.json"),
    )
    .expect("create receipt symlink");
    assert!(crate::local_server::detect_stage_s1_world_root(&symlink_dir, false).is_err());

    let malformed_dir = temp.sub("malformed-receipt-root");
    write_priv(
        &malformed_dir.join("initialization-receipt.json"),
        b"{invalid",
    );
    assert!(crate::local_server::detect_stage_s1_world_root(&malformed_dir, false).is_err());
}
