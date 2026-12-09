//! Funded organization configuration and activity source registration.
use super::*;
use crate::DomainEvent;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use crate::world_rules::WorldRuleReceiptV1;
use crate::world_rules::availability_work::{self, Failure, Meter, allocation_limit};
use availability::{Event, check_organization_binding, checked_sum, prepare_commit};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use std::mem::size_of;

#[path = "organization_registration_reducer.rs"]
mod reducer;
pub(super) use reducer::{
    borrowed_owner, check_approval, counterparty_external, own_owner, select_registration,
};

#[derive(Debug)]
pub struct OrganizationRegistrationMember {
    pub member_id: String,
    pub interval: (u64, Option<u64>, String),
}

#[derive(Debug)]
pub enum OrganizationRegistrationChange {
    Enable {
        registration: Box<OrganizationRegistrationV1>,
        members: Vec<OrganizationRegistrationMember>,
        assets: Vec<(String, OrganizationManifestAssetV1)>,
        effects: Vec<(String, String)>,
    },
    RegisterActivityContract {
        contract_id: String,
        source: Box<OrganizationActivityContractSourceV1>,
        start_observation: Option<u64>,
        pause: Option<String>,
    },
}

/// Newly owned registration rows or one source insertion. Installation must
/// supply the candidate's map and retained interval container backing.
#[derive(Debug)]
pub struct OrganizationRegistrationDelta {
    pub organization_id: String,
    pub change: OrganizationRegistrationChange,
    pub receipt: (String, WorldRuleReceiptV1),
    pub governance_effect: Option<(String, String)>,
    pub activity: Option<(String, u64)>,
}

#[derive(Debug)]
pub struct OwnedOrganizationRegistrationDelta {
    change: OrganizationRegistrationDelta,
    fee: MemoryReservation,
}

impl OwnedOrganizationRegistrationDelta {
    pub fn change(&self) -> &OrganizationRegistrationDelta {
        &self.change
    }

    pub fn reserved_owned_bytes(&self) -> usize {
        self.fee.bytes()
    }

    pub fn transfer_into(
        mut self,
        fee: &mut MemoryReservation,
    ) -> Result<OrganizationRegistrationDelta, ControlPageError> {
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        Ok(self.change)
    }
}

impl OrganizationRegistrationChange {
    pub(super) fn install(self, state: &mut OrganizationContinuityStateV1, organization_id: &str) {
        match self {
            Self::Enable {
                registration,
                members,
                assets,
                effects,
            } => {
                state.assets.extend(assets);
                state.consumed_effects.extend(effects);
                let history = state
                    .membership_history
                    .entry(organization_id.to_owned())
                    .or_default();
                for row in members {
                    history.entry(row.member_id).or_default().push(row.interval);
                }
                state
                    .registrations
                    .insert(organization_id.to_owned(), *registration);
            }
            Self::RegisterActivityContract {
                contract_id,
                source,
                start_observation,
                pause,
            } => {
                let registration = state
                    .registrations
                    .get_mut(organization_id)
                    .expect("validated registration");
                if let Some(now) = start_observation {
                    registration.activity_observation_started_at_world_tick = Some(now);
                    registration.activity_close_cursor_world_tick = now.saturating_sub(1);
                    registration.activity_evidence_complete_through_world_tick =
                        now.saturating_sub(1);
                    registration.activity_close_hash = None;
                    registration.activity_last_closed_event_id = None;
                    registration.activity_last_closed_event_hash = None;
                }
                registration.activity_sources.insert(contract_id, *source);
                if pause.is_some() {
                    registration.activity_evidence_paused_reason = pause;
                }
            }
        }
    }
}

pub(super) fn registration_subject(command: &Command) -> Option<(&str, &str)> {
    match command {
        Command::Enable {
            organization_id, ..
        } => Some((organization_id, organization_id)),
        Command::RegisterActivityContract {
            organization_id,
            contract_id,
            ..
        } => Some((organization_id, contract_id)),
        _ => None,
    }
}

/// Accumulate only destination ownership. Temporary parser/lookup reservations
/// have separate lifetimes and cannot be transferred to the candidate.
pub(super) struct Funding {
    pub(super) fee: Option<MemoryReservation>,
    maximum: usize,
}

impl Funding {
    pub(super) fn hot() -> Self {
        Self {
            fee: None,
            maximum: usize::MAX,
        }
    }

    pub(super) fn new(meter: &Meter<'_>, maximum: usize) -> Result<Self, ControlPageError> {
        Ok(Self {
            fee: meter.reserve(0)?,
            maximum,
        })
    }

    pub(super) fn add(
        &mut self,
        meter: &mut Meter<'_>,
        bytes: usize,
    ) -> Result<(), ControlPageError> {
        meter.charge(1, bytes)?;
        let Some(fee) = &mut self.fee else {
            return Ok(());
        };
        if fee
            .bytes()
            .checked_add(bytes)
            .ok_or_else(allocation_limit)?
            > self.maximum
        {
            return Err(allocation_limit());
        }
        let mut next = meter.reserve(bytes)?.expect("paid registration meter");
        fee.merge(&mut next).map_err(ControlPageError::Invalid)
    }

    pub(super) fn list<T>(
        &mut self,
        meter: &mut Meter<'_>,
        count: usize,
    ) -> Result<Vec<T>, ControlPageError> {
        let bytes = size_of::<T>()
            .checked_mul(count)
            .ok_or_else(allocation_limit)?;
        self.add(meter, bytes)?;
        Ok(Vec::with_capacity(count))
    }
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Prepare a new registration or attach one activity source. Earlier
    /// availability and registration candidates are read from the same view.
    pub fn prepare_organization_registration(
        &mut self,
        read: OrganizationAvailabilityRead<'_>,
        event: &DomainEvent,
        now: u64,
        maximum_owned_bytes: usize,
    ) -> Result<Option<OwnedOrganizationRegistrationDelta>, OrganizationAvailabilityError> {
        match self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let memory = ctx.memory_budget().clone();
            // Original closed reasons and the typed writer's temporary codec
            // diagnostics are funded before any business rejection is built.
            let diagnostic = memory.reserve(1024, MemoryClass::Ordinary)?;
            let Some(input) = Event::read(event) else {
                return Ok(Err(
                    diagnostic.retain(invalid("unsupported organization registration event"))
                ));
            };
            let Some((organization_id, result_id)) = registration_subject(input.inner) else {
                return Ok(Err(
                    diagnostic.retain(invalid("unsupported organization registration event"))
                ));
            };
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            let mut meter = Meter {
                work: &mut work,
                memory: Some(&memory),
            };
            let mut funding = Funding::new(&meter, maximum_owned_bytes)?;
            let prepared = (|| {
                let Some(key) = prepare_commit(read, input, &mut meter)? else {
                    return Ok(None);
                };
                check_organization_binding(read, input, Some(organization_id), &mut meter)?;
                let change = select_registration(
                    read,
                    reducer::RegistrationRequest {
                        actor: input.actor,
                        key: &key.key,
                        command: input.command,
                        now,
                        world_binding: input.world_binding.unwrap_or(""),
                    },
                    &mut meter,
                    &mut funding,
                )?;
                Ok(Some((key, change)))
            })();
            let (key, change) = match prepared {
                Ok(Some(value)) => value,
                Ok(None) => return Ok(Ok(None)),
                Err(Failure::Rule(error)) => return Ok(Err(diagnostic.retain(error))),
                Err(Failure::Control(error)) => return Err(error),
            };
            let command_bytes = ctx.world_rule_command_clone_bytes(input.command)?;
            let proposal = input.command.governance_proposal();
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            funding.add(
                &mut Meter {
                    work: &mut work,
                    memory: Some(&memory),
                },
                checked_sum(&[
                    size_of::<OrganizationRegistrationDelta>(),
                    organization_id.len(),
                    result_id.len(),
                    input.request_id.len(),
                    input.actor.len(),
                    key.key.capacity(),
                    command_bytes,
                    proposal.map_or(0, |id| id.len().saturating_add(result_id.len())),
                    if input.action_id > 0 {
                        input.actor.len()
                    } else {
                        0
                    },
                ])?,
            )?;
            let change = OrganizationRegistrationDelta {
                organization_id: organization_id.to_owned(),
                change,
                receipt: (
                    key.key,
                    WorldRuleReceiptV1 {
                        request_id: input.request_id.to_owned(),
                        actor_id: input.actor.to_owned(),
                        command: input.command.clone(),
                        committed_at: now,
                        result_id: result_id.to_owned(),
                    },
                ),
                governance_effect: proposal.map(|id| (id.to_owned(), result_id.to_owned())),
                activity: (input.action_id > 0).then(|| (input.actor.to_owned(), now)),
            };
            drop(key.fee);
            Ok(Ok(Some(OwnedOrganizationRegistrationDelta {
                change,
                fee: funding.fee.expect("funded registration"),
            })))
        }) {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(error)) => Err(OrganizationAvailabilityError::Rejected(error)),
            Err(error) => Err(OrganizationAvailabilityError::Control(error)),
        }
    }
}

#[cfg(test)]
#[path = "organization_registration_tests.rs"]
pub(super) mod tests;

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_hot_registration(
    state: &WorldState,
    rules: &WorldRulesStateV1,
    continuity: &mut OrganizationContinuityStateV1,
    actor: &str,
    key: &str,
    command: &Command,
    now: u64,
    world_binding: &str,
) -> Result<String, WorldError> {
    let (organization_id, result_id) = registration_subject(command).expect("registration command");
    let command = WorldRuleCommandV1::OrganizationContinuity {
        command: command.clone(),
    };
    let change = select_registration(
        OrganizationAvailabilityRead::from_rules(state, Some(rules)),
        reducer::RegistrationRequest {
            actor,
            key,
            command: &command,
            now,
            world_binding,
        },
        &mut Meter {
            work: &mut |_, _| Ok(()),
            memory: None,
        },
        &mut Funding::hot(),
    )
    .map_err(|error| match error {
        Failure::Rule(error) => error,
        Failure::Control(_) => unreachable!("unmetered organization registration"),
    })?;
    change.install(continuity, organization_id);
    Ok(result_id.to_owned())
}
