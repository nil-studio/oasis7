mod machine;

type VoteTally = crate::vote_tally::VoteTally<
    oasis7_bft_protocol::v3::BftVoteV3,
    oasis7_bft_protocol::v3::BftVoteValueV3,
    BFT_MAX_EQUIVOCATIONS_V3,
>;

pub use machine::{
    BFT_MAX_CACHED_PROPOSAL_BYTES_V3, BFT_MAX_CACHED_VOTES_V3, BFT_MAX_EQUIVOCATIONS_V3,
    BFT_MAX_PROPOSAL_EQUIVOCATIONS_V3, BftConsensusActionV3, BftConsensusMachineV3,
    BftProposalIntentV3, BftStepV3, BftVoteIntentV3,
};
