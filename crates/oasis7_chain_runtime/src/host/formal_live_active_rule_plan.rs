//! Authoritative L3 bridge from strict `formal_live_rule_series` archive replay
//! into `World::resolve_active_rule_binding` (#9415, #9171).
//!
//! Binds the authenticated authority `(world_id, chain_id, profile)` scope,
//! origin/target checkpoints, per-step `record_id` digests, manifest hashes,
//! and verified original `GovernanceFinalityCertificate` bytes directly from
//! `NativeHistoryResolver::rule_series` (strict submission-inventory mode)
//! before minting [`ActiveRuleBinding`] (`NativeV0` or [`VerifiedActiveRulePlan`]).
//! No guest execution or production cutover is performed here.

use super::*;
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_runtime::{
    ActiveRuleBinding, GovernedActivationInput, GovernedActivationLimits, GovernedAnchorOrigin,
    GovernedCompileContracts, GovernedRuleBindingError, GovernedRuleCut,
    GovernedRuleResolutionRequest, GovernedRuleScope,
};
use oasis7_wasm_abi::rule_plan::RuleHashV1;
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::mem::size_of;

pub(crate) struct StepActivationMaterial<'a> {
    pub core_bytes: &'a [u8],
    pub activation_id: RuleHashV1,
    pub before: &'a World,
    pub after: &'a World,
    pub plan_bytes: Option<&'a [u8]>,
}

pub(crate) enum OriginActivationMaterial<'a> {
    GenesisNativeV0 {
        activation_id: RuleHashV1,
        metering_schedule_hash: RuleHashV1,
    },
    GovernedActivation {
        core_bytes: &'a [u8],
        activation_id: RuleHashV1,
        before: &'a World,
        governance_receipt: &'a [u8],
        after: &'a World,
        plan_bytes: Option<&'a [u8]>,
    },
}

pub(crate) struct ActiveRuleBindingQuery<'a> {
    pub target: &'a FormalReadAnchorRefV1,
    pub history_limits: Limits,
    pub inventory: series::Inventory<'a>,
    pub input_query: original_input::Query<'a>,
    pub origin: OriginActivationMaterial<'a>,
    /// Ordered 1-to-1 with flattened manifest publications across `series.inputs`.
    pub publications: &'a [StepActivationMaterial<'a>],
    pub target_world: &'a World,
    pub activation_limits: GovernedActivationLimits,
    pub compile: Option<GovernedCompileContracts<'a>>,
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
    pub(in super::super) fn resolve_active_rule_binding<C: FnMut() -> bool>(
        &self,
        query: ActiveRuleBindingQuery<'_>,
        deadline: Instant,
        cancelled: impl Fn() -> bool,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Read<ActiveRuleBinding> {
        check_read(deadline, &cancelled)?;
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

        // Strict replay checks every step's proof, Rules/Wasm/Input roles,
        // complete module WithFinality submission inventory, and applied certificates.
        let series = self.rule_series(
            query.target,
            query.history_limits,
            (query.inventory.receipts, Some(query.inventory.submissions)),
            query.input_query,
            deadline,
            &cancelled,
        )?;
        if series.inputs.len() != query.publications.len() {
            return Err(invalid(
                "activation material count differs from verified publications",
            ));
        }
        let first_step = series
            .interval
            .steps
            .first()
            .ok_or_else(|| invalid("empty rule interval"))?;
        let last_step = series
            .interval
            .steps
            .last()
            .ok_or_else(|| invalid("empty rule interval"))?;
        if first_step.position != series.interval.origin.head_record.position
            || last_step.position != series.interval.target.head_record.position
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
        let origin_block = decode_hex32(&first_step.record_id, "origin record_id")?;
        let target_block = decode_hex32(&last_step.record_id, "target record_id")?;
        let origin_manifest = decode_hex32(&first_step.manifest_hash, "origin step manifest_hash")?;
        let last_manifest = decode_hex32(&last_step.manifest_hash, "target step manifest_hash")?;

        let anchor = GovernedRuleCut {
            scope,
            height: first_step.position,
            block_hash: origin_block,
        };
        let target_cut = GovernedRuleCut {
            scope,
            height: last_step.position,
            block_hash: target_block,
        };

        let origin = match query.origin {
            OriginActivationMaterial::GenesisNativeV0 {
                activation_id,
                metering_schedule_hash,
            } => GovernedAnchorOrigin::GenesisNativeV0 {
                activation_id,
                governing_manifest_hash: origin_manifest,
                metering_schedule_hash,
            },
            OriginActivationMaterial::GovernedActivation {
                core_bytes,
                activation_id,
                before,
                governance_receipt,
                after,
                plan_bytes,
            } => {
                check_world_manifest(
                    after,
                    &origin_manifest,
                    ctx,
                    "origin world manifest differs from archive origin",
                )?;
                GovernedAnchorOrigin::GovernedActivation(GovernedActivationInput {
                    inclusion_height: anchor.height,
                    inclusion_block_hash: anchor.block_hash,
                    core_bytes,
                    activation_id,
                    before,
                    governance_receipt,
                    after,
                    plan_bytes,
                })
            }
        };

        let count = query.publications.len();
        let table_bytes = count
            .checked_mul(size_of::<GovernedActivationInput<'_>>())
            .ok_or_else(|| unavailable("transition table byte overflow"))?;
        ctx.qualify_owned_control_allocations()
            .map_err(map_control_error)?;
        let _table_reservation = ctx
            .memory_budget()
            .reserve(table_bytes, MemoryClass::Ordinary)
            .map_err(|e| map_control_error(ControlPageError::from(e)))?;
        let mut transitions = Vec::new();
        transitions
            .try_reserve_exact(count)
            .map_err(|_| unavailable("transition table allocation"))?;

        let mut expected_prev_manifest = origin_manifest;
        let mut cursor = 0usize;
        let mut pending_prev_world: Option<&World> = None;
        for step in series.interval.steps.iter().skip(1) {
            check_read(deadline, &cancelled)?;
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
            let step_block = decode_hex32(&step.record_id, "step record_id")?;
            let changes_len = facts.changes.len();
            for (change_idx, _change) in facts.changes.iter().enumerate() {
                let matched = series
                    .inputs
                    .get(cursor)
                    .ok_or_else(|| invalid("missing matched series certificate"))?;
                let material = query
                    .publications
                    .get(cursor)
                    .ok_or_else(|| invalid("missing publication activation material"))?;
                if matched.position != step.position {
                    return Err(invalid("series input position mismatch"));
                }
                if let Some(prev_after) = pending_prev_world {
                    // Multi-publication step: verify consecutive World snapshots link cleanly.
                    let prev_digest = prev_after
                        .paid_manifest_hash32(ctx)
                        .map_err(map_binding_error)?;
                    check_world_manifest(
                        material.before,
                        &prev_digest,
                        ctx,
                        "intra-step transition before world manifest continuity mismatch",
                    )?;
                } else {
                    check_world_manifest(
                        material.before,
                        &expected_prev_manifest,
                        ctx,
                        "transition before world manifest continuity mismatch",
                    )?;
                }
                if change_idx + 1 == changes_len {
                    check_world_manifest(
                        material.after,
                        &step_manifest,
                        ctx,
                        "step final manifest differs from archive checkpoint",
                    )?;
                    expected_prev_manifest = step_manifest;
                    pending_prev_world = None;
                } else {
                    pending_prev_world = Some(material.after);
                }
                transitions.push(GovernedActivationInput {
                    inclusion_height: step.position,
                    inclusion_block_hash: step_block,
                    core_bytes: material.core_bytes,
                    activation_id: material.activation_id,
                    before: material.before,
                    governance_receipt: &matched.certificate,
                    after: material.after,
                    plan_bytes: material.plan_bytes,
                });
                cursor += 1;
            }
        }
        if cursor != count || expected_prev_manifest != last_manifest {
            return Err(invalid(
                "incomplete publication consumption across rule series",
            ));
        }
        check_world_manifest(
            query.target_world,
            &last_manifest,
            ctx,
            "target world manifest differs from archive target",
        )?;

        let binding = query
            .target_world
            .resolve_active_rule_binding(
                GovernedRuleResolutionRequest {
                    anchor,
                    origin,
                    target: target_cut,
                    covered_through: target_cut,
                    transitions: &transitions,
                    limits: query.activation_limits,
                    compile: query.compile,
                },
                ctx,
            )
            .map_err(map_binding_error)?;
        check_read(deadline, &cancelled)?;
        Ok(binding)
    }
}
