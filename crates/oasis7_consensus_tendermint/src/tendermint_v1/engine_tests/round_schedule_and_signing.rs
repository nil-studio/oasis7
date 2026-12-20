use super::*;

#[test]
fn locked_valid_round_proof_and_proposer_schedule_survive_cache_window() {
    let keys = keys();
    let set = validator_set(&keys);
    let (round_zero_proposer, round_zero_key) = proposer_at(&set, 0);
    let (local_id, _) = proposer_at(&set, 65);
    let mut machine =
        BftConsensusMachineV1::new(set.clone(), local_id.clone(), 1, None, 0, TEST_TIMEOUTS)
            .expect("machine");
    let value_block = block(scope());
    let proposal = signed_proposal(
        &set,
        0,
        value_block.clone(),
        &round_zero_proposer,
        &round_zero_key,
        None,
    );
    machine
        .receive_proposal(proposal.clone(), true, 1)
        .expect("round-zero proposal");
    let value = BftVoteValueV1::Block {
        block_id: proposal.header.block_id.clone(),
    };
    for (index, key) in keys
        .iter()
        .enumerate()
        .take(set.quorum_voting_power() as usize)
    {
        machine
            .receive_vote(
                vote(
                    &set,
                    key,
                    &format!("v{index}"),
                    0,
                    BftVotePhaseV1::Prevote,
                    value.clone(),
                ),
                2 + index as i64,
            )
            .expect("round-zero prevote");
    }
    assert_eq!(
        machine.valid(),
        Some((proposal.header.block_id.as_str(), 0))
    );
    assert_eq!(
        machine.locked(),
        Some((proposal.header.block_id.as_str(), 0))
    );

    advance_with_future_votes(&mut machine, &set, &keys, 65);
    assert_eq!(machine.round(), 65);
    assert!(!machine.proposals.contains_key(&0));
    assert!(!machine.votes.contains_key(&(0, BftVotePhaseV1::Prevote)));
    assert_eq!(machine.round_proposers.get(&0), Some(&round_zero_proposer));

    let current_proposer = machine.current_proposer_id().expect("round proposer");
    assert_eq!(current_proposer, local_id);
    let current_index = current_proposer[1..]
        .parse::<usize>()
        .expect("current proposer index");
    let reproposal = machine
        .make_proposal(value_block, current_proposer, &keys[current_index])
        .expect("old locked value must remain reproposable");
    assert_eq!(reproposal.header.valid_round, Some(0));
    assert_eq!(reproposal.valid_round_evidence, machine.valid_round_proof);
}

#[test]
fn pruned_vote_cache_does_not_fail_open_on_wrong_old_valid_round_proposer() {
    let keys = keys();
    let set = validator_set(&keys);
    let (correct_old_proposer, _) = proposer_at(&set, 0);
    let (local_id, _) = proposer_at(&set, 65);
    let wrong_old_index = (0..keys.len())
        .find(|index| format!("v{index}") != correct_old_proposer)
        .expect("a non-proposer exists");
    let mut machine = BftConsensusMachineV1::new(set.clone(), local_id, 1, None, 0, TEST_TIMEOUTS)
        .expect("machine");
    let value_block = block(scope());
    let block_id = value_block.block_id().expect("block id");
    let forged_old_header = BftProposalHeaderV1::sign(
        scope(),
        1,
        0,
        set.set_hash().to_string(),
        format!("v{wrong_old_index}"),
        block_id.clone(),
        None,
        &keys[wrong_old_index],
    )
    .expect("valid signature from wrong scheduled proposer");
    let evidence = BftValidRoundEvidenceV1 {
        proposal: forged_old_header,
        prevotes: (0..set.quorum_voting_power() as usize)
            .map(|index| {
                vote(
                    &set,
                    &keys[index],
                    &format!("v{index}"),
                    0,
                    BftVotePhaseV1::Prevote,
                    BftVoteValueV1::Block {
                        block_id: block_id.clone(),
                    },
                )
            })
            .collect(),
    };

    advance_with_future_votes(&mut machine, &set, &keys, 65);
    let current_proposer = machine.current_proposer_id().expect("round proposer");
    assert_eq!(current_proposer, proposer_at(&set, 65).0);
    let current_index = current_proposer[1..]
        .parse::<usize>()
        .expect("current proposer index");
    let proposal = signed_proposal(
        &set,
        65,
        value_block,
        current_proposer,
        &keys[current_index],
        Some(evidence),
    );
    let result = machine.receive_proposal(proposal, true, 100);
    assert!(result.is_err_and(|error| error.contains("wrong deterministic proposer")));
    assert!(machine.proposal_for_round(65).is_none());
}

fn advance_with_future_votes(
    machine: &mut BftConsensusMachineV1,
    set: &BftValidatorSetV1,
    keys: &[SigningKey],
    target_round: u64,
) {
    let mut now_ms = 10;
    while machine.round() < target_round {
        let future_round = machine
            .round()
            .saturating_add(BFT_MAX_TRACKED_ROUNDS_V1)
            .min(target_round);
        for (index, key) in keys
            .iter()
            .enumerate()
            .take(set.future_round_voting_power() as usize)
        {
            machine
                .receive_vote(
                    vote(
                        set,
                        key,
                        &format!("v{index}"),
                        future_round,
                        BftVotePhaseV1::Precommit,
                        BftVoteValueV1::Nil,
                    ),
                    now_ms,
                )
                .expect("future-round vote advances the bounded window");
            now_ms += 1;
        }
    }
}

#[test]
fn round_schedule_and_local_vote_slots_stay_bounded_without_resetting_height() {
    let keys = keys();
    let set = validator_set(&keys);
    let local_id = "v0";
    let mut machine = BftConsensusMachineV1::new(set.clone(), local_id, 1, None, 0, TEST_TIMEOUTS)
        .expect("machine");
    for round in 0..=BFT_MAX_ROUNDS_PER_HEIGHT_V1 {
        if round > 0 {
            machine
                .advance_to_round(round, round as i64)
                .expect("bounded next round");
        }
        for phase in [BftVotePhaseV1::Prevote, BftVotePhaseV1::Precommit] {
            machine
                .record_local_vote(
                    vote(&set, &keys[0], local_id, round, phase, BftVoteValueV1::Nil),
                    round as i64,
                )
                .expect("record local vote");
        }
    }
    assert_eq!(machine.round(), BFT_MAX_ROUNDS_PER_HEIGHT_V1);
    assert_eq!(
        machine.round_proposers.len(),
        BFT_MAX_ROUNDS_PER_HEIGHT_V1 as usize + 1
    );
    assert_eq!(
        machine.round_proposers.get(&0).map(String::as_str),
        Some(proposer(&set).0.as_str())
    );
    assert!(machine.local_votes.len() <= 2 * (BFT_MAX_TRACKED_ROUNDS_V1 as usize + 1));
    assert!(
        machine.local_votes.keys().all(|(round, _)| {
            *round >= BFT_MAX_ROUNDS_PER_HEIGHT_V1 - BFT_MAX_TRACKED_ROUNDS_V1
        })
    );
    assert!(
        machine
            .vote_intent(local_id, BftVotePhaseV1::Prevote, BftVoteValueV1::Nil, 0,)
            .is_err()
    );

    assert!(
        machine
            .advance_to_round(BFT_MAX_ROUNDS_PER_HEIGHT_V1 + 1, 5000)
            .is_err()
    );
    assert_eq!(machine.round(), BFT_MAX_ROUNDS_PER_HEIGHT_V1);
    assert_eq!(
        machine.round_proposers.len(),
        BFT_MAX_ROUNDS_PER_HEIGHT_V1 as usize + 1
    );
}

#[test]
fn timeout_growth_is_checked_and_nil_precommit_advances_round() {
    let keys = keys();
    let set = validator_set(&keys);
    let (local_id, _) = proposer(&set);
    let mut machine =
        BftConsensusMachineV1::new(set.clone(), local_id.clone(), 1, None, 100, TEST_TIMEOUTS)
            .expect("machine");
    assert!(
        machine
            .on_timeout(109, &local_id)
            .expect("early timeout")
            .is_empty()
    );
    let prevote = machine.on_timeout(110, &local_id).expect("propose timeout");
    assert!(prevote.iter().any(|action| matches!(action,
        BftConsensusActionV1::SignVote(intent)
            if intent.phase == BftVotePhaseV1::Prevote
                && intent.value == BftVoteValueV1::Nil)));
    assert_eq!(machine.step(), BftStepV1::Prevote);
    assert_eq!(machine.step_deadline_ms(), None);
    let unrelated = BftVoteValueV1::Block {
        block_id: "99".repeat(32),
    };
    for (index, key) in keys
        .iter()
        .enumerate()
        .take(set.quorum_voting_power() as usize)
    {
        machine
            .receive_vote(
                vote(
                    &set,
                    key,
                    &format!("v{index}"),
                    0,
                    BftVotePhaseV1::Prevote,
                    unrelated.clone(),
                ),
                111,
            )
            .expect("prevote quorum arms timeout");
    }
    assert_eq!(machine.step_deadline_ms(), Some(121));
    assert!(
        machine
            .on_timeout(120, &local_id)
            .expect("prevote timeout not due")
            .is_empty()
    );
    let precommit = machine
        .on_timeout(121, &local_id)
        .expect("prevote timeout emits nil precommit");
    assert!(precommit.iter().any(|action| matches!(action,
        BftConsensusActionV1::SignVote(intent)
            if intent.phase == BftVotePhaseV1::Precommit
                && intent.value == BftVoteValueV1::Nil)));
    assert_eq!(machine.step(), BftStepV1::Precommit);
    assert_eq!(machine.step_deadline_ms(), None);
    for (index, key) in keys
        .iter()
        .enumerate()
        .take(set.quorum_voting_power() as usize)
    {
        machine
            .receive_vote(
                vote(
                    &set,
                    key,
                    &format!("v{index}"),
                    0,
                    BftVotePhaseV1::Precommit,
                    BftVoteValueV1::Nil,
                ),
                122,
            )
            .expect("precommit quorum arms timeout");
    }
    assert_eq!(machine.step_deadline_ms(), Some(132));
    assert!(
        machine
            .on_timeout(131, &local_id)
            .expect("precommit timeout not due")
            .is_empty()
    );
    let advanced = machine
        .on_timeout(132, &local_id)
        .expect("precommit timeout advances round");
    assert!(
        advanced
            .iter()
            .any(|action| matches!(action, BftConsensusActionV1::RoundAdvanced { round: 1, .. }))
    );
    assert_eq!(machine.round(), 1);

    let round_one = vote(
        &set,
        &keys[0],
        "v0",
        1,
        BftVotePhaseV1::Precommit,
        BftVoteValueV1::Nil,
    );
    let round_two = vote(
        &set,
        &keys[1],
        "v1",
        2,
        BftVotePhaseV1::Precommit,
        BftVoteValueV1::Nil,
    );
    machine
        .receive_vote(round_one, 131)
        .expect("current round vote one");
    machine
        .receive_vote(
            vote(
                &set,
                &keys[1],
                "v1",
                1,
                BftVotePhaseV1::Precommit,
                BftVoteValueV1::Nil,
            ),
            132,
        )
        .expect("current round vote two");
    assert_eq!(machine.round(), 1);
    machine
        .receive_vote(round_two, 133)
        .expect("round two vote");
    machine
        .receive_vote(
            vote(
                &set,
                &keys[2],
                "v2",
                2,
                BftVotePhaseV1::Precommit,
                BftVoteValueV1::Nil,
            ),
            134,
        )
        .expect("round two f+1 vote");
    assert_eq!(machine.round(), 2);
    assert!(machine.step_deadline_ms().is_some());
    assert_eq!(TEST_TIMEOUTS.for_step(BftStepV1::Propose, 2), Ok(20));
    assert!(
        BftTimeoutsV1 {
            propose_ms: u64::MAX,
            ..TEST_TIMEOUTS
        }
        .for_step(BftStepV1::Propose, 2)
        .is_err()
    );
}

#[test]
fn signing_intents_are_idempotent_and_reject_conflicting_local_slot() {
    let keys = keys();
    let set = validator_set(&keys);
    let (local_id, _) = proposer(&set);
    let machine = BftConsensusMachineV1::new(set, local_id.clone(), 1, None, 0, TEST_TIMEOUTS)
        .expect("machine");
    assert!(
        machine
            .vote_intent(
                local_id.clone(),
                BftVotePhaseV1::Prevote,
                BftVoteValueV1::Nil,
                0
            )
            .expect("local intent")
            .is_some()
    );
    assert!(
        machine
            .vote_intent("not-local", BftVotePhaseV1::Prevote, BftVoteValueV1::Nil, 0)
            .is_err()
    );
    assert!(
        machine
            .vote_intent(
                local_id,
                BftVotePhaseV1::Prevote,
                BftVoteValueV1::Block {
                    block_id: "99".repeat(32),
                },
                0,
            )
            .is_ok()
    );
}

#[test]
fn local_proposal_requires_current_scope_height_identity_and_key() {
    let keys = keys();
    let set = validator_set(&keys);
    let (local_id, local_key) = proposer(&set);
    let machine =
        BftConsensusMachineV1::new(set.clone(), local_id.clone(), 1, None, 0, TEST_TIMEOUTS)
            .expect("machine");
    let base = block(scope());
    let wrong_key_index = (0..keys.len())
        .find(|index| format!("v{index}") != local_id)
        .expect("different validator key");
    assert!(
        machine
            .make_proposal(base.clone(), &local_id, &keys[wrong_key_index])
            .is_err_and(|error| error.contains("key does not match"))
    );
    let mut wrong_scope = base.clone();
    wrong_scope.scope.chain_id.push_str("-other");
    assert!(
        machine
            .make_proposal(wrong_scope, &local_id, &local_key)
            .is_err_and(|error| error.contains("scope"))
    );
    let mut wrong_height = base.clone();
    wrong_height.height = 2;
    assert!(
        machine
            .make_proposal(wrong_height, &local_id, &local_key)
            .is_err_and(|error| error.contains("height"))
    );
    assert!(
        machine
            .make_proposal(base, "not-local", &local_key)
            .is_err_and(|error| error.contains("not the local validator"))
    );
}
