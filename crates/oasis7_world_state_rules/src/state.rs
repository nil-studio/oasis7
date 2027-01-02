//! Bottom-closed material ledger edit records and owned-graph state re-exports.

use crate::types::MaterialLedgerId;
use std::collections::BTreeMap;

pub use oasis7_world_state_owned_graph::state::*;

/// An absolute material edit. Retained raw zero is distinct from removal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickMaterialCellEdit {
    Set(i64),
    Remove,
}

impl TickMaterialCellEdit {
    pub fn normalized(amount: i64) -> Self {
        if amount == 0 {
            Self::Remove
        } else {
            Self::Set(amount)
        }
    }

    pub fn value(self) -> Option<i64> {
        match self {
            Self::Set(amount) => Some(amount),
            Self::Remove => None,
        }
    }
}

pub type TickMaterialLedgerEdits =
    BTreeMap<MaterialLedgerId, BTreeMap<String, TickMaterialCellEdit>>;
