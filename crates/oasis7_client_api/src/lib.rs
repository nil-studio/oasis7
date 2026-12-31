//! Stable, dependency-light contracts shared by Oasis7 clients.
//!
//! This package deliberately contains data contracts and pure helpers only. It
//! does not own a world, perform provider I/O, or depend on the server/runtime
//! crate. The first consumers can be migrated independently in later slices.

pub mod action_builders;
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

pub use chain_transfer_wire::{
    ChainFeedbackSubmitRequest, ChainFeedbackSubmitResponse, ChainTransferAccountEntry,
    ChainTransferAccountsResponse, ChainTransferSubmitRequest, ChainTransferSubmitResponse,
    MainTokenWireAmount, TransferLifecycleStatus, decimal_u128_wire,
};
pub use provider::{
    ProviderCompatibilityReport, ProviderCompatibilityStatus, ProviderError, ProviderHealth,
    ProviderInfo, evaluate_provider_compatibility, provider_phase1_required_actions,
    provider_phase1_required_capabilities,
};
pub use signing::{
    ClientSigningError, MainTokenActionAuthProof, MainTokenActionAuthScheme,
    MainTokenActionParticipantSignature, MainTokenTransfer, VerifiedMainTokenActionAuth,
    build_main_token_transfer_signing_payload, build_signed_main_token_transfer_request,
    sign_main_token_transfer, verify_main_token_transfer_signature,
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

pub use action_builders::{
    MainTokenTransferActionMeta, build_claim_agent_signed_action,
    build_claim_agent_signed_action_with_fee, build_claim_main_token_vesting_action,
    build_claim_main_token_vesting_action_with_fee, build_fund_main_token_treasury_action,
    build_fund_main_token_treasury_action_with_fee, build_transfer_main_token_action,
    build_transfer_main_token_action_with_priority_tip,
};
