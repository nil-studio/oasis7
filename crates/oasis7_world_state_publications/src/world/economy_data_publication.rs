//! Event-bound sparse projection for raw resource and data events.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde::ser::{SerializeMap, SerializeStruct};

use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_resource::{
    StockError, checked_resource_add_v1, checked_resource_remove_v1,
};

use super::super::agent_cell::AgentCell;
use super::super::{DomainEvent, MaterialLedgerId, WorldError, WorldTime};

#[derive(Debug)]
pub struct PreparedEconomyDataEvent {
    event: DomainEvent,
    agents: BTreeMap<String, AgentCell>,
    permission_update: Option<(String, Option<BTreeSet<String>>)>,
    nonce_update: Option<(String, BTreeMap<String, u64>)>,
    world_materials: BTreeMap<String, i64>,
}

impl PreparedEconomyDataEvent {
    pub fn prepare(
        state: &impl crate::AsPublicationWorldView,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        let state = &state.as_publication_world_view();
        let mut prepared = Self {
            event: event.clone(),
            agents: BTreeMap::new(),
            permission_update: None,
            nonce_update: None,
            world_materials: state
                .material_ledgers
                .get(&MaterialLedgerId::world())
                .filter(|ledger| !ledger.is_empty())
                .unwrap_or(state.materials)
                .clone(),
        };
        match event {
            DomainEvent::ResourceTransferred {
                from_agent_id,
                to_agent_id,
                kind,
                amount,
            } => {
                if from_agent_id == to_agent_id {
                    let mut cell = required_agent(state, from_agent_id)?;
                    cell.last_active = now;
                    prepared.agents.insert(from_agent_id.clone(), cell);
                } else {
                    let mut from = required_agent(state, from_agent_id)?;
                    let mut to = required_agent(state, to_agent_id)?;
                    from.state.resources.remove(*kind, *amount).map_err(|err| {
                        WorldError::ResourceBalanceInvalid {
                            reason: format!("transfer remove failed: {err:?}"),
                        }
                    })?;
                    to.state.resources.add(*kind, *amount).map_err(|err| {
                        WorldError::ResourceBalanceInvalid {
                            reason: format!("transfer add failed: {err:?}"),
                        }
                    })?;
                    from.last_active = now;
                    to.last_active = now;
                    prepared.agents.insert(from_agent_id.clone(), from);
                    prepared.agents.insert(to_agent_id.clone(), to);
                }
            }
            DomainEvent::DataCollected {
                collector_agent_id,
                electricity_cost,
                data_amount,
            } => {
                validate_collection_amounts(*electricity_cost, *data_amount)?;
                let mut collector = required_agent(state, collector_agent_id)?;
                apply_collection_resources(&mut collector, *electricity_cost, *data_amount)?;
                collector.last_active = now;
                prepared
                    .agents
                    .insert(collector_agent_id.clone(), collector);
            }
            DomainEvent::DataCollectedAuthenticated {
                collector_agent_id,
                electricity_cost,
                data_amount,
                player_id,
                public_key,
                nonce,
                signature,
            } => {
                if *electricity_cost <= 0 || *data_amount <= 0 || *nonce == 0 {
                    return Err(WorldError::ResourceBalanceInvalid {
                        reason:
                            "authenticated data collection event contains invalid amount or nonce"
                                .to_string(),
                    });
                }
                let mut player_nonces = state
                    .authenticated_collect_data_last_nonces
                    .get(player_id)
                    .cloned()
                    .unwrap_or_default();
                let last_nonce = player_nonces.get(public_key).copied().unwrap_or(0);
                if *nonce <= last_nonce {
                    return Err(WorldError::ResourceBalanceInvalid {
                        reason: format!(
                            "authenticated data collection nonce must advance: last={last_nonce} next={nonce}"
                        ),
                    });
                }
                oasis7_proto::collect_data_auth::verify_authorization(
                    oasis7_proto::collect_data_auth::COLLECT_DATA_SUBMIT_OPERATION,
                    *electricity_cost,
                    *data_amount,
                    player_id,
                    public_key,
                    *nonce,
                    signature,
                )
                .map_err(|error| WorldError::ResourceBalanceInvalid {
                    reason: format!("authenticated data collection signature invalid: {error}"),
                })?;
                let matching_claims = state
                    .starter_oc_claims
                    .values()
                    .filter(|claim| {
                        claim.player_id == *player_id
                            && claim.public_key.as_deref() == Some(public_key.as_str())
                    })
                    .collect::<Vec<_>>();
                if matching_claims.len() != 1 || matching_claims[0].agent_id != *collector_agent_id
                {
                    return Err(WorldError::ResourceBalanceInvalid {
                        reason: format!(
                            "authenticated data collection requires exactly one starter OC player/key binding for collector {collector_agent_id}; found {}",
                            matching_claims.len()
                        ),
                    });
                }
                let mut collector = required_agent(state, collector_agent_id)?;
                apply_collection_resources(&mut collector, *electricity_cost, *data_amount)?;
                collector.last_active = now;
                player_nonces.insert(public_key.clone(), *nonce);
                prepared
                    .agents
                    .insert(collector_agent_id.clone(), collector);
                prepared.nonce_update = Some((player_id.clone(), player_nonces));
            }
            DomainEvent::DataAccessGranted {
                owner_agent_id,
                grantee_agent_id,
            } => prepared.prepare_access(state, owner_agent_id, grantee_agent_id, now, true)?,
            DomainEvent::DataAccessRevoked {
                owner_agent_id,
                grantee_agent_id,
            } => prepared.prepare_access(state, owner_agent_id, grantee_agent_id, now, false)?,
            _ => {
                return Err(WorldError::ResourceBalanceInvalid {
                    reason: "economy/data preparation requires a supported event".to_string(),
                });
            }
        }
        Ok(prepared)
    }

    fn prepare_access(
        &mut self,
        state: &impl crate::AsPublicationWorldView,
        owner_agent_id: &str,
        grantee_agent_id: &str,
        now: WorldTime,
        grant: bool,
    ) -> Result<(), WorldError> {
        let state = &state.as_publication_world_view();
        let mut owner = required_agent(state, owner_agent_id)?;
        let mut grantee = if owner_agent_id == grantee_agent_id {
            None
        } else {
            Some(required_agent(state, grantee_agent_id)?)
        };
        if owner_agent_id != grantee_agent_id {
            let mut permissions = state
                .data_access_permissions
                .get(owner_agent_id)
                .cloned()
                .unwrap_or_default();
            if grant {
                permissions.insert(grantee_agent_id.to_string());
            } else {
                permissions.remove(grantee_agent_id);
            }
            self.permission_update = Some((
                owner_agent_id.to_string(),
                (!permissions.is_empty()).then_some(permissions),
            ));
        }
        owner.last_active = now;
        self.agents.insert(owner_agent_id.to_string(), owner);
        if let Some(grantee) = grantee.as_mut() {
            grantee.last_active = now;
            self.agents
                .insert(grantee_agent_id.to_string(), grantee.clone());
        }
        Ok(())
    }

    pub fn matches_event(&self, event: &DomainEvent) -> bool {
        &self.event == event
    }

    pub fn routed_agents(&self) -> BTreeMap<String, AgentCell> {
        let mut agents = self.agents.clone();
        match &self.event {
            DomainEvent::ResourceTransferred {
                from_agent_id,
                to_agent_id,
                ..
            } => route_two(&mut agents, from_agent_id, to_agent_id, &self.event),
            DomainEvent::DataAccessGranted {
                owner_agent_id,
                grantee_agent_id,
            }
            | DomainEvent::DataAccessRevoked {
                owner_agent_id,
                grantee_agent_id,
            } => route_two(&mut agents, owner_agent_id, grantee_agent_id, &self.event),
            DomainEvent::DataCollected {
                collector_agent_id, ..
            }
            | DomainEvent::DataCollectedAuthenticated {
                collector_agent_id, ..
            } => {
                if let Some(cell) = agents.get_mut(collector_agent_id) {
                    cell.mailbox.push_back(self.event.clone());
                }
            }
            _ => unreachable!("prepared event was validated at construction"),
        }
        agents
    }

    pub fn install_infallible(self, state: &mut impl crate::AsPublicationWorldMut) {
        let state = state.as_publication_world_mut();
        state.agents.extend(self.agents);
        if let Some((owner, permissions)) = self.permission_update {
            if let Some(permissions) = permissions {
                state.data_access_permissions.insert(owner, permissions);
            } else {
                state.data_access_permissions.remove(&owner);
            }
        }
        if let Some((player, nonces)) = self.nonce_update {
            state
                .authenticated_collect_data_last_nonces
                .insert(player, nonces);
        }
        *state.materials = self.world_materials.clone();
        state
            .material_ledgers
            .insert(MaterialLedgerId::world(), self.world_materials);
    }

    pub fn serialize_agents<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        output: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        serialize_sparse_map(output, "agents", state.agents, &self.routed_agents())
    }

    pub fn serialize_material_fields<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        output: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        output.serialize_field("materials", &self.world_materials)?;
        let updates = BTreeMap::from([(MaterialLedgerId::world(), self.world_materials.clone())]);
        serialize_sparse_map(output, "material_ledgers", state.material_ledgers, &updates)
    }

    pub fn serialize_permissions<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        output: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        let mut updates = BTreeMap::new();
        let mut deletion = None;
        if let Some((owner, permissions)) = &self.permission_update {
            if let Some(permissions) = permissions {
                updates.insert(owner.clone(), permissions.clone());
            } else {
                deletion = Some(owner);
            }
        }
        serialize_sparse_map_with_deletion(
            output,
            "data_access_permissions",
            state.data_access_permissions,
            &updates,
            deletion,
        )
    }

    pub fn serialize_nonces<S: SerializeStruct>(
        &self,
        state: &impl crate::AsPublicationWorldView,
        output: &mut S,
    ) -> Result<(), S::Error> {
        let state = &state.as_publication_world_view();
        let updates = self
            .nonce_update
            .as_ref()
            .map(|(player, nonces)| BTreeMap::from([(player.clone(), nonces.clone())]))
            .unwrap_or_default();
        serialize_sparse_map(
            output,
            "authenticated_collect_data_last_nonces",
            state.authenticated_collect_data_last_nonces,
            &updates,
        )
    }

    pub fn has_projected_nonces(&self, state: &impl crate::AsPublicationWorldView) -> bool {
        let state = &state.as_publication_world_view();
        !state.authenticated_collect_data_last_nonces.is_empty() || self.nonce_update.is_some()
    }
}

fn required_agent(
    state: &impl crate::AsPublicationWorldView,
    agent_id: &str,
) -> Result<AgentCell, WorldError> {
    let state = &state.as_publication_world_view();
    state
        .agents
        .get(agent_id)
        .cloned()
        .ok_or_else(|| WorldError::AgentNotFound {
            agent_id: agent_id.to_string(),
        })
}

fn validate_collection_amounts(electricity_cost: i64, data_amount: i64) -> Result<(), WorldError> {
    if electricity_cost <= 0 {
        return Err(WorldError::ResourceBalanceInvalid {
            reason: format!("data collection electricity_cost must be > 0, got {electricity_cost}"),
        });
    }
    if data_amount <= 0 {
        return Err(WorldError::ResourceBalanceInvalid {
            reason: format!("data collection data_amount must be > 0, got {data_amount}"),
        });
    }
    Ok(())
}

/// The two balances affected by one collection. Admission and replay each
/// validate the amounts and authorization before settling their latest stock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub struct CollectionBalances {
    pub electricity: i64,
    pub data: i64,
}

#[derive(Debug, PartialEq, Eq)]
#[doc(hidden)]
pub enum CollectionBalanceError {
    ElectricityDebit(StockError),
    DataCredit(StockError),
}

impl CollectionBalanceError {
    /// Keep the operation separate for the metered diagnostic formatter.
    pub fn into_parts(self) -> (&'static str, StockError) {
        match self {
            Self::ElectricityDebit(error) => ("electricity debit", error),
            Self::DataCredit(error) => ("data credit", error),
        }
    }

    fn into_world_error(self) -> WorldError {
        let (operation, error) = self.into_parts();
        WorldError::ResourceBalanceInvalid {
            reason: format!("data collection {operation} failed: {error:?}"),
        }
    }
}

impl CollectionBalances {
    pub fn settle(self, cost: i64, amount: i64) -> Result<Self, CollectionBalanceError> {
        let electricity =
            checked_resource_remove_v1(ResourceKind::Electricity, self.electricity, cost)
                .map_err(CollectionBalanceError::ElectricityDebit)?;
        let data = checked_resource_add_v1(ResourceKind::Data, self.data, amount)
            .map_err(CollectionBalanceError::DataCredit)?;
        Ok(Self { electricity, data })
    }
}

fn apply_collection_resources(
    collector: &mut AgentCell,
    electricity_cost: i64,
    data_amount: i64,
) -> Result<(), WorldError> {
    let stock = &mut collector.state.resources;
    let after = CollectionBalances {
        electricity: stock.get(ResourceKind::Electricity),
        data: stock.get(ResourceKind::Data),
    }
    .settle(electricity_cost, data_amount)
    .map_err(CollectionBalanceError::into_world_error)?;
    stock
        .set(ResourceKind::Electricity, after.electricity)
        .map_err(|err| CollectionBalanceError::ElectricityDebit(err).into_world_error())?;
    stock
        .set(ResourceKind::Data, after.data)
        .map_err(|err| CollectionBalanceError::DataCredit(err).into_world_error())
}

fn route_two(
    agents: &mut BTreeMap<String, AgentCell>,
    first: &str,
    second: &str,
    event: &DomainEvent,
) {
    if let Some(cell) = agents.get_mut(first) {
        cell.mailbox.push_back(event.clone());
    }
    if first != second
        && let Some(cell) = agents.get_mut(second)
    {
        cell.mailbox.push_back(event.clone());
    }
}

pub struct SparseMapProjection<'a, K, V> {
    pub base: &'a BTreeMap<K, V>,
    pub updates: &'a BTreeMap<K, V>,
    pub deletion: Option<&'a K>,
}

impl<K, V> Serialize for SparseMapProjection<'_, K, V>
where
    K: Serialize + Ord,
    V: Serialize,
{
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let replaced = self
            .base
            .keys()
            .filter(|key| self.updates.contains_key(*key))
            .count();
        let deleted = usize::from(self.deletion.is_some_and(|key| self.base.contains_key(key)));
        let mut map = serializer.serialize_map(Some(
            self.base.len() + self.updates.len() - replaced - deleted,
        ))?;
        let keys = self
            .base
            .keys()
            .chain(self.updates.keys())
            .collect::<BTreeSet<_>>();
        for key in keys {
            if self.deletion == Some(key) {
                continue;
            }
            if let Some(value) = self.updates.get(key) {
                map.serialize_entry(key, value)?;
            } else if let Some(value) = self.base.get(key) {
                map.serialize_entry(key, value)?;
            }
        }
        map.end()
    }
}

pub fn serialize_sparse_map<S, K, V>(
    out: &mut S,
    field_name: &'static str,
    base: &BTreeMap<K, V>,
    updates: &BTreeMap<K, V>,
) -> Result<(), S::Error>
where
    S: SerializeStruct,
    K: Serialize + Ord,
    V: Serialize,
{
    out.serialize_field(
        field_name,
        &SparseMapProjection {
            base,
            updates,
            deletion: None,
        },
    )
}

pub fn serialize_sparse_map_with_deletion<S, K, V>(
    out: &mut S,
    field_name: &'static str,
    base: &BTreeMap<K, V>,
    updates: &BTreeMap<K, V>,
    deletion: Option<&K>,
) -> Result<(), S::Error>
where
    S: SerializeStruct,
    K: Serialize + Ord,
    V: Serialize,
{
    out.serialize_field(
        field_name,
        &SparseMapProjection {
            base,
            updates,
            deletion,
        },
    )
}

pub struct DecimalU128MapView<'a, K>(pub &'a BTreeMap<K, u128>);

impl<K> Serialize for DecimalU128MapView<'_, K>
where
    K: Serialize + Ord,
{
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in self.0 {
            map.serialize_entry(
                key,
                &oasis7_agent_api::decimal_u128_wire::DecimalU128Wire(*value),
            )?;
        }
        map.end()
    }
}

pub struct SparseDecimalU128MapProjection<'a, K> {
    pub base: &'a BTreeMap<K, u128>,
    pub updates: &'a BTreeMap<K, u128>,
}

impl<K> Serialize for SparseDecimalU128MapProjection<'_, K>
where
    K: Serialize + Ord,
{
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let replaced = self
            .base
            .keys()
            .filter(|key| self.updates.contains_key(*key))
            .count();
        let mut map =
            serializer.serialize_map(Some(self.base.len() + self.updates.len() - replaced))?;
        let keys = self
            .base
            .keys()
            .chain(self.updates.keys())
            .collect::<BTreeSet<_>>();
        for key in keys {
            let value = self.updates.get(key).or_else(|| self.base.get(key));
            if let Some(value) = value {
                map.serialize_entry(
                    key,
                    &oasis7_agent_api::decimal_u128_wire::DecimalU128Wire(*value),
                )?;
            }
        }
        map.end()
    }
}

pub fn serialize_sparse_decimal_u128_map<S, K>(
    out: &mut S,
    field_name: &'static str,
    base: &BTreeMap<K, u128>,
    updates: &BTreeMap<K, u128>,
) -> Result<(), S::Error>
where
    S: SerializeStruct,
    K: Serialize + Ord,
{
    out.serialize_field(
        field_name,
        &SparseDecimalU128MapProjection { base, updates },
    )
}

#[inline]
pub(in crate::world) fn into_u128<T: Into<u128>>(value: T) -> u128 {
    value.into()
}

pub(in crate::world) fn invalid_resource_balance(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}

pub(in crate::world) fn serialize_world_materials<S: SerializeStruct>(
    out: &mut S,
    state: &impl crate::AsPublicationWorldView,
    world_materials: &BTreeMap<String, i64>,
) -> Result<(), S::Error> {
    let state = &state.as_publication_world_view();
    out.serialize_field("materials", world_materials)?;
    let updates = BTreeMap::from([(MaterialLedgerId::world(), world_materials.clone())]);
    serialize_sparse_map(out, "material_ledgers", state.material_ledgers, &updates)
}

pub(in crate::world) fn serialize_main_token_treasury<S: SerializeStruct>(
    out: &mut S,
    state: &impl crate::AsPublicationWorldView,
    treasury_updates: &BTreeMap<String, u128>,
) -> Result<(), S::Error> {
    let state = &state.as_publication_world_view();
    serialize_sparse_decimal_u128_map(
        out,
        "main_token_treasury_balances",
        state.main_token_treasury_balances,
        treasury_updates,
    )
}
