//! Validator-set transition & governance certificate validation for `WorldFinalityProofV1`.

use std::collections::{BTreeMap, BTreeSet};

use crate::distributed_finality::{
    ActiveFinalityValidatorSet, WorldFinalityProofV1, WorldFinalityValidatorSetTransitionV1,
    WorldFinalityValidatorV1, active_total_stake, compute_world_finality_governance_set_hash,
    compute_world_finality_validator_set_hash, require_ed25519_scheme, require_non_empty,
    require_supermajority_bps, verify_ed25519_signature,
    world_finality_validator_set_transition_governance_signing_payload,
    world_finality_validator_set_transition_signing_payload,
};

fn require_stake_quorum_bps(
    signed_stake: u128,
    total_stake: u128,
    threshold_bps: u64,
    context: &str,
) -> Result<(), String> {
    if signed_stake * 10_000 < total_stake * u128::from(threshold_bps) {
        return Err(format!(
            "{context} approval stake below threshold: signed={signed_stake} total={total_stake} threshold_bps={threshold_bps}"
        ));
    }
    Ok(())
}

pub(crate) fn validate_validator_set_transitions(
    proof: &WorldFinalityProofV1,
    committed_blocks: &BTreeMap<u64, (String, String)>,
    consensus_approvers_by_height: &BTreeMap<u64, Vec<String>>,
) -> Result<BTreeMap<u64, ActiveFinalityValidatorSet>, String> {
    let mut active_sets = BTreeMap::new();
    let mut current = ActiveFinalityValidatorSet {
        validator_set_id: proof.validator_set_id.clone(),
        activation_height: proof.validator_set_activation_height,
        validator_set_hash: proof.validator_set_hash.clone(),
        validators: proof.validators.clone(),
        quorum_threshold_bps: proof.quorum_threshold_bps,
    };
    active_sets.insert(proof.from_height, current.clone());

    let mut previous_activation_height = current.activation_height;
    let mut previous_transition_height = current.activation_height.saturating_sub(1);
    for (index, transition) in proof.validator_set_transitions.iter().enumerate() {
        if transition.to_validator_set_activation_height > proof.to_height {
            return Err(format!(
                "validator_set_transitions[{index}].to_validator_set_activation_height must be inside verified range"
            ));
        }
        if transition.to_validator_set_activation_height <= previous_activation_height
            || transition.transition_height <= previous_transition_height
        {
            return Err(format!(
                "validator_set_transitions[{index}] must be in strictly increasing execution order"
            ));
        }
        previous_activation_height = transition.to_validator_set_activation_height;
        previous_transition_height = transition.transition_height;
    }

    let mut seen_activation_heights = BTreeSet::new();
    for (index, transition) in proof.validator_set_transitions.iter().enumerate() {
        validate_single_validator_set_transition(
            index,
            transition,
            &current,
            proof.world_id.as_str(),
            committed_blocks,
            consensus_approvers_by_height,
        )?;
        if !seen_activation_heights.insert(transition.to_validator_set_activation_height) {
            return Err(format!(
                "validator_set_transitions[{index}] duplicates an activation height"
            ));
        }
        current = ActiveFinalityValidatorSet {
            validator_set_id: transition.to_validator_set_id.clone(),
            activation_height: transition.to_validator_set_activation_height,
            validator_set_hash: transition.to_validator_set_hash.clone(),
            validators: transition.to_validators.clone(),
            quorum_threshold_bps: transition.to_quorum_threshold_bps,
        };
        active_sets.insert(
            transition.to_validator_set_activation_height,
            current.clone(),
        );
    }
    Ok(active_sets)
}

fn validate_single_validator_set_transition(
    index: usize,
    transition: &WorldFinalityValidatorSetTransitionV1,
    current: &ActiveFinalityValidatorSet,
    world_id: &str,
    committed_blocks: &BTreeMap<u64, (String, String)>,
    consensus_approvers_by_height: &BTreeMap<u64, Vec<String>>,
) -> Result<(), String> {
    require_non_empty(
        format!("validator_set_transitions[{index}].from_validator_set_id").as_str(),
        &transition.from_validator_set_id,
    )?;
    require_non_empty(
        format!("validator_set_transitions[{index}].to_validator_set_id").as_str(),
        &transition.to_validator_set_id,
    )?;
    if transition.from_validator_set_id != current.validator_set_id {
        return Err(format!(
            "validator_set_transitions[{index}].from_validator_set_id must match active set"
        ));
    }
    if transition.from_validator_set_hash != current.validator_set_hash {
        return Err(format!(
            "validator_set_transitions[{index}].from_validator_set_hash must match active set"
        ));
    }
    require_supermajority_bps(
        transition.to_quorum_threshold_bps,
        &format!("validator_set_transitions[{index}].to_quorum_threshold_bps"),
    )?;
    if transition.transition_height.checked_add(1)
        != Some(transition.to_validator_set_activation_height)
    {
        return Err(format!(
            "validator_set_transitions[{index}].to_validator_set_activation_height must be transition_height + 1"
        ));
    }
    if transition.to_validator_set_activation_height <= current.activation_height {
        return Err(format!(
            "validator_set_transitions[{index}].to_validator_set_activation_height must advance active set height"
        ));
    }
    let (transition_block_hash, _) = committed_blocks
        .get(&transition.transition_height)
        .ok_or_else(|| {
            format!("validator_set_transitions[{index}].transition_height outside verified range")
        })?;
    if transition.transition_block_hash != *transition_block_hash {
        return Err(format!(
            "validator_set_transitions[{index}].transition_block_hash mismatch"
        ));
    }
    let computed_to_hash = compute_world_finality_validator_set_hash(
        transition.to_validator_set_id.as_str(),
        transition.to_validator_set_activation_height,
        transition.to_quorum_threshold_bps,
        transition.to_validators.as_slice(),
    )?;
    if transition.to_validator_set_hash != computed_to_hash {
        return Err(format!(
            "validator_set_transitions[{index}] transition to_validator_set_hash mismatch"
        ));
    }

    let current_validators_by_id = current
        .validators
        .iter()
        .map(|validator| (validator.validator_id.as_str(), validator))
        .collect::<BTreeMap<_, _>>();
    let consensus_approvers = consensus_approvers_by_height
        .get(&transition.transition_height)
        .ok_or_else(|| {
            format!(
                "validator_set_transitions[{index}] missing consensus approvers at transition height"
            )
        })?;
    validate_transition_approvals(
        index,
        transition,
        &current_validators_by_id,
        consensus_approvers.as_slice(),
        current.quorum_threshold_bps,
        current.validators.as_slice(),
    )?;
    validate_transition_governance_certificate(index, transition, world_id)
}

fn validate_transition_governance_certificate(
    transition_index: usize,
    transition: &WorldFinalityValidatorSetTransitionV1,
    world_id: &str,
) -> Result<(), String> {
    let certificate = transition.governance_certificate.as_ref().ok_or_else(|| {
        format!(
            "validator_set_transitions[{transition_index}].governance_certificate required for trust-minimized transition governance"
        )
    })?;
    require_non_empty(
        format!(
            "validator_set_transitions[{transition_index}].governance_certificate.governance_set_id"
        )
        .as_str(),
        &certificate.governance_set_id,
    )?;
    if certificate.governance_set_activation_height > transition.transition_height {
        return Err(format!(
            "validator_set_transitions[{transition_index}].governance_certificate.governance_set_activation_height must be <= transition_height"
        ));
    }
    require_supermajority_bps(
        certificate.governance_threshold_bps,
        &format!(
            "validator_set_transitions[{transition_index}].governance_certificate.governance_threshold_bps"
        ),
    )?;
    let computed_hash = compute_world_finality_governance_set_hash(
        certificate.governance_set_id.as_str(),
        certificate.governance_set_activation_height,
        certificate.governance_threshold_bps,
        certificate.governance_signers.as_slice(),
    )?;
    if certificate.governance_set_hash != computed_hash {
        return Err(format!(
            "validator_set_transitions[{transition_index}].governance_certificate.governance_set_hash mismatch"
        ));
    }
    if certificate.governance_approvals.is_empty() {
        return Err(format!(
            "validator_set_transitions[{transition_index}].governance_certificate.governance_approvals must not be empty"
        ));
    }
    let governance_signers_by_id = certificate
        .governance_signers
        .iter()
        .map(|signer| (signer.signer_id.as_str(), signer))
        .collect::<BTreeMap<_, _>>();
    let mut seen_approvers = BTreeSet::new();
    let mut signed_stake = 0_u128;
    for (index, approval) in certificate.governance_approvals.iter().enumerate() {
        require_non_empty(
            format!(
                "validator_set_transitions[{transition_index}].governance_certificate.governance_approvals[{index}].signer_id"
            )
            .as_str(),
            &approval.signer_id,
        )?;
        if !seen_approvers.insert(approval.signer_id.as_str()) {
            return Err(format!(
                "validator_set_transitions[{transition_index}].governance_certificate.governance_approvals[{index}] duplicate signer"
            ));
        }
        if approval.governance_set_hash != certificate.governance_set_hash
            || approval.from_validator_set_hash != transition.from_validator_set_hash
            || approval.to_validator_set_hash != transition.to_validator_set_hash
            || approval.to_validator_set_activation_height
                != transition.to_validator_set_activation_height
            || approval.transition_height != transition.transition_height
            || approval.transition_block_hash != transition.transition_block_hash
        {
            return Err(format!(
                "validator_set_transitions[{transition_index}].governance_certificate.governance_approvals[{index}] target mismatch"
            ));
        }
        let signer = governance_signers_by_id
            .get(approval.signer_id.as_str())
            .ok_or_else(|| {
                format!(
                    "validator_set_transitions[{transition_index}].governance_certificate.governance_approvals[{index}] signer not in governance set"
                )
            })?;
        if !signer.is_active_at(transition.transition_height) {
            return Err(format!(
                "validator_set_transitions[{transition_index}].governance_certificate.governance_approvals[{index}] signer not active"
            ));
        }
        require_ed25519_scheme(&approval.signature_scheme, "transition governance approval")?;
        let payload = world_finality_validator_set_transition_governance_signing_payload(
            approval.signer_id.as_str(),
            world_id,
            approval.governance_set_hash.as_str(),
            approval.from_validator_set_hash.as_str(),
            approval.to_validator_set_hash.as_str(),
            approval.to_validator_set_activation_height,
            approval.transition_height,
            approval.transition_block_hash.as_str(),
        )
        .map_err(|err| format!("encode transition governance approval signing payload: {err}"))?;
        verify_ed25519_signature(
            signer.governance_public_key.as_str(),
            approval.signature_hex.as_str(),
            payload.as_slice(),
            "transition governance approval signature",
        )?;
        signed_stake += u128::from(signer.stake_weight);
    }
    let total_stake = certificate
        .governance_signers
        .iter()
        .filter(|signer| signer.is_active_at(transition.transition_height))
        .map(|signer| u128::from(signer.stake_weight))
        .sum::<u128>();
    if total_stake == 0 {
        return Err(format!(
            "validator_set_transitions[{transition_index}].governance_certificate has no active governance stake"
        ));
    }
    require_stake_quorum_bps(
        signed_stake,
        total_stake,
        certificate.governance_threshold_bps,
        format!("validator_set_transitions[{transition_index}].governance_certificate").as_str(),
    )?;
    Ok(())
}

fn validate_transition_approvals(
    transition_index: usize,
    transition: &WorldFinalityValidatorSetTransitionV1,
    validators_by_id: &BTreeMap<&str, &WorldFinalityValidatorV1>,
    consensus_approvers: &[String],
    quorum_threshold_bps: u64,
    validators: &[WorldFinalityValidatorV1],
) -> Result<(), String> {
    if transition.approvals.is_empty() {
        return Err(format!(
            "validator_set_transitions[{transition_index}].approvals must not be empty"
        ));
    }
    let consensus_approver_set = consensus_approvers
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let mut seen_approvers = BTreeSet::new();
    let mut signed_stake = 0_u128;
    for (index, approval) in transition.approvals.iter().enumerate() {
        require_non_empty(
            format!(
                "validator_set_transitions[{transition_index}].approvals[{index}].validator_id"
            )
            .as_str(),
            &approval.validator_id,
        )?;
        if !seen_approvers.insert(approval.validator_id.as_str()) {
            return Err(format!(
                "validator_set_transitions[{transition_index}].approvals[{index}] duplicate validator"
            ));
        }
        if approval.from_validator_set_hash != transition.from_validator_set_hash
            || approval.to_validator_set_hash != transition.to_validator_set_hash
            || approval.to_validator_set_activation_height
                != transition.to_validator_set_activation_height
            || approval.transition_height != transition.transition_height
            || approval.transition_block_hash != transition.transition_block_hash
        {
            return Err(format!(
                "validator_set_transitions[{transition_index}].approvals[{index}] target mismatch"
            ));
        }
        let validator = validators_by_id
            .get(approval.validator_id.as_str())
            .ok_or_else(|| {
                format!(
                    "validator_set_transitions[{transition_index}].approvals[{index}] validator not in active set"
                )
            })?;
        if !validator.is_active_at(transition.transition_height) {
            return Err(format!(
                "validator_set_transitions[{transition_index}].approvals[{index}] validator not active"
            ));
        }
        if !consensus_approver_set.contains(approval.validator_id.as_str()) {
            return Err(format!(
                "validator_set_transitions[{transition_index}].approvals[{index}] validator was not a consensus approver"
            ));
        }
        require_ed25519_scheme(&approval.signature_scheme, "transition approval")?;
        let payload = world_finality_validator_set_transition_signing_payload(
            approval.validator_id.as_str(),
            approval.from_validator_set_hash.as_str(),
            approval.to_validator_set_hash.as_str(),
            approval.to_validator_set_activation_height,
            approval.transition_height,
            approval.transition_block_hash.as_str(),
        )
        .map_err(|err| format!("encode transition approval signing payload: {err}"))?;
        verify_ed25519_signature(
            validator.finality_signer_public_key.as_str(),
            approval.signature_hex.as_str(),
            payload.as_slice(),
            "transition approval signature",
        )?;
        signed_stake += u128::from(validator.stake_weight);
    }
    let total_stake = active_total_stake(validators, transition.transition_height)?;
    require_stake_quorum_bps(
        signed_stake,
        total_stake,
        quorum_threshold_bps,
        format!("validator_set_transitions[{transition_index}]").as_str(),
    )?;
    Ok(())
}
