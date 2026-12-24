#[path = "stage_s1_expired_original_tests.rs"]
mod expired_original;
#[path = "stage_s1_ordered_intent_prefix_tests.rs"]
mod ordered_prefix;
#[path = "stage_s1_resume_records_tests.rs"]
mod resume_records;

use super::recovery::{IntentRecoveryGenesis, RecoveredIntentLedger};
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
                ControlPageContext::new(&memory, &mut io, work(32 << 20), 1000, no_stop).unwrap();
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
            .table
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
        self.bind_fixture_tip(tick);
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
    commit_original_from(
        host,
        tick,
        sequence,
        original,
        preceding,
        outcome_code,
        tick - 1,
    )
}

fn commit_original_from(
    host: &mut Fixture,
    tick: u64,
    sequence: u64,
    original: &[u8],
    preceding: [u8; 32],
    outcome_code: u16,
    parent_tick: u64,
) -> (IntentReceipt, [u8; 32]) {
    let mut parent = RootSetV1::empty("fixture-world".into(), [7; 32]).unwrap();
    parent.simulation_tick = parent_tick;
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
        ControlPageContext::new(&host.memory, &mut io, work(8 << 20), 1000, no_stop).unwrap();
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
        ControlPageContext::new(&host.memory, &mut read_io, work(read_work), 1000, no_stop)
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
        host.bind_fixture_tip(2);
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
    let roots = RootSetV1::empty("fixture-world".into(), [7; 32]).unwrap();
    recover_original_ledger_from(directory, lock, memory, initial_ledger, frames, &roots)
}

fn recover_original_ledger_from(
    directory: &Directory,
    lock: &LocalFlockSequencer,
    memory: &MemoryBudget,
    initial_ledger: [u8; 32],
    frames: u64,
    roots: &RootSetV1,
) -> Result<RecoveredIntentLedger, HostAdmissionError> {
    let mut io = quota();
    let mut ctx = ControlPageContext::new(memory, &mut io, work(16 << 20), 1000, no_stop).unwrap();
    RecoveredIntentLedger::recover(
        &directory.0.join("wal"),
        IntentRecoveryGenesis {
            roots,
            genesis_ref: "fixture-genesis",
            ledger: initial_ledger,
        },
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
        let mut expected_roots = RootSetV1::empty("fixture-world".into(), [7; 32]).unwrap();
        expected_roots.simulation_tick = last_sequence;
        assert_eq!(recovered.observed_roots(), expected_roots.digest().unwrap());
        assert_eq!(owner.writer.last_tick(), last_sequence);
        assert_eq!(owner.watermarks.binding.tick, last_sequence);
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
fn recovery_refuses_the_same_wal_scope_with_a_different_canonical_genesis() {
    let mut host = Fixture::new();
    let original = host.encoded(host.world, 1, 4, "first canonical transition");
    commit_original(&mut host, 1, 1, &original, [0; 32], 0);
    let Fixture {
        owner,
        lock,
        memory,
        directory,
        ..
    } = host;
    drop(owner);
    let path = directory.0.join("wal/wal_00000000000000000001.seg");
    let before = std::fs::read(&path).unwrap();
    let different = RootSetV1::empty("fixture-world".into(), [8; 32]).unwrap();
    assert!(
        recover_original_ledger_from(&directory, &lock, &memory, [0; 32], 2, &different).is_err()
    );
    assert_eq!(std::fs::read(path).unwrap(), before);
    assert_eq!(memory.used(), 0);
    assert!(recover_original_ledger(&directory, &lock, &memory, [0; 32], 2).is_ok());
}

#[test]
fn recovery_refuses_a_late_root_fork_even_when_the_original_ledger_links() {
    let mut host = Fixture::new();
    let first = host.encoded(host.world, 1, 4, "first");
    let (_, ledger) = commit_original(&mut host, 1, 1, &first, [0; 32], 0);
    let second = host.encoded(host.world, 2, 4, "forked second root");
    commit_original_from(&mut host, 2, 2, &second, ledger, 0, 0);
    let Fixture {
        owner,
        lock,
        memory,
        directory,
        ..
    } = host;
    drop(owner);
    let path = directory.0.join("wal/wal_00000000000000000001.seg");
    let before = std::fs::read(&path).unwrap();
    assert!(matches!(
        recover_original_ledger(&directory, &lock, &memory, [0; 32], 3),
        Err(HostAdmissionError::Persistence(ref error))
            if error.kind() == std::io::ErrorKind::InvalidData
                && error.to_string() == "Stage S1 original RootSet continuity"
    ));
    assert_eq!(std::fs::read(path).unwrap(), before);
    assert_eq!(memory.used(), 0);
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

#[path = "stage_s1_intent_writer_lease_tests.rs"]
mod writer_lease;
