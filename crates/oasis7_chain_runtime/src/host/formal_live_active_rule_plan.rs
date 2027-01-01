//! Profile-2 archive rule-series cross-check and fail-closed activation carrier
//! compatibility gate (#9415, #9171).
//!
//! Per `doc/world-runtime/module/module-lifecycle.md#activation-carrier-compatibility`
//! (`O7-REQ-8531ca96-5e0c-4893-b8ec-5c6ce8cd8a96`):
//! 1. Existing `controlled_single_authority` profile-2 archive record schemas
//!    (`InitialActivation` `1 | 5`, `Execution` `3 | 4 | 5 | 6`) authenticate
//!    `Rules`, `Wasm`, `Cognition` (`ManifestPublications`), and `ExecutionManifest`
//!    (`WithFinality` submission inventory), **not** an ordered `VersionActivationV1`
//!    core commitment or canonical block height mapping (`step.position` is a
//!    formal archive control position, never a canonical block height).
//! 2. [`read_candidate_rule_series`] / [`NativeHistoryResolver::inspect_candidate_rule_series`]
//!    verifies the strict archive series, `after_state_root`, `ReleaseSecurityPolicy`,
//!    pre-publication governance/artifact continuity, and candidate transition/plan
//!    material against the target [`World`] **without** minting [`ActiveRuleBinding`]
//!    or [`VerifiedActiveRulePlan`] and **without** equating formal `step.position`
//!    to canonical block heights.
//! 3. [`read_active_rule_binding`] / [`NativeHistoryResolver::resolve_active_rule_binding`]
//!    enforces the profile-2 carrier compatibility gate and fails closed on
//!    existing profile-2 archive schemas (`1/3/4/5/6`) and any unrecognized
//!    carrier schema so an executable capability token is never minted from
//!    uncommitted caller `core_bytes` or formal archive positions.

use super::*;
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_runtime::{
    ActiveRuleBinding, CandidatePublicationInput, CandidateRulePublicationReport,
    GovernedActivationLimits, GovernedCompileContracts, GovernedRuleBindingError,
    GovernedRuleScope, ReleaseSecurityPolicy,
};
use oasis7_wasm_abi::rule_plan::RuleHashV1;
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::mem::size_of;

pub(crate) struct StepActivationMaterial<'a> {
    pub core_bytes: &'a [u8],
    pub activation_id: RuleHashV1,
    /// Committed World at the archive predecessor step (`prev_step.after_state_root`).
    pub predecessor: &'a World,
    /// In-step World immediately prior to `apply_proposal_with_finality` (`before.state.time >= predecessor.state.time`).
    pub before: &'a World,
    /// Committed World at the publication step (`step.after_state_root`).
    pub after: &'a World,
    pub plan_bytes: Option<&'a [u8]>,
}

pub(crate) struct ActiveRuleBindingQuery<'a> {
    pub target: &'a FormalReadAnchorRefV1,
    pub history_limits: Limits,
    pub inventory: series::Inventory<'a>,
    pub input_query: original_input::Query<'a>,
    /// Ordered 1-to-1 with single-publication governed steps across `series.inputs`.
    pub publications: &'a [StepActivationMaterial<'a>],
    pub target_world: &'a World,
    pub activation_limits: GovernedActivationLimits,
    pub compile: Option<GovernedCompileContracts<'a>>,
}

/// Non-capability candidate report produced by [`NativeHistoryResolver::inspect_candidate_rule_series`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CandidateRuleSeriesReport {
    pub origin: FormalReadCheckpointV1,
    pub target: FormalReadCheckpointV1,
    pub world_id: String,
    pub chain_id: String,
    pub profile_id: String,
    pub origin_manifest_hash: RuleHashV1,
    pub target_manifest_hash: RuleHashV1,
    pub publications_verified: usize,
    pub publication_report: CandidateRulePublicationReport,
}

fn is_known_existing_profile2_step_schema(step: &Step, is_origin: bool) -> bool {
    if is_origin {
        step.record_kind == FormalRecordKindV1::InitialActivation
            && matches!(step.record_schema_version, 1 | 5)
    } else {
        step.record_kind == FormalRecordKindV1::Execution
            && matches!(step.record_schema_version, 3..=6)
    }
}

fn check_existing_profile2_series_schemas(interval: &Interval) -> Read<()> {
    for (idx, step) in interval.steps.iter().enumerate() {
        if !is_known_existing_profile2_step_schema(step, idx == 0) {
            return Err(invalid("unsupported profile 2 activation carrier schema"));
        }
    }
    Ok(())
}

/// Enforce `doc/world-runtime/module/module-lifecycle.md#activation-carrier-compatibility`:
/// none of the existing profile-2 record schemas (`1, 3, 4, 5, 6`) commit
/// `VersionActivationV1` cores or canonical block-height mappings, and unknown
/// schemas must fail closed without downgrade.
fn ensure_profile2_activation_carrier_supported(interval: &Interval) -> Read<()> {
    check_existing_profile2_series_schemas(interval)?;
    Err(unavailable(
        "profile 2 carrier schema lacks activation-core and canonical-block inclusion commitments",
    ))
}

fn decode_hex32(text: &str, label: &'static str) -> Read<RuleHashV1> {
    if text.len() != 64
        || !text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(invalid(label));
    }
    let mut out = [0u8; 32];
    hex::decode_to_slice(text, &mut out).map_err(|_| invalid(label))?;
    Ok(out)
}

fn check_world_manifest<C: FnMut() -> bool>(
    world: &World,
    expected: &RuleHashV1,
    ctx: &mut ControlPageContext<'_, C>,
    label: &'static str,
) -> Read<()> {
    let matched = world
        .matches_paid_world_manifest(expected, ctx)
        .map_err(map_binding_error)?;
    if !matched {
        return Err(invalid(label));
    }
    Ok(())
}

/// Cryptographically bind a candidate `World` to the authenticated archive
/// step's `after_state_root` (BLAKE3 over canonical `Snapshot` CBOR) AND the
/// resolver's `ReleaseSecurityPolicy`.
fn check_world_matches_archive_step<C: FnMut() -> bool>(
    world: &World,
    expected_after_state_root: &str,
    expected_release: &ReleaseSecurityPolicy,
    max_snapshot_bytes: usize,
    ctx: &mut ControlPageContext<'_, C>,
    label: &'static str,
) -> Read<()> {
    ctx.charge_work(4, 128).map_err(map_control_error)?;
    if world.release_security_policy() != expected_release {
        return Err(invalid(label));
    }
    let snapshot_bytes =
        oasis7_world_state::codec::snapshot_cbor(&world.snapshot()).map_err(|_| invalid(label))?;
    if snapshot_bytes.is_empty() || snapshot_bytes.len() > max_snapshot_bytes {
        return Err(unavailable("world snapshot byte bound exceeded"));
    }
    let _snapshot_fee = ctx
        .memory_budget()
        .reserve(snapshot_bytes.len(), MemoryClass::Ordinary)
        .map_err(|e| map_control_error(ControlPageError::from(e)))?;
    let mut hasher = blake3::Hasher::new();
    for chunk in snapshot_bytes.chunks(8192) {
        ctx.charge_work(1, chunk.len() as u64)
            .map_err(map_control_error)?;
        hasher.update(chunk);
    }
    if hasher.finalize().to_hex().as_str() != expected_after_state_root {
        return Err(invalid(label));
    }
    Ok(())
}

fn map_control_error(error: ControlPageError) -> FormalReadError {
    unavailable(&format!("control budget refused: {error:?}"))
}

fn map_binding_error(error: GovernedRuleBindingError) -> FormalReadError {
    match error {
        GovernedRuleBindingError::Control(control) => map_control_error(control),
        GovernedRuleBindingError::Read(detail) => unavailable(&detail),
        other => invalid(&format!("governed rule binding rejected: {other:?}")),
    }
}

// A separately retained rule_interval is a consistency witness, never a
// trust anchor. Compare its public facts even at steps without a publication.
// Finality is verified from the fresh strict input inventory, not copied
// from the ordinary projection (which does not collect finality details).
fn compare_step<C: FnMut() -> bool>(
    step: &Step,
    retained: &Step,
    ctx: &mut ControlPageContext<'_, C>,
) -> Read<()> {
    // Charge the verified side before comparing strings. A retained string
    // of a different length cannot extend that scan. Candidate inspection
    // accepts at most one publication per position.
    let mut charge = |fields: &[&str]| {
        let bytes = fields.iter().try_fold(0u64, |n, s| {
            n.checked_add(s.len() as u64)
                .ok_or_else(|| unavailable("retained history size"))
        })?;
        ctx.charge_work(16, bytes).map_err(map_control_error)
    };
    charge(&[
        &step.record_id,
        &step.after_state_root,
        &step.rules_root,
        &step.wasm_root,
        &step.manifest_hash,
    ])?;
    if step.position != retained.position
        || step.record_id != retained.record_id
        || step.record_kind != retained.record_kind
        || step.record_schema_version != retained.record_schema_version
        || step.after_state_root != retained.after_state_root
        || step.rules_root != retained.rules_root
        || step.wasm_root != retained.wasm_root
        || step.manifest_hash != retained.manifest_hash
    {
        return Err(invalid("retained rule step mismatch"));
    }
    if let Some(facts) = &step.publications {
        charge(&[&facts.from_record, &facts.to_record])?;
        if facts.changes.len() > 1 {
            return Err(invalid(
                "multiple governed manifest publications in single execution step unsupported",
            ));
        }
        if let Some(change) = facts.changes.first() {
            charge(&[
                &change.base_hash,
                &change.proposal_base_hash,
                &change.proposal_hash,
                &change.applied_hash,
            ])?;
        }
    }
    if step.publications != retained.publications {
        return Err(invalid("retained rule publications mismatch"));
    }
    Ok(())
}

pub(crate) fn read_candidate_rule_series<C: FnMut() -> bool>(
    validated: &ValidatedFormalLiveConfigV1,
    retained: &[Step],
    query: ActiveRuleBindingQuery<'_>,
    deadline: Instant,
    cancelled: impl Fn() -> bool,
    ctx: &mut ControlPageContext<'_, C>,
) -> Read<CandidateRuleSeriesReport> {
    check_read(deadline, &cancelled)?;
    let reader =
        formal_live_runtime::business_reader_for(validated).map_err(FormalReadError::Internal)?;
    let resolver = resolver_from_validated(validated, reader).map_err(FormalReadError::Internal)?;
    resolver.inspect_candidate_rule_series(retained, query, deadline, cancelled, ctx)
}

pub(crate) fn read_active_rule_binding<C: FnMut() -> bool>(
    validated: &ValidatedFormalLiveConfigV1,
    query: ActiveRuleBindingQuery<'_>,
    deadline: Instant,
    cancelled: impl Fn() -> bool,
    ctx: &mut ControlPageContext<'_, C>,
) -> Read<ActiveRuleBinding> {
    check_read(deadline, &cancelled)?;
    let reader =
        formal_live_runtime::business_reader_for(validated).map_err(FormalReadError::Internal)?;
    let resolver = resolver_from_validated(validated, reader).map_err(FormalReadError::Internal)?;
    resolver.resolve_active_rule_binding(query, deadline, cancelled, ctx)
}

impl NativeHistoryResolver {
    fn check_binding_query_preamble<C: FnMut() -> bool>(
        &self,
        query: &ActiveRuleBindingQuery<'_>,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
        ctx: &ControlPageContext<'_, C>,
    ) -> Read<()> {
        check_read(deadline, cancelled)?;
        if !query.input_query.memory.same_pool(ctx.memory_budget()) {
            return Err(unavailable("control memory budget pool mismatch"));
        }
        let origin_def = self.external_origin.authority().definition();
        let active_def = self.active.definition();
        if origin_def.profile_version != 2
            || active_def.profile_version != 2
            || origin_def.world != active_def.world
            || origin_def.profile != active_def.profile
        {
            return Err(invalid("authority profile or world lineage mismatch"));
        }
        if query.publications.len() > query.activation_limits.max_transitions {
            return Err(unavailable("publication activation transition limit"));
        }
        Ok(())
    }

    /// Fail-closed capability-minting entry point on `controlled_single_authority`
    /// profile 2: enforces `doc/world-runtime/module/module-lifecycle.md#activation-carrier-compatibility`
    /// so existing profile-2 record schemas (`1/3/4/5/6`) never mint an
    /// executable [`ActiveRuleBinding`] or [`VerifiedActiveRulePlan`] from
    /// uncommitted caller `core_bytes` or formal archive positions.
    pub(in super::super) fn resolve_active_rule_binding<C: FnMut() -> bool>(
        &self,
        query: ActiveRuleBindingQuery<'_>,
        deadline: Instant,
        cancelled: impl Fn() -> bool,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Read<ActiveRuleBinding> {
        self.check_binding_query_preamble(&query, deadline, &cancelled, ctx)?;
        let series = self.rule_series(
            query.target,
            query.history_limits,
            (query.inventory.receipts, Some(query.inventory.submissions)),
            query.input_query,
            deadline,
            &cancelled,
        )?;
        ensure_profile2_activation_carrier_supported(&series.interval)?;
        unreachable!(
            "profile 2 activation carrier gate fails closed until a protocol-committed carrier version exists"
        )
    }

    /// Compare a prior rule_interval's public steps to a fresh strict replay.
    /// Candidate-only strict archive series cross-check joining `rule_series`
    /// (`WithFinality` submission inventory + original certificate bytes),
    /// `after_state_root` + `ReleaseSecurityPolicy` + pre-publication authority
    /// & artifact continuity, and candidate transition/plan verification without
    /// minting [`ActiveRuleBinding`] or equating `step.position` to canonical height.
    pub(in super::super) fn inspect_candidate_rule_series<C: FnMut() -> bool>(
        &self,
        retained: &[Step],
        query: ActiveRuleBindingQuery<'_>,
        deadline: Instant,
        cancelled: impl Fn() -> bool,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Read<CandidateRuleSeriesReport> {
        self.check_binding_query_preamble(&query, deadline, &cancelled, ctx)?;
        let origin_def = self.external_origin.authority().definition();

        let series = self.rule_series(
            query.target,
            query.history_limits,
            (query.inventory.receipts, Some(query.inventory.submissions)),
            query.input_query,
            deadline,
            &cancelled,
        )?;
        let series_inputs = series.inputs;
        let interval = series.interval;
        check_existing_profile2_series_schemas(&interval)?;
        if interval.steps.len() != retained.len() {
            return Err(invalid("retained rule interval length mismatch"));
        }
        if series_inputs.len() != query.publications.len() {
            return Err(invalid(
                "activation material count differs from verified publications",
            ));
        }
        let first_step = interval
            .steps
            .first()
            .ok_or_else(|| invalid("empty rule interval"))?;
        let last_step = interval
            .steps
            .last()
            .ok_or_else(|| invalid("empty rule interval"))?;
        if first_step.position != interval.origin.head_record.position
            || last_step.position != interval.target.head_record.position
            || last_step.position != query.target.position
            || last_step.record_id != query.target.record_id
        {
            return Err(invalid("rule interval endpoint mismatch"));
        }

        let scope = GovernedRuleScope {
            world_id: &origin_def.world.world_id,
            branch_id: &origin_def.world.chain_id,
            profile_id: &origin_def.profile,
        };
        let origin_manifest = decode_hex32(&first_step.manifest_hash, "origin step manifest_hash")?;
        let last_manifest = decode_hex32(&last_step.manifest_hash, "target step manifest_hash")?;

        let max_snapshot_bytes = query.history_limits.per_step.snapshot_bytes;
        let count = query.publications.len();
        let table_bytes = count
            .checked_mul(size_of::<CandidatePublicationInput<'_>>())
            .ok_or_else(|| unavailable("transition table byte overflow"))?;
        ctx.qualify_owned_control_allocations()
            .map_err(map_control_error)?;
        let _table_reservation = ctx
            .memory_budget()
            .reserve(table_bytes, MemoryClass::Ordinary)
            .map_err(|e| map_control_error(ControlPageError::from(e)))?;
        let mut candidate_pubs = Vec::new();
        candidate_pubs
            .try_reserve_exact(count)
            .map_err(|_| unavailable("transition table allocation"))?;

        let mut expected_prev_manifest = origin_manifest;
        let mut cursor = 0usize;
        for (step_idx, step) in interval.steps.iter().enumerate() {
            check_read(deadline, &cancelled)?;
            compare_step(step, &retained[step_idx], ctx)?;
            if step_idx == 0 {
                continue;
            }
            ctx.charge_work(16, 256).map_err(map_control_error)?;
            let step_manifest = decode_hex32(&step.manifest_hash, "step manifest_hash")?;
            let facts = step
                .publications
                .as_ref()
                .ok_or_else(|| invalid("missing series step publications"))?;
            if facts.changes.is_empty() {
                if step_manifest != expected_prev_manifest {
                    return Err(invalid("unpublished manifest drift in rule series"));
                }
                continue;
            }
            let prev_step = &interval.steps[step_idx - 1];
            let matched = series_inputs
                .get(cursor)
                .ok_or_else(|| invalid("missing matched series certificate"))?;
            let material = query
                .publications
                .get(cursor)
                .ok_or_else(|| invalid("missing publication activation material"))?;
            if matched.position != step.position {
                return Err(invalid("series input position mismatch"));
            }
            check_world_matches_archive_step(
                material.predecessor,
                &prev_step.after_state_root,
                &self.release,
                max_snapshot_bytes,
                ctx,
                "transition before world state root or release policy differs from archive predecessor",
            )?;
            check_world_manifest(
                material.predecessor,
                &expected_prev_manifest,
                ctx,
                "transition before world manifest continuity mismatch",
            )?;
            if material.before.release_security_policy() != &self.release
                || !material
                    .before
                    .matches_pre_publication_authority_and_artifacts(material.predecessor, ctx)
                    .map_err(map_control_error)?
            {
                return Err(invalid(
                    "transition pre-publication world drifts from archive predecessor governance authority",
                ));
            }
            check_world_manifest(
                material.before,
                &expected_prev_manifest,
                ctx,
                "transition before world manifest continuity mismatch",
            )?;
            check_world_matches_archive_step(
                material.after,
                &step.after_state_root,
                &self.release,
                max_snapshot_bytes,
                ctx,
                "transition after world state root or release policy differs from archive step",
            )?;
            check_world_manifest(
                material.after,
                &step_manifest,
                ctx,
                "step final manifest differs from archive checkpoint",
            )?;
            expected_prev_manifest = step_manifest;
            candidate_pubs.push(CandidatePublicationInput {
                core_bytes: material.core_bytes,
                activation_id: material.activation_id,
                before: material.before,
                governance_receipt: &matched.certificate,
                after: material.after,
                plan_bytes: material.plan_bytes,
            });
            cursor += 1;
        }
        if cursor != count || expected_prev_manifest != last_manifest {
            return Err(invalid(
                "incomplete publication consumption across rule series",
            ));
        }
        check_world_matches_archive_step(
            query.target_world,
            &last_step.after_state_root,
            &self.release,
            max_snapshot_bytes,
            ctx,
            "target world state root or release policy differs from archive target",
        )?;
        check_world_manifest(
            query.target_world,
            &last_manifest,
            ctx,
            "target world manifest differs from archive target",
        )?;

        let publication_report = query
            .target_world
            .inspect_candidate_rule_publications(
                scope,
                origin_manifest,
                &candidate_pubs,
                query.activation_limits,
                query.compile,
                ctx,
            )
            .map_err(map_binding_error)?;
        check_read(deadline, &cancelled)?;
        Ok(CandidateRuleSeriesReport {
            origin: interval.origin,
            target: interval.target,
            world_id: origin_def.world.world_id.clone(),
            chain_id: origin_def.world.chain_id.clone(),
            profile_id: origin_def.profile.clone(),
            origin_manifest_hash: origin_manifest,
            target_manifest_hash: last_manifest,
            publications_verified: count,
            publication_report,
        })
    }
}
