//! Bottom-closed owned-graph state, module release, job, and validation summary records.

use crate::{
    events::{CommittedRecipeOrigin, DomainEvent, MaterialMarketQuote},
    modules::{FactoryModuleSpec, MaterialStack, ModuleManifest},
    types::{ActionId, MaterialLedgerId, ProposalId, WorldTime},
};
use oasis7_agent_api::world_action::{ModuleInstallTarget, ModuleProfileChanges};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod module_admission_freeze;
pub use module_admission_freeze::ModuleAdmissionFreeze;

pub use oasis7_world_state_records::industry_records::*;

pub fn default_world_material_ledger() -> MaterialLedgerId {
    MaterialLedgerId::world()
}

pub fn default_module_release_required_roles() -> Vec<String> {
    vec![
        "security".to_string(),
        "economy".to_string(),
        "runtime".to_string(),
    ]
}

/// In-flight factory construction tracked by job id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactoryBuildJobState {
    pub job_id: ActionId,
    pub builder_agent_id: String,
    pub site_id: String,
    pub spec: FactoryModuleSpec,
    #[serde(default = "default_world_material_ledger")]
    pub consume_ledger: MaterialLedgerId,
    pub ready_at: WorldTime,
    /// Build event contract discriminator; zero is legacy replay only.
    #[serde(default)]
    pub contract_version: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_authority_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_location_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location_anchor_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub construction_power_obligation: Option<FactoryBuildPowerObligationV1>,
}

/// In-flight recipe execution tracked by job id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecipeJobState {
    /// Present only for native industrial escrow commitments. Recovery must
    /// retain this link even when the referenced graph authority is unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub industrial_root_ref: Option<oasis7_agent_api::world_action::IndustrialRefV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emergency_power_world_binding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_recipe_origin: Option<CommittedRecipeOrigin>,
    pub job_id: ActionId,
    pub requester_agent_id: String,
    pub factory_id: String,
    pub recipe_id: String,
    pub accepted_batches: u32,
    pub consume: Vec<MaterialStack>,
    pub produce: Vec<MaterialStack>,
    pub byproducts: Vec<MaterialStack>,
    pub power_required: i64,
    /// Electricity payer committed at recipe start.  Optional for snapshot
    /// compatibility with pre-owner-power jobs; such legacy jobs are not
    /// newly admitted but can still be inspected/replayed safely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_owner_agent_id: Option<String>,
    pub duration_ticks: u32,
    #[serde(default = "default_world_material_ledger")]
    pub consume_ledger: MaterialLedgerId,
    #[serde(default = "default_world_material_ledger")]
    pub output_ledger: MaterialLedgerId,
    #[serde(default)]
    pub bottleneck_tags: Vec<String>,
    #[serde(default)]
    pub logistics_route_ids: Vec<String>,
    #[serde(default)]
    pub logistics_path_ids: Vec<String>,
    pub ready_at: WorldTime,
}

/// Installed module instance tracked independently from global module_id activation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModuleInstanceState {
    pub instance_id: String,
    pub module_id: String,
    pub module_version: String,
    #[serde(default)]
    pub wasm_hash: String,
    pub owner_agent_id: String,
    #[serde(default)]
    pub install_target: ModuleInstallTarget,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub installed_at: WorldTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ModuleReleaseRequestStatus {
    #[default]
    Requested,
    Shadowed,
    PartiallyApproved,
    Approved,
    Rejected,
    Applied,
}

/// One rebuild attestation submitted for a module release request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleReleaseAttestationState {
    pub request_id: u64,
    pub signer_node_id: String,
    pub platform: String,
    pub submitted_by_agent_id: String,
    pub build_manifest_hash: String,
    pub source_hash: String,
    pub wasm_hash: String,
    pub proof_cid: String,
    #[serde(default)]
    pub builder_image_digest: String,
    #[serde(default)]
    pub container_platform: String,
    #[serde(default)]
    pub canonicalizer_version: String,
    #[serde(default)]
    pub submitted_at: WorldTime,
}

/// Module release request tracked through governance closure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModuleReleaseRequestState {
    pub request_id: u64,
    pub requester_agent_id: String,
    pub manifest: ModuleManifest,
    pub activate: bool,
    #[serde(default)]
    pub install_target: ModuleInstallTarget,
    #[serde(default)]
    pub profile_changes: ModuleProfileChanges,
    #[serde(default = "default_module_release_required_roles")]
    pub required_roles: Vec<String>,
    #[serde(default)]
    pub role_approvals: BTreeMap<String, String>,
    #[serde(default)]
    pub attestations: BTreeMap<String, ModuleReleaseAttestationState>,
    #[serde(default)]
    pub status: ModuleReleaseRequestStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow_manifest_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_manifest_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_proposal_id: Option<ProposalId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejected_reason: Option<String>,
    #[serde(default)]
    pub created_at: WorldTime,
    #[serde(default)]
    pub updated_at: WorldTime,
}

/// Durable truth for the latest accepted product validation. Player-facing
/// presentation joins this with the current governed profile and industry stage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastProductValidationState {
    pub product_id: String,
    pub tradable: bool,
}

/// Persistent mapping from module release request lifecycle to release manifest lifecycle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModuleReleaseManifestMappingState {
    pub request_id: u64,
    pub release_id: String,
    pub module_id: String,
    #[serde(default)]
    pub attestation_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_wasm_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_source_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_build_manifest_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_builder_image_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_container_platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_canonicalizer_version: Option<String>,
    #[serde(default)]
    pub attestation_platforms: Vec<String>,
    #[serde(default)]
    pub attestation_proof_cids: Vec<String>,
    #[serde(default)]
    pub receipt_evidence_conflict: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow_manifest_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_manifest_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_proposal_id: Option<ProposalId>,
    #[serde(default)]
    pub status: ModuleReleaseRequestStatus,
    #[serde(default)]
    pub created_at: WorldTime,
    #[serde(default)]
    pub updated_at: WorldTime,
}

pub mod core_policy_transition {
    use std::collections::BTreeMap;

    /// Borrow the original normalization source from explicit current fields.
    /// A present but empty world ledger retains the original compatibility fallback.
    /// This selects DATA only; it grants no source funding or publication rights.
    pub fn normalized_material_source<'a>(
        world: Option<&'a BTreeMap<String, i64>>,
        compatibility: &'a BTreeMap<String, i64>,
    ) -> &'a BTreeMap<String, i64> {
        world
            .filter(|ledger| !ledger.is_empty())
            .unwrap_or(compatibility)
    }
}

pub mod industry_transition {
    pub mod factory_build_start {
        use super::super::*;

        #[derive(Clone, Copy)]
        pub struct FactoryBuildStart<'a> {
            pub job_id: ActionId,
            pub builder: &'a str,
            pub site_id: &'a str,
            pub spec: &'a FactoryModuleSpec,
            pub consume_ledger: &'a MaterialLedgerId,
            pub ready_at: WorldTime,
            pub contract_version: &'a Option<u8>,
            pub site_authority_revision: &'a Option<u64>,
            pub site_location_id: Option<&'a str>,
            pub location_anchor_revision: &'a Option<u64>,
            pub obligation: &'a Option<FactoryBuildPowerObligationV1>,
        }

        impl<'a> FactoryBuildStart<'a> {
            pub fn from_event(event: &'a DomainEvent) -> Option<Self> {
                let DomainEvent::FactoryBuildStarted {
                    job_id,
                    builder_agent_id,
                    site_id,
                    spec,
                    consume_ledger,
                    ready_at,
                    contract_version,
                    site_authority_revision,
                    site_location_id,
                    location_anchor_revision,
                    construction_power_obligation,
                } = event
                else {
                    return None;
                };
                Some(Self {
                    job_id: *job_id,
                    builder: builder_agent_id,
                    site_id,
                    spec,
                    consume_ledger,
                    ready_at: *ready_at,
                    contract_version,
                    site_authority_revision,
                    site_location_id: site_location_id.as_deref(),
                    location_anchor_revision,
                    obligation: construction_power_obligation,
                })
            }

            pub fn build_job(self) -> FactoryBuildJobState {
                FactoryBuildJobState {
                    job_id: self.job_id,
                    builder_agent_id: self.builder.into(),
                    site_id: self.site_id.into(),
                    spec: self.spec.clone(),
                    consume_ledger: self.consume_ledger.clone(),
                    ready_at: self.ready_at,
                    contract_version: self.contract_version.unwrap_or_default(),
                    site_authority_revision: *self.site_authority_revision,
                    site_location_id: self.site_location_id.map(str::to_owned),
                    location_anchor_revision: *self.location_anchor_revision,
                    construction_power_obligation: self.obligation.clone(),
                }
            }
        }
    }

    pub mod recipe_start {
        use super::super::*;

        #[derive(Clone, Copy)]
        pub struct RecipeStart<'a> {
            pub emergency_power_obligation: Option<&'a str>,
            pub committed_recipe_origin: &'a Option<CommittedRecipeOrigin>,
            pub job_id: ActionId,
            pub requester: &'a str,
            pub factory_id: &'a str,
            pub recipe_id: &'a str,
            pub accepted_batches: u32,
            pub consume: &'a Vec<MaterialStack>,
            pub produce: &'a Vec<MaterialStack>,
            pub byproducts: &'a Vec<MaterialStack>,
            pub power_required: i64,
            pub power_owner: Option<&'a str>,
            pub duration_ticks: u32,
            pub consume_ledger: &'a MaterialLedgerId,
            pub output_ledger: &'a MaterialLedgerId,
            pub bottleneck_tags: &'a Vec<String>,
            pub market_quotes: &'a Vec<MaterialMarketQuote>,
            pub logistics_route_ids: &'a Vec<String>,
            pub logistics_path_ids: &'a Vec<String>,
            pub ready_at: WorldTime,
        }

        impl<'a> RecipeStart<'a> {
            pub fn from_event(event: &'a DomainEvent) -> Option<Self> {
                let DomainEvent::RecipeStarted {
                    emergency_power_obligation,
                    committed_recipe_origin,
                    job_id,
                    requester_agent_id,
                    factory_id,
                    recipe_id,
                    accepted_batches,
                    consume,
                    produce,
                    byproducts,
                    power_required,
                    power_owner_agent_id,
                    duration_ticks,
                    consume_ledger,
                    output_ledger,
                    bottleneck_tags,
                    market_quotes,
                    logistics_route_ids,
                    logistics_path_ids,
                    ready_at,
                } = event
                else {
                    return None;
                };
                Some(Self {
                    emergency_power_obligation: emergency_power_obligation.as_deref(),
                    committed_recipe_origin,
                    job_id: *job_id,
                    requester: requester_agent_id,
                    factory_id,
                    recipe_id,
                    accepted_batches: *accepted_batches,
                    consume,
                    produce,
                    byproducts,
                    power_required: *power_required,
                    power_owner: power_owner_agent_id.as_deref(),
                    duration_ticks: *duration_ticks,
                    consume_ledger,
                    output_ledger,
                    bottleneck_tags,
                    market_quotes,
                    logistics_route_ids,
                    logistics_path_ids,
                    ready_at: *ready_at,
                })
            }

            pub fn pending(self, owner: &str, emergency_binding: Option<String>) -> RecipeJobState {
                RecipeJobState {
                    industrial_root_ref: None,
                    emergency_power_world_binding: emergency_binding,
                    committed_recipe_origin: self.committed_recipe_origin.clone(),
                    job_id: self.job_id,
                    requester_agent_id: self.requester.into(),
                    factory_id: self.factory_id.into(),
                    recipe_id: self.recipe_id.into(),
                    accepted_batches: self.accepted_batches,
                    consume: self.consume.clone(),
                    produce: self.produce.clone(),
                    byproducts: self.byproducts.clone(),
                    power_required: self.power_required,
                    power_owner_agent_id: Some(owner.into()),
                    duration_ticks: self.duration_ticks,
                    consume_ledger: self.consume_ledger.clone(),
                    output_ledger: self.output_ledger.clone(),
                    bottleneck_tags: self.bottleneck_tags.clone(),
                    logistics_route_ids: self.logistics_route_ids.clone(),
                    logistics_path_ids: self.logistics_path_ids.clone(),
                    ready_at: self.ready_at,
                }
            }
        }

        pub trait RecipeStartJobPlan<'a> {
            fn recipe_start_request(&self) -> RecipeStart<'a>;
            fn recipe_start_payer(&self) -> &'a str;
        }
    }
}
