//! Task-fenced execution transport; contains no owner-control operation.
use super::{
    task_context::*, task_factory_quote::TaskFactoryQuoteRequestV1,
    task_recipe_quote::TaskRecipeQuoteRequestV1, *,
};
use crate::world_service_wire::{AuthenticatedLookup, WorldServicePayloadV1};
pub use oasis7_client_api::world_service::executor_lookup::{
    EXECUTOR_LOOKUP_PATH, EntryExecutorAccessV1, EntryExecutorLookupRequestV1,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryExecutorControlRequestV1 {
    pub access: EntryExecutorAccessV1,
    pub operation: EntryExecutorOperationV1,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "request",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum EntryExecutorOperationV1 {
    Describe(SignedReadRequest<DescribeWorldRequest>),
    ReadView(SignedReadRequest<ReadWorldViewRequest>),
    Submit(SubmitIntentRequest<WorldServicePayloadV1>),
    Lookup(AuthenticatedLookup),
    PrepareContext(SignedReadRequest<TaskContextPrepareV1>),
    ReadContext(SignedReadRequest<TaskContextGetV1>),
    GoalSnapshot(SignedReadRequest<TaskGoalSnapshotRequestV1>),
    RecipeQuote(SignedReadRequest<TaskRecipeQuoteRequestV1>),
    FactoryQuote(SignedReadRequest<TaskFactoryQuoteRequestV1>),
    ReadLiveContext(TaskContextLiveReadV1),
    PrepareContextAttestedV2(
        Box<super::task_context_projection::TaskContextPrepareAttestationRequestV2>,
    ),
    ReadContextAttestedV2(Box<super::task_context_projection::TaskContextGetAttestationRequestV2>),
    ReadMoveProjectionV2(Box<super::task_context_projection::TaskContextMoveProjectionRequestV2>),
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_client_api::world_service::executor_lookup as lookup;
    use std::any::TypeId;

    #[test]
    fn executor_lookup_preserves_wire_identity_and_excludes_control_fields() {
        assert_eq!(EXECUTOR_LOOKUP_PATH, "/v1/world/executor-lookup");
        assert_eq!(
            TypeId::of::<EntryExecutorLookupRequestV1>(),
            TypeId::of::<lookup::EntryExecutorLookupRequestV1>()
        );
        assert_eq!(
            TypeId::of::<EntryExecutorAccessV1>(),
            TypeId::of::<lookup::EntryExecutorAccessV1>()
        );
        for result in [
            serde_json::from_str::<EntryExecutorLookupRequestV1>(r#"{"operation":null}"#).err(),
            serde_json::from_str::<EntryExecutorAccessV1>(r#"{"operation":null}"#).err(),
        ] {
            assert!(result.is_some_and(|e| e.to_string().contains("unknown field")));
        }
    }
}
