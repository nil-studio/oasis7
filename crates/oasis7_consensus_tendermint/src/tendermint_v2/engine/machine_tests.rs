use ed25519_dalek::SigningKey;
use oasis7_bft_protocol::v2::{
    BFT_PROTOCOL_VERSION_V2, BftBlockV2, BftProposalHeaderV2, BftProposalV2, BftScopeV2,
    BftValidRoundEvidenceV2, BftValidatorV2, BftVotePhaseV2, BftVoteV2, BftVoteValueV2,
};

use super::*;
use crate::tendermint_v1::BftTimeoutsV1;
use crate::tendermint_v2::{
    BftHeightProposerScheduleV2, BftSchedulePolicyV2, BftValidatorSetV2,
    verify_commit_certificate_token_v2,
};

#[path = "machine_round_and_lock_tests.rs"]
mod round_and_lock_tests;

pub(super) const TIMEOUTS: BftTimeoutsV1 = BftTimeoutsV1 {
    propose_ms: 100,
    prevote_ms: 100,
    precommit_ms: 100,
    round_delta_ms: 25,
};

#[test]
fn v2_machine_reaches_qc_and_applies_only_its_verified_schedule_successor() {
    let (scope, keys, set, schedule) = machine_fixture("machine-v2");
    let local_id = schedule.expected_proposer_for_round(0).unwrap();
    let local_key = fixture_key(&keys, &local_id);
    let mut machine =
        BftConsensusMachineV2::new(schedule.clone(), local_id.clone(), 100, TIMEOUTS).unwrap();
    let block = fixture_block(&scope, &set, &schedule, 0x55);

    let intent = machine.proposal_intent(block, &local_id).unwrap();
    let proposal = machine.sign_proposal_intent(&intent, local_key).unwrap();
    let proposal_id = proposal.header.block_id.clone();
    let actions = machine.receive_proposal(proposal, true, 101).unwrap();
    let prevote_intent = extract_sign_vote_intent(actions, BftVotePhaseV2::Prevote)
        .expect("valid proposal requests local prevote");
    let local_prevote = prevote_intent.sign(&set, local_key).unwrap();
    let actions = machine.record_local_vote(local_prevote, 102).unwrap();
    assert!(actions.is_empty());

    let block_value = BftVoteValueV2::Block {
        block_id: proposal_id,
    };
    let precommit_intent = extract_sign_vote_intent(
        feed_remote_votes(
            &mut machine,
            &schedule,
            &keys,
            &local_id,
            0,
            BftVotePhaseV2::Prevote,
            block_value.clone(),
            103,
        ),
        BftVotePhaseV2::Precommit,
    )
    .expect("prevote quorum locks and requests precommit");
    let local_precommit = precommit_intent.sign(&set, local_key).unwrap();
    machine
        .record_local_vote(local_precommit, 110)
        .expect("persisted local precommit is accepted");

    let certificate = feed_remote_votes(
        &mut machine,
        &schedule,
        &keys,
        &local_id,
        0,
        BftVotePhaseV2::Precommit,
        block_value,
        111,
    )
    .into_iter()
    .find_map(|action| match action {
        BftConsensusActionV2::Commit(value) => Some(value),
        _ => None,
    });
    let certificate = certificate.expect("precommit quorum emits full QC");
    let token = verify_commit_certificate_token_v2(&schedule, &certificate).unwrap();
    machine
        .mark_commit_applied(&token, 120, TIMEOUTS)
        .expect("verified token advances machine");
    assert_eq!(machine.height(), 2);
    assert_eq!(machine.schedule(), token.next_height_schedule());
    let expected_proposer = token
        .next_height_schedule()
        .expected_proposer_for_round(0)
        .unwrap();
    assert_eq!(
        machine.current_proposer_id(),
        Some(expected_proposer.as_str())
    );
}

#[test]
fn alternate_valid_round_proof_for_same_signed_header_is_not_equivocation() {
    let (_, keys, _, schedule) = machine_fixture("proposal-evidence");
    let initial = signed_proposal_with_round_evidence(&schedule, &keys, 1, 0, 1, &[0, 1, 2]);
    let same_header_other_proof =
        signed_proposal_with_round_evidence(&schedule, &keys, 1, 0, 1, &[0, 1, 3]);
    assert_eq!(initial.header, same_header_other_proof.header);
    assert_ne!(
        initial.valid_round_evidence,
        same_header_other_proof.valid_round_evidence
    );

    let mut machine = BftConsensusMachineV2::new(schedule.clone(), "v1", 100, TIMEOUTS).unwrap();
    machine.receive_proposal(initial, true, 101).unwrap();
    machine
        .receive_proposal(same_header_other_proof.clone(), true, 102)
        .expect("alternate valid proof for the same signed header is a duplicate");
    assert_eq!(machine.proposal_equivocation_evidence().count(), 0);

    let conflicting = signed_proposal_with_round_evidence(&schedule, &keys, 1, 0, 2, &[0, 1, 2]);
    assert_ne!(
        machine.proposal_for_round(1).unwrap().header,
        conflicting.header
    );
    assert_tendermint_v2_machine_err(
        &machine.receive_proposal(conflicting.clone(), true, 103),
        "machine.receive_proposal(conflicting.clone(), true, 103)",
    );
    let evidence = machine.proposal_equivocation_evidence().next().unwrap();
    assert_eq!(evidence.0, &same_header_other_proof.header);
    assert_eq!(evidence.1, &conflicting.header);
}

#[test]
fn conflicting_signed_header_is_retained_when_its_block_fails_schedule_validation() {
    let (scope, keys, set, schedule) = machine_fixture("invalid-equivocation-block");
    let proposer_id = schedule.expected_proposer_for_round(0).unwrap();
    let mut machine =
        BftConsensusMachineV2::new(schedule.clone(), proposer_id, 100, TIMEOUTS).unwrap();
    let accepted = marker_proposal(&schedule, &keys, 0, 1);
    machine
        .receive_proposal(accepted.clone(), true, 101)
        .unwrap();

    let mut invalid_block = fixture_block(&scope, &set, &schedule, 2);
    invalid_block.parent_commit_ref = "ff".repeat(32);
    let conflicting = plain_proposal(&scope, &set, &schedule, &keys, 0, invalid_block);
    assert_ne!(accepted.header, conflicting.header);
    assert_tendermint_v2_machine_err(
        &machine.receive_proposal(conflicting.clone(), true, 102),
        "machine.receive_proposal(conflicting.clone(), true, 102)",
    );

    assert_eq!(machine.proposal_for_round(0), Some(&accepted));
    assert_eq!(
        machine.proposal_equivocation_evidence().next(),
        Some((&accepted.header, &conflicting.header))
    );
}

#[test]
fn accepted_future_proposal_is_promoted_when_its_round_becomes_current() {
    let (_, keys, _, schedule) = machine_fixture("future-proposal-promotion");
    let local_id = schedule.expected_proposer_for_round(0).unwrap();
    let mut machine =
        BftConsensusMachineV2::new(schedule.clone(), local_id, 100, TIMEOUTS).unwrap();
    let proposal = marker_proposal(&schedule, &keys, 1, 1);
    let proposal_id = proposal.header.block_id.clone();

    machine
        .receive_proposal(proposal.clone(), true, 101)
        .expect("a valid future-round proposal can be cached before advancement");
    assert_eq!(machine.proposal_for_round(1), Some(&proposal));

    let mut advancement_actions = Vec::new();
    for (validator_id, key) in keys.iter().take(3) {
        advancement_actions.extend(
            machine
                .receive_vote(
                    fixture_vote(
                        &schedule,
                        validator_id,
                        key,
                        1,
                        BftVotePhaseV2::Prevote,
                        BftVoteValueV2::Nil,
                    ),
                    102,
                )
                .expect("a future-round quorum advances the machine"),
        );
    }

    assert_eq!(machine.round(), 1);
    assert_eq!(
        machine.proposal_for_round(1),
        Some(&proposal),
        "promotion reinstalls the accepted proposal body for the current round"
    );
    assert!(
        advancement_actions.iter().any(|action| matches!(
            action,
            BftConsensusActionV2::SignVote(intent)
                if intent.phase == BftVotePhaseV2::Prevote
                    && intent.value
                        == (BftVoteValueV2::Block {
                            block_id: proposal_id.clone(),
                        })
        )),
        "promotion must process the cached proposal and request its local prevote"
    );
}

#[test]
fn valid_round_proposal_signed_for_another_policy_cannot_enter_the_machine() {
    let (_, keys, _, schedule) = machine_fixture("evidence-policy");
    let original = signed_proposal_with_round_evidence(&schedule, &keys, 1, 0, 1, &[0, 1, 2]);
    let mut control = BftConsensusMachineV2::new(schedule.clone(), "v1", 100, TIMEOUTS).unwrap();
    control
        .receive_proposal(original.clone(), true, 101)
        .unwrap();
    assert!(control.proposal_for_round(1).is_some());
    assert!(control.valid().is_some());

    let mut conflicting = original.clone();
    let evidence = conflicting.valid_round_evidence.as_mut().unwrap();
    let header = &evidence.proposal;
    let key = fixture_key(&keys, &header.proposer_id);
    let wrong_policy = "ab".repeat(32);
    assert_ne!(wrong_policy, schedule.policy_hash());
    evidence.proposal = BftProposalHeaderV2::sign(
        header.scope.clone(),
        header.height,
        header.round,
        header.active_validator_set_hash.clone(),
        wrong_policy,
        header.proposer_id.clone(),
        header.block_id.clone(),
        header.valid_round,
        key,
    )
    .unwrap();
    evidence.proposal.verify_signature().unwrap();
    conflicting.validate_binding().unwrap();
    assert_eq!(conflicting.header, original.header);
    assert_eq!(
        conflicting.valid_round_evidence.as_ref().unwrap().prevotes,
        original.valid_round_evidence.as_ref().unwrap().prevotes
    );

    let mut machine = BftConsensusMachineV2::new(schedule, "v1", 100, TIMEOUTS).unwrap();
    assert_tendermint_v2_machine_err(
        &machine.receive_proposal(conflicting, true, 101),
        "machine.receive_proposal(conflicting, true, 101)",
    );
    assert!(machine.proposal_for_round(1).is_none());
    assert!(machine.valid().is_none());
    assert!(machine.locked().is_none());
}

pub(super) fn signed_proposal_with_round_evidence(
    schedule: &BftHeightProposerScheduleV2,
    keys: &[(String, SigningKey)],
    proposal_round: u64,
    valid_round: u64,
    marker: u8,
    evidence_signers: &[usize],
) -> BftProposalV2 {
    let block = fixture_block(schedule.scope(), schedule.active_set(), schedule, marker);
    let block_id = block.block_id().unwrap();
    let valid_proposer = schedule.expected_proposer_for_round(valid_round).unwrap();
    let valid_key = fixture_key(keys, &valid_proposer);
    let valid_round_header = BftProposalHeaderV2::sign(
        schedule.scope().clone(),
        1,
        valid_round,
        schedule.active_set().set_hash().to_string(),
        schedule.policy_hash().to_string(),
        valid_proposer,
        block_id.clone(),
        None,
        valid_key,
    )
    .unwrap();
    let prevotes = evidence_signers
        .iter()
        .map(|index| {
            let (validator_id, key) = &keys[*index];
            fixture_vote(
                schedule,
                validator_id,
                key,
                valid_round,
                BftVotePhaseV2::Prevote,
                BftVoteValueV2::Block {
                    block_id: block_id.clone(),
                },
            )
        })
        .collect();
    let proposer = schedule
        .expected_proposer_for_round(proposal_round)
        .unwrap();
    let proposer_signing_key = fixture_key(keys, &proposer);
    let header = BftProposalHeaderV2::sign(
        schedule.scope().clone(),
        1,
        proposal_round,
        schedule.active_set().set_hash().to_string(),
        schedule.policy_hash().to_string(),
        proposer,
        block_id,
        Some(valid_round),
        proposer_signing_key,
    )
    .unwrap();
    BftProposalV2 {
        header,
        block,
        valid_round_evidence: Some(BftValidRoundEvidenceV2 {
            proposal: valid_round_header,
            prevotes,
        }),
    }
}

pub(super) fn machine_fixture(
    label: &str,
) -> (
    BftScopeV2,
    Vec<(String, SigningKey)>,
    BftValidatorSetV2,
    BftHeightProposerScheduleV2,
) {
    let scope = BftScopeV2 {
        world_id: format!("{label}-world"),
        chain_id: format!("{label}-chain"),
        genesis_hash: "11".repeat(32),
    };
    let keys = (1..=4)
        .map(|seed| (format!("v{seed}"), SigningKey::from_bytes(&[seed; 32])))
        .collect::<Vec<_>>();
    let set = BftValidatorSetV2::new(
        scope.clone(),
        keys.iter()
            .map(|(validator_id, key)| BftValidatorV2 {
                validator_id: validator_id.clone(),
                public_key_hex: hex::encode(key.verifying_key().to_bytes()),
                voting_power: 1,
            })
            .collect(),
    )
    .unwrap();
    let schedule = BftHeightProposerScheduleV2::genesis(
        set.clone(),
        BftSchedulePolicyV2::new(8, "controlled-bft-v2").unwrap(),
        4,
        "22".repeat(32),
        "33".repeat(32),
    )
    .unwrap();
    (scope, keys, set, schedule)
}

pub(super) fn fixture_key<'a>(
    keys: &'a [(String, SigningKey)],
    validator_id: &str,
) -> &'a SigningKey {
    &keys
        .iter()
        .find(|(id, _)| id == validator_id)
        .expect("validator key exists")
        .1
}

pub(super) fn fixture_block(
    scope: &BftScopeV2,
    set: &BftValidatorSetV2,
    schedule: &BftHeightProposerScheduleV2,
    marker: u8,
) -> BftBlockV2 {
    BftBlockV2 {
        protocol_version: BFT_PROTOCOL_VERSION_V2,
        scope: scope.clone(),
        height: schedule.height(),
        parent_commit_ref: schedule.parent_commit_ref().to_string(),
        authority_epoch: schedule.authority_epoch(),
        active_validator_set_hash: set.set_hash().to_string(),
        schedule_policy_hash: schedule.policy_hash().to_string(),
        manifest_hash: schedule.parent_manifest_hash().to_string(),
        post_manifest_hash: "44".repeat(32),
        actions_cbor: vec![0x80, marker],
        action_root: format!("{marker:02x}").repeat(32),
        event_root: "66".repeat(32),
        execution_block_hash: "77".repeat(32),
        execution_state_root: "88".repeat(32),
        state_root: "99".repeat(32),
        transition: None,
        transition_ref: None,
    }
}

pub(super) fn plain_proposal(
    scope: &BftScopeV2,
    set: &BftValidatorSetV2,
    schedule: &BftHeightProposerScheduleV2,
    keys: &[(String, SigningKey)],
    round: u64,
    block: BftBlockV2,
) -> BftProposalV2 {
    let proposer_id = schedule.expected_proposer_for_round(round).unwrap();
    let key = fixture_key(keys, &proposer_id);
    let header = BftProposalHeaderV2::sign(
        scope.clone(),
        block.height,
        round,
        set.set_hash().to_string(),
        schedule.policy_hash().to_string(),
        proposer_id,
        block.block_id().unwrap(),
        None,
        key,
    )
    .unwrap();
    BftProposalV2 {
        header,
        block,
        valid_round_evidence: None,
    }
}

pub(super) fn fixture_vote(
    schedule: &BftHeightProposerScheduleV2,
    validator_id: &str,
    key: &SigningKey,
    round: u64,
    phase: BftVotePhaseV2,
    value: BftVoteValueV2,
) -> BftVoteV2 {
    BftVoteV2::sign(
        schedule.scope().clone(),
        schedule.height(),
        round,
        phase,
        schedule.active_set().set_hash().to_string(),
        schedule.policy_hash().to_string(),
        value,
        validator_id.to_string(),
        key,
    )
    .unwrap()
}

pub(super) fn marker_proposal(
    schedule: &BftHeightProposerScheduleV2,
    keys: &[(String, SigningKey)],
    round: u64,
    marker: u8,
) -> BftProposalV2 {
    let block = fixture_block(schedule.scope(), schedule.active_set(), schedule, marker);
    plain_proposal(
        schedule.scope(),
        schedule.active_set(),
        schedule,
        keys,
        round,
        block,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn feed_remote_votes(
    machine: &mut BftConsensusMachineV2,
    schedule: &BftHeightProposerScheduleV2,
    keys: &[(String, SigningKey)],
    local_id: &str,
    round: u64,
    phase: BftVotePhaseV2,
    value: BftVoteValueV2,
    base_ms: i64,
) -> Vec<BftConsensusActionV2> {
    let mut out = Vec::new();
    for (index, vote) in remote_votes(schedule, keys, local_id, round, phase, value)
        .into_iter()
        .enumerate()
    {
        out.extend(machine.receive_vote(vote, base_ms + index as i64).unwrap());
    }
    out
}

pub(super) fn remote_votes(
    schedule: &BftHeightProposerScheduleV2,
    keys: &[(String, SigningKey)],
    local_id: &str,
    round: u64,
    phase: BftVotePhaseV2,
    value: BftVoteValueV2,
) -> Vec<BftVoteV2> {
    keys.iter()
        .filter(|(validator_id, _)| validator_id != local_id)
        .map(|(validator_id, key)| {
            fixture_vote(schedule, validator_id, key, round, phase, value.clone())
        })
        .collect()
}

pub(super) fn extract_sign_vote_intent(
    actions: Vec<BftConsensusActionV2>,
    phase: BftVotePhaseV2,
) -> Option<BftVoteIntentV2> {
    actions.into_iter().find_map(|action| match action {
        BftConsensusActionV2::SignVote(intent) if intent.phase == phase => Some(intent),
        _ => None,
    })
}

pub(super) fn assert_tendermint_v2_machine_err<T, E: std::fmt::Debug>(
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
