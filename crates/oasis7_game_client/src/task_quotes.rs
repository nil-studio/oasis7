//! Quote operations belong to the business SDK, outside the shared proof reader.
use crate::WorldServiceClientError;
use crate::world_service_client::{ClientWorldProfile, RemoteWorldServiceClient};
use oasis7_agent_api::game::GameTaskFenceV1;
use oasis7_client_api::world_service::task_context::{
    MAX_PRIVATE_CONTEXT_BYTES, verify_private_reply,
};
use oasis7_client_api::world_service::task_factory_quote::{
    TASK_FACTORY_QUOTE_PATH, TaskFactoryQuoteRequestV1, TaskFactoryQuoteV1,
    verify_factory_quote_request,
};
use oasis7_client_api::world_service::task_recipe_quote::{
    TASK_RECIPE_QUOTE_PATH, TaskRecipeQuoteRequestV1, TaskRecipeQuoteV1,
    verify_recipe_quote_request,
};
use oasis7_client_api::world_service::{SignedReadRequest, SignedServiceResponse, WorldIdentity};
use serde::{Serialize, de::DeserializeOwned};

/// Import this trait to request signed quotes on an existing service client.
/// Both operations use the original private transport and its pinned reader.
pub trait TaskQuoteClient {
    fn quote_task_recipe(
        &self,
        original: &SignedReadRequest<TaskRecipeQuoteRequestV1>,
    ) -> Result<TaskRecipeQuoteV1, WorldServiceClientError>;

    fn quote_task_factory(
        &self,
        original: &SignedReadRequest<TaskFactoryQuoteRequestV1>,
    ) -> Result<TaskFactoryQuoteV1, WorldServiceClientError>;
}

fn private_quote<H: ClientWorldProfile, Req: Serialize, Resp: Serialize + DeserializeOwned>(
    client: &RemoteWorldServiceClient<H>,
    path: &str,
    original: &SignedReadRequest<Req>,
    verify_request: fn(&SignedReadRequest<Req>) -> Result<(), String>,
    fence_of: fn(&Req) -> &GameTaskFenceV1,
    validate_payload: fn(&Resp, &SignedReadRequest<Req>) -> Result<(), String>,
) -> Result<Resp, WorldServiceClientError> {
    // Never return a private verification failure or payload in diagnostics.
    let unverified =
        |_| WorldServiceClientError::Assurance("private task response not verified".into());
    verify_request(original).map_err(unverified)?;
    let fence = fence_of(&original.request);
    client.private_scope(
        &WorldIdentity {
            world_id: fence.world_id.clone(),
            genesis_digest: fence.genesis_digest.clone(),
        },
        &fence.agent_id,
    )?;
    let response: SignedServiceResponse<Resp> =
        client.private_call_bounded(path, original, MAX_PRIVATE_CONTEXT_BYTES)?;
    verify_private_reply(
        path,
        original,
        &response,
        &client.config().trusted_service_public_key,
    )
    .map_err(unverified)?;
    validate_payload(&response.payload, original).map_err(unverified)?;
    Ok(response.payload)
}

impl<H: ClientWorldProfile> TaskQuoteClient for RemoteWorldServiceClient<H> {
    fn quote_task_recipe(
        &self,
        original: &SignedReadRequest<TaskRecipeQuoteRequestV1>,
    ) -> Result<TaskRecipeQuoteV1, WorldServiceClientError> {
        private_quote(
            self,
            TASK_RECIPE_QUOTE_PATH,
            original,
            verify_recipe_quote_request,
            |request| &request.context_proof.request.context.fence,
            TaskRecipeQuoteV1::validate_against,
        )
    }

    fn quote_task_factory(
        &self,
        original: &SignedReadRequest<TaskFactoryQuoteRequestV1>,
    ) -> Result<TaskFactoryQuoteV1, WorldServiceClientError> {
        private_quote(
            self,
            TASK_FACTORY_QUOTE_PATH,
            original,
            verify_factory_quote_request,
            |request| &request.context_proof.request.context.fence,
            TaskFactoryQuoteV1::validate_against,
        )
    }
}
