//! Bottom-closed world-state records, domain events, retained-history views, governance, token, manifest, capability, and service admission types.

pub mod agent_state;

#[cfg(not(target_arch = "wasm32"))]
pub mod agent_cell;
#[cfg(not(target_arch = "wasm32"))]
pub mod agent_claim_event_builder;
#[cfg(not(target_arch = "wasm32"))]
pub mod agent_claims;
#[cfg(not(target_arch = "wasm32"))]
pub mod audit;
#[cfg(not(target_arch = "wasm32"))]
pub mod capability_authorization;
#[cfg(not(target_arch = "wasm32"))]
pub mod consensus {
    pub use oasis7_world_state_control::consensus::{
        DEFAULT_TICK_CONSENSUS_AUTHORITY_SOURCE, RuntimeCommittedTickContext,
        TICK_BLOCK_HEADER_SCHEMA_V1, TICK_BLOCK_HEADER_SCHEMA_V2, TickBlock, TickBlockHeader,
        TickCertificate, TickConsensusDriftReport, TickConsensusRecord,
        TickConsensusRejectionAuditEvent, TickConsensusSubmissionRole, TickExecutionDigest,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod control_page_cbor {
    pub use oasis7_world_state_control::control_page_cbor::{ControlPageContext, ControlPageError};
}
#[cfg(not(target_arch = "wasm32"))]
pub mod durable_effect_outbox;
#[cfg(not(target_arch = "wasm32"))]
pub mod effect;
#[cfg(not(target_arch = "wasm32"))]
pub mod error {
    pub use oasis7_world_state_control::error::{RetainedHistoryReadError, WorldError};
}
#[cfg(not(target_arch = "wasm32"))]
pub mod events;
#[cfg(not(target_arch = "wasm32"))]
pub mod formal_retained_history;
#[cfg(not(target_arch = "wasm32"))]
pub mod gameplay_state;
#[cfg(not(target_arch = "wasm32"))]
pub mod governance;
#[cfg(not(target_arch = "wasm32"))]
pub mod industry_records;
#[cfg(not(target_arch = "wasm32"))]
pub mod institution_escrow;
#[cfg(not(target_arch = "wasm32"))]
pub mod main_token;
#[cfg(not(target_arch = "wasm32"))]
pub mod main_token_account;
#[cfg(not(target_arch = "wasm32"))]
pub mod main_token_fee;
#[cfg(not(target_arch = "wasm32"))]
pub mod manifest;
#[cfg(not(target_arch = "wasm32"))]
pub mod modules;
#[cfg(not(target_arch = "wasm32"))]
pub mod node_points {
    pub use oasis7_agent_api::world_action::{EpochSettlementReport, NodeSettlement};
}
#[cfg(not(target_arch = "wasm32"))]
pub mod policy;
#[cfg(not(target_arch = "wasm32"))]
pub mod reward_asset;
#[cfg(not(target_arch = "wasm32"))]
pub mod rollback_records;
#[cfg(not(target_arch = "wasm32"))]
pub mod rules;
#[cfg(not(target_arch = "wasm32"))]
pub mod service_admission;
#[cfg(not(target_arch = "wasm32"))]
pub mod session_delegation {
    pub use oasis7_world_state_control::session_delegation::{
        AuthorityOutcome, PaidSessionAuthorityStep, PreparedSessionRegistryInstall,
        ReadySessionRegistryInstall, SessionActorInstallAllocations, SessionAuthorityChange,
        SessionAuthorityError, SessionAuthorityOriginal, SessionAuthorityPrefix,
        SessionAuthorityView, SessionDelegationRegistry, SessionDelegationRow,
        SessionHistoryInstallAllocations, SessionProofInstallAllocation, SessionQuotaSpend,
        SessionRegistryCommitment, SessionRegistryInstallAllocations, SessionRevocationRecord,
        prepare_registry_commitment,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod starter_sybil_attestation;
#[cfg(not(target_arch = "wasm32"))]
pub mod task_terminal_v2;
#[cfg(not(target_arch = "wasm32"))]
pub mod types {
    pub use oasis7_agent_api::world_action::MaterialLedgerId;

    pub type WorldTime = u64;
    pub type WorldEventId = u64;
    pub type ActionId = u64;
    pub type IntentSeq = u64;
    pub type ProposalId = u64;
    pub type PatchPath = Vec<String>;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod util {
    pub use oasis7_world_state_control::util::{
        JsonHashWorkErrorV1, atomic_write_bytes_to_path, atomic_write_json_to_path,
        deserialize_btreemap_u64_keys, hash_json, hash_json_with_work_v1,
        measure_json_with_work_v1, read_json_from_path, sha256_hex, sync_directory,
        to_canonical_cbor, write_json_to_path,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod world_event;

#[cfg(not(target_arch = "wasm32"))]
pub use agent_cell::*;
#[cfg(not(target_arch = "wasm32"))]
pub use agent_claim_event_builder::*;
#[cfg(not(target_arch = "wasm32"))]
pub use agent_claims::*;
#[cfg(not(target_arch = "wasm32"))]
pub use agent_state::*;
#[cfg(not(target_arch = "wasm32"))]
pub use audit::*;
#[cfg(not(target_arch = "wasm32"))]
pub use capability_authorization::*;
#[cfg(not(target_arch = "wasm32"))]
pub use consensus::*;
#[cfg(not(target_arch = "wasm32"))]
pub use durable_effect_outbox::*;
#[cfg(not(target_arch = "wasm32"))]
pub use effect::*;
#[cfg(not(target_arch = "wasm32"))]
pub use error::*;
#[cfg(not(target_arch = "wasm32"))]
pub use events::*;
#[cfg(not(target_arch = "wasm32"))]
pub use formal_retained_history::*;
#[cfg(not(target_arch = "wasm32"))]
pub use gameplay_state::*;
#[cfg(not(target_arch = "wasm32"))]
pub use governance::*;
#[cfg(not(target_arch = "wasm32"))]
pub use industry_records::*;
#[cfg(not(target_arch = "wasm32"))]
pub use institution_escrow::*;
#[cfg(not(target_arch = "wasm32"))]
pub use main_token::*;
#[cfg(not(target_arch = "wasm32"))]
pub use manifest::*;
#[cfg(not(target_arch = "wasm32"))]
pub use modules::*;
#[cfg(not(target_arch = "wasm32"))]
pub use node_points::*;
#[cfg(not(target_arch = "wasm32"))]
pub use policy::*;
#[cfg(not(target_arch = "wasm32"))]
pub use reward_asset::*;
#[cfg(not(target_arch = "wasm32"))]
pub use rollback_records::*;
#[cfg(not(target_arch = "wasm32"))]
pub use rules::*;
#[cfg(not(target_arch = "wasm32"))]
pub use task_terminal_v2::{
    TaskTerminalIndexV2, TaskTerminalRecordV2, TaskTerminalValidationError,
};
#[cfg(not(target_arch = "wasm32"))]
pub use types::*;
#[cfg(not(target_arch = "wasm32"))]
pub use world_event::*;
