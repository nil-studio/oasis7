use super::*;
use oasis7_agent_api::world_action::Action;
use oasis7_proto::memory_budget::MemoryClass;
use std::io::{self, Write};

fn original_action() -> ActionEnvelope {
    ActionEnvelope {
        governance_authorization: None,
        committed_recipe_origin: None,
        id: 7,
        action: Action::QueryObservation {
            agent_id: "a".into(),
        },
    }
}

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 16 << 20,
        max_depth: 64,
        max_map_keys: 64,
        max_key_bytes: 4096,
    }
}

#[test]
fn original_action_persists_actual_canonical_bytes_with_continuous_work() {
    let memory = MemoryBudget::new(8 << 20, 4 << 20).unwrap();
    let action = original_action();
    let mut work = work();
    let initial_work = work.bytes_remaining;
    let baseline = memory.used();
    let mut output = Vec::new();
    let receipt = persist_action_original_v1(
        &action,
        &memory,
        &mut work,
        &mut || false,
        4096,
        &mut |stream: &mut dyn ActionOriginalStreamV1, cancelled: &mut dyn FnMut() -> bool| {
            assert!(!cancelled());
            stream.write_to(&mut output)?;
            output
                .flush()
                .map_err(|e| BodyMutationError::Original(Box::new(e)))?;
            Ok(())
        },
    )
    .unwrap();
    let golden =
        b"\xa2\x62id\x07\x66action\xa2\x64data\xa1\x68agent_id\x61a\x64type\x70QueryObservation";
    assert_eq!(output, golden);
    assert_eq!(
        output,
        oasis7_wasm_abi::encode_canonical_cbor(&action).unwrap()
    );
    assert_eq!(receipt.original_id(), *blake3::hash(golden).as_bytes());
    assert_eq!(receipt.original_bytes(), golden.len() as u64);
    assert!(initial_work - work.bytes_remaining >= 2 * golden.len() as u64);
    assert_eq!(memory.used(), baseline);
}

#[test]
fn original_action_rejects_unconsumed_or_short_written_sink_without_receipt() {
    let memory = MemoryBudget::new(8 << 20, 4 << 20).unwrap();
    let action = original_action();
    let baseline = memory.used();
    let skipped = persist_action_original_v1(
        &action,
        &memory,
        &mut work(),
        &mut || false,
        4096,
        &mut |_: &mut dyn ActionOriginalStreamV1, _: &mut dyn FnMut() -> bool| Ok(()),
    );
    assert_action_original_err(&skipped, "skipped");
    assert_eq!(memory.used(), baseline);

    struct Zero;
    impl Write for Zero {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Ok(0)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let short = persist_action_original_v1(
        &action,
        &memory,
        &mut work(),
        &mut || false,
        4096,
        &mut |stream: &mut dyn ActionOriginalStreamV1, _: &mut dyn FnMut() -> bool| {
            stream.write_to(&mut Zero)
        },
    );
    assert_action_original_err(&short, "short");
    assert_eq!(memory.used(), baseline);
}

#[test]
fn original_action_rejects_cancelled_work_memory_and_byte_limits() {
    let memory = MemoryBudget::new(8 << 20, 4 << 20).unwrap();
    let action = original_action();
    let original_used = memory.used();
    let sink = &mut |stream: &mut dyn ActionOriginalStreamV1, _: &mut dyn FnMut() -> bool| {
        stream.write_to(&mut io::sink())
    };
    assert_action_original_err(
        &persist_action_original_v1(&action, &memory, &mut work(), &mut || true, 4096, sink),
        "persist_action_original_v1( &action, &memory, &mut work(), &mut || tr...",
    );
    let mut exhausted = work();
    exhausted.visits_remaining = 0;
    assert_action_original_err(
        &persist_action_original_v1(&action, &memory, &mut exhausted, &mut || false, 4096, sink),
        "persist_action_original_v1( &action, &memory, &mut exhausted, &mut ||...",
    );
    assert_action_original_err(
        &persist_action_original_v1(&action, &memory, &mut work(), &mut || false, 1, sink),
        "persist_action_original_v1( &action, &memory, &mut work(), &mut || fa...",
    );
    assert_eq!(memory.used(), original_used);

    let limited = MemoryBudget::new(4096, 4096).unwrap();
    assert_action_original_err(
        &persist_action_original_v1(&action, &limited, &mut work(), &mut || false, 4096, sink),
        "persist_action_original_v1( &action, &limited, &mut work(), &mut || f...",
    );
    assert_eq!(limited.used(), 0);
}

#[test]
fn original_action_stays_borrowed_and_does_not_allocate_detached_owner() {
    let memory = MemoryBudget::new(16 << 20, 4 << 20).unwrap();
    let action = ActionEnvelope {
        governance_authorization: None,
        committed_recipe_origin: None,
        id: u64::MAX,
        action: Action::WorldServiceIntent {
            request: serde_json::json!({"literal":"x".repeat(64 << 10), "empty":[]}),
        },
    };
    let bytes = oasis7_wasm_abi::encode_canonical_cbor(&action).unwrap();
    let baseline = memory.used();
    let receipt = persist_action_original_v1(
        &action,
        &memory,
        &mut work(),
        &mut || false,
        bytes.len() + 1,
        &mut |stream: &mut dyn ActionOriginalStreamV1, _: &mut dyn FnMut() -> bool| {
            stream.write_to(&mut io::sink())
        },
    )
    .unwrap();
    assert_eq!(receipt.original_id(), *blake3::hash(&bytes).as_bytes());
    assert_eq!(receipt.original_bytes(), bytes.len() as u64);
    assert_eq!(memory.used(), baseline);
    let scratch = memory.reserve(128, MemoryClass::Ordinary).unwrap();
    assert!(scratch.bytes() >= 128);
}

fn assert_action_original_err<T, E: std::fmt::Debug>(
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
