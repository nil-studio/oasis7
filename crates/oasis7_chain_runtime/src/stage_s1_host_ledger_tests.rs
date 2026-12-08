//! DATA/Host persistence banks only. These fixtures do not qualify Runtime E,
//! fabricated business transitions, full replay, performance or Stage S1 ACK.
use super::*;
use oasis7_formal_protocol::{incremental_execution::RootSetV1, incremental_value::ValueIoBudget};
use oasis7_hosted_access::auth_storage::ExclusiveDirectoryProcessLock;
use oasis7_proto::{
    memory_budget::MemoryBudget,
    orthogonal_intent::{SessionDelegationCert, world_wire_id},
};
use oasis7_runtime::stage_s1::{
    anchored_writer::{AnchorRecoveryWork, AnchoredWriter, WalFence, WalScope},
    prepared_batch::{StageS1OperationCommitView, StageS1Original},
    sequencer::LocalFlockSequencer,
};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture {
    root: PathBuf,
    lock: Option<LocalFlockSequencer>,
    process: Option<ExclusiveDirectoryProcessLock>,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "o7-host-data-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("world")).unwrap();
        let process =
            Some(ExclusiveDirectoryProcessLock::try_acquire(&root.join("world")).unwrap());
        let lock = Some(LocalFlockSequencer::acquire(&root.join("world")).unwrap());
        Self {
            root,
            lock,
            process,
        }
    }
    fn fence(&self) -> WalFence<'_> {
        WalFence::Local(self.lock.as_ref().unwrap())
    }
    fn writer(&self) -> AnchoredWriter {
        AnchoredWriter::create_genesis(
            &self.root.join("world/wal"),
            WalScope::new("world", "genesis").unwrap(),
            [0; 32],
            self.fence(),
        )
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        drop(self.lock.take());
        drop(self.process.take());
        fs::remove_dir_all(&self.root).unwrap();
    }
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 36,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 1024,
    }
}
#[derive(Clone, Copy)]
enum Bank {
    Normal,
    DropAfterSync,
    InvalidTyped,
}
#[test]
fn host_data_abort_durable_install_and_exact_cold_receipt_refund() {
    bank(Bank::Normal);
}
#[test]
fn durable_endpoint_without_live_install_poison_closes_next_commit() {
    bank(Bank::DropAfterSync);
}
#[test]
fn crc_guard_valid_but_invalid_inner_typed_record_poison_closes_writer() {
    bank(Bank::InvalidTyped);
}
fn bank(case: Bank) {
    let f = Fixture::new();
    let mut writer = f.writer();
    assert!(ExclusiveDirectoryProcessLock::try_acquire(&f.root.join("world")).is_err());
    let world = world_wire_id("world", "genesis");
    let key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    let actor = key.verifying_key().to_bytes();
    let mut cert = SessionDelegationCert {
        world_id: world,
        actor_id: actor,
        session_pubkey: actor,
        session_epoch: 0,
        issued_at_tick: 0,
        expires_at_tick: 100,
        allowed_scope_mask: 1,
        max_quota_spend: 100,
        master_signature: [0; 64],
    };
    cert.sign(&key).unwrap();
    cert.verify(1, 0, 1, 0).unwrap();
    let original = cert.encode();
    let receipt = AuthorityOperation {
        actor_pubkey: actor,
        session_epoch: 0,
        commit_tick: 1.into(),
        receipt_hash: [3; 32],
        repeated: false,
    };
    // Real RootSet codec DATA fixture; no Runtime owner or business installation
    // is represented by this test. Full E/Host integration remains separate.
    let roots = RootSetV1::empty("world".into(), [9; 32]).unwrap();
    let operation = StageS1OperationCommitView {
        original: StageS1Original {
            kind: StageS1OriginalKind::Register,
            bytes: &original,
        },
        original_digest: *blake3::hash(&original).as_bytes(),
        ordinal: 0,
        actor_pubkey: actor,
        session_epoch: 0,
        sequence_or_nonce: 0,
        event_range: 0..0,
        actual_spend: 0,
        receipt: StageS1OperationReceipt::Register(&receipt),
    };
    let operations = [operation];
    let consumed = Default::default();
    let view = StageS1OriginalCommitView {
        commit_tick: 1,
        deterministic_time_ms: 10,
        leader_epoch: 1,
        parent_roots: &roots,
        next_roots: &roots,
        legacy_state_root: "state",
        legacy_authorization_root: "auth",
        legacy_receipts_root: "receipts",
        events: &[],
        operations: &operations,
        tail_range: 0..0,
        consumed: &consumed,
    };
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut io = ValueIoBudget {
        nodes_remaining: 1_000_000,
        read_bytes_remaining: 1 << 32,
        write_bytes_remaining: 1 << 32,
    };
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10_000, || false).unwrap();
    let mut ledger = HostLedger::new(world, &mut ctx).unwrap();
    let baseline = memory.used();
    drop(ledger.prepare(&view, &mut ctx).unwrap());
    assert_eq!(ledger.hash, [0; 32]);
    assert!(ledger.warm.entries.iter().all(Option::is_none));
    assert_eq!(writer.last_tick(), 0);
    assert_eq!(memory.used(), baseline);
    let ready = ledger.prepare(&view, &mut ctx).unwrap();
    if matches!(case, Bank::InvalidTyped) {
        // Deliberately malformed fixture construction is outside the production
        // reader. The actual writer supplies valid CRC/Guard for these bytes.
        let parsed: serde_cbor::Value = serde_cbor::from_slice(&ready.frame().payload).unwrap();
        let serde_cbor::Value::Array(outer) = parsed else {
            panic!("sealed tuple")
        };
        let serde_cbor::Value::Bytes(mut inner) = outer[1].clone() else {
            panic!("inner bytes")
        };
        let domain = b"oasis7.host.original.v1";
        let at = inner
            .windows(domain.len())
            .position(|b| b == domain)
            .unwrap();
        inner[at + domain.len() - 1] = b'0';
        let hash = *blake3::hash(&inner).as_bytes();
        let malformed = serde_cbor::Value::Array(vec![
            outer[0].clone(),
            serde_cbor::Value::Bytes(inner),
            serde_cbor::value::to_value(hash).unwrap(),
        ]);
        let encoded = ctx.canonical_bytes(&malformed, 1 << 20).unwrap();
        let frame = WalFrame {
            tick: 1,
            epoch: 1,
            payload: encoded.as_slice().to_vec(),
        };
        writer.commit(&frame, hash, f.fence()).unwrap();
        drop(frame);
        drop(encoded);
        drop(ready);
        let mut scan = AnchorRecoveryWork {
            metadata_ops: 1000,
            frames: 1000,
            bytes: 1 << 24,
        };
        let error = ledger
            .lookup_cold(
                &mut writer,
                &mut scan,
                f.fence(),
                StageS1OriginalKind::Register,
                actor,
                0,
                0,
                &original,
                &mut ctx,
            )
            .err()
            .unwrap();
        assert!(
            error.to_string().contains("Action original encoding"),
            "{error}"
        );
        assert!(writer.is_poisoned());
        assert!(ctx.is_poisoned());
        return;
    }
    writer
        .commit(ready.frame(), ready.ledger_hash(), f.fence())
        .unwrap();
    if matches!(case, Bank::DropAfterSync) {
        drop(ready);
        assert_eq!(ledger.hash, [0; 32]);
        let mut scan = AnchorRecoveryWork {
            metadata_ops: 1000,
            frames: 1000,
            bytes: 1 << 24,
        };
        assert!(
            ledger
                .lookup_cold(
                    &mut writer,
                    &mut scan,
                    f.fence(),
                    StageS1OriginalKind::Register,
                    actor,
                    0,
                    0,
                    &original,
                    &mut ctx
                )
                .is_err()
        );
        assert!(writer.is_poisoned());
        let next = WalFrame {
            tick: 2,
            epoch: 1,
            payload: vec![0],
        };
        assert!(writer.commit(&next, [1; 32], f.fence()).is_err());
        return;
    }
    ready.install();
    assert_eq!(memory.used(), baseline + original.len());
    let retained = memory.used();
    let mut scan = AnchorRecoveryWork {
        metadata_ops: 1000,
        frames: 1000,
        bytes: 1 << 24,
    };
    let result = ledger
        .lookup_cold(
            &mut writer,
            &mut scan,
            f.fence(),
            StageS1OriginalKind::Register,
            actor,
            0,
            0,
            &original,
            &mut ctx,
        )
        .unwrap()
        .unwrap();
    assert!(matches!(result,OwnedReceipt::Register(r) if r==receipt));
    assert_eq!(memory.used(), retained);
    let mut different = original.clone();
    different[0] ^= 1;
    let mut scan = AnchorRecoveryWork {
        metadata_ops: 1000,
        frames: 1000,
        bytes: 1 << 24,
    };
    assert!(
        ledger
            .lookup_cold(
                &mut writer,
                &mut scan,
                f.fence(),
                StageS1OriginalKind::Register,
                actor,
                0,
                0,
                &different,
                &mut ctx
            )
            .is_err()
    );
    assert!(
        !writer.is_poisoned(),
        "different request original cannot poison valid stored history"
    );
    assert_eq!(memory.used(), retained);
    drop(ledger);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}
