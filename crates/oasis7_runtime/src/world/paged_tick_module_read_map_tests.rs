use super::*;
use crate::world::paged_actions::commands::authorization::Admitted;
use crate::world::paged_actions::commands::authorization::read_view::latest;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_world_state::control_page_cbor::ControlPageContext;

struct Funded {
    value: String,
    fee: MemoryReservation,
}
fn base_value<T: AsRef<str>>(value: &T) -> &str {
    value.as_ref()
}
fn owned_value(value: &Funded) -> &str {
    &value.value
}
struct Budget<'a> {
    memory: Option<&'a MemoryBudget>,
    visits: u64,
    bytes: u64,
}
impl ReadBudget for Budget<'_> {
    type Error = &'static str;
    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        self.visits = self.visits.checked_sub(visits).ok_or("visits")?;
        self.bytes = self.bytes.checked_sub(bytes).ok_or("bytes")?;
        Ok(())
    }
    fn invalid(&mut self, reason: &'static str) -> Self::Error {
        reason
    }
    fn check_fee(&mut self, fee: &MemoryReservation) -> Result<(), Self::Error> {
        if self.memory.is_some_and(|memory| fee.uses_budget(memory)) {
            Ok(())
        } else {
            Err("foreign fee")
        }
    }
    fn memory_budget(&self) -> Option<&MemoryBudget> {
        self.memory
    }
}
fn budget(memory: &MemoryBudget) -> Budget<'_> {
    Budget {
        memory: Some(memory),
        visits: u64::MAX,
        bytes: u64::MAX,
    }
}
fn check_owned(value: &Funded, budget: &mut Budget<'_>) -> Result<(), &'static str> {
    budget.check_fee(&value.fee)
}
fn build_delta(
    memory: &MemoryBudget,
    input: &[(&str, Option<&str>)],
) -> (BTreeMap<String, Update<Option<Funded>>>, LatestMapFee) {
    let mut q = quota();
    let mut ctx = ControlPageContext::new(memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut map = BTreeMap::new();
    let mut nodes = LatestMapFee::default();
    for &(key, value) in input {
        let value = value.map(|value| {
            let fee = memory.reserve(value.len(), MemoryClass::Ordinary).unwrap();
            Funded {
                value: value.to_owned(),
                fee,
            }
        });
        let marker = memory.reserve(0, MemoryClass::Ordinary).unwrap();
        let update = Update::new(key, Admitted::new(value, marker), &mut ctx).unwrap();
        latest(&mut map, &mut nodes, update, &mut ctx).unwrap();
    }
    (map, nodes)
}

#[test]
fn module_map_point_and_ordered_reads_match_independent_clone_apply_oracle() {
    let base = BTreeMap::from([
        ("a".into(), "embedded-z".into()),
        ("b".into(), "old-b".into()),
        ("d".into(), "old-d".into()),
    ]);
    for changes in [
        vec![],
        vec![("b", Some("new-b")), ("c", Some("insert")), ("d", None)],
        vec![("a", None), ("b", None), ("d", None)],
        vec![("0", None), ("z", Some("last"))],
    ] {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let (delta, nodes) = build_delta(&memory, &changes);
        let mut expected = base.clone();
        for &(key, value) in &changes {
            match value {
                Some(value) => {
                    expected.insert(key.to_owned(), value.to_owned());
                }
                None => {
                    expected.remove(key);
                }
            }
        }
        let view = ModuleReadMap::new(
            &base,
            Some(ModuleReadDelta {
                map: &delta,
                nodes: &nodes,
            }),
            base_value,
            owned_value,
        );
        let mut q = budget(&memory);
        for key in ["0", "a", "b", "c", "d", "z", "absent"] {
            assert_eq!(
                view.get(key, &mut q, check_owned).unwrap(),
                expected.get(key).map(String::as_str)
            );
        }
        let mut cursor = view.iter(&mut q).unwrap();
        let mut actual = BTreeMap::new();
        while let Some((key, value)) = cursor.next(&mut q, check_owned).unwrap() {
            actual.insert(key.to_owned(), value.to_owned());
        }
        assert_eq!(actual, expected);
        assert_eq!(cursor.next(&mut q, check_owned).unwrap(), None);
        drop(delta);
        drop(nodes);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn module_map_empty_terminal_equal_comparison_and_hot_delta_are_gated() {
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let base = BTreeMap::<String, String>::new();
    let view = ModuleReadMap::<_, Funded, str>::new(&base, None, base_value, owned_value);
    let mut q = Budget {
        memory: None,
        visits: u64::MAX,
        bytes: 0,
    };
    let mut cursor = view.iter(&mut q).unwrap();
    q.visits = 0;
    assert_eq!(cursor.next(&mut q, check_owned), Err("visits"));
    let mut q = Budget {
        memory: None,
        visits: u64::MAX,
        bytes: 0,
    };
    let mut cursor = view.iter(&mut q).unwrap();
    q.visits = 1;
    assert_eq!(cursor.next(&mut q, check_owned), Ok(None));
    let base: BTreeMap<String, String> = BTreeMap::from([("equal".into(), "base".into())]);
    let (delta, nodes) = build_delta(&memory, &[("equal", Some("owned"))]);
    let view = ModuleReadMap::new(
        &base,
        Some(ModuleReadDelta {
            map: &delta,
            nodes: &nodes,
        }),
        base_value,
        owned_value,
    );
    let mut q = Budget {
        memory: Some(&memory),
        visits: u64::MAX,
        bytes: 0,
    };
    assert_eq!(
        view.iter(&mut q).unwrap().next(&mut q, check_owned),
        Err("bytes")
    );
    let mut q = Budget {
        memory: None,
        visits: u64::MAX,
        bytes: u64::MAX,
    };
    assert_eq!(
        view.get("equal", &mut q, check_owned),
        Err("module read delta pool")
    );
}

#[test]
fn module_map_rejects_foreign_nodes_key_row_and_additional_owned_fee() {
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(8 << 20, 0).unwrap();
    let base: BTreeMap<String, String> =
        BTreeMap::from([("same".into(), "must-not-fallback".into())]);
    for mode in 0..4 {
        let (mut delta, nodes) = build_delta(&memory, &[("same", Some("owned"))]);
        let (mut other, other_nodes) = build_delta(&foreign, &[("same", Some("foreign"))]);
        let row = delta.get_mut("same").unwrap();
        let other_row = other.get_mut("same").unwrap();
        match mode {
            1 => std::mem::swap(&mut row._key_fee, &mut other_row._key_fee),
            2 => std::mem::swap(&mut row.fee, &mut other_row.fee),
            3 => std::mem::swap(
                &mut row.value.as_mut().unwrap().fee,
                &mut other_row.value.as_mut().unwrap().fee,
            ),
            _ => {}
        }
        let nodes_ref = if mode == 0 { &other_nodes } else { &nodes };
        let view = ModuleReadMap::new(
            &base,
            Some(ModuleReadDelta {
                map: &delta,
                nodes: nodes_ref,
            }),
            base_value,
            owned_value,
        );
        let mut q = budget(&memory);
        assert_module_read_map_err(
            &view.get("same", &mut q, check_owned),
            "view.get(\"same\", &mut q, check_owned)",
        );
        let mut q = budget(&memory);
        assert_module_read_map_err(
            &view
                .iter(&mut q)
                .and_then(|mut cursor| cursor.next(&mut q, check_owned)),
            "view.iter(&mut q) .and_then(|mut cursor| cursor.next(&mut q, check_ow...",
        );
        drop(delta);
        drop(nodes);
        drop(other);
        drop(other_nodes);
        assert_eq!(memory.used(), 0);
        assert_eq!(foreign.used(), 0);
    }
}

#[test]
fn module_map_borrows_different_artifact_storage_without_arc_or_value_copy() {
    use std::sync::Arc;
    let base = BTreeMap::from([("artifact".into(), Arc::<[u8]>::from(&[1u8, 2, 3][..]))]);
    let view = ModuleReadMap::<Arc<[u8]>, Vec<u8>, [u8]>::new(
        &base,
        None,
        |v| v.as_ref(),
        |v| v.as_slice(),
    );
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut q = budget(&memory);
    let value = view
        .get("artifact", &mut q, |_, _| Ok(()))
        .unwrap()
        .unwrap();
    assert!(std::ptr::eq(value.as_ptr(), base["artifact"].as_ptr()));
    assert_eq!(Arc::strong_count(&base["artifact"]), 1);
}

fn assert_module_read_map_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
