//! Consensus-focused facade for distributed runtime capabilities.

pub mod authority_commit_verifier;
pub mod formal_bft_payload_v3;
#[cfg(test)]
mod mempool;
pub mod node_consensus_action;
pub mod node_consensus_error;
pub mod node_consensus_message;
pub mod node_consensus_signature;
#[path = "node_pos.rs"]
mod node_pos_core;
pub mod normal_tick_input;
mod pos;
pub mod private_actions_budget_v3;
pub mod replicated_execution_input;
#[cfg(test)]
mod sequencer_mainloop;
pub mod tendermint_v3;

use oasis7_consensus_tendermint::vote_tally;
pub use oasis7_consensus_tendermint::{tendermint_v1, tendermint_v2};

pub(crate) use oasis7_consensus_membership::{distributed, distributed_dht, error, util};
#[cfg(test)]
use oasis7_consensus_membership::{ed25519_signer_policy, lease, signature};

pub mod distributed_pos_consensus {
    pub use super::pos::{
        POS_CONSENSUS_SNAPSHOT_VERSION, PosAttestation, PosConsensus, PosConsensusConfig,
        PosConsensusDecision, PosConsensusStatus, PosHeadRecord, PosValidator,
        attest_world_head_with_pos, decide_pos_status, propose_world_head_with_pos,
    };
}

pub mod node_pos {
    pub use super::node_pos_core::*;
}

pub use authority_commit_verifier::{
    AuthorityCommitProof, AuthorityCommitReject, AuthorityCommitVerifier,
    BftV3AuthorityCommitVerifier, CommitCandidateRef, ControlledAuthorityCommitVerifier,
    TrustedCommitAnchor, VerifiedAuthorityCommit,
};

#[cfg(test)]
mod authority_commit_verifier_tests;
