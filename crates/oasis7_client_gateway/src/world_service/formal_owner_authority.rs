//! Formal read requests that can carry an industrial quote.
use super::{ParticipantOwnerControlResponseV1, ParticipantOwnerViewRequestV1};
use crate::world_service::SignedReadRequest;
use crate::world_service::{
    task_context::{TaskContextGetV1, verify_get},
    task_factory_quote::{TaskFactoryQuoteRequestV1, verify_factory_quote_request},
    task_recipe_quote::{TaskRecipeQuoteRequestV1, verify_recipe_quote_request},
};
pub use oasis7_client_api::world_service::participant_discovery::formal_owner_authority::*;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FormalTaskReadV1 {
    pub scope: FormalGoalSnapshotV1,
    pub operation: TaskReadOperationV1,
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "kind",
    content = "request",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum TaskReadOperationV1 {
    Industry,
    Context(Box<SignedReadRequest<TaskContextGetV1>>),
    Factory(Box<SignedReadRequest<TaskFactoryQuoteRequestV1>>),
    Recipe(Box<SignedReadRequest<TaskRecipeQuoteRequestV1>>),
}

impl FormalTaskReadV1 {
    pub fn validate_against(
        &self,
        access: &ParticipantOwnerViewRequestV1,
        observed: &ParticipantOwnerControlResponseV1,
    ) -> Result<(), String> {
        self.scope.validate_against(access, observed)?;
        let proof = match &self.operation {
            TaskReadOperationV1::Industry => return Ok(()),
            TaskReadOperationV1::Context(q) => {
                verify_get(q)?;
                q.as_ref()
            }
            TaskReadOperationV1::Factory(q) => {
                verify_factory_quote_request(q)?;
                &q.request.context_proof
            }
            TaskReadOperationV1::Recipe(q) => {
                verify_recipe_quote_request(q)?;
                &q.request.context_proof
            }
        };
        let snapshot = &self.scope.snapshot;
        if proof.subject_public_key != snapshot.subject_public_key
            || proof.request.context.fence != snapshot.request.fence
            || proof.request.context.authority_mode != snapshot.request.authority_mode
        {
            return Err("executor context differs from owner scope".into());
        }
        Ok(())
    }
}
