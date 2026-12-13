use super::*;

#[test]
fn expired_original_preflight_requires_a_side_effect_free_tombstone_without_cas() {
    use super::preparation::PrepareIntentError;
    use oasis7_cas::LocalCasStore;
    use oasis7_world_state::control_page_cbor::{
        StageS1OriginalExpectation, StageS1OriginalKind, StageS1OriginalOperation,
        StageS1OriginalReceipt, StageS1OriginalWrite,
    };

    let mut host = Fixture::new();
    let memory = host.memory.clone();
    let world = host.world;
    let authority = host.authority();
    let store = LocalCasStore::new(host.directory.0.join("expired-original-cas"));
    let scope = VerifiedAssetScope::create_new(store, &memory, world).unwrap();
    scope.require_recovery();
    let mut absent = BlobRefList::default();
    absent
        .push(BlobRef {
            cid: [0xff; 32],
            byte_len: 900,
            kind: BlobKind::Blueprint,
        })
        .unwrap();
    let signed = host.encoded_with_refs(world, 1, 0, "expired original", absent.clone());
    let digest = *blake3::hash(&signed).as_bytes();
    let empty = BlobRefList::default();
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
    let pending = host.directory.0.join("wal/wal_00000000000000000001.seg");
    let original_wal = std::fs::read(&pending).unwrap();
    for (outcome_code, spend, event_end, consumed) in [
        (0, 0, 0, &empty),
        (1, 1, 0, &empty),
        (1, 0, 1, &empty),
        (1, 0, 0, &absent),
        (1, 0, 0, &empty),
    ] {
        let receipt = IntentReceipt {
            actor_pubkey: ACTOR,
            session_epoch: EPOCH,
            client_seq: 1.into(),
            commit_tick: 1.into(),
            original_intent_digest: digest,
            receipt_hash: [8; 32],
            outcome_code,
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
            event_end,
            spend,
        }];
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
            consumed,
        };
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(16 << 20), 1000, never_cancel).unwrap();
        let admitted = host
            .admit_with_assets(
                intent(world, 1, 0, authority, &signed),
                authority,
                &scope,
                &mut ctx,
            )
            .unwrap();
        assert!(admitted.lease().is_none());
        let prepared = admitted.prepare_original(&staged, HISTORY_LIMITS, &mut ctx);
        if outcome_code == 1 && spend == 0 && event_end == 0 && consumed == &empty {
            let prepared = prepared.unwrap();
            let (ledger, parent, watermark_tick, actual) = prepared.observations();
            assert_eq!(actual, &receipt);
            assert_eq!(parent, [0; 32]);
            assert_eq!(watermark_tick, 0);
            let image = ctx
                .encode_stage_s1_original_record(&staged, HISTORY_LIMITS)
                .unwrap();
            assert_eq!(image.ledger(), ledger);
        } else {
            assert!(matches!(prepared, Err(PrepareIntentError::ForeignOriginal)));
        }
    }
    assert!(host.owner.watermarks.slots().is_empty());
    assert_eq!(std::fs::read(pending).unwrap(), original_wal);
}

#[test]
fn durable_expired_original_reopens_without_cas_and_returns_the_same_receipt() {
    use oasis7_cas::{BlobStore, LocalCasStore};
    use oasis7_world_state::control_page_cbor::{
        StageS1OriginalExpectation, StageS1OriginalKind, StageS1OriginalOperation,
        StageS1OriginalReceipt, StageS1OriginalWrite,
    };
    use std::collections::BTreeMap;
    use std::path::Path;

    fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        fn capture(root: &Path, dir: &Path, entries: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let file_type = entry.file_type().unwrap();
                let path = entry.path();
                let relative = path.strip_prefix(root).unwrap().to_owned();
                if file_type.is_dir() {
                    entries.insert(relative, None);
                    capture(root, &path, entries);
                } else {
                    assert!(file_type.is_file());
                    entries.insert(relative, Some(std::fs::read(path).unwrap()));
                }
            }
        }

        let mut entries = BTreeMap::new();
        capture(root, root, &mut entries);
        entries
    }

    let mut host = Fixture::new();
    let authority = host.authority();
    let cas = host.directory.0.join("expired-durable-cas");
    let wal = host.directory.0.join("wal");
    let store = LocalCasStore::new(&cas);
    let scope = VerifiedAssetScope::create_new(store.clone(), &host.memory, host.world).unwrap();
    scope.require_recovery();
    let absent = BlobRef {
        cid: [0xff; 32],
        byte_len: 900,
        kind: BlobKind::Blueprint,
    };
    let mut references = BlobRefList::default();
    references.push(absent).unwrap();
    let blob_id = hex::encode(absent.cid);
    assert!(!store.has(&blob_id).unwrap());
    let initial_cas = snapshot(&cas);
    let initial_wal = snapshot(&wal);
    let original = host.encoded_with_refs(host.world, 1, 0, "durable expired original", references);
    let digest = *blake3::hash(&original).as_bytes();
    let receipt = IntentReceipt {
        actor_pubkey: ACTOR,
        session_epoch: EPOCH,
        client_seq: 1.into(),
        commit_tick: 1.into(),
        original_intent_digest: digest,
        receipt_hash: [8; 32],
        outcome_code: 1,
    };
    let operations = [StageS1OriginalOperation {
        kind: StageS1OriginalKind::Intent,
        original: original.clone(),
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
    let parent_bytes = parent.canonical_bytes().unwrap();
    let next_bytes = next.canonical_bytes().unwrap();
    let no_assets = BlobRefList::default();
    let mut io = quota();
    let (ledger, durable_receipt_bytes) = {
        let mut ctx =
            ControlPageContext::new(&host.memory, &mut io, work(32 << 20), 1000, never_cancel)
                .unwrap();
        let receipts_root = ctx.canonical_sha256(&receipt).unwrap();
        let staged = StageS1OriginalWrite {
            identity: StageS1OriginalExpectation {
                tick: 1,
                leader_epoch: 1,
                parent_ledger: [0; 32],
            },
            deterministic_time_ms: 1000,
            parent_roots: &parent_bytes,
            next_roots: &next_bytes,
            state_root: "state-root",
            authorization_root: "authorization-root",
            receipts_root: &receipts_root,
            operations: &operations,
            events: &[],
            tail: 0..0,
            consumed: &no_assets,
        };
        let admitted = host
            .owner
            .classify_intent_with_assets(
                WalFence::Local(&host.lock),
                intent(host.world, 1, 0, authority, &original),
                authority,
                &scope,
                &mut ctx,
            )
            .unwrap();
        assert!(admitted.lease().is_none());
        let prepared = admitted
            .prepare_original(&staged, HISTORY_LIMITS, &mut ctx)
            .unwrap();
        let (ledger, _, _, _) = prepared.observations();
        let (durable, persisted) = prepared
            .persist(WalFence::Local(&host.lock), &mut ctx)
            .unwrap();
        // Reopen with a fresh OS owner after durability but before the warm
        // in-memory watermark is installed. This is not a process crash test.
        drop(durable);
        assert_eq!(persisted, receipt);
        let bytes = ctx.canonical_bytes(&persisted, 2048).unwrap();
        (ledger, bytes.as_slice().to_vec())
    };
    let committed_wal = snapshot(&wal);
    assert_ne!(committed_wal, initial_wal);
    assert_eq!(snapshot(&cas), initial_cas);
    assert_eq!(host.owner.writer.last_tick(), 1);
    assert_eq!(host.owner.watermark_tick, 0);
    assert!(host.owner.watermarks.slots().is_empty());

    drop(scope);
    let Fixture {
        owner,
        lock,
        memory,
        world,
        key,
        directory,
    } = host;
    drop(owner);
    drop(lock);
    let lock = LocalFlockSequencer::acquire(&directory.0).unwrap();
    let recovered =
        recover_original_ledger_from(&directory, &lock, &memory, [0; 32], 2, &parent).unwrap();
    assert_eq!(recovered.observed().1, ledger);
    let owner = recovered
        .into_replayed_owner(next.digest().unwrap())
        .unwrap();
    let mut reopened = Fixture {
        owner,
        lock,
        memory,
        world,
        key,
        directory,
    };
    assert_eq!(reopened.owner.watermark_tick, 1);
    let [slot] = reopened.owner.watermarks.slots() else {
        panic!("one durable expired original must restore exactly one watermark");
    };
    assert_eq!(
        (slot.last_seq, slot.outcome_code),
        (1, receipt.outcome_code)
    );

    let memory = reopened.memory.clone();
    let authority = reopened.authority();
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, work(32 << 20), 1000, never_cancel).unwrap();
    let history = reopened
        .owner
        .classify_current_intent(
            WalFence::Local(&reopened.lock),
            intent(world, 1, 0, authority, &original),
            authority,
            &mut ctx,
        )
        .unwrap();
    assert!(matches!(history.path(), IntentPath::HistoryRequired));
    let replayed = history
        .read_retained_original(
            WalFence::Local(&reopened.lock),
            &mut AnchorRecoveryWork {
                frames: 2,
                metadata_ops: 256,
                bytes: 8 << 20,
            },
            HISTORY_LIMITS,
            &mut ctx,
        )
        .unwrap()
        .unwrap();
    assert_eq!(replayed, receipt);
    assert_eq!(
        ctx.canonical_bytes(&replayed, 2048).unwrap().as_slice(),
        durable_receipt_bytes.as_slice()
    );
    let successor = reopened.encoded_with_refs(world, 2, 4, "successor", BlobRefList::default());
    let next = reopened
        .owner
        .classify_current_intent(
            WalFence::Local(&reopened.lock),
            intent(world, 2, 4, authority, &successor),
            authority,
            &mut ctx,
        )
        .unwrap();
    assert!(matches!(next.path(), IntentPath::Fresh { commit_tick: 2 }));
    assert_eq!(snapshot(&wal), committed_wal);
    assert_eq!(snapshot(&cas), initial_cas);
    assert!(!store.has(&blob_id).unwrap());
}
