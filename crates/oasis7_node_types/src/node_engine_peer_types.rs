#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerCommittedHead {
    pub height: u64,
    pub block_hash: String,
    pub committed_at_ms: i64,
    pub observed_at_ms: i64,
    pub execution_block_hash: Option<String>,
    pub execution_state_root: Option<String>,
    pub action_root: String,
    pub public_key_hex: Option<String>,
    pub signature_hex: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsensusMisbehaviorEvidence {
    pub kind: String,
    pub validator_id: String,
    pub node_id: String,
    pub height: u64,
    pub observed_at_ms: i64,
    pub first_block_hash: String,
    pub second_block_hash: String,
    pub first_execution_block_hash: Option<String>,
    pub second_execution_block_hash: Option<String>,
    pub first_execution_state_root: Option<String>,
    pub second_execution_state_root: Option<String>,
    pub first_action_root: String,
    pub second_action_root: String,
    pub first_public_key_hex: Option<String>,
    pub second_public_key_hex: Option<String>,
    pub first_signature_hex: Option<String>,
    pub second_signature_hex: Option<String>,
    pub slashable_stake: u64,
    pub total_stake: u64,
    pub validator_stake_root: String,
    pub quarantined: bool,
}
