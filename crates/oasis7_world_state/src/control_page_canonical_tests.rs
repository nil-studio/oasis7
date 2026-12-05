use super::*;

#[test]
fn canonical_erased_cancellation_keeps_exact_stream_compare_work_and_polls() {
    use std::cell::Cell;
    let value = serde_json::json!({"long":"x".repeat(8193),"nested":[1,true,null],"empty":""});
    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let old_polls = Cell::new(0usize);
    let allocator = Allocator(&memory);
    let mut original = CanonicalCborStreamContextV1::new(&allocator, work(), || {
        old_polls.set(old_polls.get() + 1);
        false
    });
    let mut expected = Vec::new();
    let expected_len = stream_canonical_cbor_v1(&value, &mut original, &mut expected)
        .unwrap()
        .encoded_bytes;
    let new_polls = Cell::new(0usize);
    let cancelled = RefCell::new(|| {
        new_polls.set(new_polls.get() + 1);
        false
    });
    let mut actual_work = Some(work());
    let mut actual = Vec::new();
    assert_eq!(
        canonical(&memory, &mut actual_work, &cancelled, &value, &mut actual).unwrap(),
        expected_len
    );
    assert_eq!(actual, expected);
    assert_eq!(new_polls.get(), old_polls.get());
    let actual_work = actual_work.unwrap();
    assert_eq!(
        (actual_work.visits_remaining, actual_work.bytes_remaining),
        (
            original.work.visits_remaining,
            original.work.bytes_remaining
        )
    );
    assert_eq!(memory.used(), 0);

    for mismatch in [false, true] {
        let mut expected = expected.clone();
        if mismatch {
            expected[0] ^= 1;
        }
        let old_polls = Cell::new(0usize);
        let mut original = CanonicalCborStreamContextV1::new(&allocator, work(), || {
            old_polls.set(old_polls.get() + 1);
            false
        });
        assert_eq!(
            compare_canonical_cbor_v1(&value, &expected, &mut original).unwrap(),
            !mismatch
        );
        let new_polls = Cell::new(0usize);
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1000, || {
            new_polls.set(new_polls.get() + 1);
            false
        })
        .unwrap();
        let baseline = memory.used();
        let before = new_polls.get();
        let result = compare(&mut ctx, &value, &expected);
        if mismatch {
            assert!(matches!(
                result,
                Err(ControlPageError::Invalid("noncanonical control bytes"))
            ));
        } else {
            result.unwrap();
        }
        assert_eq!(new_polls.get() - before, old_polls.get());
        let actual = ctx.work.as_ref().unwrap();
        assert_eq!(
            (actual.visits_remaining, actual.bytes_remaining),
            (
                original.work.visits_remaining,
                original.work.bytes_remaining
            )
        );
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn canonical_erased_compare_restores_spent_work_on_cancel_but_never_after_panic() {
    use std::cell::Cell;
    let value = serde_json::json!({"value":["same original",1,2,3]});
    let bytes = oasis7_wasm_abi::encode_canonical_cbor(&value).unwrap();
    for panic in [false, true] {
        let memory = MemoryBudget::new(4 << 20, 0).unwrap();
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let armed = Cell::new(false);
        let polls = Cell::new(0);
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1000, || {
            if !armed.get() {
                return false;
            }
            let n = polls.get() + 1;
            polls.set(n);
            if n == 2 {
                assert!(!panic, "inside canonical comparison after work.take");
                return true;
            }
            false
        })
        .unwrap();
        let baseline = memory.used();
        armed.set(true);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ctx.run(|ctx| compare(ctx, &value, &bytes))
        }));
        if panic {
            assert!(result.is_err());
            assert!(ctx.work.is_none());
        } else {
            assert!(matches!(
                result,
                Ok(Err(ControlPageError::Canonical(
                    CanonicalCborStreamError::Cancelled
                )))
            ));
            assert!(ctx.work.is_some());
        }
        assert_eq!(polls.get(), 2);
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
