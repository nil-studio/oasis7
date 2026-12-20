//! Four-guest real `wasm32-unknown-unknown` (`A`, `B`, `C`, `D` + `C_drop_row`)
//! governed `RulePlan` fixture and domain adapter for `#9173` / `#9172` E2E
//! and recovery validation (`doc/world-runtime/runtime/runtime-integration.md#rule-plan-example`).

use super::super::*;
use crate::{
    Action, DomainEvent, GovernanceFinalityCertificate, GovernanceFinalitySignerRegistry,
    ProposalDecision,
    state::ModuleInstanceState,
    util::{hash_json, sha256_hex},
    world::{
        GovernedActivationInput, GovernedActivationLimits, GovernedAnchorOrigin,
        GovernedCompileContracts, GovernedNodeContract, GovernedNodeLimits, GovernedRuleCut,
        GovernedRuleResolutionRequest, GovernedRuleScope, World,
        activation_evidence::{
            EXECUTION_VERSION_NATIVE_V0,
            core::{Binding, Core, Hash32, Reference, Scope as CoreScope, domain_hash},
        },
        paged_actions::tests::{Pages, no_stop, quota, work},
    },
};
use ed25519_dalek::{Signer, SigningKey};
use oasis7_agent_api::world_action::{GeoPos, WorldRuleCommandV1};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleArtifactIdentity, ModuleEmit, ModuleKind, ModuleLimits, ModuleManifest, ModuleOutput,
    ModuleRecord, ModuleRegistry, ModuleRole, ModuleSubscription, encode_canonical_cbor,
    rule_plan::{
        EXECUTION_VERSION_RULE_PLAN_V1, MANIFEST_FIELD_RULE_PLAN_V1, RuleBatchLimitsV1,
        RuleDescriptorRefV1, RuleGroupV1, RuleInputRefV1, RuleNodeV1, RulePlanLimitsV1, RulePlanV1,
        RuleSinkV1, RuleWireBoundsV1, encode_rule_plan_v1,
    },
};
use oasis7_wasm_orchestrator::{
    ColumnContract, CompileContracts, GroupColumns, GroupResourceBound, InputContract, NodeColumns,
    NodeResourceBound, OrderedWrite, RequiredSettlement, ResolvedSettlement, SettlementGroup,
    SettlementLimits, SinkColumns,
};
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};

pub(super) const NODE_A_WASM: &[u8] =
    include_bytes!("../../tests/fixtures/rule_plan_four_guests_v1/rule_plan_node_a_v1.bin");
pub(super) const NODE_B_WASM: &[u8] =
    include_bytes!("../../tests/fixtures/rule_plan_four_guests_v1/rule_plan_node_b_v1.bin");
pub(super) const NODE_C_WASM: &[u8] =
    include_bytes!("../../tests/fixtures/rule_plan_four_guests_v1/rule_plan_node_c_v1.bin");
pub(super) const NODE_D_WASM: &[u8] =
    include_bytes!("../../tests/fixtures/rule_plan_four_guests_v1/rule_plan_node_d_v1.bin");
pub(super) const NODE_C_DROP_ROW_WASM: &[u8] = include_bytes!(
    "../../tests/fixtures/rule_plan_four_guests_v1/rule_plan_node_c_drop_row_v1.bin"
);
pub(super) const FOUR_GUEST_PROVENANCE_JSON: &str = include_str!(
    "../../tests/fixtures/rule_plan_four_guests_v1/rule_plan_four_guests_v1.provenance.json"
);

pub(super) const MODULE_ID_A: &str = "module.rule_plan.power_available";
pub(super) const MODULE_ID_B: &str = "module.rule_plan.power_demand_cap";
pub(super) const MODULE_ID_C: &str = "module.rule_plan.power_allocated";
pub(super) const MODULE_ID_D: &str = "module.rule_plan.power_unused_available";
pub(super) const MODULE_ID_C_DROP_ROW: &str = "module.rule_plan.power_allocated_drop_row";

const SIGNER_NODE: &str = "rule-plan-four-guest-signer";
const METERING_HASH: RuleHashV1 = [0x45; 32];
const ROLLBACK_METERING_HASH: RuleHashV1 = [0x46; 32];
const GENESIS_ACTIVATION: RuleHashV1 = [0x12; 32];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NodeCVariant {
    Normal,
    DropRow,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct FourGuestPlanConfig {
    pub(super) batch_rows: u64,
    pub(super) c_variant: NodeCVariant,
    pub(super) second_group: bool,
    pub(super) audit_subscriber: bool,
    pub(super) with_rollback_at_h3: bool,
}

fn wire_bounds() -> RuleWireBoundsV1 {
    RuleWireBoundsV1 {
        max_bytes: 65_536,
        max_items: 32_768,
    }
}

fn desc(id: &str) -> RuleDescriptorRefV1 {
    RuleDescriptorRefV1 {
        id: id.into(),
        version: "1".into(),
        hash: [0x37; 32],
    }
}

fn build_audit_subscriber_wasm() -> Vec<u8> {
    let raw = encode_canonical_cbor(&ModuleOutput {
        new_state: None,
        effects: vec![],
        tick_lifecycle: None,
        output_bytes: 0,
        emits: vec![ModuleEmit {
            kind: "audit.four_guest_rule_seen".into(),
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

fn signed_four_guest_manifest(
    key: &SigningKey,
    module_id: &str,
    wasm_bytes: &[u8],
) -> ModuleManifest {
    let wasm_hash = sha256_hex(wasm_bytes);
    let source_hash = sha256_hex(module_id.as_bytes());
    let build_manifest_hash = sha256_hex(b"build-9173-four-guests-v1");
    let payload = ModuleArtifactIdentity::signing_payload_v1(
        &wasm_hash,
        &source_hash,
        &build_manifest_hash,
        SIGNER_NODE,
    );
    let identity = ModuleArtifactIdentity {
        source_hash,
        build_manifest_hash,
        signer_node_id: SIGNER_NODE.into(),
        signature_scheme: ModuleArtifactIdentity::SIGNATURE_SCHEME_ED25519.into(),
        artifact_signature: format!(
            "{}{}",
            ModuleArtifactIdentity::SIGNATURE_PREFIX_ED25519_V1,
            hex::encode(key.sign(&payload).to_bytes())
        ),
    };
    ModuleManifest {
        module_id: module_id.into(),
        name: module_id.into(),
        version: "1.0.0".into(),
        kind: ModuleKind::Pure,
        role: ModuleRole::Domain,
        wasm_hash,
        interface_version: "wasm-1".into(),
        exports: vec!["call".into()],
        subscriptions: Vec::new(),
        required_caps: Vec::new(),
        abi_contract: Default::default(),
        artifact_identity: Some(identity),
        limits: ModuleLimits {
            max_mem_bytes: 16 << 20,
            max_gas: 2_000_000,
            max_call_rate: 16,
            max_output_bytes: 4096,
            max_effects: 0,
            max_emits: 1,
        },
    }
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

fn plan_limits() -> RulePlanLimitsV1 {
    RulePlanLimitsV1 {
        groups: 2,
        nodes: 5,
        edges: 16,
        chain: 4,
        fanout: 4,
        rows: 8,
        calls: 24,
        input_bytes: 262_144,
        request_bytes: 16_777_216,
        output_bytes: 131_072,
        fuel: 64_000_000,
        work: 2_000_000,
        live_bytes: 262_144,
        original_events: 16,
    }
}

pub(super) fn four_guest_prologue_budget() -> RulePlanPrologueBudget {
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
            fuel: 128_000_000,
            work: 4_000_000,
            input_bytes: 524_288,
            request_bytes: 33_554_432,
            output_bytes: 262_144,
            live_bytes: 524_288,
            original_events: 24,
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

struct RollbackTransition {
    before: Box<World>,
    after: Box<World>,
    target_world: Box<World>,
    core_bytes: Vec<u8>,
    activation_id: RuleHashV1,
    receipt_bytes: Vec<u8>,
}

pub(super) struct FourGuestPowerGovernedWorld {
    cfg: FourGuestPlanConfig,
    pub(super) genesis_world: Box<World>,
    wasm_before: Box<World>,
    wasm_after: Box<World>,
    pub(super) target_world: Box<World>,
    core_bytes: Vec<u8>,
    pub(super) activation_id: RuleHashV1,
    receipt_bytes: Vec<u8>,
    plan_bytes: Vec<u8>,
    pub(super) node_a_wasm_hash: String,
    pub(super) node_d_wasm_hash: String,
    wasm_len_max: usize,
    wasm_len_sum: usize,
    rollback: Option<RollbackTransition>,
}

impl FourGuestPowerGovernedWorld {
    pub(super) fn build(cfg: FourGuestPlanConfig) -> Self {
        let key = SigningKey::from_bytes(&[0x6b; 32]);
        let mut genesis = Box::new(World::new());
        genesis.chain_resource_manifest.world_id = "world".into();
        genesis.chain_resource_manifest.chain_id = "canonical".into();
        genesis.chain_resource_manifest.genesis_ref = Some("four-guest-genesis".into());
        super::seed_replayable_power_organization(&mut genesis);
        genesis
            .set_governance_finality_signer_registry(GovernanceFinalitySignerRegistry {
                slot_id: "activation".into(),
                threshold: 1,
                threshold_bps: 10_000,
                signer_bindings: BTreeMap::from([(
                    SIGNER_NODE.into(),
                    hex::encode(key.verifying_key().to_bytes()),
                )]),
                validator_stakes: BTreeMap::from([(SIGNER_NODE.into(), 100)]),
            })
            .unwrap();
        let snapshot = genesis.governance_effective_finality_epoch_snapshot(0);
        genesis
            .set_governance_finality_epoch_snapshot(snapshot.clone())
            .unwrap();

        let (c_mod_id, c_wasm) = match cfg.c_variant {
            NodeCVariant::Normal => (MODULE_ID_C, NODE_C_WASM),
            NodeCVariant::DropRow => (MODULE_ID_C_DROP_ROW, NODE_C_DROP_ROW_WASM),
        };
        let m_a = signed_four_guest_manifest(&key, MODULE_ID_A, NODE_A_WASM);
        let m_b = signed_four_guest_manifest(&key, MODULE_ID_B, NODE_B_WASM);
        let m_c = signed_four_guest_manifest(&key, c_mod_id, c_wasm);
        let m_d = signed_four_guest_manifest(&key, MODULE_ID_D, NODE_D_WASM);

        let mut wasm_before = genesis.clone();
        for (m, bytes) in [
            (&m_a, NODE_A_WASM),
            (&m_b, NODE_B_WASM),
            (&m_c, c_wasm),
            (&m_d, NODE_D_WASM),
        ] {
            wasm_before.module_artifacts.insert(m.wasm_hash.clone());
            wasm_before
                .module_artifact_bytes
                .insert(m.wasm_hash.clone(), Arc::from(bytes));
        }

        let d_src0 = desc("power.four.src.g0");
        let d_src1 = desc("power.four.src.g1");
        let d_node = desc("power.four.node.v1");
        let d_sink0 = desc("power.four.sink.g0");
        let d_sink1 = desc("power.four.sink.g1");
        let batch_limits = RuleBatchLimitsV1 {
            rows: cfg.batch_rows,
            input_bytes: 8192,
            request_bytes: 524_288,
            output_bytes: 4096,
            batches: 4,
        };
        let mk_node = |node_id: &str,
                       inst_id: &str,
                       m: &ModuleManifest,
                       inputs: Vec<RuleInputRefV1>| RuleNodeV1 {
            node_id: node_id.into(),
            system_id: "sys.power_four".into(),
            instance_id: inst_id.into(),
            module_id: m.module_id.clone(),
            module_version: m.version.clone(),
            module_manifest_hash: Hash32::hex(&hash_json(m).unwrap()).unwrap().0,
            wasm_hash: Hash32::hex(&m.wasm_hash).unwrap().0,
            interface_version: "wasm-1".into(),
            metering_schedule_hash: METERING_HASH,
            schema: d_node.clone(),
            inputs,
            batch_limits: batch_limits.clone(),
        };

        let mut groups = vec![RuleGroupV1 {
            group_id: "g0".into(),
            source: d_src0,
            max_rows: 4,
            nodes: vec![
                mk_node(
                    "node_a",
                    "inst.g0.node_a",
                    &m_a,
                    vec![RuleInputRefV1::Source(0), RuleInputRefV1::Source(1)],
                ),
                mk_node(
                    "node_b",
                    "inst.g0.node_b",
                    &m_b,
                    vec![RuleInputRefV1::Source(2), RuleInputRefV1::Source(3)],
                ),
                mk_node(
                    "node_c",
                    "inst.g0.node_c",
                    &m_c,
                    vec![
                        RuleInputRefV1::EarlierNode { node: 0, column: 0 },
                        RuleInputRefV1::EarlierNode { node: 1, column: 0 },
                    ],
                ),
                mk_node(
                    "node_d",
                    "inst.g0.node_d",
                    &m_d,
                    vec![
                        RuleInputRefV1::EarlierNode { node: 0, column: 0 },
                        RuleInputRefV1::EarlierNode { node: 2, column: 0 },
                    ],
                ),
            ],
            sinks: vec![RuleSinkV1 {
                adapter: d_sink0,
                inputs: vec![
                    RuleInputRefV1::EarlierNode { node: 2, column: 0 },
                    RuleInputRefV1::EarlierNode { node: 3, column: 0 },
                ],
            }],
        }];
        if cfg.second_group {
            groups.push(RuleGroupV1 {
                group_id: "g1".into(),
                source: d_src1,
                max_rows: 4,
                nodes: vec![mk_node(
                    "g1_surplus",
                    "inst.g1.surplus",
                    &m_a,
                    vec![RuleInputRefV1::Source(0), RuleInputRefV1::Source(1)],
                )],
                sinks: vec![RuleSinkV1 {
                    adapter: d_sink1,
                    inputs: vec![RuleInputRefV1::EarlierNode { node: 0, column: 0 }],
                }],
            });
        }

        let plan = RulePlanV1 {
            limits: plan_limits(),
            groups,
        };
        let plan_bytes = encode_rule_plan_v1(&plan, wire_bounds()).unwrap();

        let wasm_len_max = [NODE_A_WASM, NODE_B_WASM, c_wasm, NODE_D_WASM]
            .into_iter()
            .map(<[u8]>::len)
            .max()
            .unwrap();
        let wasm_len_sum = NODE_A_WASM.len()
            + NODE_B_WASM.len()
            + c_wasm.len()
            + NODE_D_WASM.len()
            + if cfg.second_group {
                NODE_A_WASM.len()
            } else {
                0
            };

        let finalize_proposal = |before: &mut World, content: serde_json::Value, height: u64| {
            let mut m = before.manifest().clone();
            m.version += 1;
            m.content = content;
            let pid = before.propose_manifest_update(m, "operator").unwrap();
            let approved = before.shadow_proposal(pid).unwrap();
            before
                .approve_proposal(pid, "operator", ProposalDecision::Approve)
                .unwrap();
            let sig_payload = GovernanceFinalityCertificate::signing_payload_v1(
                pid,
                &approved,
                height,
                0,
                &snapshot.validator_set_hash,
                &snapshot.stake_root,
                snapshot.threshold_bps,
                snapshot.effective_min_unique_signers(),
                SIGNER_NODE,
            );
            let sig = format!(
                "{}{}",
                GovernanceFinalityCertificate::SIGNATURE_PREFIX_ED25519_V1,
                hex::encode(key.sign(&sig_payload).to_bytes())
            );
            let cert = GovernanceFinalityCertificate {
                proposal_id: pid,
                manifest_hash: approved,
                consensus_height: height,
                epoch_id: 0,
                min_unique_signers: snapshot.effective_min_unique_signers(),
                threshold: snapshot.threshold,
                validator_set_hash: snapshot.validator_set_hash.clone(),
                stake_root: snapshot.stake_root.clone(),
                threshold_bps: snapshot.threshold_bps,
                signatures: BTreeMap::from([(SIGNER_NODE.into(), sig)]),
            };
            let receipt = encode_canonical_cbor(&cert).unwrap();
            let mut after = Box::new(before.clone());
            let applied = after.apply_proposal_with_finality(pid, &cert).unwrap();
            (pid, receipt, after, applied)
        };
        let (proposal_id, receipt_bytes, wasm_after, applied_hash) = finalize_proposal(
            &mut wasm_before,
            json!({
                MANIFEST_FIELD_RULE_PLAN_V1: {
                    "digest": sha256_hex(&plan_bytes),
                    "byte_length": plan_bytes.len().to_string(),
                },
                "module_changes": {
                    "register": [&m_a, &m_b, &m_c, &m_d],
                    "activate": [
                        {"module_id": &m_a.module_id, "version": &m_a.version},
                        {"module_id": &m_b.module_id, "version": &m_b.version},
                        {"module_id": &m_c.module_id, "version": &m_c.version},
                        {"module_id": &m_d.module_id, "version": &m_d.version},
                    ],
                },
            }),
            1,
        );

        let mut target_world = wasm_after.clone();
        let mut instances = vec![
            ("inst.g0.node_a", &m_a),
            ("inst.g0.node_b", &m_b),
            ("inst.g0.node_c", &m_c),
            ("inst.g0.node_d", &m_d),
        ];
        if cfg.second_group {
            instances.push(("inst.g1.surplus", &m_a));
        }
        for (inst_id, m) in instances {
            target_world.state.module_instances.insert(
                inst_id.into(),
                ModuleInstanceState {
                    instance_id: inst_id.into(),
                    module_id: m.module_id.clone(),
                    module_version: m.version.clone(),
                    wasm_hash: m.wasm_hash.clone(),
                    owner_agent_id: "operator".into(),
                    install_target: Default::default(),
                    active: true,
                    installed_at: 0,
                },
            );
        }

        if cfg.audit_subscriber {
            let sub_wasm = build_audit_subscriber_wasm();
            let sub_hash = sha256_hex(&sub_wasm);
            target_world.module_artifacts.insert(sub_hash.clone());
            target_world
                .module_artifact_bytes
                .insert(sub_hash.clone(), Arc::from(sub_wasm.as_slice()));
            let sub_manifest = ModuleManifest {
                module_id: "sub.four_guest.observer".into(),
                name: "sub.four_guest.observer".into(),
                version: "1.0.0".into(),
                kind: ModuleKind::Pure,
                role: ModuleRole::Rule,
                wasm_hash: sub_hash.clone(),
                interface_version: "wasm-1".into(),
                exports: vec!["call".into()],
                subscriptions: vec![ModuleSubscription {
                    event_kinds: vec!["world_rule.committed".into()],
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
                    max_call_rate: 8,
                    max_output_bytes: 1024,
                    max_effects: 0,
                    max_emits: 2,
                },
            };
            target_world
                .module_registry
                .active
                .insert(sub_manifest.module_id.clone(), sub_manifest.version.clone());
            target_world.module_registry.records.insert(
                ModuleRegistry::record_key(&sub_manifest.module_id, &sub_manifest.version),
                ModuleRecord {
                    manifest: sub_manifest.clone(),
                    registered_at: 0,
                    registered_by: "operator".into(),
                    audit_event_id: None,
                },
            );
            target_world.state.module_instances.insert(
                "inst.sub.four_guest".into(),
                ModuleInstanceState {
                    instance_id: "inst.sub.four_guest".into(),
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

        target_world.submit_action(Action::RegisterAgent {
            agent_id: "fifo-four-guest-alice".into(),
            pos: GeoPos {
                x_cm: 10_000,
                y_cm: 20_000,
                z_cm: 0,
            },
        });

        let mk_binding = |m: &ModuleManifest| Binding {
            module_id: m.module_id.clone(),
            module_version: m.version.clone(),
            wasm_hash: Hash32::hex(&m.wasm_hash).unwrap(),
            artifact_identity_hash: paid_artifact_identity_hash(
                m.artifact_identity.as_ref().unwrap(),
            ),
        };
        let mut artifact_identities = vec![
            mk_binding(&m_a),
            mk_binding(&m_b),
            mk_binding(&m_c),
            mk_binding(&m_d),
        ];
        artifact_identities.sort_by(|a, b| a.key().cmp(&b.key()));
        artifact_identities.dedup_by(|a, b| a.key() == b.key());

        let core = Core {
            schema_version: "VersionActivationV1".into(),
            scope: CoreScope {
                world_id: "world".into(),
                branch_id: "canonical".into(),
            },
            proposal_id: proposal_id.to_string(),
            prior_activation_id: Some(Hash32(GENESIS_ACTIVATION)),
            base_manifest_hash: Hash32::hex(&wasm_before.current_manifest_hash().unwrap()).unwrap(),
            new_manifest_hash: Hash32::hex(&applied_hash).unwrap(),
            from_execution_version: EXECUTION_VERSION_NATIVE_V0.into(),
            to_execution_version: EXECUTION_VERSION_RULE_PLAN_V1.into(),
            effective_canonical_height: 1,
            metering_schedule_version: "zero-fee-v1".into(),
            metering_schedule_hash: Hash32(METERING_HASH),
            artifact_identities,
            compatibility_declaration_hash: Hash32([0x56; 32]),
            migrations: Vec::new(),
            governance_receipt_ref: Reference {
                digest: Hash32(Sha256::digest(&receipt_bytes).into()),
                byte_length: receipt_bytes.len() as u64,
            },
        };
        let core_bytes = encode_canonical_cbor(&core).unwrap();
        let activation_id = domain_hash(b"oasis7/version-activation/v1", &core_bytes);

        let rollback = cfg.with_rollback_at_h3.then(|| {
            let mut rb_before = wasm_after.clone();
            let (rb_pid, rb_receipt, rb_after, rb_applied) =
                finalize_proposal(&mut rb_before, json!({ "rollback": "native-v0" }), 2);
            let rb_target_world = rb_after.clone();
            let rb_core = Core {
                schema_version: "VersionActivationV1".into(),
                scope: CoreScope {
                    world_id: "world".into(),
                    branch_id: "canonical".into(),
                },
                proposal_id: rb_pid.to_string(),
                prior_activation_id: Some(Hash32(activation_id)),
                base_manifest_hash: Hash32::hex(&rb_before.current_manifest_hash().unwrap())
                    .unwrap(),
                new_manifest_hash: Hash32::hex(&rb_applied).unwrap(),
                from_execution_version: EXECUTION_VERSION_RULE_PLAN_V1.into(),
                to_execution_version: EXECUTION_VERSION_NATIVE_V0.into(),
                effective_canonical_height: 3,
                metering_schedule_version: "native-zero-fee-v0".into(),
                metering_schedule_hash: Hash32(ROLLBACK_METERING_HASH),
                artifact_identities: Vec::new(),
                compatibility_declaration_hash: Hash32([0x57; 32]),
                migrations: Vec::new(),
                governance_receipt_ref: Reference {
                    digest: Hash32(Sha256::digest(&rb_receipt).into()),
                    byte_length: rb_receipt.len() as u64,
                },
            };
            let rb_core_bytes = encode_canonical_cbor(&rb_core).unwrap();
            let rb_activation_id = domain_hash(b"oasis7/version-activation/v1", &rb_core_bytes);
            RollbackTransition {
                before: rb_before,
                after: rb_after,
                target_world: rb_target_world,
                core_bytes: rb_core_bytes,
                activation_id: rb_activation_id,
                receipt_bytes: rb_receipt,
            }
        });

        Self {
            cfg,
            genesis_world: genesis,
            wasm_before,
            wasm_after,
            target_world,
            core_bytes,
            activation_id,
            receipt_bytes,
            plan_bytes,
            node_a_wasm_hash: m_a.wasm_hash,
            node_d_wasm_hash: m_d.wasm_hash,
            wasm_len_max,
            wasm_len_sum,
            rollback,
        }
    }

    pub(super) fn rollback_activation_id(&self) -> Option<RuleHashV1> {
        self.rollback.as_ref().map(|r| r.activation_id)
    }

    pub(super) fn mint_binding(
        &self,
        memory: &MemoryBudget,
        target_height: u64,
    ) -> ActiveRuleBinding {
        let mut io = quota();
        let mut ctx = ControlPageContext::new(memory, &mut io, work(), 8_000_000, no_stop).unwrap();
        let scope = GovernedRuleScope {
            world_id: "world",
            branch_id: "canonical",
            profile_id: "profile-9173-four-guests",
        };
        let cut = |h: u64| GovernedRuleCut {
            scope,
            height: h,
            block_hash: match h {
                1 => [0xaa; 32],
                2 if self.rollback.is_some() => [0xbb; 32],
                _ => [u8::try_from(h + 1).unwrap(); 32],
            },
        };
        let anchor = cut(0);
        let target = cut(target_height);
        let covered_through = target;
        let genesis_hash = Hash32::hex(&self.genesis_world.current_manifest_hash().unwrap())
            .unwrap()
            .0;
        let origin = GovernedAnchorOrigin::GenesisNativeV0 {
            activation_id: GENESIS_ACTIVATION,
            governing_manifest_hash: genesis_hash,
            metering_schedule_hash: [0x22; 32],
        };
        let mut transitions = Vec::new();
        if target_height >= 1 {
            transitions.push(GovernedActivationInput {
                inclusion_height: 1,
                inclusion_block_hash: [0xaa; 32],
                core_bytes: &self.core_bytes,
                activation_id: self.activation_id,
                before: &self.wasm_before,
                governance_receipt: &self.receipt_bytes,
                after: &self.wasm_after,
                plan_bytes: Some(&self.plan_bytes),
            });
        }
        if target_height >= 2
            && let Some(rb) = &self.rollback
        {
            transitions.push(GovernedActivationInput {
                inclusion_height: 2,
                inclusion_block_hash: [0xbb; 32],
                core_bytes: &rb.core_bytes,
                activation_id: rb.activation_id,
                before: &rb.before,
                governance_receipt: &rb.receipt_bytes,
                after: &rb.after,
                plan_bytes: None,
            });
        }

        let target_is_wasm = target_height >= 1 && !(self.rollback.is_some() && target_height >= 3);
        let world_ref = if target_height == 0 {
            &self.genesis_world
        } else if let Some(rb) = &self.rollback
            && target_height >= 3
        {
            &rb.target_world
        } else {
            &self.target_world
        };

        let limits = plan_limits();
        let d_src0 = desc("power.four.src.g0");
        let d_src1 = desc("power.four.src.g1");
        let d_node = desc("power.four.node.v1");
        let d_sink0 = desc("power.four.sink.g0");
        let d_sink1 = desc("power.four.sink.g1");
        let col = |semantic: &'static str| ColumnContract {
            semantic,
            unit: "mw",
            min: 0,
            max: 10_000,
        };
        let c_supply = col("supply");
        let c_reserve = col("reserve");
        let c_demand = col("demand");
        let c_cap = col("line_cap");
        let c_avail = col("available");
        let c_capped = col("capped_demand");
        let c_alloc = col("allocated");
        let c_unused = col("unused_available");

        let r_s0 = RuleInputRefV1::Source(0);
        let r_s1 = RuleInputRefV1::Source(1);
        let r_s2 = RuleInputRefV1::Source(2);
        let r_s3 = RuleInputRefV1::Source(3);
        let r_n0 = RuleInputRefV1::EarlierNode { node: 0, column: 0 };
        let r_n1 = RuleInputRefV1::EarlierNode { node: 1, column: 0 };
        let r_n2 = RuleInputRefV1::EarlierNode { node: 2, column: 0 };
        let r_n3 = RuleInputRefV1::EarlierNode { node: 3, column: 0 };

        let ic = |column, permitted| InputContract { column, permitted };
        let nc = |node_id, inputs, outputs| NodeColumns {
            node_id,
            descriptor: &d_node,
            inputs,
            outputs,
        };
        let gnc = |group_id, node_id, instance_id| GovernedNodeContract {
            group_id,
            node_id,
            system_id: "sys.power_four",
            instance_id,
            descriptor: &d_node,
        };
        let na_in = [ic(c_supply, &r_s0), ic(c_reserve, &r_s1)];
        let nb_in = [ic(c_demand, &r_s2), ic(c_cap, &r_s3)];
        let nc_in = [ic(c_avail, &r_n0), ic(c_capped, &r_n1)];
        let nd_in = [ic(c_avail, &r_n0), ic(c_alloc, &r_n2)];
        let sink0_in = [ic(c_alloc, &r_n2), ic(c_unused, &r_n3)];
        let g1_sink_in = [ic(c_avail, &r_n0)];
        let out_avail = [c_avail];
        let out_capped = [c_capped];
        let out_alloc = [c_alloc];
        let out_unused = [c_unused];
        let g0_src_cols = [c_supply, c_reserve, c_demand, c_cap];
        let g1_src_cols = [c_supply, c_reserve];

        let g0_nodes = [
            nc("node_a", &na_in, &out_avail),
            nc("node_b", &nb_in, &out_capped),
            nc("node_c", &nc_in, &out_alloc),
            nc("node_d", &nd_in, &out_unused),
        ];
        let g1_nodes = [nc("g1_surplus", &na_in, &out_avail)];
        let g0_sinks = [SinkColumns {
            descriptor: &d_sink0,
            inputs: &sink0_in,
        }];
        let g1_sinks = [SinkColumns {
            descriptor: &d_sink1,
            inputs: &g1_sink_in,
        }];

        let mut columns = vec![GroupColumns {
            group_id: "g0",
            source: &d_src0,
            source_columns: &g0_src_cols,
            nodes: &g0_nodes,
            sinks: &g0_sinks,
        }];
        let mut required = vec![RequiredSettlement {
            id: "settle.four.g0",
            group_id: "g0",
            read_point: "tick_start",
        }];
        let t0 = [ResolvedSettlement {
            adapter: &d_sink0,
            id: "settle.four.g0",
            read_point: "tick_start",
            writes: &["power_allocation"],
            must_be_unmodified: &[],
        }];
        let t1 = [ResolvedSettlement {
            adapter: &d_sink1,
            id: "settle.four.g1",
            read_point: "after_g0",
            writes: &["power_allocation"],
            must_be_unmodified: &[],
        }];
        let mut settlements = vec![SettlementGroup {
            group_id: "g0",
            terminals: &t0,
        }];
        let mut ordered_writes = Vec::new();
        let mk_nr = |node_id: &'static str, instance_id: &'static str| NodeResourceBound {
            node_id,
            instance_id,
            batches: 4,
            input_per_call: 8192,
            request_per_call: 524_288,
            output_per_call: 4096,
            fuel_per_call: 2_000_000,
            work_per_call: 20_000,
            instance_call_limit: 8,
        };
        let nr0 = [
            mk_nr("node_a", "inst.g0.node_a"),
            mk_nr("node_b", "inst.g0.node_b"),
            mk_nr("node_c", "inst.g0.node_c"),
            mk_nr("node_d", "inst.g0.node_d"),
        ];
        let nr1 = [mk_nr("g1_surplus", "inst.g1.surplus")];
        let mut resources = vec![GroupResourceBound {
            group_id: "g0",
            nodes: &nr0,
            other_work: 20_000,
            original_events: 4,
            live_bytes: 32_768,
        }];
        let mut node_contracts = vec![
            gnc("g0", "node_a", "inst.g0.node_a"),
            gnc("g0", "node_b", "inst.g0.node_b"),
            gnc("g0", "node_c", "inst.g0.node_c"),
            gnc("g0", "node_d", "inst.g0.node_d"),
        ];
        if self.cfg.second_group {
            columns.push(GroupColumns {
                group_id: "g1",
                source: &d_src1,
                source_columns: &g1_src_cols,
                nodes: &g1_nodes,
                sinks: &g1_sinks,
            });
            required.push(RequiredSettlement {
                id: "settle.four.g1",
                group_id: "g1",
                read_point: "after_g0",
            });
            settlements.push(SettlementGroup {
                group_id: "g1",
                terminals: &t1,
            });
            ordered_writes.push(OrderedWrite {
                earlier: "settle.four.g0",
                later: "settle.four.g1",
                atom: "power_allocation",
            });
            resources.push(GroupResourceBound {
                group_id: "g1",
                nodes: &nr1,
                other_work: 20_000,
                original_events: 4,
                live_bytes: 32_768,
            });
            node_contracts.push(gnc("g1", "g1_surplus", "inst.g1.surplus"));
        }

        world_ref
            .resolve_active_rule_binding(
                GovernedRuleResolutionRequest {
                    anchor,
                    origin,
                    target,
                    covered_through,
                    transitions: &transitions,
                    limits: GovernedActivationLimits {
                        core_bytes: 65_536,
                        receipt_bytes: 16_384,
                        total_manifest_bytes: 262_144,
                        total_wasm_bytes: 2 << 20,
                        wire_bounds: wire_bounds(),
                        max_transitions: 4,
                    },
                    compile: target_is_wasm.then_some(GovernedCompileContracts {
                        host_limits: &limits,
                        host_usage: LogicalUsage {
                            calls: 32,
                            fuel: 128_000_000,
                            work: 4_000_000,
                            input_bytes: 524_288,
                            request_bytes: 33_554_432,
                            output_bytes: 262_144,
                            live_bytes: 524_288,
                            original_events: 24,
                        },
                        contracts: CompileContracts {
                            columns: &columns,
                            max_columns: 64,
                            required: &required,
                            settlements: &settlements,
                            ordered_writes: &ordered_writes,
                            settlement_limits: SettlementLimits {
                                terminals: 2,
                                scope_atoms: 2,
                                ordered_permissions: 1,
                                comparisons: 8,
                            },
                            resources: &resources,
                            persistent_live_bytes: 16_384,
                        },
                        node_contracts: &node_contracts,
                        node_limits: GovernedNodeLimits {
                            groups: columns.len(),
                            nodes: node_contracts.len(),
                            artifact_bytes: self.wasm_len_max,
                            total_artifact_bytes: self.wasm_len_sum,
                        },
                    }),
                },
                &mut ctx,
            )
            .unwrap()
    }
}

/// Power-allocation domain adapter for the 4-guest diamond DAG (`[supply, reserve, demand, cap]`
/// -> `[allocated, unused_available]`) plus optional Group 1 candidate chaining.
pub(super) struct FourGuestPowerDomain<'a> {
    source_rows: Vec<[u64; 4]>,
    pub(super) staged_g0_rows: Vec<(u64, u64)>,
    pub(super) staged_g1_rows: Vec<u64>,
    pub(super) seen_read_points: Vec<RuleHashV1>,
    pub(super) freeze_calls: usize,
    pub(super) stage_calls: usize,
    pub(super) cancel_on_final_sink: Option<&'a AtomicBool>,
}

impl<'a> FourGuestPowerDomain<'a> {
    pub(super) fn new(source_rows: Vec<[u64; 4]>) -> Self {
        Self {
            source_rows,
            staged_g0_rows: Vec::new(),
            staged_g1_rows: Vec::new(),
            seen_read_points: Vec::new(),
            freeze_calls: 0,
            stage_calls: 0,
            cancel_on_final_sink: None,
        }
    }
}

fn power_committed_event(world: &World, now: u64, tag: &str, value: u64) -> DomainEvent {
    DomainEvent::WorldRuleCommitted {
        action_id: 0,
        actor_id: "system.rule_plan".into(),
        request_id: format!("req-four-{tag}-{value}"),
        governance_epoch: world.governance_epoch_for_time(now),
        command: WorldRuleCommandV1::DepositOrganizationEstate {
            organization_id: "org-power-grid".into(),
            material: format!("power-{tag}"),
            amount: i64::try_from(value).unwrap(),
            held_in_trust: false,
        },
        world_binding: world.world_rule_binding(),
    }
}

impl<C: FnMut() -> bool> RuntimeRuleDomainPort<Pages, Pages, C> for FourGuestPowerDomain<'_> {
    fn candidate_overlay_digest(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<RuleHashV1, PagedActionError> {
        ctx.charge_work(
            2,
            ((self.staged_g0_rows.len() * 16) + (self.staged_g1_rows.len() * 8) + 16) as u64,
        )?;
        let mut h = Sha256::new();
        h.update(b"test.power.four_guest.overlay.v1");
        h.update((self.staged_g0_rows.len() as u64).to_be_bytes());
        for &(alloc, unused) in &self.staged_g0_rows {
            h.update(alloc.to_be_bytes());
            h.update(unused.to_be_bytes());
        }
        h.update((self.staged_g1_rows.len() as u64).to_be_bytes());
        for &surplus in &self.staged_g1_rows {
            h.update(surplus.to_be_bytes());
        }
        Ok(h.finalize().into())
    }

    fn freeze_group(
        &mut self,
        _frame: &TickFrame<'_, '_, '_, '_, Pages, Pages, C>,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        self.freeze_calls += 1;
        self.seen_read_points.push(binding.candidate_read_point);
        match source.id.as_str() {
            "power.four.src.g0" => {
                let mut cols: Vec<Vec<u64>> = (0..4)
                    .map(|_| Vec::with_capacity(self.source_rows.len()))
                    .collect();
                for row in &self.source_rows {
                    for (c, &v) in row.iter().enumerate() {
                        cols[c].push(v);
                    }
                }
                FrozenRows::try_new(self.source_rows.len(), cols, max_rows, max_columns)
            }
            "power.four.src.g1" => {
                let mut alloc_col = Vec::new();
                let mut unused_col = Vec::new();
                for &(alloc, unused) in &self.staged_g0_rows {
                    if alloc > 0 || unused > 0 {
                        alloc_col.push(alloc);
                        unused_col.push(unused);
                    }
                }
                FrozenRows::try_new(
                    alloc_col.len(),
                    vec![alloc_col, unused_col],
                    max_rows,
                    max_columns,
                )
            }
            _ => Err(PortError::InvalidData),
        }
    }

    fn stage_terminal(
        &mut self,
        frame: &mut TickFrame<'_, '_, '_, '_, Pages, Pages, C>,
        _binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
        maximum: usize,
    ) -> Result<(), PortError> {
        self.stage_calls += 1;
        match sink.id.as_str() {
            "power.four.sink.g0" => {
                let alloc_col = rows.column(0).ok_or(PortError::InvalidData)?;
                let unused_col = rows.column(1).ok_or(PortError::InvalidData)?;
                if alloc_col.len() != self.source_rows.len() || unused_col.len() != alloc_col.len()
                {
                    return Err(PortError::InvalidData);
                }
                let mut staged = Vec::with_capacity(alloc_col.len());
                for (idx, (&alloc, &unused)) in alloc_col.iter().zip(unused_col.iter()).enumerate()
                {
                    let expected_avail =
                        self.source_rows[idx][0].saturating_sub(self.source_rows[idx][1]);
                    if alloc.checked_add(unused) != Some(expected_avail) {
                        return Err(PortError::InvalidData);
                    }
                    if alloc > 0 || unused > 0 {
                        let encoded = alloc * 1000 + unused;
                        let ev = power_committed_event(
                            frame.base,
                            frame.clock.time(),
                            &format!("g0-r{idx}"),
                            encoded,
                        );
                        frame
                            .publish_system_rule_event(&ev, maximum)
                            .map_err(|_| PortError::Refused)?;
                    }
                    staged.push((alloc, unused));
                }
                self.staged_g0_rows = staged;
                Ok(())
            }
            "power.four.sink.g1" => {
                if let Some(flag) = self.cancel_on_final_sink {
                    flag.store(true, Ordering::Release);
                }
                let surplus_col = rows.column(0).ok_or(PortError::InvalidData)?;
                let mut staged = Vec::with_capacity(surplus_col.len());
                for (idx, &surplus) in surplus_col.iter().enumerate() {
                    if surplus > 0 {
                        let ev = power_committed_event(
                            frame.base,
                            frame.clock.time(),
                            &format!("g1-r{idx}"),
                            surplus,
                        );
                        frame
                            .publish_system_rule_event(&ev, maximum)
                            .map_err(|_| PortError::Refused)?;
                    }
                    staged.push(surplus);
                }
                self.staged_g1_rows = staged;
                Ok(())
            }
            _ => Err(PortError::InvalidData),
        }
    }
}
