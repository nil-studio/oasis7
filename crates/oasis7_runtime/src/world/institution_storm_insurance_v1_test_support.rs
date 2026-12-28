//! Shared Wasmtime test harness for `SC-32` Peacetime Co-op Institution #1
//! (**Storm Insurance Pool**, `inst.storm_insurance_pool.v1`; `DES-WR-SC32-V1` §10.3).

#![cfg(feature = "wasmtime")]

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_geometry::ChunkCoord;
use oasis7_agent_api::{
    ContinuousAgentTurnContextV1, Digest32, GoalSnapshotV1, MemoryContextSnapshotV1,
};
use oasis7_wasm_abi::{
    AgentCommandResponse, CapabilityAudience, CapabilityCatalogSnapshot, CapabilityGrantV2,
    CapabilityPresenter, ModuleAbiContract, ModuleCommandDeclaration, ModuleCommandEnvelope,
    ModuleKind, ModuleLimits, ModuleManifest, ModuleRole, ModuleSchemaDeclarations,
};
use oasis7_wasm_executor::WasmExecutor;
use oasis7_world_state::spatial_beacon_conflict::{
    CrisisInstanceV2, CrisisRuleModifier, EscrowBeaconSide, EscrowBeaconStatus,
    EscrowSettlementCurrency, M4_SPATIAL_BEACON_STATE_KEY, SiteBeaconFulfilledReceiptV1,
    SpatialBeaconRegistryV1, SpatialCrisisAnchor,
};
use oasis7_world_state::{
    Action, CapabilityBudgetAccount, CapabilityInvocationContext, CommandOperationKeyV1,
    DurableEffectOutboxRecordV1, GovernedSc32PilotActivationV1, InstitutionExecutionReceiptV1,
    Manifest, MaterialLedgerId, ModuleActivation, ModuleChangeSet, PolicySet, ProposalDecision,
    Sc32PilotKindV1, WorldError,
};
use serde_json::{Value as JsonValue, json};

use crate::domains::institutions::storm_receipt_verifier::{
    EFFECT_KIND_STORM_RECEIPT_VERIFY_V1, REASON_STORM_RECEIPT_INVALID,
};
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

const STORM_POOL_WASM_BYTES: &[u8] = include_bytes!(
    "../../tests/fixtures/world_runtime/institution-migration-v1/sc32_inst_storm_insurance_pool_v1.bin"
);
const STORM_POOL_PROVENANCE_JSON: &str = include_str!(
    "../../tests/fixtures/world_runtime/institution-migration-v1/sc32_inst_storm_insurance_pool_v1.provenance.json"
);
const STORM_MODULE_ID: &str = "module.sc32.inst_storm_insurance_pool";
const STORM_MODULE_VERSION: &str = "1.0.0";
const STORM_NAMESPACE: &str = "inst.storm_insurance_pool.v1";
pub(super) const STORM_INST_A: &str = "inst-storm-a";
pub(super) const STORM_INST_B: &str = "inst-storm-b";
pub(super) const STORM_CRISIS_ID: &str = "storm-alpha";
pub(super) const STORM_SITE_ALPHA: &str = "site-alpha";
const STORM_SCHEMA_HASH: &str = "8d4e9f2a1c3b5d7e9f0a2b4c6d8e0f1a3b5c7d9e1f2a4b6c8d0e2f4a6b8c0d1e";
const FINALITY_EPOCH: u64 = 4;
const STORM_COMMANDS: [&str; 5] = [
    "open_pool",
    "contribute_reserve",
    "claim_verified_storm_loss",
    "close_and_refund",
    "inspect_noop",
];

pub(super) type CommittedStormCall = (
    Box<InstitutionExecutionReceiptV1>,
    Vec<DurableEffectOutboxRecordV1>,
);
type StormGrantMap = BTreeMap<(String, String, String), CapabilityGrantV2>;

pub(super) fn assert_storm_err_has<T: std::fmt::Debug>(res: Result<T, WorldError>, needle: &str) {
    let err = res.unwrap_err();
    assert!(
        format!("{err:?}").contains(needle),
        "expected `{needle}` in `{err:?}`"
    );
}

pub(super) fn decode_outbox_json(record: &DurableEffectOutboxRecordV1) -> JsonValue {
    serde_cbor::from_slice(&record.canonical_payload).expect("decode outbox canonical CBOR JSON")
}

pub(super) fn assert_storm_pool_provenance_and_caps(manifest: &ModuleManifest) {
    let prov: JsonValue = serde_json::from_str(STORM_POOL_PROVENANCE_JSON).unwrap();
    let actual_sha = sha256_hex(STORM_POOL_WASM_BYTES);
    let art = &prov["artifacts"]["sc32_inst_storm_insurance_pool_v1.bin"];
    assert_eq!(art["module_id"].as_str(), Some(STORM_MODULE_ID));
    assert_eq!(art["namespace"].as_str(), Some(STORM_NAMESPACE));
    assert_eq!(art["sha256"].as_str(), Some(actual_sha.as_str()));
    assert_eq!(
        art["byte_length"].as_u64(),
        Some(STORM_POOL_WASM_BYTES.len() as u64)
    );
    assert_eq!(
        prov["governance_pilot_authority_preempted"].as_bool(),
        Some(false)
    );
    assert_eq!(
        manifest.required_caps,
        vec![
            "escrow.hold.v1".to_string(),
            EFFECT_KIND_STORM_RECEIPT_VERIFY_V1.to_string(),
            "outbox.notice.v1".to_string(),
        ]
    );
}

pub(super) fn assert_storm_pool_free_gate_and_receipt_guards(
    h: &mut StormPoolHarness,
    sb: &mut WasmExecutor,
    open_payload: &JsonValue,
) {
    let prev = h.prepare_call(
        ("alice", STORM_INST_A),
        ("open_pool", "s-prev"),
        open_payload.clone(),
    );
    let gov_prev = StormPoolHarness::to_governed(prev.clone(), 100);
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
        ("alice", STORM_INST_A),
        ("inspect_noop", "s-noop"),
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

pub(super) fn assert_restricted_fund_and_unbalanced_escrow_guards(
    h: &mut StormPoolHarness,
    sb: &mut WasmExecutor,
    pool_id: &str,
) {
    use oasis7_world_state::{
        REASON_ESCROW_CONSERVATION_VIOLATION, REASON_ESCROW_INSUFFICIENT_BALANCE,
    };

    // Restricted startup funds (dave has 50_000 restricted_starter_claim_balance, 0 Electricity)
    // are structurally excluded from escrow holds.
    let dave_call = h.prepare_call(
        ("dave", STORM_INST_A),
        ("contribute_reserve", "s-dave-restricted"),
        contribute_json(STORM_INST_A, pool_id, 100),
    );
    let r_dave = h.full_root();
    assert_storm_err_has(
        h.world.execute_trusted_institution_command(dave_call, sb),
        REASON_ESCROW_INSUFFICIENT_BALANCE,
    );
    assert_eq!(h.full_root(), r_dave);
    assert_eq!(
        h.world.main_token_restricted_starter_claim_balance("dave"),
        50_000
    );

    // Faulty guest emitting non-conserving escrow credit is rejected fail-closed by Tier-2.
    let mut unbal = contribute_json(STORM_INST_A, pool_id, 100);
    unbal["inject_unbalanced_delta"] = json!(1);
    assert_storm_err_has(
        h.exec_trusted(
            sb,
            ("alice", STORM_INST_A),
            ("contribute_reserve", "s-unbal"),
            unbal,
        ),
        REASON_ESCROW_CONSERVATION_VIOLATION,
    );
}

pub(super) fn assert_storm_receipt_negative_guards(
    h: &mut StormPoolHarness,
    sb: &mut WasmExecutor,
    pool_id: &str,
) {
    // 1. Out-of-window receipt (fulfilled_at_tick == 25, outside [5, 25))
    let out_call = h.prepare_call(
        ("alice", STORM_INST_A),
        ("claim_verified_storm_loss", "neg-out-window"),
        claim_loss_json(
            STORM_INST_A,
            pool_id,
            "req-alice-out",
            "site-beacon-fulfilled:req-alice-out",
            100,
        ),
    );
    let r0 = h.full_root();
    assert_storm_err_has(
        h.world.execute_trusted_institution_command(out_call, sb),
        REASON_STORM_RECEIPT_INVALID,
    );
    assert_eq!(h.full_root(), r0);

    // 2. Forged receipt_id mismatch
    assert_storm_err_has(
        h.exec_trusted(
            sb,
            ("alice", STORM_INST_A),
            ("claim_verified_storm_loss", "neg-forged"),
            claim_loss_json(
                STORM_INST_A,
                pool_id,
                "req-alice-1",
                "site-beacon-fulfilled:forged",
                100,
            ),
        ),
        REASON_STORM_RECEIPT_INVALID,
    );

    // 3. Site mismatch (receipt on site-beta vs pool insured_site_id site-alpha)
    assert_storm_err_has(
        h.exec_trusted(
            sb,
            ("alice", STORM_INST_A),
            ("claim_verified_storm_loss", "neg-site"),
            claim_loss_json(
                STORM_INST_A,
                pool_id,
                "req-alice-wrong-site",
                "site-beacon-fulfilled:req-alice-wrong-site",
                100,
            ),
        ),
        REASON_STORM_RECEIPT_INVALID,
    );

    // 4. Inflated claim (> authoritative total_payment_settled = 500)
    assert_storm_err_has(
        h.exec_trusted(
            sb,
            ("alice", STORM_INST_A),
            ("claim_verified_storm_loss", "neg-inflated"),
            claim_loss_json(
                STORM_INST_A,
                pool_id,
                "req-alice-1",
                "site-beacon-fulfilled:req-alice-1",
                501,
            ),
        ),
        REASON_STORM_RECEIPT_INVALID,
    );

    // 5. Wrong party (bob is neither taker alice nor maker owner_a)
    assert_storm_err_has(
        h.exec_trusted(
            sb,
            ("bob", STORM_INST_A),
            ("claim_verified_storm_loss", "neg-wrong-party"),
            claim_loss_json(
                STORM_INST_A,
                pool_id,
                "req-alice-1",
                "site-beacon-fulfilled:req-alice-1",
                100,
            ),
        ),
        REASON_STORM_RECEIPT_INVALID,
    );
}

pub(super) fn setup_three_storm_pools_before_settlement(
    h: &mut StormPoolHarness,
    sb: &mut WasmExecutor,
) {
    // Pool 1 (over-subscribed prime pool): reserve = 101, total_claimed = 300.
    let _ = h.exec_committed(
        sb,
        ("alice", STORM_INST_A),
        ("open_pool", "ov-open"),
        open_pool_json(
            STORM_INST_A,
            "pool-over",
            Some(STORM_SITE_ALPHA),
            "Electricity",
            20,
        ),
    );
    for (who, amt, n) in [
        ("alice", 34, "ov-c1"),
        ("bob", 34, "ov-c2"),
        ("carol", 33, "ov-c3"),
    ] {
        let _ = h.exec_committed(
            sb,
            (who, STORM_INST_A),
            ("contribute_reserve", n),
            contribute_json(STORM_INST_A, "pool-over", amt),
        );
    }

    // Pool 2 (under-subscribed with prime unused reserve): reserve = 300, claim = 199, unused = 101.
    let _ = h.exec_committed(
        sb,
        ("alice", STORM_INST_A),
        ("open_pool", "un-open"),
        open_pool_json(
            STORM_INST_A,
            "pool-under",
            Some(STORM_SITE_ALPHA),
            "Electricity",
            20,
        ),
    );
    for (who, n) in [("alice", "un-c1"), ("bob", "un-c2"), ("carol", "un-c3")] {
        let _ = h.exec_committed(
            sb,
            (who, STORM_INST_A),
            ("contribute_reserve", n),
            contribute_json(STORM_INST_A, "pool-under", 100),
        );
    }

    // Pool 3 (zero-claim Data pool on STORM_INST_B, closed via admission_frozen emergency_drain).
    let _ = h.exec_committed(
        sb,
        ("alice", STORM_INST_B),
        ("open_pool", "fr-open"),
        open_pool_json(
            STORM_INST_B,
            "pool-frozen",
            Some(STORM_SITE_ALPHA),
            "Data",
            50,
        ),
    );
    for (who, amt, n) in [("alice", 250, "fr-c1"), ("bob", 150, "fr-c2")] {
        let _ = h.exec_committed(
            sb,
            (who, STORM_INST_B),
            ("contribute_reserve", n),
            contribute_json(STORM_INST_B, "pool-frozen", amt),
        );
    }

    // Advance world time to tick 16 so every authoritative beacon receipt (fulfilled at ticks
    // 10, 12, 14, 16) is already in the past before claiming within claim_deadline_tick = 20.
    while h.world.state().time < 16 {
        h.world.step().unwrap();
    }

    for (who, req, n) in [
        ("alice", "req-alice-1", "ov-cl1"),
        ("bob", "req-bob-1", "ov-cl2"),
        ("carol", "req-carol-1", "ov-cl3"),
    ] {
        let _ = h.exec_committed(
            sb,
            (who, STORM_INST_A),
            ("claim_verified_storm_loss", n),
            claim_loss_json(
                STORM_INST_A,
                "pool-over",
                req,
                &format!("site-beacon-fulfilled:{req}"),
                100,
            ),
        );
    }

    let _ = h.exec_committed(
        sb,
        ("alice", STORM_INST_A),
        ("claim_verified_storm_loss", "un-cl1"),
        claim_loss_json(
            STORM_INST_A,
            "pool-under",
            "req-alice-2",
            "site-beacon-fulfilled:req-alice-2",
            199,
        ),
    );
}

pub(super) fn open_pool_json(
    inst: &str,
    pool_id: &str,
    insured_site_id: Option<&str>,
    resource_kind: &str,
    claim_deadline_tick: u64,
) -> JsonValue {
    let mut obj = json!({
        "instance_id": inst,
        "pool_id": pool_id,
        "crisis_id": STORM_CRISIS_ID,
        "resource_kind": resource_kind,
        "claim_deadline_tick": claim_deadline_tick,
    });
    if let Some(site_id) = insured_site_id {
        obj["insured_site_id"] = json!(site_id);
    }
    obj
}

pub(super) fn contribute_json(inst: &str, pool_id: &str, amount: i64) -> JsonValue {
    json!({
        "instance_id": inst,
        "pool_id": pool_id,
        "amount": amount,
    })
}

pub(super) fn claim_loss_json(
    inst: &str,
    pool_id: &str,
    receipt_request_id: &str,
    receipt_id: &str,
    claimed_loss_amount: i64,
) -> JsonValue {
    json!({
        "instance_id": inst,
        "pool_id": pool_id,
        "receipt_request_id": receipt_request_id,
        "receipt_id": receipt_id,
        "claimed_loss_amount": claimed_loss_amount,
    })
}

pub(super) fn close_pool_json(inst: &str, pool_id: &str, emergency_drain: bool) -> JsonValue {
    json!({
        "instance_id": inst,
        "pool_id": pool_id,
        "emergency_drain": emergency_drain,
    })
}

pub(super) fn storm_wasm_sandbox() -> WasmExecutor {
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

fn sign_storm_grant(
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
            "module_id": STORM_MODULE_ID,
            "module_version": STORM_MODULE_VERSION,
            "namespace": STORM_NAMESPACE,
            "object_kind": object_kind,
            "object_name": object_name,
            "operation": operation,
            "max_payload_bytes": max_bytes,
            "policy_class": "governed-institution"
        },
        "expires_at_tick": 500,
        "grant_nonce": format!("storm-{object_kind}-{agent_id}-{instance_id}-{object_name}")
    })))
}

fn storm_pool_manifest() -> ModuleManifest {
    let wasm_hash = sha256_hex(STORM_POOL_WASM_BYTES);
    ModuleManifest {
        module_id: STORM_MODULE_ID.into(),
        name: "SC-32 Peacetime Co-op Storm Insurance Pool".into(),
        version: STORM_MODULE_VERSION.into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Domain,
        wasm_hash: wasm_hash.clone(),
        interface_version: "wasm-1".into(),
        exports: ["alloc", "reduce", "call", "memory"]
            .map(String::from)
            .to_vec(),
        subscriptions: Vec::new(),
        required_caps: vec![
            "escrow.hold.v1".into(),
            EFFECT_KIND_STORM_RECEIPT_VERIFY_V1.into(),
            "outbox.notice.v1".into(),
        ],
        abi_contract: ModuleAbiContract {
            abi_version: Some(1),
            input_schema: Some("cbor".into()),
            output_schema: Some("cbor".into()),
            cap_slots: BTreeMap::from([
                ("escrow_hold_slot".into(), "escrow.hold.v1".into()),
                (
                    "storm_receipt_verify_slot".into(),
                    EFFECT_KIND_STORM_RECEIPT_VERIFY_V1.into(),
                ),
                ("outbox_notice_slot".into(), "outbox.notice.v1".into()),
            ]),
            declarations: ModuleSchemaDeclarations {
                commands: STORM_COMMANDS
                    .iter()
                    .map(|cmd| ModuleCommandDeclaration {
                        namespace: STORM_NAMESPACE.into(),
                        name: (*cmd).into(),
                        schema_version: 1,
                        schema_hash: STORM_SCHEMA_HASH.into(),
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

fn make_beacon_receipt(
    request_id: &str,
    site_id: &str,
    taker_agent_id: &str,
    total_payment_settled: i64,
    fulfilled_at_tick: u64,
) -> SiteBeaconFulfilledReceiptV1 {
    SiteBeaconFulfilledReceiptV1 {
        receipt_id: format!("site-beacon-fulfilled:{request_id}"),
        request_id: request_id.into(),
        beacon_id: format!("beacon-{request_id}"),
        site_id: site_id.into(),
        location_id: format!("loc-{site_id}"),
        maker_owner_id: "owner_a".into(),
        taker_agent_id: taker_agent_id.into(),
        taker_material_ledger: MaterialLedgerId::agent(taker_agent_id),
        side: EscrowBeaconSide::SellMaterial,
        material_kind: "iron_ingot".into(),
        filled_qty: 10,
        settlement_currency: EscrowSettlementCurrency::Electricity,
        unit_price_electricity_or_oc: 25,
        total_payment_settled,
        previous_revision: 1,
        new_revision: 2,
        remaining_qty_after: 0,
        locked_escrow_balance_after: 0,
        slot_status_after: EscrowBeaconStatus::Closed,
        conflict_exposure_enrolled: false,
        fulfilled_at_tick,
    }
}

fn install_authoritative_storm_and_receipts(world: &mut World) {
    let mut registry = SpatialBeaconRegistryV1::default();
    let crisis = CrisisInstanceV2::new_checked(
        STORM_CRISIS_ID,
        "radiation_storm",
        2,
        SpatialCrisisAnchor::Chunk(ChunkCoord { x: 1, y: 0, z: 0 }),
        5,
        5,
        10,
        25,
        CrisisRuleModifier::identity(),
        12,
    )
    .unwrap();
    registry
        .spatial_crises_v2
        .insert(crisis.crisis_id.clone(), crisis);
    for (req, site, taker, payment, tick) in [
        ("req-alice-1", STORM_SITE_ALPHA, "alice", 500, 10),
        ("req-bob-1", STORM_SITE_ALPHA, "bob", 500, 12),
        ("req-carol-1", STORM_SITE_ALPHA, "carol", 500, 14),
        ("req-alice-2", STORM_SITE_ALPHA, "alice", 200, 16),
        ("req-alice-out", STORM_SITE_ALPHA, "alice", 300, 25),
        ("req-alice-wrong-site", "site-beta", "alice", 300, 11),
    ] {
        let rcpt = make_beacon_receipt(req, site, taker, payment, tick);
        registry
            .fulfill_receipts_by_request
            .insert(rcpt.request_id.clone(), rcpt);
    }
    world.state.module_states.insert(
        M4_SPATIAL_BEACON_STATE_KEY.to_string(),
        registry.encode_bytes(),
    );
}

pub(super) struct StormPoolHarness {
    pub(super) world: World,
    pub(super) manifest: ModuleManifest,
    governance_proposal_id: u64,
    command_grants: StormGrantMap,
}

impl StormPoolHarness {
    pub(super) fn bootstrap() -> Self {
        let mut world = World::new();
        world.set_policy(PolicySet::allow_all());
        for cap in [
            "escrow.hold.v1",
            EFFECT_KIND_STORM_RECEIPT_VERIFY_V1,
            "outbox.notice.v1",
        ] {
            world.add_capability(crate::CapabilityGrant::allow_all(cap));
        }
        for (id, elec, data) in [
            ("alice", 10_000, 10_000),
            ("bob", 10_000, 10_000),
            ("carol", 10_000, 10_000),
            ("dave", 0, 0),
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
        world
            .state
            .main_token_balances
            .entry("dave".into())
            .or_default()
            .restricted_starter_claim_balance = 50_000;
        install_authoritative_storm_and_receipts(&mut world);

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

        let manifest = storm_pool_manifest();
        world
            .register_module_artifact(manifest.wasm_hash.clone(), STORM_POOL_WASM_BYTES)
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

        for (inst, owner) in [(STORM_INST_A, "owner_a"), (STORM_INST_B, "owner_b")] {
            world.state.module_instances.insert(
                inst.into(),
                ModuleInstanceState {
                    instance_id: inst.into(),
                    module_id: STORM_MODULE_ID.into(),
                    module_version: STORM_MODULE_VERSION.into(),
                    wasm_hash: manifest.wasm_hash.clone(),
                    owner_agent_id: owner.into(),
                    install_target: Default::default(),
                    active: true,
                    installed_at: world.state().time,
                },
            );
        }

        let mut command_grants = BTreeMap::new();
        for agent_id in ["alice", "bob", "carol", "dave"] {
            for inst in [STORM_INST_A, STORM_INST_B] {
                for eff in [
                    "escrow.hold.v1",
                    EFFECT_KIND_STORM_RECEIPT_VERIFY_V1,
                    "outbox.notice.v1",
                ] {
                    world
                        .register_capability_grant_v2(sign_storm_grant(
                            (agent_id, inst),
                            ("effect", eff, "invoke"),
                            8192,
                        ))
                        .unwrap();
                }
                for cmd in STORM_COMMANDS {
                    let g = sign_storm_grant((agent_id, inst), ("command", cmd, "execute"), 4096);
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
            module_id: STORM_MODULE_ID.into(),
            module_version: STORM_MODULE_VERSION.into(),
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
            .find(|e| e.module_id == STORM_MODULE_ID && e.command == cmd)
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
                namespace: STORM_NAMESPACE.into(),
                name: cmd.into(),
                schema_version: 1,
                schema_hash: STORM_SCHEMA_HASH.into(),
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
    ) -> CommittedStormCall {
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
            "module_id": STORM_MODULE_ID,
            "module_version": STORM_MODULE_VERSION,
            "instance_id": inst,
            "schema_hash": STORM_SCHEMA_HASH,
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
