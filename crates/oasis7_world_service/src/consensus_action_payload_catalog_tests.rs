//! Shared failure checks for each concrete catalog fixture.
use super::decode_paid_consensus_catalog_v1;
use oasis7_proto::{
    budgeted_cbor::DecodeError,
    memory_budget::{MemoryBudget, MemoryClass, ReservedValue},
};
use oasis7_wasm_abi::CanonicalCborWorkV1;

const LIMIT: usize = 16 << 20;

pub(crate) fn pool() -> MemoryBudget {
    MemoryBudget::new(LIMIT, 0).unwrap()
}

pub(crate) fn assert_refunds(
    raw: &ReservedValue<Vec<u8>>,
    memory: &MemoryBudget,
    allowance: &CanonicalCborWorkV1,
    maximum: usize,
) {
    // Independent replays leave the caller's continuous producer/consumer
    // allowance untouched. The same raw allocation survives every attempt.
    let fresh = || CanonicalCborWorkV1 { ..*allowance };
    let baseline = raw.reserved_bytes();
    assert_eq!(memory.used(), baseline);
    let blocker = memory
        .reserve(LIMIT - baseline, MemoryClass::Ordinary)
        .unwrap();
    let mut denied = fresh();
    assert!(matches!(
        decode_paid_consensus_catalog_v1(raw, memory, &mut denied, &mut || false, maximum),
        Err(DecodeError::Pool(_))
    ));
    assert!(denied.bytes_remaining < allowance.bytes_remaining);
    assert_eq!(memory.used(), LIMIT);
    drop(blocker);
    assert_eq!(memory.used(), baseline);

    let mut measured = fresh();
    let mut polls = 0usize;
    let typed = decode_paid_consensus_catalog_v1(
        raw,
        memory,
        &mut measured,
        &mut || {
            polls += 1;
            false
        },
        maximum,
    )
    .unwrap();
    assert_eq!(memory.used(), baseline + typed.reserved_bytes());
    drop(typed);
    assert_eq!(memory.used(), baseline);

    let mut short = fresh();
    short.bytes_remaining = allowance.bytes_remaining - measured.bytes_remaining - 1;
    assert!(matches!(
        decode_paid_consensus_catalog_v1(raw, memory, &mut short, &mut || false, maximum),
        Err(DecodeError::Work)
    ));
    assert_eq!(memory.used(), baseline);

    // Cancel after canonical comparison, before publishing the typed owner.
    assert!(polls > 0);
    let mut seen = 0usize;
    let mut cancelled = fresh();
    assert!(matches!(
        decode_paid_consensus_catalog_v1(
            raw,
            memory,
            &mut cancelled,
            &mut || {
                seen += 1;
                seen == polls
            },
            maximum
        ),
        Err(DecodeError::Cancelled)
    ));
    assert_eq!(cancelled.bytes_remaining, measured.bytes_remaining);
    assert_eq!(memory.used(), baseline);
}

#[test]
fn paid_batch_refunds_partial_results_and_keeps_originals_for_retry() {
    use super::{
        ActionSubmitter, ConsensusActionPayloadEnvelope as Envelope, SimulatorAction,
        decode_paid_consensus_batch_v1, encode_paid_canonical_consensus_payload_v1, runtime,
    };
    let memory = pool();
    let foreign = pool();
    let allowance = || CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 16 << 20,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    };
    let first = Envelope::from_runtime_action(runtime::Action::RegisterAgent {
        agent_id: "agent".into(),
        pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
    });
    let second = Envelope::from_simulator_action(
        SimulatorAction::MoveAgent {
            agent_id: "agent".into(),
            to: "site".into(),
        },
        ActionSubmitter::System,
    );
    let encode = |value, pool| {
        encode_paid_canonical_consensus_payload_v1(
            value,
            pool,
            &mut allowance(),
            &mut || false,
            LIMIT,
        )
        .unwrap()
    };
    let mut raw = [encode(&first, &memory), encode(&second, &foreign)];
    let mut work = allowance();
    assert!(matches!(
        decode_paid_consensus_batch_v1(&raw, &memory, &mut work, &mut || false, LIMIT),
        Err(DecodeError::Memory)
    ));
    let first_bytes = allowance().bytes_remaining - work.bytes_remaining;
    assert!(first_bytes > 0);
    assert_eq!(memory.used(), raw[0].reserved_bytes());
    assert_eq!(foreign.used(), raw[1].reserved_bytes());
    // A well-formed CBOR map with no body passes wire preflight but fails
    // catalog decoding after the first typed root has been retained.
    raw[1] = memory
        .reserve(1, MemoryClass::Ordinary)
        .unwrap()
        .retain(vec![0xa0]);
    let originals = raw[0].reserved_bytes() + raw[1].reserved_bytes();
    let before_invalid = work.bytes_remaining;
    assert!(matches!(
        decode_paid_consensus_batch_v1(&raw, &memory, &mut work, &mut || false, LIMIT),
        Err(DecodeError::Invalid)
    ));
    assert!(before_invalid - work.bytes_remaining > first_bytes);
    assert_eq!(memory.used(), originals);
    assert_eq!(raw[1].as_slice(), &[0xa0]);

    raw[1] = encode(&second, &memory);
    assert_eq!(foreign.used(), 0);
    let baseline = memory.used();
    let mut short = allowance();
    short.visits_remaining = 1;
    assert!(matches!(
        decode_paid_consensus_batch_v1(&raw, &memory, &mut short, &mut || false, LIMIT),
        Err(DecodeError::Work)
    ));
    assert_eq!(short.bytes_remaining, allowance().bytes_remaining);
    let backing =
        raw.len() * std::mem::size_of::<oasis7_proto::memory_budget::PaidValue<Envelope>>();
    let blocker = memory
        .reserve(LIMIT - baseline - backing + 1, MemoryClass::Ordinary)
        .unwrap();
    let before = work.bytes_remaining;
    assert!(matches!(
        decode_paid_consensus_batch_v1(&raw, &memory, &mut work, &mut || false, LIMIT),
        Err(DecodeError::Pool(_))
    ));
    assert_eq!(work.bytes_remaining, before);
    drop(blocker);
    assert_eq!(memory.used(), baseline);
    let start_bytes = work.bytes_remaining;
    let start_visits = work.visits_remaining;
    let mut polls = 0usize;
    let values = decode_paid_consensus_batch_v1(
        &raw,
        &memory,
        &mut work,
        &mut || {
            polls += 1;
            false
        },
        LIMIT,
    )
    .unwrap();
    assert_eq!(values.len(), 2);
    assert_eq!(
        values.reserved_bytes(),
        std::mem::size_of_val(values.as_slice())
    );
    let total = values.reserved_bytes() + values[0].reserved_bytes() + values[1].reserved_bytes();
    assert_eq!(memory.used(), baseline + total);
    drop(values);
    assert_eq!(memory.used(), baseline);

    // The foreign second owner above stopped before any second-root work.
    // With both owners local, exhaust the shared allowance inside that root.
    let batch_bytes = start_bytes - work.bytes_remaining;
    let mut probe = allowance();
    probe.bytes_remaining = start_bytes;
    probe.visits_remaining = start_visits;
    let mut peak = baseline;
    assert!(
        super::probe_paid_consensus_batch_for_simulator_v1(
            &raw,
            &memory,
            &mut probe,
            &mut || {
                peak = peak.max(memory.used());
                false
            },
            LIMIT,
        )
        .unwrap()
    );
    assert_eq!(probe.bytes_remaining, work.bytes_remaining);
    assert_eq!(probe.visits_remaining, work.visits_remaining);
    assert_eq!(memory.used(), baseline);
    // Last record is a Simulator envelope. Both short allowances reach its
    // metadata check after the structural decoder has consumed its full work.
    let metadata_bytes = raw.iter().map(|input| input.len() as u64).sum::<u64>();
    let bytes = batch_bytes + metadata_bytes;
    let visits = start_visits - work.visits_remaining + raw.len() as u64;
    for (byte_limit, visit_limit) in [(bytes - 1, visits), (bytes, visits - 1), (bytes, visits)] {
        let mut bounded = allowance();
        bounded.bytes_remaining = byte_limit;
        bounded.visits_remaining = visit_limit;
        let outcome = super::probe_paid_committed_envelopes_v1(
            &raw,
            &memory,
            &mut bounded,
            &mut || false,
            LIMIT,
        );
        if byte_limit == bytes && visit_limit == visits {
            assert!(outcome.unwrap());
            assert_eq!((bounded.bytes_remaining, bounded.visits_remaining), (0, 0));
        } else {
            assert!(matches!(
                outcome,
                Err(super::CommittedEnvelopeError::Payload(
                    super::RuntimeIntentConversionError::Decode(DecodeError::Work)
                ))
            ));
            assert_eq!(
                bounded.bytes_remaining,
                raw[1].len() as u64 - (bytes - byte_limit)
            );
            assert_eq!(bounded.visits_remaining, 1 - (visits - visit_limit));
        }
        assert_eq!(memory.used(), baseline);
    }
    let mut seen = 0;
    let cancelled = super::probe_paid_committed_envelopes_v1(
        &raw,
        &memory,
        &mut allowance(),
        &mut || {
            seen += 1;
            seen == polls + raw.len()
        },
        LIMIT,
    );
    assert!(matches!(
        cancelled,
        Err(super::CommittedEnvelopeError::Payload(
            super::RuntimeIntentConversionError::Decode(DecodeError::Cancelled)
        ))
    ));
    assert_eq!(memory.used(), baseline);

    // Compare at the same decoder polling points. Retaining the first
    // envelope during the second decode would inflate its observed charge.
    let mut single_peak = baseline;
    for input in &raw {
        let value = super::decode_paid_consensus_catalog_v1(
            input,
            &memory,
            &mut allowance(),
            &mut || {
                single_peak = single_peak.max(memory.used());
                false
            },
            LIMIT,
        )
        .unwrap();
        drop(value);
        assert_eq!(memory.used(), baseline);
    }
    assert!(single_peak > baseline);
    assert_eq!(peak, single_peak);
    let mut probe_polls = 0;
    assert!(matches!(
        super::probe_paid_consensus_batch_for_simulator_v1(
            &raw,
            &memory,
            &mut allowance(),
            &mut || {
                probe_polls += 1;
                probe_polls == polls
            },
            LIMIT,
        ),
        Err(super::RuntimeIntentConversionError::Decode(
            DecodeError::Cancelled
        ))
    ));
    assert_eq!(memory.used(), baseline);
    raw.reverse();
    let mut limited = allowance();
    limited.bytes_remaining = batch_bytes - 1;
    assert!(matches!(
        super::probe_paid_consensus_batch_for_simulator_v1(
            &raw,
            &memory,
            &mut limited,
            &mut || false,
            LIMIT,
        ),
        Err(super::RuntimeIntentConversionError::Decode(
            DecodeError::Work
        ))
    ));
    assert_eq!(memory.used(), baseline);
    raw.reverse();
    assert!(batch_bytes > first_bytes);
    let mut short = allowance();
    short.bytes_remaining = batch_bytes - 1;
    assert!(matches!(
        decode_paid_consensus_batch_v1(&raw, &memory, &mut short, &mut || false, LIMIT),
        Err(DecodeError::Work)
    ));
    assert!(short.bytes_remaining < batch_bytes - first_bytes);
    assert_eq!(memory.used(), baseline);

    let mut seen = 0usize;
    assert!(matches!(
        decode_paid_consensus_batch_v1(
            &raw,
            &memory,
            &mut work,
            &mut || {
                seen += 1;
                seen == polls
            },
            LIMIT
        ),
        Err(DecodeError::Cancelled)
    ));
    assert_eq!(memory.used(), baseline);
    let mut exact = allowance();
    exact.bytes_remaining = batch_bytes;
    let values =
        decode_paid_consensus_batch_v1(&raw, &memory, &mut exact, &mut || false, LIMIT).unwrap();
    assert_eq!(exact.bytes_remaining, 0);
    drop(raw);
    assert_eq!(memory.used(), total);
    assert_eq!(values[0].value(), &first);
    assert_eq!(values[1].value(), &second);
    drop(values);
    assert_eq!(memory.used(), 0);
}

#[test]
fn scheduler_result_original_and_decoded_owner_share_one_budget() {
    use super::{decode_paid_canonical_result_v1, encode_paid_canonical_result_v1};
    use oasis7_client_api::legacy_world_service::CanonicalIntentResultV1;
    let corpus: serde_json::Value = serde_json::from_str(include_str!(
        "../../oasis7_client_api/tests/fixtures/legacy_scheduler_baseline.json"
    ))
    .unwrap();
    let memory = pool();
    let foreign = pool();
    let records = corpus["records"].as_array().unwrap();
    assert_eq!(records.len(), 19);
    for record in records {
        let result: CanonicalIntentResultV1 =
            serde_json::from_str(record["result"].as_str().unwrap()).unwrap();
        let expected = oasis7_wasm_abi::encode_canonical_cbor(&result).unwrap();
        let mut work = CanonicalCborWorkV1 {
            visits_remaining: 100_000_000,
            bytes_remaining: 1 << 30,
            max_depth: 64,
            max_map_keys: 4096,
            max_key_bytes: 4096,
        };
        assert!(matches!(
            encode_paid_canonical_result_v1(
                &result,
                &memory,
                &mut work,
                &mut || false,
                expected.len() - 1,
            ),
            Err(oasis7_wasm_abi::CanonicalCborStreamError::ResourceLimited(
                _
            ))
        ));
        assert_eq!(memory.used(), 0);
        let raw = encode_paid_canonical_result_v1(
            &result,
            &memory,
            &mut work,
            &mut || false,
            expected.len(),
        )
        .unwrap();
        assert_eq!(raw.as_slice(), expected.as_slice());
        assert_eq!(
            raw.reserved_bytes(),
            std::mem::size_of::<Vec<u8>>() + raw.capacity()
        );
        let before = work.bytes_remaining;
        assert!(matches!(
            decode_paid_canonical_result_v1(&raw, &foreign, &mut work, &mut || false, LIMIT),
            Err(DecodeError::Memory)
        ));
        assert_eq!(foreign.used(), 0);
        assert_eq!(work.bytes_remaining, before);
        let blocker = memory
            .reserve(LIMIT - raw.reserved_bytes(), MemoryClass::Ordinary)
            .unwrap();
        assert!(matches!(
            decode_paid_canonical_result_v1(&raw, &memory, &mut work, &mut || false, LIMIT),
            Err(DecodeError::Pool(_))
        ));
        assert!(work.bytes_remaining < before);
        drop(blocker);
        assert_eq!(memory.used(), raw.reserved_bytes());
        let decoded =
            decode_paid_canonical_result_v1(&raw, &memory, &mut work, &mut || false, LIMIT)
                .unwrap();
        assert_eq!(
            memory.used(),
            raw.reserved_bytes() + decoded.reserved_bytes()
        );
        drop(raw);
        assert_eq!(memory.used(), decoded.reserved_bytes());
        assert_eq!(decoded.value(), &result);
        drop(decoded);
        assert_eq!(memory.used(), 0);
    }
}
