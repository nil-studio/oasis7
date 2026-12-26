//! Original scalar map values; no business authorization or full World root.
use crate::{
    incremental_field_member::*,
    incremental_field_read::WorldFieldReadContextV1,
    incremental_sparse_table::{
        SparseKeyV1, SparseTableGenesisCountersV1, SparseTableLabelsV1, SparseTableSchemaV1,
        emit_genesis_entry_v1, emit_genesis_metadata_v1, read_authenticated_entry_v1,
    },
};
use oasis7_formal_protocol::{
    incremental_execution::ExecutionWriteV1,
    incremental_state::{MerkleNodeReader, StateNamespaceV1},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_state::state::WorldState;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldNumberV1 {
    Unsigned(u64),
    Unsigned128(u128),
    Signed(i64),
}
#[derive(Debug, Clone, Copy)]
pub enum WorldNumberMapKeyRefV1<'a> {
    Text(&'a str),
    Action(u64),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldNumberMapFieldV1 {
    IndustrySettlementOrders,
    AgentClaimAcquisitionSequences,
    ContractPairLastSuccess,
    ReputationWindowStarted,
    ReputationWindowAccumulated,
    ReputationScores,
    MainTokenTreasuryBalances,
    MainTokenClaimNonces,
    MainTokenTransferNonces,
    NodeRedeemNonces,
    GovernanceAuthorizationNonces,
}
impl WorldNumberMapFieldV1 {
    pub const ALL: [Self; 11] = [
        Self::IndustrySettlementOrders,
        Self::AgentClaimAcquisitionSequences,
        Self::ContractPairLastSuccess,
        Self::ReputationWindowStarted,
        Self::ReputationWindowAccumulated,
        Self::ReputationScores,
        Self::MainTokenTreasuryBalances,
        Self::MainTokenClaimNonces,
        Self::MainTokenTransferNonces,
        Self::NodeRedeemNonces,
        Self::GovernanceAuthorizationNonces,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::IndustrySettlementOrders => "industry_settlement_orders",
            Self::AgentClaimAcquisitionSequences => "agent_claim_acquisition_sequences",
            Self::ContractPairLastSuccess => "contract_pair_last_success_settled_at",
            Self::ReputationWindowStarted => "reputation_reward_window_started_at",
            Self::ReputationWindowAccumulated => "reputation_reward_window_accumulated",
            Self::ReputationScores => "reputation_scores",
            Self::MainTokenTreasuryBalances => "main_token_treasury_balances",
            Self::MainTokenClaimNonces => "main_token_claim_nonces",
            Self::MainTokenTransferNonces => "main_token_transfer_nonces",
            Self::NodeRedeemNonces => "node_redeem_nonces",
            Self::GovernanceAuthorizationNonces => "governance_authorization_nonces",
        }
    }
    pub fn namespace(self) -> StateNamespaceV1 {
        match self {
            Self::IndustrySettlementOrders | Self::AgentClaimAcquisitionSequences => {
                StateNamespaceV1::Allocator
            }
            Self::MainTokenClaimNonces
            | Self::MainTokenTransferNonces
            | Self::NodeRedeemNonces
            | Self::GovernanceAuthorizationNonces => StateNamespaceV1::Authorization,
            _ => StateNamespaceV1::Business,
        }
    }
    fn signed(self) -> bool {
        matches!(
            self,
            Self::ReputationWindowAccumulated | Self::ReputationScores
        )
    }
    fn wide_unsigned(self) -> bool {
        matches!(self, Self::MainTokenTreasuryBalances)
    }
    fn check_key(self, key: WorldNumberMapKeyRefV1<'_>) -> Result<(), ValueTreeError> {
        if matches!(self, Self::IndustrySettlementOrders)
            != matches!(key, WorldNumberMapKeyRefV1::Action(_))
        {
            return Err(ValueTreeError::Invalid("world number map key type"));
        }
        Ok(())
    }
    fn check_value(self, value: WorldNumberV1) -> Result<(), ValueTreeError> {
        let valid = match value {
            WorldNumberV1::Signed(_) => self.signed(),
            WorldNumberV1::Unsigned128(_) => self.wide_unsigned(),
            WorldNumberV1::Unsigned(_) => !self.signed() && !self.wide_unsigned(),
        };
        if !valid {
            return Err(ValueTreeError::Invalid("world number map value type"));
        }
        Ok(())
    }
}
impl SparseTableSchemaV1 for WorldNumberMapFieldV1 {
    fn field_name(self) -> &'static str {
        self.name()
    }
    fn field_shape(self) -> FieldShape {
        FieldShape::Map
    }
    fn namespace(self) -> StateNamespaceV1 {
        self.namespace()
    }
    fn labels(self) -> SparseTableLabelsV1 {
        SparseTableLabelsV1 {
            registration: "world number map registration",
            records_limit: "world number map records",
            count_overflow: "world number map count",
            missing_metadata: "world number map missing metadata",
            overlay_pool: "world number map overlay pool/class",
            writer_key: "world number map writer key",
        }
    }
}
/// Outputs stay provisional; caller admits source and batch/index storage.
pub fn prepare_world_number_maps_genesis_v1<
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &WorldState,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    records: &mut u64,
    sink: &mut S,
) -> Result<u64, MemberRecordError> {
    let mut count = 0u64;
    for field in WorldNumberMapFieldV1::ALL {
        let descriptor = emit_genesis_metadata_v1(field, context, records, sink)?;
        macro_rules! members {
            ($values:expr, $payload:ident) => {
                for (key, value) in $values {
                    emit_genesis_entry_v1(
                        field,
                        descriptor,
                        key,
                        MemberPayloadRefV1::$payload(value),
                        context,
                        SparseTableGenesisCountersV1 {
                            remaining_records: records,
                            emitted_entries: &mut count,
                        },
                        sink,
                    )?;
                }
            };
        }
        match field {
            WorldNumberMapFieldV1::IndustrySettlementOrders => members!(
                source
                    .industry_settlement_orders
                    .iter()
                    .map(|(key, value)| (key, *value)),
                U64
            ),
            WorldNumberMapFieldV1::AgentClaimAcquisitionSequences => members!(
                source
                    .agent_claim_acquisition_sequences
                    .iter()
                    .map(|(key, value)| (key.as_str(), *value)),
                U64
            ),
            WorldNumberMapFieldV1::ContractPairLastSuccess => members!(
                source
                    .contract_pair_last_success_settled_at
                    .iter()
                    .map(|(key, value)| (key.as_str(), *value)),
                U64
            ),
            WorldNumberMapFieldV1::ReputationWindowStarted => members!(
                source
                    .reputation_reward_window_started_at
                    .iter()
                    .map(|(key, value)| (key.as_str(), *value)),
                U64
            ),
            WorldNumberMapFieldV1::ReputationWindowAccumulated => members!(
                source
                    .reputation_reward_window_accumulated
                    .iter()
                    .map(|(key, value)| (key.as_str(), *value)),
                I64
            ),
            WorldNumberMapFieldV1::ReputationScores => members!(
                source
                    .reputation_scores
                    .iter()
                    .map(|(key, value)| (key.as_str(), *value)),
                I64
            ),
            WorldNumberMapFieldV1::MainTokenTreasuryBalances => members!(
                source
                    .main_token_treasury_balances
                    .iter()
                    .map(|(key, value)| (key.as_str(), into_u128(*value))),
                U128
            ),
            WorldNumberMapFieldV1::MainTokenClaimNonces => members!(
                source
                    .main_token_claim_nonces
                    .iter()
                    .map(|(key, value)| (key.as_str(), *value)),
                U64
            ),
            WorldNumberMapFieldV1::MainTokenTransferNonces => members!(
                source
                    .main_token_transfer_nonces
                    .iter()
                    .map(|(key, value)| (key.as_str(), *value)),
                U64
            ),
            WorldNumberMapFieldV1::NodeRedeemNonces => members!(
                source
                    .node_redeem_nonces
                    .iter()
                    .map(|(key, value)| (key.as_str(), *value)),
                U64
            ),
            WorldNumberMapFieldV1::GovernanceAuthorizationNonces => members!(
                source
                    .governance_authorization_nonces
                    .iter()
                    .map(|(key, value)| (key.as_str(), *value)),
                U64
            ),
        }
    }
    Ok(count)
}
pub fn read_world_number_map_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: WorldNumberMapFieldV1,
    key: WorldNumberMapKeyRefV1<'_>,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
) -> Result<Option<WorldNumberV1>, ValueTreeError> {
    let validation = field.check_key(key);
    let signed = field.signed();
    let wide = field.wide_unsigned();
    let decode = |root: &[u8; 32],
                  encoded: &WorldFieldKeyV1,
                  bytes: u64,
                  ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>| {
        if signed {
            ctx.records()
                .quantity(root, encoded, bytes)
                .map(WorldNumberV1::Signed)
        } else if wide {
            ctx.records()
                .unsigned_u128(root, encoded, bytes)
                .map(WorldNumberV1::Unsigned128)
        } else {
            ctx.records()
                .unsigned(root, encoded, bytes)
                .map(WorldNumberV1::Unsigned)
        }
    };
    match key {
        WorldNumberMapKeyRefV1::Text(k) => {
            read_authenticated_entry_v1(field, SparseKeyV1::checked(k, validation), context, decode)
        }
        WorldNumberMapKeyRefV1::Action(k) => read_authenticated_entry_v1(
            field,
            SparseKeyV1::checked(&k, validation),
            context,
            decode,
        ),
    }
}

#[path = "incremental_world_number_maps_overlay.rs"]
mod overlay;
pub use overlay::*;

fn into_u128<T: Into<u128>>(value: T) -> u128 {
    value.into()
}
