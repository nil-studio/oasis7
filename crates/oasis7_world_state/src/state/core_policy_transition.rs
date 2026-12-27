use super::*;
use crate::AgentActivityV1;
use crate::agent_state::BodyModuleSlot;
use oasis7_agent_api::world_action::GeoPos;
use serde::Serialize;
use serde::ser::{SerializeMap, SerializeStruct};

mod body_fields;
pub use body_fields::{
    BodyInterfaceConsumptionError, BodyScalarChange, PreparedBodyScalarFields,
    apply_body_scalar_fields, prepare_body_scalar_fields,
};

/// The two fields changed by the original AgentMoved state transition.
/// The caller supplies its actual current cell; this carries no actor authority.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreparedAgentMove {
    pub pos: GeoPos,
    pub last_active: WorldTime,
}

/// Prepare a move without copying the cell's persistent children.
/// Missing agents retain the original silent no-op behavior.
pub fn prepare_agent_move(
    current: Option<&AgentCell>,
    to: GeoPos,
    now: WorldTime,
) -> Option<PreparedAgentMove> {
    current.map(|_| PreparedAgentMove {
        pos: to,
        last_active: now,
    })
}

/// Validate the original registration contract without constructing a cell.
/// This shared predicate conveys neither action eligibility nor publication.
pub fn registration_contract_rejection(version: u8, agent_id: &str) -> Option<&'static str> {
    if version > 1 {
        Some("unsupported_registration_contract")
    } else if version == 1 && agent_id.starts_with("industrial:") {
        Some("industrial_identity_requires_delivery")
    } else {
        None
    }
}

#[derive(Debug)]
pub struct PreparedCorePolicyEvent {
    event: DomainEvent,
    agent: Option<(String, AgentCell)>,
    materials: BTreeMap<String, i64>,
    world_materials: BTreeMap<String, i64>,
    gameplay_policy: Option<GameplayPolicyState>,
    industry_progress: Option<IndustryProgressState>,
    material_profile: Option<(String, MaterialProfileV1)>,
}

impl PreparedCorePolicyEvent {
    pub fn supports(event: &DomainEvent) -> bool {
        matches!(
            event,
            DomainEvent::AgentRegistered { .. }
                | DomainEvent::AgentMoved { .. }
                | DomainEvent::ActionAccepted { .. }
                | DomainEvent::ActionRejected { .. }
                | DomainEvent::Observation { .. }
                | DomainEvent::BodyAttributesUpdated { .. }
                | DomainEvent::BodyAttributesRejected { .. }
                | DomainEvent::BodyInterfaceExpanded { .. }
                | DomainEvent::BodyInterfaceExpandRejected { .. }
                | DomainEvent::GameplayPolicyUpdated { .. }
                | DomainEvent::MaterialProfileGoverned { .. }
        )
    }

    pub fn prepare(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        let (materials, world_materials) = normalized_materials(state);
        let mut prepared = Self {
            event: event.clone(),
            agent: None,
            materials,
            world_materials,
            gameplay_policy: None,
            industry_progress: None,
            material_profile: None,
        };
        match event {
            DomainEvent::AgentRegistered {
                agent_id,
                pos,
                registration_contract_version,
            } => {
                if let Some(reason) =
                    registration_contract_rejection(*registration_contract_version, agent_id)
                {
                    return Err(invalid(reason));
                }
                let mut cell = AgentCell::new(AgentState::new(agent_id, *pos), now);
                cell.activity = Some(AgentActivityV1::idle(now));
                prepared.agent = Some((agent_id.clone(), cell));
            }
            DomainEvent::AgentMoved { agent_id, to, .. } => {
                let current = state.agents.get(agent_id);
                prepared.agent =
                    current
                        .zip(prepare_agent_move(current, *to, now))
                        .map(|(cell, moved)| {
                            let mut cell = cell.clone();
                            cell.state.pos = moved.pos;
                            cell.last_active = moved.last_active;
                            (agent_id.clone(), cell)
                        });
            }
            DomainEvent::ActionAccepted { actor_id, .. } => {
                prepared.agent = unchanged_agent(state, actor_id);
            }
            DomainEvent::ActionRejected { .. } => {}
            DomainEvent::Observation { observation } => {
                prepared.agent = unchanged_agent(state, &observation.agent_id);
            }
            DomainEvent::BodyAttributesUpdated { agent_id, view, .. } => {
                let mut cell = required_agent(state, agent_id)?;
                let fields = prepare_body_scalar_fields(
                    Some(&cell.state.body_view),
                    BodyScalarChange::Replace(view),
                    now,
                )
                .expect("required agent exists before body scalar preparation");
                apply_body_scalar_fields(&mut cell.state.body_view, &mut cell.last_active, fields);
                prepared.agent = Some((agent_id.clone(), cell));
            }
            DomainEvent::BodyAttributesRejected { agent_id, .. }
            | DomainEvent::BodyInterfaceExpandRejected { agent_id, .. } => {
                let mut cell = required_agent(state, agent_id)?;
                let fields = prepare_body_scalar_fields(
                    Some(&cell.state.body_view),
                    BodyScalarChange::Touch,
                    now,
                )
                .expect("required agent exists before body scalar preparation");
                apply_body_scalar_fields(&mut cell.state.body_view, &mut cell.last_active, fields);
                prepared.agent = Some((agent_id.clone(), cell));
            }
            DomainEvent::BodyInterfaceExpanded {
                agent_id,
                slot_capacity,
                expansion_level,
                consumed_item_id,
                new_slot_id,
                slot_type,
            } => {
                let mut cell = required_agent(state, agent_id)?;
                let consumption = match cell
                    .state
                    .body_state
                    .consume_interface_module_item_with_work(consumed_item_id, |_, _| {
                        Ok::<(), core::convert::Infallible>(())
                    }) {
                    Ok(result) => result,
                    Err(never) => match never {},
                };
                consumption.map_err(|reason| WorldError::ResourceBalanceInvalid {
                    reason: BodyInterfaceConsumptionError { agent_id, reason }.to_string(),
                })?;
                cell.state.body_state.slot_capacity = *slot_capacity;
                cell.state.body_state.expansion_level = *expansion_level;
                if !cell
                    .state
                    .body_state
                    .slots
                    .iter()
                    .any(|slot| slot.slot_id == *new_slot_id)
                {
                    cell.state.body_state.slots.push(BodyModuleSlot {
                        slot_id: new_slot_id.clone(),
                        slot_type: *slot_type,
                        installed_module: None,
                        locked: false,
                    });
                }
                cell.last_active = now;
                prepared.agent = Some((agent_id.clone(), cell));
            }
            DomainEvent::GameplayPolicyUpdated {
                operator_agent_id,
                electricity_tax_bps,
                data_tax_bps,
                power_trade_fee_bps,
                max_open_contracts_per_agent,
                blocked_agents,
                forbidden_location_ids,
            } => {
                let mut cell = required_agent(state, operator_agent_id)?;
                let policy = GameplayPolicyState {
                    electricity_tax_bps: *electricity_tax_bps,
                    data_tax_bps: *data_tax_bps,
                    power_trade_fee_bps: *power_trade_fee_bps,
                    max_open_contracts_per_agent: *max_open_contracts_per_agent,
                    blocked_agents: normalized_values(blocked_agents),
                    forbidden_location_ids: normalized_values(forbidden_location_ids),
                    updated_at: now,
                };
                cell.last_active = now;
                prepared.industry_progress = Some(refreshed_industry_progress(state, &policy, now));
                prepared.gameplay_policy = Some(policy);
                prepared.agent = Some((operator_agent_id.clone(), cell));
            }
            DomainEvent::MaterialProfileGoverned {
                operator_agent_id,
                proposal_id,
                profile,
            } => {
                super::profile_governance_validation::validate_operator(
                    state.agents.get(operator_agent_id),
                    operator_agent_id,
                    *proposal_id,
                    "material",
                )?;
                super::profile_governance_validation::validate_material_profile(
                    *proposal_id,
                    profile,
                )?;
                let mut cell = required_agent(state, operator_agent_id)?;
                cell.last_active = now;
                prepared.material_profile = Some((profile.kind.clone(), profile.clone()));
                prepared.agent = Some((operator_agent_id.clone(), cell));
            }
            _ => unreachable!("core/policy preparation called with unsupported event"),
        }
        Ok(prepared)
    }

    pub fn matches_event(&self, event: &DomainEvent) -> bool {
        &self.event == event
    }

    pub fn install_infallible(self, state: &mut WorldState) {
        state.materials = self.materials;
        state
            .material_ledgers
            .insert(MaterialLedgerId::world(), self.world_materials);
        if let Some((id, cell)) = self.agent {
            state.agents.insert(id, cell);
        }
        if let Some(policy) = self.gameplay_policy {
            state.gameplay_policy = policy;
        }
        if let Some(progress) = self.industry_progress {
            state.industry_progress = progress;
        }
        if let Some((kind, profile)) = self.material_profile {
            state.material_profiles.insert(kind, profile);
        }
    }

    pub fn serialize_agents<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let mut updates = BTreeMap::new();
        if let Some((id, cell)) = &self.agent {
            let mut cell = cell.clone();
            if self.event.agent_id() == Some(id.as_str()) {
                cell.mailbox.push_back(self.event.clone());
            }
            updates.insert(id.clone(), cell);
        }
        out.serialize_field(
            "agents",
            &SparseMap {
                base: &state.agents,
                updates: &updates,
            },
        )
    }

    pub fn serialize_materials<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field("materials", &self.materials)?;
        let updates = BTreeMap::from([(MaterialLedgerId::world(), self.world_materials.clone())]);
        out.serialize_field(
            "material_ledgers",
            &SparseMap {
                base: &state.material_ledgers,
                updates: &updates,
            },
        )
    }

    pub fn serialize_profile<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let updates = self.material_profile.clone().into_iter().collect();
        out.serialize_field(
            "material_profiles",
            &SparseMap {
                base: &state.material_profiles,
                updates: &updates,
            },
        )
    }

    pub fn projected_progress<'a>(&'a self, state: &'a WorldState) -> &'a IndustryProgressState {
        self.industry_progress
            .as_ref()
            .unwrap_or(&state.industry_progress)
    }

    pub fn projected_policy<'a>(&'a self, state: &'a WorldState) -> &'a GameplayPolicyState {
        self.gameplay_policy
            .as_ref()
            .unwrap_or(&state.gameplay_policy)
    }
}

fn required_agent(state: &WorldState, agent_id: &str) -> Result<AgentCell, WorldError> {
    state
        .agents
        .get(agent_id)
        .cloned()
        .ok_or_else(|| WorldError::AgentNotFound {
            agent_id: agent_id.to_string(),
        })
}

fn unchanged_agent(state: &WorldState, agent_id: &str) -> Option<(String, AgentCell)> {
    state
        .agents
        .get(agent_id)
        .cloned()
        .map(|cell| (agent_id.to_string(), cell))
}

fn normalized_values(values: &[String]) -> Vec<String> {
    let mut normalized = values
        .iter()
        .filter_map(|value| match value.trim() {
            "" => None,
            value => Some(value.to_string()),
        })
        .collect::<Vec<_>>();
    normalized.sort();
    normalized.dedup();
    normalized
}

fn refreshed_industry_progress(
    state: &WorldState,
    policy: &GameplayPolicyState,
    now: WorldTime,
) -> IndustryProgressState {
    let mut progress = state.industry_progress.clone();
    let jobs = state
        .factories
        .values()
        .map(|factory| factory.production.completed_jobs)
        .sum::<u64>();
    let stable = state
        .factories
        .values()
        .any(super::industry_transition::factory_has_canonical_stable_line);
    let governed = policy.electricity_tax_bps > 0 || policy.data_tax_bps > 0;
    let next = super::industry_transition::industry_stage_for_progress(
        stable,
        jobs,
        progress.completed_material_transits,
        governed,
    );
    if next != progress.stage {
        progress.stage = next;
        progress.stage_updated_at = now;
    }
    progress
}

pub use oasis7_world_state_owned_graph::state::core_policy_transition::normalized_material_source;

fn normalized_materials(state: &WorldState) -> (BTreeMap<String, i64>, BTreeMap<String, i64>) {
    let world = normalized_material_source(
        state.material_ledgers.get(&MaterialLedgerId::world()),
        &state.materials,
    )
    .clone();
    (world.clone(), world)
}

fn invalid(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}

struct SparseMap<'a, K, V> {
    base: &'a BTreeMap<K, V>,
    updates: &'a BTreeMap<K, V>,
}

impl<K: Ord + Serialize, V: Serialize> Serialize for SparseMap<'_, K, V> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.base.len() + self.updates.len()))?;
        let mut base = self.base.iter().peekable();
        let mut updates = self.updates.iter().peekable();
        while base.peek().is_some() || updates.peek().is_some() {
            let ordering = match (base.peek(), updates.peek()) {
                (Some((base_key, _)), Some((update_key, _))) => Some(update_key.cmp(base_key)),
                (None, Some(_)) => Some(std::cmp::Ordering::Less),
                _ => None,
            };
            match ordering {
                Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal) => {
                    let (update_key, update_value) = updates.next().expect("update is present");
                    map.serialize_entry(update_key, update_value)?;
                    if ordering == Some(std::cmp::Ordering::Equal) {
                        base.next();
                    }
                }
                None | Some(std::cmp::Ordering::Greater) => {
                    let (key, value) = base.next().expect("base is present");
                    map.serialize_entry(key, value)?;
                }
            }
        }
        map.end()
    }
}

#[cfg(test)]
#[path = "core_policy_move_tests.rs"]
mod move_tests;

#[cfg(test)]
#[path = "core_policy_registration_tests.rs"]
mod registration_tests;

#[cfg(test)]
#[path = "core_policy_transition/body_fields_tests.rs"]
mod body_fields_tests;

#[cfg(test)]
mod normalized_materials_owned_graph_tests {
    use super::*;
    use crate::control_page_cbor::ControlPageContext;
    use oasis7_formal_protocol::incremental_value::ValueIoBudget;
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::CanonicalCborWorkV1;

    type Balances = BTreeMap<String, i64>;

    fn work() -> CanonicalCborWorkV1 {
        CanonicalCborWorkV1 {
            visits_remaining: 100_000,
            bytes_remaining: 8 << 20,
            max_depth: 64,
            max_map_keys: 1024,
            max_key_bytes: 1 << 16,
        }
    }
    fn quota() -> ValueIoBudget {
        ValueIoBudget {
            nodes_remaining: 100_000,
            read_bytes_remaining: 8 << 20,
            write_bytes_remaining: 8 << 20,
        }
    }
    fn balance(value: i64) -> Balances {
        BTreeMap::from([("ore".to_owned(), value)])
    }

    #[test]
    fn normalized_materials_match_original_core_source_for_missing_empty_and_conflicting_world() {
        for world in [None, Some(Balances::new()), Some(balance(9))] {
            for compat in [Balances::new(), balance(3)] {
                let mut original = WorldState {
                    materials: compat.clone(),
                    ..Default::default()
                };
                if let Some(world) = &world {
                    original
                        .material_ledgers
                        .insert(MaterialLedgerId::world(), world.clone());
                }
                let event = DomainEvent::AgentMoved {
                    agent_id: "absent".into(),
                    from: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
                    to: oasis7_agent_api::world_action::GeoPos::new(1, 0, 0),
                };
                PreparedCorePolicyEvent::prepare(&original, &event, 1)
                    .unwrap()
                    .install_infallible(&mut original);
                let memory = MemoryBudget::new(16 << 20, 0).unwrap();
                let mut io = quota();
                let mut ctx =
                    ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
                let owned = ctx
                    .construct_tick_normalized_materials(world.as_ref(), &compat, 1 << 20)
                    .unwrap();
                assert_eq!(owned.materials(), &original.materials);
                assert_eq!(
                    owned.world_materials(),
                    original
                        .material_ledgers
                        .get(&MaterialLedgerId::world())
                        .unwrap()
                );
            }
        }
    }
}
