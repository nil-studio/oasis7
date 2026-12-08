//! Paid M1 movement-era precheck for the original CoreActor publication port.
//!
//! This accepts only explicit selection-source DATA from the caller. It does
//! not infer a latest view from the Stage's base World, and it does not publish
//! or admit event capacity.
use crate::world::bootstrap_power::{
    M1_STORAGE_MOVEMENT_ERA_REASON, M1StorageMovementEraCheckFailure,
    validate_m1_storage_movement_event_era_from_sources,
};
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, ModuleBusinessErrorParts, TrustedCommandStage,
    construct_module_business_error,
};
use crate::world::effect_event_stage::StageError;
use crate::world::module_runtime::ModuleSelectionSources;
use crate::world::paged_actions::PagedActionError;
use crate::{DomainEvent, WorldEvent, WorldEventBody};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};

fn fatal<R, W, C>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    fallback: PagedActionError,
) -> PagedActionError
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    if let Some((error, _fee)) = control.take_owned_failure() {
        return StageError::PaidWorld { error, _fee }.into();
    }
    if let Some(error) = control.take_failure() {
        return error.into();
    }
    fallback
}

/// Check the actual Stage event era before the indexed CoreActor event port
/// performs capacity admission. Only AgentMoved uses the M1 restriction.
/// `sources` must be the caller's real latest selection view; no base fallback
/// is constructed here.
pub(in crate::world) fn precheck_m1_storage_movement_era<R, W, C>(
    stage: &TrustedCommandStage<'_>,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    event: &WorldEvent,
    sources: ModuleSelectionSources<'_>,
) -> Result<(), PagedActionError>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    if !matches!(
        &event.body,
        WorldEventBody::Domain(DomainEvent::AgentMoved { .. })
    ) {
        return Ok(());
    }

    let event_era = stage.event_era_for_publish();
    if event_era == 0 {
        return Ok(());
    }
    if let Err(error) = stage.check_indexed_control(control) {
        return Err(fatal(control, error));
    }

    let result = control.with_io(|tx, _, _, ctx| {
        tx.contribute(|_| {
            ctx.contribute(|ctx| {
                ctx.qualify_owned_control_allocations()?;
                match validate_m1_storage_movement_event_era_from_sources(
                    event_era,
                    sources,
                    |visits, bytes| {
                        ctx.charge_work(visits, bytes)
                            .map_err(PagedActionError::from)
                    },
                ) {
                    Ok(()) => Ok(()),
                    Err(M1StorageMovementEraCheckFailure::Work(error)) => Err(error),
                    Err(M1StorageMovementEraCheckFailure::RequiresEraZero) => {
                        let error = construct_module_business_error(
                            ModuleBusinessErrorParts::ModuleChangeInvalid {
                                prefix: M1_STORAGE_MOVEMENT_ERA_REASON,
                                value: "",
                            },
                            ctx,
                        )?;
                        Err(error.into_fatal())
                    }
                }
            })
        })
    });
    result.map_err(|error| fatal(control, error))
}

#[cfg(test)]
#[path = "paged_tick_core_era_tests.rs"]
mod tests;
