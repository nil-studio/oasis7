use super::{DomainEvent, MaterialLedgerId, MonetaryRead, WorldError};
use serde::ser::SerializeStruct;
use std::collections::BTreeMap;

use super::super::economy_data_publication::{
    DecimalU128MapView, serialize_main_token_treasury, serialize_sparse_map,
    serialize_sparse_map_with_deletion, serialize_world_materials,
};
use super::PreparedMainTokenMonetaryEvent;

impl PreparedMainTokenMonetaryEvent {
    pub fn serialize_agents<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        let updates = self.routed_agents(state);
        serialize_sparse_map(out, "agents", state.agents, &updates)
    }
    pub fn serialize_materials<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        serialize_world_materials(out, state, &self.world_materials)
    }
    pub fn serialize_supply_balances<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        out.serialize_field(
            "main_token_supply",
            self.supply.as_ref().unwrap_or(state.main_token_supply),
        )?;
        if self.replace_balances {
            out.serialize_field("main_token_balances", &self.balances)
        } else {
            serialize_sparse_map_with_deletion(
                out,
                "main_token_balances",
                state.main_token_balances,
                &self.balances,
                self.pruned_account.as_ref(),
            )
        }
    }
    pub fn serialize_buckets<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        if self.replace_genesis_buckets {
            out.serialize_field("main_token_genesis_buckets", &self.genesis_buckets)
        } else {
            serialize_sparse_map(
                out,
                "main_token_genesis_buckets",
                state.main_token_genesis_buckets,
                &self.genesis_buckets,
            )
        }
    }
    pub fn serialize_issuance<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        serialize_sparse_map(
            out,
            "main_token_epoch_issuance_records",
            state.main_token_epoch_issuance_records,
            &self.issuance_records,
        )
    }
    pub fn serialize_treasury<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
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
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        serialize_sparse_map(
            out,
            "main_token_claim_nonces",
            state.main_token_claim_nonces,
            &self.claim_nonces,
        )
    }
    pub fn serialize_transfer_nonces<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        serialize_sparse_map(
            out,
            "main_token_transfer_nonces",
            state.main_token_transfer_nonces,
            &self.transfer_nonces,
        )
    }
}

impl PreparedMainTokenMonetaryEvent {
    pub(super) fn prepare_fee(
        &mut self,
        read: &MonetaryRead<'_>,
        kind: super::super::MainTokenFeeKind,
        amount: u128,
        burn: u128,
        treasury: u128,
    ) -> Result<(), WorldError> {
        self.supply =
            crate::world::main_token_monetary_fee_settlement::settle_main_token_fee_supply_and_treasury(
                read,
                &mut self.treasury_balances,
                kind,
                amount,
                burn,
                treasury,
                true,
            )?;
        Ok(())
    }

    pub fn matches_event(&self, event: &DomainEvent) -> bool {
        &self.event == event
    }
    fn routed_agents(
        &self,
        state: &impl crate::AsPublicationWorldView,
    ) -> BTreeMap<String, super::super::AgentCell> {
        let state = &state.as_publication_world_view();
        let id = match &self.event {
            DomainEvent::MainTokenVestingClaimed { beneficiary, .. } => Some(beneficiary),
            DomainEvent::MainTokenTransferred {
                from_account_id, ..
            } => Some(from_account_id),
            DomainEvent::MainTokenTreasuryFunded {
                funder_account_id, ..
            } => Some(funder_account_id),
            _ => None,
        };
        let mut out = BTreeMap::new();
        if let Some(id) = id
            && let Some(mut cell) = state.agents.get(id).cloned()
        {
            cell.mailbox.push_back(self.event.clone());
            out.insert(id.clone(), cell);
        }
        out
    }
    pub fn install_infallible(self, state: &mut impl crate::AsPublicationWorldMut) {
        let state = state.as_publication_world_mut();
        if let Some(supply) = self.supply {
            *state.main_token_supply = supply;
        }
        if self.replace_balances {
            *state.main_token_balances = self.balances;
        } else {
            if let Some(pruned) = &self.pruned_account {
                state.main_token_balances.remove(pruned);
            }
            state.main_token_balances.extend(self.balances);
        }
        if self.replace_genesis_buckets {
            *state.main_token_genesis_buckets = self.genesis_buckets;
        } else {
            state
                .main_token_genesis_buckets
                .extend(self.genesis_buckets);
        }
        state.main_token_claim_nonces.extend(self.claim_nonces);
        state
            .main_token_transfer_nonces
            .extend(self.transfer_nonces);
        state
            .main_token_epoch_issuance_records
            .extend(self.issuance_records);
        if self.replace_treasury_balances {
            *state.main_token_treasury_balances = self.treasury_balances;
        } else {
            state
                .main_token_treasury_balances
                .extend(self.treasury_balances);
        }
        *state.materials = self.world_materials.clone();
        state
            .material_ledgers
            .insert(MaterialLedgerId::world(), self.world_materials);
    }
}
