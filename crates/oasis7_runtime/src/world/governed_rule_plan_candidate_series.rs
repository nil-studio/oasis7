//! Candidate-only publication series inspection and pre-publication continuity
//! checks for governed rule plans (#9415, #9171).
//!
//! Used by profile-2 archive series cross-checks where the archive carrier
//! schema (`1/3/4/5/6`) authenticates manifest publications and governance
//! certificates without committing `VersionActivationV1` cores or canonical
//! block heights (`doc/world-runtime/module/module-lifecycle.md#activation-carrier-compatibility`).
//! Does **not** mint [`ActiveRuleBinding`] or [`VerifiedActiveRulePlan`].

use super::*;

/// Candidate-only publication step material without canonical block height claims.
#[derive(Clone, Copy)]
pub struct CandidatePublicationInput<'a> {
    pub core_bytes: &'a [u8],
    pub activation_id: RuleHashV1,
    pub before: &'a World,
    pub governance_receipt: &'a [u8],
    pub after: &'a World,
    pub plan_bytes: Option<&'a [u8]>,
}

/// Non-capability candidate cross-check summary for archive carriers that lack
/// record-committed `VersionActivationV1` cores or canonical height mappings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CandidateRulePublicationReport {
    pub governing_manifest_hash: RuleHashV1,
    pub candidate_execution_version: &'static str,
    pub candidate_activation_id: Option<RuleHashV1>,
    pub candidate_metering_schedule_hash: Option<RuleHashV1>,
    pub candidate_plan_hash: Option<RuleHashV1>,
    pub candidate_node_summary: Option<GovernedNodeSummary>,
}

impl World {
    /// Candidate-only cross-check of ordered governed manifest publications
    /// against this target [`World`] without minting [`VerifiedActiveRulePlan`]
    /// or equating formal archive positions to canonical block heights.
    pub fn inspect_candidate_rule_publications<C: FnMut() -> bool>(
        &self,
        scope: GovernedRuleScope<'_>,
        origin_manifest_hash: RuleHashV1,
        publications: &[CandidatePublicationInput<'_>],
        limits: GovernedActivationLimits,
        compile: Option<GovernedCompileContracts<'_>>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<CandidateRulePublicationReport, GovernedRuleBindingError> {
        ctx.contribute(|ctx| {
            ctx.charge_work(16, 1024)?;
            if !valid_id(scope.world_id)
                || !valid_id(scope.branch_id)
                || !valid_id(scope.profile_id)
                || scope.world_id == "unbound"
                || scope.branch_id == "unbound"
                || publications.len() > limits.max_transitions
            {
                return Err(GovernedRuleBindingError::ActivationHistory);
            }
            let check_scope = |w: &World, ctx: &mut ControlPageContext<'_, C>| {
                ctx.charge_work(2, 64)?;
                let crm = &w.chain_resource_manifest;
                if crm.world_id.is_empty()
                    || crm.chain_id.is_empty()
                    || crm.world_id == "unbound"
                    || crm.chain_id == "unbound"
                    || crm.world_id != scope.world_id
                    || crm.chain_id != scope.branch_id
                {
                    return Err(GovernedRuleBindingError::ActivationHistory);
                }
                Ok(())
            };
            check_scope(self, ctx)?;
            ctx.qualify_owned_control_allocations()?;
            let _scope_fee = ctx.memory_budget().reserve(
                scope.world_id.len() + scope.branch_id.len() + size_of::<ActivationScope>(),
                MemoryClass::Ordinary,
            )?;
            let activation_scope = ActivationScope {
                world_id: scope.world_id.to_owned(),
                branch_id: scope.branch_id.to_owned(),
            };
            let mut shared_limits = EvidenceLimits {
                core_bytes: limits.core_bytes,
                receipt_bytes: limits.receipt_bytes,
                total_manifest_bytes: limits.total_manifest_bytes,
                total_wasm_bytes: limits.total_wasm_bytes,
                plan: limits.wire_bounds,
            };

            let mut cur_manifest = origin_manifest_hash;
            let mut cur_version = EXECUTION_VERSION_NATIVE_V0;
            let mut cur_activation: Option<RuleHashV1> = None;
            let mut cur_metering: Option<RuleHashV1> = None;
            let mut last_verified: Option<(&World, Option<&[u8]>, GovernedTransition)> = None;

            for ev in publications {
                check_scope(ev.before, ctx)?;
                check_scope(ev.after, ctx)?;
                let verified = inspect_governed_transition(
                    Evidence {
                        scope: &activation_scope,
                        core_bytes: ev.core_bytes,
                        activation_id: ev.activation_id,
                        before: ev.before,
                        governance_receipt: ev.governance_receipt,
                        after: ev.after,
                        plan: ev.plan_bytes,
                    },
                    &mut shared_limits,
                    ctx,
                )?;
                let core = verified.core();
                if core.base_manifest_hash.0 != cur_manifest
                    || core.from_execution_version != cur_version
                    || core.prior_activation_id.map(|h| h.0) != cur_activation
                {
                    return Err(GovernedRuleBindingError::ActivationHistory);
                }
                cur_manifest = core.new_manifest_hash.0;
                cur_version = verified.version_id();
                cur_activation = Some(verified.activation_id());
                cur_metering = Some(core.metering_schedule_hash.0);
                last_verified = Some((ev.after, ev.plan_bytes, verified));
            }

            if !matches_manifest(
                ManifestHashSource::World(&self.manifest),
                &cur_manifest,
                ctx,
            )? {
                return Err(GovernedRuleBindingError::WorldManifestMismatch);
            }

            match last_verified {
                None | Some((_, _, GovernedTransition::NativeV0 { .. })) => {
                    ensure_no_governed_plan_carrier(&self.manifest, ctx)
                        .map_err(|_| GovernedRuleBindingError::CarrierPresence)?;
                    Ok(CandidateRulePublicationReport {
                        governing_manifest_hash: cur_manifest,
                        candidate_execution_version: EXECUTION_VERSION_NATIVE_V0,
                        candidate_activation_id: cur_activation,
                        candidate_metering_schedule_hash: cur_metering,
                        candidate_plan_hash: None,
                        candidate_node_summary: None,
                    })
                }
                Some((after, plan_bytes, GovernedTransition::RulePlan(governed))) => {
                    let body = plan_bytes.ok_or(GovernedRuleBindingError::ActivationEvidence(
                        "missing version-specific rule plan bytes",
                    ))?;
                    let compile_contracts =
                        compile.ok_or(GovernedRuleBindingError::MissingPlanContracts)?;
                    let selected = Selection {
                        activation: cur_activation
                            .ok_or(GovernedRuleBindingError::ActivationHistory)?,
                        manifest: cur_manifest,
                        version: cur_version,
                        metering: cur_metering
                            .ok_or(GovernedRuleBindingError::ActivationHistory)?,
                    };
                    let (_, plan_hash, _, _, node_summary) = self
                        .verify_target_rule_plan_candidate(
                            governed,
                            after,
                            body,
                            selected,
                            limits.wire_bounds,
                            &compile_contracts,
                            ctx,
                        )?;
                    Ok(CandidateRulePublicationReport {
                        governing_manifest_hash: cur_manifest,
                        candidate_execution_version: cur_version,
                        candidate_activation_id: cur_activation,
                        candidate_metering_schedule_hash: cur_metering,
                        candidate_plan_hash: Some(plan_hash),
                        candidate_node_summary: Some(node_summary),
                    })
                }
            }
        })
    }

    /// Paid authority & pre-deployed artifact continuity check between an
    /// archive-verified `predecessor` world (`prev_step.after_state_root`) and
    /// an in-step pre-publication `self` world immediately before
    /// `apply_proposal_with_finality`.
    pub fn matches_pre_publication_authority_and_artifacts<C: FnMut() -> bool>(
        &self,
        predecessor: &Self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool, ControlPageError> {
        let visits = 16u64
            .saturating_add(self.module_artifacts.len() as u64)
            .saturating_add(self.module_artifact_bytes.len() as u64)
            .saturating_add(self.proposals.len() as u64)
            .saturating_add(self.state.governance_validator_admissions.len() as u64)
            .saturating_add(self.state.governance_finality_key_rotations.len() as u64)
            .saturating_add(self.state.governance_bootstrap_finality_key_rotations.len() as u64);
        ctx.charge_work(visits, visits.saturating_mul(64))?;

        if self.release_security_policy != predecessor.release_security_policy
            || self.chain_resource_manifest != predecessor.chain_resource_manifest
            || self.governance_execution_policy != predecessor.governance_execution_policy
            || self.governance_finality_epoch_snapshots
                != predecessor.governance_finality_epoch_snapshots
            || self.governance_emergency_brake_until_tick
                != predecessor.governance_emergency_brake_until_tick
            || self.proposals != predecessor.proposals
            || self.next_proposal_id != predecessor.next_proposal_id
            || self.next_proposal_id_era != predecessor.next_proposal_id_era
            || self.module_limits_max != predecessor.module_limits_max
            || self.module_registry != predecessor.module_registry
            || self.module_artifacts != predecessor.module_artifacts
            || self.module_artifact_bytes.len() != predecessor.module_artifact_bytes.len()
            || self.state.governance_finality_signer_registry
                != predecessor.state.governance_finality_signer_registry
            || self.state.governance_validator_admissions
                != predecessor.state.governance_validator_admissions
            || self.state.governance_finality_key_rotations
                != predecessor.state.governance_finality_key_rotations
            || self.state.governance_bootstrap_finality_key_rotations
                != predecessor
                    .state
                    .governance_bootstrap_finality_key_rotations
            || self.state.module_admission_freezes != predecessor.state.module_admission_freezes
            || self.state.node_identity_bindings != predecessor.state.node_identity_bindings
            || self.state.time < predecessor.state.time
        {
            return Ok(false);
        }

        for ((hash_a, bytes_a), (hash_b, bytes_b)) in self
            .module_artifact_bytes
            .iter()
            .zip(&predecessor.module_artifact_bytes)
        {
            let cmp_bytes = (hash_a.len() + bytes_a.len()) as u64;
            ctx.charge_work(1 + cmp_bytes.div_ceil(64), cmp_bytes)?;
            if hash_a != hash_b || bytes_a.as_ref() != bytes_b.as_ref() {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
