use super::*;

#[test]
fn one_writer_qualifies_an_ordered_prefix_without_publishing_provisional_sequences() {
    use super::prefix::PrefixDecision;

    let mut host = Fixture::new();
    for tick in 1..=40 {
        host.advance_watermark(tick);
    }
    let world = host.world;
    let authority = host.authority();
    let memory = host.memory.clone();
    let baseline = memory.used();
    let prior = host.encoded(world, 40, 45, "committed sequence");
    let expired = host.encoded(world, 41, 40, "expired");
    let next = host.encoded(world, 42, 41, "fresh at the cutoff");
    let overflow = host.encoded(world, 43, 45, "over capacity");
    let mut prefix_io = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut prefix_io, work(16 << 20), 1000, no_stop).unwrap();
    let context_backing = memory.used();
    let mut prefix = host
        .owner
        .begin_intent_prefix(2, WalFence::Local(&host.lock), &mut ctx)
        .unwrap();
    assert_eq!(prefix.commit_tick(), 41);
    let mut push = |wire, sequence, expiry| {
        prefix.push(intent(world, sequence, expiry, authority, wire), authority)
    };
    assert_eq!(
        push(&prior, 40, 45).unwrap(),
        PrefixDecision::ReadCommittedHistory
    );
    assert!(matches!(
        push(&next, 42, 41),
        Err(HostAdmissionError::Sequence(
            SequenceDecision::GapDetected { expected: 41 }
        ))
    ));
    assert_eq!(push(&expired, 41, 40).unwrap(), PrefixDecision::Expired);
    assert_eq!(
        push(&expired, 41, 40).unwrap(),
        PrefixDecision::PendingInPrefix
    );
    assert_eq!(push(&next, 42, 41).unwrap(), PrefixDecision::Fresh);
    assert_eq!(
        push(&prior, 40, 45).unwrap(),
        PrefixDecision::ReadCommittedHistory
    );
    assert!(matches!(
        push(&overflow, 43, 45),
        Err(HostAdmissionError::Invalid("Stage S1 intent prefix full"))
    ));
    let [expired_candidate, fresh_candidate] = prefix.ordered() else {
        panic!("the private prefix must retain the two accepted originals");
    };
    assert_eq!(expired_candidate.original().signed_bytes, expired);
    assert!(expired_candidate.fresh_blob_refs().is_none());
    assert_eq!(fresh_candidate.original().signed_bytes, next);
    assert_eq!(fresh_candidate.fresh_blob_refs().unwrap().iter().count(), 1);
    drop(prefix);
    assert_eq!(host.owner.writer.last_tick(), 40);
    assert_eq!(host.owner.watermarks.binding.tick, 40);
    let key = actor_key_digest(world, ACTOR);
    assert_eq!(
        host.owner.watermarks.classify(&key, EPOCH, 41),
        SequenceDecision::Execute
    );
    assert_eq!(memory.used(), context_backing);
    drop(ctx);
    assert_eq!(memory.used(), baseline);
    let stopped = std::cell::Cell::new(false);
    let mut stopped_io = quota();
    let mut stopped_ctx =
        ControlPageContext::new(&memory, &mut stopped_io, work(16 << 20), 1000, || {
            stopped.get()
        })
        .unwrap();
    let stopped_context_backing = memory.used();
    let mut prefix = host
        .owner
        .begin_intent_prefix(2, WalFence::Local(&host.lock), &mut stopped_ctx)
        .unwrap();
    assert_eq!(
        prefix
            .push(intent(world, 41, 40, authority, &expired), authority)
            .unwrap(),
        PrefixDecision::Expired
    );
    stopped.set(true);
    assert!(
        prefix
            .push(intent(world, 42, 41, authority, &next), authority)
            .is_err()
    );
    stopped.set(false);
    assert!(
        prefix
            .push(intent(world, 42, 41, authority, &next), authority)
            .is_err()
    );
    assert_eq!(prefix.ordered().len(), 1);
    drop(prefix);
    assert_eq!(host.owner.writer.last_tick(), 40);
    assert_eq!(memory.used(), stopped_context_backing);
    drop(stopped_ctx);
    assert_eq!(memory.used(), baseline);
}

#[test]
fn full_wire_capacity_accepts_128_signed_originals_without_installing_watermarks() {
    use super::prefix::PrefixDecision;

    let mut host = Fixture::new();
    let world = host.world;
    let authority = host.authority();
    let memory = host.memory.clone();
    let before = memory.used();
    let mut io = quota();
    let mut paid = work(32 << 20);
    paid.visits_remaining = 4_000_000;
    let mut ctx = ControlPageContext::new(&memory, &mut io, paid, 1000, no_stop).unwrap();
    let context_backing = memory.used();
    let fence = || WalFence::Local(&host.lock);
    for capacity in [0, 129] {
        assert!(matches!(
            host.owner.begin_intent_prefix(capacity, fence(), &mut ctx),
            Err(HostAdmissionError::Invalid(
                "Stage S1 intent prefix capacity"
            ))
        ));
    }
    let signed: Vec<_> = (1..=129)
        .map(|sequence| host.encoded(world, sequence, 5, "fresh ordered original"))
        .collect();
    let mut prefix = host
        .owner
        .begin_intent_prefix(128, fence(), &mut ctx)
        .unwrap();
    for (index, wire) in signed[..128].iter().enumerate() {
        assert_eq!(
            prefix
                .push(
                    intent(world, index as u64 + 1, 5, authority, wire),
                    authority
                )
                .unwrap(),
            PrefixDecision::Fresh
        );
    }
    assert!(matches!(
        prefix.push(intent(world, 129, 5, authority, &signed[128]), authority),
        Err(HostAdmissionError::Invalid("Stage S1 intent prefix full"))
    ));
    assert_eq!(prefix.ordered().len(), 128);
    for (candidate, original) in prefix.ordered().iter().zip(&signed) {
        assert_eq!(candidate.original().signed_bytes, original.as_slice());
    }
    drop(prefix);
    assert_eq!(host.owner.writer.last_tick(), 0);
    assert_eq!(host.owner.watermarks.binding.tick, 0);
    let key = actor_key_digest(world, ACTOR);
    assert_eq!(
        host.owner.watermarks.classify(&key, EPOCH, 1),
        SequenceDecision::Execute
    );
    assert_eq!(memory.used(), context_backing);
    drop(ctx);
    assert_eq!(memory.used(), before);
}

#[test]
fn same_tick_prefix_prepares_one_native_frame_and_only_fresh_asset_references() {
    assert_grouped_intent_recovery(GroupedPrefixEnd::RecoverBeforeWatermarks);
}

#[test]
fn grouped_watermarks_install_after_confirmed_original_and_asset_retention() {
    assert_grouped_intent_recovery(GroupedPrefixEnd::InstallWatermarks);
}

#[test]
fn unpaid_grouped_retention_refuses_before_the_first_wal_write() {
    assert_grouped_intent_recovery(GroupedPrefixEnd::RejectUnpaidRetention);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GroupedPrefixEnd {
    RecoverBeforeWatermarks,
    InstallWatermarks,
    RejectUnpaidRetention,
}

fn assert_grouped_intent_recovery(end: GroupedPrefixEnd) {
    use super::{
        prefix::PrefixDecision,
        preparation::{PersistIntentPrefixError, PrepareIntentError},
    };
    use oasis7_cas::verified_retention::MeteredAssetLeaseError;
    use oasis7_cas::{BlobStore, LocalCasStore};
    use oasis7_world_state::control_page_cbor::{
        StageS1OriginalExpectation, StageS1OriginalKind, StageS1OriginalOperation,
        StageS1OriginalReceipt, StageS1OriginalWrite,
    };

    let mut host = Fixture::new();
    let memory = host.memory.clone();
    let world = host.world;
    let mut authority = host.authority();
    authority.cumulative_quota_spend = authority.max_quota_spend - 7;
    let store = LocalCasStore::new(host.directory.0.join("ordered-original-cas"));
    let scope = VerifiedAssetScope::create_new(store.clone(), &memory, world).unwrap();
    let bytes = b"shared authenticated Fresh asset";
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
    let originals = [
        host.encoded(world, 1, 0, "expired"),
        host.encoded_with_refs(world, 2, 4, "fresh", consumed.clone()),
        host.encoded_with_refs(world, 3, 4, "same fresh asset", consumed.clone()),
    ];
    let make_operations = || {
        std::array::from_fn::<_, 3, _>(|index| {
            let sequence = (index + 1) as u64;
            let digest = *blake3::hash(&originals[index]).as_bytes();
            StageS1OriginalOperation {
                kind: StageS1OriginalKind::Intent,
                original: originals[index].clone(),
                actor: ACTOR,
                epoch: EPOCH,
                sequence,
                receipt: StageS1OriginalReceipt::Intent(IntentReceipt {
                    actor_pubkey: ACTOR,
                    session_epoch: EPOCH,
                    client_seq: sequence.into(),
                    commit_tick: 1.into(),
                    original_intent_digest: digest,
                    receipt_hash: [sequence as u8; 32],
                    outcome_code: u16::from(index == 0),
                }),
                digest,
                ordinal: index as u32,
                event_start: 0,
                event_end: 0,
                spend: 0,
            }
        })
    };
    let parent = RootSetV1::empty("fixture-world".into(), [7; 32]).unwrap();
    let mut next = parent.clone();
    next.simulation_tick = 1;
    let parent = parent.canonical_bytes().unwrap();
    let next = next.canonical_bytes().unwrap();
    let wal_path = host.directory.0.join("wal/wal_00000000000000000001.seg");
    let before = std::fs::read(&wal_path).unwrap();
    let mut wrong_kind = BlobRefList::default();
    wrong_kind
        .push(BlobRef {
            kind: BlobKind::AgentArchive,
            ..item
        })
        .unwrap();
    let mut committed = None;
    for (reorders_originals, selected, last_spend) in [
        (true, &consumed, 4),
        (false, &wrong_kind, 4),
        (false, &consumed, 5),
        (false, &consumed, u64::MAX),
        (false, &consumed, 4),
    ] {
        let mut operations = make_operations();
        // Both 3 and 5 would fit the remaining allowance independently.
        operations[1].spend = 3;
        operations[2].spend = last_spend;
        if reorders_originals {
            operations.swap(1, 2);
        }
        let staged = StageS1OriginalWrite {
            identity: StageS1OriginalExpectation {
                tick: 1,
                leader_epoch: 1,
                parent_ledger: [0; 32],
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
        let mut io = quota();
        let bytes = if end == GroupedPrefixEnd::RejectUnpaidRetention {
            1 << 20
        } else {
            32 << 20
        };
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(bytes), 1000, no_stop).unwrap();
        let mut prefix = host
            .owner
            .begin_intent_prefix(3, WalFence::Local(&host.lock), &mut ctx)
            .unwrap();
        for (index, original) in originals.iter().enumerate() {
            let (expiry, expected) = if index == 0 {
                (0, PrefixDecision::Expired)
            } else {
                (4, PrefixDecision::Fresh)
            };
            let candidate = intent(world, (index + 1) as u64, expiry, authority, original);
            assert_eq!(prefix.push(candidate, authority).unwrap(), expected);
        }
        let prepared = prefix
            .lease_assets(&scope)
            .unwrap()
            .into_inputs()
            .prepare_originals(&staged, HISTORY_LIMITS);
        if reorders_originals || selected == &wrong_kind || last_spend > 4 {
            assert!(matches!(prepared, Err(PrepareIntentError::ForeignOriginal)));
            drop(prepared);
            assert_eq!(host.owner.writer.last_tick(), 0);
            assert!(host.owner.watermarks.slots().is_empty());
            assert_eq!(host.owner.watermarks.binding.tick, 0);
            assert_eq!(std::fs::read(&wal_path).unwrap(), before);
        } else {
            let prepared = prepared.unwrap();
            let mut compare_io = quota();
            let mut compare =
                ControlPageContext::new(&memory, &mut compare_io, work(16 << 20), 1000, no_stop)
                    .unwrap();
            let encoded = compare
                .encode_stage_s1_original_record(&staged, HISTORY_LIMITS)
                .unwrap();
            assert_eq!(prepared.observe_ledger(), encoded.ledger());
            assert_eq!(std::fs::read(&wal_path).unwrap(), before);
            committed = Some(prepared.observe_ledger());
            let result = prepared.persist_originals(WalFence::Local(&host.lock));
            if end == GroupedPrefixEnd::RejectUnpaidRetention {
                assert!(matches!(
                    result.err(),
                    Some(PersistIntentPrefixError::RetentionPreflight(
                        MeteredAssetLeaseError::Work(_)
                    ))
                ));
                assert_eq!(std::fs::read(&wal_path).unwrap(), before);
                assert_eq!(host.owner.writer.last_tick(), 0);
                assert!(host.owner.watermarks.slots().is_empty());
                assert_eq!(host.owner.watermarks.binding.tick, 0);
                return;
            }
            let durable = result.unwrap();
            if end == GroupedPrefixEnd::InstallWatermarks {
                durable.install_watermarks();
            }
        }
    }
    if end == GroupedPrefixEnd::InstallWatermarks {
        assert_eq!(host.owner.watermarks.binding.tick, 1);
        assert_eq!(Some(host.owner.watermarks.binding.ledger), committed);
        let [slot] = host.owner.watermarks.slots() else {
            panic!("one native FIFO frame advances one live session slot");
        };
        assert_eq!((slot.last_seq, slot.receipt_hash), (3, [3; 32]));
    } else {
        assert!(host.owner.watermarks.slots().is_empty());
        assert_eq!(host.owner.watermarks.binding.tick, 0);
    }
    assert_eq!(host.owner.writer.last_tick(), 1);
    assert_ne!(std::fs::read(wal_path).unwrap(), before);
    drop(host.owner);
    let recovered =
        recover_original_ledger(&host.directory, &host.lock, &memory, [0; 32], 1).unwrap();
    let (owner, ledger) = recovered.observed();
    assert_eq!(Some(ledger), committed);
    assert_eq!(owner.watermarks.binding.ledger, ledger);
    assert_eq!(owner.writer.last_tick(), 1);
    assert_eq!(owner.watermarks.binding.tick, 1);
    let [slot] = owner.watermarks.slots() else {
        panic!("all three originals progressed the same durable session");
    };
    assert_eq!(slot.last_seq, 3);
    assert_eq!(slot.receipt_hash, [3; 32]);
}

impl Fixture {
    pub(super) fn bind_fixture_tip(&mut self, tick: u64) {
        let tip = self
            .owner
            .writer
            .qualify_intent_tip(WalFence::Local(&self.lock), |_, _| Ok(()))
            .unwrap();
        assert_eq!(tip.tick(), tick);
        self.owner.watermarks.binding = tip.dedup_binding();
    }
}

#[test]
fn crossed_paid_streams_at_equal_height_never_reach_history_or_cas() {
    for (genesis, ledger) in [("fixture-genesis", [7; 32]), ("other-genesis", [0; 32])] {
        let mut host = Fixture::new();
        let memory = host.memory.clone();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(32 << 20), 1000, no_stop).unwrap();
        let mut other = StageS1IntentOwner::create_genesis(
            &host.directory.0.join("second"),
            WalScope::new("fixture-world", genesis).unwrap(),
            ledger,
            WalFence::Local(&host.lock),
            &mut ctx,
        )
        .unwrap();
        let baseline = memory.used();
        let fence = || WalFence::Local(&host.lock);
        std::mem::swap(&mut host.owner.watermarks, &mut other.watermarks);
        assert!(matches!(
            host.owner.begin_intent_prefix(1, fence(), &mut ctx),
            Err(HostAdmissionError::RecoveryRequired)
        ));
        assert!(matches!(
            other.qualify_intent_parent(fence(), &mut ctx),
            Err(HostAdmissionError::RecoveryRequired)
        ));
        assert_eq!(memory.used(), baseline);
        assert_eq!(host.owner.writer.last_tick(), 0);
        assert_eq!(other.writer.last_tick(), 0);
        std::mem::swap(&mut host.owner.watermarks, &mut other.watermarks);
        let parent = host.owner.qualify_intent_parent(fence(), &mut ctx).unwrap();
        assert_eq!(*parent.binding, parent.append.tip().dedup_binding());
        assert_eq!(parent.binding.ledger, [0; 32]);
    }
}

#[test]
fn recovered_sequence_gap_is_rejected_before_invoking_the_runtime_on_that_frame() {
    let mut host = Fixture::new();
    let first = host.encoded(host.world, 1, 4, "first");
    let third = host.encoded(host.world, 3, 4, "skip second");
    let (_, ledger) = commit_original(&mut host, 1, 1, &first, [0; 32], 0);
    commit_original(&mut host, 2, 3, &third, ledger, 0);
    drop(host.owner);
    let directory = host.directory.0.join("wal");
    let path = directory.join("wal_00000000000000000001.seg");
    let bytes = std::fs::read(&path).unwrap();
    let roots = RootSetV1::empty("fixture-world".into(), [7; 32]).unwrap();
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&host.memory, &mut io, work(32 << 20), 1000, no_stop).unwrap();
    let baseline = host.memory.used();
    let mut seen = Vec::new();
    let result = RecoveredIntentLedger::recover_with_originals(
        &directory,
        IntentRecoveryGenesis {
            roots: &roots,
            genesis_ref: "fixture-genesis",
            ledger: [0; 32],
        },
        &mut AnchorRecoveryWork {
            frames: 3,
            metadata_ops: 256,
            bytes: 8 << 20,
        },
        WalFence::Local(&host.lock),
        HISTORY_LIMITS,
        &mut ctx,
        |parent, original, _| {
            assert_eq!(parent.binding.tick, 0);
            assert!(parent.table.slots().is_empty());
            assert_eq!(parent.binding.ledger, original.metadata().parent_ledger);
            seen.push(original.metadata().tick);
            Ok(())
        },
    );
    assert!(result.is_err());
    assert_eq!(seen, [1]);
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    drop(result);
    assert_eq!(host.memory.used(), baseline);
}
