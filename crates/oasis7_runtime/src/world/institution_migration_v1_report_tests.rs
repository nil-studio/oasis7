//! `SC32-VERIFY-005` legacy `Compatibility keep` coexistence, snapshot/journal replay
//! equivalence, G1 `StatusUnknown` authoritative recovery, and deterministic content-addressed
//! `InstitutionMigrationReportV1` bundle verification (`DES-WR-SC32-V1` §10.1, §11; `AC-43` /
//! `PRD-WORLD_RUNTIME-045`).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use oasis7_agent_api::owner_budget_quote::BudgetAffordabilityV1;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_world_state::{
    Action, DurableEffectDispatchStateV1, DurableEffectExternalAckReceiptV1,
    EconomicContractFulfillmentKind, EconomicContractStatus, INSTITUTION_MIGRATION_CONTRACT_ID_V1,
    InstitutionMigrationReportV1, Journal, REASON_EFFECT_ID_CONFLICT, Sc32PilotKindV1, Snapshot,
    canonical_payload_blake3_hex,
};
use serde::Serialize;
use serde_json::Value as JsonValue;

use crate::tests::capability_grant_v2::WORLD_ID;
use crate::util::{sha256_hex, to_canonical_cbor};
use crate::world::World;
use crate::world::durable_effect_outbox::DurableOutboxGenerationRecoveryOutcomeV1;
use crate::world::institution_exemplar::InstitutionCommandOutcomeV1;
use crate::world::persistence::AuthoritativeRecoveryCommitStatus;

use super::{
    INST_A, INST_B, SC32_EXEMPLAR_WASM_BYTES, Sc32TestHarness, assert_err_has, deal_json,
    propose_json, sc32_wasm_sandbox,
};

const SC32_FIXTURE_MANIFEST_JSON: &str =
    include_str!("../../tests/fixtures/world_runtime/institution-migration-v1/manifest.json");
const SC32_REPORT_SCHEMA_JSON: &str =
    include_str!("../../tests/fixtures/world_runtime/institution-migration-v1/report.schema.json");
const SC32_PROVENANCE_JSON: &str = include_str!(
    "../../tests/fixtures/world_runtime/institution-migration-v1/sc32_inst_escrow_exchange_v1.provenance.json"
);

struct TempDirGuard(PathBuf);
impl TempDirGuard {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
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

fn cbor_blake3<T: Serialize>(v: &T) -> String {
    blake3::hash(&to_canonical_cbor(v).unwrap())
        .to_hex()
        .to_string()
}

fn build_institution_migration_v1_report() -> InstitutionMigrationReportV1 {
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
    let q_ins = h.quote_for(&ag, "owner-alice", 16 * 1024 * 1024, None);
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
    for (idx, (agent, inst, cmd, nonce, payload)) in [
        (
            "alice",
            INST_A,
            "propose_terms",
            "mig-a-p",
            propose_json(INST_A, "deal-mig-1", "bob", "Electricity", 50, "Data", 35),
        ),
        (
            "bob",
            INST_B,
            "propose_terms",
            "mig-b-p",
            propose_json(INST_B, "deal-mig-1", "alice", "Data", 20, "Electricity", 15),
        ),
        (
            "bob",
            INST_A,
            "accept_terms",
            "mig-a-a",
            deal_json(INST_A, "deal-mig-1"),
        ),
        (
            "alice",
            INST_A,
            "settle_escrow",
            "mig-a-s",
            deal_json(INST_A, "deal-mig-1"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let call = h.prepare_call(agent, inst, cmd, nonce, payload);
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
    assert_eq!((p1.dispatched_keys.len(), p1.acked_keys.len()), (4, 3));
    assert_eq!((p2.dispatched_keys.len(), p2.acked_keys.len()), (1, 1));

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
        World::from_snapshot(final_snap, Journal::new()).unwrap(),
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

#[test]
fn sc32_verify_005_legacy_compatibility_coexistence_replay_equivalence_and_migration_report_v1() {
    let fixture_manifest: JsonValue = serde_json::from_str(SC32_FIXTURE_MANIFEST_JSON).unwrap();
    let provenance: JsonValue = serde_json::from_str(SC32_PROVENANCE_JSON).unwrap();
    let report_schema: JsonValue = serde_json::from_str(SC32_REPORT_SCHEMA_JSON).unwrap();

    assert_eq!(
        fixture_manifest["contract_id"].as_str(),
        Some(INSTITUTION_MIGRATION_CONTRACT_ID_V1)
    );
    assert_eq!(
        fixture_manifest["governance_pilot_authority_preempted"].as_bool(),
        Some(false)
    );
    let actual_sha = sha256_hex(SC32_EXEMPLAR_WASM_BYTES);
    assert_eq!(
        fixture_manifest["reference_exemplar"]["artifact_sha256"].as_str(),
        Some(actual_sha.as_str())
    );
    assert_eq!(
        provenance["artifacts"]["sc32_inst_escrow_exchange_v1.bin"]["sha256"].as_str(),
        Some(actual_sha.as_str())
    );

    let (ra, rb) = (
        build_institution_migration_v1_report(),
        build_institution_migration_v1_report(),
    );
    assert_eq!(ra, rb);
    ra.validate().unwrap();
    assert_eq!(ra.artifact_digest, actual_sha);
    assert!(!ra.governance_authority_preempted);

    let report_val = serde_json::to_value(&ra).unwrap();
    let reqs = report_schema["required"].as_array().unwrap();
    let obj = report_val.as_object().unwrap();
    assert_eq!(obj.len(), reqs.len());
    for req in reqs {
        assert!(obj.contains_key(req.as_str().unwrap()));
    }
    println!(
        "INSTITUTION_MIGRATION_V1_REPORT_JSON={}",
        serde_json::to_string(&ra).unwrap()
    );
}
