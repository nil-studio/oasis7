//! Borrow the signed input through delivery. Only the wire adapter knows its
//! concrete type. The read owner chooses the version, domain and authorization.
use oasis7_client_api::world_service::{
    CommitRef, SignedReadRequest,
    task_context::{TaskContextGetV1, TaskPublicContextV1},
};
use oasis7_runtime::RuntimeCognitionBaseBindingV1;

#[path = "task_read_selection.rs"]
mod selection;
pub(crate) use selection::{Outcome, Target};

/// Native startup binds both protocols once. A service only receives the
/// decoder for its own route. Neither callback accepts authority or storage.
#[derive(Clone, Copy)]
pub(crate) struct Decoders {
    pub ordinary: OrdinaryDecoder,
    #[cfg(unix)]
    pub formal: formal::Decoder,
}

pub(crate) type OrdinaryDecoder = fn(&str, &[u8]) -> Result<Box<dyn Selection>, String>;

pub(crate) type ContextProof = SignedReadRequest<TaskContextGetV1>;
pub(crate) type Payload = Box<dyn erased_serde::Serialize>;

pub(crate) struct Binding<'a> {
    pub subject: &'a str,
    pub context: &'a ContextProof,
    pub base: &'a RuntimeCognitionBaseBindingV1,
    pub target: Target<'a>,
}

pub(crate) enum Delivery {
    Ordinary,
    #[cfg(unix)]
    Formal,
}

pub(crate) struct Evidence<'a> {
    pub delivery: Delivery,
    pub commit: &'a CommitRef,
    pub public: TaskPublicContextV1,
    pub outcome: Outcome,
}

/// Only a signed, typed request can supply its binding and validate its reply.
/// Serialize the original value directly, including when computing the digest.
pub(crate) trait Selection: erased_serde::Serialize {
    fn binding(&self) -> Binding<'_>;
    fn render(&self, evidence: Evidence<'_>) -> Result<Payload, String>;
}
erased_serde::serialize_trait_object!(Selection);

#[cfg(unix)]
pub(crate) mod formal {
    use super::{ContextProof, Selection};
    use oasis7_client_api::world_service::participant_discovery::{
        ParticipantOwnerControlResponseV1, ParticipantOwnerViewRequestV1,
        formal_owner_authority::FormalGoalSnapshotV1,
    };

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Query<T> {
        pub access: ParticipantOwnerViewRequestV1,
        pub request: T,
    }

    pub(crate) type Decoder = fn(&[u8]) -> Result<Query<Box<dyn Request>>, String>;

    pub(crate) enum Operation<'a> {
        Industry,
        Context(&'a ContextProof),
        Selected(Box<dyn Selection + 'a>),
    }

    pub(crate) trait Request: erased_serde::Serialize {
        fn validate_against(
            &self,
            access: &ParticipantOwnerViewRequestV1,
            observed: &ParticipantOwnerControlResponseV1,
        ) -> Result<(), String>;
        fn scope(&self) -> &FormalGoalSnapshotV1;
        fn operation(&self) -> Operation<'_>;
    }
    erased_serde::serialize_trait_object!(Request);
}
