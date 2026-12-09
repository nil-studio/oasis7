//! Funded original alliance membership history and controller bindings.
use super::{
    OrganizationAvailabilityError, OrganizationAvailabilityRead, OrganizationControllerBindingV1,
    OrganizationRegistrationChange, invalid,
    registration::{Funding, borrowed_owner, own_owner},
};
use crate::{
    DomainEvent,
    control_page_cbor::{ControlPageContext, ControlPageError},
    world_rules::availability_work::{self, Failure, Meter, allocation_limit},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use std::mem::size_of;

#[derive(Debug)]
pub enum OrganizationMembershipChange {
    Join {
        joined: u64,
        event_ref: String,
        binding: OrganizationControllerBindingV1,
    },
    Leave {
        left: u64,
    },
    CreateHistory,
}

#[derive(Debug)]
pub struct OrganizationMembershipDelta {
    pub organization_id: String,
    pub member_id: String,
    pub change: OrganizationMembershipChange,
}

/// Destination strings and scalars. The publisher retains map/vector capacity
/// and installs the edits in the same order as the original event journal.
#[derive(Debug)]
pub struct OwnedOrganizationMembershipDelta {
    change: OrganizationMembershipDelta,
    fee: MemoryReservation,
}

impl OwnedOrganizationMembershipDelta {
    pub fn change(&self) -> &OrganizationMembershipDelta {
        &self.change
    }

    pub fn transfer_into(
        mut self,
        fee: &mut MemoryReservation,
    ) -> Result<OrganizationMembershipDelta, ControlPageError> {
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        Ok(self.change)
    }
}

struct History {
    present: bool,
    open: bool,
    found_reference: bool,
}

type Interval = (u64, Option<u64>, String);

impl History {
    fn from_intervals(
        intervals: Option<&[Interval]>,
        reference: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Self, ControlPageError> {
        let mut view = Self {
            present: intervals.is_some(),
            open: false,
            found_reference: false,
        };
        if let Some(intervals) = intervals {
            view.open = intervals.last().is_some_and(|(_, left, _)| left.is_none());
            for (_, _, existing) in intervals {
                meter.charge(1, existing.len().min(reference.len()))?;
                if existing == reference {
                    view.found_reference = true;
                    break;
                }
            }
        }
        Ok(view)
    }

    fn observe(
        &mut self,
        delta: &OrganizationMembershipDelta,
        reference: &str,
        meter: &mut Meter<'_>,
    ) -> Result<(), ControlPageError> {
        self.present = true;
        match &delta.change {
            OrganizationMembershipChange::Join { event_ref, .. } => {
                self.open = true;
                meter.charge(1, event_ref.len().min(reference.len()))?;
                self.found_reference |= event_ref == reference;
            }
            OrganizationMembershipChange::Leave { .. } => self.open = false,
            OrganizationMembershipChange::CreateHistory => {}
        }
        Ok(())
    }
}

fn history(
    read: OrganizationAvailabilityRead<'_>,
    organization: &str,
    member: &str,
    reference: &str,
    prior: &[&OwnedOrganizationMembershipDelta],
    meter: &mut Meter<'_>,
) -> availability_work::Result<History> {
    let mut retained: Option<&[Interval]> = None;
    if let Some(rules) = read.rules {
        let history = &rules.organization_continuity.membership_history;
        meter.lookup(history.len(), organization.len())?;
        if let Some(members) = history.get(organization) {
            meter.lookup(members.len(), member.len())?;
            retained = members.get(member).map(Vec::as_slice);
        }
    }
    for delta in read.staged_registrations(meter)?.rev() {
        meter.charge(1, delta.organization_id.len().min(organization.len()))?;
        if delta.organization_id == organization
            && let OrganizationRegistrationChange::Enable { members, .. } = &delta.change
        {
            retained = None;
            for initial in members {
                meter.charge(1, initial.member_id.len().min(member.len()))?;
                if initial.member_id == member {
                    retained = Some(std::slice::from_ref(&initial.interval));
                    break;
                }
            }
            break;
        }
    }
    let mut view = History::from_intervals(retained, reference, meter)?;
    for stage in prior {
        if !meter
            .memory
            .is_some_and(|memory| stage.fee.uses_budget(memory))
        {
            return Err(ControlPageError::Invalid("organization membership prior owner").into());
        }
        let delta = stage.change();
        meter.charge(
            1,
            delta
                .organization_id
                .len()
                .min(organization.len())
                .saturating_add(delta.member_id.len().min(member.len())),
        )?;
        if delta.organization_id == organization && delta.member_id == member {
            view.observe(delta, reference, meter)?;
        }
    }
    Ok(view)
}

struct MembershipEvent<'a> {
    organization: &'a str,
    member: &'a str,
    joined: bool,
    original: &'a DomainEvent,
}

impl<'a> MembershipEvent<'a> {
    fn from_event(original: &'a DomainEvent) -> Option<Self> {
        let (organization, member, joined) = match original {
            DomainEvent::AllianceJoined {
                alliance_id,
                member_agent_id,
                ..
            } => (alliance_id, member_agent_id, true),
            DomainEvent::AllianceLeft {
                alliance_id,
                member_agent_id,
                ..
            } => (alliance_id, member_agent_id, false),
            _ => return None,
        };
        Some(Self {
            organization,
            member,
            joined,
            original,
        })
    }

    fn prepare(
        self,
        read: OrganizationAvailabilityRead<'_>,
        prior: &[&OwnedOrganizationMembershipDelta],
        now: u64,
        maximum: usize,
        meter: &mut Meter<'_>,
    ) -> availability_work::Result<Option<OwnedOrganizationMembershipDelta>> {
        if self.member.is_empty()
            || now == 0
            || read.registration(self.organization, meter)?.is_none()
        {
            return Ok(None);
        }
        let (event_ref, _digest_fee) = meter.hash_json(self.original)?;
        let view = history(
            read,
            self.organization,
            self.member,
            &event_ref,
            prior,
            meter,
        )?;
        if view.found_reference || (!self.joined && !view.open && view.present) {
            return Ok(None);
        }

        if self.joined && view.open {
            return Err(invalid("organization_membership_already_open").into());
        }
        let owner = self
            .joined
            .then(|| borrowed_owner(read, self.member, meter))
            .transpose()?;
        let mut funding = Funding::new(meter, maximum)?;
        funding.add(meter, size_of::<OrganizationMembershipDelta>())?;
        funding.add(meter, self.organization.len())?;
        funding.add(meter, self.member.len())?;
        let change = if let Some(owner) = owner {
            let binding = own_owner(owner, meter, &mut funding)?;
            funding.add(meter, event_ref.capacity())?;
            OrganizationMembershipChange::Join {
                joined: now,
                event_ref,
                binding,
            }
        } else if view.open {
            OrganizationMembershipChange::Leave { left: now }
        } else {
            OrganizationMembershipChange::CreateHistory
        };
        Ok(Some(OwnedOrganizationMembershipDelta {
            change: OrganizationMembershipDelta {
                organization_id: self.organization.to_owned(),
                member_id: self.member.to_owned(),
                change,
            },
            fee: funding.fee.ok_or_else(allocation_limit)?,
        }))
    }
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn prepare_organization_membership(
        &mut self,
        read: OrganizationAvailabilityRead<'_>,
        prior: &[&OwnedOrganizationMembershipDelta],
        event: &DomainEvent,
        now: u64,
        maximum: usize,
    ) -> Result<Option<OwnedOrganizationMembershipDelta>, OrganizationAvailabilityError> {
        match self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let Some(event) = MembershipEvent::from_event(event) else {
                return Ok(Ok(None));
            };
            let memory = ctx.memory_budget().clone();
            let diagnostic = memory.reserve(1024, MemoryClass::Ordinary)?;
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            let mut meter = Meter {
                work: &mut work,
                memory: Some(&memory),
            };
            match event.prepare(read, prior, now, maximum, &mut meter) {
                Ok(delta) => Ok(Ok(delta)),
                Err(Failure::Control(error)) => Err(error),
                Err(Failure::Rule(error)) => Ok(Err(diagnostic.retain(error))),
            }
        }) {
            Ok(Ok(delta)) => Ok(delta),
            Ok(Err(error)) => Err(OrganizationAvailabilityError::Rejected(error)),
            Err(error) => Err(OrganizationAvailabilityError::Control(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::registration::tests::{
        approve, attach_estate, enable, fixture, hot_install, io, work,
    };
    use super::*;
    use oasis7_proto::memory_budget::MemoryBudget;

    #[test]
    fn paid_membership_preserves_native_reference_binding_and_latest_interval() {
        const LIMIT: usize = 1 << 23;
        let mut base = fixture();
        attach_estate(&mut base);
        let enable = enable(&base);
        approve(&mut base, &enable);
        hot_install(&mut base, &enable, 4);
        let join = DomainEvent::AllianceJoined {
            operator_agent_id: "owner".into(),
            alliance_id: "org".into(),
            member_agent_id: "external".into(),
        };
        let leave = DomainEvent::AllianceLeft {
            operator_agent_id: "owner".into(),
            alliance_id: "org".into(),
            member_agent_id: "external".into(),
        };
        let read = OrganizationAvailabilityRead::from_world(&base);
        let pool = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();

        let joined = ctx
            .prepare_organization_membership(read, &[], &join, 5, LIMIT)
            .unwrap()
            .unwrap();
        let digest = crate::util::hash_json(&join).unwrap();
        let mut expected = base
            .world_rules
            .as_ref()
            .unwrap()
            .organization_continuity
            .clone();
        expected
            .record_membership_from_event(&base, "org", "external", 5, &digest, true)
            .unwrap();
        match &joined.change().change {
            OrganizationMembershipChange::Join {
                joined,
                event_ref,
                binding,
            } => {
                assert_eq!(*joined, 5);
                assert_eq!(
                    event_ref,
                    &expected.membership_history["org"]["external"][0].2
                );
                assert_eq!(
                    binding,
                    &expected.registrations["org"].membership_controller_bindings["external"]
                );
            }
            other => panic!("unexpected native membership: {other:?}"),
        }
        let closed = ctx
            .prepare_organization_membership(read, &[&joined], &leave, 6, LIMIT)
            .unwrap()
            .unwrap();
        assert!(matches!(
            closed.change().change,
            OrganizationMembershipChange::Leave { left: 6 }
        ));
        assert!(
            ctx.prepare_organization_membership(read, &[&joined, &closed], &join, 7, LIMIT)
                .unwrap()
                .is_none()
        );
        let missing = ctx
            .prepare_organization_membership(read, &[], &leave, 6, LIMIT)
            .unwrap()
            .unwrap();
        assert!(matches!(
            missing.change().change,
            OrganizationMembershipChange::CreateHistory
        ));
        assert!(
            ctx.prepare_organization_membership(read, &[], &join, 5, 0)
                .is_err()
        );
    }
}
