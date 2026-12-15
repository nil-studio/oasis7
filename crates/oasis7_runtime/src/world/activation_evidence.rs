//! Bounded, read-only consistency checks for activation evidence.
//!
//! All inputs are candidates. This module does not authenticate the World,
//! manifest carrier, publication sequence, release policy, or detached proof.
//! No candidate can grant authority or select an execution path.
use super::{World, effect_event_stage::StageError, governance::FinalityAdmission};
use crate::{GovernanceEvent, GovernanceFinalityCertificate, ProposalStatus};
use oasis7_wasm_abi::{
    ModuleArtifactIdentity, ModuleRegistry, encode_canonical_cbor,
    rule_plan::{
        RuleHashV1, RulePlanV1, RuleWireBoundsV1, decode_rule_plan_v1, encode_rule_plan_v1,
        rule_plan_hash_v1,
    },
};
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
#[path = "activation_material.rs"]
mod material;
#[cfg(test)]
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

/// A *candidate* extraction by the execution version's manifest reader.
/// No current generic Manifest has an implicit mapping to this form.
#[derive(Clone, Copy)]
pub(super) struct PlanBody<'a> {
    pub execution_version: &'a str,
    pub manifest_hash: RuleHashV1,
    pub commitment: Reference,
    pub bytes: &'a [u8],
}

#[derive(Clone, Copy)]
pub(super) struct Evidence<'a> {
    pub scope: &'a Scope,
    pub core_bytes: &'a [u8],
    pub activation_id: RuleHashV1,
    /// World immediately before application, after proposal approval.
    pub before: &'a World,
    pub governance_receipt: &'a [u8],
    pub applied: &'a GovernanceEvent,
    /// World at the same application's publication boundary.
    pub after: &'a World,
    pub plan: Option<PlanBody<'a>>,
}

/// A partial result for subsequent historical comparison. The host must
/// prove the exact core, receipt origin, version-specific plan commitment,
/// authorized artifact set, publication and finality at the same cut.
#[derive(Debug)]
pub(super) struct Candidate {
    pub core: Core,
    pub activation_id: RuleHashV1,
    pub approved_hash: RuleHashV1,
    pub plan: RulePlanV1,
    pub plan_hash: RuleHashV1,
}

pub(super) fn inspect<C: FnMut() -> bool>(
    input: Evidence<'_>,
    mut limits: Limits,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Candidate> {
    ctx.contribute(|ctx| {
        let body = input.plan.ok_or(Invalid("no version-specific rule plan"))?;
        let core = core::decode(input.core_bytes, limits.core_bytes, ctx)?;
        if core.scope != *input.scope
            || domain_hash(b"oasis7/version-activation/v1", input.core_bytes) != input.activation_id
        {
            return Err(Invalid("activation scope or digest mismatch"));
        }
        let approved_hash = governance::check(&core, &input, &mut limits, ctx)?;
        let (plan, plan_hash) = material::check(&core, &input, body, &mut limits, ctx)?;
        Ok(Candidate {
            core,
            activation_id: input.activation_id,
            approved_hash,
            plan,
            plan_hash,
        })
    })
}

// Charge the original JSON serialization and bound cumulative manifest
// material before projecting module_changes or decoding module identity.
fn manifest_hash<T: Serialize, C: FnMut() -> bool>(
    manifest: &T,
    remaining: &mut u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<RuleHashV1> {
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
