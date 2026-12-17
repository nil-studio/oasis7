//! Explicit bootstrap/recovery closure checks. Ordinary updates use a diff.
use super::key_read::{CellKeyDecoder, ParsedCell};
use super::*;
use crate::{
    incremental_indexed_collection_schema_closure::define_indexed_collection_closure_v1,
    incremental_inventory_value_read::InventoryValueReader,
};
use oasis7_formal_protocol::{
    incremental_state::{StateEntryV1, StateRootV1},
    incremental_value::ValueNodeReader,
};
define_indexed_collection_closure_v1!(
    schema: (52, 10, IndustryRecordKindV1, IndustryColumnV1, IndustryCollectionV1, IndustryStackColumnV1, IndustryCellV1, IndustryValueV1, IndustryWorkBudgetV1),
    labels: ("industry closed record schema", "industry closure cells", "industry closure scan", genesis::LABELS),
    |kind, c| c.accepts(kind),
    |c| usize::from(c.member_type() == IndustryCollectionTypeV1::Stack) + 1,
);
