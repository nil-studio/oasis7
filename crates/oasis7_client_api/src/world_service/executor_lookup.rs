//! Current task access and the original authenticated lookup only.
//! Executor control operations belong to the gateway.
use super::{ReadWorldViewRequest, SignedReadRequest};
use crate::world_service_wire::AuthenticatedLookup;
use oasis7_agent_api::game::GameTaskFenceV1;
use serde::{Deserialize, Serialize};

pub const EXECUTOR_LOOKUP_PATH: &str = "/v1/world/executor-lookup";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryExecutorLookupRequestV1 {
    pub access: EntryExecutorAccessV1,
    pub lookup: AuthenticatedLookup,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryExecutorAccessV1 {
    pub read: SignedReadRequest<ReadWorldViewRequest>,
    pub fence: GameTaskFenceV1,
}
