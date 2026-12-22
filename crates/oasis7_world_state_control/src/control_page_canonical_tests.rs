use super::*;
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 128 << 20,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    }
}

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

#[test]
fn required_canonical_cbor_rejects_changed_truncated_and_extended_originals() {
    let value = serde_json::json!({"nested": [7, "content"], "z": true});
    let mut bytes = oasis7_wasm_abi::encode_canonical_cbor(&value).unwrap();
    let mut changed = bytes.clone();
    changed[0] ^= 1;
    let short = bytes[..bytes.len() - 1].to_vec();
    bytes.push(0);
    for original in [changed, short, bytes] {
        let memory = MemoryBudget::new(4 << 20, 0).unwrap();
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 0, || false).unwrap();
        let baseline = memory.used();
        assert!(matches!(
            ctx.require_canonical_cbor(&value, &original),
            Err(ControlPageError::Invalid(_))
        ));
        assert!(matches!(
            ctx.charge_work(0, 0),
            Err(ControlPageError::Poisoned)
        ));
        assert_eq!(memory.used(), baseline);
    }
}

#[test]
fn required_canonical_cbor_shares_work_and_releases_scratch_on_final_cancel() {
    use std::cell::Cell;
    let value = serde_json::json!({"long":"x".repeat(8193), "key": [1, 2]});
    let bytes = oasis7_wasm_abi::encode_canonical_cbor(&value).unwrap();
    let mut final_poll = 0;
    for cancel in [false, true] {
        let memory = MemoryBudget::new(4 << 20, 0).unwrap();
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let polls = Cell::new(0);
        let stop = final_poll;
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 0, || {
            polls.set(polls.get() + 1);
            cancel && polls.get() == stop
        })
        .unwrap();
        let baseline = memory.used();
        let result = ctx.require_canonical_cbor(&value, &bytes);
        if cancel {
            assert!(matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::Cancelled))
            ));
            assert_eq!(polls.get(), stop);
        } else {
            result.unwrap();
            final_poll = polls.get();
            let remaining = ctx.work.as_ref().unwrap().bytes_remaining;
            assert!(remaining < work().bytes_remaining);
            ctx.charge_work(0, remaining).unwrap();
            assert!(matches!(
                ctx.require_canonical_cbor(&value, &bytes),
                Err(ControlPageError::Canonical(
                    CanonicalCborStreamError::ResourceLimited(_)
                ))
            ));
        }
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn definite_preflight_shares_work_across_originals_and_latches_exhaustion() {
    // Two scans of [1, [2]] require exactly eight visits and eight bytes.
    let bytes = [0x82, 1, 0x81, 2];
    for (visits, size, depth) in [(8, 8, 2), (7, 8, 2), (8, 7, 2), (8, 8, 1)] {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let mut budget = work();
        budget.visits_remaining = visits;
        budget.bytes_remaining = size;
        budget.max_depth = depth;
        let mut ctx = ControlPageContext::new(&memory, &mut quota, budget, 0, || false).unwrap();
        let first = ctx.preflight_definite_cbor(&bytes);
        assert_eq!(first.is_ok(), depth == 2);
        let result = first.and_then(|()| ctx.preflight_definite_cbor(&bytes));
        if (visits, size, depth) == (8, 8, 2) {
            result.unwrap();
            let left = ctx.work.as_ref().unwrap();
            assert_eq!((left.visits_remaining, left.bytes_remaining), (0, 0));
        } else {
            assert!(matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::ResourceLimited(_)))
            ));
            assert!(matches!(
                ctx.preflight_definite_cbor(&[0]),
                Err(ControlPageError::Poisoned)
            ));
        }
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn definite_preflight_rejects_partial_extra_indefinite_and_interrupted_inputs() {
    use std::cell::Cell;
    for bytes in [&[0x62, b'a'][..], &[0, 1], &[0x9f, 1, 0xff], &[0x82, 1, 2]] {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let polls = Cell::new(0);
        let cancel = bytes[0] == 0x82;
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 0, || {
            polls.set(polls.get() + 1);
            cancel && polls.get() == 3
        })
        .unwrap();
        let error = ctx.preflight_definite_cbor(bytes).unwrap_err();
        if cancel {
            assert!(matches!(
                error,
                ControlPageError::Value(ValueTreeError::Cancelled)
            ));
            assert_eq!(
                ctx.work.as_ref().unwrap().bytes_remaining,
                work().bytes_remaining - 1
            );
        } else {
            assert!(matches!(error, ControlPageError::Invalid(_)));
        }
        assert!(ctx.is_poisoned());
    }
}
