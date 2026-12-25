use super::Action;
use super::action_serialize_call_trace_test_support::record_public_serde_calls;
use serde_json::Value;
use sha2::{Digest, Sha256};

const LEGACY_MANIFEST: &[u8] = include_bytes!(
    "test_data/action_serde_legacy_v1/action-legacy-derived-oracle-v1.manifest.json"
);
const ALL_VARIANTS_JSON: &[u8] =
    include_bytes!("test_data/action_serde_legacy_v1/action-all-variants-v1.json");
const ALL_VARIANTS_CBOR: &[u8] =
    include_bytes!("test_data/action_serde_legacy_v1/action-all-variants-v1.cbor");
const ALL_VARIANTS_PACKED_CBOR: &[u8] =
    include_bytes!("test_data/action_serde_legacy_v1/action-all-variants-v1.packed.cbor");
const ALL_VARIANTS_TRACE: &[u8] =
    include_bytes!("test_data/action_serde_legacy_v1/action-all-variants-v1.trace.json");
const OPTIONAL_PRESENT_JSON: &[u8] =
    include_bytes!("test_data/action_serde_legacy_v1/action-optional-present-v1.json");
const OPTIONAL_PRESENT_CBOR: &[u8] =
    include_bytes!("test_data/action_serde_legacy_v1/action-optional-present-v1.cbor");
const OPTIONAL_PRESENT_PACKED_CBOR: &[u8] =
    include_bytes!("test_data/action_serde_legacy_v1/action-optional-present-v1.packed.cbor");
const OPTIONAL_PRESENT_TRACE: &[u8] =
    include_bytes!("test_data/action_serde_legacy_v1/action-optional-present-v1.trace.json");
const LEGACY_ACTION_SOURCE_COMMIT: &str = "163fffef9102121b04f0016652d14b05a15c79ec";
const LEGACY_ACTION_SOURCE_SHA256: &str =
    "6b34890c7ea73ba8ce7d9b5ad4fb0ace017b8532db9572a3ad390b207b70af40";

struct FixtureSet {
    name: &'static str,
    manifest_key: &'static str,
    trace_manifest_key: &'static str,
    json: &'static [u8],
    cbor: &'static [u8],
    packed_cbor: &'static [u8],
    trace: &'static [u8],
    expected_actions: usize,
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn assert_manifest_digest(entry: &Value, expected_file: &str, bytes: &[u8]) {
    assert_eq!(
        entry["file"], expected_file,
        "fixture path in provenance manifest"
    );
    assert_eq!(
        entry["byte_len"].as_u64(),
        Some(bytes.len() as u64),
        "fixture byte length: {expected_file}"
    );
    assert_eq!(
        entry["sha256"].as_str(),
        Some(sha256_hex(bytes).as_str()),
        "fixture SHA-256: {expected_file}"
    );
}

fn assert_fixture_set(manifest: &Value, fixture: FixtureSet) {
    let json_field = "json";
    let cbor_field = "ordinary_cbor";
    let packed_field = "packed_cbor";
    assert_manifest_digest(
        &manifest["fixtures"][fixture.manifest_key][json_field],
        match fixture.manifest_key {
            "all_variants" => "action-all-variants-v1.json",
            _ => "action-optional-present-v1.json",
        },
        fixture.json,
    );
    assert_manifest_digest(
        &manifest["fixtures"][fixture.manifest_key][cbor_field],
        match fixture.manifest_key {
            "all_variants" => "action-all-variants-v1.cbor",
            _ => "action-optional-present-v1.cbor",
        },
        fixture.cbor,
    );
    assert_manifest_digest(
        &manifest["fixtures"][fixture.manifest_key][packed_field],
        match fixture.manifest_key {
            "all_variants" => "action-all-variants-v1.packed.cbor",
            _ => "action-optional-present-v1.packed.cbor",
        },
        fixture.packed_cbor,
    );
    assert_manifest_digest(
        &manifest["fixtures"][fixture.trace_manifest_key],
        match fixture.trace_manifest_key {
            "all_variants_public_serde_trace" => "action-all-variants-v1.trace.json",
            _ => "action-optional-present-v1.trace.json",
        },
        fixture.trace,
    );

    let actions: Vec<Action> = serde_json::from_slice(fixture.json).unwrap_or_else(|error| {
        panic!(
            "{} legacy JSON fixture must deserialize: {error}",
            fixture.name
        )
    });
    assert_eq!(
        actions.len(),
        fixture.expected_actions,
        "{} action count",
        fixture.name
    );

    assert_eq!(
        serde_json::to_vec(&actions).expect("Action JSON serialization succeeds"),
        fixture.json,
        "{} legacy JSON bytes",
        fixture.name
    );
    assert_eq!(
        serde_cbor::to_vec(&actions).expect("Action CBOR serialization succeeds"),
        fixture.cbor,
        "{} legacy ordinary-CBOR bytes",
        fixture.name
    );
    assert_eq!(
        serde_cbor::ser::to_vec_packed(&actions)
            .expect("Action packed-CBOR serialization succeeds"),
        fixture.packed_cbor,
        "{} legacy packed-CBOR bytes",
        fixture.name
    );

    let traces = actions
        .iter()
        .map(record_public_serde_calls)
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_else(|error| panic!("{} public Serde trace succeeds: {error}", fixture.name));
    let actual_trace =
        serde_json::to_vec_pretty(&traces).expect("trace JSON serialization succeeds");
    assert_eq!(
        actual_trace, fixture.trace,
        "{} legacy public Serde trace",
        fixture.name
    );
}

#[test]
fn action_serialize_remains_compatible_with_legacy_derive_fixtures() {
    let manifest: Value = serde_json::from_slice(LEGACY_MANIFEST)
        .expect("legacy Action fixture provenance manifest is valid JSON");
    assert_eq!(manifest["baseline"], "old_derived_serialize");
    assert_eq!(manifest["source"]["commit"], LEGACY_ACTION_SOURCE_COMMIT);
    assert_eq!(manifest["source"]["sha256"], LEGACY_ACTION_SOURCE_SHA256);
    assert_eq!(manifest["action_count"], 90);

    assert_fixture_set(
        &manifest,
        FixtureSet {
            name: "all 90 Action variants",
            manifest_key: "all_variants",
            trace_manifest_key: "all_variants_public_serde_trace",
            json: ALL_VARIANTS_JSON,
            cbor: ALL_VARIANTS_CBOR,
            packed_cbor: ALL_VARIANTS_PACKED_CBOR,
            trace: ALL_VARIANTS_TRACE,
            expected_actions: 90,
        },
    );
    assert_fixture_set(
        &manifest,
        FixtureSet {
            name: "four optional-present Action cases",
            manifest_key: "optional_present",
            trace_manifest_key: "optional_present_public_serde_trace",
            json: OPTIONAL_PRESENT_JSON,
            cbor: OPTIONAL_PRESENT_CBOR,
            packed_cbor: OPTIONAL_PRESENT_PACKED_CBOR,
            trace: OPTIONAL_PRESENT_TRACE,
            expected_actions: 4,
        },
    );
}

const ROTATION_ORACLE_V2: &[u8] = include_bytes!("test_data/action_serde_v2_rotation.json");
const ROTATION_ORACLE_SHA256: &str =
    "a6589b664cbd983a2e84bd10dad08665285687af4eac52fc67bba7eb3f3814b5";

#[test]
fn independent_rotation_abi_completes_the_92_top_level_oracle() {
    use crate::world_action::{BootstrapFinalityKeyRotationRoleV1, FinalityKeyRotationRoleV1};

    assert_eq!(sha256_hex(ROTATION_ORACLE_V2), ROTATION_ORACLE_SHA256);
    let oracle: Value = serde_json::from_slice(ROTATION_ORACLE_V2).unwrap();
    assert_eq!(oracle["format"], "action-rotation-abi-oracle-v2");
    let samples = oracle["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 2);

    let legacy: Vec<Action> = serde_json::from_slice(ALL_VARIANTS_JSON).unwrap();
    let mut tags = std::collections::BTreeSet::new();
    for action in &legacy {
        let json = serde_json::to_value(action).unwrap();
        assert!(tags.insert(json["type"].as_str().unwrap().to_owned()));
    }
    assert_eq!(tags.len(), 90);
    for (offset, sample) in samples.iter().enumerate() {
        let json = sample["wire_json"].as_str().unwrap();
        let action: Action = serde_json::from_str(json).unwrap();
        let tag = sample["tag"].as_str().unwrap();
        assert_eq!(sample["index"].as_u64(), Some(90 + offset as u64));
        assert!(tags.insert(tag.to_owned()));
        assert_eq!(serde_json::to_string(&action).unwrap(), json);
        assert_eq!(serde_json::to_value(&action).unwrap()["type"], tag);
        assert_eq!(
            hex::encode(serde_cbor::to_vec(&action).unwrap()),
            sample["ordinary_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(serde_cbor::ser::to_vec_packed(&action).unwrap()),
            sample["packed_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(oasis7_wasm_abi::encode_canonical_cbor(&action).unwrap()),
            sample["canonical_hex"].as_str().unwrap()
        );
        assert_eq!(
            serde_json::to_value(record_public_serde_calls(&action).unwrap()).unwrap(),
            sample["trace"]
        );

        // Structurally valid vectors with dummy signatures; this fixes the
        // exact preimages, not authorization or cryptographic proof validity.
        let (old, new, governance) = match &action {
            Action::RotateGovernanceValidatorFinalityKeyV1 { body, .. } => (
                body.signing_bytes(FinalityKeyRotationRoleV1::OldKeyAuthorization)
                    .unwrap(),
                body.signing_bytes(FinalityKeyRotationRoleV1::NewKeyPossession)
                    .unwrap(),
                body.authorization.signing_bytes(&action).unwrap(),
            ),
            Action::RotateGovernanceBootstrapFinalityKeyV1 { body, .. } => (
                body.signing_bytes(BootstrapFinalityKeyRotationRoleV1::OldKeyAuthorization)
                    .unwrap(),
                body.signing_bytes(BootstrapFinalityKeyRotationRoleV1::NewKeyPossession)
                    .unwrap(),
                body.authorization.signing_bytes(&action).unwrap(),
            ),
            _ => panic!("unexpected rotation fixture"),
        };
        for (field, bytes) in [
            ("old_preimage_hex", old),
            ("new_preimage_hex", new),
            ("governance_preimage_hex", governance),
        ] {
            assert_eq!(hex::encode(bytes), sample[field].as_str().unwrap());
        }
    }
    assert_eq!(tags.len(), 92);
}

const WORLD_RULE_DIRECT_V2: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/action_serde_v2/world_rule_direct.json"
));
const WORLD_RULE_DIRECT_SHA256: &str =
    "0a8f870860feea1712ad615212921b1696d7c1c194b4b8cf47208594d87421c1";

#[test]
fn independent_world_rule_direct_variants_preserve_recursive_wire() {
    assert_eq!(sha256_hex(WORLD_RULE_DIRECT_V2), WORLD_RULE_DIRECT_SHA256);
    let oracle: Value = serde_json::from_slice(WORLD_RULE_DIRECT_V2).unwrap();
    assert_eq!(oracle["format"], "action-abi-v2-world-rule-direct");
    let samples = oracle["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 22);

    let mut indices = std::collections::BTreeSet::new();
    let mut optional_grants = std::collections::BTreeSet::new();
    for sample in samples {
        let json = sample["wire_json"].as_str().unwrap();
        let action: Action = serde_json::from_str(json).unwrap();
        let value = serde_json::to_value(&action).unwrap();
        let command = &value["data"]["command"];
        assert_eq!(command["kind"], sample["kind"]);
        indices.insert(sample["variant_index"].as_u64().unwrap());
        if command["kind"] == "GrantOrganizationScope" {
            optional_grants.insert(command["data"]["replace_grant_id"].is_null());
            let scopes = command["data"]["scopes"].as_array().unwrap();
            let rights: Vec<_> = scopes
                .iter()
                .map(|scope| scope["right"].as_str().unwrap())
                .collect();
            assert_eq!(
                rights,
                [
                    "preserve",
                    "return_trust",
                    "distribute_residual",
                    "finalize_case",
                    "advance_case"
                ]
            );
        }
        assert_eq!(serde_json::to_string(&action).unwrap(), json);
        assert_eq!(
            hex::encode(serde_cbor::to_vec(&action).unwrap()),
            sample["ordinary_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(serde_cbor::ser::to_vec_packed(&action).unwrap()),
            sample["packed_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(oasis7_wasm_abi::encode_canonical_cbor(&action).unwrap()),
            sample["canonical_hex"].as_str().unwrap()
        );
        assert_eq!(
            serde_json::to_value(record_public_serde_calls(&action).unwrap()).unwrap(),
            sample["trace"]
        );
    }
    assert_eq!(indices, (5..=25).collect());
    assert_eq!(optional_grants, [false, true].into_iter().collect());
}

const WORLD_RULE_DELEGATED_V2: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/action_serde_v2/world_rule_services_organizations.json"
));
const WORLD_RULE_DELEGATED_SHA256: &str =
    "ce159f71bc7128c1310b08ff8ac73d22e5310fc015c205867856324e91169606";

#[test]
fn independent_service_and_organization_command_wire() {
    assert_eq!(
        sha256_hex(WORLD_RULE_DELEGATED_V2),
        WORLD_RULE_DELEGATED_SHA256
    );
    let oracle: Value = serde_json::from_slice(WORLD_RULE_DELEGATED_V2).unwrap();
    assert_eq!(
        oracle["format"],
        "action-abi-v2-world-rule-services-organizations"
    );
    let samples = oracle["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 40);
    let mut coverage = std::collections::BTreeMap::<String, std::collections::BTreeSet<u64>>::new();
    for sample in samples {
        let json = sample["wire_json"].as_str().unwrap();
        let action: Action = serde_json::from_str(json).unwrap();
        let value = serde_json::to_value(&action).unwrap();
        let outer = &value["data"]["command"];
        assert_eq!(outer["kind"], sample["family"]);
        let inner = &outer["data"]["command"];
        assert_eq!(inner["kind"], sample["kind"]);
        coverage
            .entry(sample["family"].as_str().unwrap().to_owned())
            .or_default()
            .insert(sample["variant_index"].as_u64().unwrap());
        assert_eq!(serde_json::to_string(&action).unwrap(), json);
        assert_eq!(
            hex::encode(serde_cbor::to_vec(&action).unwrap()),
            sample["ordinary_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(serde_cbor::ser::to_vec_packed(&action).unwrap()),
            sample["packed_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(oasis7_wasm_abi::encode_canonical_cbor(&action).unwrap()),
            sample["canonical_hex"].as_str().unwrap()
        );
        assert_eq!(
            serde_json::to_value(record_public_serde_calls(&action).unwrap()).unwrap(),
            sample["trace"]
        );
    }
    assert_eq!(coverage.len(), 3);
    assert_eq!(coverage["EmergencySupply"], (0..12).collect());
    assert_eq!(coverage["MinimumService"], [0].into_iter().collect());
    assert_eq!(coverage["OrganizationContinuity"], (0..15).collect());
}

const WORLD_RULE_INDUSTRY_V2: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/action_serde_v2/world_rule_industry_starter.json"
));
const WORLD_RULE_INDUSTRY_SHA256: &str =
    "58bd797289792132f34a8a3167ce2aef75926c3fdc3aa8808198e4cab097a401";

#[test]
fn independent_industry_and_starter_command_wire() {
    assert_eq!(
        sha256_hex(WORLD_RULE_INDUSTRY_V2),
        WORLD_RULE_INDUSTRY_SHA256
    );
    let oracle: Value = serde_json::from_slice(WORLD_RULE_INDUSTRY_V2).unwrap();
    assert_eq!(
        oracle["format"],
        "action-abi-v2-world-rule-industry-starter"
    );
    let samples = oracle["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 20);
    let mut coverage = std::collections::BTreeMap::<String, std::collections::BTreeSet<u64>>::new();
    let mut ledgers = std::collections::BTreeSet::new();
    for sample in samples {
        let json = sample["wire_json"].as_str().unwrap();
        let action: Action = serde_json::from_str(json).unwrap();
        let value = serde_json::to_value(&action).unwrap();
        let outer = &value["data"]["command"];
        assert_eq!(outer["kind"], sample["family"]);
        let inner = &outer["data"]["command"];
        let tag_field = if sample["family"] == "OrdinaryStarter" {
            "kind"
        } else {
            "operation"
        };
        assert_eq!(inner[tag_field], sample["kind"]);
        coverage
            .entry(sample["family"].as_str().unwrap().to_owned())
            .or_default()
            .insert(sample["variant_index"].as_u64().unwrap());
        if inner["operation"] == "import_qualified_lot" {
            ledgers.insert(inner["facts"]["source_ledger"].as_str().unwrap().to_owned());
            for invalid in ["agent:", "site: ", "factory:", "unknown:x"] {
                let mut rejected = value.clone();
                rejected["data"]["command"]["data"]["command"]["facts"]["source_ledger"] =
                    Value::String(invalid.to_owned());
                assert_action_serde_err(
                    serde_json::from_value::<Action>(rejected),
                    "serde_json::from_value::<Action>(rejected)",
                );
            }
        }
        assert_eq!(serde_json::to_string(&action).unwrap(), json);
        assert_eq!(
            hex::encode(serde_cbor::to_vec(&action).unwrap()),
            sample["ordinary_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(serde_cbor::ser::to_vec_packed(&action).unwrap()),
            sample["packed_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(oasis7_wasm_abi::encode_canonical_cbor(&action).unwrap()),
            sample["canonical_hex"].as_str().unwrap()
        );
        assert_eq!(
            serde_json::to_value(record_public_serde_calls(&action).unwrap()).unwrap(),
            sample["trace"]
        );
    }
    assert_eq!(coverage.len(), 3);
    assert_eq!(coverage["IndustrialWork"], (0..5).collect());
    assert_eq!(coverage["RecipeSubstitution"], (0..5).collect());
    assert_eq!(coverage["OrdinaryStarter"], (0..2).collect());
    assert_eq!(
        ledgers,
        ["world", "agent:agent-a", "site:site-1", "factory:factory-1"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    );
}

const MODULE_RESOURCE_ECONOMY_V2: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/action_serde_v2/action_module_resource_economy.json"
));
const MODULE_RESOURCE_ECONOMY_SHA256: &str =
    "2856407ca52ca0429b6a9c03d3097a5f77f6bb06c8bd6aee22bed3de6e85c65a";

#[test]
fn independent_module_resource_economy_nested_wire() {
    assert_eq!(
        sha256_hex(MODULE_RESOURCE_ECONOMY_V2),
        MODULE_RESOURCE_ECONOMY_SHA256
    );
    let oracle: Value = serde_json::from_slice(MODULE_RESOURCE_ECONOMY_V2).unwrap();
    assert_eq!(oracle["format"], "action-abi-v2-module-resource-economy");
    let samples = oracle["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 17);
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    for sample in samples {
        let json = sample["wire_json"].as_str().unwrap();
        let action: Action = serde_json::from_str(json).unwrap();
        let value = serde_json::to_value(&action).unwrap();
        assert_eq!(value["type"], sample["kind"]);
        *counts
            .entry(sample["kind"].as_str().unwrap().to_owned())
            .or_default() += 1;
        assert_eq!(serde_json::to_string(&action).unwrap(), json);
        assert_eq!(
            hex::encode(serde_cbor::to_vec(&action).unwrap()),
            sample["ordinary_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(serde_cbor::ser::to_vec_packed(&action).unwrap()),
            sample["packed_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(oasis7_wasm_abi::encode_canonical_cbor(&action).unwrap()),
            sample["canonical_hex"].as_str().unwrap()
        );
        assert_eq!(
            serde_json::to_value(record_public_serde_calls(&action).unwrap()).unwrap(),
            sample["trace"]
        );
    }
    assert_eq!(counts["InstallModuleToTargetFromArtifact"], 5);
    assert_eq!(counts["TransferResource"], 2);
    assert_eq!(counts["SettleMainTokenFee"], 3);
    assert_eq!(counts["RegisterLogisticsRoute"], 2);
    assert_eq!(counts["OpenEconomicContract"], 2);
    assert_eq!(counts["GovernMaterialProfile"], 3);
    assert_eq!(counts.len(), 6);
}

const ENUM_COVERAGE_V2: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/action_serde_v2/enum_coverage.json"
));

fn visit_wire_path<'a>(
    value: &'a Value,
    path: &[&str],
    observed: &mut std::collections::BTreeSet<&'a str>,
) {
    match path.split_first() {
        None => {
            if let Some(value) = value.as_str() {
                observed.insert(value);
            }
        }
        Some((&"*", tail)) => {
            if let Some(values) = value.as_array() {
                for value in values {
                    visit_wire_path(value, tail, observed);
                }
            }
        }
        Some((key, tail)) => {
            if let Some(child) = value.get(*key) {
                visit_wire_path(child, tail, observed);
            }
        }
    }
}

#[test]
fn independent_corpus_covers_every_declared_action_enum_branch() {
    let manifest: Value = serde_json::from_slice(ENUM_COVERAGE_V2).unwrap();
    let entries = manifest["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 35);
    let mut total = 0;
    let mut actions: Vec<Action> = serde_json::from_slice(ALL_VARIANTS_JSON).unwrap();
    for bytes in [
        ROTATION_ORACLE_V2,
        WORLD_RULE_DIRECT_V2,
        WORLD_RULE_DELEGATED_V2,
        WORLD_RULE_INDUSTRY_V2,
        MODULE_RESOURCE_ECONOMY_V2,
    ] {
        let fixture: Value = serde_json::from_slice(bytes).unwrap();
        for sample in fixture["samples"].as_array().unwrap() {
            actions.push(serde_json::from_str(sample["wire_json"].as_str().unwrap()).unwrap());
        }
    }
    let actual = actions
        .iter()
        .map(|action| serde_json::to_value(action).unwrap())
        .collect::<Vec<_>>();
    let mut types = std::collections::BTreeSet::new();
    for entry in entries {
        let name = entry["type"].as_str().unwrap();
        assert!(types.insert(name), "duplicate coverage type {name}");
        let expected = entry["variants"]
            .as_array()
            .unwrap()
            .iter()
            .map(|variant| variant.as_str().unwrap())
            .collect::<std::collections::BTreeSet<_>>();
        total += expected.len();
        let mut observed = std::collections::BTreeSet::new();
        for selector in entry["paths"].as_array().unwrap() {
            let path = selector["path"].as_str().unwrap();
            let path = path
                .strip_prefix('/')
                .unwrap()
                .split('/')
                .collect::<Vec<_>>();
            let conditions = selector["where"].as_object().unwrap();
            for action in &actual {
                if conditions
                    .iter()
                    .all(|(key, value)| action.pointer(key) == Some(value))
                {
                    visit_wire_path(action, &path, &mut observed);
                }
            }
        }
        assert_eq!(observed, expected, "independent branch coverage: {name}");
    }
    assert_eq!(total, 237);
}

#[test]
fn legacy_action_defaults_and_custom_serde_edges() {
    // These are old wire acceptance contracts, not strict storage admission.
    let route: Action = serde_json::from_str(
        r#"{"type":"RegisterLogisticsRoute","data":{"requester_agent_id":"a","from_ledger":"agent:a","to_ledger":"site:s","kind":"iron","distance_km":1,"priority":"urgent"}}"#,
    )
    .unwrap();
    let route = serde_json::to_value(&route).unwrap();
    assert_eq!(route["data"]["capacity_units"], i64::MAX);
    assert_eq!(route["data"]["tariff_electricity_per_unit"], 0);

    let move_wire = |coordinate: &str| {
        format!(
            r#"{{"type":"MoveAgent","data":{{"agent_id":"a","to":{{"x_cm":{coordinate},"y_cm":-2,"z_cm":3}}}}}}"#
        )
    };
    let integer: Action = serde_json::from_str(&move_wire("1")).unwrap();
    assert_eq!(
        serde_json::from_str::<Action>(&move_wire("1.0")).unwrap(),
        integer
    );
    assert_action_serde_err(
        serde_json::from_str::<Action>(&move_wire("1.5")),
        "serde_json::from_str::<Action>(&move_wire(\"1.5\"))",
    );
    assert_action_serde_err(
        serde_json::from_str::<Action>(&move_wire("1e30")),
        "serde_json::from_str::<Action>(&move_wire(\"1e30\"))",
    );

    let manifest: Value = serde_json::from_slice(MODULE_RESOURCE_ECONOMY_V2).unwrap();
    let first = manifest["samples"][0]["wire_json"].as_str().unwrap();
    let mut value: Value = serde_json::from_str(first).unwrap();
    let module = value["data"]["manifest"].as_object_mut().unwrap();
    module.remove("role");
    module.get_mut("abi_contract").unwrap()["gameplay"]
        .as_object_mut()
        .unwrap()
        .remove("min_players");
    let normalized =
        serde_json::to_value(serde_json::from_value::<Action>(value).unwrap()).unwrap();
    assert_eq!(normalized["data"]["manifest"]["role"], "domain");
    assert_eq!(
        normalized["data"]["manifest"]["abi_contract"]["gameplay"]["min_players"],
        1
    );

    let rotation: Value = serde_json::from_slice(ROTATION_ORACLE_V2).unwrap();
    let wire = rotation["samples"][0]["wire_json"].as_str().unwrap();
    assert!(wire.contains(r#""signatures":{}"#));
    let duplicate = wire.replace(
        r#""signatures":{}"#,
        r#""signatures":{"node":"one","node":"two"}"#,
    );
    assert_action_serde_err(
        serde_json::from_str::<Action>(&duplicate),
        "serde_json::from_str::<Action>(&duplicate)",
    );
    let signatures = (0..33)
        .map(|i| format!(r#""node-{i}":"signature""#))
        .collect::<Vec<_>>()
        .join(",");
    let excessive = wire.replace(
        r#""signatures":{}"#,
        &format!(r#""signatures":{{{signatures}}}"#),
    );
    assert_action_serde_err(
        serde_json::from_str::<Action>(&excessive),
        "serde_json::from_str::<Action>(&excessive)",
    );
}

#[test]
fn legacy_action_cbor_acceptance_is_not_strict_storage_canonicality() {
    // Independent ordinary CBOR for MoveAgent("a", (1, -2, 3)).
    let ordinary = b"\xa2\x64type\x69MoveAgent\x64data\xa2\x68agent_id\x61a\x62to\xa3\x64x_cm\x01\x64y_cm\x21\x64z_cm\x03";
    let expected: Action = serde_json::from_str(
        r#"{"type":"MoveAgent","data":{"agent_id":"a","to":{"x_cm":1,"y_cm":-2,"z_cm":3}}}"#,
    )
    .unwrap();
    assert_eq!(
        serde_cbor::from_slice::<Action>(ordinary).unwrap(),
        expected
    );

    let mut indefinite = ordinary.to_vec();
    indefinite[0] = 0xbf;
    indefinite.push(0xff);
    assert_eq!(
        serde_cbor::from_slice::<Action>(&indefinite).unwrap(),
        expected
    );

    let mut nonminimal = ordinary.to_vec();
    let pos = ordinary.windows(5).position(|w| w == b"\x64x_cm").unwrap() + 5;
    nonminimal.splice(pos..pos + 1, [0x18, 0x01]);
    assert_eq!(
        serde_cbor::from_slice::<Action>(&nonminimal).unwrap(),
        expected
    );

    let mut duplicate = ordinary.to_vec();
    duplicate[0] = 0xa3;
    duplicate.extend_from_slice(b"\x64type\x69MoveAgent");
    assert_action_serde_err(
        serde_cbor::from_slice::<Action>(&duplicate),
        "serde_cbor::from_slice::<Action>(&duplicate)",
    );
    assert_action_serde_err(
        serde_cbor::from_slice::<Action>(&ordinary[..ordinary.len() - 1]),
        "serde_cbor::from_slice::<Action>(&ordinary[..ordinary.len() - 1])",
    );
    let mut trailing = ordinary.to_vec();
    trailing.push(0);
    assert_action_serde_err(
        serde_cbor::from_slice::<Action>(&trailing),
        "serde_cbor::from_slice::<Action>(&trailing)",
    );
}

#[test]
fn generated_action_serialize_matches_all_92_variants_and_traces() {
    struct GeneratedAction<'a>(&'a Action);

    impl serde::Serialize for GeneratedAction<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            super::generated_action_serialize::serialize_action_generated(self.0, serializer)
        }
    }

    let tags = super::generated_action_serialize::ACTION_TAGS;
    assert_eq!(
        tags.len(),
        93,
        "generated ACTION_TAGS must cover all 93 variants"
    );
    for (pos, tag) in tags.iter().enumerate() {
        assert_eq!(tag.index, pos as u32, "stable tag index at position {pos}");
    }

    for (name, json, cbor, packed_cbor, trace) in [
        (
            "all 90 Action variants",
            ALL_VARIANTS_JSON,
            ALL_VARIANTS_CBOR,
            ALL_VARIANTS_PACKED_CBOR,
            ALL_VARIANTS_TRACE,
        ),
        (
            "four optional-present Action cases",
            OPTIONAL_PRESENT_JSON,
            OPTIONAL_PRESENT_CBOR,
            OPTIONAL_PRESENT_PACKED_CBOR,
            OPTIONAL_PRESENT_TRACE,
        ),
    ] {
        let actions: Vec<Action> = serde_json::from_slice(json).unwrap();
        let wrapped: Vec<GeneratedAction<'_>> = actions.iter().map(GeneratedAction).collect();
        assert_eq!(
            serde_json::to_vec(&wrapped).unwrap(),
            json,
            "generated JSON parity: {name}"
        );
        assert_eq!(
            serde_cbor::to_vec(&wrapped).unwrap(),
            cbor,
            "generated ordinary-CBOR parity: {name}"
        );
        assert_eq!(
            serde_cbor::ser::to_vec_packed(&wrapped).unwrap(),
            packed_cbor,
            "generated packed-CBOR parity: {name}"
        );
        let traces = wrapped
            .iter()
            .map(record_public_serde_calls)
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            serde_json::to_vec_pretty(&traces).unwrap(),
            trace,
            "generated public Serde trace parity: {name}"
        );
    }

    let oracle: Value = serde_json::from_slice(ROTATION_ORACLE_V2).unwrap();
    for sample in oracle["samples"].as_array().unwrap() {
        let json = sample["wire_json"].as_str().unwrap();
        let action: Action = serde_json::from_str(json).unwrap();
        let wrapped = GeneratedAction(&action);
        assert_eq!(serde_json::to_string(&wrapped).unwrap(), json);
        assert_eq!(
            hex::encode(serde_cbor::to_vec(&wrapped).unwrap()),
            sample["ordinary_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(serde_cbor::ser::to_vec_packed(&wrapped).unwrap()),
            sample["packed_hex"].as_str().unwrap()
        );
        assert_eq!(
            hex::encode(oasis7_wasm_abi::encode_canonical_cbor(&wrapped).unwrap()),
            sample["canonical_hex"].as_str().unwrap()
        );
        assert_eq!(
            serde_json::to_value(record_public_serde_calls(&wrapped).unwrap()).unwrap(),
            sample["trace"]
        );
    }
}

fn assert_action_serde_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected action wire compatibility rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
