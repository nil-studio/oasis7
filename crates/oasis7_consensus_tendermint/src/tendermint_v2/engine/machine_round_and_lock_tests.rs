use oasis7_bft_protocol::v2::{BftVotePhaseV2, BftVoteValueV2};

use super::*;

#[test]
fn a_locked_value_only_yields_to_a_valid_round_at_or_after_the_lock() {
    let (scope, keys, set, schedule) = machine_fixture("lock-boundary");
    let local_id = schedule.expected_proposer_for_round(0).unwrap();
    let local_key = fixture_key(&keys, &local_id);
    let mut machine =
        BftConsensusMachineV2::new(schedule.clone(), local_id.clone(), 100, TIMEOUTS).unwrap();

    // Time out the empty proposal step, then collect a quorum of distinct
    // prevote and precommit values to arm Algorithm 1's phase timers.
    machine.on_timeout(200, &local_id).unwrap();
    for (index, marker) in [None, Some("aa"), Some("bb")].into_iter().enumerate() {
        let value = marker.map_or(BftVoteValueV2::Nil, |hex_byte| BftVoteValueV2::Block {
            block_id: hex_byte.repeat(32),
        });
        let (validator_id, key) = &keys[index];
        machine
            .receive_vote(
                fixture_vote(
                    &schedule,
                    validator_id,
                    key,
                    0,
                    BftVotePhaseV2::Prevote,
                    value,
                ),
                201 + index as i64,
            )
            .unwrap();
    }
    let prevote_deadline = machine.step_deadline_ms().unwrap();
    machine.on_timeout(prevote_deadline, &local_id).unwrap();
    for (index, marker) in [None, Some("cc"), Some("dd")].into_iter().enumerate() {
        let value = marker.map_or(BftVoteValueV2::Nil, |hex_byte| BftVoteValueV2::Block {
            block_id: hex_byte.repeat(32),
        });
        let (validator_id, key) = &keys[index];
        machine
            .receive_vote(
                fixture_vote(
                    &schedule,
                    validator_id,
                    key,
                    0,
                    BftVotePhaseV2::Precommit,
                    value,
                ),
                310 + index as i64,
            )
            .unwrap();
    }
    let precommit_deadline = machine.step_deadline_ms().unwrap();
    machine.on_timeout(precommit_deadline, &local_id).unwrap();
    assert_eq!(machine.round(), 1);

    let round_one_now = machine.step_deadline_ms().unwrap() - TIMEOUTS.propose_ms as i64;
    let proposal_a = plain_proposal(
        &scope,
        &set,
        &schedule,
        &keys,
        1,
        fixture_block(&scope, &set, &schedule, 10),
    );
    let block_a_id = proposal_a.header.block_id.clone();
    let actions = machine
        .receive_proposal(proposal_a, true, round_one_now + 1)
        .unwrap();
    let local_prevote = extract_sign_vote_intent(actions, BftVotePhaseV2::Prevote)
        .expect("round-one proposal should request a local prevote")
        .sign(&set, local_key)
        .unwrap();
    machine
        .record_local_vote(local_prevote, round_one_now + 2)
        .unwrap();
    for vote in remote_votes(
        &schedule,
        &keys,
        &local_id,
        1,
        BftVotePhaseV2::Prevote,
        BftVoteValueV2::Block {
            block_id: block_a_id.clone(),
        },
    ) {
        machine.receive_vote(vote, round_one_now + 3).unwrap();
    }
    assert_eq!(machine.locked(), Some((block_a_id.as_str(), 1)));

    // Equality is safe: a validRound equal to the lock round permits a
    // different value when that round itself has a valid quorum proof.
    let mut equal_round_machine = machine.clone();
    for (index, vote) in remote_votes(
        &schedule,
        &keys,
        &local_id,
        2,
        BftVotePhaseV2::Prevote,
        BftVoteValueV2::Nil,
    )
    .into_iter()
    .enumerate()
    {
        equal_round_machine
            .receive_vote(vote, 500 + index as i64)
            .unwrap();
        if equal_round_machine.round() == 2 {
            break;
        }
    }
    assert_eq!(equal_round_machine.round(), 2);
    let equal_round_proposal =
        signed_proposal_with_round_evidence(&schedule, &keys, 2, 1, 12, &[0, 1, 2]);
    let equal_round_block_id = equal_round_proposal.header.block_id.clone();
    let actions = equal_round_machine
        .receive_proposal(equal_round_proposal, true, 510)
        .unwrap();
    assert!(actions.iter().any(|action| matches!(
        action,
        BftConsensusActionV2::SignVote(intent)
            if intent.phase == BftVotePhaseV2::Prevote
                && intent.value == (BftVoteValueV2::Block { block_id: equal_round_block_id.clone() })
    )));

    // A quorum of nil precommits arms the phase timeout without committing A.
    for vote in remote_votes(
        &schedule,
        &keys,
        &local_id,
        1,
        BftVotePhaseV2::Precommit,
        BftVoteValueV2::Nil,
    ) {
        machine.receive_vote(vote, round_one_now + 4).unwrap();
    }
    let deadline = machine.step_deadline_ms().unwrap();
    machine.on_timeout(deadline, &local_id).unwrap();
    assert_eq!(machine.round(), 2);

    let stale_valid_round =
        signed_proposal_with_round_evidence(&schedule, &keys, 2, 0, 11, &[0, 1, 2]);
    let actions = machine
        .receive_proposal(stale_valid_round, true, deadline + 1)
        .unwrap();
    assert_eq!(
        extract_sign_vote_intent(actions, BftVotePhaseV2::Prevote).map(|intent| intent.value),
        Some(BftVoteValueV2::Nil),
        "a valid round below the local lock must not unlock a different value"
    );
}

#[test]
fn nil_prevotes_advance_to_nil_precommit_without_emitting_a_commit() {
    let (_, keys, set, schedule) = machine_fixture("nil-votes");
    let local_id = schedule.expected_proposer_for_round(0).unwrap();
    let local_key = fixture_key(&keys, &local_id);
    let mut machine =
        BftConsensusMachineV2::new(schedule.clone(), local_id.clone(), 100, TIMEOUTS).unwrap();
    let prevote_intent = extract_sign_vote_intent(
        machine.on_timeout(200, &local_id).unwrap(),
        BftVotePhaseV2::Prevote,
    )
    .expect("proposal timeout requests nil prevote");
    let local_prevote = prevote_intent.sign(&set, local_key).unwrap();
    assert!(
        machine
            .record_local_vote(local_prevote, 201)
            .unwrap()
            .is_empty()
    );

    let mut precommit_intent = None;
    for vote in remote_votes(
        &schedule,
        &keys,
        &local_id,
        0,
        BftVotePhaseV2::Prevote,
        BftVoteValueV2::Nil,
    ) {
        if let Some(intent) = extract_sign_vote_intent(
            machine.receive_vote(vote, 202).unwrap(),
            BftVotePhaseV2::Precommit,
        ) {
            precommit_intent = Some(intent);
        }
    }
    let precommit_intent = precommit_intent.expect("nil prevote quorum requests nil precommit");
    assert_eq!(precommit_intent.value, BftVoteValueV2::Nil);
    let local_precommit = precommit_intent.sign(&set, local_key).unwrap();
    assert!(
        machine
            .record_local_vote(local_precommit, 203)
            .unwrap()
            .is_empty()
    );

    for vote in remote_votes(
        &schedule,
        &keys,
        &local_id,
        0,
        BftVotePhaseV2::Precommit,
        BftVoteValueV2::Nil,
    ) {
        let actions = machine.receive_vote(vote, 204).unwrap();
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, BftConsensusActionV2::Commit(_)))
        );
    }
    assert_eq!(machine.step(), BftStepV2::Precommit);
}

#[test]
fn future_round_advances_only_after_unique_power_exceeds_one_third() {
    let (_, keys, set, schedule) = machine_fixture("future-round");
    let mut machine = BftConsensusMachineV2::new(schedule.clone(), "v4", 100, TIMEOUTS).unwrap();
    assert_eq!(set.future_round_voting_power(), 2);
    let vote = |index: usize| {
        let (validator_id, key) = &keys[index];
        fixture_vote(
            &schedule,
            validator_id,
            key,
            1,
            BftVotePhaseV2::Prevote,
            BftVoteValueV2::Nil,
        )
    };

    let first = vote(0);
    machine.receive_vote(first.clone(), 101).unwrap();
    machine.receive_vote(first, 102).unwrap();
    assert_eq!(machine.round(), 0, "repeated signer power is counted once");

    let actions = machine.receive_vote(vote(1), 103).unwrap();
    assert_eq!(machine.round(), 1);
    assert!(actions.iter().any(|action| matches!(
        action,
        BftConsensusActionV2::RoundAdvanced {
            height: 1,
            round: 1
        }
    )));
}

#[test]
fn quorum_of_any_prevote_value_arms_timeout_when_entering_prevote() {
    let (scope, keys, set, schedule) = machine_fixture("any-vote-timeout");
    let mut machine =
        BftConsensusMachineV2::new(schedule.clone(), "observer", 100, TIMEOUTS).unwrap();
    for (index, marker) in [None, Some("aa"), Some("bb")].into_iter().enumerate() {
        let value = marker.map_or(BftVoteValueV2::Nil, |hex_byte| BftVoteValueV2::Block {
            block_id: hex_byte.repeat(32),
        });
        let (validator_id, key) = &keys[index];
        machine
            .receive_vote(
                fixture_vote(
                    &schedule,
                    validator_id,
                    key,
                    0,
                    BftVotePhaseV2::Prevote,
                    value,
                ),
                110 + index as i64,
            )
            .unwrap();
    }
    assert_eq!(machine.step(), BftStepV2::Propose);
    assert_eq!(machine.step_deadline_ms(), Some(200));

    let proposal = plain_proposal(
        &scope,
        &set,
        &schedule,
        &keys,
        0,
        fixture_block(&scope, &set, &schedule, 21),
    );
    machine.receive_proposal(proposal, true, 150).unwrap();
    assert_eq!(machine.step(), BftStepV2::Prevote);
    assert_eq!(machine.step_deadline_ms(), Some(250));
    let (validator_id, key) = &keys[3];
    machine
        .receive_vote(
            fixture_vote(
                &schedule,
                validator_id,
                key,
                0,
                BftVotePhaseV2::Prevote,
                BftVoteValueV2::Block {
                    block_id: "cc".repeat(32),
                },
            ),
            170,
        )
        .unwrap();
    assert_eq!(
        machine.step_deadline_ms(),
        Some(250),
        "the quorum timeout arms once"
    );
}
