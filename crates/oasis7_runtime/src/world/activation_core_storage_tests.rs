use super::*;
use oasis7_proto::memory_budget::MemoryClass;

fn sample() -> (Vec<u8>, usize) {
    let mut value = fixture(false).core;
    value.artifact_identities = (0..3)
        .map(|i| Binding {
            module_id: format!("m{i}"),
            module_version: "版本".into(),
            wasm_hash: Hash32([1; 32]),
            artifact_identity_hash: Hash32([2; 32]),
        })
        .collect();
    value.migrations = vec![Migration {
        object_kind: "component".into(),
        namespace: "example".into(),
        name: "state".into(),
        from_schema_version: 1,
        to_schema_version: 2,
        from_schema_hash: Hash32([0; 32]),
        to_schema_hash: Hash32([1; 32]),
        migration_wasm_hash: Hash32([2; 32]),
        migration_manifest_hash: Hash32([3; 32]),
        instance_id: "inst".into(),
        entity_id: "entity".into(),
        output_limit_bytes: 1,
    }];
    let bytes = encode_canonical_cbor(&value).unwrap();
    let charge =
        bytes.len() + size_of::<Core>() + 3 * size_of::<Binding>() + size_of::<Migration>();
    (bytes, charge)
}

#[test]
fn activation_core_retains_both_sets_and_refuses_a_second_short_owner() {
    let (bytes, charge) = sample();
    let cap = 4 << 20;
    let memory = MemoryBudget::new(cap, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let baseline = memory.used();
    let decode = |ctx: &mut ControlPageContext<'_, _>| core::decode(&bytes, bytes.len(), ctx);
    let first = ctx.contribute(decode).unwrap();
    assert!(first.uses_budget(&memory));
    assert_eq!(first.reserved_bytes(), charge);
    assert_eq!(first.migrations.len(), 1);
    assert_eq!(first.artifact_identities.len(), 3);
    assert_eq!(memory.used(), baseline + charge);
    let remaining = cap - memory.used();
    let blocker = memory
        .reserve(remaining - charge + 1, MemoryClass::Ordinary)
        .unwrap();
    assert!(matches!(ctx.contribute(decode), Err(StageError::Memory(_))));
    assert!(ctx.is_poisoned());
    drop(blocker);
    drop(ctx);
    assert_eq!(memory.used(), charge);
    drop(first);
    assert_eq!(memory.used(), 0);
}

#[test]
fn activation_core_releases_on_late_stop_or_invalid_element() {
    let (bytes, charge) = sample();
    let mut bad = bytes.clone();
    let index = bad.windows(9).position(|s| s == b"component").unwrap();
    bad[index] = b'X';
    for stop in [true, false] {
        let memory = MemoryBudget::new(4 << 20, 0).unwrap();
        let mut io = quota();
        let baseline = std::cell::Cell::new(usize::MAX);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || {
            stop && memory.used().saturating_sub(baseline.get()) >= charge
        })
        .unwrap();
        baseline.set(memory.used());
        let original = if stop { &bytes } else { &bad };
        let result = ctx.contribute(|ctx| core::decode(original, original.len(), ctx));
        if stop {
            assert!(matches!(result, Err(StageError::Control(_))));
        } else {
            assert!(matches!(
                result,
                Err(Invalid("invalid activation migration set"))
            ));
        }
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline.get());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn activation_core_rejects_untracked_sets_before_requesting_storage() {
    use serde_cbor::Value;
    let (valid, _) = sample();
    let Value::Map(mut fields) = serde_cbor::from_slice(&valid).unwrap() else {
        unreachable!()
    };
    let name = Value::Text("artifact_identities".into());
    let set = fields.remove(&name).unwrap();
    let missing = encode_canonical_cbor(&fields).unwrap();
    fields.insert(Value::Integer(11), set);
    let numeric = encode_canonical_cbor(&fields).unwrap();
    fields.remove(&Value::Integer(11));
    fields.insert(name, Value::Array(vec![Value::Null; 1025]));
    let oversized = encode_canonical_cbor(&fields).unwrap();
    for original in [&missing, &numeric, &oversized, &valid] {
        let cap = 4 << 20;
        let memory = MemoryBudget::new(cap, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let blocker = memory
            .reserve(cap - memory.used(), MemoryClass::Ordinary)
            .unwrap();
        let result = ctx.contribute(|ctx| core::decode(original, original.len(), ctx));
        if original == &valid {
            assert!(matches!(result, Err(StageError::Memory(_))));
        } else {
            assert!(matches!(result, Err(Invalid("activation core shape"))));
        }
        assert!(ctx.is_poisoned());
        drop(blocker);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
