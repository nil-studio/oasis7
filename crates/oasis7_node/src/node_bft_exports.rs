//! Public types for the explicitly selected fixed-set engineering BFT path.

pub use crate::execution_hook::{
    NodeBftBuildContextV2, NodeBftExecutionCommitResultV2, NodeBftExecutionConfigV2,
    NodeBftExecutionContextV2, NodeBftExecutionHeadV2,
};
pub use oasis7_bft_protocol::v2::{
    BftBlockV2, BftCommitCertificateV2, BftMessageV2, BftProposalV2, BftScopeV2,
    BftValidatorTransitionRefV2, BftValidatorTransitionV2, BftValidatorV2, BftVoteV2,
};
pub use oasis7_consensus::tendermint_v2::{
    BftHeightProposerScheduleV2, BftSchedulePolicyV2, BftValidatorSetV2,
    VerifiedBftCommitCertificateV2, verify_commit_certificate_token_v2,
};

pub use crate::execution_hook::{
    BFT_MAX_COMMIT_HISTORY_PAGE_ENTRIES_V1, NodeBftBuildContextV1, NodeBftExecutionCommitResultV1,
    NodeBftExecutionConfigV1, NodeBftExecutionContextV1, NodeBftExecutionHeadV1,
    NodeExecutionBootstrap, NodeExecutionCheckpointBlob, NodeExecutionCheckpointBlobRef,
    NodeExecutionCheckpointBundle, NodeExecutionCheckpointDescriptor,
    NodeExecutionCheckpointInstallContext, NodeExecutionCommitContext, NodeExecutionCommitOutcome,
    NodeExecutionCommitResult, NodeExecutionGenesisBootstrap, NodeExecutionHook,
    NodeLocalExecutionContinuation, NodeReplicatedExecutionInputV1,
    PROVIDER_BACKED_BOOTSTRAP_EXECUTION_INPUT_KIND, REPLICATED_EXECUTION_INPUT_ACTION_ID,
    REPLICATED_EXECUTION_INPUT_SUBMITTER, REPLICATED_EXECUTION_INPUT_VERSION,
    bind_replicated_execution_input_action, decode_replicated_execution_input_action,
    validate_replicated_execution_input_actions,
};
pub use crate::node_bft_runtime::{NodeBftConfigV1, NodeBftStatusV1};
pub use crate::node_bft_v2_runtime::NodeBftStatusV2;
pub use oasis7_bft_protocol::{
    BFT_MAX_ACTIONS_CBOR_BYTES_V1, BFT_MAX_COMMIT_HISTORY_CBOR_BYTES_V1,
    BFT_MAX_COMMIT_HISTORY_HEIGHTS_V1, BFT_MAX_IDENTITY_TEXT_BYTES_V1, BFT_PROTOCOL_VERSION_V1,
    BftBlockV1, BftCommitCertificateV1, BftMessageV1, BftProposalHeaderV1, BftProposalV1,
    BftScopeV1, BftValidRoundEvidenceV1, BftVotePhaseV1, BftVoteV1, BftVoteValueV1,
};
pub use oasis7_consensus::tendermint_v1::{
    BFT_MAX_ROUNDS_PER_HEIGHT_V1, BFT_MAX_VALIDATORS_V1, BftConsensusActionV1,
    BftConsensusMachineV1, BftHeightProposerScheduleV1, BftProposalIntentV1, BftProposerPriorityV1,
    BftStepV1, BftTimeoutsV1, BftValidatorSetV1, BftValidatorV1, BftVoteIntentV1,
    VerifiedBftCommitCertificateV1, verify_commit_certificate_token_v1,
};

pub use crate::execution_hook::{
    NodeBftBuildContextV3, NodeBftExecutionCommitResultV3, NodeBftExecutionContextV3,
    NodeBftExecutionHeadV3, NodeBftPrivateCandidateV3,
};
pub use crate::node_bft_v3_runtime::{
    NodeBftObservationV1, NodeBftPaidProposalV3, NodeBftStatusV3,
    successor_rotation::{
        BFT_V3_WINDOW_MAX_COMMITS, BFT_V3_WINDOW_PREPARE_OFFSET,
        BftAuthenticatedSuccessorInstallV1, BftPendingTransitionWindowPinV1,
        BftSealedSuccessorWindowV1, BftSuccessorRotationMachineV1, BftWindowCommittedStepV1,
        BftWindowHeadPinV1, BftWindowRotationPhaseV1, BftWindowSchedulePinV1,
    },
};

pub use crate::node_bft_v3_runtime::private_exchange::{
    NodeBftPeerExecutionStateV3, NodeBftPeerExecutionViewV3, NodeBftPrivateCandidateExchangeV3,
    NodeBftPrivateCandidateFetchV3, NodeBftPrivateFetchKindV3, NodeBftPrivateFetchRequestV3,
    NodeBftSharedExecutionHookV3, NodeBftSharedSignerV3,
};

#[cfg(all(feature = "libp2p", not(target_arch = "wasm32")))]
pub use crate::node_bft_v3_runtime::private_exchange::{
    NodeBftCommittedReadAuthorizationV3, NodeBftCommittedReadCredentialsV3,
    NodeBftLibp2pPrivateCandidateExchangeV3, NodeBftPrivateExchangeConfigV3,
    NodeBftPrivateReadAuthorizationV3, NodeBftPrivateReadGateV3, NodeBftPrivateReadScopeV3,
    decode_bft_v3_private_candidate_package, encode_bft_v3_private_candidate_package,
};

#[cfg(all(feature = "libp2p", not(target_arch = "wasm32")))]
pub use crate::node_bft_v3_runtime::private_exchange::admission_input_client_v2::{
    HeldOriginalAdmissionInputV2, fetch_original_admission_input_v2,
    fetch_original_admission_input_v2_into_cas, fetch_original_admission_input_v2_into_cas_held,
};
#[cfg(all(feature = "libp2p", not(target_arch = "wasm32")))]
pub use crate::node_bft_v3_runtime::private_exchange::admission_input_live_v2::{
    NodeBftOriginalAdmissionNoiseV2, ProtectedOriginalAdmissionAuthorityV2,
    ProtectedOriginalAdmissionContextV2, ProtectedOriginalAdmissionPartsV2,
    ProtectedOriginalAdmissionRetainedAuthorityV2, ProtectedOriginalAdmissionSourceV2,
    ProtectedOriginalResponseChargeV2,
};
#[cfg(all(feature = "libp2p", not(target_arch = "wasm32")))]
pub use crate::node_bft_v3_runtime::private_exchange::admission_input_request_v2::{
    AdmissionBatchReadV2, AdmissionBatchRequestV2, AdmissionInputBoundContextV2,
    VerifiedAdmissionBatchSubjectV2,
};
