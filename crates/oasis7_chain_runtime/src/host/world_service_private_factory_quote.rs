//! Pure quote over the same authenticated canonical pin as the captured task.
use super::quote_common::{PrivateQuoteEndpoint, PrivateQuoteEval, process_private_quote};
use super::*;
use oasis7_client_gateway::world_service::task_factory_quote::*;
use oasis7_runtime::RuntimeCognitionBaseBindingV1;

struct FactoryQuoteEndpoint;

impl PrivateQuoteEndpoint for FactoryQuoteEndpoint {
    type Request = TaskFactoryQuoteRequestV1;
    type Response = TaskFactoryQuoteResponseV1;

    const PATH: &'static str = TASK_FACTORY_QUOTE_PATH;
    const ACTION_KIND: &'static str = "BuildFactory";

    fn verify_request(proof: &SignedReadRequest<Self::Request>) -> Result<(), PrivateError> {
        verify_factory_quote_request(proof).map_err(|_| PrivateError::Invalid)
    }

    fn context_proof(req: &Self::Request) -> &SignedReadRequest<TaskContextGetV1> {
        &req.context_proof
    }

    fn expected_base_binding(req: &Self::Request) -> &RuntimeCognitionBaseBindingV1 {
        &req.expected_base_binding
    }

    fn precheck_spec(req: &Self::Request) -> bool {
        oasis7_runtime::builtin_or_progression_factory_spec(&req.factory_kind, &req.factory_id)
            .is_some()
    }

    fn target_object_id(req: &Self::Request) -> &str {
        req.factory_id.as_str()
    }

    fn evaluate(
        req: &Self::Request,
        eval: PrivateQuoteEval<'_>,
    ) -> Result<Self::Response, PrivateError> {
        if eval.authorized {
            let quote = eval
                .pinned
                .world
                .builtin_factory_quote(
                    eval.agent_id,
                    &req.site_id,
                    &req.factory_kind,
                    &req.factory_id,
                )
                .map_err(|_| PrivateError::Forbidden)?;
            Ok(TaskFactoryQuoteResponseV1::Quote(Box::new(
                TaskFactoryQuoteV1 {
                    schema_revision: 1,
                    context: eval.context_proof.request.context.clone(),
                    read_commit: eval.pinned.commit.clone(),
                    current_public_context: eval.captured.current_public_context.clone(),
                    quote,
                },
            )))
        } else {
            Ok(TaskFactoryQuoteResponseV1::Denied(Box::new(
                TaskFactoryQuoteDeniedV1 {
                    schema_revision: 1,
                    context: eval.context_proof.request.context.clone(),
                    read_commit: eval.pinned.commit.clone(),
                    current_public_context: eval.captured.current_public_context.clone(),
                    reason: FactoryQuoteDenialV1::FactoryNotAuthorized,
                    no_action_submitted: true,
                },
            )))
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
    process_private_quote::<FactoryQuoteEndpoint>(service, store, body, before_delivery)
}
