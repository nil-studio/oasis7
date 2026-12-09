use super::recovery::RecoveredIntentLedger;
use super::*;
use oasis7_client_api::orthogonal_response::IntentReceipt;
use oasis7_formal_protocol::{incremental_execution::RootSetV1, incremental_value::ValueIoBudget};
use oasis7_proto::{
    memory_budget::{MemoryBudget, MemoryClass},
    orthogonal_intent::{BlobKind, BlobRef, IntentEnvelope, SCOPE_GAMEPLAY, world_wire_id},
    viewer::GameplayActionRequest,
};
use oasis7_runtime::stage_s1::{
    anchored_writer::{AnchorRecoveryWork, WalScope},
    command_wal::{PreparedWalFrame, WalFrame},
    dedup_table::DedupSlot64,
    host_contract::DelegationLimits,
    sequencer::LocalFlockSequencer,
};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_world_state::{control_page_cbor::StageS1OriginalLimits, world_event::WorldEvent};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const ACTOR: [u8; 32] = [3; 32];
const EPOCH: u32 = 2;

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!(
            "o7-stage-s1-intent-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        );
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

struct Fixture {
    owner: StageS1IntentOwner,
    lock: LocalFlockSequencer,
    memory: MemoryBudget,
    world: [u8; 16],
    key: ed25519_dalek::SigningKey,
    directory: Directory,
}
impl Fixture {
    fn new() -> Self {
        let directory = Directory::new();
        let lock = LocalFlockSequencer::acquire(&directory.0).unwrap();
        let scope = WalScope::new("fixture-world", "fixture-genesis").unwrap();
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let owner = {
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(32 << 20), 1000, || false).unwrap();
            StageS1IntentOwner::create_genesis(
                &directory.0.join("wal"),
                scope,
                [0; 32],
                WalFence::Local(&lock),
                &mut ctx,
            )
            .unwrap()
        };
        let world = world_wire_id("fixture-world", "fixture-genesis");
        Self {
            owner,
            lock,
            memory,
            world,
            key: ed25519_dalek::SigningKey::from_bytes(&[9; 32]),
            directory,
        }
    }

    fn advance_watermark(&mut self, tick: u64) {
        let receipt = [tick as u8; 32];
        self.owner
            .writer
            .commit(
                &WalFrame {
                    tick,
                    epoch: 1,
                    payload: vec![tick as u8],
                },
                receipt,
                WalFence::Local(&self.lock),
            )
            .unwrap();
        // The fixture seeds only a durable watermark. The missing original
        // receipt proof is deliberate and must always require history.
        self.record_watermark(tick, tick, receipt);
    }

    fn record_watermark(&mut self, tick: u64, sequence: u64, receipt: [u8; 32]) {
        self.owner
            .watermarks
            .prepare_publish_batch(
                &[DedupSlot64 {
                    last_seq: sequence,
                    session_epoch: EPOCH,
                    outcome_code: 0,
                    last_active_window: 0,
                    actor_key_digest: actor_key_digest(self.world, ACTOR),
                    receipt_hash: receipt,
                }],
                &self.memory,
                &mut |_, _| Ok(()),
            )
            .unwrap()
            .install();
        self.owner.watermark_tick = tick;
    }

    fn authority(&self) -> SessionAuthorityView {
        SessionAuthorityView {
            active: true,
            active_session_epoch: EPOCH,
            next_registration_epoch: Some(EPOCH + 1),
            next_revocation_nonce: Some(1),
            session_pubkey: self.key.verifying_key().to_bytes(),
            certificate_digest: [4; 32],
            allowed_scope_mask: SCOPE_GAMEPLAY,
            cumulative_quota_spend: 100,
            max_quota_spend: 100,
            current_tick: self.owner.writer.last_tick(),
        }
    }

    fn encoded(&self, world: [u8; 16], seq: u64, expiry: u64, target: &str) -> Vec<u8> {
        let mut blob_refs = BlobRefList::default();
        blob_refs
            .push(BlobRef {
                cid: [0xff; 32],
                byte_len: 900,
                kind: BlobKind::Blueprint,
            })
            .unwrap();
        self.encoded_with_refs(world, seq, expiry, target, blob_refs)
    }

    fn encoded_with_refs(
        &self,
        world: [u8; 16],
        seq: u64,
        expiry: u64,
        target: &str,
        blob_refs: BlobRefList,
    ) -> Vec<u8> {
        let mut request = IntentEnvelope {
            world_id: world,
            actor_id: ACTOR,
            session_epoch: EPOCH,
            client_seq: seq,
            max_tick_expiry: expiry,
            action: GameplayActionRequest {
                action_id: "move".into(),
                target_agent_id: target.into(),
                actor_agent_id: None,
                player_id: "player".into(),
                public_key: None,
                auth: None,
            },
            blob_refs,
            signature: [0; 64],
        };
        request.sign(&self.key).unwrap();
        request.encode().unwrap()
    }

    fn admit<'owner, 'wire>(
        &'owner mut self,
        intent: VerifiedIntent<'wire>,
        authority: SessionAuthorityView,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<ClassifiedIntent<'owner, 'wire>, HostAdmissionError> {
        self.owner
            .classify_current_intent(WalFence::Local(&self.lock), intent, authority, ctx)
    }

    fn admit_with_assets<'owner, 'wire, 'cas>(
        &'owner mut self,
        original: VerifiedIntent<'wire>,
        authority: SessionAuthorityView,
        scope: &'cas VerifiedAssetScope,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<AssetAdmittedIntent<'owner, 'wire, 'cas>, AssetAdmissionError> {
        self.owner.classify_intent_with_assets(
            WalFence::Local(&self.lock),
            original,
            authority,
            scope,
            ctx,
        )
    }
}

const HISTORY_LIMITS: StageS1OriginalLimits = StageS1OriginalLimits {
    payload_bytes: 1 << 20,
    metadata_bytes: 1 << 20,
    event_bytes: 1 << 20,
};

struct CborBytes<'a>(&'a [u8]);

impl serde::Serialize for CborBytes<'_> {
    fn serialize<S: serde::Serializer>(&self, encoder: S) -> Result<S::Ok, S::Error> {
        encoder.serialize_bytes(self.0)
    }
}

fn commit_original(
    host: &mut Fixture,
    tick: u64,
    sequence: u64,
    original: &[u8],
    preceding: [u8; 32],
    outcome_code: u16,
) -> (IntentReceipt, [u8; 32]) {
    let mut parent = RootSetV1::empty("fixture-world".into(), [7; 32]).unwrap();
    parent.simulation_tick = tick - 1;
    let mut next = parent.clone();
    next.simulation_tick = tick;
    let roots = |root: &RootSetV1| {
        root.canonical_bytes_bounded_with_work(&host.memory, MemoryClass::Ordinary, &mut |_, _| {
            Ok(())
        })
        .unwrap()
    };
    let parent = roots(&parent);
    let next = roots(&next);
    let digest = *blake3::hash(original).as_bytes();
    let receipt = IntentReceipt {
        actor_pubkey: ACTOR,
        session_epoch: EPOCH,
        client_seq: sequence.into(),
        commit_tick: tick.into(),
        original_intent_digest: digest,
        receipt_hash: [tick as u8; 32],
        outcome_code,
    };
    let operations = [(
        1u8, original, digest, 0u32, ACTOR, EPOCH, sequence, 0usize, 0usize, 0u64, &receipt,
    )];
    let consumed = [None::<([u8; 32], u64, u8)>; 8];
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&host.memory, &mut io, work(8 << 20), 1000, || false).unwrap();
    // Encode the frozen Host original tuple independently of the readback.
    let inner = ctx
        .canonical_bytes(
            &(
                "oasis7.host.original.v1",
                tick,
                1u64,
                tick * 1000,
                parent.as_slice(),
                next.as_slice(),
                "state-root",
                "authorization-root",
                "receipts-root",
                preceding,
                [] as [WorldEvent; 0],
                operations,
                (0usize, 0usize),
                consumed,
            ),
            HISTORY_LIMITS.payload_bytes,
        )
        .unwrap();
    let ledger = *blake3::hash(&inner).as_bytes();
    let payload = ctx
        .canonical_bytes(
            &("oasis7.host.sealed-original.v1", CborBytes(&inner), ledger),
            HISTORY_LIMITS.payload_bytes,
        )
        .unwrap();
    let frame = PreparedWalFrame::prepare_with_work(tick, 1, &payload, &host.memory, |v, b| {
        ctx.charge_work(v, b).map_err(std::io::Error::other)
    })
    .unwrap();
    host.owner
        .writer
        .commit_prepared(frame, ledger, WalFence::Local(&host.lock))
        .unwrap();
    (receipt, ledger)
}

fn read_history(
    host: &mut Fixture,
    sequence: u64,
    original: &[u8],
    frames: u64,
    read_work: u64,
) -> Result<Option<IntentReceipt>, HostAdmissionError> {
    let authority = host.authority();
    let mut classify_io = quota();
    let mut classify =
        ControlPageContext::new(&host.memory, &mut classify_io, work(8 << 20), 1000, || {
            false
        })
        .unwrap();
    let query = host.owner.classify_current_intent(
        WalFence::Local(&host.lock),
        intent(host.world, sequence, 4, authority, original),
        authority,
        &mut classify,
    )?;
    assert!(matches!(query.path(), IntentPath::HistoryRequired));
    let mut read_io = quota();
    let mut read =
        ControlPageContext::new(&host.memory, &mut read_io, work(read_work), 1000, || false)
            .unwrap();
    query.read_retained_original(
        WalFence::Local(&host.lock),
        &mut AnchorRecoveryWork {
            frames,
            metadata_ops: 256,
            bytes: 8 << 20,
        },
        HISTORY_LIMITS,
        &mut read,
    )
}

#[test]
fn retained_history_returns_the_exact_old_receipt_only_after_all_frames_pass() {
    let mut host = Fixture::new();
    let first = host.encoded(host.world, 1, 4, "first");
    let second = host.encoded(host.world, 2, 4, "second");
    let (receipt, ledger) = commit_original(&mut host, 1, 1, &first, [0; 32], 0);
    host.record_watermark(1, 1, receipt.receipt_hash);
    let (head, _) = commit_original(&mut host, 2, 2, &second, ledger, 0);
    host.record_watermark(2, 2, head.receipt_hash);

    let exact = read_history(&mut host, 1, &first, 2, 8 << 20).unwrap();
    assert_eq!(exact, Some(receipt));
    let changed = host.encoded(host.world, 1, 4, "different valid signature");
    assert!(matches!(
        read_history(&mut host, 1, &changed, 2, 8 << 20),
        Err(HostAdmissionError::Invalid(_))
    ));
    for (frames, bytes) in [(1, 8 << 20), (2, 32)] {
        assert!(matches!(
            read_history(&mut host, 1, &first, frames, bytes),
            Err(HostAdmissionError::Persistence(ref error))
                if error.kind() == std::io::ErrorKind::Other
        ));
        assert!(!host.owner.writer.is_poisoned());
    }
}

#[test]
fn retained_history_refuses_duplicate_or_wrong_predecessor_after_a_match() {
    for duplicate in [true, false] {
        let mut host = Fixture::new();
        let first = host.encoded(host.world, 1, 4, "first");
        let second = host.encoded(host.world, 2, 4, "second");
        let (receipt, ledger) = commit_original(&mut host, 1, 1, &first, [0; 32], 0);
        host.record_watermark(1, 1, receipt.receipt_hash);
        if duplicate {
            commit_original(&mut host, 2, 1, &first, ledger, 0);
        } else {
            commit_original(&mut host, 2, 2, &second, [0xff; 32], 0);
        }
        // Inject a logically invalid committed suffix without allowing the
        // warm table to fabricate a new valid receipt.
        host.owner.watermark_tick = 2;
        assert!(matches!(
            read_history(&mut host, 1, &first, 2, 8 << 20),
            Err(HostAdmissionError::Persistence(ref error))
                if error.kind() == std::io::ErrorKind::InvalidData
        ));
        assert!(host.owner.writer.is_poisoned());
    }
}

#[test]
fn retained_history_does_not_substitute_a_watermark_for_missing_original() {
    let mut host = Fixture::new();
    let first = host.encoded(host.world, 1, 4, "missing");
    let second = host.encoded(host.world, 2, 4, "retained");
    let (receipt, _) = commit_original(&mut host, 1, 2, &second, [0; 32], 0);
    // Simulate a warm high-water indication beyond the only retained match.
    // No original bytes for sequence one were installed in this fixture.
    host.record_watermark(1, 1, [9; 32]);
    host.record_watermark(1, 2, receipt.receipt_hash);
    assert_eq!(
        read_history(&mut host, 1, &first, 1, 8 << 20).unwrap(),
        None
    );
    assert!(!host.owner.writer.is_poisoned());
}

fn recover_original_ledger(
    directory: &Directory,
    lock: &LocalFlockSequencer,
    memory: &MemoryBudget,
    initial_ledger: [u8; 32],
    frames: u64,
) -> Result<RecoveredIntentLedger, HostAdmissionError> {
    let mut io = quota();
    let mut ctx = ControlPageContext::new(memory, &mut io, work(16 << 20), 1000, || false).unwrap();
    RecoveredIntentLedger::recover(
        &directory.0.join("wal"),
        WalScope::new("fixture-world", "fixture-genesis").unwrap(),
        initial_ledger,
        &mut AnchorRecoveryWork {
            frames,
            metadata_ops: 256,
            bytes: 8 << 20,
        },
        WalFence::Local(lock),
        HISTORY_LIMITS,
        &mut ctx,
    )
}

#[test]
fn recovery_rebuilds_the_paid_original_watermark_and_native_endpoint() {
    for last_sequence in [2, 3] {
        let mut host = Fixture::new();
        let mut ledger = [0; 32];
        let mut expected = None;
        for sequence in 1..=last_sequence {
            let expiry = if sequence == 2 { 1 } else { 4 };
            // An expired signed original is retained as an Intent operation.
            // Keep the fixture's stored outcome opaque to recovery.
            let outcome = if sequence == 2 { 17 } else { 0 };
            let wire = host.encoded(host.world, sequence, expiry, "recovered intent");
            let (receipt, next) =
                commit_original(&mut host, sequence, sequence, &wire, ledger, outcome);
            ledger = next;
            expected = Some(receipt);
        }
        let expected = expected.unwrap();
        let Fixture {
            owner,
            lock,
            memory,
            world,
            directory,
            ..
        } = host;
        drop(owner);
        drop(lock);
        assert_eq!(memory.used(), 0);

        let lock = LocalFlockSequencer::acquire(&directory.0).unwrap();
        let recovered = recover_original_ledger(&directory, &lock, &memory, [0; 32], 3).unwrap();
        let (owner, actual_ledger) = recovered.observed();
        assert_eq!(actual_ledger, ledger);
        assert_eq!(owner.writer.last_tick(), last_sequence);
        assert_eq!(owner.watermark_tick, last_sequence);
        assert!(owner.watermarks.uses_paid_budget(&memory));
        let identity = actor_key_digest(world, ACTOR);
        assert_eq!(
            owner.watermarks.slots(),
            &[DedupSlot64 {
                last_seq: last_sequence,
                session_epoch: EPOCH,
                outcome_code: expected.outcome_code,
                last_active_window: 0,
                actor_key_digest: identity,
                receipt_hash: expected.receipt_hash,
            }]
        );
        assert_eq!(
            owner
                .watermarks
                .classify(&identity, EPOCH, last_sequence + 1),
            SequenceDecision::Execute
        );
        drop(recovered);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn recovery_never_releases_a_prefix_after_a_foreign_or_noncontinuous_original() {
    for (last_sequence, wrong_world, stale_ledger) in [
        (1, false, false),
        (3, false, false),
        (2, true, false),
        (2, false, true),
    ] {
        let mut host = Fixture::new();
        let first = host.encoded(host.world, 1, 4, "first");
        let (_, ledger) = commit_original(&mut host, 1, 1, &first, [0; 32], 0);
        let next_world = if wrong_world { [0xaa; 16] } else { host.world };
        let next_ledger = if stale_ledger { [0xff; 32] } else { ledger };
        let last = host.encoded(next_world, last_sequence, 4, "late refusal");
        commit_original(&mut host, 2, last_sequence, &last, next_ledger, 0);
        let Fixture {
            owner,
            lock,
            memory,
            directory,
            ..
        } = host;
        drop(owner);
        let path = directory.0.join("wal/wal_00000000000000000001.seg");
        let snapshot = std::fs::read(&path).unwrap();
        assert!(recover_original_ledger(&directory, &lock, &memory, [0; 32], 3).is_err());
        assert_eq!(std::fs::read(path).unwrap(), snapshot);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn recovery_refuses_wrong_initial_ledger_and_late_work_without_repair() {
    let mut host = Fixture::new();
    let first = host.encoded(host.world, 1, 4, "first");
    let second = host.encoded(host.world, 2, 4, "second");
    let (_, ledger) = commit_original(&mut host, 1, 1, &first, [0; 32], 0);
    commit_original(&mut host, 2, 2, &second, ledger, 0);
    let Fixture {
        owner,
        lock,
        memory,
        directory,
        ..
    } = host;
    drop(owner);
    let path = directory.0.join("wal/wal_00000000000000000001.seg");
    let snapshot = std::fs::read(&path).unwrap();
    for (ledger, frames) in [([5; 32], 2), ([0; 32], 1)] {
        assert!(recover_original_ledger(&directory, &lock, &memory, ledger, frames).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), snapshot);
        assert_eq!(memory.used(), 0);
    }
    assert!(recover_original_ledger(&directory, &lock, &memory, [0; 32], 2).is_ok());
}

fn intent(
    world: [u8; 16],
    seq: u64,
    expiry: u64,
    authority: SessionAuthorityView,
    signed_bytes: &[u8],
) -> VerifiedIntent<'_> {
    VerifiedIntent {
        world_wire_id: world,
        actor_pubkey: ACTOR,
        session_epoch: EPOCH,
        client_seq: seq,
        max_tick_expiry: expiry,
        signed_bytes,
        delegation: DelegationLimits {
            session_pubkey: authority.session_pubkey,
            certificate_digest: authority.certificate_digest,
            allowed_scope_mask: authority.allowed_scope_mask,
            max_quota_spend: authority.max_quota_spend,
        },
    }
}

fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}
fn work(bytes_remaining: u64) -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000,
        bytes_remaining,
        max_depth: 64,
        max_map_keys: 64,
        max_key_bytes: 512,
    }
}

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
        ControlPageContext::new(&memory, &mut quota, work(1 << 20), 1000, || false).unwrap();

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
    assert_eq!(*parent.watermark_tick, 41);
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
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(2 << 20), 1000, || false).unwrap();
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
    assert_eq!(*parent.watermark_tick, 1);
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
    use super::preparation::PrepareIntentError;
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
                ControlPageContext::new(&memory, &mut io, work(16 << 20), 1000, || false).unwrap();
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
                    ControlPageContext::new(&memory, &mut read_io, work(16 << 20), 1000, || false)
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

#[test]
fn wrong_writer_fence_authority_signature_or_budget_cannot_reach_cas() {
    let mut host = Fixture::new();
    host.advance_watermark(1);
    let authority = host.authority();
    let world = host.world;
    let memory = host.memory.clone();
    let baseline = memory.used();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(1 << 20), 1000, || false).unwrap();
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
        ControlPageContext::new(&foreign_memory, &mut io, work(1 << 20), 1000, || false).unwrap();
    assert!(matches!(
        host.admit(intent(world, 1, 1, authority, &signed), authority, &mut ctx),
        Err(HostAdmissionError::Persistence(_))
    ));
    assert!(ctx.is_poisoned());
    drop(ctx);

    let mut ctx = ControlPageContext::new(&memory, &mut io, work(64), 1000, || false).unwrap();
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
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(1 << 20), 1000, || false).unwrap();
    assert!(matches!(
        host.admit(intent(world, 2, 3, authority, &signed), authority, &mut ctx),
        Err(HostAdmissionError::RecoveryRequired)
    ));
    assert_eq!(host.owner.writer.last_tick(), 2);
    assert_eq!(host.owner.watermarks.slots()[0].last_seq, 1);
    assert!(!host.owner.writer.is_poisoned());
}
