//! Compatibility exports for the unique client quote contract.
pub use oasis7_client_api::world_service::task_recipe_quote::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SignedReadRequest;
    use crate::authority::sign_read_request;
    use crate::task_factory_quote::tests::{
        assert_common_quote_rejections, assert_quote_wire_rejections, quote_fixture_parts,
    };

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
        let context_proof = sign_read_request(
            crate::private_task_context::TASK_CONTEXT_READ_PATH,
            context_proof.request,
            &key,
        )
        .unwrap();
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
        let read_commit = crate::CommitRef {
            world: crate::WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            binding: crate::ExecutionBinding {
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
            current_public_context: crate::private_task_context::TaskPublicContextV1 {
                read_commit,
                captured_base_binding: expected_base_binding,
                provider_authority: None,
                native_authority: Some(
                    oasis7_client_api::world_service::task_context::NativeTaskAuthorityV1 {
                        schema_revision: 1,
                        authority_mode: TaskContextAuthorityModeV1::NativeExecutorV1,
                        fence,
                        signer_delegation:
                            oasis7_client_api::world_service_wire::AgentSignerDelegationChangeV1 {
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
                        authority_context_hash: h_v1(
                            "oasis7.runtime.authority-context.v1",
                            &cap_root,
                        )
                        .to_string(),
                        native_authorization_root: native_root,
                        native_delegation_authorizations: vec![],
                        logical_tick: 0,
                        valid_until_tick: crate::private_task_context::TASK_CONTEXT_LEASE_TICKS,
                    },
                ),
                actor_observation: serde_json::json!({"tick": 0}),
            },
            reason: RecipeQuoteDenialV1::RecipeNotAuthorized,
            no_action_submitted: true,
        }));
        response.validate_against(&original).unwrap();
    }
}
