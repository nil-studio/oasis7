//! Supplemental frozen-source DATA differential for the old derived-Serde fixture bank.
use super::*;

fn verify_bank_batch(actions: std::collections::VecDeque<ActionEnvelope>, qualification: &[bool]) {
    use oasis7_formal_protocol::{
        incremental_artifacts::OriginalArtifactRefV1,
        incremental_execution::ExecutionWriteV1,
        incremental_state::{
            StateDeltaV1, StateNamespaceV1, StatePageWriter, StateRootV1, StateScanBudget,
        },
        incremental_value::{ValueReadContext, ValueTreeError},
    };
    use oasis7_proto::memory_budget::ReservedValue;
    use oasis7_world_state::{
        incremental_field_member::{MemberRecordLimitsV1, MemberRecordWriteContext},
        incremental_field_read::WorldFieldReadContextV1,
        incremental_pending_action_reference::{
            PendingActionPositionV1, prepare_mixed_pending_action_references_genesis_v1,
        },
        incremental_semantic_key::SemanticKeyBudget,
    };
    use std::collections::VecDeque;

    let dir = Directory::new();
    let memory = MemoryBudget::new(128 << 20, 16 << 20).unwrap();
    let pages =
        IncrementalPageStore::create(&dir.0.join("pages"), memory.clone(), PageCompression::Raw)
            .unwrap();
    let stop = AtomicBool::new(false);
    let mut physical_budget = physical();
    let mut logical_budget = logical();
    let objects = IncrementalObjectStore::create(&pages, &mut physical_budget, &stop).unwrap();
    let mut object_io = ObjectIo {
        physical: &mut physical_budget,
        logical: &mut logical_budget,
        class: MemoryClass::Ordinary,
        cancelled: &stop,
    };
    let mut physical_work = work();
    let mut row_io = physical();
    row_io.reads_remaining = 700_000;
    let mut values = pages.value_session(row_io.clone());
    let mut value_io = logical();
    let mut key_work = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut rows: Vec<ReservedValue<ExecutionWriteV1>> = Vec::new();
    let row_count = actions.len() + 1;
    let mut remaining = row_count as u64;
    prepare_mixed_pending_action_references_genesis_v1(
        &actions,
        &mut MemberRecordWriteContext {
            sink: &mut values,
            memory: &memory,
            io: &mut value_io,
            key_work: &mut key_work,
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 4096,
                payload_bytes: 4096,
                record_bytes: 1 << 20,
            },
            cancelled: || false,
        },
        &mut remaining,
        &mut 200,
        4 << 20,
        &mut |_, action| {
            let mut writer = objects
                .provisional_read_write_session(&mut object_io)
                .unwrap();
            let received = persist_action_original_to_physical_v1(
                action,
                &memory,
                &mut physical_work,
                &mut || false,
                1024,
                &mut writer,
            )
            .map_err(|_| ValueTreeError::Invalid("test physical Action original"))?;
            Ok(OriginalArtifactRefV1 {
                id: received.original_id(),
                byte_len: received.original_bytes(),
            })
        },
        &mut |row| {
            assert_eq!(row.namespace, StateNamespaceV1::Scheduler);
            rows.push(row);
            Ok(())
        },
    )
    .unwrap();
    let expected = actions
        .iter()
        .map(|a| {
            (
                oasis7_wasm_abi::encode_canonical_cbor(a).unwrap(),
                a.action.actor_id().map(str::to_owned),
            )
        })
        .collect::<Vec<_>>();
    drop(actions);
    assert_eq!(remaining, 0);
    assert_eq!(rows.len(), row_count);
    let mut mutations: Vec<_> = rows.iter().map(|r| r.mutation.clone()).collect();
    mutations.sort_by(|a, b| a.key.cmp(&b.key));
    let state = pages
        .state_session(physical(), MemoryClass::Ordinary)
        .unwrap();
    // StatePageWriter accepts only a caller-paid delta; the candidate's
    // physical publication must retain this Ordinary fee until the write.
    let delta_fee = memory.reserve(4 << 20, MemoryClass::Ordinary).unwrap();
    let delta = delta_fee.retain(
        StateDeltaV1::build(
            StateRootV1::empty(StateNamespaceV1::Scheduler).unwrap(),
            mutations,
            &state,
            8 << 20,
        )
        .unwrap(),
    );
    values.put_state_pages(&delta, &memory).unwrap();

    let state = pages.state_session(row_io, MemoryClass::Ordinary).unwrap();
    let values = pages.value_session(physical());
    let mut state_io = logical();
    let mut state_work = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut ctx = WorldFieldReadContextV1 {
        root: &delta.after,
        state: &state,
        values: ValueReadContext {
            source: &values,
            memory: &memory,
            class: MemoryClass::Ordinary,
            io: &mut state_io,
        },
        key_work: &mut state_work,
        semantic_bytes: 4096,
        record_bytes: 1 << 20,
        take_state_error: || None,
        cancelled: || false,
    };
    let mut readonly = objects.original_reader(&mut object_io);
    let before = memory.used();

    let mut scan = StateScanBudget {
        nodes_remaining: 200_000,
        read_bytes_remaining: 512 << 20,
        leaves_remaining: 200,
    };
    for (ordinal, (bytes, actor)) in expected.into_iter().enumerate() {
        let result = read_rooted_pending_action_record_data_v1(
            &mut ctx,
            PendingActionPositionV1 {
                era: 0,
                ordinal: ordinal as u64,
            },
            &mut scan,
            64 << 10,
            &mut work(),
            &mut || false,
            4096,
            &mut readonly,
        )
        .unwrap()
        .unwrap();
        assert_eq!(result.original().as_bytes(), bytes);
        assert_eq!(result.envelope().is_some(), qualification[ordinal]);
        if qualification[ordinal] {
            assert_eq!(result.actor_id(), actor.as_deref());
            assert_eq!(
                oasis7_wasm_abi::encode_canonical_cbor(result.envelope().unwrap()).unwrap(),
                bytes
            );
        }
        drop(result);
        assert_eq!(memory.used(), before);
    }
}

#[test]
fn historical_scalar_bank() {
    const TYPED: &[usize] = &[
        5, 9, 19, 20, 21, 23, 24, 26, 29, 30, 31, 33, 35, 36, 37, 38, 39, 40, 43, 44, 45, 49, 50,
        51, 52, 53, 54, 57, 59, 60, 61, 62, 64, 65, 66, 69, 70, 71, 72, 74, 75, 79, 80, 81, 83, 84,
    ];
    assert_eq!(TYPED.len(), 46);
    let mut source:Vec<Action>=serde_json::from_slice(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../oasis7_agent_api/src/world_action/test_data/action_serde_legacy_v1/action-all-variants-v1.json"))).unwrap();
    assert_eq!(source.len(), 90);
    let mut quals: Vec<_> = (1..=source.len()).map(|i| TYPED.contains(&i)).collect();
    let present:Vec<Action>=serde_json::from_slice(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../oasis7_agent_api/src/world_action/test_data/action_serde_legacy_v1/action-optional-present-v1.json"))).unwrap();
    assert_eq!(present.len(), 4);
    source.extend(present);
    quals.extend([true, true, false, true]);
    let mut batches = source.into_iter().enumerate();
    for q in quals.chunks(3) {
        let batch = batches
            .by_ref()
            .take(q.len())
            .map(|(i, action)| ActionEnvelope {
                id: i as u64 + 1,
                action,
                governance_authorization: None,
                committed_recipe_origin: None,
            })
            .collect();
        verify_bank_batch(batch, q);
    }
    println!("physical rows=94 typed_base=46 typed_optional=3 legacy_base=44 legacy_optional=1");
}
