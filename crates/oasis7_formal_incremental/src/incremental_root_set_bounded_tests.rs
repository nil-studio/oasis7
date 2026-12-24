use super::*;
use std::cell::Cell;

const CHILD: &str = "O7_BOUNDED_ROOT_DIGEST_COLD_CHILD";

#[test]
fn bounded_root_set_digest_cold_cache() {
    if std::env::var_os(CHILD).is_none() {
        let roots = RootSetV1::empty("cold-root".into(), [7; 32]).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "incremental_execution::root_set::bounded_tests::bounded_root_set_digest_cold_cache",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("O7_BOUNDED_ROOT_EMPTY", &roots.state[0].node_root)
            .env("O7_BOUNDED_ROOT_EXPECTED", hex::encode(roots.digest().unwrap()))
            .env("O7_BOUNDED_ROOT_WIRE",hex::encode(roots.canonical_bytes().unwrap()))
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "{stdout}\n{stderr}");
        assert!(stdout.contains("1 passed; 0 failed"), "{stdout}");
        return;
    }
    // Construct exact parent metadata without invoking empty()/validate()/the
    // legacy digest. This subprocess starts with the global cache untouched.
    assert!(!StateRootV1::empty_cache_is_initialized());
    let empty = std::env::var("O7_BOUNDED_ROOT_EMPTY").unwrap();
    let roots = RootSetV1 {
        world_id: "cold-root".into(),
        genesis_config: [7; 32],
        height: 0,
        simulation_tick: 0,
        state: std::array::from_fn(|i| StateRootV1 {
            namespace: NAMESPACES[i],
            node_root: empty.clone(),
            leaf_count: 0,
        }),
    };
    let memory = MemoryBudget::new(64 * 1024, 0).unwrap();
    let wire = hex::decode(std::env::var("O7_BOUNDED_ROOT_WIRE").unwrap()).unwrap();
    let decoded = RootSetV1::from_canonical_bytes_bounded_with_work(
        &wire,
        &memory,
        MemoryClass::Ordinary,
        &mut |_, _| Ok(()),
    )
    .unwrap();
    assert_eq!(&*decoded, &roots);
    assert_eq!(
        memory.used(),
        std::mem::size_of::<RootSetV1>() + decoded.heap_bytes()
    );
    assert!(!StateRootV1::empty_cache_is_initialized());
    drop(decoded);
    assert_eq!(memory.used(), 0);
    let encoded = roots
        .canonical_bytes_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |_, _| Ok(()))
        .unwrap();
    assert_eq!(&*encoded, &wire);
    assert_eq!(memory.used(), wire.len());
    assert!(!StateRootV1::empty_cache_is_initialized());
    drop(encoded);
    assert_eq!(memory.used(), 0);

    let mut calls = 0;
    let digest = roots
        .digest_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |_, _| {
            assert_eq!(memory.used(), if calls == 0 { 0 } else { 64 * 1024 });
            calls += 1;
            Ok(())
        })
        .unwrap();
    assert!(calls > 256, "empty hashes must consume continuing work");
    assert_eq!(memory.used(), 0);
    assert!(!StateRootV1::empty_cache_is_initialized());
    assert_eq!(
        hex::encode(digest),
        std::env::var("O7_BOUNDED_ROOT_EXPECTED").unwrap()
    );
    assert_eq!(digest, roots.digest().unwrap());
    assert!(StateRootV1::empty_cache_is_initialized());
}

#[test]
fn bounded_root_set_digest_preserves_original_wire_for_all_namespaces() {
    for nonempty in [false, true] {
        for world in ["w".to_string(), "é".repeat(128)] {
            let mut roots = RootSetV1::empty(world, [3; 32]).unwrap();
            roots.height = u64::MAX;
            roots.simulation_tick = 31;
            if nonempty {
                for (i, root) in roots.state.iter_mut().enumerate() {
                    root.node_root = hex::encode(blake3::hash(&[i as u8]).as_bytes());
                    root.leaf_count = i as u64 + 1;
                }
            }
            let memory = MemoryBudget::new(64 * 1024, 0).unwrap();
            let actual = roots
                .digest_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |_, _| Ok(()))
                .unwrap();
            assert_eq!(actual, roots.digest().unwrap());
            assert_eq!(memory.used(), 0);
        }
    }
}

#[test]
fn bounded_root_set_digest_short_memory_rejects_before_hash_construction() {
    let roots = RootSetV1::empty("bounded-root".into(), [7; 32]).unwrap();
    let memory = MemoryBudget::new(64 * 1024 - 1, 0).unwrap();
    let mut calls = 0;
    let error = roots
        .digest_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |_, _| {
            calls += 1;
            Ok(())
        })
        .unwrap_err();
    assert!(matches!(error, ExecutionError::Memory(_)));
    assert_eq!(calls, 1);
    assert_eq!(memory.used(), 0);
}

#[test]
fn bounded_root_set_digest_stops_at_original_work_error_and_refunds() {
    let roots = RootSetV1::empty("bounded-root".into(), [7; 32]).unwrap();
    for allowed in [0, 1, 2, 32, 193, 260] {
        let memory = MemoryBudget::new(64 * 1024, 0).unwrap();
        let mut calls = 0;
        let error = roots
            .digest_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |_, _| {
                calls += 1;
                if calls > allowed {
                    return Err(ExecutionError::ResourceLimited("original work"));
                }
                Ok(())
            })
            .unwrap_err();
        assert!(matches!(
            error,
            ExecutionError::ResourceLimited("original work")
        ));
        assert_eq!(calls, allowed + 1);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn bounded_root_set_digest_preserves_callback_tree_error_in_final_codec() {
    let roots = RootSetV1::empty("bounded-root".into(), [7; 32]).unwrap();
    let memory = MemoryBudget::new(64 * 1024, 0).unwrap();
    let mut full = 0;
    roots
        .digest_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |_, _| {
            full += 1;
            Ok(())
        })
        .unwrap();
    for cutoff in full - 8..=full {
        let mut calls = 0;
        let error = roots
            .digest_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |_, _| {
                calls += 1;
                if calls == cutoff {
                    return Err(ExecutionError::Tree("original callback cause".to_string()));
                }
                Ok(())
            })
            .unwrap_err();
        assert!(
            matches!(&error, ExecutionError::Tree(cause) if cause == "original callback cause"),
            "callback {cutoff}/{full}: {error:?}"
        );
        assert_eq!(calls, cutoff);
        drop(error);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn bounded_root_set_digest_invalid_metadata_and_panic_release_scratch() {
    let roots = RootSetV1::empty("bounded-root".into(), [7; 32]).unwrap();
    let memory = MemoryBudget::new(64 * 1024, 0).unwrap();
    for bad in 0..3 {
        let mut invalid = roots.clone();
        match bad {
            0 => invalid.world_id = "w".repeat(257),
            1 => invalid.state[2].leaf_count = 1,
            _ => invalid.state[3].node_root = "g".repeat(64),
        }
        assert_root_set_bounded_err(
            &invalid.digest_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |_, _| Ok(())),
            "invalid .digest_bounded_with_work(&memory, MemoryClass::Ordinary, &mu...",
        );
        assert_eq!(memory.used(), 0);
    }
    let calls = Cell::new(0);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        roots.digest_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |_, _| {
            calls.set(calls.get() + 1);
            assert_ne!(calls.get(), 193, "root work panic");
            Ok(())
        })
    }));
    assert_root_set_bounded_err(&result, "result");
    assert_eq!(calls.get(), 193);
    assert_eq!(memory.used(), 0);
}

#[test]
fn bounded_canonical_bytes_exact_original_and_retained_capacity() {
    for nonempty in [false, true] {
        for world in ["w".to_string(), "é".repeat(128)] {
            let mut roots = RootSetV1::empty(world, [3; 32]).unwrap();
            roots.height = u64::MAX;
            roots.simulation_tick = 31;
            if nonempty {
                for (i, root) in roots.state.iter_mut().enumerate() {
                    root.node_root = hex::encode(blake3::hash(&[i as u8]).as_bytes());
                    root.leaf_count = i as u64 + 1;
                }
            }
            let expected = roots.canonical_bytes().unwrap();
            let memory = MemoryBudget::new(64 * 1024, 0).unwrap();
            let bytes = roots
                .canonical_bytes_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |_, _| {
                    Ok(())
                })
                .unwrap();
            assert_eq!(bytes.as_slice(), expected.as_slice());
            assert_eq!(bytes.capacity(), bytes.len());
            assert_eq!(memory.used(), bytes.capacity());
            assert_eq!(bytes.reserved_bytes(), bytes.capacity());
            drop(bytes);
            assert_eq!(memory.used(), 0);
        }
    }
}

#[test]
fn bounded_canonical_bytes_n_minus_one_and_n_admission() {
    let roots = RootSetV1::empty("root-wire".into(), [4; 32]).unwrap();
    for available in [64 * 1024 - 1, 64 * 1024] {
        let memory = MemoryBudget::new(available, 0).unwrap();
        let result =
            roots.canonical_bytes_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |_, _| {
                Ok(())
            });
        if available < 64 * 1024 {
            assert!(matches!(result, Err(ExecutionError::Memory(_))));
        } else {
            let bytes = result.unwrap();
            assert_eq!(memory.used(), bytes.capacity());
            drop(bytes);
        }
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn bounded_canonical_bytes_cancellation_preserves_cause_and_refunds_every_phase() {
    let roots = RootSetV1::empty("root-wire".into(), [4; 32]).unwrap();
    let memory = MemoryBudget::new(64 * 1024, 0).unwrap();
    let mut total = 0;
    drop(
        roots
            .canonical_bytes_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |_, _| {
                total += 1;
                Ok(())
            })
            .unwrap(),
    );
    for stop in 1..=total {
        let mut calls = 0;
        let result =
            roots.canonical_bytes_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |_, _| {
                calls += 1;
                if calls == stop {
                    Err(ExecutionError::ResourceLimited("wire cancelled"))
                } else {
                    Ok(())
                }
            });
        assert!(matches!(
            result,
            Err(ExecutionError::ResourceLimited("wire cancelled"))
        ));
        assert_eq!(calls, stop);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn bounded_root_decode_original_wire_and_owned_capacity_for_all_namespaces() {
    for nonempty in [false, true] {
        let mut root = RootSetV1::empty("é".repeat(128), [7; 32]).unwrap();
        if nonempty {
            for (i, state) in root.state.iter_mut().enumerate() {
                state.node_root = hex::encode(blake3::hash(&[i as u8]).as_bytes());
                state.leaf_count = i as u64 + 1;
            }
        }
        let wire = root.canonical_bytes().unwrap();
        let memory = MemoryBudget::new(64 * 1024, 0).unwrap();
        let decoded = RootSetV1::from_canonical_bytes_bounded_with_work(
            &wire,
            &memory,
            MemoryClass::Ordinary,
            &mut |_, _| Ok(()),
        )
        .unwrap();
        assert_eq!(*decoded, RootSetV1::from_canonical_bytes(&wire).unwrap());
        assert_eq!(
            decoded.reserved_bytes(),
            std::mem::size_of::<RootSetV1>() + decoded.heap_bytes()
        );
        assert_eq!(memory.used(), decoded.reserved_bytes());
        drop(decoded);
        assert_eq!(memory.used(), 0);
    }
}
#[test]
fn bounded_root_decode_n_minus_one_and_cancel_all_calls_preserve_typed_cause_refund() {
    let root = RootSetV1::empty("decode-root".into(), [3; 32]).unwrap();
    let wire = root.canonical_bytes().unwrap();
    let short = MemoryBudget::new(64 * 1024 - 1, 0).unwrap();
    assert!(matches!(
        RootSetV1::from_canonical_bytes_bounded_with_work(
            &wire,
            &short,
            MemoryClass::Ordinary,
            &mut |_, _| Ok(())
        ),
        Err(ExecutionError::Memory(_))
    ));
    assert_eq!(short.used(), 0);
    let memory = MemoryBudget::new(64 * 1024, 0).unwrap();
    let mut total = 0;
    drop(
        RootSetV1::from_canonical_bytes_bounded_with_work(
            &wire,
            &memory,
            MemoryClass::Ordinary,
            &mut |_, _| {
                total += 1;
                Ok(())
            },
        )
        .unwrap(),
    );
    for stop in 1..=total {
        let mut calls = 0;
        let result = RootSetV1::from_canonical_bytes_bounded_with_work(
            &wire,
            &memory,
            MemoryClass::Ordinary,
            &mut |_, _| {
                calls += 1;
                if calls == stop {
                    Err(ExecutionError::Tree("decode original cause".into()))
                } else {
                    Ok(())
                }
            },
        );
        assert!(
            matches!(&result,Err(ExecutionError::Tree(cause)) if cause=="decode original cause")
        );
        drop(result);
        assert_eq!(calls, stop);
        assert_eq!(memory.used(), 0);
    }
    for invalid in [&wire[..wire.len() - 1], b"wrong-root".as_slice()] {
        assert_root_set_bounded_err(
            &RootSetV1::from_canonical_bytes_bounded_with_work(
                invalid,
                &memory,
                MemoryClass::Ordinary,
                &mut |_, _| Ok(()),
            ),
            "RootSetV1::from_canonical_bytes_bounded_with_work( invalid, &memory, ...",
        );
        assert_eq!(memory.used(), 0);
    }
}

fn assert_root_set_bounded_err<T, E: std::fmt::Debug>(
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
