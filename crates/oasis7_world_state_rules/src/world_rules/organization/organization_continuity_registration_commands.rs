use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_continuity_registration_command(
    state: OrganizationWorldView<'_>,
    rules: &mut WorldRulesStateV1,
    continuity: &mut OrganizationContinuityStateV1,
    actor: &str,
    key: &str,
    command: &Command,
    now: u64,
    world_binding: &str,
) -> Result<String, WorldError> {
    match command {
        Command::Enable { .. } | Command::RegisterActivityContract { .. } => {
            super::super::registration::apply_hot_registration(
                state,
                rules,
                continuity,
                actor,
                key,
                command,
                now,
                world_binding,
            )
        }
        Command::CloseActivityTick {
            organization_id,
            through_world_tick,
            previous_close_hash,
            source_catalog_root,
            through_event_id,
            through_event_hash,
            close_hash,
        } => {
            if *through_world_tick != now {
                return Err(invalid("organization_activity_close_not_current_tick"));
            }
            continuity.close_activity_tick(
                state,
                organization_id,
                now,
                previous_close_hash.as_deref(),
                source_catalog_root,
                *through_event_id,
                through_event_hash,
                close_hash,
            )
        }
        _ => unreachable!("unsupported command reached the specialized dispatcher"),
    }
}
