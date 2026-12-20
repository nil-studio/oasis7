//! Bounded point reads via one bound outer reference and relative child keys.
use super::*;
pub use crate::incremental_record_value_read::RecordValueV1 as LogisticsValueV1;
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
fn collection(cell: LogisticsCellV1) -> Option<LogisticsCollectionV1> {
    match cell {
        LogisticsCellV1::TextItem(c, _) => Some(c),
        _ => None,
    }
}
crate::incremental_relative_record_read::define_relative_record_read!(
    prefix: "logistics",
    slots: 4,
    record_key: LogisticsRecordKeyV1,
    cell: LogisticsCellV1,
    read_enum: LogisticsCellReadV1,
    read_fn: read_logistics_cell_v1,
    with_key: with_logistics_cell_key,
    col_index: |cell| match cell {
        LogisticsCellV1::TextItem(_, index) => Some(index),
        _ => None,
    },
    optional_parent_slot: ,
    extra_keys: |cell| [
        (1, Some(LogisticsCellV1::Record)),
        (2, Some(cell)),
        (3, collection(cell).map(LogisticsCellV1::Collection)),
    ],
);
