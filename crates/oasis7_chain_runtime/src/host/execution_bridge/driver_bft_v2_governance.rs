use super::ClosedRuntimeAction;
use super::schedule::ExecutionSchedule;
use oasis7_consensus::tendermint_v2::BftValidatorSetV2;
use oasis7_node::{BftValidatorTransitionV2, BftValidatorV2, NodeConsensusAction};
use oasis7_bft_protocol::v2::BftValidatorTransitionRefV2;
use oasis7_runtime::World as RuntimeWorld;

// Both V2 and V3 construct the closed batch from this exact context in
// commit order. Classify before dispatch consumes the typed actions. Retain
// original Node records in place so the digest never re-encodes a payload.
pub(super) struct GovernanceOriginals(Vec<NodeConsensusAction>);

impl GovernanceOriginals {
    pub(super) fn select(
        mut originals: Vec<NodeConsensusAction>,
        decoded: &[ClosedRuntimeAction],
    ) -> Result<Self, String> {
        if originals.len() != decoded.len() {
            return Err("BFT governance original and decoded batch lengths differ".into());
        }
        let mut typed = decoded.iter();
        originals.retain(|_| {
            let (action, _, _) = typed.next().expect("checked closed batch length");
            matches!(
                action,
                oasis7_runtime::Action::SubmitGovernanceValidatorAdmission { .. }
                    | oasis7_runtime::Action::ApproveGovernanceValidatorAdmission { .. }
                    | oasis7_runtime::Action::ActivateGovernanceValidatorAdmission { .. }
                    | oasis7_runtime::Action::RevokeGovernanceValidatorAdmission { .. }
                    | oasis7_runtime::Action::RotateGovernanceValidatorFinalityKeyV1 { .. }
                    | oasis7_runtime::Action::RotateGovernanceBootstrapFinalityKeyV1 { .. }
            )
        });
        Ok(Self(originals))
    }

    fn digest(&self) -> Result<String, String> {
        let bytes = serde_cbor::to_vec(&("oasis7.bft.v2.governance-actions", &self.0))
            .map_err(|error| format!("encode BFT V2 governance action digest: {error}"))?;
        Ok(oasis7_runtime::blake3_hex(bytes.as_slice()))
    }
}

pub(super) fn transition_metadata_for_schedule(
    schedule: &(impl ExecutionSchedule + ?Sized),
    has_set_change_action: bool,
    candidate: Option<(&RuntimeWorld, &GovernanceOriginals)>,
) -> Result<
    (
        Option<BftValidatorTransitionV2>,
        Option<BftValidatorTransitionRefV2>,
    ),
    String,
> {
    if let Some(reference) = schedule.pending_transition() {
        if let Some((world, _)) = candidate {
            validate_pending_transition_projection_v2(schedule, reference, world)?;
        }
        return Ok((None, Some(reference.clone())));
    }
    let activation_height = schedule
        .height()
        .checked_add(2)
        .ok_or("BFT V2 transition activation height overflow")?;
    let epoch_length = schedule.policy().epoch_length_ticks;
    if epoch_length == 0 || activation_height % epoch_length != 0 {
        return Ok((None, None));
    }
    let target_epoch = activation_height / epoch_length;
    if target_epoch <= schedule.parent_tick() / epoch_length {
        return Ok((None, None));
    }
    let Some((world, originals)) = candidate else {
        return Ok((None, None));
    };
    let projection = world
        .project_governance_finality_registry_for_candidate_epoch(target_epoch)
        .map_err(|error| format!("project BFT V2 candidate validator registry: {error:?}"))?;
    let Some(registry) = projection.effective_registry else {
        if has_set_change_action {
            return Err(
                "BFT V2 validator set change has no projected governance finality registry".into(),
            );
        }
        return Ok((None, None));
    };
    let validators = validators_from_registry(&registry)?;
    let next_set = BftValidatorSetV2::new(schedule.scope().clone(), validators.clone())?;
    if next_set.set_hash() == schedule.active_set().set_hash() {
        return Ok((None, None));
    }
    let transition = BftValidatorTransitionV2 {
        source_commit_ref: schedule.parent_commit_ref().to_string(),
        source_state_root: schedule.parent_state_root().to_string(),
        source_profile: schedule.policy().profile_id.clone(),
        source_epoch: schedule.parent_tick() / epoch_length,
        target_epoch,
        epoch_length_ticks: epoch_length,
        mapping_ruleset_hash: schedule.policy_hash().to_string(),
        scheduled_height: schedule.height(),
        activation_height,
        old_validator_set_hash: schedule.active_set().set_hash().to_string(),
        new_validators: validators,
        new_validator_set_hash: next_set.set_hash().to_string(),
        governance_action_digest: originals.digest()?,
        projected_registry_digest: runtime_digest_to_wire_hex(
            &projection.effective_registry_digest,
        )?,
    };
    transition.validate()?;
    Ok((Some(transition), None))
}

fn runtime_digest_to_wire_hex(digest: &str) -> Result<String, String> {
    let payload = digest
        .strip_prefix("blake3:")
        .ok_or("BFT V2 projected registry digest is missing the Runtime blake3 prefix")?;
    let bytes = hex::decode(payload)
        .map_err(|error| format!("BFT V2 projected registry digest is invalid hex: {error}"))?;
    let _: [u8; 32] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| "BFT V2 projected registry digest must contain exactly 32 bytes")?;
    if hex::encode(&bytes) != payload {
        return Err("BFT V2 projected registry digest is not canonical lowercase hex".into());
    }
    Ok(payload.to_string())
}

pub(super) fn has_validator_set_change_action_v2(actions: &[ClosedRuntimeAction]) -> bool {
    actions.iter().any(|(action, _, _)| {
        matches!(
            action,
            oasis7_runtime::Action::ActivateGovernanceValidatorAdmission { .. }
                | oasis7_runtime::Action::RevokeGovernanceValidatorAdmission { .. }
                | oasis7_runtime::Action::RotateGovernanceValidatorFinalityKeyV1 { .. }
                | oasis7_runtime::Action::RotateGovernanceBootstrapFinalityKeyV1 { .. }
        )
    })
}

pub(super) fn validate_set_change_actions_have_registry_v2(
    world: &RuntimeWorld,
    actions: &[ClosedRuntimeAction],
) -> Result<(), String> {
    if !has_validator_set_change_action_v2(actions) {
        return Ok(());
    }
    let registry = world
        .resolve_governance_effective_finality_signer_registry()
        .map_err(|error| format!("resolve BFT V2 governance finality registry: {error:?}"))?;
    if registry.is_none() {
        return Err(
            "BFT V2 validator set changes require a configured governance finality registry".into(),
        );
    }
    Ok(())
}

fn validate_pending_transition_projection_v2(
    schedule: &(impl ExecutionSchedule + ?Sized),
    reference: &BftValidatorTransitionRefV2,
    candidate_world: &RuntimeWorld,
) -> Result<(), String> {
    let epoch_length = schedule.policy().epoch_length_ticks;
    let expected_activation_height = schedule
        .height()
        .checked_add(1)
        .ok_or("BFT V2 pending transition activation height overflow")?;
    if epoch_length == 0
        || reference.scheduled_height.checked_add(1) != Some(schedule.height())
        || reference.activation_height != expected_activation_height
        || !reference.activation_height.is_multiple_of(epoch_length)
        || candidate_world.state().time != schedule.height()
    {
        return Err("BFT V2 pending transition does not match the exact h+1 World cursor".into());
    }
    let target_epoch = reference.activation_height / epoch_length;
    let projection = candidate_world
        .project_governance_finality_registry_for_candidate_epoch(target_epoch)
        .map_err(|error| format!("validate pending BFT V2 membership projection: {error}"))?;
    if projection.epoch_length_ticks != epoch_length {
        return Err("BFT V2 pending transition epoch length drifted in candidate World".into());
    }
    let registry = projection
        .effective_registry
        .ok_or("BFT V2 pending transition has no projected governance registry")?;
    let validators = validators_from_registry(&registry)?;
    let projected_set = BftValidatorSetV2::new(schedule.scope().clone(), validators)?;
    if projected_set.set_hash() != reference.new_validator_set_hash {
        return Err(
            "BFT V2 h+1 candidate World no longer matches the committed pending validator set"
                .into(),
        );
    }
    Ok(())
}

/// Keep governance membership changes aligned with the exact height at which
/// the V2 schedule can carry their resulting validator set. This is checked
/// during queue admission, candidate construction, and independent execution
/// so a validly signed but late action cannot be silently delayed to a later
/// epoch boundary.
fn validate_finality_rotation_boundary(
    schedule: &(impl ExecutionSchedule + ?Sized),
    decision_height: u64,
    activation_height: u64,
    target_epoch: u64,
) -> Result<(), String> {
    if decision_height != schedule.height()
        || activation_height
            != schedule
                .height()
                .checked_add(2)
                .ok_or("BFT rotation activation overflow")?
        || target_epoch.checked_mul(schedule.policy().epoch_length_ticks) != Some(activation_height)
    {
        return Err("BFT finality rotation is outside its exact h/h+2 epoch boundary".into());
    }
    Ok(())
}

pub(super) fn validate_validator_transition_action_schedule_v2(
    schedule: &(impl ExecutionSchedule + ?Sized),
    actions: &[ClosedRuntimeAction],
) -> Result<(), String> {
    let epoch_length = schedule.policy().epoch_length_ticks;
    if epoch_length == 0 {
        return Err("BFT V2 validator transition has zero epoch length".into());
    }
    let mut has_membership_change = false;
    for (action, _, _) in actions {
        match action {
            oasis7_runtime::Action::ActivateGovernanceValidatorAdmission {
                activation_epoch,
                ..
            } => {
                has_membership_change = true;
                let activation_height = activation_epoch
                    .checked_mul(epoch_length)
                    .ok_or("BFT V2 activation epoch height overflow")?;
                let scheduled_height = activation_height
                    .checked_sub(2)
                    .ok_or("BFT V2 activation must be scheduled two heights before activation")?;
                if schedule.height() > scheduled_height {
                    return Err(format!(
                        "BFT V2 validator activation arrived after its exact scheduling height: current={} latest={scheduled_height}",
                        schedule.height()
                    ));
                }
            }
            oasis7_runtime::Action::RotateGovernanceValidatorFinalityKeyV1 { body, .. } => {
                has_membership_change = true;
                validate_finality_rotation_boundary(
                    schedule,
                    body.decision_height,
                    body.activation_height,
                    body.target_epoch,
                )?;
            }
            oasis7_runtime::Action::RotateGovernanceBootstrapFinalityKeyV1 { body, .. } => {
                has_membership_change = true;
                validate_finality_rotation_boundary(
                    schedule,
                    body.decision_height,
                    body.activation_height,
                    body.target_epoch,
                )?;
            }
            oasis7_runtime::Action::RevokeGovernanceValidatorAdmission { .. } => {
                has_membership_change = true;
                let activation_height = schedule
                    .height()
                    .checked_add(2)
                    .ok_or("BFT V2 revocation activation height overflow")?;
                if activation_height % epoch_length != 0 {
                    return Err(format!(
                        "BFT V2 validator revocation is not at an exact two-height epoch boundary: current={} epoch_length={epoch_length}",
                        schedule.height()
                    ));
                }
            }
            _ => {}
        }
    }
    if has_membership_change && schedule.pending_transition().is_some() {
        return Err(
            "BFT V2 validator membership changes are forbidden while a transition is pending"
                .into(),
        );
    }
    Ok(())
}

fn validators_from_registry(
    registry: &oasis7_runtime::GovernanceFinalitySignerRegistry,
) -> Result<Vec<BftValidatorV2>, String> {
    if registry.signer_bindings.len() != registry.validator_stakes.len() {
        return Err("projected governance signer and stake maps differ".into());
    }
    registry
        .signer_bindings
        .iter()
        .map(|(validator_id, public_key_hex)| {
            let voting_power = registry
                .validator_stakes
                .get(validator_id)
                .copied()
                .ok_or_else(|| "projected governance validator has no stake".to_string())?;
            let validator = BftValidatorV2 {
                validator_id: validator_id.clone(),
                public_key_hex: public_key_hex.clone(),
                voting_power,
            };
            validator.validate()?;
            Ok(validator)
        })
        .collect()
}

#[test]
fn governance_digest_keeps_only_ordered_originals_without_copying_payloads() {
    use oasis7_runtime::Action;
    use oasis7_world_service::consensus_action_payload::{
        ConsensusActionPayloadEnvelope, decode_consensus_action_payload_envelope,
        encode_consensus_action_payload,
    };

    let mut originals = Vec::new();
    let mut decoded = Vec::new();
    for (index, action) in [
        Action::QueryObservation {
            agent_id: "first".into(),
        },
        Action::ApproveGovernanceValidatorAdmission {
            controller_account_id: "controller".into(),
            candidate_id: "z".into(),
        },
        Action::QueryObservation {
            agent_id: "second".into(),
        },
        Action::ApproveGovernanceValidatorAdmission {
            controller_account_id: "controller".into(),
            candidate_id: "a".into(),
        },
    ]
    .into_iter()
    .enumerate()
    {
        let envelope = ConsensusActionPayloadEnvelope::from_runtime_action(action.clone());
        let bytes = encode_consensus_action_payload(&envelope).unwrap();
        assert_eq!(
            decode_consensus_action_payload_envelope(&bytes).unwrap(),
            envelope
        );
        originals
            .push(NodeConsensusAction::from_payload(index as u64 + 1, "sender", bytes).unwrap());
        decoded.push((action, None, None));
    }
    let expected = serde_cbor::to_vec(&(
        "oasis7.bft.v2.governance-actions",
        vec![&originals[1], &originals[3]],
    ))
    .unwrap();
    let storage = originals.as_ptr();
    let payloads = [
        originals[1].payload_cbor.as_ptr(),
        originals[3].payload_cbor.as_ptr(),
    ];
    assert!(GovernanceOriginals::select(Vec::new(), &decoded).is_err());
    let selected = GovernanceOriginals::select(originals, &decoded).unwrap();
    assert_eq!(selected.0.as_ptr(), storage);
    assert_eq!(selected.0.len(), 2);
    for (record, pointer) in selected.0.iter().zip(payloads) {
        assert_eq!(record.payload_cbor.as_ptr(), pointer);
    }
    assert_eq!(
        selected.digest().unwrap(),
        oasis7_runtime::blake3_hex(&expected)
    );
}
