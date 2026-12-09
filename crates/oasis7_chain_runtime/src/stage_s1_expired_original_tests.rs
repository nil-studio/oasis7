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
            ControlPageContext::new(&memory, &mut io, work(16 << 20), 1000, || false).unwrap();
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
