//! Pure World Service profile traits and typed wire envelopes.
use crate::formal_read::FormalReadProjection;
use oasis7_client_api::legacy_world_service as provider;
use oasis7_client_api::world_service::*;
use serde::{Serialize, de::DeserializeOwned};

/// Borrowed fields of the original signed scheduler request. The profile
/// interprets its own payload. The SDK checks the identity against the proof.
pub struct TerminalPrefixRef<'a> {
    pub agent_id: &'a str,
    pub writer_public_key: &'a str,
    pub delegation_generation: u64,
    pub request: &'a oasis7_agent_api::ContinuousAgentRequestContextV1,
}

pub trait ClientWorldProfile: Clone + std::fmt::Debug {
    type Projection: FormalReadProjection;
    type Chat: Serialize + DeserializeOwned + Clone + PartialEq + std::fmt::Debug;
    type Scheduler: Serialize + DeserializeOwned + Clone + PartialEq + std::fmt::Debug;
    /// Only profiles with a typed ProviderPrefix may opt in to terminal recovery.
    fn terminal_prefix(_original: &Payload<Self>) -> Option<TerminalPrefixRef<'_>> {
        None
    }
    fn derive_correlation(
        world: WorldIdentity,
        payload: &Payload<Self>,
    ) -> Result<RequestCorrelation, String>;
    fn validate_captured_task_context(
        context: &oasis7_client_api::world_service::task_context::CapturedTaskContextV1<
            Self::Chat,
            Self::Scheduler,
        >,
        original: &SignedReadRequest<
            oasis7_client_api::world_service::task_context::TaskContextGetV1,
        >,
    ) -> Result<(), String>;

    /// Validate the request identity and receipt of a decoded retained result.
    /// A profile without replay support must reject it. Inclusion and audience
    /// checks are separate and remain mandatory for the caller.
    fn validate_retained_result(
        key: &str,
        result: &CanonicalIntentResultV1<Self>,
    ) -> Result<(), String>;
}

/// Opt this exact projection codec into the published Provider wire contract.
/// This selects request types and their original identity checks. It grants
/// neither read authority nor access to a lease or a terminal result.
/// Implementing FormalReadProjection alone never opts a reader in.
///
/// ```compile_fail
/// use oasis7_game_client::task_original_view::OriginalTaskReadProjectionV1;
/// use oasis7_game_client::world_service_client::ProviderProjection;
/// fn provider<P: ProviderProjection>() {}
/// provider::<OriginalTaskReadProjectionV1>();
/// ```
pub trait ProviderProjection: FormalReadProjection {}

impl ProviderProjection for crate::read_projection::WorldReadProjectionV1 {}

impl<P: ProviderProjection> ClientWorldProfile for P {
    type Projection = Self;
    type Chat = oasis7_proto::viewer::AgentChatRequest;
    type Scheduler = provider::SchedulerIntentV1;
    fn terminal_prefix(
        original: &provider::WorldServicePayloadV1,
    ) -> Option<TerminalPrefixRef<'_>> {
        let provider::WorldServicePayloadV1::Scheduler(signed) = original else {
            return None;
        };
        let provider::SchedulerOperationV1::ProviderPrefix { request, .. } =
            &signed.request.operation
        else {
            return None;
        };
        Some(TerminalPrefixRef {
            agent_id: &signed.request.agent_id,
            writer_public_key: &signed.subject_public_key,
            delegation_generation: signed.request.delegation_generation,
            request,
        })
    }
    fn derive_correlation(
        world: WorldIdentity,
        payload: &provider::WorldServicePayloadV1,
    ) -> Result<RequestCorrelation, String> {
        provider::derive_correlation(world, payload)
    }
    fn validate_retained_result(
        key: &str,
        result: &provider::CanonicalIntentResultV1,
    ) -> Result<(), String> {
        provider::validate_canonical_result_fields(key, result)
    }
    fn validate_captured_task_context(
        context: &task_context::CapturedTaskContextV1<Self::Chat, Self::Scheduler>,
        original: &SignedReadRequest<task_context::TaskContextGetV1>,
    ) -> Result<(), String> {
        context.validate_against(original)
    }
}

pub type Payload<H> = oasis7_client_api::world_service_wire::WorldServicePayloadV1<
    <H as ClientWorldProfile>::Chat,
    <H as ClientWorldProfile>::Scheduler,
>;
pub type AuthenticatedLookup<H> = oasis7_client_api::world_service_wire::AuthenticatedLookup<
    <H as ClientWorldProfile>::Chat,
    <H as ClientWorldProfile>::Scheduler,
>;
pub type CanonicalIntentResultV1<H> =
    oasis7_client_api::world_service_wire::CanonicalIntentResultV1<
        <H as ClientWorldProfile>::Chat,
        <H as ClientWorldProfile>::Scheduler,
    >;
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct FormalAuthenticatedLookupV1<C, S> {
    pub schema_version: u32,
    pub lookup: oasis7_client_api::world_service_wire::AuthenticatedLookup<C, S>,
    pub read: SignedReadRequest<ReadWorldViewRequest>,
}
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct FormalAuthenticatedChangesV1 {
    pub schema_version: u32,
    pub cursor: FormalBusinessChangesCursorV1,
    pub max_items: u32,
    pub max_bytes: u64,
    pub read: SignedReadRequest<ReadWorldViewRequest>,
}
