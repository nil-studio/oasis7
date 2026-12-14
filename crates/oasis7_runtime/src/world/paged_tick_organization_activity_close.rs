//! Publish native organization activity closes on the same paid journal that owns their anchors.
use super::super::TickFrame;
use super::{authority::organization_binding, *};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};

#[derive(Debug)]
pub(in super::super) enum OrganizationActivityCloseFailure {
    Runtime(PagedActionError),
    Rule(ReservedValue<WorldError>),
}

impl From<PagedActionError> for OrganizationActivityCloseFailure {
    fn from(error: PagedActionError) -> Self {
        Self::Runtime(error)
    }
}

impl<'frame, R, W, C> TickFrame<'frame, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Consume the post-gameplay, pre-continuity activity close tail.
    /// Each subsequent target borrows the newly admitted original journal row.
    // dark: #8600
    pub(in super::super) fn contribute_organization_activity_closes(
        &mut self,

        maximum: usize,
    ) -> std::result::Result<usize, OrganizationActivityCloseFailure> {
        self.ensure_tick_journal_stage()?;
        let now = self.clock.time();
        let targets = self
            .contribute(|ctx| {
                let stage = self
                    .commands
                    .stage
                    .as_ref()
                    .expect("organization journal Stage");
                let anchor = stage.organization_activity_close_anchor(self.control, ctx)?;
                let _binding_fee = reserve(64, maximum, ctx)?;
                let binding = organization_binding(self.organization.base, ctx)?;
                let loans = self.activity_loans(maximum, ctx)?;
                let views = self
                    .organization
                    .views(Some(&self.agents), &loans, maximum, ctx)?;
                let read = OrganizationAvailabilityRead::from_world(&self.organization.base.state)
                    .with_staged(&views.availability)
                    .with_staged_activity(&views.activity)
                    .with_staged_governance(&views.governance);
                split(ctx.prepare_organization_activity_close_census(
                    read,
                    now,
                    binding.as_deref(),
                    anchor,
                    maximum,
                ))
            })?
            .map_err(|error| self.poison_organization_close(error))?;
        for index in 0..targets.len() {
            let prepared = self
                .contribute(|ctx| {
                    let stage = self
                        .commands
                        .stage
                        .as_ref()
                        .expect("organization journal Stage");
                    let anchor = stage
                        .organization_activity_close_anchor(self.control, ctx)?
                        .ok_or(PagedActionError::Invalid(
                            "organization activity close journal disappeared",
                        ))?;
                    let candidate = match split(ctx.prepare_organization_activity_close_event(
                        &targets, index, anchor, maximum,
                    ))? {
                        Ok(candidate) => candidate,
                        Err(error) => return Ok(Err(error)),
                    };
                    let loans = self.activity_loans(maximum, ctx)?;
                    let organization = self.organization.prepare_with_sources(
                        &candidate,
                        now,
                        Some(&self.agents),
                        &loans,
                        maximum,
                        ctx,
                    )?;
                    let (domain, state) = match organization {
                        OrganizationPreparation::Changed(mut prepared) => {
                            if prepared.target.is_some()
                                || !matches!(&prepared.delta, OrganizationEffect::Close(_))
                            {
                                return Err(invalid());
                            }
                            let body = prepared.body.take().expect("prepared close body");
                            let state = self.organization.prepare_shared_material_entry(
                                prepared.delta,
                                prepared.fee,
                                false,
                                maximum,
                                ctx,
                            )?;
                            (body, Some(state))
                        }
                        OrganizationPreparation::Replay => (
                            ctx.clone_tick_domain_event_graph(&candidate, maximum)?,
                            None,
                        ),
                        OrganizationPreparation::Rejected(error) => return Ok(Err(error)),
                    };
                    let event =
                        ctx.wrap_tick_domain_event(stage.module_event_metadata(), domain, maximum)?;
                    Ok(Ok((event, state)))
                })?
                .map_err(|error| self.poison_organization_close(error))?;
            let (event, state) = prepared;
            let stage = self
                .commands
                .stage
                .as_mut()
                .expect("organization journal Stage");
            stage.append_indexed_organization_activity_close(self.control, event)?;
            // Stage capacity, storage and validation already succeeded. The
            // private organization effect moves without a second gate.
            if let Some(state) = state {
                state.apply(&mut self.organization);
            }
        }
        Ok(targets.len())
    }

    fn poison_organization_close(
        &self,
        error: ReservedValue<WorldError>,
    ) -> OrganizationActivityCloseFailure {
        let _ = self.contribute::<()>(|_| {
            Err(PagedActionError::Invalid(
                "native organization activity close rejected",
            ))
        });
        OrganizationActivityCloseFailure::Rule(error)
    }
}

fn split<T>(
    outcome: std::result::Result<T, OrganizationAvailabilityError>,
) -> Result<std::result::Result<T, ReservedValue<WorldError>>> {
    match outcome {
        Ok(value) => Ok(Ok(value)),
        Err(OrganizationAvailabilityError::Rejected(error)) => Ok(Err(error)),
        Err(OrganizationAvailabilityError::Control(error)) => Err(error.into()),
    }
}

#[cfg(test)]
#[path = "paged_tick_organization_activity_close_tests.rs"]
mod tests;

#[path = "paged_tick_organization_tail.rs"]
mod tail;
