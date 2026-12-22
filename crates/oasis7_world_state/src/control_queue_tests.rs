use super::*;
use crate::control_page_cbor::tests::{Pages, effects, limits, parent};
use oasis7_formal_protocol::incremental_execution::{ExecutionError, ExecutionTransaction};
use std::sync::{Arc, atomic::Ordering};
fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000_000,
        read_bytes_remaining: 32 << 30,
        write_bytes_remaining: 32 << 30,
    }
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 4_000_000_000,
        bytes_remaining: 64 << 30,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    }
}
fn initial(pages: &Pages, records: &VecDeque<EffectIntent>) -> RootSetV1 {
    let mut quota = io();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut quota, work(), 1_000_000, || false).unwrap();
    bootstrap_control_queue(
        &RootSetV1::empty("queue".into(), [9; 32]).unwrap(),
        ControlQueueInput::Effects(records),
        pages,
        &mut pages.clone(),
        &mut ctx,
    )
    .unwrap()
    .clone()
}
fn commit(
    pages: &Pages,
    roots: RootSetV1,
    edits: Vec<ControlQueueEdit<'_>>,
) -> (RootSetV1, Vec<Option<ControlQueueLocator>>) {
    let base = parent(roots);
    let live = base.fence().unwrap();
    let mut tx =
        ExecutionTransaction::begin(base, [6; 32], pages, &pages.memory, limits()).unwrap();
    let mut quota = io();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut quota, work(), 10_000, || false).unwrap();
    let mut output = Vec::new();
    for edit in edits {
        output
            .push(edit_control_queue(&mut tx, pages, &mut pages.clone(), &mut ctx, edit).unwrap());
    }
    let guard = tx.guard();
    let sealed = tx.seal(&guard, &live, 1).unwrap();
    for n in &sealed.new_nodes {
        let charge = pages
            .memory
            .reserve(n.bytes.len(), MemoryClass::Ordinary)
            .unwrap();
        pages
            .clone()
            .put_node(
                *blake3::hash(&n.bytes).as_bytes(),
                charge.retain(n.bytes.clone()),
            )
            .unwrap();
    }
    (sealed.record.after.clone(), output)
}
fn view(pages: &Pages, roots: RootSetV1) -> SnapshotView<Pages> {
    SnapshotView::new(Arc::new(roots), Arc::new(pages.clone())).unwrap()
}
fn read(pages: &Pages, roots: RootSetV1) -> (Vec<Vec<u8>>, Vec<ControlQueueLocator>) {
    let view = view(pages, roots);
    let mut quota = io();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut quota, work(), 100_000, || false).unwrap();
    let mut cursor = view
        .open_control_queue(ControlFamilyV1::PendingEffects, &mut ctx)
        .unwrap();
    let (mut bytes, mut locs) = (Vec::new(), Vec::new());
    while let Some(page) = view.next_control_queue_page(&mut cursor, &mut ctx).unwrap() {
        for loc in page.locators() {
            let mut b = Vec::new();
            let done = view
                .stream_control_queue_record(&page, &loc, &mut ctx, &mut b)
                .unwrap();
            assert_eq!(done.byte_len(), b.len() as u64);
            bytes.push(b);
            locs.push(loc)
        }
    }
    (bytes, locs)
}
#[test]
fn bootstrap_and_sparse_edits_preserve_order_originals_and_old_snapshots() {
    let memory = MemoryBudget::new(128 << 20, 1 << 20).unwrap();
    {
        let pages = Pages::new(&memory);
        let mut records = effects(65, 2);
        records[32].params = serde_json::json!({"large":"x".repeat(300<<10),"float":1.25});
        let roots = initial(&pages, &records);
        let (before, locs) = read(&pages, roots.clone());
        assert_eq!(
            before,
            records
                .iter()
                .map(|r| oasis7_wasm_abi::encode_canonical_cbor(r).unwrap())
                .collect::<Vec<_>>()
        );
        let untouched = roots
            .state_root(ControlFamilyV1::PendingEffects.namespace())
            .get(&key(ControlFamilyV1::PendingEffects, Some(1)), &pages)
            .unwrap();
        let extra = effects(1, 7).pop_front().unwrap();
        let (after, _) = commit(
            &pages,
            roots.clone(),
            vec![
                ControlQueueEdit::Remove(&locs[10]),
                ControlQueueEdit::PopFront(ControlFamilyV1::PendingEffects),
                ControlQueueEdit::AppendEffect(&extra),
            ],
        );
        assert_eq!(
            after
                .state_root(ControlFamilyV1::PendingEffects.namespace())
                .get(&key(ControlFamilyV1::PendingEffects, Some(1)), &pages)
                .unwrap(),
            untouched
        );
        let mut expected = before.clone();
        expected.remove(10);
        expected.remove(0);
        expected.push(oasis7_wasm_abi::encode_canonical_cbor(&extra).unwrap());
        assert_eq!(read(&pages, after).0, expected);
        assert_eq!(read(&pages, roots).0, before);
    }
    assert_eq!(memory.used(), 0);
}
#[test]
fn same_transaction_prefix_and_identical_bytes_do_not_revive_a_locator() {
    let memory = MemoryBudget::new(64 << 20, 1 << 20).unwrap();
    let pages = Pages::new(&memory);
    let roots = initial(&pages, &effects(1, 1));
    let base = parent(roots);
    let live = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [6; 32], &pages, &memory, limits()).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1000, || false).unwrap();
    let record = effects(1, 2).pop_front().unwrap();
    let first = edit_control_queue(
        &mut tx,
        &pages,
        &mut pages.clone(),
        &mut ctx,
        ControlQueueEdit::AppendEffect(&record),
    )
    .unwrap()
    .unwrap();
    edit_control_queue(
        &mut tx,
        &pages,
        &mut pages.clone(),
        &mut ctx,
        ControlQueueEdit::Remove(&first),
    )
    .unwrap();
    let second = edit_control_queue(
        &mut tx,
        &pages,
        &mut pages.clone(),
        &mut ctx,
        ControlQueueEdit::AppendEffect(&record),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        (first.page, first.slot, first.hash),
        (second.page, second.slot, second.hash)
    );
    assert_ne!(first.sequence, second.sequence);
    assert_control_queue_err(
        edit_control_queue(
            &mut tx,
            &pages,
            &mut pages.clone(),
            &mut ctx,
            ControlQueueEdit::Remove(&first),
        ),
        "edit_control_queue( &mut tx, &pages, &mut pages.clone(), &mut ctx, Contr",
    );
    assert!(ctx.is_poisoned());
    let guard = tx.guard();
    assert!(matches!(
        tx.seal(&guard, &live, 1),
        Err(ExecutionError::Aborted)
    ));
}
#[test]
fn empty_page_unlinking_front_middle_tail_and_empty_transition_are_complete() {
    let memory = MemoryBudget::new(128 << 20, 1 << 20).unwrap();
    let pages = Pages::new(&memory);
    let mut roots = initial(&pages, &effects(65, 0));
    for original in [32usize, 0, 64] {
        let (_, locs) = read(&pages, roots.clone());
        let selected: Vec<_> = locs
            .into_iter()
            .filter(|v| v.sequence / 32 == original as u64 / 32)
            .collect();
        let edits = selected.iter().map(ControlQueueEdit::Remove).collect();
        roots = commit(&pages, roots, edits).0;
    }
    assert!(read(&pages, roots.clone()).0.is_empty());
    assert_eq!(
        roots
            .state_root(ControlFamilyV1::PendingEffects.namespace())
            .leaf_count,
        1
    );
}
#[test]
fn private_bootstrap_exceeds_one_transaction_without_fictitious_ticks_and_small_delta_is_bounded() {
    let memory = MemoryBudget::new(512 << 20, 1 << 20).unwrap();
    let pages = Pages::new(&memory);
    let _index = memory.reserve(64 << 20, MemoryClass::Ordinary).unwrap();
    let _input = memory.reserve(32 << 20, MemoryClass::Ordinary).unwrap();
    let records = effects(32 * 1024 + 1, 0);
    let roots = initial(&pages, &records);
    assert_eq!(roots.height, 0);
    assert_eq!(roots.simulation_tick, 0);
    let namespace = roots.state_root(ControlFamilyV1::PendingEffects.namespace());
    assert_eq!(namespace.leaf_count, 1026);
    let first = namespace
        .get(&key(ControlFamilyV1::PendingEffects, Some(0)), &pages)
        .unwrap();
    let before = pages.reads.load(Ordering::SeqCst);
    let added = effects(1, 3).pop_front().unwrap();
    let (next, _) = commit(&pages, roots, vec![ControlQueueEdit::AppendEffect(&added)]);
    assert!(pages.reads.load(Ordering::SeqCst) - before < 3000);
    assert_eq!(
        next.state_root(ControlFamilyV1::PendingEffects.namespace())
            .get(&key(ControlFamilyV1::PendingEffects, Some(0)), &pages)
            .unwrap(),
        first
    );
}

#[test]
fn retained_locators_survive_unrelated_commits_but_not_foreign_queue_births() {
    let memory = MemoryBudget::new(64 << 20, 1 << 20).unwrap();
    let pages = Pages::new(&memory);
    let roots = initial(&pages, &effects(33, 0));
    let (originals, mut locs) = read(&pages, roots.clone());
    let encoded = oasis7_wasm_abi::encode_canonical_cbor(&locs[0]).unwrap();
    let restored: ControlQueueLocator = serde_cbor::from_slice(&encoded).unwrap();
    assert_eq!(restored, locs[0]);
    locs[0] = restored;
    let added = effects(1, 5).pop_front().unwrap();
    let next = commit(&pages, roots, vec![ControlQueueEdit::AppendEffect(&added)]).0;
    let after = commit(&pages, next, vec![ControlQueueEdit::Remove(&locs[0])]).0;
    assert_eq!(read(&pages, after).0[0], originals[1]);
    let foreign = RootSetV1::empty("other-world".into(), [8; 32]).unwrap();
    let base = parent(foreign);
    let live = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [6; 32], &pages, &memory, limits()).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    edit_control_queue(
        &mut tx,
        &pages,
        &mut pages.clone(),
        &mut ctx,
        ControlQueueEdit::AppendEffect(&added),
    )
    .unwrap();
    assert_control_queue_err(
        edit_control_queue(
            &mut tx,
            &pages,
            &mut pages.clone(),
            &mut ctx,
            ControlQueueEdit::Remove(&locs[0]),
        ),
        "edit_control_queue( &mut tx, &pages, &mut pages.clone(), &mut ctx, Contr",
    );
    let guard = tx.guard();
    assert!(matches!(
        tx.seal(&guard, &live, 1),
        Err(ExecutionError::Aborted)
    ));
}
#[test]
fn action_family_original_bytes_and_sparse_prefix_use_the_existing_abi() {
    let memory = MemoryBudget::new(64 << 20, 1 << 20).unwrap();
    let pages = Pages::new(&memory);
    let action = ActionEnvelope {
        governance_authorization: None,
        committed_recipe_origin: None,
        id: u64::MAX,
        action: crate::events::Action::BodyAction {
            agent_id: "actor".into(),
            kind: "body".into(),
            payload: serde_json::json!({"float": 2.5}),
        },
    };
    let roots = RootSetV1::empty("actions".into(), [9; 32]).unwrap();
    let (roots, _) = commit(&pages, roots, vec![ControlQueueEdit::AppendAction(&action)]);
    let snapshot = view(&pages, roots);
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    let page = snapshot
        .read_control_queue_page(ControlFamilyV1::PendingActions, 0, &mut ctx)
        .unwrap();
    let loc = page.locators().next().unwrap();
    let mut bytes = Vec::new();
    snapshot
        .stream_control_queue_record(&page, &loc, &mut ctx, &mut bytes)
        .unwrap();
    assert_eq!(
        bytes,
        oasis7_wasm_abi::encode_canonical_cbor(&action).unwrap()
    );
    assert_eq!(
        snapshot
            .roots()
            .state_root(ControlFamilyV1::PendingEffects.namespace())
            .leaf_count,
        0
    );
}
#[test]
fn prefix_failure_and_entry_cancel_or_panic_are_sticky_and_cannot_seal() {
    use std::cell::Cell;
    for mode in 0..4 {
        let memory = MemoryBudget::new(64 << 20, 1 << 20).unwrap();
        {
            let pages = Pages::new(&memory);
            let base = parent(initial(&pages, &effects(2, 0)));
            let live = base.fence().unwrap();
            let mut tx =
                ExecutionTransaction::begin(base, [6; 32], &pages, &memory, limits()).unwrap();
            let mut quota = io();
            let armed = Cell::new(false);
            let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1000, || {
                let fire = armed.replace(false);
                assert!(!(mode == 3 && fire), "entry panic");
                fire
            })
            .unwrap();
            let added = effects(1, 1).pop_front().unwrap();
            edit_control_queue(
                &mut tx,
                &pages,
                &mut pages.clone(),
                &mut ctx,
                ControlQueueEdit::AppendEffect(&added),
            )
            .unwrap();
            match mode {
                0 => ctx.io.nodes_remaining = 0,
                1 => ctx.io.read_bytes_remaining = 0,
                _ => armed.set(true),
            }
            let before = pages.reads.load(Ordering::SeqCst);
            let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                edit_control_queue(
                    &mut tx,
                    &pages,
                    &mut pages.clone(),
                    &mut ctx,
                    ControlQueueEdit::AppendEffect(&added),
                )
            }));
            assert!(matches!(failed, Err(_) | Ok(Err(_))));
            assert!(ctx.is_poisoned());
            assert_eq!(pages.reads.load(Ordering::SeqCst), before);
            assert_control_queue_err(
                edit_control_queue(
                    &mut tx,
                    &pages,
                    &mut pages.clone(),
                    &mut ctx,
                    ControlQueueEdit::PopFront(ControlFamilyV1::PendingEffects),
                ),
                "edit_control_queue( &mut tx, &pages, &mut pages.clone(), &mut ctx, Contr",
            );
            let guard = tx.guard();
            assert!(matches!(
                tx.seal(&guard, &live, 1),
                Err(ExecutionError::Aborted)
            ));
        }
        assert_eq!(memory.used(), 0);
    }
}
#[test]
fn cursor_failed_by_wrong_snapshot_is_sticky_even_with_a_fresh_context() {
    let memory = MemoryBudget::new(64 << 20, 1 << 20).unwrap();
    let pages = Pages::new(&memory);
    let old = initial(&pages, &effects(2, 0));
    let added = effects(1, 1).pop_front().unwrap();
    let new = commit(
        &pages,
        old.clone(),
        vec![ControlQueueEdit::AppendEffect(&added)],
    )
    .0;
    let old = view(&pages, old);
    let new = view(&pages, new);
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    let mut cursor = old
        .open_control_queue(ControlFamilyV1::PendingEffects, &mut ctx)
        .unwrap();
    assert_control_queue_err(
        new.next_control_queue_page(&mut cursor, &mut ctx),
        "new.next_control_queue_page(&mut cursor, &mut ctx)",
    );
    drop(ctx);
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    assert_control_queue_err(
        old.next_control_queue_page(&mut cursor, &mut ctx),
        "old.next_control_queue_page(&mut cursor, &mut ctx)",
    );
    assert!(ctx.is_poisoned());
}

fn altered_page(pages: &Pages, roots: RootSetV1, bytes: &[u8]) -> RootSetV1 {
    let mut sink = pages.clone();
    let mut quota = io();
    let mut writer = ValueStreamWriter::new(
        &mut sink,
        &pages.memory,
        &mut quota,
        bytes.len() as u64,
        || false,
    )
    .unwrap();
    writer.write_all(bytes).unwrap();
    let id = writer.finish().unwrap().digest().unwrap();
    let base = parent(roots);
    let live = base.fence().unwrap();
    let mut tx =
        ExecutionTransaction::begin(base, [6; 32], pages, &pages.memory, limits()).unwrap();
    tx.write(
        ControlFamilyV1::PendingEffects.namespace(),
        &key(ControlFamilyV1::PendingEffects, Some(0)),
        Some(id),
    )
    .unwrap();
    let guard = tx.guard();
    let sealed = tx.seal(&guard, &live, 1).unwrap();
    for n in &sealed.new_nodes {
        let charge = pages
            .memory
            .reserve(n.bytes.len(), MemoryClass::Ordinary)
            .unwrap();
        pages
            .clone()
            .put_node(
                *blake3::hash(&n.bytes).as_bytes(),
                charge.retain(n.bytes.clone()),
            )
            .unwrap();
    }
    sealed.record.after.clone()
}
#[test]
fn rooted_metadata_damage_is_rejected_and_raw_damage_never_returns_completion() {
    let memory = MemoryBudget::new(128 << 20, 1 << 20).unwrap();
    let pages = Pages::new(&memory);
    let records = effects(2, 0);
    let roots = initial(&pages, &records);
    let snapshot = view(&pages, roots.clone());
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    let page = snapshot
        .read_control_queue_page(ControlFamilyV1::PendingEffects, 0, &mut ctx)
        .unwrap();
    let original: Vec<_> = records
        .iter()
        .flat_map(|r| oasis7_wasm_abi::encode_canonical_cbor(r).unwrap())
        .collect();
    for mode in 0..15 {
        let mut meta = page.meta.clone();
        let mut raw = original.clone();
        match mode {
            0 => meta.version = 1,
            1 => meta.family = 1,
            2 => meta.page = 1,
            3 => meta.prev = Some(0),
            4 => meta.next = Some(0),
            5 => meta.mask = 0,
            6 => meta.rows[0].offset = 1,
            7 => meta.rows[0].len = 0,
            8 => meta.rows[1].slot = meta.rows[0].slot,
            9 => meta.rows[1].sequence = meta.rows[0].sequence,
            10 => meta.payload_len += 1,
            14 => raw[0] ^= 1,
            _ => {}
        }
        let mut encoded = oasis7_wasm_abi::encode_canonical_cbor(&meta).unwrap();
        if mode == 11 || mode == 12 {
            let mut value: serde_cbor::Value = serde_cbor::from_slice(&encoded).unwrap();
            let serde_cbor::Value::Map(ref mut map) = value else {
                panic!("metadata map")
            };
            map.insert(
                serde_cbor::Value::Text(if mode == 11 { "unknown" } else { "version" }.into()),
                if mode == 11 {
                    serde_cbor::Value::Integer(1)
                } else {
                    serde_cbor::Value::Float(2.5)
                },
            );
            encoded = oasis7_wasm_abi::encode_canonical_cbor(&value).unwrap();
        }
        if mode == 13 {
            encoded[0] = 0xbf;
            encoded.push(0xff);
        }
        let mut bytes = vec![0x83];
        bytes.extend(argument(0, encoded.len() as u64));
        bytes.extend(encoded);
        bytes.extend(argument(2, raw.len() as u64));
        bytes.extend(raw);
        let changed = view(&pages, altered_page(&pages, roots.clone(), &bytes));
        let mut quota = io();
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
        let result = changed.read_control_queue_page(ControlFamilyV1::PendingEffects, 0, &mut ctx);
        if mode == 14 {
            let loaded = result.unwrap();
            let loc = loaded.locators().next().unwrap();
            let mut provisional = Vec::new();
            assert_control_queue_err(
                changed.stream_control_queue_record(&loaded, &loc, &mut ctx, &mut provisional),
                "changed .stream_control_queue_record(&loaded, &loc, &mut ctx, &mut provi",
            );
            assert!(!provisional.is_empty());
        } else {
            assert_control_queue_err(result, &format!("damage {mode}"));
        }
        assert!(ctx.is_poisoned());
    }
}
#[test]
fn provisional_sink_failures_never_escape_a_bootstrap_candidate_and_drop_releases_all() {
    struct Broken;
    impl ValueNodeWriter for Broken {
        fn put_node(
            &mut self,
            _: [u8; 32],
            _: ReservedValue<Vec<u8>>,
        ) -> std::result::Result<(), ValueTreeError> {
            Err(ValueTreeError::Invalid("injected sink failure"))
        }
    }
    let memory = MemoryBudget::new(64 << 20, 1 << 20).unwrap();
    {
        let pages = Pages::new(&memory);
        let empty = RootSetV1::empty("failed-candidate".into(), [9; 32]).unwrap();
        let before = empty.digest().unwrap();
        let mut quota = io();
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
        let records = effects(33, 0);
        assert_control_queue_err(
            bootstrap_control_queue(
                &empty,
                ControlQueueInput::Effects(&records),
                &pages,
                &mut Broken,
                &mut ctx,
            ),
            "bootstrap_control_queue( &empty, ControlQueueInput::Effects(&records), &",
        );
        assert!(ctx.is_poisoned());
        assert_eq!(empty.digest().unwrap(), before);
        assert_eq!(pages.nodes.lock().unwrap().len(), 0);
        assert_control_queue_err(
            bootstrap_control_queue(
                &empty,
                ControlQueueInput::Effects(&records),
                &pages,
                &mut pages.clone(),
                &mut ctx,
            ),
            "bootstrap_control_queue( &empty, ControlQueueInput::Effects(&records), &",
        );
    }
    assert_eq!(memory.used(), 0);
}

#[test]
fn persisted_locator_is_closed_bounded_data_and_consumed_by_the_real_stream() {
    let memory = MemoryBudget::new(64 << 20, 1 << 20).unwrap();
    let pages = Pages::new(&memory);
    let roots = initial(&pages, &effects(1, 0));
    let snapshot = view(&pages, roots);
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    let page = snapshot
        .read_control_queue_page(ControlFamilyV1::PendingEffects, 0, &mut ctx)
        .unwrap();
    let locator = page.locators().next().unwrap();
    let bytes = oasis7_wasm_abi::encode_canonical_cbor(&locator).unwrap();
    let restored: ControlQueueLocator = serde_cbor::from_slice(&bytes).unwrap();
    assert_eq!(
        bytes,
        oasis7_wasm_abi::encode_canonical_cbor(&restored).unwrap()
    );
    let mut output = Vec::new();
    snapshot
        .stream_control_queue_record(&page, &restored, &mut ctx, &mut output)
        .unwrap();
    assert_eq!(
        output,
        oasis7_wasm_abi::encode_canonical_cbor(&effects(1, 0)[0]).unwrap()
    );
    for (name, value) in [
        ("unknown", serde_cbor::Value::Integer(1)),
        ("family", serde_cbor::Value::Integer(3)),
        ("slot", serde_cbor::Value::Integer(32)),
        (
            "scope",
            serde_cbor::Value::Array(vec![serde_cbor::Value::Integer(0); 31]),
        ),
        (
            "hash",
            serde_cbor::Value::Array(vec![serde_cbor::Value::Integer(0); 33]),
        ),
    ] {
        let mut wire: serde_cbor::Value = serde_cbor::from_slice(&bytes).unwrap();
        let serde_cbor::Value::Map(ref mut fields) = wire else {
            panic!("locator map")
        };
        fields.insert(serde_cbor::Value::Text(name.into()), value);
        let changed = oasis7_wasm_abi::encode_canonical_cbor(&wire).unwrap();
        assert_control_queue_err(
            serde_cbor::from_slice::<ControlQueueLocator>(&changed),
            &format!("case {name}"),
        );
    }
}

fn assert_control_queue_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected control queue rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
