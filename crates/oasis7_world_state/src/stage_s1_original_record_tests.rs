use super::*;
use crate::world_event::WorldEventBody;
use oasis7_formal_protocol::incremental_execution::RootSetV1;
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleCallFailure};

const EXPECTED: StageS1OriginalExpectation = StageS1OriginalExpectation {
    tick: 40,
    leader_epoch: 2,
    parent_ledger: [8; 32],
};
const LIMITS: StageS1OriginalLimits = StageS1OriginalLimits {
    payload_bytes: 1 << 20,
    metadata_bytes: 1 << 20,
    event_bytes: 1 << 20,
};

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 1 << 24,
        bytes_remaining: 1 << 29,
        max_depth: 48,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    }
}

fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}

struct OriginalFixture {
    parent_roots: ReservedValue<Vec<u8>>,
    next_roots: ReservedValue<Vec<u8>>,
    events: [WorldEvent; 3],
    memory: MemoryBudget,
}

impl OriginalFixture {
    fn new() -> Self {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let parent = RootSetV1::empty("o7-original".into(), [7; 32]).unwrap();
        let mut next = parent.clone();
        next.simulation_tick = EXPECTED.tick;
        let roots = |root: &RootSetV1| {
            root.canonical_bytes_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |_, _| {
                Ok(())
            })
            .unwrap()
        };
        Self {
            parent_roots: roots(&parent),
            next_roots: roots(&next),
            events: [21, 22, 23].map(|id| WorldEvent {
                id,
                time: EXPECTED.tick,
                caused_by: None,
                body: WorldEventBody::ModuleCallFailed(ModuleCallFailure {
                    module_id: "module".into(),
                    trace_id: "trace".into(),
                    code: ModuleCallErrorCode::Trap,
                    detail: "fixture original".into(),
                }),
            }),
            memory,
        }
    }

    fn encode(&self, first_end: usize, nonminimal_tick: bool) -> ReservedValue<Vec<u8>> {
        let actor = [7; 32];
        let intent = [1u8, 3, 5];
        let register = [2u8, 4, 6];
        let revoke = [7u8, 8, 9];
        let digest = |bytes: &[u8]| *blake3::hash(bytes).as_bytes();
        let intent_receipt = IntentReceipt {
            actor_pubkey: actor,
            session_epoch: 4,
            client_seq: DecimalU64::from(13),
            commit_tick: DecimalU64::from(EXPECTED.tick),
            original_intent_digest: digest(&intent),
            receipt_hash: [12; 32],
            outcome_code: 0,
        };
        let register_receipt = AuthorityOperation {
            actor_pubkey: actor,
            session_epoch: 4,
            commit_tick: DecimalU64::from(EXPECTED.tick),
            receipt_hash: [13; 32],
            repeated: false,
        };
        let revoke_receipt = AuthorityOperation {
            actor_pubkey: actor,
            session_epoch: 5,
            commit_tick: DecimalU64::from(EXPECTED.tick),
            receipt_hash: [14; 32],
            repeated: false,
        };
        let operations = (
            (
                1u8,
                intent,
                digest(&intent),
                0u32,
                actor,
                4u32,
                13u64,
                0usize,
                first_end,
                3u64,
                intent_receipt,
            ),
            (
                2u8,
                register,
                digest(&register),
                1u32,
                actor,
                4u32,
                7u64,
                1usize,
                1usize,
                0u64,
                register_receipt,
            ),
            (
                3u8,
                revoke,
                digest(&revoke),
                2u32,
                actor,
                4u32,
                8u64,
                1usize,
                2usize,
                0u64,
                revoke_receipt,
            ),
        );
        let mut consumed = [None; 8];
        consumed[0] = Some(([3u8; 32], 1024u64, 2u8));
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&self.memory, &mut io, work(), 1000, || false).unwrap();
        // The frozen Host producer's exact sequence, independent of the new
        // structural decoder and its canonical replay comparison.
        let inner = ctx
            .canonical_bytes(
                &(
                    "oasis7.host.original.v1",
                    EXPECTED.tick,
                    EXPECTED.leader_epoch,
                    123460u64,
                    self.parent_roots.as_slice(),
                    self.next_roots.as_slice(),
                    "state-root",
                    "authorization-root",
                    "receipts-root",
                    EXPECTED.parent_ledger,
                    self.events.as_slice(),
                    operations,
                    (2usize, 3usize),
                    consumed,
                ),
                LIMITS.payload_bytes,
            )
            .unwrap();
        if nonminimal_tick {
            let mut changed = inner.to_vec();
            let tick_prefix = "oasis7.host.original.v1".len() + 2;
            assert_eq!(&changed[tick_prefix..tick_prefix + 2], &[0x18, 40]);
            changed.splice(tick_prefix..tick_prefix + 2, [0x19, 0, 40]);
            return ctx
                .canonical_bytes(
                    &(
                        "oasis7.host.sealed-original.v1",
                        Bytes(&changed),
                        digest(&changed),
                    ),
                    LIMITS.payload_bytes,
                )
                .unwrap();
        }
        ctx.canonical_bytes(
            &(
                "oasis7.host.sealed-original.v1",
                Bytes(&inner),
                digest(&inner),
            ),
            LIMITS.payload_bytes,
        )
        .unwrap()
    }
}

fn read(
    input: &[u8],
    expected: StageS1OriginalExpectation,
    limits: StageS1OriginalLimits,
    memory: &MemoryBudget,
    allowance: CanonicalCborWorkV1,
) -> std::result::Result<StageS1OriginalRecord, StageS1OriginalReadError> {
    let mut io = quota();
    let mut ctx = ControlPageContext::new(memory, &mut io, allowance, 1000, || false).unwrap();
    ctx.decode_stage_s1_original_record(input, expected, limits)
}

#[test]
fn frozen_original_record_preserves_paid_native_events_and_receipts() {
    let fixture = OriginalFixture::new();
    let input = fixture.encode(1, false);
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let replay = read(&input, EXPECTED, LIMITS, &memory, work()).unwrap();
    assert_eq!(replay.events(), &fixture.events);
    let metadata = replay.metadata();
    assert_eq!(metadata.parent_ledger, EXPECTED.parent_ledger);
    assert_eq!(metadata.parent_roots, fixture.parent_roots.as_slice());
    assert_eq!(metadata.next_roots, fixture.next_roots.as_slice());
    assert_eq!(metadata.tail, 2..3);
    assert_eq!(metadata.deterministic_time_ms, 123460);
    assert_eq!(metadata.operations.len(), 3);
    assert_eq!(metadata.operations[0].original, [1, 3, 5]);
    assert_eq!(metadata.operations[0].spend, 3);
    assert_eq!(metadata.operations[2].kind, StageS1OriginalKind::Revoke);
    assert!(matches!(
        &metadata.operations[2].receipt,
        StageS1OriginalReceipt::Revoke(receipt) if receipt.session_epoch == 5
    ));
    assert_eq!(metadata.consumed.iter().count(), 1);
    assert!(memory.used() >= input.len());
    drop(replay);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_original_writer_matches_the_frozen_wire_and_checks_its_full_extent() {
    let fixture = OriginalFixture::new();
    let native = fixture.encode(1, false);
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let retained = read(&native, EXPECTED, LIMITS, &memory, work()).unwrap();
    let reader_bytes = memory.used();
    let existing = retained.metadata();
    let mut original = StageS1OriginalWrite {
        identity: EXPECTED,
        deterministic_time_ms: existing.deterministic_time_ms,
        parent_roots: existing.parent_roots,
        next_roots: existing.next_roots,
        state_root: existing.state_root,
        authorization_root: existing.authorization_root,
        receipts_root: existing.receipts_root,
        operations: existing.operations,
        events: retained.events(),
        tail: existing.tail,
        consumed: existing.consumed,
    };
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let context_bytes = memory.used();
    let exact = StageS1OriginalLimits {
        payload_bytes: native.len(),
        ..LIMITS
    };
    let output = ctx
        .encode_stage_s1_original_record(&original, exact)
        .unwrap();
    assert_eq!(output.payload(), native.as_slice());
    assert_eq!(output.ledger(), existing.ledger);
    assert!(memory.used() >= context_bytes + native.len());
    drop(output);
    assert_eq!(memory.used(), context_bytes);
    drop(ctx);
    assert_eq!(memory.used(), reader_bytes);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let context_bytes = memory.used();
    let short = StageS1OriginalLimits {
        payload_bytes: native.len() - 1,
        ..LIMITS
    };
    assert!(
        ctx.encode_stage_s1_original_record(&original, short)
            .is_err()
    );
    assert_eq!(memory.used(), context_bytes);
    drop(ctx);
    assert_eq!(memory.used(), reader_bytes);

    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let context_bytes = memory.used();
    // Keep the outer extent canonical and violate the native operation/tail partition.
    original.tail.start -= 1;
    assert!(matches!(
        ctx.encode_stage_s1_original_record(&original, exact),
        Err(StageS1OriginalReadError::Malformed)
    ));
    assert_eq!(memory.used(), context_bytes);
    drop(ctx);
    assert_eq!(memory.used(), reader_bytes);
}

#[test]
fn original_reader_distinguishes_foreign_frame_stale_ledger_and_malformed_data() {
    let fixture = OriginalFixture::new();
    let input = fixture.encode(1, false);
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let foreign = StageS1OriginalExpectation {
        leader_epoch: 3,
        ..EXPECTED
    };
    let stale = StageS1OriginalExpectation {
        parent_ledger: [9; 32],
        ..EXPECTED
    };
    assert!(matches!(
        read(&input, foreign, LIMITS, &memory, work()),
        Err(StageS1OriginalReadError::ForeignFrame)
    ));
    assert_eq!(memory.used(), 0);
    assert!(matches!(
        read(&input, stale, LIMITS, &memory, work()),
        Err(StageS1OriginalReadError::StaleParent)
    ));
    assert_eq!(memory.used(), 0);
    for malformed in [fixture.encode(2, false), fixture.encode(1, true)] {
        assert!(matches!(
            read(&malformed, EXPECTED, LIMITS, &memory, work()),
            Err(StageS1OriginalReadError::Malformed)
        ));
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn original_replay_keeps_exact_owned_and_work_ceilings_and_latches_cancellation() {
    use std::cell::Cell;
    let fixture = OriginalFixture::new();
    let input = fixture.encode(1, false);
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let replay = read(&input, EXPECTED, LIMITS, &memory, work()).unwrap();
    let exact_metadata = replay.data.reserved_bytes();
    drop(replay);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    ctx.decode_stage_s1_original_record(&input, EXPECTED, LIMITS)
        .unwrap();
    let remaining = ctx.work.as_ref().unwrap();
    let bytes_remaining = work().bytes_remaining - remaining.bytes_remaining;
    let visits_remaining = work().visits_remaining - remaining.visits_remaining;
    drop(ctx);
    let exact_work = || CanonicalCborWorkV1 {
        bytes_remaining,
        visits_remaining,
        ..work()
    };
    let exact_limits = StageS1OriginalLimits {
        metadata_bytes: exact_metadata,
        ..LIMITS
    };
    assert!(read(&input, EXPECTED, exact_limits, &memory, exact_work()).is_ok());
    let short = StageS1OriginalLimits {
        metadata_bytes: exact_metadata - 1,
        ..LIMITS
    };
    assert!(matches!(
        read(&input, EXPECTED, short, &memory, exact_work()),
        Err(StageS1OriginalReadError::Control(_))
    ));
    let short = CanonicalCborWorkV1 {
        bytes_remaining: bytes_remaining - 1,
        ..exact_work()
    };
    assert!(matches!(
        read(&input, EXPECTED, exact_limits, &memory, short),
        Err(StageS1OriginalReadError::Control(_))
    ));
    let cancellation = Cell::new(false);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, work(), 1000, || cancellation.get()).unwrap();
    cancellation.set(true);
    assert!(matches!(
        ctx.decode_stage_s1_original_record(&input, EXPECTED, LIMITS),
        Err(StageS1OriginalReadError::Control(_))
    ));
    cancellation.set(false);
    assert!(
        ctx.decode_stage_s1_original_record(&input, EXPECTED, LIMITS)
            .is_err()
    );
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn recovered_authority_receipts_bind_the_original_signed_event_and_range() {
    use crate::CapabilityAuthorizationEvent as Authorization;
    use ed25519_dalek::SigningKey;
    use oasis7_proto::orthogonal_intent::{
        SCOPE_GAMEPLAY, SessionDelegationCert, SessionRevocation,
    };

    let fixture = OriginalFixture::new();
    let world = [17; 16];
    let master = SigningKey::from_bytes(&[12; 32]);
    let actor = master.verifying_key().to_bytes();
    let mut registration = SessionDelegationCert {
        world_id: world,
        actor_id: actor,
        session_pubkey: SigningKey::from_bytes(&[23; 32]).verifying_key().to_bytes(),
        session_epoch: 0,
        issued_at_tick: 1,
        expires_at_tick: 50,
        allowed_scope_mask: SCOPE_GAMEPLAY,
        max_quota_spend: 3,
        master_signature: [0; 64],
    };
    registration.sign(&master).unwrap();
    let mut revocation = SessionRevocation {
        world_id: world,
        actor_id: actor,
        revoked_epoch: 0,
        revocation_nonce: 1,
        signature: [0; 64],
    };
    revocation.sign(&master).unwrap();
    let certificate = registration.encode();
    let revoke = revocation.encode().to_vec();
    let events = [
        Authorization::SessionDelegationRegistered {
            certificate_bytes: certificate.clone(),
            host_tick: EXPECTED.tick,
        },
        Authorization::SessionDelegationRevoked {
            revocation_bytes: revoke.clone(),
            host_tick: EXPECTED.tick,
        },
    ]
    .into_iter()
    .enumerate()
    .map(|(index, body)| WorldEvent {
        id: index as u64 + 1,
        time: 7,
        caused_by: None,
        body: WorldEventBody::CapabilityAuthorization(body),
    })
    .collect::<Vec<_>>();
    for (wrong_hash, unowned_tail, foreign_world) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&fixture.memory, &mut io, work(), 1000, || false).unwrap();
        let operations: Vec<_> = [certificate.as_slice(), revoke.as_slice()]
            .into_iter()
            .enumerate()
            .map(|(index, bytes)| {
                let canonical = ctx.canonical_sha256(&events[index]).unwrap();
                let mut receipt_hash = [0; 32];
                hex::decode_to_slice(canonical.as_bytes(), &mut receipt_hash).unwrap();
                if wrong_hash && index == 1 {
                    receipt_hash[0] ^= 1;
                }
                let receipt = AuthorityOperation {
                    actor_pubkey: actor,
                    session_epoch: index as u32,
                    commit_tick: EXPECTED.tick.into(),
                    receipt_hash,
                    repeated: false,
                };
                StageS1OriginalOperation {
                    kind: if index == 0 {
                        StageS1OriginalKind::Register
                    } else {
                        StageS1OriginalKind::Revoke
                    },
                    original: bytes.to_vec(),
                    digest: *blake3::hash(bytes).as_bytes(),
                    ordinal: index as u32,
                    actor,
                    epoch: 0,
                    sequence: index as u64,
                    event_start: index,
                    event_end: index + 1,
                    spend: 0,
                    receipt: if index == 0 {
                        StageS1OriginalReceipt::Register(receipt)
                    } else {
                        StageS1OriginalReceipt::Revoke(receipt)
                    },
                }
            })
            .collect();
        let cutoff = if unowned_tail { 1 } else { 2 };
        let original = StageS1OriginalWrite {
            identity: EXPECTED,
            deterministic_time_ms: 77,
            parent_roots: &fixture.parent_roots,
            next_roots: &fixture.next_roots,
            state_root: "state",
            authorization_root: "auth",
            receipts_root: "receipts",
            operations: &operations[..cutoff],
            events: &events,
            tail: cutoff..events.len(),
            consumed: &BlobRefList::default(),
        };
        let image = ctx
            .encode_stage_s1_original_record(&original, LIMITS)
            .unwrap();
        let decoded = ctx
            .decode_stage_s1_original_record(image.payload(), EXPECTED, LIMITS)
            .unwrap();
        let selected = if foreign_world { [18; 16] } else { world };
        let result = ctx.check_stage_s1_original_authority_events(&decoded, selected);
        if wrong_hash || unowned_tail || foreign_world {
            assert!(matches!(result, Err(StageS1OriginalReadError::Malformed)));
        } else {
            result.unwrap();
        }
    }
}
