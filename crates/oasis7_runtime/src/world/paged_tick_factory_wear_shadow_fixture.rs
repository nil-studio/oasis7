//! Real-WASM (`rule_factory_wear_v0_1_0.bin` via DistFS CAS) shadow equivalence,
//! governed activation / upgrade / `"v0"` rollback, Stage S1 / resume / replay,
//! fail-closed non-fallback, and 37-module legacy compatibility suite (`#9175`,
//! `Active-Path-Impact: None`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signer, SigningKey};
use oasis7_agent_api::FactoryModuleSpec;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleArtifactIdentity, ModuleEmit, ModuleKind, ModuleLimits, ModuleManifest, ModuleOutput,
    ModuleRecord, ModuleRegistry, ModuleRole, ModuleSubscription, encode_canonical_cbor,
    rule_plan::{
        ExecutionVersionSpecV1, RULE_PLAN_V1_EXECUTION_SPEC, RuleHashV1, RulePlanLimitsV1,
        RuleWireBoundsV1,
    },
};
use oasis7_wasm_orchestrator::LogicalUsage;
use oasis7_world_state::{
    control_page_cbor::{ControlBudgetFloor, ControlPageContext},
    state::{FactoryProductionState, FactoryState, RecipeJobState},
};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::super::super::RulePlanPrologueBudget;
use super::super::*;
use crate::{
    GovernanceFinalityCertificate, GovernanceFinalitySignerRegistry, MaterialLedgerId,
    ProposalDecision, ProposalId,
    rule_builtin_wasm_artifact::{
        RULE_FACTORY_WEAR_V0_1_0_VERSION, RULE_FACTORY_WEAR_V1_MODULE_ID,
        register_rule_factory_wear_v0_1_0_inactive_with_finality,
        rule_factory_wear_v0_1_0_expected_sha256,
    },
    state::ModuleInstanceState,
    util::hash_json,
    world::{
        ActiveRuleBinding, GovernedActivationInput, GovernedActivationLimits, GovernedAnchorOrigin,
        GovernedRuleBindingError, GovernedRuleCut, GovernedRuleResolutionRequest,
        GovernedRuleScope, World,
        activation_evidence::{
            EXECUTION_VERSION_NATIVE_V0,
            core::{Binding, Core, Hash32, Reference, Scope as CoreScope, domain_hash},
        },
        paged_actions::tests::{no_stop, quota, work},
        paid_rule_budget_scope::LaterBounds,
    },
};

const GOV_SIGNER_NODE: &str = "gov-factory-wear-shadow-signer";
pub(super) const GENESIS_ACTIVATION: RuleHashV1 = [0x19; 32];
pub(super) const METERING_H1: RuleHashV1 = [0x51; 32];
const METERING_H2: RuleHashV1 = [0x52; 32];
const METERING_H3_ROLLBACK: RuleHashV1 = [0x53; 32];

pub(in crate::world) struct TempDistfsDir(PathBuf);

impl std::ops::Deref for TempDistfsDir {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for TempDistfsDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(in crate::world) fn temp_distfs_dir(tag: &str) -> TempDistfsDir {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "oasis7_factory_wear_shadow_{tag}_{}_{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp distfs dir");
    TempDistfsDir(dir)
}

pub(in crate::world) fn mk_factory(
    factory_id: &str,
    durability_ppm: i64,
    maintenance_per_tick: i64,
    recipe_slots: u16,
    built_at: u64,
) -> FactoryState {
    FactoryState {
        factory_id: factory_id.to_owned(),
        site_id: format!("site-{factory_id}"),
        builder_agent_id: "builder".to_owned(),
        spec: FactoryModuleSpec {
            factory_id: factory_id.to_owned(),
            display_name: format!("Factory {factory_id}"),
            tier: 1,
            tags: Vec::new(),
            build_cost: Vec::new(),
            build_time_ticks: 1,
            base_power_draw: 0,
            recipe_slots,
            throughput_bps: 10_000,
            maintenance_per_tick,
        },
        input_ledger: MaterialLedgerId::world(),
        output_ledger: MaterialLedgerId::world(),
        durability_ppm,
        production: FactoryProductionState::default(),
        site_authority_revision: None,
        site_location_id: None,
        location_anchor_revision: None,
        construction_power_profile_key: None,
        construction_power_profile_revision: None,
        built_at,
    }
}

pub(in crate::world) fn mk_pending_job(
    job_id: u64,
    factory_id: &str,
    ready_at: u64,
) -> RecipeJobState {
    RecipeJobState {
        industrial_root_ref: None,
        emergency_power_world_binding: None,
        committed_recipe_origin: None,
        job_id,
        requester_agent_id: "builder".to_owned(),
        factory_id: factory_id.to_owned(),
        recipe_id: format!("recipe-{job_id}"),
        accepted_batches: 1,
        consume: Vec::new(),
        produce: Vec::new(),
        byproducts: Vec::new(),
        power_required: 0,
        power_owner_agent_id: None,
        duration_ticks: 1,
        consume_ledger: MaterialLedgerId::world(),
        output_ledger: MaterialLedgerId::world(),
        bottleneck_tags: Vec::new(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
        ready_at,
    }
}

fn build_audit_subscriber_wasm() -> Vec<u8> {
    let raw = encode_canonical_cbor(&ModuleOutput {
        new_state: None,
        effects: vec![],
        tick_lifecycle: None,
        output_bytes: 0,
        emits: vec![ModuleEmit {
            kind: "audit.factory_wear_seen".into(),
            payload: json!({"seen": 1}),
        }],
    })
    .unwrap();
    let escaped = raw.iter().map(|b| format!("\\{b:02x}")).collect::<String>();
    format!(
        r#"(module (memory (export "memory") 1 1)
        (data (i32.const 16) "{escaped}")
        (func (export "alloc") (param i32) (result i32) i32.const 4096)
        (func (export "call") (param i32 i32) (result i32 i32)
            i32.const 16 i32.const {}))"#,
        raw.len()
    )
    .into_bytes()
}

pub(in crate::world) fn attach_factory_durability_subscriber(world: &mut World) {
    let sub_wasm = build_audit_subscriber_wasm();
    let sub_hash = crate::util::sha256_hex(&sub_wasm);
    world
        .register_module_artifact(sub_hash.clone(), &sub_wasm)
        .unwrap();
    let sub_manifest = ModuleManifest {
        module_id: "mod.sub.factory_wear_audit".into(),
        name: "mod.sub.factory_wear_audit".into(),
        version: "1.0.0".into(),
        kind: ModuleKind::Pure,
        role: ModuleRole::Rule,
        wasm_hash: sub_hash.clone(),
        interface_version: "wasm-1".into(),
        exports: vec!["call".into()],
        subscriptions: vec![ModuleSubscription {
            event_kinds: vec!["domain.economy.factory_durability_changed".into()],
            action_kinds: Vec::new(),
            stage: None,
            filters: None,
        }],
        required_caps: Vec::new(),
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits {
            max_mem_bytes: 16 << 20,
            max_gas: 500_000,
            max_call_rate: 16,
            max_output_bytes: 2048,
            max_effects: 0,
            max_emits: 2,
        },
    };
    world
        .module_registry
        .active
        .insert(sub_manifest.module_id.clone(), sub_manifest.version.clone());
    world.module_registry.records.insert(
        ModuleRegistry::record_key(&sub_manifest.module_id, &sub_manifest.version),
        ModuleRecord {
            manifest: sub_manifest.clone(),
            registered_at: 0,
            registered_by: "operator".into(),
            audit_event_id: None,
        },
    );
    world.state.module_instances.insert(
        "inst.sub.factory_wear_audit".into(),
        ModuleInstanceState {
            instance_id: "inst.sub.factory_wear_audit".into(),
            module_id: sub_manifest.module_id,
            module_version: sub_manifest.version,
            wasm_hash: sub_hash,
            owner_agent_id: "operator".into(),
            install_target: Default::default(),
            active: true,
            installed_at: 0,
        },
    );
}

fn paid_artifact_identity_hash(identity: &ModuleArtifactIdentity) -> Hash32 {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, no_stop).unwrap();
    let bound = 1
        + 2 * 34
        + 3 * 3
        + identity.signer_node_id.len()
        + identity.signature_scheme.len()
        + identity.artifact_signature.len();
    let bytes = ctx
        .canonical_bytes(
            &(
                Hash32::hex(&identity.source_hash).unwrap(),
                Hash32::hex(&identity.build_manifest_hash).unwrap(),
                &identity.signer_node_id,
                &identity.signature_scheme,
                &identity.artifact_signature,
            ),
            bound,
        )
        .unwrap();
    Hash32(domain_hash(b"oasis7/module-artifact-identity/v1", &bytes))
}

fn finalize_manifest_proposal(
    before: &mut World,
    gov_key: &SigningKey,
    content: serde_json::Value,
    consensus_height: u64,
) -> (ProposalId, Vec<u8>, Box<World>, String) {
    let snapshot = before.governance_effective_finality_epoch_snapshot(0);
    let mut m = before.manifest().clone();
    m.version = m.version.saturating_add(1);
    m.content = content;
    let pid = before.propose_manifest_update(m, "operator").unwrap();
    let approved = before.shadow_proposal(pid).unwrap();
    before
        .approve_proposal(pid, "operator", ProposalDecision::Approve)
        .unwrap();
    let sig_payload = GovernanceFinalityCertificate::signing_payload_v1(
        pid,
        &approved,
        consensus_height,
        0,
        &snapshot.validator_set_hash,
        &snapshot.stake_root,
        snapshot.threshold_bps,
        snapshot.effective_min_unique_signers(),
        GOV_SIGNER_NODE,
    );
    let sig = format!(
        "{}{}",
        GovernanceFinalityCertificate::SIGNATURE_PREFIX_ED25519_V1,
        hex::encode(gov_key.sign(&sig_payload).to_bytes())
    );
    let cert = GovernanceFinalityCertificate {
        proposal_id: pid,
        manifest_hash: approved,
        consensus_height,
        epoch_id: 0,
        min_unique_signers: snapshot.effective_min_unique_signers(),
        threshold: snapshot.threshold,
        validator_set_hash: snapshot.validator_set_hash,
        stake_root: snapshot.stake_root,
        threshold_bps: snapshot.threshold_bps,
        signatures: BTreeMap::from([(GOV_SIGNER_NODE.into(), sig)]),
    };
    let receipt = encode_canonical_cbor(&cert).unwrap();
    let mut after = Box::new(before.clone());
    let applied = after.apply_proposal_with_finality(pid, &cert).unwrap();
    (pid, receipt, after, applied)
}

pub(super) fn shadow_prologue_budget() -> RulePlanPrologueBudget {
    RulePlanPrologueBudget {
        floor: ControlBudgetFloor {
            visits: 1_000,
            work_bytes: 16_384,
            ordinary_bytes: 65_536,
            nodes: 16,
            read_bytes: 16_384,
            write_bytes: 16_384,
            operations: 16,
        },
        logical_limit: LogicalUsage {
            calls: 32,
            fuel: 32_000_000,
            work: 2_000_000,
            input_bytes: 524_288,
            request_bytes: 8_388_608,
            output_bytes: 524_288,
            live_bytes: 1_048_576,
            original_events: 32,
        },
        later_bounds: LaterBounds {
            fifo: LogicalUsage {
                calls: 2,
                work: 50_000,
                live_bytes: 16_384,
                original_events: 4,
                ..Default::default()
            },
            due: LogicalUsage {
                work: 10_000,
                ..Default::default()
            },
            commit_preparation: LogicalUsage {
                work: 10_000,
                ..Default::default()
            },
        },
        cbor_work: work(),
    }
}

pub(in crate::world) struct GovernedTransitionStep {
    before: Box<World>,
    after: Box<World>,
    core_bytes: Vec<u8>,
    pub(in crate::world) activation_id: RuleHashV1,
    receipt_bytes: Vec<u8>,
    plan_bytes: Option<Vec<u8>>,
    pub(in crate::world) plan_limits: Option<RulePlanLimitsV1>,
    max_rows: u64,
    batch_rows: u64,
}

/// Multi-height governed `factory-wear` fixture hydrated from real DistFS CAS:
/// - Height 0: `GenesisNativeV0` (`"v0"`).
/// - Height 1: `RulePlanV1` (`module.rule_plan.factory_wear_v1` `0.1.0`, `batch_rows = h1_batch`).
/// - Height 2: Governed upgrade (`RulePlanV1 -> RulePlanV1`, `batch_rows = h2_batch`).
/// - Height 3: Governed rollback (`RulePlanV1 -> NativeV0` `"v0"`).
pub(in crate::world) struct GovernedFactoryWearFixture {
    pub(in crate::world) genesis_world: Box<World>,
    pub(in crate::world) h1: GovernedTransitionStep,
    pub(in crate::world) h2: GovernedTransitionStep,
    pub(in crate::world) h3_rollback: GovernedTransitionStep,
    pub(in crate::world) wasm_hash_hex: String,
    wasm_byte_len: usize,
}

impl GovernedFactoryWearFixture {
    pub(in crate::world) fn build_from_distfs(
        base_business_world: &World,
        distfs_root: &Path,
        max_rows: u64,
        h1_batch_rows: u64,
        h2_batch_rows: u64,
    ) -> Self {
        Self::build_for_execution_spec(
            base_business_world,
            distfs_root,
            max_rows,
            h1_batch_rows,
            h2_batch_rows,
            &RULE_PLAN_V1_EXECUTION_SPEC,
        )
    }

    // Change the carrier before proposal approval and finality signing. The
    // version registry used by the real binding resolver is never overridden.
    pub(in crate::world) fn build_for_execution_spec(
        base_business_world: &World,
        distfs_root: &Path,
        max_rows: u64,
        h1_batch_rows: u64,
        h2_batch_rows: u64,
        spec: &ExecutionVersionSpecV1,
    ) -> Self {
        let gov_key = SigningKey::from_bytes(&[0x73; 32]);
        let mut genesis = Box::new(base_business_world.clone());
        genesis.chain_resource_manifest.world_id = "world".into();
        genesis.chain_resource_manifest.chain_id = "canonical".into();
        genesis
            .set_governance_finality_signer_registry(GovernanceFinalitySignerRegistry {
                slot_id: "activation".into(),
                threshold: 1,
                threshold_bps: 10_000,
                signer_bindings: BTreeMap::from([(
                    GOV_SIGNER_NODE.into(),
                    hex::encode(gov_key.verifying_key().to_bytes()),
                )]),
                validator_stakes: BTreeMap::from([(GOV_SIGNER_NODE.into(), 100)]),
            })
            .unwrap();
        let snap0 = genesis.governance_effective_finality_epoch_snapshot(0);
        genesis
            .set_governance_finality_epoch_snapshot(snap0)
            .unwrap();

        // Register `module.rule_plan.factory_wear_v1` `0.1.0` INACTIVE strictly from
        // DistFS CAS (`module_hash_index.txt` + `LocalCasStore`) with real Ed25519
        // release signature verification!
        let mut registered = genesis.clone();
        let wasm_hash_hex = register_rule_factory_wear_v0_1_0_inactive_with_finality(
            &mut registered,
            "operator",
            Some(distfs_root),
            |w, pid| {
                let snap = w.governance_effective_finality_epoch_snapshot(0);
                let approved = hash_json(&w.proposals[&pid].manifest).unwrap();
                let payload = GovernanceFinalityCertificate::signing_payload_v1(
                    pid,
                    &approved,
                    1,
                    0,
                    &snap.validator_set_hash,
                    &snap.stake_root,
                    snap.threshold_bps,
                    snap.effective_min_unique_signers(),
                    GOV_SIGNER_NODE,
                );
                let sig = format!(
                    "{}{}",
                    GovernanceFinalityCertificate::SIGNATURE_PREFIX_ED25519_V1,
                    hex::encode(gov_key.sign(&payload).to_bytes())
                );
                Ok(GovernanceFinalityCertificate {
                    proposal_id: pid,
                    manifest_hash: approved,
                    consensus_height: 1,
                    epoch_id: 0,
                    min_unique_signers: snap.effective_min_unique_signers(),
                    threshold: snap.threshold,
                    validator_set_hash: snap.validator_set_hash,
                    stake_root: snap.stake_root,
                    threshold_bps: snap.threshold_bps,
                    signatures: BTreeMap::from([(GOV_SIGNER_NODE.into(), sig)]),
                })
            },
        )
        .expect("DistFS inactive registration of factory_wear_v1 0.1.0");
        assert_eq!(
            wasm_hash_hex,
            rule_factory_wear_v0_1_0_expected_sha256().unwrap()
        );
        // Confirm default production registry remains INACTIVE at H=0 (`Active-Path-Impact: None`)!
        assert!(
            !registered
                .module_registry()
                .active
                .contains_key(RULE_FACTORY_WEAR_V1_MODULE_ID)
        );
        let record_key = ModuleRegistry::record_key(
            RULE_FACTORY_WEAR_V1_MODULE_ID,
            RULE_FACTORY_WEAR_V0_1_0_VERSION,
        );
        let record_manifest = registered.module_registry.records[&record_key]
            .manifest
            .clone();
        let wasm_byte_len = registered.module_artifact_bytes[&wasm_hash_hex].len();
        let genesis_world = registered.clone();

        let manifest_hash_bytes = Hash32::hex(&hash_json(&record_manifest).unwrap())
            .unwrap()
            .0;
        let wasm_hash_bytes = Hash32::hex(&wasm_hash_hex).unwrap().0;
        let binding_entry = Binding {
            module_id: record_manifest.module_id.clone(),
            module_version: record_manifest.version.clone(),
            wasm_hash: Hash32(wasm_hash_bytes),
            artifact_identity_hash: paid_artifact_identity_hash(
                record_manifest.artifact_identity.as_ref().unwrap(),
            ),
        };

        let install_instance = |w: &mut World| {
            w.state.module_instances.insert(
                FACTORY_WEAR_INSTANCE_ID.into(),
                ModuleInstanceState {
                    instance_id: FACTORY_WEAR_INSTANCE_ID.into(),
                    module_id: RULE_FACTORY_WEAR_V1_MODULE_ID.into(),
                    module_version: RULE_FACTORY_WEAR_V0_1_0_VERSION.into(),
                    wasm_hash: wasm_hash_hex.clone(),
                    owner_agent_id: "operator".into(),
                    install_target: Default::default(),
                    active: true,
                    installed_at: 0,
                },
            );
        };

        // H=1: First governed carrier (`batch_rows = h1_batch_rows`).
        let (h1_limits, h1_plan_bytes) = encode_canonical_factory_wear_plan_bytes(
            manifest_hash_bytes,
            wasm_hash_bytes,
            METERING_H1,
            max_rows,
            h1_batch_rows,
        )
        .unwrap();
        let h1_plan_hex = crate::util::sha256_hex(&h1_plan_bytes);
        let mut h1_before = genesis_world.clone();
        let (h1_pid, h1_receipt, mut h1_after, h1_applied) = finalize_manifest_proposal(
            &mut h1_before,
            &gov_key,
            json!({
                (spec.manifest_field): {
                    "digest": h1_plan_hex,
                    "byte_length": h1_plan_bytes.len().to_string(),
                },
                "module_changes": {
                    "activate": [{
                        "module_id": RULE_FACTORY_WEAR_V1_MODULE_ID,
                        "version": RULE_FACTORY_WEAR_V0_1_0_VERSION,
                    }],
                },
            }),
            1,
        );
        install_instance(&mut h1_after);
        let h1_core = Core {
            schema_version: "VersionActivationV1".into(),
            scope: CoreScope {
                world_id: "world".into(),
                branch_id: "canonical".into(),
            },
            proposal_id: h1_pid.to_string(),
            prior_activation_id: Some(Hash32(GENESIS_ACTIVATION)),
            base_manifest_hash: Hash32::hex(&h1_before.current_manifest_hash().unwrap()).unwrap(),
            new_manifest_hash: Hash32::hex(&h1_applied).unwrap(),
            from_execution_version: EXECUTION_VERSION_NATIVE_V0.into(),
            to_execution_version: spec.version_id.into(),
            effective_canonical_height: 1,
            metering_schedule_version: "factory-wear-zero-fee-v1".into(),
            metering_schedule_hash: Hash32(METERING_H1),
            artifact_identities: vec![binding_entry.clone()],
            compatibility_declaration_hash: Hash32([0x61; 32]),
            migrations: Vec::new(),
            governance_receipt_ref: Reference {
                digest: Hash32(Sha256::digest(&h1_receipt).into()),
                byte_length: h1_receipt.len() as u64,
            },
        };
        let h1_core_bytes = encode_canonical_cbor(&h1_core).unwrap();
        let h1_activation_id = domain_hash(b"oasis7/version-activation/v1", &h1_core_bytes);

        // H=2: Governed upgrade in the same version (`batch_rows = h2_batch_rows`).
        let (h2_limits, h2_plan_bytes) = encode_canonical_factory_wear_plan_bytes(
            manifest_hash_bytes,
            wasm_hash_bytes,
            METERING_H2,
            max_rows,
            h2_batch_rows,
        )
        .unwrap();
        let h2_plan_hex = crate::util::sha256_hex(&h2_plan_bytes);
        let mut h2_before = h1_after.clone();
        let (h2_pid, h2_receipt, mut h2_after, h2_applied) = finalize_manifest_proposal(
            &mut h2_before,
            &gov_key,
            json!({
                (spec.manifest_field): {
                    "digest": h2_plan_hex,
                    "byte_length": h2_plan_bytes.len().to_string(),
                },
            }),
            2,
        );
        install_instance(&mut h2_after);
        let h2_core = Core {
            schema_version: "VersionActivationV1".into(),
            scope: CoreScope {
                world_id: "world".into(),
                branch_id: "canonical".into(),
            },
            proposal_id: h2_pid.to_string(),
            prior_activation_id: Some(Hash32(h1_activation_id)),
            base_manifest_hash: Hash32::hex(&h2_before.current_manifest_hash().unwrap()).unwrap(),
            new_manifest_hash: Hash32::hex(&h2_applied).unwrap(),
            from_execution_version: spec.version_id.into(),
            to_execution_version: spec.version_id.into(),
            effective_canonical_height: 2,
            metering_schedule_version: "factory-wear-zero-fee-v2".into(),
            metering_schedule_hash: Hash32(METERING_H2),
            artifact_identities: vec![binding_entry],
            compatibility_declaration_hash: Hash32([0x62; 32]),
            migrations: Vec::new(),
            governance_receipt_ref: Reference {
                digest: Hash32(Sha256::digest(&h2_receipt).into()),
                byte_length: h2_receipt.len() as u64,
            },
        };
        let h2_core_bytes = encode_canonical_cbor(&h2_core).unwrap();
        let h2_activation_id = domain_hash(b"oasis7/version-activation/v1", &h2_core_bytes);

        // H=3: Governed rollback to `NativeV0` (`"v0"`), finalized/included
        // at canonical height 2 and effective at height 3.
        let mut h3_before = h2_after.clone();
        let (h3_pid, h3_receipt, h3_after, h3_applied) = finalize_manifest_proposal(
            &mut h3_before,
            &gov_key,
            json!({ "rollback": EXECUTION_VERSION_NATIVE_V0 }),
            2,
        );
        let h3_core = Core {
            schema_version: "VersionActivationV1".into(),
            scope: CoreScope {
                world_id: "world".into(),
                branch_id: "canonical".into(),
            },
            proposal_id: h3_pid.to_string(),
            prior_activation_id: Some(Hash32(h2_activation_id)),
            base_manifest_hash: Hash32::hex(&h3_before.current_manifest_hash().unwrap()).unwrap(),
            new_manifest_hash: Hash32::hex(&h3_applied).unwrap(),
            from_execution_version: spec.version_id.into(),
            to_execution_version: EXECUTION_VERSION_NATIVE_V0.into(),
            effective_canonical_height: 3,
            metering_schedule_version: "native-zero-fee-v0".into(),
            metering_schedule_hash: Hash32(METERING_H3_ROLLBACK),
            artifact_identities: Vec::new(),
            compatibility_declaration_hash: Hash32([0x63; 32]),
            migrations: Vec::new(),
            governance_receipt_ref: Reference {
                digest: Hash32(Sha256::digest(&h3_receipt).into()),
                byte_length: h3_receipt.len() as u64,
            },
        };
        let h3_core_bytes = encode_canonical_cbor(&h3_core).unwrap();
        let h3_activation_id = domain_hash(b"oasis7/version-activation/v1", &h3_core_bytes);

        Self {
            genesis_world,
            h1: GovernedTransitionStep {
                before: h1_before,
                after: h1_after,
                core_bytes: h1_core_bytes,
                activation_id: h1_activation_id,
                receipt_bytes: h1_receipt,
                plan_bytes: Some(h1_plan_bytes),
                plan_limits: Some(h1_limits),
                max_rows,
                batch_rows: h1_batch_rows,
            },
            h2: GovernedTransitionStep {
                before: h2_before,
                after: h2_after,
                core_bytes: h2_core_bytes,
                activation_id: h2_activation_id,
                receipt_bytes: h2_receipt,
                plan_bytes: Some(h2_plan_bytes),
                plan_limits: Some(h2_limits),
                max_rows,
                batch_rows: h2_batch_rows,
            },
            h3_rollback: GovernedTransitionStep {
                before: h3_before,
                after: h3_after,
                core_bytes: h3_core_bytes,
                activation_id: h3_activation_id,
                receipt_bytes: h3_receipt,
                plan_bytes: None,
                plan_limits: None,
                max_rows,
                batch_rows: h2_batch_rows,
            },
            wasm_hash_hex,
            wasm_byte_len,
        }
    }

    pub(in crate::world) fn world_at(&self, target_height: u64) -> &World {
        match target_height {
            0 => &self.genesis_world,
            1 => &self.h1.after,
            2 => &self.h2.after,
            _ => &self.h3_rollback.after,
        }
    }

    pub(in crate::world) fn mint_binding_at(
        &self,
        memory: &MemoryBudget,
        target_height: u64,
        covered_through_height: u64,
    ) -> ActiveRuleBinding {
        self.resolve_binding_at(memory, target_height, covered_through_height, false)
            .unwrap()
    }

    pub(in crate::world) fn resolve_binding_at(
        &self,
        memory: &MemoryBudget,
        target_height: u64,
        covered_through_height: u64,
        checkpoint_at_first_activation: bool,
    ) -> Result<ActiveRuleBinding, GovernedRuleBindingError> {
        let mut io = quota();
        let mut ctx = ControlPageContext::new(memory, &mut io, work(), 8_000_000, no_stop).unwrap();
        let scope = GovernedRuleScope {
            world_id: "world",
            branch_id: "canonical",
            profile_id: "profile-9175-factory-wear-shadow",
        };
        let cut = |h: u64| GovernedRuleCut {
            scope,
            height: h,
            block_hash: match h {
                1 => [0xa1; 32],
                2 => [0xa2; 32],
                3 => [0xa3; 32],
                _ => [u8::try_from(h + 1).unwrap(); 32],
            },
        };
        let target_cut = cut(target_height);
        let origin = GovernedAnchorOrigin::GenesisNativeV0 {
            activation_id: GENESIS_ACTIVATION,
            governing_manifest_hash: Hash32::hex(
                &self.genesis_world.current_manifest_hash().unwrap(),
            )
            .unwrap()
            .0,
            metering_schedule_hash: [0x21; 32],
        };
        let mut transitions = Vec::new();
        if target_height >= 1 {
            transitions.push(GovernedActivationInput {
                inclusion_height: 1,
                inclusion_block_hash: [0xa1; 32],
                core_bytes: &self.h1.core_bytes,
                activation_id: self.h1.activation_id,
                before: &self.h1.before,
                governance_receipt: &self.h1.receipt_bytes,
                after: &self.h1.after,
                plan_bytes: self.h1.plan_bytes.as_deref(),
            });
        }
        if target_height >= 2 {
            transitions.push(GovernedActivationInput {
                inclusion_height: 2,
                inclusion_block_hash: [0xa2; 32],
                core_bytes: &self.h2.core_bytes,
                activation_id: self.h2.activation_id,
                before: &self.h2.before,
                governance_receipt: &self.h2.receipt_bytes,
                after: &self.h2.after,
                plan_bytes: self.h2.plan_bytes.as_deref(),
            });
        }
        if target_height >= 2 && covered_through_height >= 3 {
            transitions.push(GovernedActivationInput {
                inclusion_height: 2,
                inclusion_block_hash: [0xa2; 32],
                core_bytes: &self.h3_rollback.core_bytes,
                activation_id: self.h3_rollback.activation_id,
                before: &self.h3_rollback.before,
                governance_receipt: &self.h3_rollback.receipt_bytes,
                after: &self.h3_rollback.after,
                plan_bytes: None,
            });
        }

        let (anchor, origin, transitions) = if checkpoint_at_first_activation {
            let (first, rest) = transitions.split_first().expect("checkpoint requires H=1");
            (
                cut(1),
                GovernedAnchorOrigin::GovernedActivation(*first),
                rest,
            )
        } else {
            (cut(0), origin, transitions.as_slice())
        };
        let world_ref = self.world_at(target_height);
        let active_step = match target_height {
            1 => Some(&self.h1),
            2 => Some(&self.h2),
            _ => None,
        };
        if let Some(step) = active_step {
            let limits_ref = step.plan_limits.as_ref().unwrap();
            with_factory_wear_compile_contracts(
                limits_ref,
                step.max_rows,
                step.batch_rows,
                self.wasm_byte_len,
                |compile| {
                    world_ref.resolve_active_rule_binding(
                        GovernedRuleResolutionRequest {
                            anchor,
                            origin,
                            target: target_cut,
                            covered_through: target_cut,
                            transitions,
                            limits: GovernedActivationLimits {
                                core_bytes: 65_536,
                                receipt_bytes: 16_384,
                                total_manifest_bytes: 262_144,
                                total_wasm_bytes: 2 << 20,
                                wire_bounds: RuleWireBoundsV1 {
                                    max_bytes: 65_536,
                                    max_items: 16_384,
                                },
                                max_transitions: 4,
                            },
                            compile: Some(compile),
                        },
                        &mut ctx,
                    )
                },
            )
        } else {
            world_ref.resolve_active_rule_binding(
                GovernedRuleResolutionRequest {
                    anchor,
                    origin,
                    target: target_cut,
                    covered_through: target_cut,
                    transitions,
                    limits: GovernedActivationLimits {
                        core_bytes: 65_536,
                        receipt_bytes: 16_384,
                        total_manifest_bytes: 262_144,
                        total_wasm_bytes: 2 << 20,
                        wire_bounds: RuleWireBoundsV1 {
                            max_bytes: 65_536,
                            max_items: 16_384,
                        },
                        max_transitions: 4,
                    },
                    compile: None,
                },
                &mut ctx,
            )
        }
    }
}
