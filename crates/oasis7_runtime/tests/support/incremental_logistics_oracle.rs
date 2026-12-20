//! Literal-key/source-Serde oracle. It never calls the logistics visitor, schema
//! enum, semantic encoder, ledger encoder or member writer under test.
use super::*;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_literal_oracle_harness.rs"]
mod oracle_harness;
use oracle_harness::{OracleCase, Rows, fields, pair, put, text, verify_oracle_cases};
use serde_json::Value;

fn unsigned(n: u64) -> Vec<u8> {
    let mut b = vec![2];
    b.extend_from_slice(&n.to_be_bytes());
    b
}

pub(super) fn literal_key(
    name: &str,
    ns: StateNamespaceV1,
    kind: u8,
    token: Option<&[u8]>,
) -> Vec<u8> {
    oracle_harness::literal_key(name, ns, kind, token)
}

fn collection(name: &str) -> Vec<u8> {
    pair(&pair(&[0], &text("record")), &text(name))
}

fn payload(kind: &str, value: Option<&Value>) -> (u8, Vec<u8>) {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return (1, vec![]);
    };
    match kind {
        "u" => (2, value.as_u64().unwrap().to_be_bytes().to_vec()),
        "i" => (3, value.as_i64().unwrap().to_be_bytes().to_vec()),
        "t" => (5, value.as_str().unwrap().as_bytes().to_vec()),
        "p" => (
            2,
            match value.as_str().unwrap() {
                "standard" => 0u64,
                "urgent" => 1,
                _ => panic!("unknown original priority"),
            }
            .to_be_bytes()
            .to_vec(),
        ),
        "b" => (4, vec![u8::from(value.as_bool().unwrap())]),
        "l" => {
            let value = value.as_str().unwrap();
            let (tag, id) = if value == "world" {
                (0, "")
            } else if let Some(id) = value.strip_prefix("agent:") {
                (1, id)
            } else if let Some(id) = value.strip_prefix("site:") {
                (2, id)
            } else if let Some(id) = value.strip_prefix("factory:") {
                (3, id)
            } else {
                panic!("original ledger")
            };
            let mut b = b"oasis7.iws.ledger-value.v1\0".to_vec();
            b.push(tag);
            b.extend_from_slice(&(id.len() as u64).to_be_bytes());
            b.extend_from_slice(id.as_bytes());
            (6, b)
        }
        _ => panic!("oracle profile"),
    }
}

fn original_rows(name: &str, ns: StateNamespaceV1, value: &Value) -> Rows {
    let mut rows = Rows::new();
    put(&mut rows, name, ns, vec![0], (1, vec![]));
    let table: &[(&str, &str)] = if name == "logistics_routes" {
        &[
            ("route_id", "t"),
            ("from_ledger", "l"),
            ("to_ledger", "l"),
            ("kind", "t"),
            ("distance_km", "i"),
            ("priority", "p"),
            ("owner_agent_id", "t"),
            ("available", "b"),
            ("capacity_units", "i"),
            ("reserved_capacity_units", "i"),
            ("tariff_electricity_per_unit", "i"),
        ]
    } else {
        &[
            ("path_id", "t"),
            ("from_ledger", "l"),
            ("to_ledger", "l"),
            ("kind", "t"),
            ("settled_amount", "i"),
            ("remaining_recipe_amount", "i"),
        ]
    };
    fields(&mut rows, name, ns, "record", Some(value), table, payload);
    if name == "completed_logistics_paths" {
        let values = value["route_ids"].as_array().unwrap();
        let base = collection("route_ids");
        put(
            &mut rows,
            name,
            ns,
            pair(&base, &[0]),
            (2, (values.len() as u64).to_be_bytes().to_vec()),
        );
        for (index, value) in values.iter().enumerate() {
            put(
                &mut rows,
                name,
                ns,
                pair(&base, &unsigned(index as u64)),
                payload("t", Some(value)),
            );
        }
    }
    rows
}

pub(super) fn assert_complete_original_rows(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    roots: &RootSetV1,
    class: MemoryClass,
) {
    // This explicit fixed caller admission precedes the independent source JSON
    // and finite expected-map allocations; the cold read pool is unchanged.
    let _oracle = memory.reserve(512 << 10, class).unwrap();
    let original = super::source();
    let cases = [
        (
            "logistics_routes",
            "oasis7.logistics.route.v1",
            StateNamespaceV1::Business,
            " outer/路线 ",
            serde_json::to_value(&original.logistics_routes[" outer/路线 "]).unwrap(),
        ),
        (
            "completed_logistics_paths",
            "oasis7.logistics.path.v1",
            StateNamespaceV1::Authorization,
            " outer/path ",
            serde_json::to_value(&original.completed_logistics_paths[" outer/path "]).unwrap(),
        ),
        (
            "completed_logistics_paths",
            "oasis7.logistics.path.v1",
            StateNamespaceV1::Authorization,
            "",
            serde_json::to_value(&original.completed_logistics_paths[""]).unwrap(),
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
