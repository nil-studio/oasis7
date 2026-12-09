//! Metered access to authoritative catalogue, settlement and case data.
use super::*;
use availability::binding_matches;
use oasis7_proto::memory_budget::requested_btree_bytes;
use registration::{borrowed_owner, counterparty_external};

type Result<T> = availability_work::Result<T>;

pub(in super::super) struct ActivityWatermark<'a> {
    pub(in super::super) observation_started: Option<u64>,
    pub(in super::super) pause: Option<&'a str>,
    pub(in super::super) complete_through: u64,
    pub(super) close_cursor: u64,
    pub(super) close_hash: Option<&'a str>,
    pub(super) last_event_id: Option<u64>,
}

impl<'a> ActivityWatermark<'a> {
    fn register_source(&mut self, change: &'a OrganizationRegistrationChange) {
        if let OrganizationRegistrationChange::RegisterActivityContract {
            start_observation,
            pause,
            ..
        } = change
        {
            if let Some(start) = start_observation {
                self.observation_started = Some(*start);
                self.close_cursor = start.saturating_sub(1);
                self.complete_through = self.close_cursor;
                self.close_hash = None;
                self.last_event_id = None;
            }
            if let Some(pause) = pause {
                self.pause = Some(pause);
            }
        }
    }
}

pub(in super::super) fn activity_watermark<'a>(
    read: OrganizationAvailabilityRead<'a>,
    registration: &'a OrganizationRegistrationV1,
    organization_id: &str,
    meter: &mut Meter<'_>,
) -> std::result::Result<ActivityWatermark<'a>, ControlPageError> {
    let mut current = ActivityWatermark {
        observation_started: registration.activity_observation_started_at_world_tick,
        pause: registration.activity_evidence_paused_reason.as_deref(),
        close_cursor: registration.activity_close_cursor_world_tick,
        complete_through: registration.activity_evidence_complete_through_world_tick,
        close_hash: registration.activity_close_hash.as_deref(),
        last_event_id: registration.activity_last_closed_event_id,
    };
    for prior in read.registration_prefix() {
        meter.charge(1, organization_id.len())?;
        if prior.organization_id == organization_id {
            current.register_source(&prior.change);
        }
    }
    for stage in read.activity {
        meter.charge(1, organization_id.len())?;
        match stage {
            OrganizationActivityStage::Registration(prior)
                if prior.organization_id == organization_id =>
            {
                current.register_source(&prior.change);
            }
            OrganizationActivityStage::Close(prior) if prior.organization_id == organization_id => {
                let watermark = &prior.watermark;
                current.observation_started = watermark
                    .observation_started
                    .or(current.observation_started);
                current.pause = watermark.paused_reason.as_deref();
                current.close_cursor = watermark.close_cursor;
                current.complete_through = watermark
                    .complete_through
                    .unwrap_or(current.complete_through);
                current.close_hash = Some(&watermark.close_hash);
                current.last_event_id = Some(watermark.last_event_id);
            }
            OrganizationActivityStage::Settlement {
                organization_id: organization,
                paused_reason: Some(pause),
                ..
            } if *organization == organization_id => {
                current.pause = Some(pause);
            }
            _ => {}
        }
    }
    Ok(current)
}

pub(in super::super) fn latest_contract<'a>(
    read: OrganizationAvailabilityRead<'a>,
    key: &str,
    meter: &mut Meter<'_>,
) -> Result<Option<&'a EconomicContractState>> {
    for stage in read.activity.iter().rev() {
        meter.charge(1, key.len())?;
        if let OrganizationActivityStage::EconomicContract {
            key: candidate,
            row,
        } = stage
            && *candidate == key
        {
            return Ok(Some(row));
        }
    }
    meter.lookup(read.world.economic_contracts.len(), key.len())?;
    Ok(read.world.economic_contracts.get(key))
}

type Sources<'a> = BTreeMap<&'a str, &'a OrganizationActivityContractSourceV1>;

pub(super) struct Catalogue<'a> {
    pub(super) rows: Sources<'a>,
    _fee: Option<MemoryReservation>,
}

pub(in super::super) fn catalogue_size(
    read: OrganizationAvailabilityRead<'_>,
    registration: &OrganizationRegistrationV1,
    organization_id: &str,
    meter: &mut Meter<'_>,
) -> Result<usize> {
    let mut count = registration.activity_sources.len();
    for delta in read.staged_registrations(meter)? {
        meter.charge(1, organization_id.len())?;
        if delta.organization_id == organization_id
            && matches!(
                delta.change,
                OrganizationRegistrationChange::RegisterActivityContract { .. }
            )
        {
            count = count.checked_add(1).ok_or_else(allocation_limit)?;
        }
    }
    Ok(count)
}

pub(super) fn catalogue<'a>(
    read: OrganizationAvailabilityRead<'a>,
    registration: &'a OrganizationRegistrationV1,
    organization_id: &str,
    count: usize,
    meter: &mut Meter<'_>,
) -> Result<Catalogue<'a>> {
    let fee = meter.reserve(
        requested_btree_bytes::<&str, &OrganizationActivityContractSourceV1>(count)
            .ok_or_else(allocation_limit)?,
    )?;
    let mut rows = BTreeMap::new();
    meter.scan(registration.activity_sources.len())?;
    // Both the canonical catalogue and the original map traversal use the
    // persisted outer keys. Only the integrity lookup uses the embedded ID.
    for (key, source) in &registration.activity_sources {
        meter.lookup(rows.len(), key.len())?;
        rows.insert(key.as_str(), source);
    }
    for delta in read.staged_registrations(meter)? {
        meter.charge(1, organization_id.len())?;
        if delta.organization_id == organization_id
            && let OrganizationRegistrationChange::RegisterActivityContract {
                contract_id,
                source,
                ..
            } = &delta.change
        {
            meter.lookup(rows.len(), contract_id.len())?;
            rows.insert(contract_id.as_str(), source.as_ref());
        }
    }
    Ok(Catalogue { rows, _fee: fee })
}

pub(in super::super) fn latest_receipt<'a>(
    read: OrganizationAvailabilityRead<'a>,
    continuity: Option<&'a OrganizationContinuityStateV1>,
    organization_id: &str,
    key: &str,
    meter: &mut Meter<'_>,
) -> std::result::Result<Option<&'a OrganizationActivityReceiptV1>, ControlPageError> {
    for stage in read.activity.iter().rev() {
        meter.charge(1, organization_id.len().saturating_add(key.len()))?;
        if let OrganizationActivityStage::Settlement {
            organization_id: organization,
            receipt: Some((candidate, row)),
            ..
        } = stage
            && *organization == organization_id
            && *candidate == key
        {
            return Ok(Some(row));
        }
    }
    let Some(continuity) = continuity else {
        return Ok(None);
    };
    meter.lookup(continuity.activity_receipts.len(), organization_id.len())?;
    let Some(receipts) = continuity.activity_receipts.get(organization_id) else {
        return Ok(None);
    };
    meter.lookup(receipts.len(), key.len())?;
    Ok(receipts.get(key))
}

pub(super) fn catalogue_integrity(
    read: OrganizationAvailabilityRead<'_>,
    continuity: Option<&OrganizationContinuityStateV1>,
    registration: &OrganizationRegistrationV1,
    organization_id: &str,
    catalogue: &Sources<'_>,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    use crate::EconomicContractStatus::{Accepted, Settled};
    meter.scan(catalogue.len())?;
    for source in catalogue.values() {
        let Some(contract) = latest_contract(read, &source.contract_id, meter)? else {
            return Ok(false);
        };
        // The original domain treats a codec failure as failed evidence.
        // Work and cancellation instead stop preparation without a patch.
        let (terms, _fee) = match meter.hash_json(&economic_contract_terms_preimage(contract)) {
            Ok(hash) => hash,
            Err(Failure::Rule(_)) => return Ok(false),
            Err(error) => return Err(error),
        };
        meter.charge(
            2,
            source
                .terms_hash
                .len()
                .saturating_add(source.world_binding.len()),
        )?;
        if terms != source.terms_hash || source.world_binding != registration.world_binding {
            return Ok(false);
        }
        match contract.status {
            Accepted => {
                if !binding_matches(
                    read,
                    Some(&source.creator_binding),
                    &contract.creator_agent_id,
                    meter,
                )? || !binding_matches(
                    read,
                    Some(&source.counterparty_binding),
                    &contract.counterparty_agent_id,
                    meter,
                )? {
                    return Ok(false);
                }
                let owner = match borrowed_owner(read, &contract.counterparty_agent_id, meter) {
                    Ok(owner) => owner,
                    Err(Failure::Rule(_)) => return Ok(false),
                    Err(error) => return Err(error),
                };
                if !counterparty_external(read, organization_id, owner, meter)? {
                    return Ok(false);
                }
            }
            Settled => {
                if contract.settlement_success != Some(true)
                    || contract.transfer_amount != contract.settlement_amount
                {
                    return Ok(false);
                }
                let Some(settled_at) = contract.settled_at else {
                    return Ok(false);
                };
                const PREFIX: &str = "economic-contract-settlement:";
                let len = checked_sum(&[PREFIX.len(), source.contract_id.len()])?;
                let _receipt_key_fee = meter.reserve(len)?;
                meter.charge(1, len)?;
                let mut key = String::with_capacity(len);
                key.push_str(PREFIX);
                key.push_str(&source.contract_id);
                if !latest_receipt(read, continuity, organization_id, &key, meter)?.is_some_and(
                    |receipt| {
                        receipt.world_tick == settled_at
                            && receipt.kind
                                == OrganizationActivityKindV1::ExternalAtomicExchangeSettlement
                    },
                ) {
                    return Ok(false);
                }
            }
            _ => {}
        }
    }
    Ok(true)
}

pub(super) fn prepare_cancellations(
    read: OrganizationAvailabilityRead<'_>,
    continuity: Option<&OrganizationContinuityStateV1>,
    request: CloseRequest<'_>,
    prefix: &str,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<Vec<OrganizationActivityCaseCancellation>> {
    let eligible = |case: cases::CaseView<'_>, meter: &mut Meter<'_>| -> Result<bool> {
        meter.charge(2, request.organization_id.len())?;
        Ok(case.row.organization_id == request.organization_id
            && case.row.origin == OrganizationCaseOriginV1::Dormancy
            && !matches!(
                case.phase,
                OrganizationContinuityPhaseV1::Resolved | OrganizationContinuityPhaseV1::Cancelled
            ))
    };
    let mut count = 0;
    cases::for_each_case(read, continuity, meter, |_, case, meter| {
        if eligible(case, meter)? {
            count += 1;
        }
        Ok(false)
    })?;
    let mut changes: Vec<OrganizationActivityCaseCancellation> = funding.list(meter, count)?;
    let receipt_len = checked_sum(&[prefix.len(), request.close_hash.len()])?;
    cases::for_each_case(read, continuity, meter, |key, case, meter| {
        if eligible(case, meter)? {
            let needs_receipt = !case.has_stage_receipt(key, prefix, request.close_hash, meter)?;
            funding.add(
                meter,
                checked_sum(&[key.len(), if needs_receipt { receipt_len } else { 0 }])?,
            )?;
            let append_receipt = needs_receipt.then(|| {
                let mut receipt = String::with_capacity(receipt_len);
                receipt.push_str(prefix);
                receipt.push_str(request.close_hash);
                receipt
            });
            // Staged-only keys can precede persisted keys. Keep the output
            // ordered by storage key and pay before shifting the owned rows.
            meter.lookup(changes.len(), key.len())?;
            let index = changes
                .binary_search_by(|item| item.case_key.as_str().cmp(key))
                .expect_err("each case storage key is visited once");
            let moved = changes.len() - index;
            meter.charge(
                moved,
                moved.saturating_mul(size_of::<OrganizationActivityCaseCancellation>()),
            )?;
            changes.insert(
                index,
                OrganizationActivityCaseCancellation {
                    case_key: key.to_owned(),
                    revision: case.revision.saturating_add(1),
                    append_receipt,
                },
            );
        }
        Ok(false)
    })?;
    Ok(changes)
}
