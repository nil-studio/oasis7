//! Stable, dependency-light contracts shared by Oasis7 clients.
//!
//! This package deliberately contains data contracts and pure helpers only. It
//! does not own a world, perform provider I/O, or depend on the server/runtime
//! crate. The first consumers can be migrated independently in later slices.

pub mod auth_field_support;
pub mod bootstrap;
pub mod chain_transfer_wire;
pub mod config;
pub mod formal_projection;
pub mod governance_audit_report;
pub mod orthogonal_response;
pub mod provider;
pub mod runtime_action_auth;
pub mod signing;
pub mod world_service;
pub mod world_service_full_sync;

pub use bootstrap::{
    BootstrapConfig, ChainBootstrapConfig, ClientBootstrapConfig, DEFAULT_CHAIN_NETWORK_TIER,
    DEFAULT_CHAIN_REPLICATION_BOOTSTRAP_PEERS, DEFAULT_CHAIN_WORLD_ID,
    default_chain_replication_bootstrap_peers_csv, default_chain_replication_bootstrap_peers_vec,
};
pub use chain_transfer_wire::{
    ChainFeedbackSubmitRequest, ChainFeedbackSubmitResponse, ChainTransferAccountEntry,
    ChainTransferAccountsResponse, ChainTransferSubmitRequest, ChainTransferSubmitResponse,
    MainTokenWireAmount, TransferLifecycleStatus, decimal_u128_wire,
};
pub use config::{
    AGENT_DECISION_SOURCE_PROVIDER_BACKED, AGENT_EXECUTION_LANE_HEADLESS_AGENT,
    AGENT_EXECUTION_LANE_PLAYER_PARITY, AGENT_PROVIDER_BACKEND_LOCAL_BRIDGE,
    AGENT_PROVIDER_CONTRACT_WORLDSIM_V1, AGENT_PROVIDER_TRANSPORT_LOOPBACK_HTTP,
    AGENT_PROVIDER_TRANSPORT_REMOTE_HTTPS, DEFAULT_AGENT_PROVIDER_CONNECT_TIMEOUT_MS,
    DEFAULT_AGENT_PROVIDER_PROFILE, DEFAULT_AGENT_PROVIDER_URL, ProviderConfig,
    canonical_decision_source, canonical_execution_lane, canonical_provider_backend,
    canonical_provider_contract, canonical_provider_transport,
};
pub use formal_projection::ProjectionRangeMetadata;
pub use provider::{
    ProviderCompatibilityReport, ProviderCompatibilityStatus, ProviderError, ProviderHealth,
    ProviderInfo, ProviderProbe, evaluate_provider_compatibility, provider_phase1_required_actions,
    provider_phase1_required_capabilities,
};
pub use signing::{
    ClientSigningError, MAIN_TOKEN_ACTION_AUTH_PAYLOAD_VERSION,
    MAIN_TOKEN_SIGNING_CHAIN_ID_MAX_LEN, MAIN_TOKEN_TRANSFER_AUTH_SIGNATURE_V2_PREFIX,
    MainTokenActionAuthProof, MainTokenActionAuthScheme, MainTokenActionParticipantSignature,
    MainTokenTransfer, MainTokenTransferRequest, SignedMainTokenTransfer,
    SignedMainTokenTransferRequest, TRANSFER_TX_TYPE_ASSET_TRANSFER, TRANSFER_TX_VERSION_V2,
    VerifiedMainTokenActionAuth, build_main_token_transfer_signing_payload,
    build_signed_main_token_transfer_request, build_transfer_signing_payload,
    main_token_transfer_signing_payload, sign_main_token_transfer,
    sign_main_token_transfer_request, sign_transfer, validate_signing_chain_id,
    verify_main_token_transfer_signature,
};

pub mod world_service_correlation;
pub mod world_service_wire;

pub mod world_service_feedback;

pub mod world_service_read;

pub mod world_read_observation;

pub mod viewer_auth;
pub mod viewer_protocol;

pub mod development_node_config;

pub mod network_tier_manifest;

pub mod chain_pos_defaults;

pub mod rollback_audit_evidence;

pub mod gameplay_actions;

pub mod legacy_world_service;

pub mod legacy_task_results;

pub mod safe_alternative;

pub mod consensus_action_wire;

pub mod orthogonal_control;

pub mod orthogonal_blob_read;

pub mod orthogonal_blob_upload;

#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod action_seed;
