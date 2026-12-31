use serde::ser::SerializeStruct;
use std::collections::BTreeMap;

use super::super::super::{MaterialLedgerId, WorldState};
use super::super::economy_data_publication::SparseMapProjection;
use super::PreparedMainTokenMonetaryEvent;

impl PreparedMainTokenMonetaryEvent {
    pub fn serialize_agents<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let updates = self.routed_agents(state);
        out.serialize_field(
            "agents",
            &SparseMapProjection {
                base: &state.agents,
                updates: &updates,
                deletion: None,
            },
        )
    }
    pub fn serialize_materials<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field("materials", &self.world_materials)?;
        let updates = BTreeMap::from([(MaterialLedgerId::world(), self.world_materials.clone())]);
        out.serialize_field(
            "material_ledgers",
            &SparseMapProjection {
                base: &state.material_ledgers,
                updates: &updates,
                deletion: None,
            },
        )
    }
    pub fn serialize_supply_balances<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "main_token_supply",
            self.supply.as_ref().unwrap_or(&state.main_token_supply),
        )?;
        if self.replace_balances {
            out.serialize_field("main_token_balances", &self.balances)
        } else {
            out.serialize_field(
                "main_token_balances",
                &SparseMapProjection {
                    base: &state.main_token_balances,
                    updates: &self.balances,
                    deletion: self.pruned_account.as_ref(),
                },
            )
        }
    }
    pub fn serialize_buckets<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        if self.replace_genesis_buckets {
            out.serialize_field("main_token_genesis_buckets", &self.genesis_buckets)
        } else {
            out.serialize_field(
                "main_token_genesis_buckets",
                &SparseMapProjection {
                    base: &state.main_token_genesis_buckets,
                    updates: &self.genesis_buckets,
                    deletion: None,
                },
            )
        }
    }
    pub fn serialize_issuance<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "main_token_epoch_issuance_records",
            &SparseMapProjection {
                base: &state.main_token_epoch_issuance_records,
                updates: &self.issuance_records,
                deletion: None,
            },
        )
    }
    pub fn serialize_treasury<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        if self.replace_treasury_balances {
            out.serialize_field(
                "main_token_treasury_balances",
                &crate::world::economy_data_publication::DecimalU128MapView(
                    &self.treasury_balances,
                ),
            )
        } else {
            crate::world::economy_data_publication::serialize_sparse_decimal_u128_map(
                out,
                "main_token_treasury_balances",
                &state.main_token_treasury_balances,
                &self.treasury_balances,
            )
        }
    }
    pub fn serialize_claim_nonces<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "main_token_claim_nonces",
            &SparseMapProjection {
                base: &state.main_token_claim_nonces,
                updates: &self.claim_nonces,
                deletion: None,
            },
        )
    }
    pub fn serialize_transfer_nonces<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "main_token_transfer_nonces",
            &SparseMapProjection {
                base: &state.main_token_transfer_nonces,
                updates: &self.transfer_nonces,
                deletion: None,
            },
        )
    }
}
