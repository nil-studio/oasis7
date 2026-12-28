//! Shared Wasmtime test harness for `SC-32` Peacetime Co-op Institution #2
//! (**Corridor Dividend Charter**, `inst.corridor_dividend_charter.v1`; `DES-WR-SC32-V1` §10.3).

#![cfg(feature = "wasmtime")]

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::{
    ContinuousAgentTurnContextV1, Digest32, GoalSnapshotV1, MemoryContextSnapshotV1,
};
use oasis7_wasm_abi::{
    AgentCommandResponse, CapabilityAudience, CapabilityCatalogSnapshot, CapabilityGrantV2,
    CapabilityPresenter, ModuleAbiContract, ModuleCommandDeclaration, ModuleCommandEnvelope,
    ModuleKind, ModuleLimits, ModuleManifest, ModuleRole, ModuleSchemaDeclarations,
};
use oasis7_wasm_executor::WasmExecutor;
use oasis7_world_state::{
    Action, CapabilityBudgetAccount, CapabilityInvocationContext, CommandOperationKeyV1,
    DurableEffectOutboxRecordV1, GovernedSc32PilotActivationV1, InstitutionExecutionReceiptV1,
    Manifest, ModuleActivation, ModuleChangeSet, PolicySet, ProposalDecision, Sc32PilotKindV1,
    WorldError,
};
use serde_json::{Value as JsonValue, json};

use crate::state::ModuleInstanceState;
use crate::tests::capability_grant_v2::{
    BRANCH_ID, PRESENTER_ID, WORLD_ID, grant_json, install_test_capability_authority_with_metadata,
    signed_grant,
};
use crate::tests::pos;
use crate::util::{hash_json, sha256_hex};
use crate::world::World;
use crate::world::institution_exemplar::{
    GovernedInstitutionCommandInputV1, InstitutionCommandOutcomeV1,
    TrustedInstitutionCommandInputV1,
};

const CORRIDOR_CHARTER_WASM_BYTES: &[u8] = include_bytes!(
    "../../tests/fixtures/world_runtime/institution-migration-v1/sc32_inst_corridor_dividend_charter_v1.bin"
);
const CORRIDOR_CHARTER_PROVENANCE_JSON: &str = include_str!(
    "../../tests/fixtures/world_runtime/institution-migration-v1/sc32_inst_corridor_dividend_charter_v1.provenance.json"
);
const CHARTER_MODULE_ID: &str = "module.sc32.inst_corridor_dividend_charter";
const CHARTER_MODULE_VERSION: &str = "1.0.0";
const CHARTER_NAMESPACE: &str = "inst.corridor_dividend_charter.v1";
pub(super) const CHARTER_INST_A: &str = "inst-corridor-a";
pub(super) const CHARTER_INST_B: &str = "inst-corridor-b";
const CHARTER_SCHEMA_HASH: &str =
    "7c5d8e3a2b1f6a4c9d0e5f3a1b2c4d6e8f0a1b2c3d4e5f60718293a4b5c6d7e8";
const FINALITY_EPOCH: u64 = 4;
const CHARTER_COMMANDS: [&str; 6] = [
    "register_charter",
    "pledge_corridor_stock",
    "contribute_voluntary_fee",
    "distribute_checkpoint_dividend",
    "retire_charter",
    "inspect_noop",
];

pub(super) type CommittedCharterCall = (
    Box<InstitutionExecutionReceiptV1>,
    Vec<DurableEffectOutboxRecordV1>,
);
type CharterGrantMap = BTreeMap<(String, String, String), CapabilityGrantV2>;

pub(super) fn assert_charter_err_has<T: std::fmt::Debug>(res: Result<T, WorldError>, needle: &str) {
    let err = res.unwrap_err();
    assert!(
        format!("{err:?}").contains(needle),
        "expected `{needle}` in `{err:?}`"
    );
}

pub(super) fn decode_outbox_json(record: &DurableEffectOutboxRecordV1) -> JsonValue {
    serde_cbor::from_slice(&record.canonical_payload).expect("decode outbox canonical CBOR JSON")
}

pub(super) fn assert_corridor_charter_provenance_and_free_passage(manifest: &ModuleManifest) {
    let prov: JsonValue = serde_json::from_str(CORRIDOR_CHARTER_PROVENANCE_JSON).unwrap();
    let actual_sha = sha256_hex(CORRIDOR_CHARTER_WASM_BYTES);
    let art = &prov["artifacts"]["sc32_inst_corridor_dividend_charter_v1.bin"];
    assert_eq!(art["module_id"].as_str(), Some(CHARTER_MODULE_ID));
    assert_eq!(art["namespace"].as_str(), Some(CHARTER_NAMESPACE));
    assert_eq!(art["sha256"].as_str(), Some(actual_sha.as_str()));
    assert_eq!(
        art["byte_length"].as_u64(),
        Some(CORRIDOR_CHARTER_WASM_BYTES.len() as u64)
    );
    assert_eq!(
        prov["governance_pilot_authority_preempted"].as_bool(),
        Some(false)
    );
    // Public free-passage ABI redline: only escrow & outbox capability slots, zero spatial hooks.
    assert_eq!(
        manifest.required_caps,
        vec!["escrow.hold.v1".to_string(), "outbox.notice.v1".to_string()]
    );
}

pub(super) fn assert_corridor_charter_free_gate_and_fault_guards(
    h: &mut CorridorCharterHarness,
    sb: &mut WasmExecutor,
    reg_payload: &JsonValue,
) {
    let prev = h.prepare_call(
        ("alice", CHARTER_INST_A),
        ("register_charter", "n-prev"),
        reg_payload.clone(),
    );
    let gov_prev = CorridorCharterHarness::to_governed(prev.clone(), 100);
    let r_prev = h.full_root();
    assert!(matches!(
        h.world.preview_trusted_institution_command(&prev).unwrap(),
        InstitutionCommandOutcomeV1::Preview { .. }
    ));
    assert!(matches!(
        h.world
            .preview_governed_institution_command(&gov_prev)
            .unwrap(),
        InstitutionCommandOutcomeV1::Preview { .. }
    ));
    assert_eq!(h.full_root(), r_prev);

    let noop_call = h.prepare_call(
        ("alice", CHARTER_INST_A),
        ("inspect_noop", "n-noop"),
        json!({}),
    );
    let (r_noop, ev_noop) = (h.full_root(), h.world.journal().events.len());
    assert_eq!(
        h.world
            .execute_trusted_institution_command(noop_call, sb)
            .unwrap(),
        InstitutionCommandOutcomeV1::NoEffect
    );
    assert_eq!(
        (h.full_root(), h.world.journal().events.len()),
        (r_noop, ev_noop)
    );

    let bad_bps = register_charter_json(
        CHARTER_INST_A,
        "bad-bps",
        &[
            ("alice", 5000, "Electricity", 100),
            ("bob", 4999, "Data", 100),
        ],
    );
    let bad_call = h.prepare_call(
        ("alice", CHARTER_INST_A),
        ("register_charter", "n-bad-bps"),
        bad_bps,
    );
    let r_bad = h.full_root();
    assert_charter_err_has(
        h.world.execute_trusted_institution_command(bad_call, sb),
        "sandbox:",
    );
    assert_eq!(h.full_root(), r_bad);
}

pub(super) fn setup_dual_instance_charters_with_pending_fees(
    h: &mut CorridorCharterHarness,
    sb: &mut WasmExecutor,
) {
    let _ = h.exec_committed(
        sb,
        ("alice", CHARTER_INST_A),
        ("register_charter", "a-reg"),
        register_charter_json(
            CHARTER_INST_A,
            "c-shared",
            &[
                ("alice", 3334, "Electricity", 500),
                ("bob", 3333, "Electricity", 400),
                ("carol", 3333, "Data", 300),
            ],
        ),
    );
    let _ = h.exec_committed(
        sb,
        ("bob", CHARTER_INST_B),
        ("register_charter", "b-reg"),
        register_charter_json(
            CHARTER_INST_B,
            "c-shared",
            &[
                ("bob", 6000, "Electricity", 250),
                ("erin", 4000, "Data", 150),
            ],
        ),
    );
    assert_charter_err_has(
        h.exec_trusted(
            sb,
            ("alice", CHARTER_INST_A),
            ("pledge_corridor_stock", "a-forged-inst"),
            pledge_json(CHARTER_INST_B, "c-shared"),
        ),
        "sandbox:",
    );
    for (who, inst, n) in [
        ("alice", CHARTER_INST_A, "a-p1"),
        ("bob", CHARTER_INST_A, "a-p2"),
        ("carol", CHARTER_INST_A, "a-p3"),
        ("bob", CHARTER_INST_B, "b-p1"),
        ("erin", CHARTER_INST_B, "b-p2"),
    ] {
        let _ = h.exec_committed(
            sb,
            (who, inst),
            ("pledge_corridor_stock", n),
            pledge_json(inst, "c-shared"),
        );
    }
    for (inst, kind, amt, n) in [
        (CHARTER_INST_A, "Data", 5, "a-f1"),
        (CHARTER_INST_A, "Electricity", 1, "a-f2"),
        (CHARTER_INST_B, "Electricity", 101, "b-f1"),
    ] {
        let _ = h.exec_committed(
            sb,
            ("dave", inst),
            ("contribute_voluntary_fee", n),
            fee_json(inst, "c-shared", kind, amt),
        );
    }
}

pub(super) fn run_cross_h_act_legacy_drain_and_corridor_charter_coexistence() {
    use crate::domains::institutions::economic_contract_admission::SC32_PILOT_CUTOVER_OPEN_FROZEN;
    use crate::{DomainEvent, RejectReason, WorldEventBody};
    use oasis7_world_state::{
        EconomicContractFulfillmentKind, EconomicContractStatus, EscrowHoldKeyV1, Snapshot,
    };

    let mut h = CorridorCharterHarness::bootstrap();
    let mut sb = charter_wasm_sandbox();
    let (init_elec, init_data) = (
        h.total_resource(ResourceKind::Electricity),
        h.total_resource(ResourceKind::Data),
    );

    // Pre-H_act: open a native EconomicContract before SC-32 EconomicContract pilot activation.
    h.world.submit_action(Action::OpenEconomicContract {
        creator_agent_id: "alice".into(),
        contract_id: "legacy-pre-h-act".into(),
        counterparty_agent_id: "bob".into(),
        fulfillment_kind: EconomicContractFulfillmentKind::AtomicExchange,
        settlement_kind: ResourceKind::Electricity,
        settlement_amount: 40,
        reputation_stake: 4,
        expires_at: 80,
        description: "pre-H_act contract".into(),
    });
    h.world.step().unwrap();
    assert_eq!(
        h.world.state().economic_contracts["legacy-pre-h-act"].status,
        EconomicContractStatus::Open
    );
    let pre_h_act_snap = h.world.snapshot();

    // H_act: activate governed SC-32 EconomicContract pilot bound to Corridor Dividend Charter.
    let act = h.pilot_cert(Sc32PilotKindV1::EconomicContract);
    h.world.activate_governed_sc32_pilot(act).unwrap();

    // Post-H_act: new native OpenEconomicContract is rejected (zero dual-write), while legacy
    // pre-H_act contract drains via Accept + Settle alongside live Corridor Charter execution.
    h.world.submit_action(Action::OpenEconomicContract {
        creator_agent_id: "alice".into(),
        contract_id: "post-h-act-blocked".into(),
        counterparty_agent_id: "bob".into(),
        fulfillment_kind: EconomicContractFulfillmentKind::AtomicExchange,
        settlement_kind: ResourceKind::Electricity,
        settlement_amount: 30,
        reputation_stake: 3,
        expires_at: 80,
        description: "blocked post-H_act open".into(),
    });
    h.world.step().unwrap();
    assert!(
        !h.world
            .state()
            .economic_contracts
            .contains_key("post-h-act-blocked")
    );
    assert!(h.world.journal().events.iter().any(|ev| matches!(
        &ev.body,
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            reason: RejectReason::RuleDenied { notes },
            ..
        }) if notes == &[SC32_PILOT_CUTOVER_OPEN_FROZEN.to_string()]
    )));

    for action in [
        Action::AcceptEconomicContract {
            accepter_agent_id: "bob".into(),
            contract_id: "legacy-pre-h-act".into(),
        },
        Action::SettleEconomicContract {
            operator_agent_id: "alice".into(),
            contract_id: "legacy-pre-h-act".into(),
            success: true,
            notes: "post-H_act drain".into(),
        },
    ] {
        h.world.submit_action(action);
        h.world.step().unwrap();
    }
    assert_eq!(
        h.world.state().economic_contracts["legacy-pre-h-act"].status,
        EconomicContractStatus::Settled
    );

    let _ = h.exec_committed(
        &mut sb,
        ("alice", CHARTER_INST_A),
        ("register_charter", "cx-reg"),
        register_charter_json(
            CHARTER_INST_A,
            "coexist",
            &[
                ("alice", 6000, "Electricity", 200),
                ("bob", 4000, "Data", 100),
            ],
        ),
    );
    for (who, n) in [("alice", "cx-p1"), ("bob", "cx-p2")] {
        let _ = h.exec_committed(
            &mut sb,
            (who, CHARTER_INST_A),
            ("pledge_corridor_stock", n),
            pledge_json(CHARTER_INST_A, "coexist"),
        );
    }
    let _ = h.exec_committed(
        &mut sb,
        ("dave", CHARTER_INST_A),
        ("contribute_voluntary_fee", "cx-fee"),
        fee_json(CHARTER_INST_A, "coexist", "Electricity", 37),
    );
    let _ = h.exec_committed(
        &mut sb,
        ("alice", CHARTER_INST_A),
        ("retire_charter", "cx-ret"),
        retire_json(CHARTER_INST_A, "coexist"),
    );
    let slot_key = EscrowHoldKeyV1::new(CHARTER_INST_A, "charter:coexist").unwrap();
    assert!(h.world.escrow_hold_record(&slot_key).unwrap().is_drained());
    assert_eq!(
        (
            h.total_resource(ResourceKind::Electricity),
            h.total_resource(ResourceKind::Data),
        ),
        (init_elec, init_data)
    );

    let live_root = h.full_root();
    let final_snap = Snapshot::from_json(&h.world.snapshot().to_json().unwrap()).unwrap();
    for restored in [
        World::from_snapshot(pre_h_act_snap, h.world.journal().clone()).unwrap(),
        World::from_snapshot(final_snap, h.world.journal().clone()).unwrap(),
    ] {
        assert_eq!(
            restored.institution_full_state_root_hex().unwrap(),
            live_root
        );
    }
}

pub(super) fn register_charter_json(
    inst: &str,
    charter_id: &str,
    shareholders: &[(&str, u16, &str, i64)],
) -> JsonValue {
    let entries: Vec<JsonValue> = shareholders
        .iter()
        .map(|&(agent_id, bps, pledge_kind, pledge_amount)| {
            json!({
                "agent_id": agent_id,
                "bps": bps,
                "pledge_kind": pledge_kind,
                "pledge_amount": pledge_amount,
            })
        })
        .collect();
    json!({
        "instance_id": inst,
        "charter_id": charter_id,
        "shareholders": entries,
    })
}

pub(super) fn pledge_json(inst: &str, charter_id: &str) -> JsonValue {
    json!({
        "instance_id": inst,
        "charter_id": charter_id,
    })
}

pub(super) fn fee_json(inst: &str, charter_id: &str, kind: &str, amount: i64) -> JsonValue {
    json!({
        "instance_id": inst,
        "charter_id": charter_id,
        "resource_kind": kind,
        "amount": amount,
    })
}

pub(super) fn distribute_json(inst: &str, charter_id: &str, kind: &str) -> JsonValue {
    json!({
        "instance_id": inst,
        "charter_id": charter_id,
        "resource_kind": kind,
    })
}

pub(super) fn retire_json(inst: &str, charter_id: &str) -> JsonValue {
    json!({
        "instance_id": inst,
        "charter_id": charter_id,
    })
}

pub(super) fn charter_wasm_sandbox() -> WasmExecutor {
    WasmExecutor::new(crate::tests::test_wasm_executor_config()).expect("Wasmtime executor")
}

fn instance_audience(instance_id: &str) -> CapabilityAudience {
    CapabilityAudience {
        world_id: WORLD_ID.into(),
        branch_id: BRANCH_ID.into(),
        finality_epoch: FINALITY_EPOCH,
        target_kind: "module_instance".into(),
        target_id: Some(instance_id.into()),
    }
}

fn sign_charter_grant(
    (agent_id, instance_id): (&str, &str),
    (object_kind, object_name, operation): (&str, &str, &str),
    max_bytes: u64,
) -> CapabilityGrantV2 {
    signed_grant(grant_json(json!({
        "subject": {
            "kind": "agent",
            "agent_id": agent_id,
            "owner_binding": format!("owner-{agent_id}"),
            "generation": 1
        },
        "audience": {
            "target_kind": "module_instance",
            "target_id": instance_id
        },
        "scope": {
            "module_id": CHARTER_MODULE_ID,
            "module_version": CHARTER_MODULE_VERSION,
            "namespace": CHARTER_NAMESPACE,
            "object_kind": object_kind,
            "object_name": object_name,
            "operation": operation,
            "max_payload_bytes": max_bytes,
            "policy_class": "governed-institution"
        },
        "expires_at_tick": 500,
        "grant_nonce": format!("corridor-{object_kind}-{agent_id}-{instance_id}-{object_name}")
    })))
}

fn corridor_charter_manifest() -> ModuleManifest {
    let wasm_hash = sha256_hex(CORRIDOR_CHARTER_WASM_BYTES);
    ModuleManifest {
        module_id: CHARTER_MODULE_ID.into(),
        name: "SC-32 Peacetime Co-op Corridor Dividend Charter".into(),
        version: CHARTER_MODULE_VERSION.into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Domain,
        wasm_hash: wasm_hash.clone(),
        interface_version: "wasm-1".into(),
        exports: ["alloc", "reduce", "call", "memory"]
            .map(String::from)
            .to_vec(),
        subscriptions: Vec::new(),
        required_caps: vec!["escrow.hold.v1".into(), "outbox.notice.v1".into()],
        abi_contract: ModuleAbiContract {
            abi_version: Some(1),
            input_schema: Some("cbor".into()),
            output_schema: Some("cbor".into()),
            cap_slots: BTreeMap::from([
                ("escrow_hold_slot".into(), "escrow.hold.v1".into()),
                ("outbox_notice_slot".into(), "outbox.notice.v1".into()),
            ]),
            declarations: ModuleSchemaDeclarations {
                commands: CHARTER_COMMANDS
                    .iter()
                    .map(|cmd| ModuleCommandDeclaration {
                        namespace: CHARTER_NAMESPACE.into(),
                        name: (*cmd).into(),
                        schema_version: 1,
                        schema_hash: CHARTER_SCHEMA_HASH.into(),
                        max_payload_bytes: 4096,
                    })
                    .collect(),
            },
            ..ModuleAbiContract::default()
        },
        artifact_identity: Some(crate::tests::signed_test_artifact_identity(&wasm_hash)),
        limits: ModuleLimits {
            max_mem_bytes: 16 * 1024 * 1024,
            max_gas: 5_000_000,
            max_call_rate: 100,
            max_output_bytes: 64 * 1024,
            max_effects: 16,
            max_emits: 8,
        },
    }
}

pub(super) struct CorridorCharterHarness {
    pub(super) world: World,
    pub(super) manifest: ModuleManifest,
    governance_proposal_id: u64,
    command_grants: CharterGrantMap,
}

impl CorridorCharterHarness {
    pub(super) fn bootstrap() -> Self {
        let mut world = World::new();
        world.set_policy(PolicySet::allow_all());
        for cap in ["escrow.hold.v1", "outbox.notice.v1"] {
            world.add_capability(crate::CapabilityGrant::allow_all(cap));
        }
        for (id, elec, data) in [
            ("alice", 10_000, 10_000),
            ("bob", 10_000, 10_000),
            ("carol", 10_000, 10_000),
            ("dave", 25_000, 15_000),
            ("erin", 10_000, 10_000),
            ("owner_a", 50_000, 50_000),
            ("owner_b", 50_000, 50_000),
        ] {
            world.submit_action(Action::RegisterAgent {
                agent_id: id.into(),
                pos: pos(0, 0),
            });
            world.step().unwrap();
            world
                .set_agent_resource_balance(id, ResourceKind::Electricity, elec)
                .unwrap();
            world
                .set_agent_resource_balance(id, ResourceKind::Data, data)
                .unwrap();
            world
                .install_capability_agent_identity(id, format!("owner-{id}"), 1)
                .unwrap();
        }
        install_test_capability_authority_with_metadata(
            &mut world,
            BTreeSet::new(),
            "finality-9",
            BRANCH_ID,
            "block-hash-4",
            3,
            9,
            false,
        )
        .unwrap();

        let manifest = corridor_charter_manifest();
        world
            .register_module_artifact(manifest.wasm_hash.clone(), CORRIDOR_CHARTER_WASM_BYTES)
            .unwrap();
        let changes = ModuleChangeSet {
            register: vec![manifest.clone()],
            activate: vec![ModuleActivation {
                module_id: manifest.module_id.clone(),
                version: manifest.version.clone(),
            }],
            ..ModuleChangeSet::default()
        };
        let governance_proposal_id = world
            .propose_manifest_update(
                Manifest {
                    version: world.manifest().version + 1,
                    content: json!({ "module_changes": changes }),
                },
                "governance-proposer",
            )
            .unwrap();
        world.shadow_proposal(governance_proposal_id).unwrap();
        world
            .approve_proposal(
                governance_proposal_id,
                "governance-proposer",
                ProposalDecision::Approve,
            )
            .unwrap();
        world.apply_proposal(governance_proposal_id).unwrap();

        for (inst, owner) in [(CHARTER_INST_A, "owner_a"), (CHARTER_INST_B, "owner_b")] {
            world.state.module_instances.insert(
                inst.into(),
                ModuleInstanceState {
                    instance_id: inst.into(),
                    module_id: CHARTER_MODULE_ID.into(),
                    module_version: CHARTER_MODULE_VERSION.into(),
                    wasm_hash: manifest.wasm_hash.clone(),
                    owner_agent_id: owner.into(),
                    install_target: Default::default(),
                    active: true,
                    installed_at: world.state().time,
                },
            );
        }

        let mut command_grants = BTreeMap::new();
        for agent_id in ["alice", "bob", "carol", "dave", "erin"] {
            for inst in [CHARTER_INST_A, CHARTER_INST_B] {
                for eff in ["escrow.hold.v1", "outbox.notice.v1"] {
                    world
                        .register_capability_grant_v2(sign_charter_grant(
                            (agent_id, inst),
                            ("effect", eff, "invoke"),
                            8192,
                        ))
                        .unwrap();
                }
                for cmd in CHARTER_COMMANDS {
                    let g = sign_charter_grant((agent_id, inst), ("command", cmd, "execute"), 4096);
                    world.register_capability_grant_v2(g.clone()).unwrap();
                    world
                        .install_capability_budget_account(CapabilityBudgetAccount {
                            subject: g.subject.clone(),
                            grant_id: g.grant_id.clone(),
                            remaining_units: 2048,
                            reserved_units: 0,
                            spent_units: 0,
                        })
                        .unwrap();
                    command_grants.insert((agent_id.into(), inst.into(), cmd.into()), g);
                }
            }
        }

        Self {
            world,
            manifest,
            governance_proposal_id,
            command_grants,
        }
    }

    pub(super) fn full_root(&self) -> String {
        self.world.institution_full_state_root_hex().unwrap()
    }

    pub(super) fn pilot_cert(&self, pilot_kind: Sc32PilotKindV1) -> GovernedSc32PilotActivationV1 {
        GovernedSc32PilotActivationV1 {
            pilot_kind,
            module_id: CHARTER_MODULE_ID.into(),
            module_version: CHARTER_MODULE_VERSION.into(),
            artifact_hash: self.manifest.wasm_hash.clone(),
            manifest_hash: hash_json(&self.manifest).unwrap(),
            activation_epoch: 1,
            activated_at_height: self.world.journal().events.len() as u64,
            governance_proposal_id: self.governance_proposal_id,
            admission_frozen: false,
            frozen_reason: None,
            updated_at_tick: self.world.state().time,
        }
    }

    fn bind_instance_context(
        &mut self,
        mut catalog: CapabilityCatalogSnapshot,
        mut ctx: CapabilityInvocationContext,
    ) -> CapabilityCatalogSnapshot {
        let mut probe = self.world.clone();
        probe
            .install_capability_invocation_context(ctx.clone())
            .unwrap();
        let head = probe.journal().events.last().map(|ev| ev.id).unwrap_or(0);
        if catalog.world_head != head {
            catalog.world_head = head;
            catalog.snapshot_id = catalog.canonical_hash().unwrap();
            ctx.catalog_snapshot_id = catalog.snapshot_id.clone();
        }
        self.world
            .install_capability_invocation_context(ctx)
            .unwrap();
        catalog
    }

    pub(super) fn prepare_call(
        &mut self,
        (agent, inst): (&str, &str),
        (cmd, nonce): (&str, &str),
        payload: JsonValue,
    ) -> TrustedInstitutionCommandInputV1 {
        let grant = self.command_grants[&(agent.into(), inst.into(), cmd.into())].clone();
        let presenter = CapabilityPresenter {
            presenter_id: PRESENTER_ID.into(),
            presenter_kind: "provider".into(),
            session_id: Some(format!("session-{agent}-{inst}")),
            attestation_ref: None,
        };
        let (catalog, mut ctx) = self
            .world
            .capability_context_for_agent_on_instance(agent, inst, presenter.clone(), nonce)
            .unwrap();
        ctx.grant_id = grant.grant_id.clone();
        let catalog = self.bind_instance_context(catalog, ctx);
        let mut selected_entry = catalog
            .entries
            .iter()
            .find(|e| e.module_id == CHARTER_MODULE_ID && e.command == cmd)
            .cloned()
            .unwrap();
        selected_entry.eligible_grant_ids.clear();
        let response = AgentCommandResponse {
            response_nonce: nonce.into(),
            subject: grant.subject.clone(),
            presenter,
            audience: instance_audience(inst),
            catalog_snapshot_id: catalog.snapshot_id.clone(),
            selected_entry,
            envelope: ModuleCommandEnvelope {
                namespace: CHARTER_NAMESPACE.into(),
                name: cmd.into(),
                schema_version: 1,
                schema_hash: CHARTER_SCHEMA_HASH.into(),
                payload: serde_json::to_vec(&payload).unwrap(),
            },
            provider_id: Some(PRESENTER_ID.into()),
            trace_id: Some(format!("trace-{nonce}")),
        };
        TrustedInstitutionCommandInputV1 {
            operation_key: CommandOperationKeyV1::new(
                WORLD_ID,
                inst,
                agent,
                grant.grant_id.clone(),
                nonce,
            )
            .unwrap(),
            grant,
            catalog,
            response,
        }
    }

    pub(super) fn exec_trusted(
        &mut self,
        sb: &mut WasmExecutor,
        target: (&str, &str),
        op: (&str, &str),
        payload: JsonValue,
    ) -> Result<InstitutionCommandOutcomeV1, WorldError> {
        let call = self.prepare_call(target, op, payload);
        self.world.execute_trusted_institution_command(call, sb)
    }

    pub(super) fn exec_committed(
        &mut self,
        sb: &mut WasmExecutor,
        target: (&str, &str),
        op: (&str, &str),
        payload: JsonValue,
    ) -> CommittedCharterCall {
        match self.exec_trusted(sb, target, op, payload).unwrap() {
            InstitutionCommandOutcomeV1::Committed {
                receipt,
                outbox_records,
            } => (receipt, outbox_records),
            other => panic!("expected Committed, got {other:?}"),
        }
    }

    pub(super) fn to_governed(
        t: TrustedInstitutionCommandInputV1,
        valid_until_tick: u64,
    ) -> GovernedInstitutionCommandInputV1 {
        let (agent_id, inst, nonce) = (
            t.operation_key.subject_id.clone(),
            t.operation_key.instance_id.clone(),
            t.operation_key.operation_nonce.clone(),
        );
        let turn_context = ContinuousAgentTurnContextV1 {
            agent_id,
            agent_session_id: format!("session.{inst}"),
            agent_turn_id: format!("turn.{nonce}"),
            decision_request_id: format!("req.{nonce}"),
            request_digest: Digest32::from(format!("blake3:{}", "a".repeat(64))),
            memory_snapshot: MemoryContextSnapshotV1::empty("session_private"),
            goal_snapshot: GoalSnapshotV1::empty(),
            continuation: None,
        };
        let quote = json!({
            "schema_version": "module-command-cost-quote.v1",
            "quote_id": format!("quote.{nonce}"),
            "quote_digest": format!("blake3:{}", "b".repeat(64)),
            "units": 4,
            "valid_until_tick": valid_until_tick,
            "module_id": CHARTER_MODULE_ID,
            "module_version": CHARTER_MODULE_VERSION,
            "instance_id": inst,
            "schema_hash": CHARTER_SCHEMA_HASH,
        });
        GovernedInstitutionCommandInputV1 {
            operation_key: t.operation_key,
            grant: t.grant,
            catalog: t.catalog,
            response: t.response,
            turn_context,
            quote,
        }
    }

    pub(super) fn bal(&self, agent_id: &str, kind: ResourceKind) -> i64 {
        self.world.state().agents[agent_id]
            .state
            .resources
            .get(kind)
    }

    pub(super) fn total_resource(&self, kind: ResourceKind) -> i128 {
        let agents: i128 = self
            .world
            .state()
            .agents
            .values()
            .map(|c| i128::from(c.state.resources.get(kind)))
            .sum();
        let escrow: i128 = self
            .world
            .escrow_holds()
            .values()
            .map(|s| i128::from(s.locked_resources.get(&kind).copied().unwrap_or(0)))
            .sum();
        let treasury = i128::from(
            self.world
                .state()
                .resources
                .get(&kind)
                .copied()
                .unwrap_or(0),
        );
        agents + escrow + treasury
    }
}
