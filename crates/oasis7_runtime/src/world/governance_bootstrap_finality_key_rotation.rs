//! Bootstrap lineage remains anchored to the immutable raw registry, independently
//! of admitted-validator generations and service/account identity.
use super::governance_bft_parent::{BftGovernanceSchedule, FormalBftHandoffBinding};
use super::governance_finality_key_rotation::FinalityKeyRotationParentV1;
use super::*;
use crate::Action;
use crate::governance::{
    BootstrapFinalityKeyRotationRecordV1, bootstrap_finality_registry_digest_v1,
    validate_finality_key_rotation_history_capacity,
};
use ed25519_dalek::{Signature, VerifyingKey};
use oasis7_agent_api::world_action::{
    BootstrapFinalityKeyRotationBodyV1, BootstrapFinalityKeyRotationProofV1,
    BootstrapFinalityKeyRotationRoleV1, GovernanceAuthorizationV1, GovernanceAuthorizedActionV1,
};

fn invalid(reason: impl Into<String>) -> WorldError {
    WorldError::GovernancePolicyInvalid {
        reason: reason.into(),
    }
}
fn verify_key_proof(
    body: &BootstrapFinalityKeyRotationBodyV1,
    proof: &BootstrapFinalityKeyRotationProofV1,
    role: BootstrapFinalityKeyRotationRoleV1,
) -> Result<(), WorldError> {
    verify_key_proof_with_admission(
        body,
        proof,
        role,
        &mut crate::world::governance::FinalityAdmission::hot(),
    )
}
fn verify_key_proof_with_admission<C: FnMut() -> bool>(
    body: &BootstrapFinalityKeyRotationBodyV1,
    proof: &BootstrapFinalityKeyRotationProofV1,
    role: BootstrapFinalityKeyRotationRoleV1,
    work: &mut crate::world::governance::FinalityAdmission<'_, '_, C>,
) -> Result<(), WorldError> {
    work.bootstrap_body(body)?;
    work.work(2, proof.signature_hex.len() as u64)?;
    // Every String error of this fixed shape validator is a static literal
    // (maximum 87 bytes); it has no formatted/caller-owned child.
    work.reserve(96)?;
    proof.validate_for(body, role).map_err(invalid)?;
    let public = match role {
        BootstrapFinalityKeyRotationRoleV1::OldKeyAuthorization => &body.old_public_key_hex,
        BootstrapFinalityKeyRotationRoleV1::NewKeyPossession => &body.new_public_key_hex,
    };
    work.work(2, (public.len() + proof.signature_hex.len()) as u64)?;
    let mut bytes = [0u8; 32];
    hex::decode_to_slice(public, &mut bytes)
        .map_err(|error| work.error(true, format_args!("{error}")))?;
    let key = VerifyingKey::from_bytes(&bytes)
        .map_err(|error| work.error(true, format_args!("{error}")))?;
    let mut signature = [0u8; 64];
    hex::decode_to_slice(&proof.signature_hex, &mut signature)
        .map_err(|error| work.error(true, format_args!("{error}")))?;
    let signature = Signature::from_bytes(&signature);
    work.work(1, 32)?;
    if key.is_weak() {
        return Err(work.error(true, format_args!("bootstrap rotation weak public key")));
    }
    work.bootstrap_body(body)?;
    work.reserve(96)?;
    body.validate().map_err(invalid)?;
    let payload = work.framed(
        body,
        role.domain(),
        oasis7_agent_api::world_action::BOOTSTRAP_FINALITY_KEY_ROTATION_MAX_BYTES_V1,
    )?;
    work.work(
        1 + (payload.as_ref().len() as u64).div_ceil(64),
        payload.as_ref().len() as u64,
    )?;
    key.verify_strict(payload.as_ref(), &signature)
        .map_err(|_| work.error(true, format_args!("bootstrap rotation key proof rejected")))
}

impl World {
    /// Retained histories enforce source continuity and internal uniqueness.
    /// Later Admission origins cannot retroactively reserve a key against an
    /// earlier rotation. Exact then-current reservations are rechecked by the
    /// canonical candidate replay, not inferred from today's admission map.
    pub(super) fn validate_retained_rotation_namespace(
        &self,
        admissions: &BTreeMap<String, GovernanceValidatorAdmissionRecord>,
    ) -> Result<(), WorldError> {
        self.validate_retained_rotation_namespace_with_admission(
            admissions,
            &mut crate::world::governance::FinalityAdmission::hot(),
        )
    }
    pub(in crate::world) fn validate_retained_rotation_namespace_with_admission<
        C: FnMut() -> bool,
    >(
        &self,
        admissions: &BTreeMap<String, GovernanceValidatorAdmissionRecord>,
        work: &mut crate::world::governance::FinalityAdmission<'_, '_, C>,
    ) -> Result<(), WorldError> {
        work.reserve(96)?;
        validate_finality_key_rotation_history_capacity(
            self.state.governance_finality_key_rotations.len(),
            self.state.governance_bootstrap_finality_key_rotations.len(),
        )
        .map_err(invalid)?;
        let maximum = self
            .state
            .governance_finality_signer_registry
            .as_ref()
            .map_or(0, |r| r.signer_bindings.len())
            .checked_add(self.state.governance_finality_key_rotations.len())
            .and_then(|n| {
                n.checked_add(self.state.governance_bootstrap_finality_key_rotations.len())
            })
            .ok_or(WorldError::JournalMismatch)?;
        work.tree::<String, ()>(maximum)?;
        let mut keys = std::collections::BTreeSet::new();
        if let Some(raw) = &self.state.governance_finality_signer_registry {
            for key in raw.signer_bindings.values() {
                work.text(key)?;
                work.lookup(maximum, key.len())?;
            }
            keys.extend(raw.signer_bindings.values().cloned());
        }
        for record in self.state.governance_finality_key_rotations.values() {
            work.reserve(96)?;
            let body = record.body().map_err(invalid)?;
            work.lookup(admissions.len(), body.candidate_id.len())?;
            let origin = admissions.get(&body.candidate_id).ok_or_else(|| {
                work.error(true, format_args!("rotation original admission missing"))
            })?;
            work.work(
                1,
                (body.new_public_key_hex.len() + origin.finality_signer_public_key.len()) as u64,
            )?;
            work.lookup(maximum, body.new_public_key_hex.len())?;
            work.text(&body.new_public_key_hex)?;
            if body.new_public_key_hex == origin.finality_signer_public_key
                || !keys.insert(body.new_public_key_hex.clone())
            {
                return Err(work.error(
                    true,
                    format_args!("retained rotation reuses its origin or a historical new key"),
                ));
            }
        }
        for (id, record) in &self.state.governance_bootstrap_finality_key_rotations {
            work.reserve(96)?;
            let body = record.body().map_err(invalid)?;
            work.lookup(self.state.governance_finality_key_rotations.len(), id.len())?;
            work.lookup(maximum, body.new_public_key_hex.len())?;
            work.text(&body.new_public_key_hex)?;
            if self
                .state
                .governance_finality_key_rotations
                .contains_key(id)
                || !keys.insert(body.new_public_key_hex.clone())
            {
                return Err(work.error(
                    true,
                    format_args!("retained bootstrap rotation reuses a rotation ID or key"),
                ));
            }
        }
        Ok(())
    }
    /// All sources share one ID/key namespace and one capacity budget. Include
    /// current-batch reservations as well as the immutable parent authorities.
    pub(super) fn validate_rotation_reservation(
        &self,
        parent: &FinalityKeyRotationParentV1,
        rotation_id: &str,
        new_key: &str,
    ) -> Result<(), WorldError> {
        validate_finality_key_rotation_history_capacity(
            self.state.governance_finality_key_rotations.len(),
            self.state
                .governance_bootstrap_finality_key_rotations
                .len()
                .checked_add(1)
                .ok_or_else(|| invalid("rotation capacity overflow"))?,
        )
        .map_err(invalid)?;
        if self
            .state
            .governance_finality_key_rotations
            .contains_key(rotation_id)
            || self
                .state
                .governance_bootstrap_finality_key_rotations
                .contains_key(rotation_id)
            || parent
                .bootstrap_registry
                .as_ref()
                .is_some_and(|r| r.signer_bindings.values().any(|k| k == new_key))
            || parent
                .registry
                .as_ref()
                .is_some_and(|r| r.signer_bindings.values().any(|k| k == new_key))
            || parent
                .admissions
                .values()
                .any(|a| a.finality_signer_public_key == new_key)
            || self
                .state
                .governance_validator_admissions
                .values()
                .any(|a| a.finality_signer_public_key == new_key)
        {
            return Err(invalid(
                "rotation ID, original key or shared capacity rejected",
            ));
        }
        for record in self.state.governance_finality_key_rotations.values() {
            let b = record.body().map_err(invalid)?;
            if b.old_public_key_hex == new_key || b.new_public_key_hex == new_key {
                return Err(invalid(
                    "rotation cannot reuse admitted historical finality key",
                ));
            }
        }
        for record in self
            .state
            .governance_bootstrap_finality_key_rotations
            .values()
        {
            let b = record.body().map_err(invalid)?;
            if b.old_public_key_hex == new_key || b.new_public_key_hex == new_key {
                return Err(invalid(
                    "rotation cannot reuse bootstrap historical finality key",
                ));
            }
        }
        Ok(())
    }
    pub(super) fn project_bootstrap_finality_key_rotations(
        &self,
        registry: &mut GovernanceFinalitySignerRegistry,
        authority: &BTreeMap<String, &GovernanceValidatorAdmissionRecord>,
        epoch: u64,
    ) -> Result<(), WorldError> {
        self.project_bootstrap_finality_key_rotations_with_admission(
            registry,
            authority,
            epoch,
            &mut crate::world::governance::FinalityAdmission::hot(),
        )
    }
    pub(in crate::world) fn project_bootstrap_finality_key_rotations_with_admission<
        C: FnMut() -> bool,
    >(
        &self,
        registry: &mut GovernanceFinalitySignerRegistry,
        authority: &BTreeMap<String, &GovernanceValidatorAdmissionRecord>,
        epoch: u64,
        work: &mut crate::world::governance::FinalityAdmission<'_, '_, C>,
    ) -> Result<(), WorldError> {
        work.reserve(96)?;
        validate_finality_key_rotation_history_capacity(
            self.state.governance_finality_key_rotations.len(),
            self.state.governance_bootstrap_finality_key_rotations.len(),
        )
        .map_err(invalid)?;
        if self
            .state
            .governance_bootstrap_finality_key_rotations
            .is_empty()
        {
            return Ok(());
        }
        let raw = self
            .state
            .governance_finality_signer_registry
            .as_ref()
            .ok_or_else(|| {
                work.error(
                    true,
                    format_args!("bootstrap rotation source registry missing"),
                )
            })?;
        let source_digest = work.domain_hash_serde(
            raw,
            oasis7_agent_api::world_action::BOOTSTRAP_FINALITY_SOURCE_DOMAIN_V1,
        )?;
        let maximum = self.state.governance_bootstrap_finality_key_rotations.len();
        work.tree::<&str, Vec<&BootstrapFinalityKeyRotationRecordV1>>(maximum)?;
        work.scratch::<&BootstrapFinalityKeyRotationRecordV1>(
            maximum.checked_mul(5).ok_or(WorldError::JournalMismatch)?,
        )?;
        let mut groups: BTreeMap<&str, Vec<&BootstrapFinalityKeyRotationRecordV1>> =
            BTreeMap::new();
        for (id, record) in &self.state.governance_bootstrap_finality_key_rotations {
            work.reserve(96)?;
            let (body, old, new) = record.typed_parts().map_err(invalid)?;
            for _ in 0..3 {
                work.bootstrap_body(body)?;
            }
            work.authorization(&record.authorized_action.authorization, true)?;
            work.authorization(&record.authorized_action.authorization, false)?;
            work.authorization(&body.authorization, false)?;
            work.work(
                8 + record.authorized_action.authorization.signatures.len() as u64,
                (old.signature_hex.len()
                    + new.signature_hex.len()
                    + body.authorization.controller_account_id.len()) as u64,
            )?;
            record.validate().map_err(invalid)?;
            let body = record.body().map_err(invalid)?;
            work.lookup(self.state.governance_finality_key_rotations.len(), id.len())?;
            work.lookup(raw.signer_bindings.len(), body.node_id.len())?;
            work.work(
                4,
                (id.len()
                    + body.rotation_id.len()
                    + body.bootstrap_registry_digest_hex.len()
                    + source_digest.len()
                    + body.bootstrap_public_key_hex.len()) as u64,
            )?;
            if id != &body.rotation_id
                || self
                    .state
                    .governance_finality_key_rotations
                    .contains_key(id)
                || body.bootstrap_registry_digest_hex != source_digest
                || raw.signer_bindings.get(&body.node_id) != Some(&body.bootstrap_public_key_hex)
            {
                return Err(work.error(
                    true,
                    format_args!("bootstrap rotation original source or identity mismatch"),
                ));
            }
            work.lookup(maximum, body.node_id.len())?;
            groups.entry(&body.node_id).or_default().push(record);
        }
        for (node, mut records) in groups {
            work.work(
                (records.len() as u64)
                    .checked_mul(records.len() as u64 + 1)
                    .and_then(|n| n.checked_mul(11))
                    .ok_or(WorldError::JournalMismatch)?,
                0,
            )?;
            records.sort_by_key(|r| r.body().map(|b| b.expected_generation).unwrap_or(u64::MAX));
            work.lookup(raw.signer_bindings.len(), node.len())?;
            if let Some(key) = raw.signer_bindings.get(node) {
                work.text(key)?;
            }
            let mut key = raw.signer_bindings.get(node).cloned().ok_or_else(|| {
                work.error(true, format_args!("bootstrap rotation source node missing"))
            })?;
            work.text(&key)?;
            let mut effective = key.clone();
            let mut generation = 0_u64;
            let mut previous_activation = None;
            for record in records {
                let (body, old, new) = record.typed_parts().map_err(invalid)?;
                work.work(7, (body.old_public_key_hex.len() + key.len()) as u64)?;
                if body.expected_generation != generation
                    || body.old_public_key_hex != key
                    || previous_activation.is_some_and(|height| body.decision_height < height)
                    || body
                        .target_epoch
                        .checked_mul(self.governance_execution_policy().epoch_length_ticks)
                        != Some(body.activation_height)
                {
                    return Err(work.error(
                        true,
                        format_args!(
                            "bootstrap rotation history generation, key or boundary discontinuity"
                        ),
                    ));
                }
                verify_key_proof_with_admission(
                    body,
                    old,
                    BootstrapFinalityKeyRotationRoleV1::OldKeyAuthorization,
                    work,
                )?;
                verify_key_proof_with_admission(
                    body,
                    new,
                    BootstrapFinalityKeyRotationRoleV1::NewKeyPossession,
                    work,
                )?;
                work.text(&body.new_public_key_hex)?;
                key = body.new_public_key_hex.clone();
                generation = generation.checked_add(1).ok_or_else(|| {
                    work.error(true, format_args!("bootstrap generation exhausted"))
                })?;
                previous_activation = Some(body.activation_height);
                if body.target_epoch <= epoch {
                    work.text(&key)?;
                    effective = key.clone();
                }
            }
            // Effective authority records, rather than equality of keys, own
            // the source. A revocation or same-key Admission cannot be overlaid.
            work.lookup(authority.len(), node.len())?;
            work.lookup(registry.signer_bindings.len(), node.len())?;
            if !authority.contains_key(node)
                && let Some(binding) = registry.signer_bindings.get_mut(node)
            {
                *binding = effective;
            }
        }
        Ok(())
    }
    pub(super) fn prepare_bootstrap_finality_key_rotation(
        &self,
        action: &Action,
        authorization: &GovernanceAuthorizationV1,
    ) -> Result<BootstrapFinalityKeyRotationRecordV1, WorldError> {
        let Action::RotateGovernanceBootstrapFinalityKeyV1 {
            controller_account_id,
            body,
            old_key_proof,
            new_key_proof,
        } = action
        else {
            return Err(invalid("expected typed bootstrap finality rotation"));
        };
        body.validate_authorization(authorization)
            .map_err(invalid)?;
        self.verify_governance_action_for_next_commit(action, authorization)?;
        if controller_account_id != &body.authorization.controller_account_id {
            return Err(invalid("bootstrap rotation controller mismatch"));
        }
        let parent = self
            .bft_governance_parent
            .as_ref()
            .ok_or_else(|| invalid("bootstrap rotation requires qualified wire-3 parent"))?;
        let BftGovernanceSchedule::HeaderV3(schedule) = &parent.schedule else {
            return Err(invalid(
                "bootstrap rotation requires wire-3 membership execution",
            ));
        };
        if !matches!(
            parent.formal_handoff,
            Some(FormalBftHandoffBinding::HeaderV3(_))
        ) || schedule.pending_transition().is_some()
            || body.decision_height != schedule.height()
            || body
                .target_epoch
                .checked_mul(schedule.policy().epoch_length_ticks)
                != Some(body.activation_height)
        {
            return Err(invalid(
                "bootstrap rotation is outside exact free h/h+2 epoch boundary",
            ));
        }
        let original = &parent.rotation_parent;
        let raw = original
            .bootstrap_registry
            .as_ref()
            .ok_or_else(|| invalid("bootstrap source registry missing"))?;
        if bootstrap_finality_registry_digest_v1(raw).map_err(invalid)?
            != body.bootstrap_registry_digest_hex
            || raw.signer_bindings.get(&body.node_id) != Some(&body.bootstrap_public_key_hex)
            || Self::governance_validator_authority_records_at_epoch(
                &original.admissions,
                original.epoch,
            )
            .contains_key(&body.node_id)
        {
            return Err(invalid(
                "bootstrap rotation source is not the parent's effective authority",
            ));
        }
        if original
            .registry
            .as_ref()
            .and_then(|r| r.signer_bindings.get(&body.node_id))
            != Some(&body.old_public_key_hex)
            || !schedule.active_set().validators().values().any(|v| {
                v.validator_id == body.node_id && v.public_key_hex == body.old_public_key_hex
            })
        {
            return Err(invalid(
                "bootstrap old key is not parent's active finality key",
            ));
        }
        self.validate_rotation_reservation(original, &body.rotation_id, &body.new_public_key_hex)?;
        let mut generation = 0_u64;
        for record in original.bootstrap_rotations.values() {
            let previous = record.body().map_err(invalid)?;
            // A changed raw registry must never reset even an unrelated node's
            // retained source history to a newly claimed generation zero.
            if previous.bootstrap_registry_digest_hex != body.bootstrap_registry_digest_hex {
                return Err(invalid("bootstrap rotation source registry changed"));
            }
            if previous.node_id == body.node_id {
                if previous.bootstrap_public_key_hex != body.bootstrap_public_key_hex
                    || previous.target_epoch > original.epoch
                {
                    return Err(invalid(
                        "bootstrap rotation source conflicts or already pending",
                    ));
                }
                generation = generation.max(
                    previous
                        .expected_generation
                        .checked_add(1)
                        .ok_or_else(|| invalid("bootstrap generation exhausted"))?,
                );
            }
        }
        if body.expected_generation != generation {
            return Err(invalid("bootstrap rotation generation mismatch"));
        }
        for record in self
            .state
            .governance_bootstrap_finality_key_rotations
            .values()
        {
            let previous = record.body().map_err(invalid)?;
            if previous.node_id == body.node_id
                && previous.expected_generation >= body.expected_generation
            {
                return Err(invalid("bootstrap rotation generation already consumed"));
            }
        }
        verify_key_proof(
            body,
            old_key_proof,
            BootstrapFinalityKeyRotationRoleV1::OldKeyAuthorization,
        )?;
        verify_key_proof(
            body,
            new_key_proof,
            BootstrapFinalityKeyRotationRoleV1::NewKeyPossession,
        )?;
        Ok(BootstrapFinalityKeyRotationRecordV1 {
            authorized_action: GovernanceAuthorizedActionV1 {
                action: Box::new(action.clone()),
                authorization: authorization.clone(),
            },
            applied_at_tick: self.state.time,
        })
    }
}

#[cfg(test)]
#[path = "governance_bootstrap_finality_key_rotation_tests.rs"]
mod tests;
