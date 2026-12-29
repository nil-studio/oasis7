//! Borrow the signed input through delivery. Only the wire adapter knows its
//! concrete type. The read owner chooses the version, domain and authorization.
use oasis7_agent_api::world_cognition::RuntimeCognitionBaseBindingV1;
use oasis7_agent_api::world_quote::{NativeBuiltinFactoryQuote, NativeBuiltinRecipeQuote};
use oasis7_client_api::world_service::private_task_routes::{
    TASK_FACTORY_QUOTE_PATH, TASK_RECIPE_QUOTE_PATH,
};
use oasis7_client_api::world_service::{
    CommitRef, SignedReadRequest,
    task_context::{TaskContextGetV1, TaskPublicContextV1},
};

pub mod wire;

#[derive(Clone, Copy)]
pub enum Target<'a> {
    Factory {
        id: &'a str,
        site: &'a str,
        kind: &'a str,
    },
    Recipe {
        id: &'a str,
        recipe: &'a str,
        batches: u32,
    },
}

pub enum Outcome {
    Factory(Box<NativeBuiltinFactoryQuote>),
    Recipe(Box<NativeBuiltinRecipeQuote>),
    Denied,
}

impl Target<'_> {
    pub fn path(self) -> &'static str {
        match self {
            Self::Factory { .. } => TASK_FACTORY_QUOTE_PATH,
            Self::Recipe { .. } => TASK_RECIPE_QUOTE_PATH,
        }
    }
}

/// Native startup binds both protocols once. A service only receives the
/// decoder for its own route. Neither callback accepts authority or storage.
#[derive(Clone, Copy)]
pub struct Decoders {
    pub ordinary: OrdinaryDecoder,
    #[cfg(unix)]
    pub formal: formal::Decoder,
}

pub type OrdinaryDecoder = fn(&str, &[u8]) -> Result<Box<dyn Selection>, String>;

pub type ContextProof = SignedReadRequest<TaskContextGetV1>;
pub type Payload = Box<dyn erased_serde::Serialize>;

pub struct Binding<'a> {
    pub subject: &'a str,
    pub context: &'a ContextProof,
    pub base: &'a RuntimeCognitionBaseBindingV1,
    pub target: Target<'a>,
}

pub enum Delivery {
    Ordinary,
    #[cfg(unix)]
    Formal,
}

pub struct Evidence<'a> {
    pub delivery: Delivery,
    pub commit: &'a CommitRef,
    pub public: TaskPublicContextV1,
    pub outcome: Outcome,
}

/// Only a signed, typed request can supply its binding and validate its reply.
/// Serialize the original value directly, including when computing the digest.
pub trait Selection: erased_serde::Serialize {
    fn binding(&self) -> Binding<'_>;
    fn render(&self, evidence: Evidence<'_>) -> Result<Payload, String>;
}
erased_serde::serialize_trait_object!(Selection);

#[cfg(unix)]
pub mod formal {
    use super::{ContextProof, Selection};
    use oasis7_client_api::world_service::participant_discovery::{
        ParticipantOwnerControlResponseV1, ParticipantOwnerViewRequestV1,
        formal_owner_authority::FormalGoalSnapshotV1,
    };

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Query<T> {
        pub access: ParticipantOwnerViewRequestV1,
        pub request: T,
    }

    pub type Decoder = fn(&[u8]) -> Result<Query<Box<dyn Request>>, String>;

    pub enum Operation<'a> {
        Industry,
        Context(&'a ContextProof),
        Selected(Box<dyn Selection + 'a>),
    }

    pub trait Request: erased_serde::Serialize {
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
