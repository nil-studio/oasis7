//! Generic Tier-2 `KernelEscrowAdapter` enforcing L0 resource non-negativity, party survival &
//! caller authorization, per-`ResourceKind` net-zero conservation across `AgentCell` and
//! `escrow_holds`, and `admission_frozen` drain semantics (`DES-WR-SC32-V1` §4.2, §6, §7.1, §10.1).

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::world_action::ResourceKind;
use oasis7_world_state::{
    AgentCell, AgentEscrowResourceDeltaV1, EscrowAccountEndpointV1, EscrowHoldEffectIntentV1,
    EscrowHoldKeyV1, EscrowOperationKindV1, EscrowSlotRecordV1, InstitutionEscrowError,
    MAX_ESCROW_HOLDS_RECORDS, MAX_ESCROW_INTENTS_PER_COMMAND, WorldTime,
    derive_escrow_updates_digest_v1,
};

pub struct EscrowPlanningContext<'a> {
    pub target_instance_id: &'a str,
    pub authenticated_caller_agent_id: &'a str,
    pub admission_frozen: bool,
    pub now: WorldTime,
    pub base_agents: &'a BTreeMap<String, AgentCell>,
    pub staged_agents: &'a BTreeMap<String, AgentCell>,
    pub base_escrow_holds: &'a BTreeMap<EscrowHoldKeyV1, EscrowSlotRecordV1>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlannedEscrowSettlement {
    pub updated_agents: BTreeMap<String, AgentCell>,
    pub updated_slots: BTreeMap<EscrowHoldKeyV1, EscrowSlotRecordV1>,
    pub ordered_slot_updates: Vec<EscrowSlotRecordV1>,
    pub ordered_agent_deltas: Vec<AgentEscrowResourceDeltaV1>,
    pub escrow_digest: String,
}

fn apply_agent_delta(
    cell: &mut AgentCell,
    kind: ResourceKind,
    delta: i64,
) -> Result<(), InstitutionEscrowError> {
    let next = cell
        .state
        .resources
        .get(kind)
        .checked_add(delta)
        .ok_or_else(|| InstitutionEscrowError::conservation("agent balance overflow"))?;
    if next < 0 {
        return Err(InstitutionEscrowError::insufficient_balance(format!(
            "agent `{}` insufficient {kind:?}",
            cell.state.agent_id
        )));
    }
    cell.state
        .resources
        .set(kind, next)
        .map_err(|e| InstitutionEscrowError::insufficient_balance(format!("{e:?}")))
}

pub struct KernelEscrowAdapter;

pub type ReplayedEscrowSettlement = (
    BTreeMap<String, AgentCell>,
    BTreeMap<EscrowHoldKeyV1, EscrowSlotRecordV1>,
);

impl KernelEscrowAdapter {
    pub fn plan_command_escrow_intents(
        ctx: &EscrowPlanningContext<'_>,
        intents: &[EscrowHoldEffectIntentV1],
    ) -> Result<PlannedEscrowSettlement, InstitutionEscrowError> {
        if intents.len() > MAX_ESCROW_INTENTS_PER_COMMAND {
            return Err(InstitutionEscrowError::capacity("escrow intents"));
        }
        let mut working_agents: BTreeMap<String, AgentCell> = BTreeMap::new();
        let mut working_slots: BTreeMap<EscrowHoldKeyV1, EscrowSlotRecordV1> = BTreeMap::new();
        let mut net_agent_deltas: BTreeMap<(String, ResourceKind), i64> = BTreeMap::new();
        let mut net_total: BTreeMap<ResourceKind, i128> = BTreeMap::new();
        let mut new_slots = 0usize;

        for intent in intents {
            intent.validate()?;
            if intent.instance_id != ctx.target_instance_id {
                return Err(InstitutionEscrowError::target_mismatch(
                    "escrow intent target",
                ));
            }
            if ctx.admission_frozen && intent.operation == EscrowOperationKindV1::Hold {
                return Err(InstitutionEscrowError::frozen("Hold blocked while frozen"));
            }
            let slot_key = EscrowHoldKeyV1::new(&intent.instance_id, &intent.escrow_slot_id)?;
            if !working_slots.contains_key(&slot_key) {
                if let Some(base_slot) = ctx.base_escrow_holds.get(&slot_key) {
                    working_slots.insert(slot_key.clone(), base_slot.clone());
                } else {
                    if intent.operation != EscrowOperationKindV1::Hold {
                        return Err(InstitutionEscrowError::insufficient_balance("missing slot"));
                    }
                    new_slots += 1;
                    if ctx.base_escrow_holds.len().saturating_add(new_slots)
                        > MAX_ESCROW_HOLDS_RECORDS
                    {
                        return Err(InstitutionEscrowError::capacity("MAX_ESCROW_HOLDS_RECORDS"));
                    }
                    working_slots.insert(
                        slot_key.clone(),
                        EscrowSlotRecordV1 {
                            instance_id: intent.instance_id.clone(),
                            escrow_slot_id: intent.escrow_slot_id.clone(),
                            locked_resources: BTreeMap::new(),
                            authorized_parties: BTreeSet::from([ctx
                                .authenticated_caller_agent_id
                                .to_string()]),
                            created_at_tick: ctx.now,
                            updated_at_tick: ctx.now,
                            settled_operation_count: 0,
                        },
                    );
                }
            }
            {
                let slot = working_slots.get_mut(&slot_key).unwrap();
                if intent.operation == EscrowOperationKindV1::Hold {
                    slot.authorized_parties
                        .insert(ctx.authenticated_caller_agent_id.to_string());
                } else if !slot
                    .authorized_parties
                    .contains(ctx.authenticated_caller_agent_id)
                {
                    return Err(InstitutionEscrowError::unauthorized(
                        "caller not authorized",
                    ));
                }
            }
            for leg in &intent.legs {
                match leg.parse_endpoint()? {
                    EscrowAccountEndpointV1::Agent(agent_id) => {
                        if leg.delta < 0 && agent_id != ctx.authenticated_caller_agent_id {
                            return Err(InstitutionEscrowError::unauthorized("third-party debit"));
                        }
                        if intent.operation != EscrowOperationKindV1::Hold
                            && leg.delta > 0
                            && !working_slots[&slot_key]
                                .authorized_parties
                                .contains(&agent_id)
                        {
                            return Err(InstitutionEscrowError::unauthorized("recipient"));
                        }
                        if !working_agents.contains_key(&agent_id) {
                            let cell = ctx
                                .staged_agents
                                .get(&agent_id)
                                .or_else(|| ctx.base_agents.get(&agent_id))
                                .cloned()
                                .ok_or_else(|| {
                                    InstitutionEscrowError::unauthorized("missing agent")
                                })?;
                            working_agents.insert(agent_id.clone(), cell);
                        }
                        apply_agent_delta(
                            working_agents.get_mut(&agent_id).unwrap(),
                            leg.resource_kind,
                            leg.delta,
                        )?;
                        let acc = net_agent_deltas
                            .entry((agent_id, leg.resource_kind))
                            .or_insert(0);
                        *acc = acc.checked_add(leg.delta).ok_or_else(|| {
                            InstitutionEscrowError::conservation("delta overflow")
                        })?;
                    }
                    EscrowAccountEndpointV1::EscrowSlot(_) => {
                        let slot = working_slots.get_mut(&slot_key).unwrap();
                        let cur = slot
                            .locked_resources
                            .get(&leg.resource_kind)
                            .copied()
                            .unwrap_or(0);
                        let next = cur
                            .checked_add(leg.delta)
                            .ok_or_else(|| InstitutionEscrowError::conservation("slot overflow"))?;
                        if next < 0 {
                            return Err(InstitutionEscrowError::insufficient_balance("slot < 0"));
                        }
                        slot.locked_resources.insert(leg.resource_kind, next);
                    }
                }
                *net_total.entry(leg.resource_kind).or_insert(0) += i128::from(leg.delta);
            }
            let slot = working_slots.get_mut(&slot_key).unwrap();
            slot.updated_at_tick = ctx.now;
            slot.settled_operation_count = slot.settled_operation_count.saturating_add(1);
            slot.validate()?;
        }
        if net_total.values().any(|&net| net != 0) {
            return Err(InstitutionEscrowError::conservation("batch net != 0"));
        }
        let ordered_slot_updates: Vec<_> = working_slots.values().cloned().collect();
        let ordered_agent_deltas: Vec<_> = net_agent_deltas
            .into_iter()
            .filter(|(_, d)| *d != 0)
            .map(
                |((agent_id, resource_kind), delta)| AgentEscrowResourceDeltaV1 {
                    agent_id,
                    resource_kind,
                    delta,
                },
            )
            .collect();
        let escrow_digest = derive_escrow_updates_digest_v1(&ordered_slot_updates)?;
        Ok(PlannedEscrowSettlement {
            updated_agents: working_agents,
            updated_slots: working_slots,
            ordered_slot_updates,
            ordered_agent_deltas,
            escrow_digest,
        })
    }

    pub fn verify_and_plan_replayed_settlement(
        base_agents: &BTreeMap<String, AgentCell>,
        base_escrow_holds: &BTreeMap<EscrowHoldKeyV1, EscrowSlotRecordV1>,
        expected_instance_id: &str,
        expected_escrow_digest: &str,
        escrow_updates: &[EscrowSlotRecordV1],
        agent_escrow_deltas: &[AgentEscrowResourceDeltaV1],
    ) -> Result<ReplayedEscrowSettlement, InstitutionEscrowError> {
        if derive_escrow_updates_digest_v1(escrow_updates)? != expected_escrow_digest {
            return Err(InstitutionEscrowError::invalid_field(
                "escrow_digest",
                "mismatch",
            ));
        }
        let mut net_by_kind: BTreeMap<ResourceKind, i128> = BTreeMap::new();
        let mut updated_slots = BTreeMap::new();
        for slot in escrow_updates {
            slot.validate()?;
            if slot.instance_id != expected_instance_id {
                return Err(InstitutionEscrowError::target_mismatch(
                    "replay slot instance",
                ));
            }
            let key = slot.key();
            if updated_slots.contains_key(&key) {
                return Err(InstitutionEscrowError::invalid_field(
                    "escrow_updates",
                    "dup",
                ));
            }
            let prev = base_escrow_holds.get(&key);
            let kinds: BTreeSet<_> = slot
                .locked_resources
                .keys()
                .copied()
                .chain(
                    prev.into_iter()
                        .flat_map(|p| p.locked_resources.keys().copied()),
                )
                .collect();
            for kind in kinds {
                let before = prev
                    .and_then(|p| p.locked_resources.get(&kind).copied())
                    .unwrap_or(0);
                let after = slot.locked_resources.get(&kind).copied().unwrap_or(0);
                *net_by_kind.entry(kind).or_insert(0) += i128::from(after) - i128::from(before);
            }
            updated_slots.insert(key, slot.clone());
        }
        let mut updated_agents: BTreeMap<String, AgentCell> = BTreeMap::new();
        for d in agent_escrow_deltas {
            if d.delta == 0 {
                return Err(InstitutionEscrowError::invalid_field(
                    "agent_escrow_deltas",
                    "0",
                ));
            }
            if !updated_agents.contains_key(&d.agent_id) {
                let cell = base_agents
                    .get(&d.agent_id)
                    .cloned()
                    .ok_or_else(|| InstitutionEscrowError::unauthorized("replay agent missing"))?;
                updated_agents.insert(d.agent_id.clone(), cell);
            }
            apply_agent_delta(
                updated_agents.get_mut(&d.agent_id).unwrap(),
                d.resource_kind,
                d.delta,
            )?;
            *net_by_kind.entry(d.resource_kind).or_insert(0) += i128::from(d.delta);
        }
        if net_by_kind.values().any(|&net| net != 0) {
            return Err(InstitutionEscrowError::conservation("replay net != 0"));
        }
        Ok((updated_agents, updated_slots))
    }
}
