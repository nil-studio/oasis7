//! Literal-key/source-Serde oracle. It never calls the agent visitor, schema
//! enum, semantic encoder, ledger encoder or member writer under test.
use super::*;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_literal_oracle_harness.rs"]
mod oracle_harness;
use oracle_harness::{OracleCase, Rows, fields, put, verify_oracle_cases};
use serde_json::Value;

pub(super) fn literal_key(
    name: &str,
    ns: StateNamespaceV1,
    kind: u8,
    token: Option<&[u8]>,
) -> Vec<u8> {
    oracle_harness::literal_key(name, ns, kind, token)
}

fn payload(kind: &str, value: Option<&Value>) -> (u8, Vec<u8>) {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return (1, vec![]);
    };
    match kind {
        "u" => (2, value.as_u64().unwrap().to_be_bytes().to_vec()),
        "t" => (5, value.as_str().unwrap().as_bytes().to_vec()),
        "b" => (4, vec![u8::from(value.as_bool().unwrap())]),
        _ => panic!("oracle profile"),
    }
}

fn original_rows(name: &str, ns: StateNamespaceV1, value: &Value) -> Rows {
    let mut rows = Rows::new();
    put(&mut rows, name, ns, vec![0], (1, vec![]));
    let table: &[(&str, &str)] = match name {
        "agent_intent_ledger" => &[
            ("schema_version", "u"),
            ("agent_id", "t"),
            ("intent_id", "t"),
            ("kind", "t"),
            ("summary", "t"),
            ("target_id", "t"),
            ("effect_intent_id", "t"),
            ("intent_tick", "u"),
            ("world_id", "t"),
            ("reorg_epoch", "u"),
            ("authority_scope", "t"),
            ("status", "t"),
            ("source", "t"),
            ("logical_time", "u"),
            ("event_seq", "u"),
            ("updated_at", "u"),
            ("receipt_ref", "t"),
            ("reason_code", "t"),
            ("reason_summary", "t"),
            ("replaced_by", "t"),
            ("actor_id", "t"),
            ("request_digest", "t"),
        ],
        "agent_location_authorities" => &[
            ("agent_id", "t"),
            ("location_id", "t"),
            ("active", "b"),
            ("authority_revision", "u"),
            ("effective_at", "u"),
        ],
        "location_anchors" => &[
            ("location_id", "t"),
            ("active", "b"),
            ("authority_revision", "u"),
            ("effective_at", "u"),
        ],
        _ => panic!("original family"),
    };
    fields(&mut rows, name, ns, "record", Some(value), table, payload);
    rows
}

pub(super) fn assert_complete_original_rows(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    roots: &RootSetV1,
    class: MemoryClass,
    original: &WorldState,
) {
    // This explicit fixed caller admission precedes the independent source JSON
    // and finite expected-map allocations; the cold read pool is unchanged.
    let _oracle = memory.reserve(512 << 10, class).unwrap();
    let cases = [
        (
            "agent_intent_ledger",
            "oasis7.agent.intent-ledger.v1",
            StateNamespaceV1::Authorization,
            " outer intent ",
            serde_json::to_value(&original.agent_intent_ledger[" outer intent "]).unwrap(),
        ),
        (
            "agent_location_authorities",
            "oasis7.agent.location.v1",
            StateNamespaceV1::Business,
            " outer agent ",
            serde_json::to_value(&original.agent_location_authorities[" outer agent "]).unwrap(),
        ),
        (
            "location_anchors",
            "oasis7.location.anchor.v1",
            StateNamespaceV1::Business,
            "",
            serde_json::to_value(&original.location_anchors[""]).unwrap(),
        ),
    ]
    .into_iter()
    .map(|(name, schema_label, ns, id, value)| OracleCase {
        name,
        schema_label,
        ns,
        id,
        expected: original_rows(name, ns, &value),
    })
    .collect();
    verify_oracle_cases(
        store,
        memory,
        roots,
        class,
        physical_scope(),
        logical(),
        cases,
    );
}

#[test]
fn literal_original_keys_profiles_and_payloads_cover_every_agent_column() {
    literal_original_keys_profiles_and_payloads_cover_every_agent_column_case(PageCompression::Raw);
}
#[cfg(feature = "test_tier_full")]
#[test]
fn literal_original_keys_profiles_and_payloads_cover_every_agent_column_zstd() {
    literal_original_keys_profiles_and_payloads_cover_every_agent_column_case(
        PageCompression::Zstd,
    );
}
fn literal_original_keys_profiles_and_payloads_cover_every_agent_column_case(
    compression: PageCompression,
) {
    {
        let directory = Directory::new();
        let path = directory.0.join("oracle");
        let roots = {
            let memory = MemoryBudget::new(128 << 20, 16 << 20).unwrap();
            let store = IncrementalPageStore::create(&path, memory.clone(), compression).unwrap();
            seed(&store, &memory, &source())
        };
        let memory = MemoryBudget::new(8 << 20, 4 << 20).unwrap();
        let store =
            IncrementalPageStore::open(&path, memory.clone(), compression, MemoryClass::Recovery)
                .unwrap();
        assert_complete_original_rows(&store, &memory, &roots, MemoryClass::Recovery, &source());
    }
}

#[test]
fn every_original_option_preserves_none_and_some_empty_or_zero_wire() {
    for some in [false, true] {
        let directory = Directory::new();
        let path = directory.0.join("all-options");
        let producer = MemoryBudget::new(128 << 20, 16 << 20).unwrap();
        let _fixture = producer.reserve(2 << 20, MemoryClass::Ordinary).unwrap();
        let mut original = source();
        let mut json =
            serde_json::to_value(&original.agent_intent_ledger[" outer intent "]).unwrap();
        for name in [
            "target_id",
            "effect_intent_id",
            "world_id",
            "authority_scope",
            "receipt_ref",
            "reason_code",
            "reason_summary",
            "replaced_by",
        ] {
            json[name] = if some {
                Value::String(String::new())
            } else {
                Value::Null
            };
        }
        for name in ["intent_tick", "reorg_epoch"] {
            json[name] = if some { Value::from(0u64) } else { Value::Null };
        }
        original.agent_intent_ledger.insert(
            " outer intent ".into(),
            serde_json::from_value(json).unwrap(),
        );
        let roots = {
            let store = IncrementalPageStore::create(&path, producer.clone(), PageCompression::Raw)
                .unwrap();
            seed(&store, &producer, &original)
        };
        let memory = MemoryBudget::new(8 << 20, 4 << 20).unwrap();
        let store = IncrementalPageStore::open(
            &path,
            memory.clone(),
            PageCompression::Raw,
            MemoryClass::Recovery,
        )
        .unwrap();
        assert_complete_original_rows(&store, &memory, &roots, MemoryClass::Recovery, &original);
    }
}
