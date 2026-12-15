//! Optional ordinary approval trace. Reuse the two bounded snapshot decodes
//! and the publication reader's one pass over the authenticated journal.
//! Neither proposal metadata nor this trace authenticates a signer.
use super::{
    Error, GovernanceEvent, Material, Proposal, ProposalId, ProposalStatus, WorldEventBody, digest,
};
use crate::world::governance_proposal_transition::{
    ProposalFields, ProposalStatusView, ProposalTransitionInput as Input, plan_proposal_transition,
};
use crate::{ProposalDecision, World, WorldEvent};
use std::collections::BTreeMap;

pub(super) struct History<'a> {
    base: &'a World,
    before: &'a Material,
    allocator: u64,
    awaiting_queue: Option<(ProposalId, u64)>,
    expected: BTreeMap<ProposalId, Progress>,
}

// Move the final checkpoint's mutable fields aside on first touch. The row
// itself becomes temporary replay storage. Manifest, patch and author stay
// in the original decoded row, even when the source event is cold.
struct Progress {
    status: ProposalStatus,
    queued: Option<u64>,
    not_before: Option<u64>,
    epoch: Option<u64>,
    ticks: u64,
}

impl Progress {
    fn from_plan(fields: ProposalFields<'_>) -> Self {
        use ProposalStatusView as View;
        // Only the bounded event's status strings survive the current read.
        let status = match fields.status {
            View::Proposed => ProposalStatus::Proposed,
            View::Shadowed { manifest_hash } => ProposalStatus::Shadowed {
                manifest_hash: manifest_hash.to_owned(),
            },
            View::Approved {
                manifest_hash,
                approver,
            } => ProposalStatus::Approved {
                manifest_hash: manifest_hash.to_owned(),
                approver: approver.to_owned(),
            },
            View::Rejected { reason } => ProposalStatus::Rejected {
                reason: reason.to_owned(),
            },
            View::Applied { manifest_hash } => ProposalStatus::Applied {
                manifest_hash: manifest_hash.to_owned(),
            },
        };
        Self {
            status,
            queued: fields.queued_at_tick,
            not_before: fields.not_before_tick,
            epoch: fields.activate_epoch,
            ticks: fields.timelock_ticks,
        }
    }

    fn install(self, row: &mut Proposal) -> Self {
        use std::mem::replace;
        Self {
            status: replace(&mut row.status, self.status),
            queued: replace(&mut row.queued_at_tick, self.queued),
            not_before: replace(&mut row.not_before_tick, self.not_before),
            epoch: replace(&mut row.activate_epoch, self.epoch),
            ticks: replace(&mut row.timelock_ticks, self.ticks),
        }
    }

    fn matches(&self, row: &Proposal) -> bool {
        self.status == row.status
            && self.queued == row.queued_at_tick
            && self.not_before == row.not_before_tick
            && self.epoch == row.activate_epoch
            && self.ticks == row.timelock_ticks
    }
}

impl<'a> History<'a> {
    pub(super) fn new(base: &'a World, next: &World, before: &'a Material) -> Result<Self, Error> {
        // This reader has no evidence for reusing an identifier across eras,
        // changing the governance policy or authenticating guardian actions.
        if before.proposal_id_era != 0
            || base.governance_execution_policy != next.governance_execution_policy
            || base.governance_emergency_brake_until_tick
                != next.governance_emergency_brake_until_tick
            || base.state.time > next.state.time
        {
            return Err("unsupported approval history boundary".into());
        }
        Ok(Self {
            base,
            before,
            allocator: before.next_proposal_id,
            awaiting_queue: None,
            expected: BTreeMap::new(),
        })
    }

    pub(super) fn observe(
        &mut self,
        event: &WorldEvent,
        current: &mut Material,
        remaining: &mut u64,
        check: &mut impl FnMut() -> Result<(), String>,
    ) -> Result<(), Error> {
        let queued = self.awaiting_queue.take();
        // Approval and its queue entry are one publication in both ordinary
        // and paged execution. Even a non-governance event breaks the pair.
        if queued.is_some()
            && !matches!(
                &event.body,
                WorldEventBody::Governance(GovernanceEvent::Queued { .. })
            )
        {
            return Err("approval missing adjacent queue".into());
        }
        let WorldEventBody::Governance(governance) = &event.body else {
            return Ok(());
        };
        if matches!(
            governance,
            GovernanceEvent::EmergencyVetoed { .. }
                | GovernanceEvent::EmergencyBrakeReleased { .. }
                | GovernanceEvent::EmergencyBrakeActivated { .. }
        ) {
            return Err("guardian transitions require separate verification".into());
        }
        let Some(input) = Input::from_event(governance, &mut |_| check().map_err(Error::Budget))?
        else {
            return Ok(());
        };
        let id = input.proposal_id();
        let row = current
            .proposals
            .get_mut(&id)
            .ok_or("missing successor proposal")?;
        let touched = self.expected.contains_key(&id);
        let previous = if touched {
            Some(&*row)
        } else {
            self.before.proposals.get(&id)
        };
        let time = event.time;
        let policy = &self.base.governance_execution_policy;
        match input {
            Input::Proposed { .. } => {
                if previous.is_some() || World::preview_next_proposal_id(self.allocator, 0).0 != id
                {
                    return Err("unexpected proposal allocation".into());
                }
            }
            Input::ShadowReport { manifest_hash, .. } => {
                if !matches!(previous.map(|p| &p.status), Some(ProposalStatus::Proposed))
                    || manifest_hash.len() != 64
                    || manifest_hash != digest(&row.manifest, remaining, check)?
                {
                    return Err("invalid proposal shadow history".into());
                }
            }
            Input::Approved { decision, .. } => {
                let prior = previous.ok_or("approval missing proposal")?;
                if matches!(
                    prior.status,
                    ProposalStatus::Rejected { .. } | ProposalStatus::Applied { .. }
                ) {
                    return Err("decision after terminal proposal".into());
                }
                if matches!(decision, ProposalDecision::Approve) {
                    // A shadow from an earlier step has no local report to
                    // check. Recompute its original hash before accepting it.
                    if !touched
                        && let ProposalStatus::Shadowed { manifest_hash } = &prior.status
                        && *manifest_hash != digest(&prior.manifest, remaining, check)?
                    {
                        return Err("inherited shadow digest mismatch".into());
                    }
                    self.awaiting_queue = Some((id, time));
                }
            }
            Input::Queued {
                queued_at_tick,
                not_before_tick,
                activate_epoch,
                timelock_ticks,
                ..
            } => {
                if queued != Some((id, time))
                    || queued_at_tick != time
                    || timelock_ticks != policy.timelock_ticks
                    || not_before_tick != time.saturating_add(timelock_ticks)
                    || activate_epoch
                        != self
                            .base
                            .governance_epoch_for_time(time)
                            .saturating_add(policy.activation_delay_epochs)
                {
                    return Err("approval queue policy mismatch".into());
                }
            }
            Input::Applied { .. } => {
                let prior = previous.ok_or("application missing proposal")?;
                let queued_at = prior.queued_at_tick.ok_or("application missing queue")?;
                let not_before = prior
                    .not_before_tick
                    .ok_or("application missing timelock")?;
                let epoch = prior
                    .activate_epoch
                    .ok_or("application missing activation epoch")?;
                if (!touched && queued_at > self.base.state.time)
                    || prior.timelock_ticks != policy.timelock_ticks
                    || not_before != queued_at.saturating_add(prior.timelock_ticks)
                    || epoch
                        != self
                            .base
                            .governance_epoch_for_time(queued_at)
                            .saturating_add(policy.activation_delay_epochs)
                    || time < not_before
                    || self.base.governance_epoch_for_time(time) < epoch
                    || self
                        .base
                        .governance_emergency_brake_until_tick
                        .is_some_and(|until| time < until)
                {
                    return Err("application outside approved timeline".into());
                }
            }
        }
        // The event byte budget has already admitted the complete input.
        // Preserve cancellation at each read/comparison of the shared reducer.
        let plan = plan_proposal_transition(input, previous, self.allocator, 0, |_| {
            check().map_err(Error::Budget)
        })?
        .map_err(|_| Error::Invalid("invalid proposal transition".into()))?;
        if let Some(update) = plan.allocator_update() {
            if update.next_proposal_id_era != 0 {
                return Err("proposal allocator rollover".into());
            }
            self.allocator = update.next_proposal_id;
        }
        check().map_err(Error::Budget)?;
        let progress = Progress::from_plan(plan.fields);
        let old = progress.install(row);
        self.expected.entry(id).or_insert(old);
        Ok(())
    }

    pub(super) fn finish(&self, current: &Material, submitted: usize) -> Result<(), Error> {
        if self.awaiting_queue.is_some()
            || self.allocator != current.next_proposal_id
            || self.before.proposals.len().checked_add(submitted) != Some(current.proposals.len())
        {
            return Err("incomplete approval history".into());
        }
        Ok(())
    }

    pub(super) fn verify_row(
        &self,
        id: ProposalId,
        row: &Proposal,
        submitted: bool,
    ) -> Result<(), Error> {
        if id != row.id {
            return Err("approval proposal key mismatch".into());
        }
        let old = self.before.proposals.get(&id);
        match self.expected.get(&id) {
            None if old == Some(row) => Ok(()),
            // The publication reader checked the payload against Proposed.
            Some(expected) if submitted && expected.matches(row) => Ok(()),
            Some(expected)
                if expected.matches(row)
                    && old.is_some_and(|prior| {
                        prior.id == id
                            && prior.manifest == row.manifest
                            && prior.author == row.author
                            && prior.patch == row.patch
                            && prior.base_manifest_hash == row.base_manifest_hash
                    }) =>
            {
                Ok(())
            }
            _ => Err("checkpoint proposal differs from approval history".into()),
        }
    }
}
