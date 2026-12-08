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
    Revoke,
    ReplayData,
    PrepareFailure,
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
#[test]
fn real_signed_revoke_receipt_uses_result_epoch_without_touching_intent_sequence() {
    bank(Bank::Revoke);
}
#[test]
fn full_replay_data_moves_the_actual_event_graph_and_prepares_ledger_without_new_frame() {
    bank(Bank::ReplayData);
}
#[test]
fn prepare_real_root_phase_n_minus_one_zero_work_cancel_refund_and_latch() {
    bank(Bank::PrepareFailure);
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
    let (original, kind, result_epoch, nonce) = if matches!(case, Bank::Revoke) {
        let mut registry =
            oasis7_world_state::session_delegation::SessionDelegationRegistry::default();
        registry.register(world, &cert.encode(), 1).unwrap();
        let mut revoke = oasis7_proto::orthogonal_intent::SessionRevocation {
            world_id: world,
            actor_id: actor,
            revoked_epoch: 0,
            revocation_nonce: 1,
            signature: [0; 64],
        };
        revoke.sign(&key).unwrap();
        let original = revoke.encode().to_vec();
        let outcome = registry.revoke(world, &original).unwrap();
        assert_eq!(outcome.result_epoch, 1);
        (
            original,
            StageS1OriginalKind::Revoke,
            outcome.result_epoch,
            1,
        )
    } else {
        (cert.encode(), StageS1OriginalKind::Register, 0, 0)
    };
    let receipt = AuthorityOperation {
        actor_pubkey: actor,
        session_epoch: result_epoch,
        commit_tick: 1.into(),
        receipt_hash: [3; 32],
        repeated: false,
    };
    // Real RootSet codec DATA fixture; no Runtime owner or business installation
    // is represented by this test. Full E/Host integration remains separate.
    let roots = RootSetV1::empty("world".into(), [9; 32]).unwrap();
    let events = if matches!(case, Bank::ReplayData) {
        vec![oasis7_runtime::WorldEvent {
            id: 1,
            time: 10,
            caused_by: None,
            body: oasis7_runtime::WorldEventBody::CapabilityAuthorization(
                oasis7_runtime::CapabilityAuthorizationEvent::SessionDelegationRegistered {
                    certificate_bytes: original.clone(),
                    host_tick: 1,
                },
            ),
        }]
    } else {
        vec![]
    };
    let operation = StageS1OperationCommitView {
        original: StageS1Original {
            kind,
            bytes: &original,
        },
        original_digest: *blake3::hash(&original).as_bytes(),
        ordinal: 0,
        actor_pubkey: actor,
        session_epoch: 0,
        sequence_or_nonce: nonce,
        event_range: 0..events.len(),
        actual_spend: 0,
        receipt: if kind == StageS1OriginalKind::Revoke {
            StageS1OperationReceipt::Revoke(&receipt)
        } else {
            StageS1OperationReceipt::Register(&receipt)
        },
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
        events: &events,
        operations: &operations,
        tail_range: events.len()..events.len(),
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
    if matches!(case, Bank::PrepareFailure) {
        drop(ctx);
        // The first bounded RootSet output remains funded while the second
        // exact 64KiB source phase is admitted. This small fixture's remaining
        // canonical maps/frame are strictly below that known source peak.
        let phase = 64 * 1024 + roots.canonical_bytes().unwrap().len();
        for room in [phase - 1, phase] {
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 10_000, || false).unwrap();
            let ballast = memory
                .reserve((32 << 20) - memory.used() - room, MemoryClass::Ordinary)
                .unwrap();
            let held = memory.used();
            let result = ledger.prepare(&view, &mut ctx);
            if room == phase {
                drop(result.unwrap());
                assert!(!ctx.is_poisoned());
            } else {
                let error = result.err().unwrap();
                assert!(matches!(error.get_ref().and_then(|e|e.downcast_ref::<oasis7_formal_protocol::incremental_execution::ExecutionError>()),
                    Some(oasis7_formal_protocol::incremental_execution::ExecutionError::Memory(_))));
                assert!(ctx.is_poisoned());
            }
            assert_eq!(memory.used(), held);
            drop(ballast);
            drop(ctx);
            assert_eq!(ledger.hash, [0; 32]);
            assert!(ledger.warm.entries.iter().all(Option::is_none));
        }
        for cancelled in [false, true] {
            let mut budget = work();
            if !cancelled {
                budget.visits_remaining = 0;
            }
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, budget, 10_000, || cancelled).unwrap();
            let held = memory.used();
            assert!(ledger.prepare(&view, &mut ctx).is_err());
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), held);
            assert_eq!(ledger.hash, [0; 32]);
            assert_eq!(writer.last_tick(), 0);
        }
        return;
    }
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
                OriginalQuery {
                    kind: kind,
                    actor,
                    epoch: 0,
                    sequence: nonce,
                    original: &original,
                },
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
    let decoded = if matches!(case, Bank::ReplayData) {
        // Independent structural oracle establishes the producer's exact inner
        // depth. The sealed bstr wrapper must not add an artificial extra level.
        let serde_cbor::Value::Array(outer) =
            serde_cbor::from_slice(&ready.frame().payload).unwrap()
        else {
            panic!("sealed")
        };
        let serde_cbor::Value::Bytes(inner) = &outer[1] else {
            panic!("inner")
        };
        let shape = oasis7_proto::cbor_decode_preflight::preflight_definite_cbor_v1(
            inner,
            &mut oasis7_proto::cbor_decode_preflight::CborPreflightWorkV1 {
                bytes_remaining: 1 << 24,
                values_remaining: 1 << 24,
                max_depth: 64,
            },
            || false,
        )
        .unwrap();
        let mut depth_io = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let mut budget = work();
        budget.max_depth = shape.max_depth;
        let mut depth_ctx =
            ControlPageContext::new(&memory, &mut depth_io, budget, 10_000, || false).unwrap();
        Some(
            crate::stage_s1_replay_record::OriginalReplayRecord::decode(
                ready.frame(),
                8 << 20,
                &mut depth_ctx,
            )
            .unwrap(),
        )
    } else {
        None
    };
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
                    OriginalQuery {
                        kind: StageS1OriginalKind::Register,
                        actor,
                        epoch: 0,
                        sequence: 0,
                        original: &original
                    },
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
    if let Some(decoded) = decoded {
        let mut replay_ledger = HostLedger::new(world, &mut ctx).unwrap();
        let before = memory.used();
        let state = replay_ledger.prepare_replay(&decoded, &mut ctx).unwrap();
        // Only the actual one-slot candidate and its exact original bytes remain:
        // no new canonical/WalFrame buffer or writer-copy reservation exists.
        assert_eq!(
            memory.used() - before,
            size_of::<Option<WarmProof>>() + original.len()
        );
        state.install();
        assert_eq!(replay_ledger.hash, ledger.hash);
        drop(replay_ledger);
        let pointer = match &decoded.events.as_slice()[0].body {
            oasis7_runtime::WorldEventBody::CapabilityAuthorization(
                oasis7_runtime::CapabilityAuthorizationEvent::SessionDelegationRegistered {
                    certificate_bytes,
                    ..
                },
            ) => certificate_bytes.as_ptr(),
            _ => panic!("actual event graph"),
        };
        let rows = decoded
            .consume(&mut ctx, |meta, rows, _ctx| {
                let borrowed = meta.with_events(rows.as_slice());
                assert_eq!(borrowed.events, events.as_slice());
                let actual = match &rows.as_slice()[0].body {
                    oasis7_runtime::WorldEventBody::CapabilityAuthorization(
                        oasis7_runtime::CapabilityAuthorizationEvent::SessionDelegationRegistered {
                            certificate_bytes,
                            ..
                        },
                    ) => certificate_bytes.as_ptr(),
                    _ => panic!("actual event graph"),
                };
                assert_eq!(actual, pointer, "same paid graph moved, never cloned");
                Ok(rows)
            })
            .unwrap();
        assert_eq!(rows.as_slice(), events.as_slice());
        drop(rows);
        assert_eq!(memory.used(), baseline + original.len());
        return;
    }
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
            OriginalQuery {
                kind: kind,
                actor,
                epoch: 0,
                sequence: nonce,
                original: &original,
            },
            &mut ctx,
        )
        .unwrap()
        .unwrap();
    assert!(matches!(result,OwnedReceipt::Register(r)|OwnedReceipt::Revoke(r) if r==receipt));
    assert!(
        ledger.table.slots().is_empty(),
        "authority nonce/epoch must not enter Intent sequence table"
    );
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
                OriginalQuery {
                    kind: kind,
                    actor,
                    epoch: 0,
                    sequence: nonce,
                    original: &different
                },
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

#[test]
fn new_host_ledger_real_n_minus_one_zero_work_cancel_before_large_initialization() {
    let required = DedupTable::allocation_bytes() + WARM_SLOTS * size_of::<Option<WarmProof>>();
    for room in [required - 1, required] {
        let memory = MemoryBudget::new(1024 + room, 0).unwrap();
        let mut io = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let result = HostLedger::new([0; 16], &mut ctx);
        if room == required {
            let ledger = result.unwrap();
            assert_eq!(memory.used(), 1024 + required);
            drop(ledger);
        } else {
            assert!(result.is_err());
            drop(result);
            assert!(ctx.is_poisoned());
        }
        assert_eq!(memory.used(), 1024);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
    for (visits, bytes, cancelled, success) in [
        (0, 2 * required, false, false),
        (WARM_SLOTS as u64 + 1, 2 * required - 1, false, false),
        (WARM_SLOTS as u64 + 1, 2 * required, false, true),
        (WARM_SLOTS as u64 + 1, 2 * required, true, false),
    ] {
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut io = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let mut budget = work();
        budget.visits_remaining = visits;
        budget.bytes_remaining = bytes as u64;
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, budget, 1000, || cancelled).unwrap();
        let baseline = memory.used();
        let result = HostLedger::new([0; 16], &mut ctx);
        if success {
            drop(result.unwrap());
            assert!(!ctx.is_poisoned());
        } else {
            assert!(result.is_err());
            drop(result);
            assert!(ctx.is_poisoned());
        }
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
