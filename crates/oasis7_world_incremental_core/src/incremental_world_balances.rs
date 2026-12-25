//! Original account/node contents; no transfer, mint or redemption authority.
use crate::{
    incremental_field_member::*,
    incremental_field_read::WorldFieldReadContextV1,
    incremental_identity_amounts::{read_identity_amounts, read_identity_u128_amounts},
    incremental_sparse_table::{
        SparseKeyV1, SparseTableGenesisCountersV1, SparseTableLabelsV1, SparseTableSchemaV1,
        emit_genesis_entry_v1, emit_genesis_metadata_v1, read_authenticated_entry_v1,
    },
};
use oasis7_formal_protocol::{
    incremental_execution::ExecutionWriteV1,
    incremental_state::{MerkleNodeReader, StateNamespaceV1},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_state::{MainTokenAccountBalance, NodeAssetBalance, state::WorldState};
use std::io::Write;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldBalanceFieldV1 {
    MainToken,
    NodeAsset,
}
impl WorldBalanceFieldV1 {
    pub const ALL: [Self; 2] = [Self::MainToken, Self::NodeAsset];
    pub fn name(self) -> &'static str {
        match self {
            Self::MainToken => "main_token_balances",
            Self::NodeAsset => "node_asset_balances",
        }
    }
}
impl SparseTableSchemaV1 for WorldBalanceFieldV1 {
    fn field_name(self) -> &'static str {
        self.name()
    }
    fn field_shape(self) -> FieldShape {
        FieldShape::Map
    }
    fn namespace(self) -> StateNamespaceV1 {
        StateNamespaceV1::Business
    }
    fn labels(self) -> SparseTableLabelsV1 {
        SparseTableLabelsV1 {
            registration: "world balance registration",
            records_limit: "world balance records",
            count_overflow: "world balance count",
            missing_metadata: "world balance missing metadata",
            overlay_pool: "world balance overlay pool/class",
            writer_key: "world balance writer key",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldBalanceReadV1 {
    MainToken {
        identity_utf8_bytes: u64,
        liquid_balance: u128,
        vested_balance: u128,
        restricted_starter_claim_balance: u128,
    },
    NodeAsset {
        identity_utf8_bytes: u64,
        power_credit_balance: u64,
        total_minted_credits: u64,
        total_burned_credits: u64,
    },
}
/// Borrow original map key AND inner identity. Caller admits the source and
/// batching/index storage; discard all emitted prefixes on any failure.
pub fn prepare_world_balances_genesis_v1<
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
    for field in WorldBalanceFieldV1::ALL {
        let descriptor = emit_genesis_metadata_v1(field, context, records, sink)?;
        match field {
            WorldBalanceFieldV1::MainToken => {
                for (key, value) in &source.main_token_balances {
                    let balance = WorldBalanceRefV1::from(value);
                    emit_genesis_entry_v1(
                        field,
                        descriptor,
                        key.as_str(),
                        balance.payload(),
                        context,
                        SparseTableGenesisCountersV1 {
                            remaining_records: records,
                            emitted_entries: &mut count,
                        },
                        sink,
                    )?;
                }
            }
            WorldBalanceFieldV1::NodeAsset => {
                for (key, value) in &source.node_asset_balances {
                    let balance = WorldBalanceRefV1::from(value);
                    emit_genesis_entry_v1(
                        field,
                        descriptor,
                        key.as_str(),
                        balance.payload(),
                        context,
                        SparseTableGenesisCountersV1 {
                            remaining_records: records,
                            emitted_entries: &mut count,
                        },
                        sink,
                    )?;
                }
            }
        }
    }
    if (context.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(count)
}
/// Stream the inner identity; result contains only the original named amounts.
/// Query and retained output are caller-admitted, provisional until success.
pub fn read_world_balance_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: WorldBalanceFieldV1,
    key: &str,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    max_identity_bytes: u64,
    output: &mut impl Write,
) -> Result<Option<WorldBalanceReadV1>, ValueTreeError> {
    read_authenticated_entry_v1(
        field,
        SparseKeyV1::valid(key),
        context,
        |root, encoded, bytes, context| {
            read_balance_entry(
                field,
                root,
                encoded,
                bytes,
                &mut context.values,
                context.semantic_bytes,
                context.record_bytes,
                max_identity_bytes,
                output,
                &mut context.cancelled,
            )
        },
    )
}
#[expect(
    clippy::too_many_arguments,
    reason = "Independent bounded limits and read contexts are passed explicitly."
)]
pub(super) fn read_balance_entry<R: ValueNodeReader, C: FnMut() -> bool>(
    field: WorldBalanceFieldV1,
    root: &[u8; 32],
    encoded: &WorldFieldKeyV1,
    bytes: u64,
    values: &mut ValueReadContext<'_, R>,
    semantic_bytes: u64,
    record_bytes: u64,
    max_identity_bytes: u64,
    output: &mut impl Write,
    cancelled: &mut C,
) -> Result<WorldBalanceReadV1, ValueTreeError> {
    match field {
        WorldBalanceFieldV1::MainToken => {
            let max_payload = max_identity_bytes
                .checked_add(56)
                .ok_or(ValueTreeError::ResourceLimited("balance identity limit"))?;
            let (identity_utf8_bytes, [first, second, third]) = read_identity_u128_amounts(
                root,
                encoded,
                values,
                MemberReadProfileV1 {
                    codec: MemberPayloadCodecV1::IdentityU128Triple,
                    semantic_bytes: bytes,
                    limits: MemberRecordLimitsV1 {
                        semantic_bytes,
                        payload_bytes: max_payload,
                        record_bytes,
                    },
                },
                output,
                cancelled,
            )?;
            Ok(WorldBalanceReadV1::MainToken {
                identity_utf8_bytes,
                liquid_balance: first,
                vested_balance: second,
                restricted_starter_claim_balance: third,
            })
        }
        WorldBalanceFieldV1::NodeAsset => {
            let max_payload = max_identity_bytes
                .checked_add(32)
                .ok_or(ValueTreeError::ResourceLimited("balance identity limit"))?;
            let (identity_utf8_bytes, [first, second, third]) = read_identity_amounts(
                root,
                encoded,
                values,
                MemberReadProfileV1 {
                    codec: MemberPayloadCodecV1::IdentityU64Triple,
                    semantic_bytes: bytes,
                    limits: MemberRecordLimitsV1 {
                        semantic_bytes,
                        payload_bytes: max_payload,
                        record_bytes,
                    },
                },
                output,
                cancelled,
            )?;
            Ok(WorldBalanceReadV1::NodeAsset {
                identity_utf8_bytes,
                power_credit_balance: first,
                total_minted_credits: second,
                total_burned_credits: third,
            })
        }
    }
}
#[path = "incremental_world_balance_ref.rs"]
mod borrowed;
pub use borrowed::WorldBalanceRefV1;
#[path = "incremental_world_balances_overlay.rs"]
mod overlay;
pub use overlay::{
    WorldBalanceChangeV1, change_world_balance_overlay_v1, read_world_balance_overlay_v1,
};
