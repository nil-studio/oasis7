//! Cross-crate regression of the actual Proto frame, not a production reader.
//! C1 #8336 replaces the local sample with the real shared seed consumer.
use super::*;
use oasis7_agent_api::world_action::{Action, GeoPos};
use oasis7_proto::budgeted_cbor::{CborSpan, DecodeError, DecodeFrame, decode_budgeted_cbor_root};
use oasis7_proto::memory_budget::PaidValue;

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000,
        bytes_remaining: 1 << 20,
        max_depth: 16,
        max_map_keys: 16,
        max_key_bytes: 128,
    }
}

fn expected() -> ActionEnvelope {
    ActionEnvelope {
        governance_authorization: None,
        committed_recipe_origin: None,
        id: 7,
        action: Action::MoveAgent {
            agent_id: "agent-1".into(),
            to: GeoPos::new(10, -20, 30),
        },
    }
}

type FrameResult<T> = std::result::Result<T, DecodeError>;

fn build(frame: &mut DecodeFrame<'_, '_>, span: CborSpan) -> FrameResult<ActionEnvelope> {
    // The persisted root remains local. Use actual Proto frame operations,
    // not the retired Client API sample decoder or a naked child escape.
    let [id, action] = frame.fields(span, ["id", "action"], None, 0)?;
    let id = frame.integer(id.ok_or(DecodeError::Invalid)?, 1)?;
    let (tag, data, depth) = frame.tag(
        action.ok_or(DecodeError::Invalid)?,
        "adjacent",
        "type",
        "data",
        1,
        None,
    )?;
    frame.comparisons(1, tag.0.len())?;
    if tag.0 != "MoveAgent" {
        return Err(DecodeError::Invalid);
    }
    let [agent, to] = frame.fields(
        data.ok_or(DecodeError::Invalid)?,
        ["agent_id", "to"],
        None,
        depth,
    )?;
    let agent_id = frame.string(agent.ok_or(DecodeError::Invalid)?, depth + 1)?;
    let [x, y, z] = frame.fields(
        to.ok_or(DecodeError::Invalid)?,
        ["x_cm", "y_cm", "z_cm"],
        None,
        depth + 1,
    )?;
    let x = frame.integer(x.ok_or(DecodeError::Invalid)?, depth + 2)?;
    let y = frame.integer(y.ok_or(DecodeError::Invalid)?, depth + 2)?;
    let z = frame.integer(z.ok_or(DecodeError::Invalid)?, depth + 2)?;
    Ok(ActionEnvelope {
        governance_authorization: None,
        committed_recipe_origin: None,
        id,
        action: Action::MoveAgent {
            agent_id,
            to: GeoPos::new(x, y, z),
        },
    })
}

fn wrong_after_build(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
) -> FrameResult<ActionEnvelope> {
    let mut value = build(frame, span)?;
    value.id += 1;
    Ok(value)
}

fn fail_after_build(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
) -> FrameResult<ActionEnvelope> {
    let _value = build(frame, span)?;
    Err(DecodeError::Invalid)
}

fn panic_after_build(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
) -> FrameResult<ActionEnvelope> {
    let _value = build(frame, span)?;
    panic!("pilot root unwind");
}

type Build = fn(&mut DecodeFrame<'_, '_>, CborSpan) -> FrameResult<ActionEnvelope>;

fn decode_root(
    raw: &ReservedValue<Vec<u8>>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    build: Build,
) -> FrameResult<PaidValue<ActionEnvelope>> {
    if !raw.uses_budget(memory) || raw.reserved_bytes() < raw.capacity() {
        return Err(DecodeError::Invalid);
    }
    decode_budgeted_cbor_root(
        raw,
        memory,
        work,
        cancelled,
        std::mem::size_of::<ActionEnvelope>() + "agent-1".len(),
        build,
    )
}

fn read<C: FnMut() -> bool>(
    raw: &ReservedValue<Vec<u8>>,
    ctx: &mut ControlPageContext<'_, C>,
    build: Build,
) -> Result<PaidValue<ActionEnvelope>> {
    ctx.run(|ctx| {
        ctx.operation()?;
        action_reader::qualify_allocations()?;
        let cancelled = &ctx.0.cancelled;
        decode_root(
            raw,
            ctx.0.memory,
            ctx.0.work.as_mut().ok_or(ControlPageError::Poisoned)?,
            &mut || (cancelled.borrow_mut())(),
            build,
        )
        .map_err(|error| match error {
            DecodeError::Cancelled => ValueTreeError::Cancelled.into(),
            DecodeError::Work => ValueTreeError::ResourceLimited("pilot work").into(),
            DecodeError::CompareResource => ValueTreeError::ResourceLimited("pilot compare").into(),
            _ => ControlPageError::Invalid("cross-crate pilot"),
        })
    })
}

fn charged_raw(memory: &MemoryBudget, bytes: &[u8]) -> Result<ReservedValue<Vec<u8>>> {
    let charge = memory.reserve(bytes.len(), MemoryClass::Ordinary)?;
    let mut raw = Vec::new();
    raw.try_reserve_exact(bytes.len())
        .map_err(|_| ControlPageError::Invalid("pilot raw allocation"))?;
    if raw.capacity() != bytes.len() {
        return Err(ControlPageError::Invalid("pilot raw capacity"));
    }
    raw.extend_from_slice(bytes);
    Ok(charge.retain(raw))
}

fn wire() -> Vec<u8> {
    oasis7_wasm_abi::encode_canonical_cbor(&expected()).unwrap()
}

#[test]
fn actual_envelope_and_shared_action_preserve_one_pool_and_bytes() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let bytes = wire();
    let raw = charged_raw(&memory, &bytes).unwrap();
    let mut io = tests::io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 2, || false).unwrap();
    let before = memory.used();
    let decoded = read(&raw, &mut ctx, build).unwrap();
    assert_eq!(decoded.value(), &expected());
    assert!(decoded.uses_budget(&memory));
    assert_eq!(
        decoded.reserved_bytes(),
        std::mem::size_of::<ActionEnvelope>() + "agent-1".len()
    );
    assert_eq!(memory.used(), before + decoded.reserved_bytes());
    assert_eq!(
        oasis7_wasm_abi::encode_canonical_cbor(decoded.value()).unwrap(),
        bytes
    );
    let remaining = ctx.work.as_ref().unwrap().bytes_remaining;
    assert!(remaining < work().bytes_remaining);
    drop(decoded);
    assert_eq!(memory.used(), before);
    let decoded_again = read(&raw, &mut ctx, build).unwrap();
    assert!(ctx.work.as_ref().unwrap().bytes_remaining < remaining);
    drop(decoded_again);
    drop(ctx);
    drop(raw);
    assert_eq!(memory.used(), 0);
}

#[test]
fn actual_root_rejection_and_unwind_preserve_caller_charge_and_poison() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let raw = charged_raw(&memory, &wire()).unwrap();
    for builder in [fail_after_build as Build, panic_after_build as Build] {
        let mut io = tests::io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 2, || false).unwrap();
        let before = memory.used();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            read(&raw, &mut ctx, builder)
        }));
        assert!(result.is_err() || result.unwrap().is_err());
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), before);
        assert!(matches!(
            read(&raw, &mut ctx, build),
            Err(ControlPageError::Poisoned)
        ));
    }
    drop(raw);
    assert_eq!(memory.used(), 0);
}

#[test]
fn actual_root_rejects_foreign_raw_and_compare_mismatch() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    let raw = charged_raw(&foreign, &wire()).unwrap();
    let mut io = tests::io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1, || false).unwrap();
    let before = memory.used();
    assert!(read(&raw, &mut ctx, build).is_err());
    assert_eq!(memory.used(), before);
    assert!(ctx.is_poisoned());
    drop(ctx);
    drop(raw);
    assert_eq!(foreign.used(), 0);

    // Independently exercise the final comparator: the raw original is
    // canonical and the trusted builder consumes every byte, but returns
    // a different typed id. Preflight cannot reject this case for us.
    let raw = charged_raw(&memory, &wire()).unwrap();
    let mut allowance = work();
    let before = memory.used();
    assert!(matches!(
        decode_root(
            &raw,
            &memory,
            &mut allowance,
            &mut || false,
            wrong_after_build
        ),
        Err(DecodeError::Verify)
    ));
    assert_eq!(memory.used(), before);
    let mut io = tests::io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1, || false).unwrap();
    let before = memory.used();
    assert!(read(&raw, &mut ctx, wrong_after_build).is_err());
    assert!(ctx.is_poisoned());
    assert_eq!(memory.used(), before);
    drop(ctx);
    drop(raw);
    assert_eq!(memory.used(), 0);

    // A nonminimal encoding must also fail closed, whether at preflight
    // or at the final canonical comparison.
    let mut bytes = wire();
    let id = bytes.windows(4).position(|w| w == b"\x62id\x07").unwrap() + 3;
    bytes.splice(id..id + 1, [0x18, 0x07]);
    let raw = charged_raw(&memory, &bytes).unwrap();
    let mut io = tests::io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1, || false).unwrap();
    let before = memory.used();
    assert!(read(&raw, &mut ctx, build).is_err());
    assert!(ctx.is_poisoned());
    assert_eq!(memory.used(), before);
    drop(ctx);
    drop(raw);
    assert_eq!(memory.used(), 0);
}

fn attempt(limit: usize, bytes: &[u8]) -> bool {
    let memory = MemoryBudget::new(limit, 0).unwrap();
    let result = (|| {
        let raw = charged_raw(&memory, bytes)?;
        let mut io = tests::io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1, || false)?;
        let root = read(&raw, &mut ctx, build)?;
        assert_eq!(root.value(), &expected());
        Ok::<(), ControlPageError>(())
    })();
    assert_eq!(memory.used(), 0);
    result.is_ok()
}

#[test]
fn actual_raw_typed_compare_peak_is_exact_and_continuous() {
    let bytes = wire();
    let mut lo = 0;
    let mut hi = 1 << 20;
    assert!(attempt(hi, &bytes));
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if attempt(mid, &bytes) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    assert!(hi > 1024 + bytes.len() + std::mem::size_of::<ActionEnvelope>() + "agent-1".len());
    assert!(attempt(hi, &bytes));
    assert!(!attempt(hi - 1, &bytes));
}

fn snapshot(memory: &MemoryBudget) -> crate::snapshot_view::SnapshotView<tests::Pages> {
    use oasis7_formal_protocol::incremental_execution::RootSetV1;
    use std::sync::Arc;

    let store = tests::Pages::new(memory);
    let parent = tests::parent(RootSetV1::empty("pilot".into(), [9; 32]).unwrap());
    let live = parent.fence().unwrap();
    let mut tx =
        ExecutionTransaction::begin(parent, [6; 32], &store, memory, tests::limits()).unwrap();
    let mut sink = store.clone();
    let mut io = tests::io();
    let mut ctx =
        ControlPageContext::new(memory, &mut io, tests::work(), 10_000, || false).unwrap();
    capture_pending_actions(
        &mut tx,
        &store,
        &mut sink,
        &mut ctx,
        &VecDeque::from([expected()]),
    )
    .unwrap();
    let guard = tx.guard();
    let sealed = tx.seal(&guard, &live, 1).unwrap();
    for node in &sealed.new_nodes {
        let bytes = node.bytes.clone();
        let value = memory
            .reserve(bytes.len(), MemoryClass::Ordinary)
            .unwrap()
            .retain(bytes);
        sink.put_node(
            *blake3::Hash::from_hex(&node.digest).unwrap().as_bytes(),
            value,
        )
        .unwrap();
    }
    crate::snapshot_view::SnapshotView::new(Arc::new(sealed.record.after.clone()), Arc::new(store))
        .unwrap()
}

#[test]
fn actual_control_page_io_and_shared_root_use_one_caller_context() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let view = snapshot(&memory);
    let mut io = tests::io();
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, tests::work(), 10_000, || false).unwrap();
    let initial_nodes = ctx.io.nodes_remaining;
    let initial_read = ctx.io.read_bytes_remaining;
    let page = view
        .read_control_page(ControlFamilyV1::PendingActions, 0, &mut ctx)
        .unwrap();
    let expected_bytes = wire();
    // Charge the exact buffer before allocation, then stream into a bounded
    // slice. The stream cannot enlarge the retained raw owner.
    let charge = memory
        .reserve(expected_bytes.len(), MemoryClass::Ordinary)
        .unwrap();
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(expected_bytes.len()).unwrap();
    assert_eq!(bytes.capacity(), expected_bytes.len());
    bytes.resize(expected_bytes.len(), 0);
    let mut cursor = std::io::Cursor::new(bytes.as_mut_slice());
    let completion = view
        .stream_control_record(&page, 0, &mut ctx, &mut cursor)
        .unwrap();
    assert_eq!(cursor.position(), expected_bytes.len() as u64);
    assert_eq!(completion.byte_len(), expected_bytes.len() as u64);
    assert_eq!(
        completion.blake3(),
        *blake3::hash(&expected_bytes).as_bytes()
    );
    assert_eq!(bytes, expected_bytes);
    assert!(ctx.io.nodes_remaining < initial_nodes);
    assert!(ctx.io.read_bytes_remaining < initial_read);
    let nodes_after_raw = ctx.io.nodes_remaining;
    let bytes_after_raw = ctx.io.read_bytes_remaining;
    let work_after_raw = ctx.work.as_ref().unwrap().bytes_remaining;
    let raw = charge.retain(bytes);
    let result = read(&raw, &mut ctx, build).unwrap();
    assert_eq!(result.value(), &expected());
    assert_eq!(ctx.io.nodes_remaining, nodes_after_raw);
    assert_eq!(ctx.io.read_bytes_remaining, bytes_after_raw);
    assert!(ctx.work.as_ref().unwrap().bytes_remaining < work_after_raw);
    let old = view
        .read_action_original(&page, 0, expected_bytes.len(), &mut ctx)
        .unwrap();
    assert_eq!(&*old, result.value());
    assert!(ctx.io.nodes_remaining < nodes_after_raw);
    drop((old, result, raw, page, ctx, view));
    assert_eq!(memory.used(), 0);
}

#[test]
fn actual_root_cancellation_and_work_difference_one_are_fatal() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let raw = charged_raw(&memory, &wire()).unwrap();
    let mut io = tests::io();
    let polls = std::cell::Cell::new(0);
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1, || {
        polls.set(polls.get() + 1);
        false
    })
    .unwrap();
    drop(read(&raw, &mut ctx, build).unwrap());
    let used_bytes = work().bytes_remaining - ctx.work.as_ref().unwrap().bytes_remaining;
    let used_visits = work().visits_remaining - ctx.work.as_ref().unwrap().visits_remaining;
    let poll_count = polls.get();
    drop(ctx);

    for (bytes, visits) in [
        (used_bytes, used_visits),
        (used_bytes - 1, used_visits),
        (used_bytes, used_visits - 1),
    ] {
        let mut allowance = work();
        allowance.bytes_remaining = bytes;
        allowance.visits_remaining = visits;
        let mut io = tests::io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, allowance, 1, || false).unwrap();
        let before = memory.used();
        let result = read(&raw, &mut ctx, build);
        assert_eq!(result.is_ok(), bytes == used_bytes && visits == used_visits);
        if result.is_err() {
            assert!(ctx.is_poisoned());
        }
        drop(result);
        assert_eq!(memory.used(), before);
    }

    for cancel_at in 1..=poll_count {
        let polls = std::cell::Cell::new(0);
        let mut io = tests::io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1, || {
            polls.set(polls.get() + 1);
            polls.get() == cancel_at
        })
        .unwrap();
        let before = memory.used();
        assert!(read(&raw, &mut ctx, build).is_err());
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), before);
    }
    drop(raw);
    assert_eq!(memory.used(), 0);
}

#[test]
fn actual_paid_root_transfer_rejects_foreign_duplicate_and_full_destinations() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    let raw = charged_raw(&memory, &wire()).unwrap();
    let mut allowance = work();
    let mut decode = || decode_root(&raw, &memory, &mut allowance, &mut || false, build).unwrap();
    let owned = std::mem::size_of::<ActionEnvelope>() + "agent-1".len();
    let backing = memory
        .reserve(std::mem::size_of::<ActionEnvelope>(), MemoryClass::Ordinary)
        .unwrap();
    let mut rows = Vec::with_capacity(1);
    let mut fees = memory.reserve(0, MemoryClass::Ordinary).unwrap();
    let mut wrong = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
    assert!(
        decode()
            .append_into_preallocated_vec(&mut rows, &mut wrong)
            .is_err()
    );
    assert!(rows.is_empty());
    assert_eq!(wrong.bytes(), 0);
    decode()
        .append_into_preallocated_vec(&mut rows, &mut fees)
        .unwrap();
    assert_eq!(rows.as_slice(), &[expected()]);
    assert_eq!(fees.bytes(), owned);
    assert!(
        decode()
            .append_into_preallocated_vec(&mut rows, &mut fees)
            .is_err()
    );
    assert_eq!(fees.bytes(), owned);
    assert_eq!(rows.len(), 1);
    drop(rows);
    drop(fees);
    drop(backing);

    let backing = memory
        .reserve(
            oasis7_proto::memory_budget::requested_btree_bytes::<u64, ActionEnvelope>(1).unwrap(),
            MemoryClass::Ordinary,
        )
        .unwrap();
    let mut rows = std::collections::BTreeMap::new();
    let mut fees = memory.reserve(0, MemoryClass::Ordinary).unwrap();
    decode()
        .insert_unique_btree(7, &mut rows, &mut fees)
        .unwrap();
    assert!(
        decode()
            .insert_unique_btree(7, &mut rows, &mut fees)
            .is_err()
    );
    assert_eq!(rows.get(&7), Some(&expected()));
    assert_eq!(fees.bytes(), owned);
    drop(rows);
    drop(fees);
    drop(backing);
    drop(raw);
    assert_eq!(memory.used(), 0);
    assert_eq!(foreign.used(), 0);
}
