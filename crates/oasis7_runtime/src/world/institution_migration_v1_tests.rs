//! End-to-end `SC-32` open-institution vertical exemplar verification suite and deterministic
//! `institution-migration-v1` content-addressed report bundle generator executing the compiled
//! `wasm32-unknown-unknown` guest (`sc32_inst_escrow_exchange_v1.bin`) inside real Wasmtime
//! `WasmExecutor` (`DES-WR-SC32-V1` §11 `SC32-VERIFY-001`..`SC32-VERIFY-005`; `AC-43` /
//! `PRD-WORLD_RUNTIME-045`).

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
    DurableEffectOutboxRecordV1, EscrowHoldKeyV1, GovernedSc32PilotActivationV1,
    InstitutionExecutionReceiptV1, Manifest, ModuleActivation, ModuleChangeSet, PolicySet,
    ProposalDecision, REASON_ESCROW_CONSERVATION_VIOLATION, REASON_ESCROW_INSUFFICIENT_BALANCE,
    REASON_IDEMPOTENCY_CONFLICT, REASON_PILOT_ADMISSION_FROZEN, REASON_PILOT_EXCLUSIVITY_VIOLATION,
    REASON_PILOT_NOT_ACTIVATED, REASON_TARGET_INSTANCE_MISMATCH, Sc32InstitutionClassV1,
    Sc32PilotKindV1, WorldError,
};
use serde_json::{Value as JsonValue, json};

use crate::state::ModuleInstanceState;
use crate::tests::capability_grant_v2::{
    BRANCH_ID, PRESENTER_ID, WORLD_ID, grant_json, install_test_capability_authority_with_metadata,
    signed_grant,
};
use crate::tests::pos;
use crate::util::{hash_json, sha256_hex};
use crate::world::institution_exemplar::{
    GovernedInstitutionCommandInputV1, InstitutionCommandOutcomeV1,
    TrustedInstitutionCommandInputV1,
};
use crate::world::{World, WorldOwnerBudgetQuoteRequestV1};

const SC32_EXEMPLAR_WASM_BYTES: &[u8] = include_bytes!(
    "../../tests/fixtures/world_runtime/institution-migration-v1/sc32_inst_escrow_exchange_v1.bin"
);

const FINALITY_EPOCH: u64 = 4;
const MODULE_ID: &str = "module.sc32.inst_escrow_exchange";
const MODULE_VERSION: &str = "1.0.0";
const NAMESPACE: &str = "inst.escrow_exchange";
const INST_A: &str = "inst-escrow-a";
const INST_B: &str = "inst-escrow-b";
const SCHEMA_HASH: &str = "8b4c9e2f1d7a6c5b4e3f2a10987654321fedcba9876543210abcdef123456789";
const COMMAND_NAMES: [&str; 5] = [
    "propose_terms",
    "accept_terms",
    "settle_escrow",
    "cancel_or_expire",
    "inspect_noop",
];

fn assert_err_has<T: std::fmt::Debug>(res: Result<T, WorldError>, needle: &str) {
    let err = res.unwrap_err();
    assert!(
        format!("{err:?}").contains(needle),
        "expected `{needle}` in `{err:?}`"
    );
}

fn propose_json(
    inst: &str,
    deal: &str,
    cp: &str,
    ok: &str,
    oa: i64,
    rk: &str,
    ra: i64,
) -> JsonValue {
    json!({
        "instance_id": inst,
        "deal_id": deal,
        "counterparty": cp,
        "offer_kind": ok,
        "offer_amount": oa,
        "request_kind": rk,
        "request_amount": ra,
        "expires_at_tick": 90,
    })
}

fn deal_json(inst: &str, deal: &str) -> JsonValue {
    json!({ "instance_id": inst, "deal_id": deal })
}

fn sc32_wasm_sandbox() -> WasmExecutor {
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

fn sign_inst_grant(
    agent_id: &str,
    instance_id: &str,
    object_kind: &str,
    object_name: &str,
    operation: &str,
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
            "module_id": MODULE_ID,
            "module_version": MODULE_VERSION,
            "namespace": NAMESPACE,
            "object_kind": object_kind,
            "object_name": object_name,
            "operation": operation,
            "max_payload_bytes": max_bytes,
            "policy_class": "governed-institution"
        },
        "expires_at_tick": 500,
        "grant_nonce": format!("{object_kind}-{agent_id}-{instance_id}-{object_name}")
    })))
}

fn sc32_exemplar_manifest() -> ModuleManifest {
    let wasm_hash = sha256_hex(SC32_EXEMPLAR_WASM_BYTES);
    ModuleManifest {
        module_id: MODULE_ID.into(),
        name: "SC-32 Open Institution Escrow Exchange Exemplar".into(),
        version: MODULE_VERSION.into(),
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
            input_kind: Some("cbor".into()),
            output_kind: Some("cbor".into()),
            cap_slots: BTreeMap::from([
                ("escrow_hold_slot".into(), "escrow.hold.v1".into()),
                ("outbox_notice_slot".into(), "outbox.notice.v1".into()),
            ]),
            declarations: ModuleSchemaDeclarations {
                commands: COMMAND_NAMES
                    .iter()
                    .map(|cmd| ModuleCommandDeclaration {
                        namespace: NAMESPACE.into(),
                        name: (*cmd).into(),
                        schema_version: 1,
                        schema_hash: SCHEMA_HASH.into(),
                        max_payload_bytes: 2048,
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
            max_effects: 8,
            max_emits: 8,
        },
    }
}

struct Sc32TestHarness {
    world: World,
    manifest: ModuleManifest,
    governance_proposal_id: u64,
    command_grants: BTreeMap<(String, String, String), CapabilityGrantV2>,
}

impl Sc32TestHarness {
    fn bootstrap() -> Self {
        let mut world = World::new();
        world.set_policy(PolicySet::allow_all());
        for (id, elec, data) in [
            ("alice", 500, 300),
            ("bob", 400, 350),
            ("carol", 250, 250),
            ("dave", 200, 200),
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
                .install_capability_agent_identity(id, &format!("owner-{id}"), 1)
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

        let manifest = sc32_exemplar_manifest();
        world
            .register_module_artifact(manifest.wasm_hash.clone(), SC32_EXEMPLAR_WASM_BYTES)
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

        for (inst, owner) in [(INST_A, "carol"), (INST_B, "dave")] {
            world.state.module_instances.insert(
                inst.into(),
                ModuleInstanceState {
                    instance_id: inst.into(),
                    module_id: MODULE_ID.into(),
                    module_version: MODULE_VERSION.into(),
                    wasm_hash: manifest.wasm_hash.clone(),
                    owner_agent_id: owner.into(),
                    install_target: Default::default(),
                    active: true,
                    installed_at: world.state().time,
                },
            );
        }

        let mut command_grants = BTreeMap::new();
        for agent_id in ["alice", "bob"] {
            for inst in [INST_A, INST_B] {
                for eff in ["escrow.hold.v1", "outbox.notice.v1"] {
                    world
                        .register_capability_grant_v2(sign_inst_grant(
                            agent_id, inst, "effect", eff, "invoke", 4096,
                        ))
                        .unwrap();
                }
                for cmd in COMMAND_NAMES {
                    let g = sign_inst_grant(agent_id, inst, "command", cmd, "execute", 2048);
                    world.register_capability_grant_v2(g.clone()).unwrap();
                    world
                        .install_capability_budget_account(CapabilityBudgetAccount {
                            subject: g.subject.clone(),
                            grant_id: g.grant_id.clone(),
                            remaining_units: 256,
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

    fn full_root(&self) -> String {
        self.world.institution_full_state_root_hex().unwrap()
    }

    fn pilot_cert(&self, pilot_kind: Sc32PilotKindV1) -> GovernedSc32PilotActivationV1 {
        GovernedSc32PilotActivationV1 {
            pilot_kind,
            module_id: MODULE_ID.into(),
            module_version: MODULE_VERSION.into(),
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

    fn prepare_call(
        &mut self,
        agent: &str,
        inst: &str,
        cmd: &str,
        nonce: &str,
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
        let selected_entry = catalog
            .entries
            .iter()
            .find(|e| {
                e.module_id == MODULE_ID
                    && e.instance_id.as_deref() == Some(inst)
                    && e.command == cmd
            })
            .cloned()
            .unwrap();
        let response = AgentCommandResponse {
            response_nonce: nonce.into(),
            subject: grant.subject.clone(),
            presenter,
            audience: instance_audience(inst),
            catalog_snapshot_id: catalog.snapshot_id.clone(),
            selected_entry,
            envelope: ModuleCommandEnvelope {
                namespace: NAMESPACE.into(),
                name: cmd.into(),
                schema_version: 1,
                schema_hash: SCHEMA_HASH.into(),
                payload: serde_json::to_vec(&payload).unwrap(),
            },
            provider_id: PRESENTER_ID.into(),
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

    fn exec_trusted(
        &mut self,
        sb: &mut WasmExecutor,
        agent: &str,
        inst: &str,
        cmd: &str,
        nonce: &str,
        payload: JsonValue,
    ) -> Result<InstitutionCommandOutcomeV1, WorldError> {
        let call = self.prepare_call(agent, inst, cmd, nonce, payload);
        self.world.execute_trusted_institution_command(call, sb)
    }

    fn exec_committed(
        &mut self,
        sb: &mut WasmExecutor,
        agent: &str,
        inst: &str,
        cmd: &str,
        nonce: &str,
        payload: JsonValue,
    ) -> (
        Box<InstitutionExecutionReceiptV1>,
        Vec<DurableEffectOutboxRecordV1>,
    ) {
        match self
            .exec_trusted(sb, agent, inst, cmd, nonce, payload)
            .unwrap()
        {
            InstitutionCommandOutcomeV1::Committed {
                receipt,
                outbox_records,
            } => (receipt, outbox_records),
            other => panic!("expected Committed, got {other:?}"),
        }
    }

    fn to_governed(
        &self,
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
            "module_id": MODULE_ID,
            "module_version": MODULE_VERSION,
            "instance_id": inst,
            "schema_hash": SCHEMA_HASH,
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

    fn quote_for(
        &self,
        grant: &CapabilityGrantV2,
        owner: &str,
        bytes_hint: u64,
        degraded: Option<&str>,
    ) -> oasis7_agent_api::owner_budget_quote::OwnerBudgetQuoteViewV1 {
        self.world
            .derive_owner_budget_quote(WorldOwnerBudgetQuoteRequestV1 {
                catalog_snapshot_id: "cat-audit-1".into(),
                subject: grant.subject.clone(),
                expected_owner_binding: Some(owner.into()),
                budget_payer: None,
                explicit_resource_payer: Some("carol".into()),
                grant_id: grant.grant_id.clone(),
                module_id: MODULE_ID.into(),
                module_version: MODULE_VERSION.into(),
                instance_id: Some(INST_A.into()),
                namespace: NAMESPACE.into(),
                command: "propose_terms".into(),
                payload_bytes_hint: Some(bytes_hint),
                degraded_detail: degraded.map(String::from),
            })
            .unwrap()
    }

    fn bal(&self, agent_id: &str, kind: ResourceKind) -> i64 {
        self.world.state().agents[agent_id]
            .state
            .resources
            .get(kind)
    }

    fn total_resource(&self, kind: ResourceKind) -> i128 {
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

#[test]
fn sc32_verify_001_four_class_freeze_single_pilot_exclusivity_and_dual_instance_wasm_isolation() {
    let mut h = Sc32TestHarness::bootstrap();
    let mut sb = sc32_wasm_sandbox();

    assert_eq!(
        h.world.sc32_classification_matrix(),
        BTreeMap::from([
            ("alliance".into(), "compatibility_keep".into()),
            ("economic_contract".into(), "compatibility_keep".into()),
            ("governance".into(), "kernel_keep".into()),
            ("war".into(), "defer".into()),
        ])
    );
    for c in [
        Sc32InstitutionClassV1::Governance,
        Sc32InstitutionClassV1::War,
    ] {
        assert_eq!(
            Sc32PilotKindV1::try_from_institution_class(c)
                .unwrap_err()
                .reason_code(),
            REASON_PILOT_EXCLUSIVITY_VIOLATION
        );
    }

    let pre_call = h.prepare_call(
        "alice",
        INST_A,
        "propose_terms",
        "nonce-pre",
        propose_json(INST_A, "deal-1", "bob", "Electricity", 40, "Data", 25),
    );
    let (ev0, root0) = (h.world.journal().events.len(), h.full_root());
    assert_err_has(
        h.world
            .execute_trusted_institution_command(pre_call, &mut sb),
        REASON_PILOT_NOT_ACTIVATED,
    );
    assert_eq!(
        (h.world.journal().events.len(), h.full_root()),
        (ev0, root0)
    );

    let act = h.pilot_cert(Sc32PilotKindV1::EconomicContract);
    h.world.activate_governed_sc32_pilot(act).unwrap();
    let matrix = h.world.sc32_classification_matrix();
    assert_eq!(matrix["economic_contract"], "module_candidate");
    assert_eq!(matrix["alliance"], "compatibility_keep");

    let mut second = h.pilot_cert(Sc32PilotKindV1::Alliance);
    second.activation_epoch = 2;
    assert_err_has(
        h.world.activate_governed_sc32_pilot(second),
        REASON_PILOT_EXCLUSIVITY_VIOLATION,
    );

    let mut cross = h.prepare_call(
        "alice",
        INST_A,
        "propose_terms",
        "nonce-cross",
        propose_json(INST_A, "deal-1", "bob", "Electricity", 40, "Data", 25),
    );
    cross.operation_key.instance_id = INST_B.into();
    assert_err_has(
        h.world.execute_trusted_institution_command(cross, &mut sb),
        REASON_TARGET_INSTANCE_MISMATCH,
    );
    assert_err_has(
        h.exec_trusted(
            &mut sb,
            "alice",
            INST_A,
            "propose_terms",
            "nonce-forged",
            propose_json(INST_B, "deal-1", "bob", "Electricity", 40, "Data", 25),
        ),
        REASON_TARGET_INSTANCE_MISMATCH,
    );

    let mut payload_a = propose_json(INST_A, "deal-1", "bob", "Electricity", 40, "Data", 25);
    payload_a["untrusted_claimed_caller"] = json!("bob");
    let _ = h.exec_committed(
        &mut sb,
        "alice",
        INST_A,
        "propose_terms",
        "nonce-a1",
        payload_a,
    );
    let _ = h.exec_committed(
        &mut sb,
        "bob",
        INST_B,
        "propose_terms",
        "nonce-b1",
        propose_json(INST_B, "deal-1", "alice", "Data", 15, "Electricity", 30),
    );

    assert!(!h.world.state().module_states.contains_key(MODULE_ID));
    assert_ne!(
        h.world.state().module_states.get(INST_A),
        h.world.state().module_states.get(INST_B)
    );
    let sa = h
        .world
        .escrow_hold_record(&EscrowHoldKeyV1::new(INST_A, "deal-1").unwrap())
        .unwrap();
    let sb_rec = h
        .world
        .escrow_hold_record(&EscrowHoldKeyV1::new(INST_B, "deal-1").unwrap())
        .unwrap();
    assert_eq!(
        sa.locked_resources.get(&ResourceKind::Electricity),
        Some(&40)
    );
    assert_eq!(sa.authorized_parties, BTreeSet::from(["alice".into()]));
    assert_eq!(sb_rec.locked_resources.get(&ResourceKind::Data), Some(&15));
    assert_eq!(sb_rec.authorized_parties, BTreeSet::from(["bob".into()]));
}

#[test]
fn sc32_verify_003_zero_debit_free_gate_escrow_conservation_prepare_fault_and_idempotency() {
    let mut h = Sc32TestHarness::bootstrap();
    let mut sb = sc32_wasm_sandbox();
    let act = h.pilot_cert(Sc32PilotKindV1::EconomicContract);
    h.world.activate_governed_sc32_pilot(act).unwrap();

    let (init_elec, init_data) = (
        h.total_resource(ResourceKind::Electricity),
        h.total_resource(ResourceKind::Data),
    );

    let prev = h.prepare_call(
        "alice",
        INST_A,
        "propose_terms",
        "nonce-prev",
        propose_json(INST_A, "deal-p", "bob", "Electricity", 30, "Data", 20),
    );
    let gov_prev = h.to_governed(prev.clone(), 50);
    let r0 = h.full_root();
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
    assert_eq!(h.full_root(), r0);

    h.world.step().unwrap();
    let stale = h.to_governed(
        h.prepare_call(
            "alice",
            INST_A,
            "propose_terms",
            "nonce-stale",
            propose_json(INST_A, "deal-s", "bob", "Electricity", 30, "Data", 20),
        ),
        0,
    );
    let r1 = h.full_root();
    assert_err_has(
        h.world.execute_governed_institution_command(stale, &mut sb),
        "stale",
    );
    assert_eq!(h.full_root(), r1);

    let noop_t = h.prepare_call("alice", INST_A, "inspect_noop", "nonce-nt", json!({}));
    let (r_nt, ev_nt) = (h.full_root(), h.world.journal().events.len());
    assert_eq!(
        h.world
            .execute_trusted_institution_command(noop_t, &mut sb)
            .unwrap(),
        InstitutionCommandOutcomeV1::NoEffect
    );
    assert_eq!(
        (h.full_root(), h.world.journal().events.len()),
        (r_nt, ev_nt)
    );

    let noop_g = h.to_governed(
        h.prepare_call("alice", INST_A, "inspect_noop", "nonce-ng", json!({})),
        100,
    );
    let r_ng = h.full_root();
    assert_eq!(
        h.world
            .execute_governed_institution_command(noop_g, &mut sb)
            .unwrap(),
        InstitutionCommandOutcomeV1::NoEffect
    );
    assert_eq!(h.full_root(), r_ng);

    let mut unbal = propose_json(INST_A, "deal-u", "bob", "Electricity", 40, "Data", 25);
    unbal["inject_unbalanced_delta"] = json!(1);
    let unbal_call = h.prepare_call("alice", INST_A, "propose_terms", "nonce-unbal", unbal);
    let r_unbal = h.full_root();
    assert_err_has(
        h.world
            .execute_trusted_institution_command(unbal_call, &mut sb),
        REASON_ESCROW_CONSERVATION_VIOLATION,
    );
    assert_eq!(h.full_root(), r_unbal);

    assert_err_has(
        h.exec_trusted(
            &mut sb,
            "alice",
            INST_A,
            "propose_terms",
            "nonce-over",
            propose_json(INST_A, "deal-o", "bob", "Electricity", 99_999, "Data", 25),
        ),
        REASON_ESCROW_INSUFFICIENT_BALANCE,
    );

    let valid_propose = h.prepare_call(
        "alice",
        INST_A,
        "propose_terms",
        "nonce-mp",
        propose_json(INST_A, "deal-main", "bob", "Electricity", 60, "Data", 45),
    );
    let r_fault = h.full_root();
    h.world.fail_next_append_after_publication_prepare.set(true);
    assert!(
        h.world
            .execute_trusted_institution_command(valid_propose.clone(), &mut sb)
            .is_err()
    );
    assert_eq!(h.full_root(), r_fault);
    assert!(h.world.escrow_holds().is_empty() && h.world.durable_effect_outbox().is_empty());

    let InstitutionCommandOutcomeV1::Committed {
        receipt: p_rcpt,
        outbox_records,
    } = h
        .world
        .execute_trusted_institution_command(valid_propose, &mut sb)
        .unwrap()
    else {
        panic!("expected Committed propose");
    };
    assert_eq!(outbox_records.len(), 1);
    assert_eq!(
        p_rcpt.post_state_root,
        h.world.current_state_root_hash().unwrap()
    );

    let accept_gov = h.to_governed(
        h.prepare_call(
            "bob",
            INST_A,
            "accept_terms",
            "nonce-ma",
            deal_json(INST_A, "deal-main"),
        ),
        50,
    );
    assert!(matches!(
        h.world
            .execute_governed_institution_command(accept_gov, &mut sb)
            .unwrap(),
        InstitutionCommandOutcomeV1::Committed { .. }
    ));

    let settle_call = h.prepare_call(
        "alice",
        INST_A,
        "settle_escrow",
        "nonce-ms",
        deal_json(INST_A, "deal-main"),
    );
    let InstitutionCommandOutcomeV1::Committed {
        receipt: s_rcpt, ..
    } = h
        .world
        .execute_trusted_institution_command(settle_call.clone(), &mut sb)
        .unwrap()
    else {
        panic!("expected Committed settle");
    };
    assert_eq!(
        (
            h.bal("alice", ResourceKind::Electricity),
            h.bal("alice", ResourceKind::Data),
            h.bal("bob", ResourceKind::Electricity),
            h.bal("bob", ResourceKind::Data),
        ),
        (440, 345, 460, 305)
    );
    assert!(
        h.world
            .escrow_hold_record(&EscrowHoldKeyV1::new(INST_A, "deal-main").unwrap())
            .unwrap()
            .is_drained()
    );
    assert_eq!(
        (
            h.total_resource(ResourceKind::Electricity),
            h.total_resource(ResourceKind::Data)
        ),
        (init_elec, init_data)
    );

    let r_settle = h.full_root();
    let InstitutionCommandOutcomeV1::Idempotent { receipt: idem } = h
        .world
        .execute_trusted_institution_command(settle_call.clone(), &mut sb)
        .unwrap()
    else {
        panic!("expected Idempotent");
    };
    assert_eq!(
        (
            &idem.disposition[..],
            &idem.execution_receipt_id,
            idem.budget_after,
            h.full_root()
        ),
        (
            "idempotent",
            &s_rcpt.execution_receipt_id,
            s_rcpt.budget_after,
            r_settle
        )
    );

    let mut conflict = settle_call;
    conflict.response.envelope.payload = serde_json::to_vec(&deal_json(INST_A, "forged")).unwrap();
    assert_err_has(
        h.world
            .execute_trusted_institution_command(conflict, &mut sb),
        REASON_IDEMPOTENCY_CONFLICT,
    );

    let _ = h.exec_committed(
        &mut sb,
        "alice",
        INST_A,
        "propose_terms",
        "nonce-do",
        propose_json(INST_A, "deal-drain", "bob", "Electricity", 25, "Data", 10),
    );
    h.world
        .update_governed_sc32_pilot_freeze(true, Some("drill-freeze".into()))
        .unwrap();
    assert_err_has(
        h.exec_trusted(
            &mut sb,
            "alice",
            INST_A,
            "propose_terms",
            "nonce-fz",
            propose_json(INST_A, "deal-blocked", "bob", "Electricity", 10, "Data", 10),
        ),
        REASON_PILOT_ADMISSION_FROZEN,
    );
    let _ = h.exec_committed(
        &mut sb,
        "alice",
        INST_A,
        "cancel_or_expire",
        "nonce-dr",
        deal_json(INST_A, "deal-drain"),
    );
    assert!(
        h.world
            .escrow_hold_record(&EscrowHoldKeyV1::new(INST_A, "deal-drain").unwrap())
            .unwrap()
            .is_drained()
    );
    // Follow-up command on `INST_A` supplying forged payload `instance_id: INST_B` traps inside
    // guest `bound_instance_id` check and fails closed with `target_instance_mismatch`:
    assert_err_has(
        h.exec_trusted(
            &mut sb,
            "bob",
            INST_A,
            "accept_terms",
            "nonce-forged-followup",
            deal_json(INST_B, "deal-drain"),
        ),
        REASON_TARGET_INSTANCE_MISMATCH,
    );
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "institution_migration_v1_report_tests.rs"]
mod institution_migration_v1_report_tests;
