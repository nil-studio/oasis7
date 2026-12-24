use super::*;

#[test]
fn only_a_fresh_continuous_original_exposes_its_actual_blob_refs() {
    let mut host = Fixture::new();
    for tick in 1..=40 {
        host.advance_watermark(tick);
    }
    let world = host.world;
    let authority = host.authority();
    let memory = host.memory.clone();
    let baseline = memory.used();
    let mut quota = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut quota, work(1 << 20), 1000, no_stop).unwrap();

    let signed = host.encoded(world, 41, 40, "expired");
    {
        let expired = host
            .admit(
                intent(world, 41, 40, authority, &signed),
                authority,
                &mut ctx,
            )
            .unwrap();
        assert!(matches!(
            expired.path(),
            IntentPath::Expired { commit_tick: 41 }
        ));
        assert_eq!(expired.original().signed_bytes, signed);
        assert!(expired.fresh_blob_refs().is_none());
    }
    // Preparing a tombstone does not install it or advance the watermark.
    let signed = host.encoded(world, 42, 42, "gap");
    assert!(matches!(
        host.admit(
            intent(world, 42, 42, authority, &signed),
            authority,
            &mut ctx
        ),
        Err(HostAdmissionError::Sequence(
            SequenceDecision::GapDetected { expected: 41 }
        ))
    ));
    for seq in [39, 40] {
        let signed = host.encoded(world, seq, 40, "different signed original");
        let historical = host
            .admit(
                intent(world, seq, 40, authority, &signed),
                authority,
                &mut ctx,
            )
            .unwrap();
        assert!(matches!(historical.path(), IntentPath::HistoryRequired));
        assert_eq!(historical.original().signed_bytes, signed);
        assert!(historical.fresh_blob_refs().is_none());
    }
    assert_eq!(host.owner.writer.last_tick(), 40);
    assert_eq!(host.owner.watermarks.slots()[0].last_seq, 40);
    // The fixture's real durable transition is separate from classification.
    host.advance_watermark(41);
    let authority = host.authority();
    let signed = host.encoded(world, 42, 42, "fresh at inclusive deadline");
    let fresh = host
        .admit(
            intent(world, 42, 42, authority, &signed),
            authority,
            &mut ctx,
        )
        .unwrap();
    assert_eq!(
        fresh
            .fresh_blob_refs()
            .unwrap()
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        [BlobRef {
            cid: [0xff; 32],
            byte_len: 900,
            kind: BlobKind::Blueprint
        }]
    );
    let (parent, original, path) = fresh.into_inputs();
    assert_eq!(parent.append.tip().tick(), 41);
    assert_eq!(parent.binding.tick, 41);
    assert_eq!(parent.watermarks.slots()[0].last_seq, 41);
    assert_eq!(original.signed_bytes, signed);
    assert!(matches!(path, IntentPath::Fresh { commit_tick: 42 }));
    drop(ctx);
    assert_eq!(memory.used(), baseline);
}

#[test]
fn exclusive_native_writer_leases_only_the_authenticated_fresh_original() {
    use oasis7_cas::{BlobStore, LocalCasStore};
    use oasis7_formal_protocol::incremental_value::ValueTreeError;
    use std::cell::Cell;

    let mut host = Fixture::new();
    host.advance_watermark(1);
    let world = host.world;
    let authority = host.authority();
    let memory = host.memory.clone();
    let store = LocalCasStore::new(host.directory.0.join("fresh-cas"));
    let scope = VerifiedAssetScope::create_new(store.clone(), &memory, world).unwrap();
    let foreign_store = LocalCasStore::new(host.directory.0.join("foreign-cas"));
    let foreign = VerifiedAssetScope::create_new(foreign_store, &memory, [0xfe; 16]).unwrap();
    let separate = MemoryBudget::new(32 << 20, 0).unwrap();
    let separate_store = LocalCasStore::new(host.directory.0.join("separate-pool-cas"));
    let separate_scope = VerifiedAssetScope::create_new(separate_store, &separate, world).unwrap();

    let bytes = b"actually published immutable blueprint";
    let item = BlobRef {
        cid: *blake3::hash(bytes).as_bytes(),
        byte_len: u32::try_from(bytes.len()).unwrap(),
        kind: BlobKind::Blueprint,
    };
    let mut refs = BlobRefList::default();
    refs.push(item).unwrap();
    let signed = host.encoded_with_refs(world, 2, 2, "fresh at its inclusive expiry", refs);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(2 << 20), 1000, no_stop).unwrap();
    for (source, failure) in [
        (&foreign, RetentionError::Invalid),
        (&separate_scope, RetentionError::Invalid),
        (&scope, RetentionError::MissingBlob),
    ] {
        let before = memory.used();
        assert!(matches!(
            host.admit_with_assets(intent(world, 2, 2, authority, &signed), authority, source, &mut ctx),
            Err(AssetAdmissionError::Retention(error)) if error == failure
        ));
        assert_eq!(memory.used(), before);
        assert_eq!(host.owner.writer.last_tick(), 1);
    }

    let cid = store.put_bytes(bytes).unwrap();
    assert_eq!(cid, hex::encode(item.cid));
    assert!(
        scope
            .begin_publication(0)
            .unwrap()
            .commit_existing(item.cid, item.byte_len)
            .unwrap()
    );
    let baseline = memory.used();
    let calls = Cell::new(0usize);
    let stop_after = Cell::new(usize::MAX);
    let poll = || {
        let n = calls.get() + 1;
        calls.set(n);
        if n == stop_after.get() {
            // The last poll is still inside admission with the real lease held.
            assert_eq!(scope.expire(601), Err(RetentionError::Backpressure));
            return true;
        }
        false
    };
    let mut measured_io = quota();
    let mut measured_ctx =
        ControlPageContext::new(&memory, &mut measured_io, work(2 << 20), 1000, &poll).unwrap();
    let measured_baseline = memory.used();
    let admitted = host
        .admit_with_assets(
            intent(world, 2, 2, authority, &signed),
            authority,
            &scope,
            &mut measured_ctx,
        )
        .unwrap();
    let final_poll = calls.get();
    let tip = admitted.tip();
    assert_eq!(tip.world(), world);
    assert_eq!(tip.tick(), 1);
    assert_eq!(tip.ledger(), [1; 32]);
    assert_eq!(tip.committed_epoch(), 1);
    assert_eq!(tip.fence_epoch(), None);
    let lease = admitted.lease().unwrap();
    assert_eq!(
        lease.references().iter().copied().collect::<Vec<_>>(),
        [item]
    );
    assert_eq!(scope.expire(601), Err(RetentionError::Backpressure));
    assert_eq!(store.prune_orphan_blobs().unwrap(), 0);
    assert_eq!(store.get(&cid).unwrap(), bytes);
    let (parent, original, path, lease) = admitted.into_inputs();
    assert_eq!(parent.append.tip().tick(), 1);
    assert_eq!(parent.binding.tick, 1);
    assert_eq!(parent.watermarks.slots()[0].last_seq, 1);
    assert_eq!(original.signed_bytes, signed);
    assert!(matches!(path, IntentPath::Fresh { commit_tick: 2 }));
    drop(lease);
    assert_eq!(memory.used(), measured_baseline);
    drop(measured_ctx);
    assert_eq!(memory.used(), baseline);

    calls.set(0);
    stop_after.set(final_poll);
    let mut late_io = quota();
    let mut late_ctx =
        ControlPageContext::new(&memory, &mut late_io, work(2 << 20), 1000, &poll).unwrap();
    let late_baseline = memory.used();
    assert!(matches!(
        host.admit_with_assets(
            intent(world, 2, 2, authority, &signed),
            authority,
            &scope,
            &mut late_ctx
        ),
        Err(AssetAdmissionError::Control(ControlPageError::Value(
            ValueTreeError::Cancelled
        )))
    ));
    assert_eq!(memory.used(), late_baseline);
    drop(late_ctx);
    assert_eq!(memory.used(), baseline);
    assert_eq!(scope.expire(601).unwrap(), 1);
    assert_eq!(
        store.prune_orphan_blobs().unwrap(),
        u64::from(item.byte_len)
    );
    assert!(!store.has(&cid).unwrap());

    scope.require_recovery();
    for (sequence, expiry) in [(1, 1), (2, 1)] {
        let signed = host.encoded(world, sequence, expiry, "original references absent CAS");
        let admitted = host
            .admit_with_assets(
                intent(world, sequence, expiry, authority, &signed),
                authority,
                &scope,
                &mut ctx,
            )
            .unwrap();
        let (_, original, path, lease) = admitted.into_inputs();
        assert_eq!(original.signed_bytes, signed);
        assert!(lease.is_none());
        assert!(matches!(
            (sequence, path),
            (1, IntentPath::HistoryRequired) | (2, IntentPath::Expired { commit_tick: 2 })
        ));
    }
    assert!(matches!(
        host.admit_with_assets(
            intent(world, 2, 2, authority, &signed),
            authority,
            &scope,
            &mut ctx
        ),
        Err(AssetAdmissionError::Retention(
            RetentionError::RecoveryRequired
        ))
    ));
    assert_eq!(host.owner.writer.last_tick(), 1);
    assert_eq!(host.owner.watermarks.slots()[0].last_seq, 1);
}

#[test]
fn fresh_original_preflight_binds_the_actual_wal_parent_and_physical_asset_lease() {
    use super::super::preparation::PrepareIntentError;
    use oasis7_cas::{BlobStore, LocalCasStore, verified_retention::MeteredAssetLeaseError};
    use oasis7_world_state::control_page_cbor::{
        StageS1OriginalExpectation, StageS1OriginalKind, StageS1OriginalOperation,
        StageS1OriginalReceipt, StageS1OriginalWrite,
    };

    let mut host = Fixture::new();
    let memory = host.memory.clone();
    let world = host.world;
    let authority = host.authority();
    let store = LocalCasStore::new(host.directory.0.join("prepared-original-cas"));
    let scope = VerifiedAssetScope::create_new(store.clone(), &memory, world).unwrap();
    let bytes = b"real immutable candidate input";
    let item = BlobRef {
        cid: *blake3::hash(bytes).as_bytes(),
        byte_len: bytes.len() as u32,
        kind: BlobKind::Blueprint,
    };
    assert_eq!(store.put_bytes(bytes).unwrap(), hex::encode(item.cid));
    scope
        .begin_publication(0)
        .unwrap()
        .commit_existing(item.cid, item.byte_len)
        .unwrap();
    let mut consumed = BlobRefList::default();
    consumed.push(item).unwrap();
    let mut foreign = BlobRefList::default();
    foreign
        .push(BlobRef {
            byte_len: item.byte_len + 1,
            ..item
        })
        .unwrap();
    let signed = host.encoded_with_refs(world, 1, 4, "fresh original", consumed.clone());
    let digest = *blake3::hash(&signed).as_bytes();
    let receipt = IntentReceipt {
        actor_pubkey: ACTOR,
        session_epoch: EPOCH,
        client_seq: 1.into(),
        commit_tick: 1.into(),
        original_intent_digest: digest,
        receipt_hash: [7; 32],
        outcome_code: 0,
    };
    let operations = [StageS1OriginalOperation {
        kind: StageS1OriginalKind::Intent,
        original: signed.clone(),
        actor: ACTOR,
        epoch: EPOCH,
        sequence: 1,
        receipt: StageS1OriginalReceipt::Intent(receipt.clone()),
        digest,
        ordinal: 0,
        event_start: 0,
        event_end: 0,
        spend: 0,
    }];
    let parent = RootSetV1::empty("fixture-world".into(), [7; 32]).unwrap();
    let mut next = parent.clone();
    next.simulation_tick = 1;
    let canonical = |roots: &RootSetV1| {
        roots
            .canonical_bytes_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |_, _| Ok(()))
            .unwrap()
    };
    let parent = canonical(&parent);
    let next = canonical(&next);
    let path = host.directory.0.join("wal/wal_00000000000000000001.seg");
    let before = std::fs::read(&path).unwrap();
    for (parent_ledger, selected) in [
        ([4; 32], &consumed),
        ([0; 32], &foreign),
        ([0; 32], &consumed),
    ] {
        let staged = StageS1OriginalWrite {
            identity: StageS1OriginalExpectation {
                tick: 1,
                leader_epoch: 1,
                parent_ledger,
            },
            deterministic_time_ms: 1000,
            parent_roots: &parent,
            next_roots: &next,
            state_root: "state-root",
            authorization_root: "authorization-root",
            receipts_root: "receipts-root",
            operations: &operations,
            events: &[],
            tail: 0..0,
            consumed: selected,
        };
        {
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(16 << 20), 1000, no_stop).unwrap();
            let admitted = host
                .admit_with_assets(
                    intent(world, 1, 4, authority, &signed),
                    authority,
                    &scope,
                    &mut ctx,
                )
                .unwrap();
            let prepared = admitted.prepare_original(&staged, HISTORY_LIMITS, &mut ctx);
            if parent_ledger != [0; 32] {
                assert!(matches!(prepared, Err(PrepareIntentError::ForeignOriginal)));
            } else if selected == &foreign {
                assert!(matches!(
                    prepared,
                    Err(PrepareIntentError::Assets(
                        MeteredAssetLeaseError::Retention(RetentionError::Invalid)
                    ))
                ));
            } else {
                let prepared = prepared.unwrap();
                let (ledger, parent, watermark_tick, got) = prepared.observations();
                assert_eq!(got, &receipt);
                assert_eq!(watermark_tick, 0);
                assert_eq!(parent, [0; 32]);
                assert_eq!(scope.expire(601), Err(RetentionError::Backpressure));
                let image = ctx
                    .encode_stage_s1_original_record(&staged, HISTORY_LIMITS)
                    .unwrap();
                assert_eq!(image.ledger(), ledger);
                let mut read_io = quota();
                let mut read =
                    ControlPageContext::new(&memory, &mut read_io, work(16 << 20), 1000, no_stop)
                        .unwrap();
                let original = read
                    .decode_stage_s1_original_record(
                        image.payload(),
                        staged.identity,
                        HISTORY_LIMITS,
                    )
                    .unwrap();
                assert_eq!(original.metadata().ledger, ledger);
                assert_eq!(original.metadata().consumed, &consumed);
            }
        }
        assert_eq!(host.owner.writer.last_tick(), 0);
        assert!(host.owner.watermarks.slots().is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
    assert_eq!(scope.expire(601).unwrap(), 1);
}

#[test]
fn wrong_writer_fence_authority_signature_or_budget_cannot_reach_cas() {
    let mut host = Fixture::new();
    host.advance_watermark(1);
    let authority = host.authority();
    let world = host.world;
    let memory = host.memory.clone();
    let baseline = memory.used();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(1 << 20), 1000, no_stop).unwrap();
    let signed = host.encoded(world, 1, 1, "watermarked");
    let stale_authority = SessionAuthorityView {
        current_tick: 0,
        ..authority
    };
    assert!(matches!(
        host.admit(
            intent(world, 1, 1, authority, &signed),
            stale_authority,
            &mut ctx
        ),
        Err(HostAdmissionError::RecoveryRequired)
    ));
    let foreign_world = world_wire_id("not-this-writer", "fixture-genesis");
    let other = host.encoded(foreign_world, 1, 1, "wrong world");
    assert!(matches!(
        host.admit(
            intent(foreign_world, 1, 1, authority, &other),
            authority,
            &mut ctx
        ),
        Err(HostAdmissionError::Invalid(_))
    ));
    let mut forged = signed.clone();
    *forged.last_mut().unwrap() ^= 1;
    assert!(matches!(
        host.admit(intent(world, 1, 1, authority, &forged), authority, &mut ctx),
        Err(HostAdmissionError::Unauthorized(_))
    ));
    assert!(!ctx.is_poisoned());
    let foreign = LocalFlockSequencer::acquire(&host.directory.0.join("foreign")).unwrap();
    assert!(matches!(
        host.owner.classify_current_intent(
            WalFence::Local(&foreign),
            intent(world, 1, 1, authority, &signed),
            authority,
            &mut ctx,
        ),
        Err(HostAdmissionError::Persistence(_))
    ));
    assert!(ctx.is_poisoned());
    drop(ctx);

    let foreign_memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut ctx =
        ControlPageContext::new(&foreign_memory, &mut io, work(1 << 20), 1000, no_stop).unwrap();
    assert!(matches!(
        host.admit(intent(world, 1, 1, authority, &signed), authority, &mut ctx),
        Err(HostAdmissionError::Persistence(_))
    ));
    assert!(ctx.is_poisoned());
    drop(ctx);

    let mut ctx = ControlPageContext::new(&memory, &mut io, work(64), 1000, no_stop).unwrap();
    assert!(matches!(
        host.admit(intent(world, 1, 1, authority, &signed), authority, &mut ctx),
        Err(HostAdmissionError::Persistence(_))
    ));
    assert!(ctx.is_poisoned());
    assert_eq!(host.owner.writer.last_tick(), 1);
    assert_eq!(host.owner.watermarks.slots()[0].last_seq, 1);
    drop(ctx);
    assert_eq!(memory.used(), baseline);
}

#[test]
fn advanced_writer_without_its_watermark_publication_requires_recovery() {
    let mut host = Fixture::new();
    host.advance_watermark(1);
    host.owner
        .writer
        .commit(
            &WalFrame {
                epoch: 1,
                tick: 2,
                payload: vec![2],
            },
            [2; 32],
            WalFence::Local(&host.lock),
        )
        .unwrap();

    // The real endpoint has advanced, but its paired watermark has not.
    let authority = host.authority();
    let world = host.world;
    let signed = host.encoded(world, 2, 3, "already durable writer endpoint");
    let memory = host.memory.clone();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(1 << 20), 1000, no_stop).unwrap();
    assert!(matches!(
        host.admit(intent(world, 2, 3, authority, &signed), authority, &mut ctx),
        Err(HostAdmissionError::RecoveryRequired)
    ));
    assert_eq!(host.owner.writer.last_tick(), 2);
    assert_eq!(host.owner.watermarks.slots()[0].last_seq, 1);
    assert!(!host.owner.writer.is_poisoned());
}
