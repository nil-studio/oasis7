//! Bounded point reads via one bound outer reference and relative child keys.
use super::*;
pub use crate::incremental_record_value_read::RecordValueV1 as IndustryValueV1;
use crate::{
    incremental_field_read::WorldFieldReadContextV1,
    incremental_inventory_value_read::InventoryValueReader,
    incremental_world_field_key::WorldFieldKeyV1,
};
use oasis7_formal_protocol::{
    incremental_state::{MerkleNodeReader, StateRootV1},
    incremental_value::{ValueNodeReader, ValueTreeError},
};
use std::io::{self, Write};
pub(super) fn optional_parent(cell: IndustryCellV1<'_>) -> Option<IndustryColumnV1> {
    match cell {
        IndustryCellV1::Column(c) => match c.path().0 {
            IndustrySectionV1::Record => None,
            IndustrySectionV1::IndustrialRoot => Some(IndustryColumnV1::RecordIndustrialRootRef),
            IndustrySectionV1::Origin | IndustrySectionV1::Submission => {
                Some(IndustryColumnV1::RecordCommittedRecipeOrigin)
            }
        },
        _ => None,
    }
}
pub(super) fn required_nested(cell: IndustryCellV1<'_>) -> bool {
    match cell {
        IndustryCellV1::Column(c) => {
            optional_parent(cell).is_some()
                && !matches!(
                    c.value_type(),
                    IndustryColumnTypeV1::OptionalText | IndustryColumnTypeV1::OptionalU64
                )
        }
        _ => false,
    }
}
fn collection(cell: IndustryCellV1<'_>) -> Option<IndustryCollectionV1> {
    match cell {
        IndustryCellV1::TextItem(c, _)
        | IndustryCellV1::StackItem(c, _, _)
        | IndustryCellV1::Balance(c, _) => Some(c),
        _ => None,
    }
}
crate::incremental_relative_record_read::define_relative_record_read!(
    prefix: "industry",
    slots: 5,
    record_key: IndustryRecordKeyV1,
    cell: IndustryCellV1<'_>,
    read_enum: IndustryCellReadV1,
    read_fn: read_industry_cell_v1,
    with_key: with_industry_cell_key,
    col_index: |cell| match cell {
        IndustryCellV1::TextItem(_, index) | IndustryCellV1::StackItem(_, index, _) => Some(index),
        _ => None,
    },
    optional_parent_slot: (optional_parent, required_nested),
    balance_absent: |cell| matches!(cell, IndustryCellV1::Balance(_, _)),
    extra_keys: |cell| [
        (1, Some(IndustryCellV1::Record)),
        (2, Some(cell)),
        (3, collection(cell).map(IndustryCellV1::Collection)),
        (4, optional_parent(cell).map(IndustryCellV1::Column)),
    ],
);
