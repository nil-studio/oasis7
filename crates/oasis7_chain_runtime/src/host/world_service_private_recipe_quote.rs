//! Pure quote over the same authenticated canonical pin as the captured task.
use super::quote_common::{PrivateQuoteEndpoint, PrivateQuoteEval, process_private_quote};
use super::*;
use oasis7_client_gateway::world_service::task_recipe_quote::*;
use oasis7_runtime::RuntimeCognitionBaseBindingV1;

struct RecipeQuoteEndpoint;

impl PrivateQuoteEndpoint for RecipeQuoteEndpoint {
    type Request = TaskRecipeQuoteRequestV1;
    type Response = TaskRecipeQuoteResponseV1;

    const PATH: &'static str = TASK_RECIPE_QUOTE_PATH;
    const ACTION_KIND: &'static str = "ScheduleRecipe";

    fn verify_request(proof: &SignedReadRequest<Self::Request>) -> Result<(), PrivateError> {
        verify_recipe_quote_request(proof).map_err(|_| PrivateError::Invalid)
    }

    fn context_proof(req: &Self::Request) -> &SignedReadRequest<TaskContextGetV1> {
        &req.context_proof
    }

    fn expected_base_binding(req: &Self::Request) -> &RuntimeCognitionBaseBindingV1 {
        &req.expected_base_binding
    }

    fn precheck_spec(req: &Self::Request) -> bool {
        oasis7_runtime::builtin_or_progression_recipe_plan(&req.recipe_id, req.batches).is_some()
    }

    fn target_object_id(req: &Self::Request) -> &str {
        req.factory_id.as_str()
    }

    fn evaluate(
        req: &Self::Request,
        eval: PrivateQuoteEval<'_>,
    ) -> Result<Self::Response, PrivateError> {
        let denied_response = || {
            TaskRecipeQuoteResponseV1::Denied(Box::new(TaskRecipeQuoteDeniedV1 {
                schema_revision: 1,
                context: eval.context_proof.request.context.clone(),
                read_commit: eval.pinned.commit.clone(),
                current_public_context: eval.captured.current_public_context.clone(),
                reason: RecipeQuoteDenialV1::RecipeNotAuthorized,
                no_action_submitted: true,
            }))
        };
        if eval.authorized {
            match eval.pinned.world.builtin_paced_recipe_quote(
                eval.agent_id,
                &req.factory_id,
                &req.recipe_id,
                req.batches,
            ) {
                Ok(quote) => Ok(TaskRecipeQuoteResponseV1::Quote(Box::new(
                    TaskRecipeQuoteV1 {
                        schema_revision: 1,
                        context: eval.context_proof.request.context.clone(),
                        read_commit: eval.pinned.commit.clone(),
                        current_public_context: eval.captured.current_public_context.clone(),
                        quote,
                    },
                ))),
                Err(error) if is_recipe_delegation_denial(&error) => Ok(denied_response()),
                Err(_) => Err(PrivateError::Forbidden),
            }
        } else {
            Ok(denied_response())
        }
    }

    fn validate_output(
        output: &Self::Response,
        proof: &SignedReadRequest<Self::Request>,
    ) -> Result<(), PrivateError> {
        output
            .validate_against(proof)
            .map_err(|_| PrivateError::Recovery)
    }
}

pub(super) fn process(
    service: &Service<'_>,
    store: &PrivateGoalStore,
    body: &[u8],
    before_delivery: impl FnOnce(),
) -> Result<Value, PrivateError> {
    process_private_quote::<RecipeQuoteEndpoint>(service, store, body, before_delivery)
}

fn is_recipe_delegation_denial(error: &oasis7_runtime::WorldError) -> bool {
    match error {
        oasis7_runtime::WorldError::DistributedValidationFailed { reason } => {
            reason == "native recipe grant required"
        }
        oasis7_runtime::WorldError::ResourceBalanceInvalid { reason } => matches!(
            reason.as_str(),
            "agent_delegation:grant_binding_required"
                | "agent_delegation:grant_missing"
                | "agent_delegation:grant_revoked"
                | "agent_delegation:grant_revision_stale"
                | "agent_delegation:grant_or_quote_expired"
                | "agent_delegation:grant_scope_mismatch"
                | "agent_delegation:budget_exhausted"
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipe_delegation_denial_classifies_only_missing_or_ineligible_grant_errors() {
        assert!(is_recipe_delegation_denial(
            &oasis7_runtime::WorldError::DistributedValidationFailed {
                reason: "native recipe grant required".into(),
            }
        ));
        for code in [
            "agent_delegation:grant_binding_required",
            "agent_delegation:grant_missing",
            "agent_delegation:grant_revoked",
            "agent_delegation:grant_revision_stale",
            "agent_delegation:grant_or_quote_expired",
            "agent_delegation:grant_scope_mismatch",
            "agent_delegation:budget_exhausted",
        ] {
            assert!(
                is_recipe_delegation_denial(&oasis7_runtime::WorldError::ResourceBalanceInvalid {
                    reason: code.into(),
                }),
                "{code} must classify as recipe delegation denial"
            );
        }
        assert!(!is_recipe_delegation_denial(
            &oasis7_runtime::WorldError::DistributedValidationFailed {
                reason: "unsupported builtin recipe selection".into(),
            }
        ));
        assert!(!is_recipe_delegation_denial(
            &oasis7_runtime::WorldError::ResourceBalanceInvalid {
                reason: "agent_delegation:domain_quote_plan_mismatch".into(),
            }
        ));
    }
}
