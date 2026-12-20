//! Authoritative L3 bridge from strict `formal_live_rule_series` archive replay
//! into `World::resolve_active_rule_binding` (#9415, #9171).
//!
//! Binds the authenticated authority `(world_id, chain_id, profile)` scope,
//! origin/target checkpoints, per-step `record_id` digests, cryptographic
//! `after_state_root` + `ReleaseSecurityPolicy` commitments on every historical
//! and target `World`, manifest hashes, and verified original
//! `GovernanceFinalityCertificate` bytes directly from
//! `NativeHistoryResolver::rule_series` (strict submission-inventory mode)
//! before minting [`ActiveRuleBinding`] (`NativeV0` or [`VerifiedActiveRulePlan`]).
//! No guest execution or production cutover is performed here.

use super::*;
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_runtime::{
    ActiveRuleBinding, GovernedActivationInput, GovernedActivationLimits, GovernedAnchorOrigin,
    GovernedCompileContracts, GovernedRuleBindingError, GovernedRuleCut,
    GovernedRuleResolutionRequest, GovernedRuleScope, ReleaseSecurityPolicy,
};
use oasis7_wasm_abi::rule_plan::RuleHashV1;
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use sha2::{Digest, Sha256};
use std::mem::size_of;

pub(crate) struct StepActivationMaterial<'a> {
    pub core_bytes: &'a [u8],
    pub activation_id: RuleHashV1,
    /// Committed World at the archive predecessor step (`prev_step.after_state_root`).
    pub predecessor: &'a World,
    /// In-step World immediately prior to `apply_proposal_with_finality` (`before.state.time == after.state.time`).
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
    /// Ordered 1-to-1 with single-publication governed activation steps across `series.inputs`.
    pub publications: &'a [StepActivationMaterial<'a>],
    pub target_world: &'a World,
    pub activation_limits: GovernedActivationLimits,
    pub compile: Option<GovernedCompileContracts<'a>>,
}

/// Deterministically derive the `(activation_id, metering_schedule_hash)` of the
/// authenticated `FormalRecordKindV1::InitialActivation` genesis `"v0"` anchor
/// so zero unpinned caller-supplied origin identifiers exist.
pub(crate) fn derive_genesis_native_v0_origin(
    scope: GovernedRuleScope<'_>,
    origin_block: RuleHashV1,
    origin_manifest: RuleHashV1,
) -> (RuleHashV1, RuleHashV1) {
    let derive = |domain: &[u8]| -> RuleHashV1 {
        let mut h = Sha256::new();
        h.update(domain);
        h.update([0]);
        for field in [scope.world_id, scope.branch_id, scope.profile_id] {
            h.update((field.len() as u64).to_be_bytes());
            h.update(field.as_bytes());
        }
        h.update(origin_block);
        h.update(origin_manifest);
        h.finalize().into()
    };
    (
        derive(b"oasis7/formal-origin-native-v0/activation/v1"),
        derive(b"oasis7/formal-origin-native-v0/metering/v1"),
    )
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
/// step's `after_state_root` (BLAKE3 over canonical `Snapshot` CBOR committing
/// `chain_resource_manifest`, `module_registry`, `module_admission_freezes`,
/// `module_instances`, `node_identity_bindings`, `governance_finality_*`, and
/// `manifest`) AND the resolver's `ReleaseSecurityPolicy`.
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
        let series_inputs = series.inputs;
        let interval = series.interval;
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
        let (activation_id, metering_schedule_hash) =
            derive_genesis_native_v0_origin(scope, origin_block, origin_manifest);
        let origin = GovernedAnchorOrigin::GenesisNativeV0 {
            activation_id,
            governing_manifest_hash: origin_manifest,
            metering_schedule_hash,
        };

        let max_snapshot_bytes = query.history_limits.per_step.snapshot_bytes;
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
        for (step_idx, step) in interval.steps.iter().enumerate().skip(1) {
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
            if facts.changes.len() != 1 {
                return Err(invalid(
                    "multiple governed manifest publications in single execution step unsupported",
                ));
            }
            let prev_step = &interval.steps[step_idx - 1];
            let step_block = decode_hex32(&step.record_id, "step record_id")?;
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
                || material.before.chain_resource_manifest()
                    != material.predecessor.chain_resource_manifest()
                || material.before.governance_execution_policy()
                    != material.predecessor.governance_execution_policy()
                || material.before.governance_finality_signer_registry()
                    != material.predecessor.governance_finality_signer_registry()
                || material.before.governance_finality_epoch_snapshots()
                    != material.predecessor.governance_finality_epoch_snapshots()
                || material.before.proposals() != material.predecessor.proposals()
                || material.before.module_registry() != material.predecessor.module_registry()
                || material.before.state().module_admission_freezes
                    != material.predecessor.state().module_admission_freezes
                || material.before.state().node_identity_bindings
                    != material.predecessor.state().node_identity_bindings
                || material.before.state().time < material.predecessor.state().time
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
        drop(interval);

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
