//! Confidential task input over the bounded private transport.
use super::*;
use oasis7_agent_api::game::GameTaskFenceV1;
use oasis7_client_api::world_service::task_context::*;
use oasis7_client_gateway::world_service::task_factory_quote::{
    TASK_FACTORY_QUOTE_PATH, TaskFactoryQuoteRequestV1, TaskFactoryQuoteV1,
    verify_factory_quote_request,
};
use oasis7_client_gateway::world_service::task_recipe_quote::{
    TASK_RECIPE_QUOTE_PATH, TaskRecipeQuoteRequestV1, TaskRecipeQuoteV1,
    verify_recipe_quote_request,
};

/// Uniform confidential-channel verification error so private task payload
/// mismatches never leak sensitive details into client error messages.
fn unverified_private_task_response() -> WorldServiceClientError {
    WorldServiceClientError::Assurance("private task response not verified".into())
}

impl<H: ClientWorldProfile> RemoteWorldServiceClient<H> {
    fn task_scope(&self, fence: &GameTaskFenceV1) -> Result<(), WorldServiceClientError> {
        self.private_scope(
            &WorldIdentity {
                world_id: fence.world_id.clone(),
                genesis_digest: fence.genesis_digest.clone(),
            },
            &fence.agent_id,
        )
    }

    fn private_task_call<Req, Resp>(
        &self,
        path: &str,
        original: &SignedReadRequest<Req>,
        verify_request: fn(&SignedReadRequest<Req>) -> Result<(), String>,
        fence_of: fn(&Req) -> &GameTaskFenceV1,
        validate_payload: fn(&Resp, &SignedReadRequest<Req>) -> Result<(), String>,
    ) -> Result<Resp, WorldServiceClientError>
    where
        Req: Serialize,
        Resp: Serialize + DeserializeOwned,
    {
        verify_request(original).map_err(|_| unverified_private_task_response())?;
        self.task_scope(fence_of(&original.request))?;
        let response: SignedServiceResponse<Resp> =
            self.private_call_bounded(path, original, MAX_PRIVATE_CONTEXT_BYTES)?;
        verify_private_reply(
            path,
            original,
            &response,
            &self.reader.config.trusted_service_public_key,
        )
        .map_err(|_| unverified_private_task_response())?;
        validate_payload(&response.payload, original)
            .map_err(|_| unverified_private_task_response())?;
        Ok(response.payload)
    }

    pub fn prepare_task_context(
        &self,
        original: &SignedReadRequest<TaskContextPrepareV1>,
    ) -> Result<PreparedTaskContextV1, WorldServiceClientError> {
        self.private_task_call(
            TASK_CONTEXT_PREPARE_PATH,
            original,
            verify_prepare,
            |request| &request.fence,
            PreparedTaskContextV1::validate_against,
        )
    }

    pub fn read_task_context(
        &self,
        original: &SignedReadRequest<TaskContextGetV1>,
    ) -> Result<CapturedTaskContextV1<H::Chat, H::Scheduler>, WorldServiceClientError> {
        self.private_task_call(
            TASK_CONTEXT_READ_PATH,
            original,
            verify_get,
            |request| &request.context.fence,
            H::validate_captured_task_context,
        )
    }

    pub fn read_task_goal_snapshot(
        &self,
        original: &SignedReadRequest<TaskGoalSnapshotRequestV1>,
    ) -> Result<GoalExecutionSnapshotV1, WorldServiceClientError> {
        self.private_task_call(
            TASK_SNAPSHOT_PATH,
            original,
            verify_snapshot_request,
            |request| &request.fence,
            |payload, req| {
                if payload.authority_mode()? != req.request.authority_mode {
                    return Err(String::new());
                }
                payload.validate()?;
                if GameTaskFenceV1::from_control(&payload.control) != req.request.fence {
                    return Err(String::new());
                }
                Ok(())
            },
        )
    }

    pub fn quote_task_recipe(
        &self,
        original: &SignedReadRequest<TaskRecipeQuoteRequestV1>,
    ) -> Result<TaskRecipeQuoteV1, WorldServiceClientError> {
        self.private_task_call(
            TASK_RECIPE_QUOTE_PATH,
            original,
            verify_recipe_quote_request,
            |request| &request.context_proof.request.context.fence,
            TaskRecipeQuoteV1::validate_against,
        )
    }

    pub fn quote_task_factory(
        &self,
        original: &SignedReadRequest<TaskFactoryQuoteRequestV1>,
    ) -> Result<TaskFactoryQuoteV1, WorldServiceClientError> {
        self.private_task_call(
            TASK_FACTORY_QUOTE_PATH,
            original,
            verify_factory_quote_request,
            |request| &request.context_proof.request.context.fence,
            TaskFactoryQuoteV1::validate_against,
        )
    }
}
