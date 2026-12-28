use super::super::super::organization::activity_close::OrganizationActivityCloseFailure;
use super::*;

pub(in super::super::super) enum TailError {
    Organization(OrganizationActivityCloseFailure),
    Route(EventRouteFailure),
}
impl From<OrganizationActivityCloseFailure> for TailError {
    fn from(e: OrganizationActivityCloseFailure) -> Self {
        Self::Organization(e)
    }
}
impl From<EventRouteFailure> for TailError {
    fn from(e: EventRouteFailure) -> Self {
        Self::Route(e)
    }
}

pub(in super::super::super) struct NativeOrganizationDrained<
    'frame,
    'io,
    'parent,
    'ctx,
    R: MerkleNodeReader,
    W,
    C,
> {
    pub(in super::super) frame: TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>,
    pub(in super::super) closes: usize,
    pub(in super::super) continuity: usize,
}

impl<'frame, 'io, 'parent, 'ctx, R, W, C> NativeGameplayDrained<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600
    pub(in super::super::super) fn settle_organization(
        mut self,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<NativeOrganizationDrained<'frame, 'io, 'parent, 'ctx, R, W, C>, TailError> {
        let frame = &mut self.frame;
        let run = (|| {
            let start = frame
                .commands
                .stage
                .as_ref()
                .expect("gameplay journal")
                .private_event_count();
            frame.contribute_organization_activity_closes(maximum)?;
            let closes = frame.route_system_tail(start, worker, maximum)?;
            let start = frame
                .commands
                .stage
                .as_ref()
                .expect("close journal")
                .private_event_count();
            frame.contribute_continuity(maximum)?;
            let continuity = frame.route_system_tail(start, worker, maximum)?;
            Ok((closes, continuity))
        })();
        match run {
            Ok((closes, continuity)) => Ok(NativeOrganizationDrained {
                frame: self.frame,
                closes,
                continuity,
            }),
            Err(error) => {
                frame.control.with_io(|tx, _, _, ctx| {
                    let failed = || ControlPageError::Invalid("organization tail aborted");
                    let _ = tx.contribute::<(), _>(|_| Err(failed()));
                    let _ = ctx.contribute::<(), _>(|_| Err(failed()));
                });
                Err(error)
            }
        }
    }
}

pub(in super::super::super) struct BeforeCognition<
    'frame,
    'io,
    'parent,
    'ctx,
    R: MerkleNodeReader,
    W,
    C,
> {
    pub(in super::super::super) frame: TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>,
    pub(in super::super::super) consensus:
        oasis7_proto::memory_budget::ReservedValue<crate::TickConsensusRecord>,
}
impl<'frame, 'io, 'parent, 'ctx, R, W, C>
    NativeOrganizationDrained<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600
    pub(in super::super::super) fn settle_epochs(
        mut self,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<BeforeCognition<'frame, 'io, 'parent, 'ctx, R, W, C>, EventRouteFailure> {
        let frame = &mut self.frame;
        let run = (|| {
            let start = frame
                .commands
                .stage
                .as_ref()
                .expect("organization journal")
                .private_event_count();
            frame.publish_epoch_issuance(maximum)?;
            frame.route_system_tail(start, worker, maximum)?;
            let start = frame
                .commands
                .stage
                .as_ref()
                .expect("issuance journal")
                .private_event_count();
            frame.publish_grant_expiries(maximum)?;
            frame.route_system_tail(start, worker, maximum)?;
            let start = frame
                .commands
                .stage
                .as_ref()
                .expect("grant journal")
                .private_event_count();
            frame.publish_claim_epochs(maximum)?;
            frame.route_system_tail(start, worker, maximum)?;
            frame.refresh_paid_threat(maximum)?;
            frame
                .prepare_tick_consensus(maximum)
                .map_err(EventRouteFailure::from)
        })();
        match run {
            Ok(consensus) => Ok(BeforeCognition {
                frame: self.frame,
                consensus,
            }),
            Err(error) => {
                frame.control.with_io(|tx, _, _, ctx| {
                    let failed = || ControlPageError::Invalid("claim epochs aborted");
                    let _ = tx.contribute::<(), _>(|_| Err(failed()));
                    let _ = ctx.contribute::<(), _>(|_| Err(failed()));
                });
                Err(error)
            }
        }
    }
}
