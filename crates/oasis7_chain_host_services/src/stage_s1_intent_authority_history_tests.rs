use super::super::StageS1IntentOwner;
use super::*;
use crate::stage_s1_intent_classification::no_stop;
use ed25519_dalek::SigningKey;
use oasis7_formal_protocol::{incremental_execution::RootSetV1, incremental_value::ValueIoBudget};
use oasis7_proto::{
    memory_budget::MemoryBudget,
    orthogonal_intent::{BlobRefList, SCOPE_GAMEPLAY, world_wire_id},
};
use oasis7_runtime::stage_s1::{
    anchored_writer::WalScope,
    dedup_table::DedupTable,
    prepared_original::prepare_stage_s1_original_frame,
    sequencer::{EpochFencedSequencer, LocalFlockSequencer},
};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_world_state::{
    control_page_cbor::{StageS1OriginalOperation, StageS1OriginalWrite},
    world_event::{CapabilityAuthorizationEvent, WorldEvent, WorldEventBody},
};
use std::{
    cell::Cell,
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

const WORLD: &str = "authority-history";
const GENESIS: &str = "authority-history-genesis";
// Genesis initializes the fixed paid table before it touches the WAL. Keep
// that exact Work admission separate from the history scan's own fixed quota.
const GENESIS_WORK_BYTES: u64 = DedupTable::allocation_bytes() as u64;
const LIMITS: StageS1OriginalLimits = StageS1OriginalLimits {
    payload_bytes: 64 << 10,
    metadata_bytes: 64 << 10,
    event_bytes: 64 << 10,
};

struct Folder(PathBuf);
impl Drop for Folder {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn temporary_dir() -> Folder {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = Folder(std::env::temp_dir().join(format!(
        "o7-stage-s1-authority-history-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )));
    fs::create_dir(&root.0).unwrap();
    root
}

struct Fixture {
    owner: StageS1IntentOwner,
    lock: LocalFlockSequencer,
    memory: MemoryBudget,
    wire: [u8; 16],
    root: Folder,
}

impl Fixture {
    fn new(genesis: &str) -> Self {
        let root = temporary_dir();
        let lock = LocalFlockSequencer::acquire(&root.0).unwrap();
        let scope = WalScope::new(WORLD, genesis).unwrap();
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let owner = StageS1IntentOwner::create_genesis(
            &root.0.join("wal"),
            scope,
            [0; 32],
            WalFence::Local(&lock),
            &mut context_with_bytes(&memory, &mut quota(), GENESIS_WORK_BYTES, no_stop),
        )
        .unwrap();
        Self {
            owner,
            lock,
            memory,
            wire: world_wire_id(WORLD, genesis),
            root,
        }
    }

    fn committed_files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fs::read_dir(self.root.0.join("wal"))
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                let data = fs::read(&path).unwrap();
                (path, data)
            })
            .collect()
    }

    fn append(
        &mut self,
        signed: SessionAuthorityOriginal<'_>,
    ) -> (AuthorityOperation, [u8; 32], [u8; 32]) {
        let mut io = quota();
        let mut ctx = context(&self.memory, &mut io, no_stop);
        let parent = self
            .owner
            .qualify_intent_parent(WalFence::Local(&self.lock), &mut ctx)
            .unwrap();
        let tip = *parent.append.tip();
        let tick = tip.tick() + 1;
        let (kind, bytes, actor, epoch, sequence, result_epoch, event) = match signed {
            SessionAuthorityOriginal::Register(bytes) => {
                let cert = SessionDelegationCert::decode(bytes).unwrap();
                (
                    StageS1OriginalKind::Register,
                    bytes,
                    cert.actor_id,
                    cert.session_epoch,
                    u64::from(cert.session_epoch),
                    cert.session_epoch,
                    CapabilityAuthorizationEvent::SessionDelegationRegistered {
                        certificate_bytes: bytes.to_vec(),
                        host_tick: tick,
                    },
                )
            }
            SessionAuthorityOriginal::Revoke(bytes) => {
                let revoke = SessionRevocation::decode(bytes).unwrap();
                (
                    StageS1OriginalKind::Revoke,
                    bytes,
                    revoke.actor_id,
                    revoke.revoked_epoch,
                    revoke.revocation_nonce,
                    revoke.revoked_epoch + 1,
                    CapabilityAuthorizationEvent::SessionDelegationRevoked {
                        revocation_bytes: bytes.to_vec(),
                        host_tick: tick,
                    },
                )
            }
        };
        let event = WorldEvent {
            id: tick,
            time: tick,
            caused_by: None,
            body: WorldEventBody::CapabilityAuthorization(event),
        };
        let mut receipt_hash = [0; 32];
        hex::decode_to_slice(
            ctx.canonical_sha256(&event).unwrap().as_bytes(),
            &mut receipt_hash,
        )
        .unwrap();
        let receipt = AuthorityOperation {
            actor_pubkey: actor,
            session_epoch: result_epoch,
            commit_tick: tick.into(),
            receipt_hash,
            repeated: false,
        };
        let operation = StageS1OriginalOperation {
            kind,
            original: bytes.to_vec(),
            actor,
            epoch,
            sequence,
            receipt: match kind {
                StageS1OriginalKind::Register => StageS1OriginalReceipt::Register(receipt.clone()),
                StageS1OriginalKind::Revoke => StageS1OriginalReceipt::Revoke(receipt.clone()),
                StageS1OriginalKind::Intent => unreachable!(),
            },
            digest: *blake3::hash(bytes).as_bytes(),
            ordinal: 0,
            event_start: 0,
            event_end: 1,
            spend: 0,
        };
        // Only the physical original/ledger is under test, not semantic GEN or
        // the authority writer's eligibility. No business World is constructed.
        let mut roots = RootSetV1::empty(WORLD.into(), [9; 32]).unwrap();
        roots.simulation_tick = tick - 1;
        let before = roots.canonical_bytes().unwrap();
        roots.simulation_tick = tick;
        let after = roots.canonical_bytes().unwrap();
        let (prepared, ledger) = prepare_stage_s1_original_frame(
            &mut ctx,
            &StageS1OriginalWrite {
                identity: StageS1OriginalExpectation {
                    tick,
                    leader_epoch: 1,
                    parent_ledger: tip.ledger(),
                },
                deterministic_time_ms: tick * 1000,
                parent_roots: &before,
                next_roots: &after,
                state_root: "fixture-state",
                authorization_root: "fixture-auth",
                receipts_root: &hex::encode(receipt_hash),
                operations: &[operation],
                events: &[event],
                tail: 1..1,
                consumed: &BlobRefList::default(),
            },
            LIMITS,
        )
        .unwrap();
        parent
            .append
            .commit_prepared_confirmed(
                prepared,
                ledger,
                WalFence::Local(&self.lock),
                |visits, bytes| ctx.charge_work(visits, bytes).map_err(io::Error::other),
            )
            .unwrap();
        parent.binding.tick = tick;
        parent.binding.ledger = ledger;
        (receipt, tip.ledger(), ledger)
    }

    fn read(
        &mut self,
        signed: SessionAuthorityOriginal<'_>,
        frames: u64,
        cancel: impl FnMut() -> bool,
    ) -> Result<Option<ReservedValue<RetainedAuthorityOriginal>>, HostAdmissionError> {
        let mut io = quota();
        let mut ctx = context(&self.memory, &mut io, cancel);
        self.owner
            .qualify_intent_parent(WalFence::Local(&self.lock), &mut ctx)?
            .read_retained_authority_original(
                signed,
                WalFence::Local(&self.lock),
                &mut AnchorRecoveryWork {
                    metadata_ops: 256,
                    bytes: 8 << 20,
                    frames,
                },
                LIMITS,
                &mut ctx,
            )
    }
}

fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}

fn context<'a, C: FnMut() -> bool>(
    memory: &'a MemoryBudget,
    quota: &'a mut ValueIoBudget,
    cancel: C,
) -> ControlPageContext<'a, C> {
    context_with_bytes(memory, quota, 8 << 20, cancel)
}

fn context_with_bytes<'a, C: FnMut() -> bool>(
    memory: &'a MemoryBudget,
    quota: &'a mut ValueIoBudget,
    bytes_remaining: u64,
    cancel: C,
) -> ControlPageContext<'a, C> {
    ControlPageContext::new(
        memory,
        quota,
        CanonicalCborWorkV1 {
            visits_remaining: 100_000,
            bytes_remaining,
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 512,
        },
        1_000,
        cancel,
    )
    .unwrap()
}

fn registration(world: [u8; 16], session: u8) -> Vec<u8> {
    let key = SigningKey::from_bytes(&[31; 32]);
    let mut cert = SessionDelegationCert {
        world_id: world,
        actor_id: key.verifying_key().to_bytes(),
        session_pubkey: SigningKey::from_bytes(&[session; 32])
            .verifying_key()
            .to_bytes(),
        session_epoch: 0,
        issued_at_tick: 1,
        expires_at_tick: 1,
        allowed_scope_mask: SCOPE_GAMEPLAY,
        max_quota_spend: 10,
        master_signature: [0; 64],
    };
    cert.sign(&key).unwrap();
    cert.encode()
}

fn revocation(world: [u8; 16], epoch: u32, nonce: u64) -> [u8; 128] {
    let key = SigningKey::from_bytes(&[31; 32]);
    let mut revoke = SessionRevocation {
        world_id: world,
        actor_id: key.verifying_key().to_bytes(),
        revoked_epoch: epoch,
        revocation_nonce: nonce,
        signature: [0; 64],
    };
    revoke.sign(&key).unwrap();
    revoke.encode()
}

#[test]
fn stage_s1_authority_history_reads_exact_old_originals_from_one_physical_owner() {
    let mut host = Fixture::new(GENESIS);
    let register = registration(host.wire, 13);
    let revoke = revocation(host.wire, 0, 1);
    let registered = SessionAuthorityOriginal::Register(&register);
    let revoked = SessionAuthorityOriginal::Revoke(&revoke);
    let first = host.append(registered);
    let second = host.append(revoked);
    let originals = host.committed_files();

    for (query, bytes, expected) in [
        (registered, register.as_slice(), first),
        (revoked, &revoke, second.clone()),
    ] {
        let baseline = host.memory.used();
        let proof = host.read(query, 2, no_stop).unwrap().unwrap();
        assert_eq!(proof.receipt(), &expected.0);
        assert_eq!(proof.operation_digest, *blake3::hash(bytes).as_bytes());
        assert_eq!(
            (proof.parent_ledger, proof.frame_ledger),
            (expected.1, expected.2)
        );
        assert_eq!((proof.tip.tick(), proof.tip.ledger()), (2, second.2));
        assert_eq!(
            host.memory.used(),
            baseline + size_of::<RetainedAuthorityOriginal>()
        );
        drop(proof);
        assert_eq!(host.memory.used(), baseline);
    }

    let changed_register = registration(host.wire, 14);
    let changed_epoch = revocation(host.wire, 1, 1);
    for changed in [
        SessionAuthorityOriginal::Register(&changed_register),
        SessionAuthorityOriginal::Revoke(&changed_epoch),
    ] {
        assert!(matches!(
            host.read(changed, 2, no_stop),
            Err(HostAdmissionError::Invalid(_))
        ));
    }
    let absent = revocation(host.wire, 0, 2);
    assert!(
        host.read(SessionAuthorityOriginal::Revoke(&absent), 2, no_stop)
            .unwrap()
            .is_none()
    );
    let mut other_world = Fixture::new("different-genesis");
    assert!(matches!(
        other_world.read(registered, 2, no_stop),
        Err(HostAdmissionError::Unauthorized(_))
    ));
    let mut another_owner = Fixture::new(GENESIS);
    assert!(
        another_owner
            .read(registered, 2, no_stop)
            .unwrap()
            .is_none()
    );
    let mut unsigned = revoke;
    unsigned[127] ^= 1;
    assert!(matches!(
        host.read(SessionAuthorityOriginal::Revoke(&unsigned), 2, no_stop),
        Err(HostAdmissionError::Unauthorized(_))
    ));

    // A second owner with the same wire World is not the physical fence of
    // this qualified writer, even if an otherwise exact original is supplied.
    let mut io = quota();
    let mut ctx = context(&host.memory, &mut io, no_stop);
    let parent = host
        .owner
        .qualify_intent_parent(WalFence::Local(&host.lock), &mut ctx)
        .unwrap();
    let denied = parent.read_retained_authority_original(
        registered,
        WalFence::Local(&another_owner.lock),
        &mut AnchorRecoveryWork {
            metadata_ops: 256,
            bytes: 8 << 20,
            frames: 2,
        },
        LIMITS,
        &mut ctx,
    );
    assert_intent_authority_history_err(&denied, "denied");
    assert!(!host.owner.writer.is_poisoned());
    assert_eq!(host.committed_files(), originals);
}

#[test]
fn stage_s1_authority_history_never_releases_a_match_after_late_failure() {
    let mut host = Fixture::new(GENESIS);
    let register = registration(host.wire, 13);
    let revoke = revocation(host.wire, 0, 1);
    host.append(SessionAuthorityOriginal::Register(&register));
    let query = SessionAuthorityOriginal::Revoke(&revoke);
    host.append(query);
    let originals = host.committed_files();
    let baseline = host.memory.used();

    let polls = Cell::new(0);
    assert!(
        host.read(query, 2, || {
            polls.set(polls.get() + 1);
            false
        })
        .unwrap()
        .is_some()
    );
    let last = polls.get();
    polls.set(0);
    let cancelled = host.read(query, 2, || {
        polls.set(polls.get() + 1);
        polls.get() == last
    });
    assert_intent_authority_history_err(&cancelled, "cancelled");
    assert_eq!(polls.get(), last, "stop on the final post-scan poll");
    assert!(!host.owner.writer.is_poisoned());
    assert_eq!(host.memory.used(), baseline);
    assert_eq!(host.committed_files(), originals);

    // An exact early match cannot escape a later unpaid physical frame.
    assert_intent_authority_history_err(
        &host.read(SessionAuthorityOriginal::Register(&register), 1, no_stop),
        "host.read(SessionAuthorityOriginal::Register(&register), 1, no_stop)",
    );
    assert_eq!(host.memory.used(), baseline);
    assert_eq!(host.committed_files(), originals);

    // Fault injection: a duplicate committed identity is not proof of a
    // valid replay even when its bytes, native event and guard are intact.
    host.append(query);
    let duplicate = host.committed_files();
    assert_intent_authority_history_err(
        &host.read(query, 3, no_stop),
        "host.read(query, 3, no_stop)",
    );
    assert!(host.owner.writer.is_poisoned());
    assert_eq!(host.memory.used(), baseline);
    assert_eq!(host.committed_files(), duplicate);
}

#[test]
fn stage_s1_authority_history_refuses_a_new_epoch_on_the_original_loan() {
    let root = temporary_dir();
    let wal = root.0.join("wal");
    let lease = root.0.join("LEASE");
    let world = world_wire_id(WORLD, GENESIS);
    let old = EpochFencedSequencer::acquire(&lease, world, 1, 3).unwrap();
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let scope = WalScope::new(WORLD, GENESIS).unwrap();
    let create = |bytes| {
        StageS1IntentOwner::create_genesis(
            &wal,
            scope,
            [0; 32],
            WalFence::Fenced(&old, 2),
            &mut context_with_bytes(&memory, &mut quota(), bytes, no_stop),
        )
    };
    assert!(matches!(
        create(GENESIS_WORK_BYTES - 1),
        Err(HostAdmissionError::Persistence(_))
    ));
    assert!(!wal.exists());
    assert_eq!(memory.used(), 0);
    let mut owner = create(GENESIS_WORK_BYTES).unwrap();
    assert_eq!(memory.used(), GENESIS_WORK_BYTES as usize);

    let mut io = quota();
    let mut ctx = context(&memory, &mut io, no_stop);
    let parent = owner
        .qualify_intent_parent(WalFence::Fenced(&old, 2), &mut ctx)
        .unwrap();
    let next = EpochFencedSequencer::acquire(&lease, world, 4, 7).unwrap();
    let original = registration(world, 13);
    assert!(matches!(
        parent.read_retained_authority_original(
            SessionAuthorityOriginal::Register(&original),
            WalFence::Fenced(&next, 4),
            &mut AnchorRecoveryWork {
                metadata_ops: 0,
                bytes: 0,
                frames: 0
            },
            LIMITS,
            &mut ctx,
        ),
        Err(HostAdmissionError::RecoveryRequired)
    ));
    assert_eq!(owner.writer.last_tick(), 0);
    assert!(!owner.writer.is_poisoned());
}

#[test]
fn resume_distinguishes_direct_rotation_from_incomplete_or_forged_history() {
    for case in ["rotate", "missing", "forged", "duplicate", "expired"] {
        let mut host = Fixture::new(GENESIS);
        let opening = registration(host.wire, 13);
        if case != "missing" {
            host.append(SessionAuthorityOriginal::Register(&opening));
        }
        let mut next = SessionDelegationCert::decode(&registration(host.wire, 14)).unwrap();
        next.session_epoch = 1;
        if case != "expired" {
            next.expires_at_tick = 4;
        }
        next.sign(&SigningKey::from_bytes(&[31; 32])).unwrap();
        let mut bytes = next.encode();
        if case == "forged" {
            *bytes.last_mut().unwrap() ^= 1;
        }
        let (receipt, _, _) = host.append(SessionAuthorityOriginal::Register(&bytes));
        if case == "duplicate" {
            host.append(SessionAuthorityOriginal::Register(&bytes));
        }
        let mut io = quota();
        let mut ctx = context(&host.memory, &mut io, no_stop);
        let result = host
            .owner
            .qualify_intent_parent(WalFence::Local(&host.lock), &mut ctx)
            .unwrap()
            .read_resume_records(
                next.actor_id,
                0,
                WalFence::Local(&host.lock),
                &mut AnchorRecoveryWork {
                    metadata_ops: 256,
                    bytes: 8 << 20,
                    frames: 4,
                },
                LIMITS,
                &mut ctx,
            );
        match case {
            "rotate" => {
                let (_, result) = result.unwrap();
                let proof = result.closed_epoch.as_ref().unwrap();
                assert_eq!(
                    proof.cause,
                    oasis7_client_api::orthogonal_response::EpochClosure::Rotated
                );
                assert_eq!(
                    proof.registration_digest,
                    *blake3::hash(&opening).as_bytes()
                );
                assert_eq!(proof.original_digest, *blake3::hash(&bytes).as_bytes());
                assert_eq!(proof.receipt, receipt);
                assert!(result.records.is_empty());
            }
            "missing" => assert!(result.unwrap().1.closed_epoch.is_none()),
            _ => assert!(
                matches!(result, Err(HostAdmissionError::Persistence(ref e)) if e.kind()==io::ErrorKind::InvalidData),
                "{case}"
            ),
        }
    }
}

fn assert_intent_authority_history_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
