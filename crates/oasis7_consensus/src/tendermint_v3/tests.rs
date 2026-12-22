//! Protocol vectors rooted in a truly signed qualified H. The semantic roots
//! are explicit vectors; actual World execution is exercised by Node consumers.
use super::*;
use crate::tendermint_v1::BftTimeoutsV1;
use ed25519_dalek::SigningKey;
use oasis7_bft_protocol::{
    v2::{BftScopeV2, BftValidatorV2},
    v3::{BFT_PROTOCOL_VERSION_V3, BftBlockHeaderV3, BftVotePhaseV3, BftVoteV3, BftVoteValueV3},
};
use oasis7_formal_bft::{
    BFT_FORMAL_EXECUTION_DOMAIN_V1, BftProfileTargetV2, BftSchedulePolicyV2,
    verify_formal_bft_handoff_v2,
};
use oasis7_formal_fixture_support::fixtures;
use oasis7_formal_protocol::controlled_authority::formal::{
    self as formal, FormalCompletionBranchV1, InitialActivationTrustV1, ProfileHandoffV1,
    VerifiedFormalReadAnchorV1,
};

const TIMEOUTS: BftTimeoutsV1 = BftTimeoutsV1 {
    propose_ms: 100,
    prevote_ms: 100,
    precommit_ms: 100,
    round_delta_ms: 25,
};

#[test]
fn header_journal_rejects_declared_event_excess_before_reading_elements() {
    let mut bytes = vec![0xa1, 0x66];
    bytes.extend_from_slice(b"events");
    bytes.push(0x9a);
    bytes.extend_from_slice(&((BFT_MAX_SIGNING_JOURNAL_EVENTS_V3 + 1) as u32).to_be_bytes());
    let error = serde_cbor::from_slice::<BftSigningJournalV3>(&bytes).unwrap_err();
    assert!(
        error.to_string().contains("event count exceeds bound"),
        "{error}"
    );
}

fn setup(weights: &[u64]) -> (BftHeaderHeightScheduleV3, Vec<(String, SigningKey)>) {
    let keys = weights
        .iter()
        .enumerate()
        .map(|(i, _)| {
            (
                format!("validator-{i}"),
                SigningKey::from_bytes(&[31 + i as u8; 32]),
            )
        })
        .collect::<Vec<_>>();
    let target = BftProfileTargetV2::new(
        BftScopeV2 {
            world_id: "world".into(),
            chain_id: "chain".into(),
            genesis_hash: fixtures::h(8),
        },
        2,
        keys.iter()
            .zip(weights)
            .map(|((id, key), power)| BftValidatorV2 {
                validator_id: id.clone(),
                public_key_hex: hex::encode(key.verifying_key().to_bytes()),
                voting_power: *power,
            })
            .collect(),
        BftSchedulePolicyV2::new(4, "bft").unwrap(),
    )
    .unwrap();
    let (certificate, authority, initial_proof, initial_commit) = fixtures::initial();
    let trust = InitialActivationTrustV1 {
        issuer_public_key: fixtures::public(9),
        world: certificate.body.authority.world.clone(),
        initial_state_root: certificate.body.initial_state_root.clone(),
        governing_manifest_digest: certificate.body.governing_manifest_digest.clone(),
        recovery_policy_digest: certificate.body.recovery_policy.digest().unwrap(),
    };
    let anchor =
        VerifiedFormalReadAnchorV1::from_initial(&certificate, &trust, &initial_proof).unwrap();
    let frozen = fixtures::frozen(
        &authority,
        &initial_commit,
        Some(ProfileHandoffV1 {
            next_profile: "bft".into(),
            next_profile_version: 1,
            next_authority_digest: target.target_digest().unwrap(),
            valid_from_position: 3,
        }),
    );
    let record = fixtures::execution(&authority, &frozen);
    let proof = fixtures::proof(
        record,
        &authority,
        FormalCompletionBranchV1::Normal,
        None,
        Some(frozen),
        4,
        5,
        6,
    );
    let commit =
        formal::verify_formal_qualified(&proof, &authority, Some(&initial_commit), None).unwrap();
    let anchor = anchor.after_verified_commit(authority, commit).unwrap();
    let handoff = verify_formal_bft_handoff_v2(&anchor, target).unwrap();
    let schedule = handoff
        .initial_schedule_after_handoff_replay(&fixtures::h(101), &fixtures::h(102))
        .unwrap();
    assert_eq!(
        schedule.height(),
        3,
        "qualified H starts after controlled position 2"
    );
    (schedule, keys)
}

fn value(schedule: &BftHeaderHeightScheduleV3) -> BftHeaderValueV3 {
    let commitment = FormalBftExecutionCommitmentV1 {
        domain: BFT_FORMAL_EXECUTION_DOMAIN_V1.into(),
        schema_version: 1,
        profile: "bft".into(),
        profile_version: 1,
        activation_digest: schedule.activation_digest().into(),
        scope: schedule.scope().clone(),
        height: schedule.height(),
        parent_commit_ref: schedule.parent_commit_ref().into(),
        parent_tick: schedule.parent_tick(),
        parent_semantic_state_root: schedule.parent_state_root().into(),
        authority_epoch: schedule.authority_epoch(),
        active_validator_set_hash: schedule.active_set().set_hash().into(),
        schedule_policy_hash: schedule.policy_hash().into(),
        manifest_hash: schedule.parent_manifest_hash().into(),
        post_manifest_hash: fixtures::h(103),
        action_root: fixtures::h(104),
        event_root: fixtures::h(105),
        execution_state_root: fixtures::h(106),
        state_root: fixtures::h(107),
        projection_root: fixtures::h(108),
        result_root: fixtures::h(109),
        transition: None,
        transition_ref: None,
    };
    BftHeaderValueV3 {
        header: BftBlockHeaderV3 {
            protocol_version: BFT_PROTOCOL_VERSION_V3,
            execution_commitment_hash: commitment.digest().unwrap(),
            actions_cbor_digest: oasis7_bft_protocol::v3::actions_cbor_digest_v3(&[0x80]).unwrap(),
        },
        execution_commitment: commitment,
    }
}
fn key<'a>(keys: &'a [(String, SigningKey)], id: &str) -> &'a SigningKey {
    &keys.iter().find(|(known, _)| known == id).unwrap().1
}
fn signed_vote(
    schedule: &BftHeaderHeightScheduleV3,
    id: &str,
    key: &SigningKey,
    phase: BftVotePhaseV3,
    value: BftVoteValueV3,
) -> BftVoteV3 {
    BftVoteV3::sign(
        schedule.scope().clone(),
        schedule.height(),
        0,
        phase,
        schedule.active_set().set_hash().into(),
        schedule.policy_hash().into(),
        value,
        id.into(),
        key,
    )
    .unwrap()
}
fn vote_effect(effects: Vec<BftConsensusActionV3>, phase: BftVotePhaseV3) -> BftVoteIntentV3 {
    effects
        .into_iter()
        .find_map(|effect| match effect {
            BftConsensusActionV3::SignVote(intent) if intent.phase == phase => Some(intent),
            _ => None,
        })
        .expect("phase requests a deterministic local vote")
}

#[test]
fn header_machine_requires_all_three_equal_votes_and_applies_only_verified_successor() {
    let (schedule, keys) = setup(&[1, 1, 1]);
    let local = schedule.expected_proposer_for_round(0).unwrap();
    let mut machine =
        BftConsensusMachineV3::new(schedule.clone(), local.clone(), 0, TIMEOUTS).unwrap();
    let intent = machine.proposal_intent(value(&schedule), &local).unwrap();
    let proposal = machine
        .sign_proposal_intent(&intent, key(&keys, &local))
        .unwrap();
    let id = proposal.header.block_id.clone();
    let prevote = vote_effect(
        machine.receive_proposal(proposal, true, 1).unwrap(),
        BftVotePhaseV3::Prevote,
    );
    machine
        .record_local_vote(
            prevote
                .sign(schedule.active_set(), key(&keys, &local))
                .unwrap(),
            2,
        )
        .unwrap();
    let remotes = keys
        .iter()
        .filter(|(id, _)| id != &local)
        .collect::<Vec<_>>();
    let block = BftVoteValueV3::Block {
        block_id: id.clone(),
    };
    let first = signed_vote(
        &schedule,
        &remotes[0].0,
        &remotes[0].1,
        BftVotePhaseV3::Prevote,
        block.clone(),
    );
    assert!(machine.receive_vote(first.clone(), 3).unwrap().is_empty());
    assert!(
        machine.receive_vote(first, 3).unwrap().is_empty(),
        "duplicate power does not count twice"
    );
    assert!(
        machine.locked().is_none(),
        "two of three is below strict quorum"
    );
    let effects = machine
        .receive_vote(
            signed_vote(
                &schedule,
                &remotes[1].0,
                &remotes[1].1,
                BftVotePhaseV3::Prevote,
                block.clone(),
            ),
            4,
        )
        .unwrap();
    let precommit = vote_effect(effects, BftVotePhaseV3::Precommit);
    assert_eq!(machine.locked(), Some((id.as_str(), 0)));
    machine
        .record_local_vote(
            precommit
                .sign(schedule.active_set(), key(&keys, &local))
                .unwrap(),
            5,
        )
        .unwrap();
    assert!(
        machine
            .receive_vote(
                signed_vote(
                    &schedule,
                    &remotes[0].0,
                    &remotes[0].1,
                    BftVotePhaseV3::Precommit,
                    block.clone()
                ),
                6
            )
            .unwrap()
            .is_empty()
    );
    let effects = machine
        .receive_vote(
            signed_vote(
                &schedule,
                &remotes[1].0,
                &remotes[1].1,
                BftVotePhaseV3::Precommit,
                block,
            ),
            7,
        )
        .unwrap();
    let certificate = effects
        .into_iter()
        .find_map(|effect| match effect {
            BftConsensusActionV3::Commit(qc) => Some(*qc),
            _ => None,
        })
        .unwrap();
    let verified = verify_commit_certificate_token_v3(&schedule, &certificate).unwrap();
    machine.mark_commit_applied(&verified, 8, TIMEOUTS).unwrap();
    assert_eq!(machine.height(), 4);
    assert_eq!(machine.schedule(), verified.next_height_schedule());
}

#[test]
fn header_machine_uses_weighted_power_and_rejects_unexecuted_values() {
    let (schedule, keys) = setup(&[4, 1, 1, 1]);
    let local = schedule.expected_proposer_for_round(0).unwrap();
    assert_eq!(
        schedule
            .active_set()
            .validator(&local)
            .unwrap()
            .voting_power,
        4
    );
    let mut machine =
        BftConsensusMachineV3::new(schedule.clone(), local.clone(), 0, TIMEOUTS).unwrap();
    let intent = machine.proposal_intent(value(&schedule), &local).unwrap();
    let proposal = machine
        .sign_proposal_intent(&intent, key(&keys, &local))
        .unwrap();
    assert_tendermint_v3_err(
        &machine.receive_proposal(proposal.clone(), false, 1),
        "machine .receive_proposal(proposal.clone(), false, 1)",
    );
    assert!(machine.proposal_for_round(0).is_none());
    assert!(machine.locked().is_none());
    let id = proposal.header.block_id.clone();
    let prevote = vote_effect(
        machine.receive_proposal(proposal, true, 1).unwrap(),
        BftVotePhaseV3::Prevote,
    );
    assert!(
        machine
            .record_local_vote(
                prevote
                    .sign(schedule.active_set(), key(&keys, &local))
                    .unwrap(),
                2
            )
            .unwrap()
            .is_empty()
    );
    let (remote, remote_key) = keys.iter().find(|(id, _)| id != &local).unwrap();
    let effects = machine
        .receive_vote(
            signed_vote(
                &schedule,
                remote,
                remote_key,
                BftVotePhaseV3::Prevote,
                BftVoteValueV3::Block { block_id: id },
            ),
            3,
        )
        .unwrap();
    vote_effect(effects, BftVotePhaseV3::Precommit);
}

#[test]
fn header_journal_reserves_exact_decisions_and_nil_survives_replay() {
    let (schedule, keys) = setup(&[1]);
    let local = keys[0].0.clone();
    let public = hex::encode(keys[0].1.verifying_key().to_bytes());
    let empty = BftSigningJournalV3::for_schedule(&schedule, &local, &public).unwrap();
    let mut started = empty.clone();
    started.height_started_at_ms = Some(0);
    verify_bft_signing_journal_transition_v3(
        &empty,
        &started,
        schedule.active_set(),
        &schedule,
        TIMEOUTS,
    )
    .unwrap();
    let mut timed = started.clone();
    timed
        .events
        .push(BftSigningJournalEventV3::Timeout { now_ms: 100 });
    verify_bft_signing_journal_transition_v3(
        &started,
        &timed,
        schedule.active_set(),
        &schedule,
        TIMEOUTS,
    )
    .unwrap();
    let (_, effects) = replay_bft_signing_journal_with_effects_v3(
        &timed,
        schedule.active_set(),
        &schedule,
        TIMEOUTS,
    )
    .unwrap();
    let intent = vote_effect(effects, BftVotePhaseV3::Prevote);
    assert_eq!(intent.value, BftVoteValueV3::Nil);
    let mut reserved = timed.clone();
    reserved.pending_vote_intent = Some(intent.clone());
    verify_bft_signing_journal_transition_v3(
        &timed,
        &reserved,
        schedule.active_set(),
        &schedule,
        TIMEOUTS,
    )
    .unwrap();
    let raw = serde_cbor::to_vec(&reserved).unwrap();
    let reopened: BftSigningJournalV3 = serde_cbor::from_slice(&raw).unwrap();
    assert_eq!(reopened.digest().unwrap(), reserved.digest().unwrap());
    assert_tendermint_v3_err(
        &verify_bft_signing_journal_transition_v3(
            &reopened,
            &timed,
            schedule.active_set(),
            &schedule,
            TIMEOUTS,
        ),
        "reservation cannot be erased after restart",
    );
    let mut conflict = reserved.clone();
    conflict.pending_vote_intent.as_mut().unwrap().value = BftVoteValueV3::Block {
        block_id: fixtures::h(99),
    };
    assert_tendermint_v3_err(
        &verify_bft_signing_journal_transition_v3(
            &reserved,
            &conflict,
            schedule.active_set(),
            &schedule,
            TIMEOUTS,
        ),
        "verify_bft_signing_journal_transition_v3( &reserved, &conflict, sched...",
    );
    let vote = intent.sign(schedule.active_set(), &keys[0].1).unwrap();
    let completed = complete_reserved_bft_vote_v3(
        &reopened,
        vote,
        101,
        schedule.active_set(),
        &schedule,
        TIMEOUTS,
    )
    .unwrap();
    replay_bft_signing_journal_v3(&completed, schedule.active_set(), &schedule, TIMEOUTS).unwrap();
    let mut old = completed;
    old.schema_version = 2;
    assert_tendermint_v3_err(
        &replay_bft_signing_journal_v3(&old, schedule.active_set(), &schedule, TIMEOUTS),
        "replay_bft_signing_journal_v3(&old, schedule.active_set(), &schedule,...",
    );
}

#[test]
fn header_journal_proposal_and_commit_resume_original_public_decisions() {
    let (schedule, keys) = setup(&[1]);
    let local = keys[0].0.clone();
    let signer = &keys[0].1;
    let mut journal = BftSigningJournalV3::for_schedule(
        &schedule,
        &local,
        hex::encode(signer.verifying_key().to_bytes()),
    )
    .unwrap();
    journal.height_started_at_ms = Some(0);
    let machine =
        replay_bft_signing_journal_v3(&journal, schedule.active_set(), &schedule, TIMEOUTS)
            .unwrap();
    let intent = machine.proposal_intent(value(&schedule), &local).unwrap();
    let mut reserved = journal.clone();
    reserved.pending_proposal_intent = Some(intent.clone());
    verify_bft_signing_journal_transition_v3(
        &journal,
        &reserved,
        schedule.active_set(),
        &schedule,
        TIMEOUTS,
    )
    .unwrap();
    assert_tendermint_v3_err(
        &verify_bft_signing_journal_transition_v3(
            &reserved,
            &journal,
            schedule.active_set(),
            &schedule,
            TIMEOUTS,
        ),
        "verify_bft_signing_journal_transition_v3( &reserved, &journal, schedu...",
    );
    let proposal = machine.sign_proposal_intent(&intent, signer).unwrap();
    journal = complete_reserved_bft_proposal_v3(
        &reserved,
        proposal,
        1,
        schedule.active_set(),
        &schedule,
        TIMEOUTS,
    )
    .unwrap();
    for (phase, time) in [(BftVotePhaseV3::Prevote, 2), (BftVotePhaseV3::Precommit, 3)] {
        let (_, effects) = replay_bft_signing_journal_with_effects_v3(
            &journal,
            schedule.active_set(),
            &schedule,
            TIMEOUTS,
        )
        .unwrap();
        let intent = vote_effect(effects, phase);
        let mut next = journal.clone();
        next.pending_vote_intent = Some(intent.clone());
        verify_bft_signing_journal_transition_v3(
            &journal,
            &next,
            schedule.active_set(),
            &schedule,
            TIMEOUTS,
        )
        .unwrap();
        journal = complete_reserved_bft_vote_v3(
            &next,
            intent.sign(schedule.active_set(), signer).unwrap(),
            time,
            schedule.active_set(),
            &schedule,
            TIMEOUTS,
        )
        .unwrap();
    }
    let (_, effects) = replay_bft_signing_journal_with_effects_v3(
        &journal,
        schedule.active_set(),
        &schedule,
        TIMEOUTS,
    )
    .unwrap();
    let qc = effects
        .into_iter()
        .find_map(|effect| match effect {
            BftConsensusActionV3::Commit(qc) => Some(*qc),
            _ => None,
        })
        .unwrap();
    let mut reserved = journal.clone();
    reserved.pending_commit = Some(qc.clone());
    verify_bft_signing_journal_transition_v3(
        &journal,
        &reserved,
        schedule.active_set(),
        &schedule,
        TIMEOUTS,
    )
    .unwrap();
    let successor = verify_reserved_bft_commit_transition_v3(
        &reserved,
        &qc,
        schedule.active_set(),
        &schedule,
        TIMEOUTS,
    )
    .unwrap();
    let next = BftSigningJournalV3::for_schedule(
        &successor,
        &local,
        hex::encode(signer.verifying_key().to_bytes()),
    )
    .unwrap();
    assert_eq!(
        verify_bft_signing_journal_transition_v3(
            &reserved,
            &next,
            schedule.active_set(),
            &schedule,
            TIMEOUTS
        )
        .unwrap(),
        successor
    );
    assert_eq!(next.height, 4);
    let json = serde_json::to_string(&reserved).unwrap();
    assert!(!json.contains("\"actions_cbor\":"));
    assert!(!json.contains("\"payload_cbor\":"));
}

#[test]
fn current_proposal_effect_can_be_overtaken_by_authenticated_future_round_votes() {
    // Algorithm event-order vector, not an actual four-Node transport test.
    // Node may retire the stale volatile effect; the reducer must not rewrite
    // its signing round merely to accommodate a delayed consumer.
    let (schedule, keys) = setup(&[1, 1, 1, 1]);
    let local = schedule.expected_proposer_for_round(0).unwrap();
    let mut machine =
        BftConsensusMachineV3::new(schedule.clone(), local.clone(), 0, TIMEOUTS).unwrap();
    let proposal = machine
        .sign_proposal_intent(
            &machine.proposal_intent(value(&schedule), &local).unwrap(),
            key(&keys, &local),
        )
        .unwrap();
    let old_intent = vote_effect(
        machine.receive_proposal(proposal, true, 1).unwrap(),
        BftVotePhaseV3::Prevote,
    );
    assert_eq!(old_intent.round, 0);
    let remotes = keys
        .iter()
        .filter(|(id, _)| id != &local)
        .take(2)
        .collect::<Vec<_>>();
    for (index, (id, key)) in remotes.into_iter().enumerate() {
        let future = BftVoteV3::sign(
            schedule.scope().clone(),
            schedule.height(),
            1,
            BftVotePhaseV3::Prevote,
            schedule.active_set().set_hash().into(),
            schedule.policy_hash().into(),
            BftVoteValueV3::Nil,
            id.clone(),
            key,
        )
        .unwrap();
        machine.receive_vote(future, 2 + index as i64).unwrap();
        assert_eq!(
            machine.round(),
            if index == 0 { 0 } else { 1 },
            "strict greater-than-one-third future power advances the round"
        );
    }
    assert_tendermint_v3_err(
        &machine.vote_intent(
            local.clone(),
            old_intent.phase,
            old_intent.value,
            old_intent.round,
        ),
        "the retired effect cannot be signed as though its round were current",
    );
    let current = machine.on_timeout(1_000, &local).unwrap();
    assert!(
        current.iter().any(
            |effect| matches!(effect,BftConsensusActionV3::SignVote(intent) if intent.round==1)
        ),
        "the new round still produces its own signing decision"
    );
}

#[test]
fn paid_private_actions_follow_signed_proposal() {
    use crate::formal_bft_payload_v3::ValidatedBftPrivatePayloadV3;
    use crate::node_consensus_action::{NodeConsensusAction, compute_consensus_action_root};
    use crate::private_actions_budget_v3::{DecodeError, PaidPrivateActions};
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass::Ordinary};

    let (schedule, keys) = setup(&[1, 1, 1]);
    let local = schedule.expected_proposer_for_round(0).unwrap();
    let originals = [NodeConsensusAction::from_payload(1, "sender", vec![23, 24, 255]).unwrap()];
    let bytes = serde_cbor::to_vec(&originals).unwrap();
    let pool = MemoryBudget::new(4096, 0).unwrap();
    let raw = pool
        .reserve(bytes.capacity(), Ordinary)
        .unwrap()
        .retain(bytes);
    let mut block = value(&schedule);
    block.execution_commitment.action_root = compute_consensus_action_root(&originals).unwrap();
    block.header.execution_commitment_hash = block.execution_commitment.digest().unwrap();
    block.header.actions_cbor_digest =
        oasis7_bft_protocol::v3::actions_cbor_digest_v3(&raw).unwrap();
    let mut machine =
        BftConsensusMachineV3::new(schedule.clone(), local.clone(), 0, TIMEOUTS).unwrap();
    let intent = machine.proposal_intent(block, &local).unwrap();
    let proposal = machine
        .sign_proposal_intent(&intent, key(&keys, &local))
        .unwrap();
    let mut forged = proposal.clone();
    forged.header.signature_hex = "00".repeat(64);
    assert_tendermint_v3_err(
        &machine.receive_proposal(forged, true, 1),
        "machine.receive_proposal(forged, true, 1)",
    );
    let bound = || proposal.block.validate_binding().unwrap();
    ValidatedBftPrivatePayloadV3::verify_originals(bound(), &raw, &originals).unwrap();
    let verify = |wire: &oasis7_proto::memory_budget::ReservedValue<Vec<u8>>| {
        PaidPrivateActions::decode_bound(&bound(), wire, &pool, &mut (3 * wire.len()), &mut || {
            false
        })
    };
    // A valid digest with an unrelated action root fails after materialization.
    let mut wrong = proposal.block.clone();
    wrong.execution_commitment.action_root = fixtures::h(104);
    wrong.header.execution_commitment_hash = wrong.execution_commitment.digest().unwrap();
    let mismatch = PaidPrivateActions::decode_bound(
        &wrong.validate_binding().unwrap(),
        &raw,
        &pool,
        &mut (3 * raw.len()),
        &mut || false,
    );
    assert_eq!(mismatch.err(), Some(DecodeError::WrongRoot));
    assert_eq!(pool.used(), raw.capacity());
    // A different batch fails the digest check before allocation.
    let other =
        serde_cbor::to_vec(&[NodeConsensusAction::from_payload(2, "sender", vec![0]).unwrap()])
            .unwrap();
    let other = pool
        .reserve(other.capacity(), Ordinary)
        .unwrap()
        .retain(other);
    assert_eq!(verify(&other).err(), Some(DecodeError::WrongDigest));
    drop(other);
    assert_eq!(pool.used(), raw.capacity());
    let mut work = 3 * raw.len() - 1;
    assert_eq!(
        PaidPrivateActions::decode_bound(&bound(), &raw, &pool, &mut work, &mut || false).err(),
        Some(DecodeError::WorkLimit)
    );
    assert_eq!(pool.used(), raw.capacity());
    let mut visits = 0;
    let mut work = 3 * raw.len();
    let paid = PaidPrivateActions::decode_bound(&bound(), &raw, &pool, &mut work, &mut || {
        visits += 1;
        false
    })
    .unwrap();
    assert_eq!(work, 0);
    drop(paid);
    let mut remaining = visits;
    let cancelled =
        PaidPrivateActions::decode_bound(&bound(), &raw, &pool, &mut (3 * raw.len()), &mut || {
            remaining -= 1;
            remaining == 0
        });
    assert_eq!(cancelled.err(), Some(DecodeError::Cancelled));
    assert_eq!(pool.used(), raw.capacity());
    let paid = verify(&raw).unwrap();
    let retained = pool.used() - raw.capacity();
    drop(raw);
    assert_eq!(pool.used(), retained);
    assert!(retained >= std::mem::size_of_val(paid.actions()));
    machine.receive_proposal(proposal, true, 1).unwrap();
    assert_eq!(paid.actions(), originals);
    drop(paid);
    assert_eq!(pool.used(), 0);
}

fn assert_tendermint_v3_err<T, E: std::fmt::Debug>(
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
