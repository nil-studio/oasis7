//! Shared Wasmtime test harness and `CapabilityGrantV2` bootstrap helpers for `SC-32`
//! open-institution vertical exemplar verification (`DES-WR-SC32-V1` §11).

#![cfg(feature = "wasmtime")]

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::owner_budget_quote::OwnerBudgetQuoteViewV1;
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
use crate::world::institution_exemplar::{
    GovernedInstitutionCommandInputV1, InstitutionCommandOutcomeV1,
    TrustedInstitutionCommandInputV1,
};
use crate::world::{World, WorldOwnerBudgetQuoteRequestV1};

pub(super) const SC32_EXEMPLAR_WASM_BYTES: &[u8] = include_bytes!(
    "../../tests/fixtures/world_runtime/institution-migration-v1/sc32_inst_escrow_exchange_v1.bin"
);
pub(super) const FINALITY_EPOCH: u64 = 4;
pub(super) const MODULE_ID: &str = "module.sc32.inst_escrow_exchange";
pub(super) const MODULE_VERSION: &str = "1.0.0";
pub(super) const NAMESPACE: &str = "inst.escrow_exchange";
pub(super) const INST_A: &str = "inst-escrow-a";
pub(super) const INST_B: &str = "inst-escrow-b";
pub(super) const SCHEMA_HASH: &str =
    "8b4c9e2f1d7a6c5b4e3f2a10987654321fedcba9876543210abcdef123456789";
const COMMAND_NAMES: [&str; 5] = [
    "propose_terms",
    "accept_terms",
    "settle_escrow",
    "cancel_or_expire",
    "inspect_noop",
];

pub(super) type CommittedInstitutionCall = (
    Box<InstitutionExecutionReceiptV1>,
    Vec<DurableEffectOutboxRecordV1>,
);
type CommandGrantMap = BTreeMap<(String, String, String), CapabilityGrantV2>;

pub(super) fn assert_err_has<T: std::fmt::Debug>(res: Result<T, WorldError>, needle: &str) {
    let err = res.unwrap_err();
    assert!(
        format!("{err:?}").contains(needle),
        "expected `{needle}` in `{err:?}`"
    );
}

pub(super) fn propose_json(
    (inst, deal, cp): (&str, &str, &str),
    (offer_kind, offer_amount): (&str, i64),
    (request_kind, request_amount): (&str, i64),
) -> JsonValue {
    json!({
        "instance_id": inst,
        "deal_id": deal,
        "counterparty": cp,
        "offer_kind": offer_kind,
        "offer_amount": offer_amount,
        "request_kind": request_kind,
        "request_amount": request_amount,
        "expires_at_tick": 90,
    })
}

pub(super) fn deal_json(inst: &str, deal: &str) -> JsonValue {
    json!({ "instance_id": inst, "deal_id": deal })
}

pub(super) fn sc32_wasm_sandbox() -> WasmExecutor {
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
            input_schema: Some("cbor".into()),
            output_schema: Some("cbor".into()),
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

pub(super) struct Sc32TestHarness {
    pub(super) world: World,
    pub(super) manifest: ModuleManifest,
    pub(super) governance_proposal_id: u64,
    pub(super) command_grants: CommandGrantMap,
}

impl Sc32TestHarness {
    pub(super) fn bootstrap() -> Self {
        let mut world = World::new();
        world.set_policy(PolicySet::allow_all());
        for cap in ["escrow.hold.v1", "outbox.notice.v1"] {
            world.add_capability(crate::CapabilityGrant::allow_all(cap));
        }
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
                            (agent_id, inst),
                            ("effect", eff, "invoke"),
                            4096,
                        ))
                        .unwrap();
                }
                for cmd in COMMAND_NAMES {
                    let g = sign_inst_grant((agent_id, inst), ("command", cmd, "execute"), 2048);
                    world.register_capability_grant_v2(g.clone()).unwrap();
                    world
                        .install_capability_budget_account(CapabilityBudgetAccount {
                            subject: g.subject.clone(),
                            grant_id: g.grant_id.clone(),
                            remaining_units: 512,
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
            .find(|e| e.module_id == MODULE_ID && e.command == cmd)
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
                namespace: NAMESPACE.into(),
                name: cmd.into(),
                schema_version: 1,
                schema_hash: SCHEMA_HASH.into(),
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
    ) -> CommittedInstitutionCall {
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

    pub(super) fn quote_for(
        &self,
        grant: &CapabilityGrantV2,
        owner: &str,
        bytes_hint: usize,
        degraded: Option<&str>,
    ) -> OwnerBudgetQuoteViewV1 {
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

struct TempDirGuard(std::path::PathBuf);
impl TempDirGuard {
    fn new(label: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p =
            std::env::temp_dir().join(format!("o7-p3-4-{label}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn cbor_blake3<T: serde::Serialize>(v: &T) -> String {
    blake3::hash(&crate::util::to_canonical_cbor(v).unwrap())
        .to_hex()
        .to_string()
}

pub(super) fn assert_free_gate_and_fault_aborts(h: &mut Sc32TestHarness, sb: &mut WasmExecutor) {
    use oasis7_world_state::{
        REASON_ESCROW_CONSERVATION_VIOLATION, REASON_ESCROW_INSUFFICIENT_BALANCE,
    };

    let p_prev = propose_json((INST_A, "deal-p", "bob"), ("Electricity", 30), ("Data", 20));
    let prev = h.prepare_call(
        ("alice", INST_A),
        ("propose_terms", "n-prev"),
        p_prev.clone(),
    );
    let gov_prev = Sc32TestHarness::to_governed(prev.clone(), 50);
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
    let stale = Sc32TestHarness::to_governed(
        h.prepare_call(("alice", INST_A), ("propose_terms", "n-stale"), p_prev),
        0,
    );
    let r1 = h.full_root();
    assert_err_has(
        h.world.execute_governed_institution_command(stale, sb),
        "stale",
    );
    assert_eq!(h.full_root(), r1);

    let noop_t = h.prepare_call(("alice", INST_A), ("inspect_noop", "n-nt"), json!({}));
    let (r_nt, ev_nt) = (h.full_root(), h.world.journal().events.len());
    assert_eq!(
        h.world
            .execute_trusted_institution_command(noop_t, sb)
            .unwrap(),
        InstitutionCommandOutcomeV1::NoEffect
    );
    assert_eq!(
        (h.full_root(), h.world.journal().events.len()),
        (r_nt, ev_nt)
    );

    let noop_g = Sc32TestHarness::to_governed(
        h.prepare_call(("alice", INST_A), ("inspect_noop", "n-ng"), json!({})),
        100,
    );
    let r_ng = h.full_root();
    assert_eq!(
        h.world
            .execute_governed_institution_command(noop_g, sb)
            .unwrap(),
        InstitutionCommandOutcomeV1::NoEffect
    );
    assert_eq!(h.full_root(), r_ng);

    let mut unbal = propose_json((INST_A, "deal-u", "bob"), ("Electricity", 40), ("Data", 25));
    unbal["inject_unbalanced_delta"] = json!(1);
    let unbal_call = h.prepare_call(("alice", INST_A), ("propose_terms", "n-unbal"), unbal);
    let r_unbal = h.full_root();
    assert_err_has(
        h.world.execute_trusted_institution_command(unbal_call, sb),
        REASON_ESCROW_CONSERVATION_VIOLATION,
    );
    assert_eq!(h.full_root(), r_unbal);

    let p_over = propose_json(
        (INST_A, "deal-o", "bob"),
        ("Electricity", 99_999),
        ("Data", 25),
    );
    assert_err_has(
        h.exec_trusted(sb, ("alice", INST_A), ("propose_terms", "n-over"), p_over),
        REASON_ESCROW_INSUFFICIENT_BALANCE,
    );

    let p_main = propose_json(
        (INST_A, "deal-main", "bob"),
        ("Electricity", 60),
        ("Data", 45),
    );
    let valid_propose = h.prepare_call(("alice", INST_A), ("propose_terms", "n-mp"), p_main);
    let r_fault = h.full_root();
    h.world
        .fail_next_append_after_publication_prepare_for_test();
    assert!(
        h.world
            .execute_trusted_institution_command(valid_propose, sb)
            .is_err()
    );
    assert_eq!(h.full_root(), r_fault);
    assert!(h.world.escrow_holds().is_empty() && h.world.durable_effect_outbox().is_empty());
}

pub(super) fn build_institution_migration_v1_report()
-> oasis7_world_state::InstitutionMigrationReportV1 {
    use crate::world::durable_effect_outbox::DurableOutboxGenerationRecoveryOutcomeV1;
    use crate::world::persistence::AuthoritativeRecoveryCommitStatus;
    use oasis7_agent_api::owner_budget_quote::BudgetAffordabilityV1;
    use oasis7_world_state::{
        DurableEffectDispatchStateV1, DurableEffectExternalAckReceiptV1,
        EconomicContractFulfillmentKind, EconomicContractStatus,
        INSTITUTION_MIGRATION_CONTRACT_ID_V1, InstitutionMigrationReportV1,
        REASON_EFFECT_ID_CONFLICT, Snapshot, canonical_payload_blake3_hex,
    };

    let mut h = Sc32TestHarness::bootstrap();
    let mut sb = sc32_wasm_sandbox();

    for action in [
        Action::OpenEconomicContract {
            creator_agent_id: "alice".into(),
            contract_id: "legacy-contract-pre-h-act".into(),
            counterparty_agent_id: "bob".into(),
            fulfillment_kind: EconomicContractFulfillmentKind::AtomicExchange,
            settlement_kind: ResourceKind::Electricity,
            settlement_amount: 20,
            reputation_stake: 4,
            expires_at: 80,
            description: "legacy pre-activation contract".into(),
        },
        Action::AcceptEconomicContract {
            accepter_agent_id: "bob".into(),
            contract_id: "legacy-contract-pre-h-act".into(),
        },
        Action::FormAlliance {
            proposer_agent_id: "alice".into(),
            alliance_id: "legacy-alliance-pre-h-act".into(),
            members: vec!["alice".into(), "bob".into()],
            charter: "unchosen peer remains compatibility_keep".into(),
        },
    ] {
        h.world.submit_action(action);
        h.world.step().unwrap();
    }
    let pre_h_act_snapshot = h.world.snapshot();

    let act = h.pilot_cert(Sc32PilotKindV1::EconomicContract);
    let (manifest_digest, artifact_digest) = (act.manifest_hash.clone(), act.artifact_hash.clone());
    h.world.activate_governed_sc32_pilot(act).unwrap();

    let ag = h.command_grants[&("alice".into(), INST_A.into(), "propose_terms".into())].clone();
    let q_aff = h.quote_for(&ag, "owner-alice", 256, None);
    let q_deg = h.quote_for(&ag, "owner-alice", 256, Some("local_telemetry_lag"));
    let q_unk = h.quote_for(&ag, "owner-drifted", 256, None);
    let mut broke_h = Sc32TestHarness {
        world: h.world.clone(),
        manifest: h.manifest.clone(),
        governance_proposal_id: h.governance_proposal_id,
        command_grants: h.command_grants.clone(),
    };
    broke_h
        .world
        .install_capability_budget_account(CapabilityBudgetAccount {
            subject: ag.subject.clone(),
            grant_id: ag.grant_id.clone(),
            remaining_units: 0,
            reserved_units: 0,
            spent_units: 0,
        })
        .unwrap();
    let q_ins = broke_h.quote_for(&ag, "owner-alice", 256, None);
    assert_eq!(
        (
            q_aff.affordability,
            q_deg.affordability,
            q_unk.affordability,
            q_ins.affordability
        ),
        (
            BudgetAffordabilityV1::Affordable,
            BudgetAffordabilityV1::Degraded,
            BudgetAffordabilityV1::Unknown,
            BudgetAffordabilityV1::Insufficient,
        )
    );
    let budget_audit_digest = cbor_blake3(&(
        q_aff.affordability,
        q_deg.affordability,
        q_unk.affordability,
        q_ins.affordability,
        &q_aff.owner_binding,
        &q_aff.resource_payer,
    ));

    let (init_elec, init_data) = (
        h.total_resource(ResourceKind::Electricity),
        h.total_resource(ResourceKind::Data),
    );
    let mut input_envelopes = Vec::new();
    let mut execution_receipt_digests = Vec::new();
    let mut mid_snap: Option<Snapshot> = None;
    let mut first_receipt_id = String::new();
    let p_mig_a = propose_json(
        (INST_A, "deal-mig-1", "bob"),
        ("Electricity", 50),
        ("Data", 35),
    );
    let p_mig_b = propose_json(
        (INST_B, "deal-mig-1", "alice"),
        ("Data", 20),
        ("Electricity", 15),
    );
    for (idx, (target, op, payload)) in [
        (("alice", INST_A), ("propose_terms", "mig-a-p"), p_mig_a),
        (("bob", INST_B), ("propose_terms", "mig-b-p"), p_mig_b),
        (
            ("bob", INST_A),
            ("accept_terms", "mig-a-a"),
            deal_json(INST_A, "deal-mig-1"),
        ),
        (
            ("alice", INST_A),
            ("settle_escrow", "mig-a-s"),
            deal_json(INST_A, "deal-mig-1"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let call = h.prepare_call(target, op, payload);
        input_envelopes.push((
            call.operation_key.to_framed_string(),
            call.response.envelope.clone(),
        ));
        let InstitutionCommandOutcomeV1::Committed { receipt, .. } = h
            .world
            .execute_trusted_institution_command(call, &mut sb)
            .unwrap()
        else {
            panic!("expected Committed");
        };
        if idx == 0 {
            first_receipt_id = receipt.execution_receipt_id.clone();
        }
        execution_receipt_digests.push(receipt.canonical_digest_hex().unwrap());
        if idx == 1 {
            mid_snap = Some(h.world.snapshot());
        }
    }

    h.world.submit_action(Action::SettleEconomicContract {
        operator_agent_id: "alice".into(),
        contract_id: "legacy-contract-pre-h-act".into(),
        success: true,
        notes: "legacy compatibility drain".into(),
    });
    h.world.step().unwrap();
    assert_eq!(
        h.world.state().economic_contracts["legacy-contract-pre-h-act"].status,
        EconomicContractStatus::Settled
    );
    assert!(
        h.world
            .state()
            .alliances
            .contains_key("legacy-alliance-pre-h-act")
    );
    assert_eq!(
        (
            h.total_resource(ResourceKind::Electricity),
            h.total_resource(ResourceKind::Data)
        ),
        (init_elec, init_data)
    );

    let mut attempts = 0u64;
    let p1 = h
        .world
        .dispatch_pending_durable_outbox_records(|rec| {
            attempts += 1;
            Ok((attempts > 1).then(|| DurableEffectExternalAckReceiptV1 {
                ack_id: format!("ack-{}", rec.effect_id),
                acked_at_tick: 12,
                downstream_digest: "9".repeat(64),
            }))
        })
        .unwrap();
    let p2 = h
        .world
        .dispatch_pending_durable_outbox_records(|rec| {
            Ok(Some(DurableEffectExternalAckReceiptV1 {
                ack_id: format!("ack-retry-{}", rec.effect_id),
                acked_at_tick: 13,
                downstream_digest: "8".repeat(64),
            }))
        })
        .unwrap();
    assert_eq!(
        (
            p1.dispatched_keys.len(),
            p1.acked_keys.len(),
            p2.dispatched_keys.len(),
            p2.acked_keys.len()
        ),
        (4, 3, 1, 1)
    );

    let sample = h
        .world
        .durable_effect_outbox()
        .values()
        .next()
        .cloned()
        .unwrap();
    let mut probe = h.world.clone();
    let mut tampered = sample.clone();
    tampered.canonical_payload = b"{\"tampered\":true}".to_vec();
    tampered.canonical_payload_hash = canonical_payload_blake3_hex(&tampered.canonical_payload);
    assert_err_has(
        probe.submit_durable_effect_outbox_batch(std::slice::from_ref(&tampered)),
        REASON_EFFECT_ID_CONFLICT,
    );
    assert_eq!(
        probe
            .durable_effect_outbox_record(&sample.key())
            .unwrap()
            .dispatch_state,
        DurableEffectDispatchStateV1::ConflictFrozen
    );

    let g1_dir = TempDirGuard::new("sc32-mig-g1");
    let mut persisted = h.world.clone();
    assert!(matches!(
        persisted
            .commit_durable_outbox_generation(&g1_dir.0, b"sc32-mig-gen-1")
            .unwrap(),
        AuthoritativeRecoveryCommitStatus::Committed(_)
    ));
    let mut fenced = World::new();
    fenced.fence_on_generation_status_unknown("pointer switch timeout");
    assert!(fenced.is_status_unknown_fenced());
    assert!(matches!(
        fenced
            .reconcile_durable_outbox_after_status_unknown(&g1_dir.0, WORLD_ID, &first_receipt_id)
            .unwrap(),
        DurableOutboxGenerationRecoveryOutcomeV1::RestoredCommitted { .. }
    ));
    assert!(!fenced.is_status_unknown_fenced());

    let live_root = h.full_root();
    let final_snap = Snapshot::from_json(&h.world.snapshot().to_json().unwrap()).unwrap();
    for restored in [
        World::from_snapshot(final_snap, h.world.journal().clone()).unwrap(),
        World::from_snapshot(mid_snap.unwrap(), h.world.journal().clone()).unwrap(),
        World::from_snapshot(pre_h_act_snapshot, h.world.journal().clone()).unwrap(),
        fenced,
    ] {
        assert_eq!(
            restored.institution_full_state_root_hex().unwrap(),
            live_root
        );
    }

    let mut report = InstitutionMigrationReportV1 {
        contract_id: INSTITUTION_MIGRATION_CONTRACT_ID_V1.into(),
        pilot_kind: Sc32PilotKindV1::EconomicContract,
        governance_authority_preempted: false,
        classification_matrix: h.world.sc32_classification_matrix(),
        manifest_digest,
        artifact_digest,
        input_root: cbor_blake3(&input_envelopes),
        execution_receipt_digests,
        dual_instance_isolation_digest: cbor_blake3(&(
            h.world.state().module_states.get(INST_A),
            h.world.state().module_states.get(INST_B),
            h.world.escrow_holds(),
        )),
        budget_audit_digest,
        escrow_conservation_digest: cbor_blake3(&(
            init_elec.to_string(),
            init_data.to_string(),
            h.world.escrow_holds(),
        )),
        outbox_recovery_digest: cbor_blake3(&(
            h.world.durable_effect_outbox(),
            p1.acked_keys.len() as u64,
            p2.acked_keys.len() as u64,
        )),
        snapshot_replay_root: live_root,
        legacy_conformance_digest: cbor_blake3(&(
            h.world
                .state()
                .economic_contracts
                .get("legacy-contract-pre-h-act"),
            h.world.state().alliances.get("legacy-alliance-pre-h-act"),
        )),
        report_bundle_digest: String::new(),
    };
    report.finalize_bundle_digest().unwrap();
    report
}
