//! Global journal bounds are committed even when an audience sees no events.
use oasis7_client_api::world_service::FormalProjectionCommitHeaderV1;
use oasis7_runtime::World;
pub(super) fn committed_header(
    world: &World,
) -> Result<(FormalProjectionCommitHeaderV1, usize), String> {
    let journal = &world.journal().events;
    // Event ids wrap only at an era boundary. Keep the latest era's suffix in
    // a formal stream so an old retained id cannot masquerade as a new event.
    let start = journal
        .windows(2)
        .rposition(|pair| pair[0].id >= pair[1].id)
        .map_or(0, |i| i + 1);
    let high = world.last_journal_event_position().event_id;
    let floor = journal
        .get(start)
        .map_or_else(|| high.saturating_add(1), |event| event.id);
    // The header commits the era containing high. At MAX the allocator
    // has advanced already, even if no event from its new era exists yet.
    let era = world
        .event_id_allocator_era()
        .saturating_sub(u64::from(high == u64::MAX));
    let revocations = world.capability_revocation_state();
    Ok((
        FormalProjectionCommitHeaderV1 {
            authority_generation: revocations
                .authority_records
                .values()
                .map(|record| record.governance_epoch)
                .max()
                .unwrap_or(0),
            permission_generation: revocations.epoch,
            event_id_era: era,
            journal_retention_floor: floor,
            journal_high_watermark: high,
            governance_membership: Some(world.governance_membership_projection()?),
        },
        start,
    ))
}
