//! Bounded, read-only consistency checks for activation evidence.
//!
//! All inputs are candidates. This module does not authenticate the World,
//! manifest carrier, publication sequence, release policy, or detached proof.
//! No candidate can grant authority or select an execution path.
use super::{World, effect_event_stage::StageError, governance::FinalityAdmission};
use crate::{GovernanceEvent, GovernanceFinalityCertificate, ProposalStatus};
#[cfg(test)]
use oasis7_wasm_abi::ModuleRegistry;
use oasis7_wasm_abi::{
    ModuleArtifactIdentity,
    rule_plan::{
        ExecutionVersionSpecV1, RuleHashV1, RulePlanV1, RuleWireBoundsV1,
        resolve_execution_version_spec_v1, rule_plan_encoding_matches_v1, rule_plan_hash_v1,
    },
};
#[cfg(all(test, feature = "test_tier_full"))]
use oasis7_wasm_abi::{encode_canonical_cbor, rule_plan::encode_rule_plan_v1};
use oasis7_world_state::{
    control_page_cbor::ControlPageContext,
    util::{JsonHashWorkErrorV1, hash_json_with_work_v1},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[path = "activation_core.rs"]
pub(super) mod core;
use self::core::{Core, Hash32, Reference, Scope, domain_hash, id};

#[path = "activation_governance.rs"]
mod governance;
pub(in crate::world) use governance::ensure_no_governed_plan_carrier;
#[path = "activation_material.rs"]
mod material;
#[path = "activation_plan_decode.rs"]
mod plan_decode;
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "activation_evidence_tests.rs"]
mod tests;

type Result<T> = std::result::Result<T, StageError>;
use StageError::Invalid;

#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub core_bytes: usize,
    pub receipt_bytes: usize,
    pub total_manifest_bytes: u64,
    /// Sum of all reads in both historical Worlds.
    pub total_wasm_bytes: usize,
    pub plan: RuleWireBoundsV1,
}

// Governed versions resolve their unique carrier rule from the closed
// ExecutionVersionSpecV1 registry; test fixtures may supply an explicit reader.
#[derive(Clone, Copy)]
pub(super) struct PlanReader {
    execution_version: &'static str,
    field: &'static str,
}

impl PlanReader {
    pub(super) fn from_spec(spec: &'static ExecutionVersionSpecV1) -> Option<Self> {
        use oasis7_wasm_abi::rule_plan::{
            RULE_PLAN_PHASE_MULTI_STAGE_V2, RULE_PLAN_PHASE_PRE_FIFO_V1, RulePlanCarrierKindV1,
        };
        match spec.carrier {
            RulePlanCarrierKindV1::ContentAddressedRefV1
                if spec.phase == RULE_PLAN_PHASE_PRE_FIFO_V1
                    || spec.phase == RULE_PLAN_PHASE_MULTI_STAGE_V2 =>
            {
                Some(Self {
                    execution_version: spec.version_id,
                    field: spec.manifest_field,
                })
            }
            _ => None,
        }
    }

    // Both manifests have already passed metered hashing. Inspect a single
    // top-level entry without cloning, serializing or walking nested values.
    fn reference<C: FnMut() -> bool>(
        &self,
        manifest: &crate::Manifest,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Reference> {
        let object = manifest
            .content
            .as_object()
            .ok_or(Invalid("missing plan reference"))?;
        let mut found = None;
        for (name, value) in object {
            ctx.charge_work(1, self.field.len() as u64)?;
            if name == self.field {
                found = Some(value);
                break;
            }
        }
        // The typed JSON object has unique keys. A reference contains only
        // the commitment, never a locator, alternate body or activation ID.
        ctx.charge_work(16, 512)?;
        let entry = found
            .ok_or(Invalid("missing plan reference"))?
            .as_object()
            .filter(|v| v.len() == 2)
            .ok_or(Invalid("plan reference shape"))?;
        let digest = entry
            .get("digest")
            .and_then(|v| v.as_str())
            .ok_or(Invalid("plan reference digest"))?;
        // The signed JSON commitment uses a decimal U64 string. Bound the
        // scan before parsing and exclude signs, zero and leading zeroes.
        // The CBOR reference in the activation core remains an integer.
        let byte_length = entry
            .get("byte_length")
            .and_then(|v| v.as_str())
            .filter(|s| s.len() <= 20 && matches!(s.as_bytes(), [b'1'..=b'9', ..]))
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or(Invalid("plan reference length"))?;
        Ok(Reference {
            digest: Hash32::hex(digest)?,
            byte_length,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Evidence<'a> {
    pub scope: &'a Scope,
    pub core_bytes: &'a [u8],
    pub activation_id: RuleHashV1,
    /// World immediately before application, after proposal approval.
    pub before: &'a World,
    pub governance_receipt: &'a [u8],
    /// Immediate post-application World retaining publication events.
    pub after: &'a World,
    pub plan: Option<&'a [u8]>,
}

/// A partial result for subsequent historical comparison. The host must
/// prove the exact core, receipt origin, version-specific plan commitment,
/// authorized artifact set, publication and finality at the same cut.
#[derive(Debug)]
pub(super) struct Candidate {
    pub core: oasis7_proto::memory_budget::ReservedValue<Core>,
    pub activation_id: RuleHashV1,
    #[allow(dead_code)] // keep(dead_code): retained for governance activation audit & unit tests
    pub approved_hash: RuleHashV1,
    pub plan: oasis7_proto::memory_budget::ReservedValue<RulePlanV1>,
    pub plan_hash: RuleHashV1,
}

#[derive(Debug)]
pub(super) struct GovernedCandidate {
    pub spec: &'static ExecutionVersionSpecV1,
    pub candidate: Candidate,
}

pub(in crate::world) const EXECUTION_VERSION_NATIVE_V0: &str = "v0";

#[derive(Debug)]
pub(in crate::world) enum GovernedTransition {
    NativeV0 {
        core: oasis7_proto::memory_budget::ReservedValue<Core>,
        activation_id: RuleHashV1,
        // keep(dead_code): retained approved manifest digest for governed NativeV0 rollback evidence
        #[allow(dead_code)]
        approved_hash: RuleHashV1,
    },
    RulePlan(GovernedCandidate),
}

impl GovernedTransition {
    pub(in crate::world) fn version_id(&self) -> &'static str {
        match self {
            Self::NativeV0 { .. } => EXECUTION_VERSION_NATIVE_V0,
            Self::RulePlan(g) => g.spec.version_id,
        }
    }

    pub(in crate::world) fn core(&self) -> &Core {
        match self {
            Self::NativeV0 { core, .. } => core,
            Self::RulePlan(g) => &g.candidate.core,
        }
    }

    pub(in crate::world) fn activation_id(&self) -> RuleHashV1 {
        match self {
            Self::NativeV0 { activation_id, .. } => *activation_id,
            Self::RulePlan(g) => g.candidate.activation_id,
        }
    }
}

fn is_known_governed_or_native_version(version: &str) -> bool {
    version == EXECUTION_VERSION_NATIVE_V0 || resolve_execution_version_spec_v1(version).is_some()
}

fn paid_domain_hash<C: FnMut() -> bool>(
    domain: &[u8],
    payload: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<RuleHashV1> {
    let mut hasher = Sha256::new();
    ctx.charge_work(1, domain.len() as u64 + 1)?;
    hasher.update(domain);
    hasher.update([0]);
    for chunk in payload.chunks(8192) {
        ctx.charge_work(1, chunk.len() as u64)?;
        hasher.update(chunk);
    }
    Ok(hasher.finalize().into())
}

pub(in crate::world) fn inspect_governed_transition<C: FnMut() -> bool>(
    input: Evidence<'_>,
    limits: &mut Limits,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<GovernedTransition> {
    ctx.contribute(|ctx| {
        let core = core::decode(input.core_bytes, limits.core_bytes, ctx)?;
        if core.scope != *input.scope
            || paid_domain_hash(b"oasis7/version-activation/v1", input.core_bytes, ctx)?
                != input.activation_id
        {
            return Err(Invalid("activation scope or digest mismatch"));
        }
        if !is_known_governed_or_native_version(&core.from_execution_version) {
            return Err(Invalid("unsupported prior execution version"));
        }
        if core.from_execution_version == EXECUTION_VERSION_NATIVE_V0 {
            ensure_no_governed_plan_carrier(input.before.manifest(), ctx)?;
        }
        if core.to_execution_version == EXECUTION_VERSION_NATIVE_V0 {
            if input.plan.is_some()
                || !core.artifact_identities.is_empty()
                || !core.migrations.is_empty()
            {
                return Err(Invalid(
                    "native execution version forbids rule plan material",
                ));
            }
            ctx.charge_work(1, 8)?;
            if input.before.release_security_policy() != input.after.release_security_policy() {
                return Err(Invalid("release policy changed during publication"));
            }
            let (approved_hash, _) = governance::check_without_plan(&core, &input, limits, ctx)?;
            return Ok(GovernedTransition::NativeV0 {
                core,
                activation_id: input.activation_id,
                approved_hash,
            });
        }
        let spec = resolve_execution_version_spec_v1(&core.to_execution_version)
            .ok_or(Invalid("unsupported plan reader"))?;
        let reader = PlanReader::from_spec(spec).ok_or(Invalid("unsupported plan reader"))?;
        let body = input.plan.ok_or(Invalid("no version-specific rule plan"))?;
        if !id(reader.field)
            || reader.field == "module_changes"
            || reader.execution_version != core.to_execution_version
        {
            return Err(Invalid("unsupported plan reader"));
        }
        let (approved_hash, commitment, module_changes) =
            governance::check(&core, &input, &reader, limits, ctx)?;
        commitment.check(body, limits.plan.max_bytes, ctx)?;
        let (plan, plan_hash) = material::check(&core, &input, body, &module_changes, limits, ctx)?;
        Ok(GovernedTransition::RulePlan(GovernedCandidate {
            spec,
            candidate: Candidate {
                core,
                activation_id: input.activation_id,
                approved_hash,
                plan,
                plan_hash,
            },
        }))
    })
}

// keep(dead_code): standalone VersionActivationV1 single-plan consistency inspector for direct verification
#[allow(dead_code)]
pub(super) fn inspect_governed<C: FnMut() -> bool>(
    input: Evidence<'_>,
    limits: Limits,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<GovernedCandidate> {
    inspect_with_resolver(input, limits, ctx, |version| {
        let spec = resolve_execution_version_spec_v1(version)?;
        Some((spec, PlanReader::from_spec(spec)?))
    })
    .map(|(spec, candidate)| GovernedCandidate { spec, candidate })
}

#[allow(dead_code)] // keep(dead_code): single-reader activation evidence entrypoint used by unit tests
pub(super) fn inspect<C: FnMut() -> bool>(
    reader: &'static PlanReader,
    input: Evidence<'_>,
    limits: Limits,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Candidate> {
    inspect_with_resolver(input, limits, ctx, |version| {
        (version == reader.execution_version).then_some(((), *reader))
    })
    .map(|(_, candidate)| candidate)
}

fn inspect_with_resolver<T, C: FnMut() -> bool>(
    input: Evidence<'_>,
    mut limits: Limits,
    ctx: &mut ControlPageContext<'_, C>,
    resolve: impl FnOnce(&str) -> Option<(T, PlanReader)>,
) -> Result<(T, Candidate)> {
    ctx.contribute(|ctx| {
        let body = input.plan.ok_or(Invalid("no version-specific rule plan"))?;
        let core = core::decode(input.core_bytes, limits.core_bytes, ctx)?;
        if core.scope != *input.scope
            || domain_hash(b"oasis7/version-activation/v1", input.core_bytes) != input.activation_id
        {
            return Err(Invalid("activation scope or digest mismatch"));
        }
        let (tag, reader) =
            resolve(&core.to_execution_version).ok_or(Invalid("unsupported plan reader"))?;
        if !id(reader.field)
            || reader.field == "module_changes"
            || reader.execution_version != core.to_execution_version
        {
            return Err(Invalid("unsupported plan reader"));
        }
        let (approved_hash, commitment, module_changes) =
            governance::check(&core, &input, &reader, &mut limits, ctx)?;
        commitment.check(body, limits.plan.max_bytes, ctx)?;
        let (plan, plan_hash) =
            material::check(&core, &input, body, &module_changes, &mut limits, ctx)?;
        Ok((
            tag,
            Candidate {
                core,
                activation_id: input.activation_id,
                approved_hash,
                plan,
                plan_hash,
            },
        ))
    })
}

// Charge the original JSON serialization and bound cumulative manifest
// material before projecting module_changes or decoding module identity.
fn manifest_hash<T: Serialize, C: FnMut() -> bool>(
    manifest: &T,
    remaining: &mut u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<RuleHashV1> {
    // The streaming hasher returns a 64-byte hex String. Hold its charge
    // through conversion to the fixed-width digest, including error exits.
    let _digest_fee = ctx.memory_budget().reserve_ordinary(64)?;
    let digest = hash_json_with_work_v1(manifest, &mut |visits, bytes| {
        ctx.charge_work(visits, bytes)?;
        *remaining = remaining
            .checked_sub(bytes)
            .ok_or(Invalid("manifest hash budget"))?;
        Ok(())
    })
    .map_err(|error| match error {
        JsonHashWorkErrorV1::Work(error) => error,
        JsonHashWorkErrorV1::Codec(_) => Invalid("manifest hash encoding"),
    })?;
    Ok(Hash32::hex(&digest)?.0)
}

// Reuse the same bounded BTree path and comparison accounting as historical
// certificate verification. Admission failures retain their original cause.
fn lookup<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    entries: usize,
    key_bytes: usize,
) -> Result<()> {
    let mut work = FinalityAdmission::paid(ctx)?;
    let result = work.lookup(entries, key_bytes);
    work.finish(result)
}
