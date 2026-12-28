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
    schema: (57, 10, FactoryRecordKindV1, FactoryColumnV1, FactoryCollectionV1, FactoryStackColumnV1, FactoryCellV1, FactoryValueV1, FactoryWorkBudgetV1),
    labels: ("factory closed record schema", "factory closure cells", "factory closure scan", tree::LABELS),
    |kind, c| c.accepts(kind.sample()),
    |c| usize::from(matches!(c, FactoryCollectionV1::SpecBuildCost | FactoryCollectionV1::SnapshotConsume | FactoryCollectionV1::SnapshotProduce | FactoryCollectionV1::SnapshotByproducts)) + 1,
);
