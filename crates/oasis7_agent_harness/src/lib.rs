//! Portable provider execution and cognition algorithms.
//!
//! This crate deliberately depends on the shared `oasis7_agent_api` contracts,
//! not on the Oasis7 application, Runtime, World, or kernel implementation.
//! Runtime-owned leases, receipts, durable continuation state, and any World
//! effects cross this boundary only through host-supplied opaque values and
//! callbacks.

/// Shared portable budget contract; transport stays native.
pub use oasis7_agent_api::BudgetContractV1;

mod actor;
mod authority;
mod cognition;
mod continuation;
pub mod feedback_recovery;
pub mod llm_defaults;
pub mod llm_prompt_assembly;
mod memory;
mod model_provider;
mod provider;
mod turn_engine;

pub use actor::{
    AsyncAgentRunner, AsyncAgentRunnerError, AsyncAgentTurnOutcome, AsyncTurnFeedback, AsyncTurnId,
    AsyncTurnLifecycle, AsyncWorldEffect, CompatibilityDecisionProvider, CompatibilityTurnOutcome,
    CompatibilityTurnRequest, TurnHandoff, TurnHandoffDispatch,
};
pub use authority::{RuntimeAuthority, ScopedFeedbackHistoryAuthority};
pub use cognition::{AgentCognitionStore, FeedbackHistoryLineage, FeedbackHistoryProjection};
pub use continuation::{
    ContinuationAuthorityContextV1, ContinuationBudgetProgressV1, ContinuationHandle,
    ContinuationHarness, ContinuationHostProjection, ContinuationInvalidationReason,
    ContinuationProjectionV1, ContinuationStatusProjectionV1, RuntimeContinuationStatusV1,
};
pub use feedback_recovery::FinalityBindingV1;
pub use memory::{
    GoalSnapshotInputV1, GoalSnapshotProjector, MemoryCorrectionV1, MemoryWriteIntentPolicyV1,
    MemoryWritePolicyContextV1, MemoryWritePolicyOutcome, MemoryWriteStore,
    NormalizedMemoryWriteIntentV1,
};
pub use model_provider::{
    ModelProvider, ModelProviderError, ModelProviderHistory, ModelProviderRequest,
    ModelProviderResponse, ModelProviderTool, ModelProviderToolCall, ModelProviderToolResult,
    ModelProviderTrace, ModelProviderTraceEntry, ModelProviderTurn, ModelProviderUsage,
};
pub use provider::{
    COGNITION_LEGACY_RESPONSE_DIGEST_DOMAIN, COGNITION_RESPONSE_DIGEST_DOMAIN,
    CognitionResponseDigestDisposition, DecisionProvider, DecisionProviderError,
    classify_cognition_response_digest, cognition_legacy_response_digest,
    cognition_response_digest, validate_response_artifact_identity,
};
pub use turn_engine::{
    MemoryProjectionReport, RuntimeReadbackProof, TurnEngine, TurnEngineError, TurnEngineEvent,
    TurnEnginePhase, TurnRequest,
};

#[cfg(all(feature = "native-task-sdk", not(target_arch = "wasm32")))]
mod native_task;
#[cfg(all(feature = "native-task-sdk", not(target_arch = "wasm32")))]
pub use native_task::{
    NativeTaskContext, NativeTaskControl, NativeTaskHost, NativeTaskModelFailure,
    NativeTaskPreparation, NativeTaskRecovery, NativeTaskRunConfig, NativeTaskRunReport,
    NativeTaskRunner, NativeTaskStopReason, NativeTaskTool, NativeTaskToolResult,
    SdkNativeTaskHost,
};
