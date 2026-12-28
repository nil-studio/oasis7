//! Signed, read-only native recipe selection bound to one captured private task.
use super::private_goal::verify_owner_signature_strict;
use super::task_context::{
    TaskContextGetV1, TaskPublicContextV1, task_fenced_base_binding_compatible, verify_get,
};
use super::{CommitRef, SignedReadRequest};
use oasis7_agent_api::game::TaskContextIdentityV1;
use oasis7_agent_api::{
    world_cognition::RuntimeCognitionBaseBindingV1, world_quote::NativeBuiltinRecipeQuote,
};
use serde::{Deserialize, Serialize};

pub use super::private_task_routes::TASK_RECIPE_QUOTE_PATH;

const RECIPE_QUOTE_SCHEMA_REVISION: u32 = 1;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRecipeQuoteRequestV1 {
    pub schema_revision: u32,
    pub context_proof: SignedReadRequest<TaskContextGetV1>,
    pub expected_base_binding: RuntimeCognitionBaseBindingV1,
    pub factory_id: String,
    pub recipe_id: String,
    pub batches: u32,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRecipeQuoteV1 {
    pub schema_revision: u32,
    pub context: TaskContextIdentityV1,
    pub read_commit: CommitRef,
    pub current_public_context: TaskPublicContextV1,
    pub quote: NativeBuiltinRecipeQuote,
}

pub fn verify_recipe_quote_request(
    original: &SignedReadRequest<TaskRecipeQuoteRequestV1>,
) -> Result<(), String> {
    let request = &original.request;
    if request.schema_revision != RECIPE_QUOTE_SCHEMA_REVISION
        || request.batches == 0
        || request.factory_id.trim().is_empty()
        || request.recipe_id.trim().is_empty()
        || original.subject_public_key != request.context_proof.subject_public_key
    {
        return Err("invalid task recipe quote request".into());
    }
    verify_get(&request.context_proof)?;
    request
        .expected_base_binding
        .validate()
        .map_err(|e| e.to_string())?;
    let fence = &request.context_proof.request.context.fence;
    let base = &request.expected_base_binding;
    if base.world_id != fence.world_id
        || base.branch_id != fence.branch_id
        || base.reorg_epoch != fence.reorg_epoch.0
    {
        return Err("quote base differs from task history".into());
    }
    verify_owner_signature_strict(
        TASK_RECIPE_QUOTE_PATH,
        request,
        &original.subject_public_key,
        &original.signature_hex,
    )
}
impl TaskRecipeQuoteV1 {
    pub fn validate_against(
        &self,
        original: &SignedReadRequest<TaskRecipeQuoteRequestV1>,
    ) -> Result<(), String> {
        verify_recipe_quote_request(original)?;
        let request = &original.request;
        if self.schema_revision != RECIPE_QUOTE_SCHEMA_REVISION
            || self.context != request.context_proof.request.context
            || self.read_commit != self.current_public_context.read_commit
            || !task_fenced_base_binding_compatible(
                &request.expected_base_binding,
                &self.current_public_context.captured_base_binding,
                self.context.valid_until_tick.0,
            )
            || self.quote.quoted_at_tick
                != self.current_public_context.captured_base_binding.base_tick
        {
            return Err("task recipe quote binding mismatch".into());
        }
        self.current_public_context.validate_for(&self.context)?;
        self.quote
            .validate_world_paced_builtin_or_progression_selection(
                &self.context.fence.agent_id,
                &request.factory_id,
                &request.recipe_id,
                request.batches,
            )
    }
}

/// Only this authenticated, read-only selection denial permits a fresh decision.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRecipeQuoteDeniedV1 {
    pub schema_revision: u32,
    pub context: TaskContextIdentityV1,
    pub read_commit: CommitRef,
    pub current_public_context: TaskPublicContextV1,
    pub reason: RecipeQuoteDenialV1,
    pub no_action_submitted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecipeQuoteDenialV1 {
    RecipeNotAuthorized,
}

/// Untagged to retain the original successful quote wire format.
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TaskRecipeQuoteResponseV1 {
    Quote(Box<TaskRecipeQuoteV1>),
    Denied(Box<TaskRecipeQuoteDeniedV1>),
}

impl TaskRecipeQuoteResponseV1 {
    pub fn validate_against(
        &self,
        original: &SignedReadRequest<TaskRecipeQuoteRequestV1>,
    ) -> Result<(), String> {
        match self {
            Self::Quote(quote) => quote.validate_against(original),
            Self::Denied(denial) => denial.validate_against(original),
        }
    }
}

impl TaskRecipeQuoteDeniedV1 {
    pub fn validate_against(
        &self,
        original: &SignedReadRequest<TaskRecipeQuoteRequestV1>,
    ) -> Result<(), String> {
        verify_recipe_quote_request(original)?;
        if self.schema_revision != RECIPE_QUOTE_SCHEMA_REVISION
            || !self.no_action_submitted
            || self.context != original.request.context_proof.request.context
            || self.read_commit != self.current_public_context.read_commit
            || !task_fenced_base_binding_compatible(
                &original.request.expected_base_binding,
                &self.current_public_context.captured_base_binding,
                self.context.valid_until_tick.0,
            )
        {
            return Err("task recipe quote denial binding mismatch".into());
        }
        self.current_public_context.validate_for(&self.context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_service::{
        ExecutionBinding, WorldIdentity, sign_read_request,
        task_context::{NativeTaskAuthorityV1, TASK_CONTEXT_LEASE_TICKS, TASK_CONTEXT_READ_PATH},
        task_factory_quote::tests::{
            assert_common_quote_rejections, assert_quote_wire_rejections, quote_fixture_parts,
        },
    };
    use crate::world_service_wire::AgentSignerDelegationChangeV1;

    fn request() -> SignedReadRequest<TaskRecipeQuoteRequestV1> {
        let (key, context_proof, expected_base_binding) = quote_fixture_parts();
        sign_read_request(
            TASK_RECIPE_QUOTE_PATH,
            TaskRecipeQuoteRequestV1 {
                schema_revision: 1,
                context_proof,
                expected_base_binding,
                factory_id: "factory".into(),
                recipe_id: "recipe.smelter.iron_ingot".into(),
                batches: 1,
            },
            &key,
        )
        .unwrap()
    }

    #[test]
    fn task_recipe_quote_requires_matching_strict_nested_signatures_and_history() {
        let original = request();
        assert!(verify_recipe_quote_request(&original).is_ok());
        assert_common_quote_rejections(
            TASK_RECIPE_QUOTE_PATH,
            &original,
            verify_recipe_quote_request,
            |r| &mut r.context_proof,
            |r| &mut r.expected_base_binding,
        );
    }

    #[test]
    fn task_recipe_quote_wire_rejects_caller_plan_authorization_and_duplicate_fields() {
        let original = request();
        assert_quote_wire_rejections(
            &original,
            &["plan", "authorization", "action"],
            "\"batches\":1",
            "\"batches\":1,\"batches\":2",
        );
    }

    #[test]
    fn task_recipe_quote_reexports_denial_response_for_progression_mining_request() {
        use oasis7_agent_api::{game::TaskContextAuthorityModeV1, h_v1};
        let (key, mut context_proof, expected_base_binding) = quote_fixture_parts();
        let native_root = format!("blake3:{}", "77".repeat(32));
        let cap_root = format!("blake3:{}", "88".repeat(32));
        let mode = Some(TaskContextAuthorityModeV1::NativeExecutorV1);
        context_proof.request.context.authority_mode = mode;
        context_proof.request.context.schema_revision =
            TaskContextAuthorityModeV1::schema_revision(mode);
        context_proof.request.context.native_authorization_root = Some(native_root.clone());
        let fence = context_proof.request.context.fence.clone();
        let delegate_pub = fence
            .executor_binding
            .as_ref()
            .unwrap()
            .executor_public_key
            .clone();
        let context_proof =
            sign_read_request(TASK_CONTEXT_READ_PATH, context_proof.request, &key).unwrap();
        let original = sign_read_request(
            TASK_RECIPE_QUOTE_PATH,
            TaskRecipeQuoteRequestV1 {
                schema_revision: 1,
                context_proof: context_proof.clone(),
                expected_base_binding: expected_base_binding.clone(),
                factory_id: "miner-1".into(),
                recipe_id: "recipe.miner.extract_iron_ore".into(),
                batches: 1,
            },
            &key,
        )
        .unwrap();
        verify_recipe_quote_request(&original).unwrap();
        let read_commit = CommitRef {
            world: WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            binding: ExecutionBinding {
                provider_world_id: "world".into(),
                branch_id: "main".into(),
                finality_ref: "finality".into(),
                reorg_generation: 0,
                governing_manifest_ref: "manifest".into(),
                authority_generation: 1,
                permission_generation: 1,
            },
            position: 1,
            execution_block_hash: "block".into(),
            state_root_ref: "root".into(),
        };
        let response = TaskRecipeQuoteResponseV1::Denied(Box::new(TaskRecipeQuoteDeniedV1 {
            schema_revision: 1,
            context: context_proof.request.context,
            read_commit: read_commit.clone(),
            current_public_context: TaskPublicContextV1 {
                read_commit,
                captured_base_binding: expected_base_binding,
                provider_authority: None,
                native_authority: Some(NativeTaskAuthorityV1 {
                    schema_revision: 1,
                    authority_mode: TaskContextAuthorityModeV1::NativeExecutorV1,
                    fence,
                    signer_delegation: AgentSignerDelegationChangeV1 {
                        world_id: "world".into(),
                        branch_id: "main".into(),
                        agent_id: "agent".into(),
                        owner_binding: "owner".into(),
                        agent_identity_generation: 1,
                        generation: 1,
                        delegate_public_key: delegate_pub,
                        revoked: false,
                        nonce: 1,
                    },
                    capability_authorization_root: cap_root.clone(),
                    capability_snapshot_hash: h_v1("oasis7.runtime.manifest.v1", &cap_root)
                        .to_string(),
                    authority_context_hash: h_v1("oasis7.runtime.authority-context.v1", &cap_root)
                        .to_string(),
                    native_authorization_root: native_root,
                    native_delegation_authorizations: vec![],
                    logical_tick: 0,
                    valid_until_tick: TASK_CONTEXT_LEASE_TICKS,
                }),
                actor_observation: serde_json::json!({"tick": 0}),
            },
            reason: RecipeQuoteDenialV1::RecipeNotAuthorized,
            no_action_submitted: true,
        }));
        response.validate_against(&original).unwrap();
    }

    #[test]
    fn task_recipe_quote_accepts_spatially_yield_scaled_progression_mining_quote() {
        use oasis7_agent_api::{
            MaterialStack,
            game::TaskContextAuthorityModeV1,
            h_v1,
            world_action::{Action, MaterialLedgerId},
            world_quote::{
                AgentDelegationAuthorizationV1, AgentDelegationGrantV1, BuiltinRecipeStartPreview,
                RECIPE_MINER_EXTRACT_IRON_ORE, progression_mining_recipe_plan,
            },
        };
        let (key, mut context_proof, expected_base_binding) = quote_fixture_parts();
        let native_root = format!("blake3:{}", "77".repeat(32));
        let cap_root = format!("blake3:{}", "88".repeat(32));
        let mode = Some(TaskContextAuthorityModeV1::NativeExecutorV1);
        context_proof.request.context.authority_mode = mode;
        context_proof.request.context.schema_revision =
            TaskContextAuthorityModeV1::schema_revision(mode);
        context_proof.request.context.native_authorization_root = Some(native_root.clone());
        let fence = context_proof.request.context.fence.clone();
        let delegate_pub = fence
            .executor_binding
            .as_ref()
            .unwrap()
            .executor_public_key
            .clone();
        let context_proof =
            sign_read_request(TASK_CONTEXT_READ_PATH, context_proof.request, &key).unwrap();
        let original = sign_read_request(
            TASK_RECIPE_QUOTE_PATH,
            TaskRecipeQuoteRequestV1 {
                schema_revision: 1,
                context_proof: context_proof.clone(),
                expected_base_binding: expected_base_binding.clone(),
                factory_id: "miner-1".into(),
                recipe_id: RECIPE_MINER_EXTRACT_IRON_ORE.into(),
                batches: 1,
            },
            &key,
        )
        .unwrap();
        let read_commit = CommitRef {
            world: WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            binding: ExecutionBinding {
                provider_world_id: "world".into(),
                branch_id: "main".into(),
                finality_ref: "finality".into(),
                reorg_generation: 0,
                governing_manifest_ref: "manifest".into(),
                authority_generation: 1,
                permission_generation: 1,
            },
            position: 1,
            execution_block_hash: "block".into(),
            state_root_ref: "root".into(),
        };
        let plan = progression_mining_recipe_plan(RECIPE_MINER_EXTRACT_IRON_ORE, 1).unwrap();
        let response = TaskRecipeQuoteV1 {
            schema_revision: 1,
            context: context_proof.request.context,
            read_commit: read_commit.clone(),
            current_public_context: TaskPublicContextV1 {
                read_commit,
                captured_base_binding: expected_base_binding.clone(),
                provider_authority: None,
                native_authority: Some(NativeTaskAuthorityV1 {
                    schema_revision: 1,
                    authority_mode: TaskContextAuthorityModeV1::NativeExecutorV1,
                    fence,
                    signer_delegation: AgentSignerDelegationChangeV1 {
                        world_id: "world".into(),
                        branch_id: "main".into(),
                        agent_id: "agent".into(),
                        owner_binding: "owner".into(),
                        agent_identity_generation: 1,
                        generation: 1,
                        delegate_public_key: delegate_pub,
                        revoked: false,
                        nonce: 1,
                    },
                    capability_authorization_root: cap_root.clone(),
                    capability_snapshot_hash: h_v1("oasis7.runtime.manifest.v1", &cap_root)
                        .to_string(),
                    authority_context_hash: h_v1("oasis7.runtime.authority-context.v1", &cap_root)
                        .to_string(),
                    native_authorization_root: native_root,
                    native_delegation_authorizations: vec![],
                    logical_tick: 0,
                    valid_until_tick: TASK_CONTEXT_LEASE_TICKS,
                }),
                actor_observation: serde_json::json!({"tick": 0}),
            },
            quote: NativeBuiltinRecipeQuote {
                action: Action::ScheduleRecipe {
                    requester_agent_id: "agent".into(),
                    factory_id: "miner-1".into(),
                    recipe_id: RECIPE_MINER_EXTRACT_IRON_ORE.into(),
                    plan: plan.clone(),
                    logistics_route_ids: vec![],
                    logistics_path_ids: vec![],
                },
                quoted_at_tick: expected_base_binding.base_tick,
                authorization: AgentDelegationAuthorizationV1 {
                    grant: AgentDelegationGrantV1 {
                        grant_id: "g-miner".into(),
                        source_id: "s".into(),
                        issuer_id: "owner".into(),
                        owner_id: "owner".into(),
                        organization_id: None,
                        agent_id: "agent".into(),
                        object_id: "miner-1".into(),
                        action_kinds: vec!["ScheduleRecipe".into()],
                        revision: 1,
                        period_id: "p0".into(),
                        valid_from_tick: 0,
                        valid_until_tick: TASK_CONTEXT_LEASE_TICKS,
                        limit_units: 100,
                        resource_kind: "electricity".into(),
                        revoked: false,
                    },
                    cost_units: 3,
                    spent_units: 0,
                    remaining_units: 100,
                },
                electricity_before: 50,
                electricity_after: Some(47),
                rejection: None,
                preview: Some(BuiltinRecipeStartPreview {
                    consume_ledger: MaterialLedgerId::site("site-met"),
                    output_ledger: MaterialLedgerId::site("site-met"),
                    consume: plan.consume,
                    // Spatially scaled on Metal fragment (15_000 bps): 8 -> 12.
                    produce: vec![MaterialStack::new("iron_ore", 12)],
                    byproducts: plan.byproducts,
                    power_required: 3,
                    duration_ticks: 1,
                }),
            },
        };
        response.validate_against(&original).unwrap();
    }
}
