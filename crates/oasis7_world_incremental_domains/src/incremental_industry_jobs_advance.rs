//! Derive a closed child from a previously qualified child using changed paths.
use super::key_read::ParsedCell;
use super::*;
use crate::{
    incremental_indexed_collection_schema_closure::define_indexed_collection_advance_v1,
    incremental_inventory_value_read::InventoryValueReader,
};
use oasis7_formal_protocol::{incremental_state::StateRootV1, incremental_value::ValueNodeReader};
define_indexed_collection_advance_v1!(
    schema: (52, 10, IndustryRecordKindV1, IndustryColumnV1, IndustryCollectionV1, IndustryStackColumnV1, IndustryCellV1, IndustryValueV1, IndustryWorkBudgetV1),
    parents: [IndustryColumnV1::RecordIndustrialRootRef, IndustryColumnV1::RecordCommittedRecipeOrigin],
    labels: ("industry changed closure relation", read::inner_roots),
    |kind, cell, records| with_industry_cell_key!(cell, encoded => records.key(kind.descriptor()?, WorldFieldRecordKindV1::Entry, encoded)),
    |kind, c| c.accepts(kind),
    |c| usize::from(c.member_type() == IndustryCollectionTypeV1::Stack) + 1,
);
