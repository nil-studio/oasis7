mod machine;

type VoteTally = crate::vote_tally::VoteTally<
    oasis7_bft_protocol::v2::BftVoteV2,
    oasis7_bft_protocol::v2::BftVoteValueV2,
    BFT_MAX_EQUIVOCATIONS_V2,
>;

pub use machine::{
    BFT_MAX_CACHED_PROPOSAL_BYTES_V2, BFT_MAX_CACHED_VOTES_V2, BFT_MAX_EQUIVOCATIONS_V2,
    BFT_MAX_PROPOSAL_EQUIVOCATIONS_V2, BftConsensusActionV2, BftConsensusMachineV2,
    BftProposalIntentV2, BftStepV2, BftVoteIntentV2,
};
