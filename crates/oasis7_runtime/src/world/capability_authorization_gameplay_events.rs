//! Journal handoff for selected gameplay governance outcomes.
use super::*;
use crate::world::paged_actions::commands::authorization::tick::gameplay_proposal::{
    GameplayFinalizationPublication, GameplayGovernancePublication,
};

impl TrustedCommandStage<'_> {
    // dark: #8600
    pub(in crate::world) fn append_indexed_claim_release<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let gate =
            io.with_control(|_, _, _, ctx| ctx.charge_work(3, std::mem::size_of::<u64>() as u64));
        if io.record(gate).is_err() {
            return Err(fatal(
                io,
                PagedActionError::Invalid("claim release event work"),
            ));
        }
        self.append_owned_module_event(
            io,
            event,
            Domain::ClaimRelease(action_id),
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
    }

    // dark: #8600
    pub(in crate::world) fn append_indexed_claim_acquisition<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let gate =
            io.with_control(|_, _, _, ctx| ctx.charge_work(3, std::mem::size_of::<u64>() as u64));
        if io.record(gate).is_err() {
            return Err(fatal(
                io,
                PagedActionError::Invalid("claim acquisition event work"),
            ));
        }
        self.append_owned_module_event(
            io,
            event,
            Domain::ClaimAcquisition(action_id),
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
    }

    pub(in crate::world) fn append_indexed_gameplay_governance_action<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        original: GameplayGovernancePublication,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let gate = io.with_control(|_, _, _, ctx| {
            ctx.charge_work(4, (2 * std::mem::size_of::<u64>()) as u64)
        });
        if io.record(gate).is_err() {
            return Err(fatal(
                io,
                PagedActionError::Invalid("gameplay governance event work"),
            ));
        }
        let (action_id, event) = original.into_stage_input();
        self.append_owned_module_event(
            io,
            event,
            Domain::GameplayGovernanceAction(action_id),
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
    }

    pub(in crate::world) fn append_indexed_gameplay_finalization<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        original: GameplayFinalizationPublication,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            original.into_event(),
            Domain::GameplayFinalization,
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
    }

    pub(in crate::world) fn append_indexed_alliance_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        publication: AlliancePublication,
        apply: impl FnOnce(&crate::DomainEvent) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let (action_id, event) = publication.into_stage_input();
        self.append_owned_module_event(
            io,
            event,
            Domain::AllianceAction(action_id),
            |_, _| Ok(()),
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("ordinary alliance action body"));
                };
                apply(body)
            },
        )
    }

    /// Publish the exact original crisis tail without attaching an action cause.
    pub(in crate::world) fn append_indexed_crisis_tail<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(io, event, Domain::CrisisTail, |_, _| Ok(()), |_, _| Ok(()))
    }

    // dark: #8600
    pub(in crate::world) fn append_indexed_organization_activity_close<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            event,
            Domain::OrganizationActivityClose,
            |stage, next| {
                let prior = stage
                    .latest_journal_event()
                    .ok_or(PagedActionError::Invalid(
                        "organization activity close predecessor missing",
                    ))?;
                if organization_close_predecessor(&next.body) != Some(prior.id) {
                    return Err(PagedActionError::Invalid(
                        "organization activity close predecessor moved",
                    ));
                }
                Ok(())
            },
            |_, _| Ok(()),
        )
    }

    // dark: #9840
    pub(in crate::world) fn append_indexed_spatial_beacon_event<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        cause: Option<u64>,
        event: OwnedTickEvent,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            event,
            Domain::SpatialBeacon(cause),
            |_, _| Ok(()),
            |stage, body| {
                if matches!(body, WorldEventBody::ModuleStateUpdated(_)) {
                    stage.apply_event_effects(body).map_err(Into::into)?;
                }
                Ok(())
            },
        )
    }
}
