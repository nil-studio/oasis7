//! Fund the native organization close recipients, then bind each to its live journal predecessor.
use super::*;
use crate::WorldEvent;
use oasis7_proto::memory_budget::ReservedValue;
use std::fmt::Write;

type Selection<T> = availability_work::Result<T>;

/// Detached data from the registration census. The enclosing reservation
/// owns its strings while the Tick publishes prior targets.
#[derive(Debug)]
pub struct OrganizationActivityCloseTarget {
    actor_id: String,
    organization_id: String,
    world_binding: String,
    registration_receipt: String,
    previous_close_hash: Option<String>,
    source_catalog_root: String,
    through_world_tick: u64,
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Snapshot eligible organizations before admitting any of the closes.
    /// A world without a previous journal event has no eligible command.
    // dark: #8600
    pub fn prepare_organization_activity_close_census(
        &mut self,
        read: OrganizationAvailabilityRead<'_>,
        now: u64,
        current_binding: Option<&str>,
        previous_event: Option<&WorldEvent>,
        maximum_owned_bytes: usize,
    ) -> Result<ReservedValue<Vec<OrganizationActivityCloseTarget>>, OrganizationAvailabilityError>
    {
        prepare(self, maximum_owned_bytes, |meter, funding| {
            let mut targets = Vec::new();
            let (Some(binding), Some(_)) = (current_binding, previous_event) else {
                return Ok(targets);
            };
            cases::lifecycle::visit_registrations(read, meter, |key, registration, meter| {
                let Some(target) =
                    select_target(read, key, registration, now, binding, meter, funding)?
                else {
                    return Ok(());
                };
                // Retain old backing until the replacement allocation succeeds.
                let _old_backing = meter.reserve(
                    targets
                        .capacity()
                        .checked_mul(size_of::<OrganizationActivityCloseTarget>())
                        .ok_or_else(allocation_limit)?,
                )?;
                targets
                    .try_reserve_exact(1)
                    .map_err(|_| allocation_limit())?;
                targets.push(target);
                Ok(())
            })?;
            Ok(targets)
        })
    }

    /// Use the actual immediately preceding original event, including its
    /// time, cause and body. The caller must refresh this borrowed anchor
    /// after admitting the current target before constructing the next.
    // dark: #8600
    pub fn prepare_organization_activity_close_event(
        &mut self,
        targets: &ReservedValue<Vec<OrganizationActivityCloseTarget>>,
        target_index: usize,
        previous_event: &WorldEvent,
        maximum_owned_bytes: usize,
    ) -> Result<ReservedValue<DomainEvent>, OrganizationAvailabilityError> {
        prepare(self, maximum_owned_bytes, |meter, funding| {
            if !targets.uses_budget(meter.memory.expect("paid close producer meter")) {
                return Err(
                    ControlPageError::Invalid("organization activity close census pool").into(),
                );
            }
            meter.charge(1, 0)?;
            let target = targets.get(target_index).ok_or(ControlPageError::Invalid(
                "organization activity close target index",
            ))?;
            let (through_event_hash, _event_fee) = meter.hash_json(previous_event)?;
            let (close_hash, _hash_fee) = meter.hash_json(&activity_close_preimage_for(
                (
                    &target.world_binding,
                    &target.registration_receipt,
                    &target.organization_id,
                ),
                target.through_world_tick,
                target.previous_close_hash.as_deref(),
                &target.source_catalog_root,
                previous_event.id,
                &through_event_hash,
            ))?;
            let _short_digest_fee = meter.reserve(80)?;
            meter.charge(1, target.organization_id.len())?;
            let short = short_id(&target.organization_id);
            const REQUEST_BYTES: usize = 80;
            funding.add(
                meter,
                checked_sum(&[
                    size_of::<DomainEvent>(),
                    REQUEST_BYTES,
                    target.actor_id.len(),
                    target.world_binding.len(),
                    target.organization_id.len(),
                    target.previous_close_hash.as_ref().map_or(0, String::len),
                    target.source_catalog_root.len(),
                    through_event_hash.capacity(),
                    close_hash.capacity(),
                ])?,
            )?;
            let mut request_id = String::with_capacity(REQUEST_BYTES);
            write!(
                request_id,
                "organization-activity-close:{short}:{}",
                target.through_world_tick
            )
            .expect("string writer");
            Ok(DomainEvent::WorldRuleCommitted {
                action_id: 0,
                actor_id: target.actor_id.clone(),
                request_id,
                command: WorldRuleCommandV1::OrganizationContinuity {
                    command: Command::CloseActivityTick {
                        organization_id: target.organization_id.clone(),
                        through_world_tick: target.through_world_tick,
                        previous_close_hash: target.previous_close_hash.clone(),
                        source_catalog_root: target.source_catalog_root.clone(),
                        through_event_id: previous_event.id,
                        through_event_hash,
                        close_hash,
                    },
                },
                governance_epoch: 0,
                world_binding: Some(target.world_binding.clone()),
            })
        })
    }
}

fn prepare<T>(
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    maximum: usize,
    select: impl FnOnce(&mut Meter<'_>, &mut Funding) -> Selection<T>,
) -> Result<ReservedValue<T>, OrganizationAvailabilityError> {
    match ctx.run(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        let memory = ctx.memory_budget().clone();
        let diagnostic = memory.reserve(1024, MemoryClass::Ordinary)?;
        let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
        let mut meter = Meter {
            work: &mut work,
            memory: Some(&memory),
        };
        let mut funding = Funding::new(&meter, maximum)?;
        match select(&mut meter, &mut funding) {
            Ok(value) => Ok(Ok(funding
                .fee
                .take()
                .expect("paid close producer funding")
                .retain(value))),
            Err(Failure::Rule(error)) => Ok(Err(diagnostic.retain(error))),
            Err(Failure::Control(error)) => Err(error),
        }
    }) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(OrganizationAvailabilityError::Rejected(error)),
        Err(error) => Err(OrganizationAvailabilityError::Control(error)),
    }
}

fn select_target(
    read: OrganizationAvailabilityRead<'_>,
    key: &str,
    registration: &OrganizationRegistrationV1,
    now: u64,
    binding: &str,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Selection<Option<OrganizationActivityCloseTarget>> {
    meter.charge(
        1,
        checked_sum(&[binding.len(), registration.world_binding.len()])?,
    )?;
    if binding != registration.world_binding {
        return Ok(None);
    }
    let watermark = activity_watermark(read, registration, key, meter)?;
    if watermark.observation_started.is_none() || watermark.close_cursor >= now {
        return Ok(None);
    }
    let count = facts::catalogue_size(read, registration, key, meter)?;
    if count == 0 {
        return Ok(None);
    }
    let catalogue = facts::catalogue(read, registration, key, count, meter)?;
    let (catalogue_root, _catalogue_fee) =
        meter.hash_json(&activity_catalog_preimage(registration, &catalogue.rows))?;
    let actor = if read.actor_present(&registration.founder_id, meter)? {
        Some(registration.founder_id.as_str())
    } else {
        meter.scan(registration.controller_bindings.len())?;
        let mut fallback = None;
        for key in registration.controller_bindings.keys() {
            if read.actor_present(key, meter)? {
                fallback = Some(key.as_str());
                break;
            }
        }
        fallback
    };
    let Some(actor) = actor else {
        return Ok(None);
    };
    funding.add(
        meter,
        checked_sum(&[
            size_of::<OrganizationActivityCloseTarget>(),
            actor.len(),
            registration.organization_id.len(),
            registration.world_binding.len(),
            registration.registration_receipt.len(),
            watermark.close_hash.map_or(0, str::len),
            catalogue_root.capacity(),
        ])?,
    )?;
    Ok(Some(OrganizationActivityCloseTarget {
        actor_id: actor.into(),
        organization_id: registration.organization_id.clone(),
        world_binding: registration.world_binding.clone(),
        registration_receipt: registration.registration_receipt.clone(),
        previous_close_hash: watermark.close_hash.map(str::to_owned),
        source_catalog_root: catalogue_root,
        through_world_tick: now,
    }))
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "organization_activity_close_producer_tests.rs"]
mod tests;
