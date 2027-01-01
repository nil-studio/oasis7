use serde::ser::SerializeStruct;

use super::super::super::WorldState;
use super::super::economy_data_publication::{
    DecimalU128MapView, serialize_main_token_treasury, serialize_sparse_map,
    serialize_sparse_map_with_deletion, serialize_world_materials,
};
use super::PreparedMainTokenMonetaryEvent;

impl PreparedMainTokenMonetaryEvent {
    pub fn serialize_agents<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let updates = self.routed_agents(state);
        serialize_sparse_map(out, "agents", &state.agents, &updates)
    }
    pub fn serialize_materials<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        serialize_world_materials(out, state, &self.world_materials)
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
            serialize_sparse_map_with_deletion(
                out,
                "main_token_balances",
                &state.main_token_balances,
                &self.balances,
                self.pruned_account.as_ref(),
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
            serialize_sparse_map(
                out,
                "main_token_genesis_buckets",
                &state.main_token_genesis_buckets,
                &self.genesis_buckets,
            )
        }
    }
    pub fn serialize_issuance<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        serialize_sparse_map(
            out,
            "main_token_epoch_issuance_records",
            &state.main_token_epoch_issuance_records,
            &self.issuance_records,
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
                &DecimalU128MapView(&self.treasury_balances),
            )
        } else {
            serialize_main_token_treasury(out, state, &self.treasury_balances)
        }
    }
    pub fn serialize_claim_nonces<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        serialize_sparse_map(
            out,
            "main_token_claim_nonces",
            &state.main_token_claim_nonces,
            &self.claim_nonces,
        )
    }
    pub fn serialize_transfer_nonces<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        serialize_sparse_map(
            out,
            "main_token_transfer_nonces",
            &state.main_token_transfer_nonces,
            &self.transfer_nonces,
        )
    }
}
