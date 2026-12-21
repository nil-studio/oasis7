//! Read-only cross-check of a profile 2 publication interval. The ordinary
//! governance cache does not attest Rules, Wasm, or any intervening step.
//! No activation, plan, release approval or execution token is produced.
use super::super::super::{
    execution_bridge::{formal_package::original_input, formal_writer},
    formal_live_runtime,
};
use super::*;
use oasis7_runtime::{
    GovernanceHistoryVerificationError, ManifestHistoryLimits, ManifestPublications,
};

#[path = "formal_live_rule_roles.rs"]
mod roles;

#[path = "formal_live_rule_series.rs"]
pub(crate) mod series;

#[path = "formal_live_active_rule_plan.rs"]
pub(crate) mod active_plan;

type Read<T> = Result<T, FormalReadError>;

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    /// Includes the independently pinned initial publication.
    pub positions: usize,
    /// Cumulative budgets for material examined by this projection. Existing
    /// native transport, restore and package bounds remain in force.
    pub snapshot_bytes: usize,
    pub role_bytes: usize,
    pub artifact_bytes: usize,
    pub registry_records: usize,
    pub publications: usize,
    pub per_step: ManifestHistoryLimits,
}

struct Budget<'a> {
    limits: Limits,
    deadline: Instant,
    cancelled: &'a dyn Fn() -> bool,
}

fn unavailable(reason: &str) -> FormalReadError {
    FormalReadError::HistoryUnavailable(format!("HistoryUnavailable: rule history {reason}"))
}
fn invalid(reason: &str) -> FormalReadError {
    FormalReadError::Integrity(format!("rule history: {reason}"))
}

fn check_read(deadline: Instant, cancelled: &dyn Fn() -> bool) -> Read<()> {
    remaining(deadline)?;
    if cancelled() {
        return Err(unavailable("cancelled"));
    }
    Ok(())
}

impl Budget<'_> {
    fn check(&self) -> Read<()> {
        check_read(self.deadline, self.cancelled)
    }
    fn spend(remaining: &mut usize, n: usize, reason: &'static str) -> Read<()> {
        *remaining = remaining
            .checked_sub(n)
            .ok_or_else(|| unavailable(reason))?;
        Ok(())
    }
}

/// Checkpoints and role identities retain the association with each exact
/// publication. A durable-set marker can change the reading authority at the
/// same position. It cannot substitute a different record or manifest.
#[derive(Debug)]
pub(crate) struct Interval {
    pub origin: FormalReadCheckpointV1,
    pub target: FormalReadCheckpointV1,
    pub steps: Vec<Step>,
}

#[derive(Debug)]
pub(crate) struct Step {
    pub record_schema_version: u32,
    pub record_kind: FormalRecordKindV1,
    pub position: u64,
    pub record_id: String,
    pub after_state_root: String,
    pub rules_root: String,
    pub wasm_root: String,
    pub manifest_hash: String,
    pub publications: Option<ManifestPublications>,
    finality: Vec<Option<original_input::Finality>>,
}

struct Projection {
    governance: GovernanceProjection,
    snapshot_bytes: Vec<u8>,
    snapshot: Snapshot,
}

pub(crate) fn read(
    validated: &ValidatedFormalLiveConfigV1,
    target: &FormalReadAnchorRefV1,
    limits: Limits,
    deadline: Instant,
    cancelled: impl Fn() -> bool,
) -> Read<Interval> {
    remaining(deadline)?;
    if cancelled() {
        return Err(unavailable("cancelled"));
    }
    let reader =
        formal_live_runtime::business_reader_for(validated).map_err(FormalReadError::Internal)?;
    let resolver = resolver_from_validated(validated, reader).map_err(FormalReadError::Internal)?;
    resolver.rule_interval(target, limits, deadline, cancelled)
}

/// A common cut, not a causal link. The exact input can have been rejected
/// or unrelated to any proposal. No Applied association is inferred here.
#[derive(Debug)]
pub(crate) struct JointHistory {
    pub interval: Interval,
    pub input: original_input::Match,
}

/// A controlled record in the requested interval, not a second trust
/// anchor or a canonical block reference. Its authority comes from replay.
#[derive(Clone, Copy)]
pub(crate) struct PublicationRef<'a> {
    pub position: u64,
    pub record_id: &'a str,
}

#[derive(Clone, Copy)]
enum PublicationCheck<'a> {
    Publications,
    WithApprovals,
    WithFinality(PublicationRef<'a>),
    Series,
}

fn input_resolver(
    validated: &ValidatedFormalLiveConfigV1,
    query: &original_input::Query<'_>,
    deadline: Instant,
    cancelled: &impl Fn() -> bool,
) -> Read<NativeHistoryResolver> {
    remaining(deadline)?;
    if cancelled() {
        return Err(unavailable("cancelled"));
    }
    query.required_commitment()?;
    let reader =
        formal_live_runtime::business_reader_for(validated).map_err(FormalReadError::Internal)?;
    resolver_from_validated(validated, reader).map_err(FormalReadError::Internal)
}

pub(crate) fn read_original_input(
    validated: &ValidatedFormalLiveConfigV1,
    target: &FormalReadAnchorRefV1,
    limits: Limits,
    query: original_input::Query<'_>,
    deadline: Instant,
    cancelled: impl Fn() -> bool,
) -> Read<original_input::Match> {
    input_resolver(validated, &query, deadline, &cancelled)?
        .rule_original_input(target, limits, query, deadline, cancelled)
}

pub(crate) fn read_joint_history(
    validated: &ValidatedFormalLiveConfigV1,
    target: &FormalReadAnchorRefV1,
    limits: Limits,
    query: original_input::Query<'_>,
    deadline: Instant,
    cancelled: impl Fn() -> bool,
) -> Read<JointHistory> {
    input_resolver(validated, &query, deadline, &cancelled)?
        .rule_joint_history(target, limits, query, deadline, cancelled)
}

/// One candidate association at steps[step_index] of the verified interval.
/// change_index is local to that step, which can precede the terminal cut.
/// The same proposal and digest can occur in a rejected or unrelated action.
/// Neither the original Node action ID nor this index proves causality,
/// signature validity, signer eligibility or activation inclusion.
#[derive(Debug)]
pub(crate) struct PublishedInput {
    pub history: JointHistory,
    pub step_index: usize,
    pub change_index: usize,
}

pub(crate) fn read_published_input(
    validated: &ValidatedFormalLiveConfigV1,
    target: &FormalReadAnchorRefV1,
    limits: Limits,
    query: original_input::Query<'_>,
    deadline: Instant,
    cancelled: impl Fn() -> bool,
) -> Read<PublishedInput> {
    input_resolver(validated, &query, deadline, &cancelled)?
        .rule_published_input(target, limits, query, deadline, cancelled)
}

/// dark: #9415. Retain an earlier publication only after verifying the
/// entire suffix to the requested target. Never search for a matching copy.
pub(crate) fn read_published_input_at(
    validated: &ValidatedFormalLiveConfigV1,
    target: &FormalReadAnchorRefV1,
    publication: PublicationRef<'_>,
    limits: Limits,
    query: original_input::Query<'_>,
    deadline: Instant,
    cancelled: impl Fn() -> bool,
) -> Read<PublishedInput> {
    input_resolver(validated, &query, deadline, &cancelled)?.rule_published_input_at(
        target,
        publication,
        limits,
        query,
        deadline,
        cancelled,
    )
}

fn publication_index<'a>(
    claim: &original_input::ProposalClaim,
    changes: impl Iterator<Item = (u64, &'a str)>,
    check: impl Fn() -> Read<()>,
) -> Read<usize> {
    let mut found = None;
    for (index, (id, approved)) in changes.enumerate() {
        check()?;
        if id != claim.id {
            continue;
        }
        if found.is_some() {
            return Err(invalid("ambiguous proposal publication"));
        }
        // The certificate covers the full proposal before module_changes
        // is projected away. Never fall back to the applied manifest hash.
        if approved.as_bytes() != claim.approved_hash {
            return Err(unavailable("certificate differs from approved proposal"));
        }
        found = Some(index);
    }
    check()?;
    found.ok_or_else(|| unavailable("no publication for certificate proposal"))
}

impl NativeHistoryResolver {
    /// Read only the exact original input. A match says nothing about action
    /// acceptance, signer eligibility or association with an Applied event.
    pub(super) fn rule_original_input(
        &self,
        target: &FormalReadAnchorRefV1,
        limits: Limits,
        query: original_input::Query<'_>,
        deadline: Instant,
        cancelled: impl Fn() -> bool,
    ) -> Read<original_input::Match> {
        self.rule_input_projection(
            target,
            limits,
            query,
            deadline,
            cancelled,
            PublicationCheck::Publications,
        )
        .map(|(_, input)| input)
    }

    pub(super) fn rule_joint_history(
        &self,
        target: &FormalReadAnchorRefV1,
        limits: Limits,
        query: original_input::Query<'_>,
        deadline: Instant,
        cancelled: impl Fn() -> bool,
    ) -> Read<JointHistory> {
        let (interval, input) = self.rule_input_projection(
            target,
            limits,
            query,
            deadline,
            cancelled,
            PublicationCheck::WithApprovals,
        )?;
        Ok(JointHistory { interval, input })
    }

    pub(super) fn rule_published_input(
        &self,
        target: &FormalReadAnchorRefV1,
        limits: Limits,
        query: original_input::Query<'_>,
        deadline: Instant,
        cancelled: impl Fn() -> bool,
    ) -> Read<PublishedInput> {
        self.rule_published_input_at(
            target,
            PublicationRef {
                position: target.position,
                record_id: &target.record_id,
            },
            limits,
            query,
            deadline,
            cancelled,
        )
    }

    pub(super) fn rule_published_input_at(
        &self,
        target: &FormalReadAnchorRefV1,
        publication: PublicationRef<'_>,
        limits: Limits,
        query: original_input::Query<'_>,
        deadline: Instant,
        cancelled: impl Fn() -> bool,
    ) -> Read<PublishedInput> {
        let (interval, input) = self.rule_input_projection(
            target,
            limits,
            query,
            deadline,
            &cancelled,
            PublicationCheck::WithFinality(publication),
        )?;
        let history = JointHistory { interval, input };
        check_read(deadline, &cancelled)?;
        let interval = &history.interval;
        let step_index = publication
            .position
            .checked_sub(interval.origin.head_record.position)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| invalid("publication offset"))?;
        let step = interval
            .steps
            .get(step_index)
            .ok_or_else(|| invalid("missing publication step"))?;
        // rule_step verified both record IDs and this step's publication
        // position. Only scan its already bounded, approval-checked changes.
        if step.position != publication.position
            || step.record_id != publication.record_id
            || step.position != history.input.position
        {
            return Err(invalid("publication and input position mismatch"));
        }
        let facts = step
            .publications
            .as_ref()
            .ok_or_else(|| unavailable("missing publications"))?;
        let claim = history
            .input
            .proposal
            .as_ref()
            .ok_or_else(|| unavailable("missing proposal digest"))?;
        let change_index = publication_index(
            claim,
            facts
                .changes
                .iter()
                .map(|p| (p.proposal_id, p.proposal_hash.as_str())),
            || check_read(deadline, &cancelled),
        )?;
        check_finality(
            &step.finality,
            facts.changes.len(),
            change_index,
            &claim.finality,
        )?;
        check_read(deadline, &cancelled)?;
        Ok(PublishedInput {
            history,
            step_index,
            change_index,
        })
    }

    fn rule_input_projection(
        &self,
        target: &FormalReadAnchorRefV1,
        limits: Limits,
        query: original_input::Query<'_>,
        deadline: Instant,
        cancelled: impl Fn() -> bool,
        verification: PublicationCheck<'_>,
    ) -> Read<(Interval, original_input::Match)> {
        remaining(deadline)?;
        if cancelled() {
            return Err(unavailable("cancelled"));
        }
        target.validate().map_err(|_| invalid("original target"))?;
        query.required_commitment()?;
        let mut found = None;
        let interval = self.rule_interval_with_input(
            target,
            limits,
            deadline,
            cancelled,
            verification,
            |_, candidate, budget| {
                let (manifest, input, native) = roles::original(candidate, budget)?;
                let result = original_input::lookup(
                    candidate,
                    manifest,
                    input,
                    native,
                    &self.release,
                    &query,
                    || budget.check(),
                )?;
                found = Some(result);
                Ok(())
            },
        )?;
        // No projected value escapes before the final authority and complete
        // replay interval have been checked, even at a transition boundary.
        let input = found.ok_or_else(|| unavailable("initial record has no execution input"))?;
        Ok((interval, input))
    }

    pub(super) fn rule_interval(
        &self,
        target: &FormalReadAnchorRefV1,
        limits: Limits,
        deadline: Instant,
        cancelled: impl Fn() -> bool,
    ) -> Read<Interval> {
        self.rule_interval_with_input(
            target,
            limits,
            deadline,
            cancelled,
            PublicationCheck::Publications,
            |_, _, _| Ok(()),
        )
    }

    fn rule_interval_with_input(
        &self,
        target: &FormalReadAnchorRefV1,
        limits: Limits,
        deadline: Instant,
        cancelled: impl Fn() -> bool,
        verification: PublicationCheck<'_>,
        mut on_input: impl FnMut(&Step, &FormalCandidateMaterialV1, &mut Budget<'_>) -> Read<()>,
    ) -> Read<Interval> {
        let mut budget = Budget {
            limits,
            deadline,
            cancelled: &cancelled,
        };
        budget.check()?;
        let origin = &self.external_origin;
        let first = origin.head().record();
        if first.kind != FormalRecordKindV1::InitialActivation
            || origin.authority().definition().profile_version != 2
        {
            return Err(invalid(
                "expected a controlled profile 2 initial publication",
            ));
        }
        let count = target
            .position
            .checked_sub(first.position)
            .and_then(|distance| distance.checked_add(1))
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| invalid("invalid target range"))?;
        if count > limits.positions {
            return Err(unavailable("position limit"));
        }

        let input_at = match verification {
            // Leave terminal requests on the original path, including
            // qualification of a zero-distance origin before returning no input.
            PublicationCheck::WithFinality(pin) if pin.position != target.position => {
                if pin.position <= first.position || pin.position > target.position {
                    return Err(unavailable("publication outside execution interval"));
                }
                pin.position
            }
            _ => target.position,
        };

        // Even the zero-distance case must prove the actual external origin
        // and check its material. A user-supplied target is never an anchor.
        let (mut previous, initial) = {
            // There is no earlier replay step to vouch for the local proof.
            // Passing None invokes verify_formal_qualified on that proof.
            let cut = self.governance_cut(origin, None)?;
            let local =
                formal_writer::read_published_candidate_at(&self.writer_directory, first.position)
                    .map_err(FormalReadError::Internal)?;
            let restored;
            let (candidate, proof) = if let Some((candidate, proof)) = &local {
                (candidate, proof)
            } else {
                restored = self.restore_exact_history_cut(&cut, deadline)?;
                (restored.candidate(), restored.proof())
            };
            let expanded = self.validate_material_for_replayed_cut(&cut, candidate, proof)?;
            let projection =
                self.rule_projection(origin, &candidate.material, expanded, &mut budget)?;
            let roots = roles::check(
                &candidate.material,
                None,
                &projection.snapshot,
                &self.release,
                &mut budget,
            )?;
            (projection, roots)
        };
        let mut steps = vec![step(origin, &previous.snapshot, initial, None, &budget)?];

        // Use the existing uncached exact replay, including recovery and
        // durable-set transitions. The semantic callback runs only after
        // the proof advances its opaque predecessor.
        let replayed = self
            .replay_exact_origin_for_prewarm(
                target,
                ReplayTargetPolicy::Exact,
                deadline,
                |cursor, position, pending, operation_deadline| {
                    if cancelled() {
                        return Err(ReplayFailure::Invalid(unavailable("cancelled")));
                    }
                    if let Some((candidate, proof)) =
                        formal_writer::read_published_candidate_at(&self.writer_directory, position)
                            .map_err(|e| ReplayFailure::Invalid(FormalReadError::Internal(e)))?
                    {
                        return Ok(ReplayStepProof {
                            proof,
                            candidate: Some(candidate),
                        });
                    }
                    self.restore_history_step(cursor, position, pending, operation_deadline)
                        .map_err(ReplayFailure::Invalid)
                },
                |predecessor, anchor, proof, candidate| {
                    let checked = self
                        .rule_step(
                            &mut previous,
                            steps.last().expect("initial publication"),
                            predecessor,
                            anchor,
                            proof,
                            candidate,
                            verification,
                            &mut budget,
                        )
                        .map_err(ReplayFailure::Invalid)?;
                    if matches!(verification, PublicationCheck::Series)
                        || checked.position == input_at
                    {
                        if let PublicationCheck::WithFinality(pin) = verification
                            && input_at != target.position
                            && checked.record_id != pin.record_id
                        {
                            return Err(ReplayFailure::Invalid(unavailable(
                                "different publication record",
                            )));
                        }
                        let material = candidate.ok_or_else(|| {
                            ReplayFailure::Invalid(unavailable("missing input candidate"))
                        })?;
                        on_input(&checked, material, &mut budget)
                            .map_err(ReplayFailure::Invalid)?;
                    }
                    steps.push(checked);
                    Ok(())
                },
            )
            .map_err(ReplayFailure::into_read_error)?;
        budget.check()?;
        if steps.len() != count
            || !requested_anchor_matches(&replayed.anchor, target)?
            || steps
                .last()
                .is_none_or(|last| last.record_id != target.record_id)
            || replayed.anchor.authority().definition().profile_version != 2
            || replayed.anchor.head().record().world != first.world
        {
            return Err(invalid("incomplete interval or wrong final authority"));
        }
        Ok(Interval {
            origin: origin.checkpoint(),
            target: replayed.anchor.checkpoint(),
            steps,
        })
    }

    fn rule_projection(
        &self,
        anchor: &VerifiedFormalReadAnchorV1,
        material: &ClosedRecord,
        expanded: Option<Vec<u8>>,
        budget: &mut Budget<'_>,
    ) -> Read<Projection> {
        budget.check()?;
        let bytes = match expanded {
            Some(bytes) => bytes,
            None => material
                .snapshot_bytes()
                .map_err(|e| invalid(&e.to_string()))?,
        };
        if bytes.len() > budget.limits.per_step.snapshot_bytes {
            return Err(unavailable("per-step snapshot limit"));
        }
        Budget::spend(
            &mut budget.limits.snapshot_bytes,
            bytes.len(),
            "snapshot byte limit",
        )?;
        let snapshot = oasis7_world_state::codec::snapshot_from_cbor(&bytes)
            .map_err(|e| invalid(&e.to_string()))?;
        let scope = &snapshot.chain_resource_manifest;
        let expected = &anchor.head().record().world;
        if scope.world_id != expected.world_id
            || scope.chain_id != expected.chain_id
            || scope.genesis_ref.as_deref() != Some(expected.genesis_digest.as_str())
        {
            return Err(invalid("snapshot world, chain or genesis mismatch"));
        }
        budget.check()?;
        let governance =
            self.governance_projection_from_bytes(anchor, material, &bytes, budget.deadline)?;
        if snapshot.journal_commitment.is_empty() {
            return Err(invalid("missing journal commitment"));
        }
        budget.check()?;
        Ok(Projection {
            governance,
            snapshot_bytes: bytes,
            snapshot,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn rule_step(
        &self,
        previous: &mut Projection,
        last: &Step,
        predecessor: &VerifiedFormalReadAnchorV1,
        anchor: &VerifiedFormalReadAnchorV1,
        proof: &FormalQualifiedCommitProofV1,
        candidate: Option<&FormalCandidateMaterialV1>,
        verification: PublicationCheck<'_>,
        budget: &mut Budget<'_>,
    ) -> Read<Step> {
        budget.check()?;
        let record = anchor.head().record();
        let parent = predecessor.head().record();
        if predecessor.authority().definition().profile_version != 2
            || anchor.authority().definition().profile_version != 2
            || record.kind != FormalRecordKindV1::Execution
            || record.world != parent.world
            || record.world != self.external_origin.head().record().world
            || parent.position != last.position
            || last.position.checked_add(1) != Some(record.position)
            || predecessor.head().head().record_id != last.record_id
            || record.parent_record_id != last.record_id
            || record.before_state_root != parent.after_state_root
            || record.execution_policy_digest != parent.execution_policy_digest
        {
            return Err(invalid("discontinuous profile, policy or predecessor"));
        }
        let candidate = candidate.ok_or_else(|| unavailable("missing qualified material"))?;
        let cut = self.governance_cut(anchor, Some(proof.clone()))?;
        let expanded = self.validate_material_for_replayed_cut(&cut, candidate, proof)?;
        budget.check()?;
        let frozen = candidate
            .frozen_material
            .as_ref()
            .ok_or_else(|| unavailable("missing Frozen prestate"))?;
        roles::check(frozen, None, &previous.snapshot, &self.release, budget)?;
        let next = self.rule_projection(anchor, &candidate.material, expanded, budget)?;
        let roots = roles::check(
            &candidate.material,
            Some(&previous.snapshot),
            &next.snapshot,
            &self.release,
            budget,
        )?;
        verify_governance_successor(&previous.governance, &next.governance, || budget.check())?;
        let (publications, finality) =
            collect(previous, &next, verification, record.position, budget)?;
        if publications.from_record != last.record_id
            || publications.to_record != anchor.head().head().record_id
            || publications.position != record.position
        {
            return Err(invalid("publication events refer to another proof step"));
        }
        let mut checked = step(anchor, &next.snapshot, roots, Some(publications), budget)?;
        checked.finality = finality;
        *previous = next;
        Ok(checked)
    }
}

fn step(
    anchor: &VerifiedFormalReadAnchorV1,
    snapshot: &Snapshot,
    (rules_root, wasm_root): (String, String),
    publications: Option<ManifestPublications>,
    budget: &Budget<'_>,
) -> Read<Step> {
    use oasis7_world_state::util::{JsonHashWorkErrorV1, hash_json_with_work_v1};
    let mut left = budget.limits.per_step.hash_bytes;
    let manifest_hash = hash_json_with_work_v1(&snapshot.manifest, &mut |_, bytes| {
        budget.check()?;
        left = left
            .checked_sub(bytes)
            .ok_or_else(|| unavailable("manifest digest limit"))?;
        Ok(())
    })
    .map_err(|e| match e {
        JsonHashWorkErrorV1::Work(e) => e,
        JsonHashWorkErrorV1::Codec(_) => invalid("manifest digest"),
    })?;
    Ok(Step {
        record_schema_version: anchor.head().record().schema_version,
        record_kind: anchor.head().record().kind.clone(),
        position: anchor.head().record().position,
        record_id: anchor.head().head().record_id,
        after_state_root: anchor.head().record().after_state_root.clone(),
        rules_root,
        wasm_root,
        manifest_hash,
        publications,
        finality: Vec::new(),
    })
}

fn collect(
    before: &Projection,
    after: &Projection,
    verification: PublicationCheck<'_>,
    position: u64,
    budget: &mut Budget<'_>,
) -> Read<(ManifestPublications, Vec<Option<original_input::Finality>>)> {
    let check = || budget.check().map_err(|e| e.to_string());
    let mut details = Vec::new();
    let facts = if matches!(verification, PublicationCheck::Series)
        || matches!(verification, PublicationCheck::WithFinality(pin) if pin.position == position)
    {
        ManifestPublications::collect_with_approval_details(
            &before.governance.snapshot,
            &before.snapshot_bytes,
            &after.governance.snapshot,
            &after.snapshot_bytes,
            budget.limits.per_step,
            check,
            |height, minimum, ids| {
                check()?;
                if details.len() >= budget.limits.publications {
                    return Err("publication count limit".into());
                }
                details
                    .try_reserve(1)
                    .map_err(|_| "publication metadata storage".to_string())?;
                let value = match (height, minimum) {
                    (Some(height), Some(minimum)) => Some(original_input::Finality {
                        height,
                        minimum,
                        signers: original_input::signer_digest(ids.iter(), check)?,
                    }),
                    _ => None,
                };
                details.push(value);
                Ok(())
            },
        )
    } else {
        let collect = match verification {
            PublicationCheck::Publications => oasis7_runtime::collect_manifest_publications,
            PublicationCheck::WithApprovals
            | PublicationCheck::WithFinality(_)
            | PublicationCheck::Series => ManifestPublications::collect_with_approvals,
        };
        collect(
            &before.governance.snapshot,
            &before.snapshot_bytes,
            &after.governance.snapshot,
            &after.snapshot_bytes,
            budget.limits.per_step,
            check,
        )
    };
    let source_error = before
        .governance
        .reader
        .take_error()?
        .or(after.governance.reader.take_error()?);
    let facts = facts.map_err(|e| match e {
        GovernanceHistoryVerificationError::Capacity(diagnostic)
        | GovernanceHistoryVerificationError::Budget(diagnostic) => unavailable(&diagnostic),
        GovernanceHistoryVerificationError::Invalid(diagnostic) => {
            source_error.unwrap_or_else(|| invalid(&diagnostic))
        }
    })?;
    Budget::spend(
        &mut budget.limits.publications,
        facts.changes.len(),
        "publication count limit",
    )?;
    budget.check()?;
    Ok((facts, details))
}

fn check_finality(
    details: &[Option<original_input::Finality>],
    count: usize,
    index: usize,
    expected: &original_input::Finality,
) -> Read<()> {
    if details.len() != count {
        return Err(invalid("incomplete publication metadata"));
    }
    if details.get(index).and_then(Option::as_ref) != Some(expected) {
        return Err(unavailable("certificate differs from applied finality"));
    }
    Ok(())
}

#[cfg(test)]
mod publication_tests {
    use super::*;

    #[test]
    fn published_input_preserves_signer_boundaries_order_and_multiplicity() {
        let digest = |ids: &[&str]| {
            let ids: Vec<_> = ids.iter().map(|id| id.to_string()).collect();
            original_input::signer_digest(ids.iter(), || Ok::<_, ()>(())).unwrap()
        };
        assert_ne!(digest(&["a|b", "c"]), digest(&["a", "b|c"]));
        assert_ne!(digest(&["a", "b"]), digest(&["b", "a"]));
        assert_ne!(digest(&["a", "a"]), digest(&["a"]));
        let mut checks = 0;
        let result = original_input::signer_digest(["a".repeat(8193)].iter(), || {
            checks += 1;
            if checks == 3 {
                Err("cancelled")
            } else {
                Ok(())
            }
        });
        assert_eq!(result, Err("cancelled"));
        assert_eq!(checks, 3);
    }

    #[test]
    fn published_input_requires_complete_finality_at_exact_index() {
        let expected = || original_input::Finality {
            height: 1,
            minimum: 1,
            signers: [0; 32],
        };
        let values = [None, Some(expected())];
        assert!(check_finality(&values, 2, 1, &expected()).is_ok());
        assert!(check_finality(&values, 2, 0, &expected()).is_err());
        assert!(check_finality(&values, 1, 1, &expected()).is_err());
        assert!(check_finality(&values, 2, 2, &expected()).is_err());
    }

    #[test]
    fn published_input_rejects_ambiguous_and_nonadjacent_matches() {
        let claim = original_input::ProposalClaim {
            id: 7,
            approved_hash: [b'a'; 64],
            finality: original_input::Finality {
                height: 1,
                minimum: 1,
                signers: [0; 32],
            },
        };
        let hash = "a".repeat(64);
        let hit = (7, hash.as_str());
        let other = (8, hash.as_str());
        assert_eq!(
            publication_index(&claim, [other, hit, other].into_iter(), || Ok(())).unwrap(),
            1
        );
        assert!(matches!(
            publication_index(&claim, [hit, other, hit].into_iter(), || Ok(())),
            Err(FormalReadError::Integrity(reason)) if reason.contains("ambiguous")
        ));
    }
}
