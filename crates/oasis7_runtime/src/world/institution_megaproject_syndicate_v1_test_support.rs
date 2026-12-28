//! Shared Wasmtime test harness for `SC-32` Peacetime Co-op Institution #3
//! (**Sector Megaproject Syndicate**, `inst.sector_megaproject_syndicate.v1`; `DES-WR-SC32-V1` §10.3).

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
    Manifest, ModuleActivation, ModuleChangeSet, PolicySet, ProposalDecision,
    REASON_ESCROW_CONSERVATION_VIOLATION, Sc32PilotKindV1, WorldError,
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

const MEGA_WASM_BYTES: &[u8] = include_bytes!(
    "../../tests/fixtures/world_runtime/institution-migration-v1/sc32_inst_sector_megaproject_syndicate_v1.bin"
);
const MEGA_PROVENANCE_JSON: &str = include_str!(
    "../../tests/fixtures/world_runtime/institution-migration-v1/sc32_inst_sector_megaproject_syndicate_v1.provenance.json"
);
const MEGA_MODULE_ID: &str = "module.sc32.inst_sector_megaproject_syndicate";
const MEGA_MODULE_VERSION: &str = "1.0.0";
const MEGA_NAMESPACE: &str = "inst.sector_megaproject_syndicate.v1";
pub(super) const MEGA_INST_A: &str = "inst-mega-a";
pub(super) const MEGA_INST_B: &str = "inst-mega-b";
const MEGA_SCHEMA_HASH: &str = "9f1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b7c8d9e0f1a";
const FINALITY_EPOCH: u64 = 4;
const MEGA_COMMANDS: [&str; 5] = [
    "propose_megaproject",
    "commit_milestone_lot",
    "verify_milestone_cut",
    "abort_and_release",
    "inspect_noop",
];

pub(super) type CommittedMegaCall = (
    Box<InstitutionExecutionReceiptV1>,
    Vec<DurableEffectOutboxRecordV1>,
);
type MegaGrantMap = BTreeMap<(String, String, String), CapabilityGrantV2>;

pub(super) fn assert_mega_err_has<T: std::fmt::Debug>(res: Result<T, WorldError>, needle: &str) {
    let err = res.unwrap_err();
    assert!(
        format!("{err:?}").contains(needle),
        "expected `{needle}` in `{err:?}`"
    );
}

pub(super) fn decode_outbox_json(record: &DurableEffectOutboxRecordV1) -> JsonValue {
    serde_cbor::from_slice(&record.canonical_payload).expect("decode outbox canonical CBOR JSON")
}

pub(super) fn assert_megaproject_provenance_and_no_monopoly_caps(manifest: &ModuleManifest) {
    let prov: JsonValue = serde_json::from_str(MEGA_PROVENANCE_JSON).unwrap();
    let actual_sha = sha256_hex(MEGA_WASM_BYTES);
    let art = &prov["artifacts"]["sc32_inst_sector_megaproject_syndicate_v1.bin"];
    assert_eq!(art["module_id"].as_str(), Some(MEGA_MODULE_ID));
    assert_eq!(art["namespace"].as_str(), Some(MEGA_NAMESPACE));
    assert_eq!(art["sha256"].as_str(), Some(actual_sha.as_str()));
    assert_eq!(
        art["byte_length"].as_u64(),
        Some(MEGA_WASM_BYTES.len() as u64)
    );
    assert_eq!(
        prov["governance_pilot_authority_preempted"].as_bool(),
        Some(false)
    );
    // Zero governance vote amplification / zero private monopoly write hooks.
    assert_eq!(
        manifest.required_caps,
        vec!["escrow.hold.v1".to_string(), "outbox.notice.v1".to_string()]
    );
}

pub(super) fn assert_megaproject_free_gate_and_fault_guards(
    h: &mut MegaprojectHarness,
    sb: &mut WasmExecutor,
    propose_payload: &JsonValue,
) {
    let prev = h.prepare_call(
        ("alice", MEGA_INST_A),
        ("propose_megaproject", "m-prev"),
        propose_payload.clone(),
    );
    let gov_prev = MegaprojectHarness::to_governed(prev.clone(), 100);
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

    let noop = h.prepare_call(
        ("alice", MEGA_INST_A),
        ("inspect_noop", "m-noop"),
        json!({}),
    );
    let (r_noop, ev_noop) = (h.full_root(), h.world.journal().events.len());
    assert_eq!(
        h.world
            .execute_trusted_institution_command(noop, sb)
            .unwrap(),
        InstitutionCommandOutcomeV1::NoEffect
    );
    assert_eq!(
        (h.full_root(), h.world.journal().events.len()),
        (r_noop, ev_noop)
    );
}

pub(super) fn assert_megaproject_negative_funding_guards(
    h: &mut MegaprojectHarness,
    sb: &mut WasmExecutor,
    project_id: &str,
) {
    // 1. Faulty guest emitting non-conserving escrow delta is rejected fail-closed by Tier-2.
    let mut unbal = commit_lot_json(MEGA_INST_A, project_id, "Electricity", 100);
    unbal["inject_unbalanced_delta"] = json!(1);
    let unbal_call = h.prepare_call(
        ("alice", MEGA_INST_A),
        ("commit_milestone_lot", "m-unbal"),
        unbal,
    );
    let r0 = h.full_root();
    assert_mega_err_has(
        h.world.execute_trusted_institution_command(unbal_call, sb),
        REASON_ESCROW_CONSERVATION_VIOLATION,
    );
    assert_eq!(h.full_root(), r0);

    // 2. Over-funding lot (> M1 Electricity target 300) is rejected by guest invariants.
    assert_mega_err_has(
        h.exec_trusted(
            sb,
            ("bob", MEGA_INST_A),
            ("commit_milestone_lot", "m-overfund"),
            commit_lot_json(MEGA_INST_A, project_id, "Electricity", 301),
        ),
        "sandbox:",
    );

    // 3. Premature verify_milestone_cut before full stage funding is rejected.
    assert_mega_err_has(
        h.exec_trusted(
            sb,
            ("alice", MEGA_INST_A),
            ("verify_milestone_cut", "m-premature"),
            verify_cut_json(MEGA_INST_A, project_id, "M1"),
        ),
        "sandbox:",
    );
}

pub(super) fn setup_dual_instance_megaprojects_for_abort_and_freeze(
    h: &mut MegaprojectHarness,
    sb: &mut WasmExecutor,
) {
    // Instance A ("refinery-a"): M1 completes cleanly; M2 is partially funded then misses deadline 25.
    let _ = h.exec_committed(
        sb,
        ("alice", MEGA_INST_A),
        ("propose_megaproject", "ra-prop"),
        propose_json(
            MEGA_INST_A,
            "refinery-a",
            "shared_refinery_hub",
            "sector-9",
            100,
            &[("M1", 200, 0, 15), ("M2", 300, 200, 25)],
        ),
    );
    let _ = h.exec_committed(
        sb,
        ("bob", MEGA_INST_A),
        ("commit_milestone_lot", "ra-m1-e"),
        commit_lot_json(MEGA_INST_A, "refinery-a", "Electricity", 200),
    );
    let _ = h.exec_committed(
        sb,
        ("bob", MEGA_INST_A),
        ("verify_milestone_cut", "ra-m1-v"),
        verify_cut_json(MEGA_INST_A, "refinery-a", "M1"),
    );
    for (who, kind, amt, n) in [
        ("alice", "Electricity", 50, "ra-m2-a"),
        ("bob", "Electricity", 100, "ra-m2-b"),
        ("carol", "Data", 80, "ra-m2-c"),
    ] {
        let _ = h.exec_committed(
            sb,
            (who, MEGA_INST_A),
            ("commit_milestone_lot", n),
            commit_lot_json(MEGA_INST_A, "refinery-a", kind, amt),
        );
    }

    // Instance B ("refinery-b"): partially funded M1 drained under admission_frozen emergency_drain.
    let _ = h.exec_committed(
        sb,
        ("alice", MEGA_INST_B),
        ("propose_megaproject", "rb-prop"),
        propose_json(
            MEGA_INST_B,
            "refinery-b",
            "shared_refinery_hub",
            "sector-9",
            50,
            &[("M1", 400, 100, 60)],
        ),
    );
    for (who, kind, amt, n) in [
        ("bob", "Electricity", 120, "rb-m1-b"),
        ("carol", "Data", 40, "rb-m1-c"),
    ] {
        let _ = h.exec_committed(
            sb,
            (who, MEGA_INST_B),
            ("commit_milestone_lot", n),
            commit_lot_json(MEGA_INST_B, "refinery-b", kind, amt),
        );
    }
}

pub(super) fn propose_json(
    inst: &str,
    project_id: &str,
    facility_kind: &str,
    sector_id: &str,
    steward_bond_electricity: i64,
    milestones: &[(&str, i64, i64, u64)],
) -> JsonValue {
    let entries: Vec<JsonValue> = milestones
        .iter()
        .map(
            |&(stage_id, target_electricity, target_data, deadline_tick)| {
                json!({
                    "stage_id": stage_id,
                    "target_electricity": target_electricity,
                    "target_data": target_data,
                    "deadline_tick": deadline_tick,
                })
            },
        )
        .collect();
    json!({
        "instance_id": inst,
        "project_id": project_id,
        "facility_kind": facility_kind,
        "sector_id": sector_id,
        "steward_bond_electricity": steward_bond_electricity,
        "milestones": entries,
    })
}

pub(super) fn commit_lot_json(
    inst: &str,
    project_id: &str,
    resource_kind: &str,
    amount: i64,
) -> JsonValue {
    json!({
        "instance_id": inst,
        "project_id": project_id,
        "resource_kind": resource_kind,
        "amount": amount,
    })
}

pub(super) fn verify_cut_json(inst: &str, project_id: &str, stage_id: &str) -> JsonValue {
    json!({
        "instance_id": inst,
        "project_id": project_id,
        "stage_id": stage_id,
    })
}

pub(super) fn abort_json(inst: &str, project_id: &str, emergency_drain: bool) -> JsonValue {
    json!({
        "instance_id": inst,
        "project_id": project_id,
        "emergency_drain": emergency_drain,
    })
}

pub(super) fn mega_wasm_sandbox() -> WasmExecutor {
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

fn sign_mega_grant(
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
            "module_id": MEGA_MODULE_ID,
            "module_version": MEGA_MODULE_VERSION,
            "namespace": MEGA_NAMESPACE,
            "object_kind": object_kind,
            "object_name": object_name,
            "operation": operation,
            "max_payload_bytes": max_bytes,
            "policy_class": "governed-institution"
        },
        "expires_at_tick": 500,
        "grant_nonce": format!("mega-{object_kind}-{agent_id}-{instance_id}-{object_name}")
    })))
}

fn megaproject_manifest() -> ModuleManifest {
    let wasm_hash = sha256_hex(MEGA_WASM_BYTES);
    ModuleManifest {
        module_id: MEGA_MODULE_ID.into(),
        name: "SC-32 Peacetime Co-op Sector Megaproject Syndicate".into(),
        version: MEGA_MODULE_VERSION.into(),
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
                commands: MEGA_COMMANDS
                    .iter()
                    .map(|cmd| ModuleCommandDeclaration {
                        namespace: MEGA_NAMESPACE.into(),
                        name: (*cmd).into(),
                        schema_version: 1,
                        schema_hash: MEGA_SCHEMA_HASH.into(),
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

pub(super) struct MegaprojectHarness {
    pub(super) world: World,
    pub(super) manifest: ModuleManifest,
    governance_proposal_id: u64,
    command_grants: MegaGrantMap,
}

impl MegaprojectHarness {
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

        let manifest = megaproject_manifest();
        world
            .register_module_artifact(manifest.wasm_hash.clone(), MEGA_WASM_BYTES)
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

        for (inst, owner) in [(MEGA_INST_A, "owner_a"), (MEGA_INST_B, "owner_b")] {
            world.state.module_instances.insert(
                inst.into(),
                ModuleInstanceState {
                    instance_id: inst.into(),
                    module_id: MEGA_MODULE_ID.into(),
                    module_version: MEGA_MODULE_VERSION.into(),
                    wasm_hash: manifest.wasm_hash.clone(),
                    owner_agent_id: owner.into(),
                    install_target: Default::default(),
                    active: true,
                    installed_at: world.state().time,
                },
            );
        }

        let mut command_grants = BTreeMap::new();
        for agent_id in ["alice", "bob", "carol"] {
            for inst in [MEGA_INST_A, MEGA_INST_B] {
                for eff in ["escrow.hold.v1", "outbox.notice.v1"] {
                    world
                        .register_capability_grant_v2(sign_mega_grant(
                            (agent_id, inst),
                            ("effect", eff, "invoke"),
                            8192,
                        ))
                        .unwrap();
                }
                for cmd in MEGA_COMMANDS {
                    let g = sign_mega_grant((agent_id, inst), ("command", cmd, "execute"), 4096);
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
            module_id: MEGA_MODULE_ID.into(),
            module_version: MEGA_MODULE_VERSION.into(),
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
            .find(|e| e.module_id == MEGA_MODULE_ID && e.command == cmd)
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
                namespace: MEGA_NAMESPACE.into(),
                name: cmd.into(),
                schema_version: 1,
                schema_hash: MEGA_SCHEMA_HASH.into(),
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
    ) -> CommittedMegaCall {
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
            "module_id": MEGA_MODULE_ID,
            "module_version": MEGA_MODULE_VERSION,
            "instance_id": inst,
            "schema_hash": MEGA_SCHEMA_HASH,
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
