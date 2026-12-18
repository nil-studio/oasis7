//! Derive a closed child from a previously qualified child using changed paths.
use super::key_read::ParsedCell;
use super::*;
use crate::{
    incremental_indexed_collection_schema_closure::define_indexed_collection_advance_v1,
    incremental_inventory_value_read::InventoryValueReader,
};
use oasis7_formal_protocol::{incremental_state::StateRootV1, incremental_value::ValueNodeReader};
define_indexed_collection_advance_v1!(
    schema: (57, 10, FactoryRecordKindV1, FactoryColumnV1, FactoryCollectionV1, FactoryStackColumnV1, FactoryCellV1, FactoryValueV1, FactoryWorkBudgetV1),
    parents: [FactoryColumnV1::ProductionSnapshotPresent, FactoryColumnV1::ObligationPresent],
    labels: ("factory changed closure relation", tree::roots),
    |kind, cell, records| with_factory_cell_key!(kind.sample(), cell, encoded => records.key(kind.descriptor()?, WorldFieldRecordKindV1::Entry, encoded)),
    |kind, c| c.accepts(kind.sample()),
    |c| usize::from(matches!(c, FactoryCollectionV1::SpecBuildCost | FactoryCollectionV1::SnapshotConsume | FactoryCollectionV1::SnapshotProduce | FactoryCollectionV1::SnapshotByproducts)) + 1,
);
