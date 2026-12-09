use super::*;
use crate::world::{
    World,
    cognition_expiry::{
        continuation_writes::tests::genesis,
        journal_append::render_journal_event,
        paid::{
            prepare_continuation_expiry,
            tests::{policy, retain, row, wake},
        },
    },
    paged_actions::tests::{pages, quota, work},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_world_incremental::{
    incremental_cognition_fields::CognitionEnvelopeRefV1,
    incremental_cognition_history::CognitionHistoryFieldV1,
    incremental_cognition_history_cbor::{
        CognitionHistoryCborWorkV1, CognitionOriginalCborRequestV1,
        verify_cognition_history_original_record_schema_v1,
    },
    incremental_cognition_proof_binding::test_support::signed_binding_for_state,
};
use serde_json::json;

#[test]
fn paid_only_new_links_match_the_native_historical_prefix_with_bound_data() {
    let mut source = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .unwrap();
    let first = row("first-original", "first-wake", Some(1));
    let mut scheduler = source.cognition_scheduler().unwrap();
    scheduler.try_enqueue(wake(&first)).unwrap();
    source.cognition["scheduler_state"] = scheduler.snapshot_json();
    source.cognition["continuations"] =
        json!([first, row("second-original", "second-wake", Some(1))]);
    source
        .bind_cognition_runtime(
            "accepted-world",
            "accepted-branch",
            8,
            Some(format!("blake3:{}", "4".repeat(64))),
            "verified",
            3,
        )
        .unwrap();
    // The native prior record is the existing SchedulerConfigured event.
    let journal = &source.cognition["cognition_journal"];
    let previous_count = journal["events"].as_array().unwrap().len();
    let root_sequence = journal["head_seq"].as_u64().unwrap();
    let tail = journal["events"][previous_count - 1]["event_digest"]
        .as_str()
        .unwrap();
    let original_digest = blake3::Hash::from_hex(tail.strip_prefix("blake3:").unwrap()).unwrap();
    let previous = PreviousDigest::new(Some(*original_digest.as_bytes()));
    assert_eq!(previous.text(), tail);
    assert_eq!(PreviousDigest::new(None).text(), "");

    let mut expected = source.clone();
    expected.expire_cognition_continuations_at_tick(2).unwrap();
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let pages = pages(&memory);
    let (parent, signed) = signed_binding_for_state(
        &memory,
        genesis(&source.cognition, &pages).state,
        CognitionEnvelopeRefV1::new(&source.cognition).unwrap(),
    );
    let fence = parent.fence().unwrap();
    let mut control_io = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut control_io, work(), 8192, || false).unwrap();
    let scheduler = retain(&memory, source.cognition_scheduler().unwrap());
    let rows = retain(&memory, source.cognition_continuations_typed().unwrap());
    let batch = prepare_continuation_expiry(Some(&scheduler), &rows, 2, 8192, &mut ctx)
        .unwrap()
        .unwrap();
    let binding = read_journal_binding(&signed, &fence, &mut ctx).unwrap();
    require_native_finality(binding, &mut ctx).unwrap();
    let baseline = memory.used();
    let linked =
        prepare_link_rows(&batch, binding, root_sequence, previous.text(), &mut ctx).unwrap();
    assert_eq!(linked.sequence, root_sequence + 2);
    let trace = linked.trace(binding, previous.text());
    let first = render_journal_event(&trace.event(0).unwrap(), 1 << 20, &mut ctx).unwrap();
    let second = render_journal_event(&trace.event(1).unwrap(), 1 << 20, &mut ctx).unwrap();
    assert_eq!(first["scheduler_action"], "deactivated");
    assert_eq!(first["wake"]["wake_id"], "first-wake");
    assert!(second.get("wake").is_none());
    assert!(trace.event(2).is_none());
    assert_eq!(first["parent_event_digest"], tail);
    assert_eq!(second["parent_event_digest"], first["event_digest"]);
    for (offset, event) in [first, second].iter().enumerate() {
        let original = &expected.cognition["cognition_journal"]["events"][previous_count + offset];
        assert_eq!(&**event, original);
        let bytes = ctx.canonical_bytes(&**event, 1 << 20).unwrap();
        assert_eq!(
            *bytes,
            oasis7_wasm_abi::encode_canonical_cbor(original).unwrap(),
        );
        let schema = verify_cognition_history_original_record_schema_v1(
            CognitionOriginalCborRequestV1 {
                field: CognitionHistoryFieldV1::JournalEvents,
                id: *blake3::hash(&bytes).as_bytes(),
                bytes: bytes.len() as u64,
            },
            &mut bytes.as_slice(),
            &memory,
            MemoryClass::Ordinary,
            &mut CognitionHistoryCborWorkV1 {
                bytes_remaining: 1 << 20,
                nodes_remaining: 4096,
                source_reads_remaining: 4096,
                key_bytes_remaining: 1 << 20,
                max_depth: 32,
                max_key_bytes: 4096,
            },
            || false,
        )
        .unwrap();
        assert_eq!(
            schema.semantic().sequence(),
            Some(root_sequence + offset as u64 + 1)
        );
    }
    drop(linked);
    assert_eq!(memory.used(), baseline);
}
