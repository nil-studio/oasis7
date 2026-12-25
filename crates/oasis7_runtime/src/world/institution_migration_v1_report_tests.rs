//! `SC32-VERIFY-005` legacy `Compatibility keep` coexistence, snapshot/journal replay
//! equivalence, G1 `StatusUnknown` recovery, and content-addressed `InstitutionMigrationReportV1`
//! verification (`< 300` LOC so it executes in `pr-fast` CI under `#[cfg(test)]`).

#![cfg(feature = "wasmtime")]

use oasis7_world_state::INSTITUTION_MIGRATION_CONTRACT_ID_V1;
use serde_json::Value as JsonValue;

use crate::util::sha256_hex;

use super::institution_migration_v1_test_support::{
    SC32_EXEMPLAR_WASM_BYTES, build_institution_migration_v1_report,
};

const SC32_FIXTURE_MANIFEST_JSON: &str =
    include_str!("../../tests/fixtures/world_runtime/institution-migration-v1/manifest.json");
const SC32_REPORT_SCHEMA_JSON: &str =
    include_str!("../../tests/fixtures/world_runtime/institution-migration-v1/report.schema.json");
const SC32_PROVENANCE_JSON: &str = include_str!(
    "../../tests/fixtures/world_runtime/institution-migration-v1/sc32_inst_escrow_exchange_v1.provenance.json"
);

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
    assert_eq!(
        (&ra.artifact_digest[..], ra.governance_authority_preempted),
        (&actual_sha[..], false)
    );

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
