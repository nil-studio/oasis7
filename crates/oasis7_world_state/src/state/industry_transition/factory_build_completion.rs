//! Original FactoryBuilt replay decisions over borrowed current rows.
use super::*;
use std::{convert::Infallible, fmt, mem::size_of};

#[derive(Clone, Copy)]
pub struct FactoryBuildCompletion<'a> {
    pub job_id: ActionId,
    pub builder: &'a str,
    pub site_id: &'a str,
    pub spec: &'a FactoryModuleSpec,
}

impl<'a> FactoryBuildCompletion<'a> {
    pub fn from_event(event: &'a DomainEvent) -> Option<Self> {
        let DomainEvent::FactoryBuilt {
            job_id,
            builder_agent_id,
            site_id,
            spec,
        } = event
        else {
            return None;
        };
        Some(Self {
            job_id: *job_id,
            builder: builder_agent_id,
            site_id,
            spec,
        })
    }

    pub fn from_pending(job: &'a FactoryBuildJobState) -> Self {
        Self {
            job_id: job.job_id,
            builder: &job.builder_agent_id,
            site_id: &job.site_id,
            spec: &job.spec,
        }
    }
}

/// Reads from the currently admitted pending, terminal, and Factory maps.
/// Each implementation owns the actual cost of its lookups.
pub trait FactoryBuildCompletionSource<'rows> {
    type Error;

    fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;
    fn settled(&mut self, id: ActionId) -> Result<bool, Self::Error>;
    fn pending(&mut self, id: ActionId)
    -> Result<Option<&'rows FactoryBuildJobState>, Self::Error>;
    fn retired(&mut self, factory: &str) -> Result<bool, Self::Error>;
    fn active(&mut self, factory: &str) -> Result<Option<&'rows FactoryState>, Self::Error>;
}

#[derive(Debug)]
pub enum FactoryBuildCompletionError<'a, E> {
    Source(E),
    Rejected(FactoryBuildCompletionRejection<'a>),
}

#[derive(Debug)]
pub enum FactoryBuildCompletionRejection<'a> {
    SettledMismatch(ActionId),
    Missing(ActionId),
    Retired(&'a str),
    PendingMismatch(ActionId),
    Early {
        job_id: ActionId,
        ready_at: WorldTime,
        now: WorldTime,
    },
    Active(&'a str),
}

impl fmt::Display for FactoryBuildCompletionRejection<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SettledMismatch(id) => write!(
                out,
                "settled factory build completion does not match receipt: job_id={id}"
            ),
            Self::Missing(id) => write!(
                out,
                "factory build completion has no pending job: job_id={id}"
            ),
            Self::Retired(id) => write!(out, "factory built for retired identity: factory_id={id}"),
            Self::PendingMismatch(id) => write!(
                out,
                "factory build completion does not match pending commitment: job_id={id}"
            ),
            Self::Early {
                job_id,
                ready_at,
                now,
            } => write!(
                out,
                "factory build completion is early: job_id={job_id} ready_at={ready_at} now={now}"
            ),
            Self::Active(id) => write!(
                out,
                "factory build completion would overwrite active factory: factory_id={id}"
            ),
        }
    }
}

pub enum FactoryBuildCompletionDecision<'a> {
    MatchingReplay,
    Complete(FactoryBuildCompletionPlan<'a>),
}

/// A new Factory accepted by the original completion checks.
pub struct FactoryBuildCompletionPlan<'a> {
    input: FactoryBuildCompletion<'a>,
    pending: &'a FactoryBuildJobState,
    now: WorldTime,
}

impl<'a> FactoryBuildCompletionPlan<'a> {
    pub fn input(&self) -> FactoryBuildCompletion<'a> {
        self.input
    }

    pub fn site_location(&self) -> Option<&'a str> {
        self.pending.site_location_id.as_deref()
    }

    pub fn construction_receipt(&self) -> Option<&'a FactoryBuildPowerObligationV1> {
        self.pending.construction_power_obligation.as_ref()
    }

    /// Copy the original Factory after its owner has admitted the dynamic graph.
    pub fn factory(&self) -> FactoryState {
        let FactoryBuildCompletion {
            builder,
            site_id,
            spec,
            ..
        } = self.input;
        let site_ledger = MaterialLedgerId::site(site_id.to_owned());
        FactoryState {
            factory_id: spec.factory_id.clone(),
            site_id: site_id.to_owned(),
            builder_agent_id: builder.to_owned(),
            spec: spec.clone(),
            input_ledger: site_ledger.clone(),
            output_ledger: site_ledger,
            durability_ppm: 1_000_000,
            production: FactoryProductionState::default(),
            site_authority_revision: self.pending.site_authority_revision,
            site_location_id: self.pending.site_location_id.clone(),
            location_anchor_revision: self.pending.location_anchor_revision,
            construction_power_profile_key: self
                .construction_receipt()
                .map(|row| row.profile_key.clone()),
            construction_power_profile_revision: self
                .construction_receipt()
                .map(|row| row.profile_revision),
            built_at: self.now,
        }
    }
}

/// Preserve native lookup, equality and rejection order without cloning a
/// Factory or the root. A settled replay skips all pending/new-build checks.
pub fn decide_factory_build_completion<'a, S: FactoryBuildCompletionSource<'a>>(
    input: FactoryBuildCompletion<'a>,
    now: WorldTime,
    source: &mut S,
) -> Result<FactoryBuildCompletionDecision<'a>, FactoryBuildCompletionError<'a, S::Error>> {
    use FactoryBuildCompletionDecision::{Complete, MatchingReplay};
    use FactoryBuildCompletionError::{Rejected, Source};
    use FactoryBuildCompletionRejection::*;
    let job_id = input.job_id;
    let factory = input.spec.factory_id.as_str();
    if source.settled(job_id).map_err(Source)? {
        if let Some(previous) = source.active(factory).map_err(Source)?
            && same_commitment(
                input,
                &previous.builder_agent_id,
                &previous.site_id,
                &previous.spec,
                source,
            )
            .map_err(Source)?
        {
            return Ok(MatchingReplay);
        }
        return Err(Rejected(SettledMismatch(job_id)));
    }
    let pending = source
        .pending(job_id)
        .map_err(Source)?
        .ok_or(Rejected(Missing(job_id)))?;
    if source.retired(factory).map_err(Source)? {
        return Err(Rejected(Retired(factory)));
    }
    if !same_commitment(
        input,
        &pending.builder_agent_id,
        &pending.site_id,
        &pending.spec,
        source,
    )
    .map_err(Source)?
    {
        return Err(Rejected(PendingMismatch(job_id)));
    }
    if now < pending.ready_at {
        return Err(Rejected(Early {
            job_id,
            ready_at: pending.ready_at,
            now,
        }));
    }
    if source.active(factory).map_err(Source)?.is_some() {
        return Err(Rejected(Active(factory)));
    }
    Ok(Complete(FactoryBuildCompletionPlan {
        input,
        pending,
        now,
    }))
}

fn same_commitment<'a, S: FactoryBuildCompletionSource<'a>>(
    input: FactoryBuildCompletion<'_>,
    builder: &str,
    site: &str,
    spec: &FactoryModuleSpec,
    source: &mut S,
) -> Result<bool, S::Error> {
    source.charge_work(
        1,
        (input.builder.len() as u64).saturating_add(builder.len() as u64),
    )?;
    if input.builder != builder {
        return Ok(false);
    }
    source.charge_work(
        1,
        (input.site_id.len() as u64).saturating_add(site.len() as u64),
    )?;
    if input.site_id != site {
        return Ok(false);
    }
    // Existing equality compares every spec scalar, name, tag and material
    // stack. Pay slices and text before the derived comparison visits them.
    for candidate in [input.spec, spec] {
        source.charge_work(
            1,
            (size_of::<FactoryModuleSpec>() as u64)
                .saturating_add(candidate.factory_id.len() as u64)
                .saturating_add(candidate.display_name.len() as u64),
        )?;
        source.charge_work(
            (candidate.tags.len() as u64).saturating_add(candidate.build_cost.len() as u64),
            (candidate.tags.len() as u64)
                .saturating_mul(size_of::<String>() as u64)
                .saturating_add(
                    (candidate.build_cost.len() as u64)
                        .saturating_mul(size_of::<MaterialStack>() as u64),
                ),
        )?;
        for tag in &candidate.tags {
            source.charge_work(1, tag.len() as u64)?;
        }
        for material in &candidate.build_cost {
            source.charge_work(1, material.kind.len() as u64)?;
        }
    }
    Ok(input.spec == spec)
}

pub(super) struct HotFactoryBuildCompletionSource<'a>(pub(super) &'a WorldState);

impl<'a> FactoryBuildCompletionSource<'a> for HotFactoryBuildCompletionSource<'a> {
    type Error = Infallible;

    fn charge_work(&mut self, _: u64, _: u64) -> Result<(), Self::Error> {
        Ok(())
    }

    fn settled(&mut self, id: ActionId) -> Result<bool, Self::Error> {
        Ok(self.0.settled_factory_build_ids.contains(&id))
    }

    fn pending(&mut self, id: ActionId) -> Result<Option<&'a FactoryBuildJobState>, Self::Error> {
        Ok(self.0.pending_factory_builds.get(&id))
    }

    fn retired(&mut self, factory: &str) -> Result<bool, Self::Error> {
        Ok(self.0.retired_factory_ids.contains(factory))
    }

    fn active(&mut self, factory: &str) -> Result<Option<&'a FactoryState>, Self::Error> {
        Ok(self.0.factories.get(factory))
    }
}
