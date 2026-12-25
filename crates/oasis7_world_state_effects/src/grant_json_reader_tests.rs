use super::*;
use oasis7_wasm_abi::CapabilityGrantV2;
use serde_json::json;

fn grant(subject: Value) -> Value {
    json!({
        "grant_id":"grant", "grant_version":2, "subject":subject,
        "audience":{"world_id":"world","branch_id":"branch","finality_epoch":1,
                    "target_kind":"world","target_id":"target"},
        "issuer":{"issuer_id":"issuer","issuer_kind":"governance","governance_epoch":1,
                  "finalized_receipt_id":"final","key_id":"key","issuer_key_epoch":1,
                  "authority_rotation_receipt_id":"rotation","signature":"signature"},
        "scope":{"module_id":"module","module_version":"1","namespace":"namespace",
                 "object_kind":"effect","object_name":"effect","operation":"invoke",
                 "entity_selector":["界".repeat(8192),"second"],"resource_selector":["data"],
                 "max_payload_bytes":u64::MAX,"policy_class":"policy"},
        "issued_at_tick":1,"expires_at_tick":2,"grant_nonce":"nonce",
        "parent_grant_id":"parent","delegation_depth":0,"revocation_epoch":1,
        "status":"verified","canonical_body_hash":"a".repeat(64),
        "issuance_signature":"b".repeat(128)
    })
}
fn subjects() -> [Value; 3] {
    [
        json!({"kind":"agent","agent_id":"agent","owner_binding":"owner","generation":1}),
        json!({"kind":"module","module_id":"module","module_version":"1","instance_id":"i"}),
        json!({"kind":"system","system_id":"system","epoch":u64::MAX}),
    ]
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 64 << 20,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    }
}
fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}
fn check(value: Value) {
    let expected: CapabilityGrantV2 = serde_json::from_value(value.clone()).unwrap();
    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let mut io = io();
    let output = {
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let baseline = memory.used();
        let output = ctx.decode_capability_grant_value(&value, 2 << 20).unwrap();
        assert_eq!(&*output, &expected);
        assert_eq!(memory.used(), baseline + output.reserved_bytes());
        output
    };
    assert_eq!(memory.used(), output.reserved_bytes());
    drop(output);
    assert_eq!(memory.used(), 0);
}

#[test]
fn generated_grant_json_matches_derived_all_subjects_defaults_unknowns_and_sequences() {
    for subject in subjects() {
        let mut value = grant(subject);
        check(value.clone());
        value["unknown"] = json!({"deep":[["ignored",123]]});
        value["subject"]["unknown"] = json!({"ignored":[1,2]});
        value["scope"]["unknown"] = json!("not part of the typed grant");
        check(value.clone());
        for key in ["expires_at_tick", "parent_grant_id"] {
            value.as_object_mut().unwrap().remove(key);
        }
        for key in [
            "entity_selector",
            "resource_selector",
            "max_payload_bytes",
            "policy_class",
        ] {
            value["scope"].as_object_mut().unwrap().remove(key);
        }
        value["issuer"]
            .as_object_mut()
            .unwrap()
            .remove("authority_rotation_receipt_id");
        check(value);
    }
    let value = grant(subjects()[0].clone());
    // An independent legacy-deserializer oracle decides whether sequence
    // representation is supported; declaration order here is fixture data.
    let fields = [
        "grant_id",
        "grant_version",
        "subject",
        "audience",
        "issuer",
        "scope",
        "issued_at_tick",
        "expires_at_tick",
        "grant_nonce",
        "parent_grant_id",
        "delegation_depth",
        "revocation_epoch",
        "status",
        "canonical_body_hash",
        "issuance_signature",
    ];
    check(Value::Array(
        fields.into_iter().map(|key| value[key].clone()).collect(),
    ));
    let mut value = grant(subjects()[0].clone());
    value["scope"] = Value::Array(
        [
            "module_id",
            "module_version",
            "namespace",
            "object_kind",
            "object_name",
            "operation",
        ]
        .into_iter()
        .map(|key| value["scope"][key].clone())
        .collect(),
    );
    value["audience"] = Value::Array(
        ["world_id", "branch_id", "finality_epoch", "target_kind"]
            .into_iter()
            .map(|key| value["audience"][key].clone())
            .collect(),
    );
    check(value);
}

#[test]
fn generated_grant_json_panic_destroys_partial_values_before_refunding_the_phase() {
    let value = grant(subjects()[0].clone());
    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let threshold = std::cell::Cell::new(usize::MAX);
    let mut io = io();
    {
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || {
            assert!(
                memory.used() <= threshold.get(),
                "interrupt an actual partial decode"
            );
            false
        })
        .unwrap();
        let baseline = memory.used();
        threshold.set(baseline + size_of::<CapabilityGrantV2>());
        assert_grant_json_reader_err(
            &std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ctx.decode_capability_grant_value(&value, 2 << 20)
            })),
            "std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { ctx.decode...",
        );
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
    }
    assert_eq!(memory.used(), 0);
}

#[test]
fn generated_grant_json_rejects_wrong_types_and_releases_partial_graphs() {
    let base_value = grant(subjects()[0].clone());
    for (field, invalid) in [
        ("issuance_signature", json!(false)),
        ("grant_version", json!(u64::MAX)),
        ("issued_at_tick", json!(-1)),
        ("issued_at_tick", json!(1.0)),
        ("subject", json!({"kind":"unknown"})),
    ] {
        let mut value = base_value.clone();
        value[field] = invalid;
        assert_grant_json_reader_err(
            &serde_json::from_value::<CapabilityGrantV2>(value.clone()),
            "serde_json::from_value::<CapabilityGrantV2>(value.clone())",
        );
        let memory = MemoryBudget::new(4 << 20, 0).unwrap();
        let mut io = io();
        {
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
            let baseline = memory.used();
            assert!(matches!(
                ctx.decode_capability_grant_value(&value, 2 << 20),
                Err(ControlPageError::Invalid("capability grant JSON shape"))
            ));
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), baseline);
        }
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn generated_grant_json_honors_owned_limit_work_cancellation_and_memory_before_output() {
    let value = grant(subjects()[0].clone());
    for mode in 0..4 {
        let limit = 4 << 20;
        let memory = MemoryBudget::new(limit, 0).unwrap();
        let mut io = io();
        let cancelled = std::cell::Cell::new(false);
        let mut allowance = work();
        if mode == 1 {
            allowance.visits_remaining = 0;
        }
        {
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, allowance, 1000, || cancelled.get())
                    .unwrap();
            let baseline = memory.used();
            let hold = if mode == 3 {
                Some(
                    memory
                        .reserve(limit - baseline - 1, MemoryClass::Ordinary)
                        .unwrap(),
                )
            } else {
                None
            };
            if mode == 2 {
                cancelled.set(true);
            }
            let maximum = if mode == 0 { 1 } else { 2 << 20 };
            assert_grant_json_reader_err(
                &ctx.decode_capability_grant_value(&value, maximum),
                "ctx.decode_capability_grant_value(&value, maximum)",
            );
            assert!(ctx.is_poisoned());
            drop(hold);
            assert_eq!(memory.used(), baseline);
        }
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn optional_grant_shape_matches_the_legacy_predicate_and_keeps_the_context_usable() {
    let valid = grant(subjects()[0].clone());
    let expected: CapabilityGrantV2 = serde_json::from_value(valid.clone()).unwrap();
    let mut bad_values = vec![Value::Null, json!({}), json!([])];
    for (field, invalid) in [
        ("issuance_signature", json!(false)),
        ("grant_version", json!(u64::MAX)),
        ("issued_at_tick", json!(1.0)),
        ("subject", json!({"kind":"unknown"})),
    ] {
        let mut value = valid.clone();
        value[field] = invalid;
        bad_values.push(value);
    }
    for bad in bad_values {
        assert_grant_json_reader_err(
            &serde_json::from_value::<CapabilityGrantV2>(bad.clone()),
            "serde_json::from_value::<CapabilityGrantV2>(bad.clone())",
        );
        let memory = MemoryBudget::new(4 << 20, 0).unwrap();
        let mut io = io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let baseline = memory.used();
        let visits = ctx.work.as_ref().unwrap().visits_remaining;
        let bytes = ctx.work.as_ref().unwrap().bytes_remaining;
        assert!(
            ctx.try_decode_capability_grant_value(&bad, 2 << 20)
                .unwrap()
                .is_none()
        );
        assert!(!ctx.is_poisoned());
        assert!(ctx.work.as_ref().unwrap().visits_remaining < visits);
        assert!(ctx.work.as_ref().unwrap().bytes_remaining <= bytes);
        assert_eq!(memory.used(), baseline);
        // This is the same continuing context, not a fresh retry budget.
        let after_shape = ctx.work.as_ref().unwrap().visits_remaining;
        let output = ctx
            .try_decode_capability_grant_value(&valid, 2 << 20)
            .unwrap()
            .unwrap();
        assert_eq!(&*output, &expected);
        assert!(ctx.work.as_ref().unwrap().visits_remaining < after_shape);
        drop(ctx);
        assert_eq!(memory.used(), output.reserved_bytes());
        drop(output);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn optional_grant_predicate_never_hides_resource_cancellation_or_unwind_failure() {
    let mut value = grant(subjects()[0].clone());
    // A late syntax failure must not hide a preceding budget/cancel failure.
    value["issuance_signature"] = json!(false);
    for mode in 0..5 {
        let limit = 4 << 20;
        let memory = MemoryBudget::new(limit, 0).unwrap();
        let mut io = io();
        let threshold = std::cell::Cell::new(usize::MAX);
        let mut allowance = work();
        if mode == 1 {
            allowance.visits_remaining = 0;
        }
        let mut ctx = ControlPageContext::new(&memory, &mut io, allowance, 1000, || {
            assert!(
                memory.used() <= threshold.get(),
                "interrupt actual predicate construction"
            );
            mode == 2
        })
        .unwrap();
        let baseline = memory.used();
        let blocker = if mode == 3 {
            Some(
                memory
                    .reserve(limit - baseline - 1, MemoryClass::Ordinary)
                    .unwrap(),
            )
        } else {
            None
        };
        if mode == 4 {
            threshold.set(baseline + size_of::<CapabilityGrantV2>());
        }
        let maximum = if mode == 0 { 1 } else { 2 << 20 };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ctx.try_decode_capability_grant_value(&value, maximum)
        }));
        if mode == 4 {
            assert_grant_json_reader_err(&result, "result");
        } else {
            assert!(
                matches!(result, Ok(Err(_))),
                "failure must never become None"
            );
        }
        assert!(ctx.is_poisoned());
        drop(blocker);
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn optional_grant_predicate_does_not_recover_a_strict_shape_failure() {
    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let mut io = io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let baseline = memory.used();
    assert!(matches!(
        ctx.decode_capability_grant_value(&Value::Null, 2 << 20),
        Err(ControlPageError::Invalid("capability grant JSON shape"))
    ));
    assert!(ctx.is_poisoned());
    let visits = ctx.work.as_ref().unwrap().visits_remaining;
    let bytes = ctx.work.as_ref().unwrap().bytes_remaining;
    assert!(matches!(
        ctx.try_decode_capability_grant_value(&grant(subjects()[0].clone()), 2 << 20),
        Err(ControlPageError::Poisoned)
    ));
    assert_eq!(ctx.work.as_ref().unwrap().visits_remaining, visits);
    assert_eq!(ctx.work.as_ref().unwrap().bytes_remaining, bytes);
    assert_eq!(memory.used(), baseline);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

fn assert_grant_json_reader_err<T, E: std::fmt::Debug>(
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
