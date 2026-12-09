//! Shared organization activity close decisions and same-pool ownership.
use super::*;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use crate::world_rules::availability_work::{self, Failure, Meter, allocation_limit};
use crate::{DomainEvent, EconomicContractState};
use availability::{Event, check_organization_binding, checked_sum, prepare_commit};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use registration::Funding;
use std::mem::size_of;

#[path = "organization_activity_close_facts.rs"]
mod facts;
pub(super) use facts::{activity_watermark, catalogue_size, latest_contract, latest_receipt};
#[path = "organization_activity_close_producer.rs"]
mod producer;
pub use producer::OrganizationActivityCloseTarget;

/// Borrow earlier accepted effects. The settlement producer owns the contract,
/// receipt and pause decisions. This view does not produce those facts.
#[derive(Clone, Copy)]
pub enum OrganizationActivityStage<'a> {
    Registration(&'a OrganizationRegistrationDelta),
    Close(&'a OrganizationActivityCloseDelta),
    Case(&'a OrganizationCaseDelta),
    /// A receipt from another accepted world-rule effect at its storage key.
    RuleReceipt {
        key: &'a str,
        row: &'a crate::world_rules::WorldRuleReceiptV1,
    },
    /// An accepted update at the authoritative continuity asset map key.
    Asset {
        key: &'a str,
        row: &'a OrganizationManifestAssetV1,
    },
    /// Presence of a deposit created at this key by an earlier accepted effect.
    // dark: #8600
    EstateDeposit {
        key: &'a str,
    },
    /// Earlier accepted actor publication at an authoritative outer key.
    // dark: #8600
    Actor {
        key: &'a str,
        row: Option<&'a crate::AgentCell>,
    },
    /// Earlier accepted starter identity file publication.
    // dark: #8600
    StarterClaim {
        key: &'a str,
        row: Option<&'a crate::gameplay_state::StarterOcClaimState>,
    },
    /// Earlier accepted controllable agent claim file publication.
    // dark: #8600
    AgentClaim {
        key: &'a str,
        row: Option<&'a crate::gameplay_state::AgentClaimState>,
    },
    /// Earlier accepted acquisition clock at the claim's outer actor key.
    // dark: #8600
    ClaimSequence {
        key: &'a str,
        value: Option<u64>,
    },
    /// The actual accepted WorldRule deposit and all of its sparse effects.
    // dark: #8600
    Deposit(&'a OrganizationDepositDelta),
    /// Full immutable source of an earlier accepted deposit.
    // dark: #8600
    EstateDepositSource {
        key: &'a str,
        row: &'a crate::world_rules::OrganizationEstateDepositV1,
    },
    /// A previously accepted order at its authoritative outer key.
    IndustrialOrder {
        key: &'a str,
        row: &'a crate::world_rules::AgentIndustrialOrderV1,
    },
    /// Earlier absolute balance edits. A zero removes the material key.
    /// Presence also identifies a ledger created by the earlier effect.
    Material {
        ledger: &'a MaterialLedgerId,
        balances: &'a BTreeMap<String, i64>,
    },
    EconomicContract {
        key: &'a str,
        row: &'a EconomicContractState,
    },
    Settlement {
        organization_id: &'a str,
        receipt: Option<(&'a str, &'a OrganizationActivityReceiptV1)>,
        paused_reason: Option<&'a str>,
    },
}

#[derive(Debug)]
pub struct OrganizationActivityCloseWatermark {
    pub close_cursor: u64,
    pub close_hash: String,
    pub last_event_id: u64,
    pub last_event_hash: String,
    pub observation_started: Option<u64>,
    pub complete_through: Option<u64>,
    pub paused_reason: Option<String>,
}

#[derive(Debug)]
pub struct OrganizationActivityCaseCancellation {
    /// Key in the case collection, which can differ from its embedded ID.
    pub case_key: String,
    pub revision: u64,
    pub append_receipt: Option<String>,
}

/// Sparse changes for a system observation. The case changes are ordered by
/// their outer keys. The recipient supplies backing for new case receipts.
#[derive(Debug)]
pub struct OrganizationActivityCloseDelta {
    pub organization_id: String,
    pub watermark: OrganizationActivityCloseWatermark,
    pub cancellations: Vec<OrganizationActivityCaseCancellation>,
}

impl OrganizationActivityCloseDelta {
    fn install(self, continuity: &mut OrganizationContinuityStateV1) {
        for change in self.cancellations {
            let case = continuity
                .cases
                .get_mut(&change.case_key)
                .expect("validated dormant case");
            case.phase = OrganizationContinuityPhaseV1::Cancelled;
            case.revision = change.revision;
            if let Some(receipt) = change.append_receipt {
                case.stage_receipts.push(receipt);
            }
        }
        let row = continuity
            .registrations
            .get_mut(&self.organization_id)
            .expect("validated organization registration");
        let watermark = self.watermark;
        row.activity_close_cursor_world_tick = watermark.close_cursor;
        row.activity_close_hash = Some(watermark.close_hash);
        row.activity_last_closed_event_id = Some(watermark.last_event_id);
        row.activity_last_closed_event_hash = Some(watermark.last_event_hash);
        if let Some(tick) = watermark.observation_started {
            row.activity_observation_started_at_world_tick = Some(tick);
        }
        if let Some(tick) = watermark.complete_through {
            row.activity_evidence_complete_through_world_tick = tick;
        }
        row.activity_evidence_paused_reason = watermark.paused_reason;
    }
}

#[derive(Debug)]
pub struct OwnedOrganizationActivityCloseDelta {
    change: OrganizationActivityCloseDelta,
    fee: MemoryReservation,
}

impl OwnedOrganizationActivityCloseDelta {
    pub fn change(&self) -> &OrganizationActivityCloseDelta {
        &self.change
    }

    pub fn reserved_owned_bytes(&self) -> usize {
        self.fee.bytes()
    }

    pub fn transfer_into(
        mut self,
        fee: &mut MemoryReservation,
    ) -> Result<OrganizationActivityCloseDelta, ControlPageError> {
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        Ok(self.change)
    }
}

#[derive(Clone, Copy)]
pub(super) struct CloseRequest<'a> {
    pub(super) organization_id: &'a str,
    pub(super) now: u64,
    pub(super) previous_close_hash: Option<&'a str>,
    pub(super) source_catalog_root: &'a str,
    pub(super) through_event_id: u64,
    pub(super) through_event_hash: &'a str,
    pub(super) close_hash: &'a str,
}

fn select_close(
    read: OrganizationAvailabilityRead<'_>,
    continuity: Option<&OrganizationContinuityStateV1>,
    registration: Option<&OrganizationRegistrationV1>,
    request: CloseRequest<'_>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> availability_work::Result<Option<OrganizationActivityCloseDelta>> {
    let registration =
        registration.ok_or_else(|| invalid("organization_continuity_not_enabled"))?;
    let watermark = activity_watermark(read, registration, request.organization_id, meter)?;
    let Some(started_at) = watermark.observation_started else {
        return Err(invalid("organization_activity_source_catalog_empty").into());
    };
    let count = facts::catalogue_size(read, registration, request.organization_id, meter)?;
    if count == 0 {
        return Err(invalid("organization_activity_source_catalog_empty").into());
    }
    let bad_binding = || invalid("organization_activity_close_binding_invalid");
    if request.now == 0 || registration.world_binding.is_empty() {
        return Err(bad_binding().into());
    }
    let catalogue = facts::catalogue(read, registration, request.organization_id, count, meter)?;
    let (catalogue_root, _catalogue_fee) =
        meter.hash_json(&activity_catalog_preimage(registration, &catalogue.rows))?;
    meter.charge(
        4,
        checked_sum(&[
            request.source_catalog_root.len(),
            request.previous_close_hash.map_or(0, str::len),
            request.through_event_hash.len().min(64),
        ])?,
    )?;
    if catalogue_root != request.source_catalog_root
        || request.previous_close_hash != watermark.close_hash
        || request.through_event_id == 0
        || request.through_event_hash.len() != 64
        || !request
            .through_event_hash
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(bad_binding().into());
    }
    let (expected_hash, _hash_fee) = meter.hash_json(&activity_close_preimage(
        registration,
        request.now,
        request.previous_close_hash,
        request.source_catalog_root,
        request.through_event_id,
        request.through_event_hash,
    ))?;
    meter.charge(1, request.close_hash.len())?;
    if expected_hash != request.close_hash {
        return Err(invalid("organization_activity_close_hash_mismatch").into());
    }
    if request.now <= watermark.close_cursor {
        if request.now == watermark.close_cursor && watermark.close_hash == Some(request.close_hash)
        {
            return Ok(None);
        }
        return Err(invalid("organization_activity_close_tick_stale").into());
    }
    if request.through_event_id <= watermark.last_event_id.unwrap_or(0) {
        return Err(invalid("organization_activity_event_cursor_stale").into());
    }

    let integrity = facts::catalogue_integrity(
        read,
        continuity,
        registration,
        request.organization_id,
        &catalogue.rows,
        meter,
    )?;
    let continuous = request.now == watermark.close_cursor.saturating_add(1);
    let observation_started = request.now >= started_at;
    let (pause, cancellation_prefix) = if !integrity {
        (
            Some("activity_source_integrity_failed"),
            Some("activity-source-integrity-failed:"),
        )
    } else if !continuous || !observation_started {
        (
            Some("activity_evidence_gap"),
            Some("activity-evidence-gap:"),
        )
    } else {
        (None, None)
    };
    let restart = pause.is_none()
        && matches!(
            watermark.pause,
            Some("activity_evidence_gap" | "activity_source_integrity_failed")
        );

    funding.add(
        meter,
        checked_sum(&[
            size_of::<OrganizationActivityCloseDelta>(),
            request.organization_id.len(),
            request.close_hash.len(),
            request.through_event_hash.len(),
            pause.map_or(0, str::len),
        ])?,
    )?;
    let cancellations = if let Some(prefix) = cancellation_prefix {
        facts::prepare_cancellations(read, continuity, request, prefix, meter, funding)?
    } else {
        Vec::new()
    };
    Ok(Some(OrganizationActivityCloseDelta {
        organization_id: request.organization_id.to_owned(),
        watermark: OrganizationActivityCloseWatermark {
            close_cursor: request.now,
            close_hash: request.close_hash.to_owned(),
            last_event_id: request.through_event_id,
            last_event_hash: request.through_event_hash.to_owned(),
            observation_started: restart.then_some(request.now),
            complete_through: pause.is_none().then_some(request.now),
            paused_reason: pause.map(str::to_owned),
        },
        cancellations,
    }))
}

pub(super) fn apply_hot_close(
    continuity: &mut OrganizationContinuityStateV1,
    state: &WorldState,
    request: CloseRequest<'_>,
) -> Result<String, WorldError> {
    let change = select_close(
        OrganizationAvailabilityRead::from_world(state),
        Some(continuity),
        continuity.registrations.get(request.organization_id),
        request,
        &mut Meter {
            work: &mut |_, _| Ok(()),
            memory: None,
        },
        &mut Funding::hot(),
    )
    .map_err(|error| match error {
        Failure::Rule(error) => error,
        Failure::Control(_) => unreachable!("unmetered organization activity close"),
    })?;
    if let Some(change) = change {
        change.install(continuity);
    }
    Ok(request.close_hash.to_owned())
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Prepare an already sourced system observation. The active Runtime tail
    /// owns the event cursor and hash, and this path checks their close binding.
    // dark: #8600
    pub fn prepare_organization_activity_close(
        &mut self,
        read: OrganizationAvailabilityRead<'_>,
        event: &DomainEvent,
        now: u64,
        maximum_owned_bytes: usize,
    ) -> Result<Option<OwnedOrganizationActivityCloseDelta>, OrganizationAvailabilityError> {
        match self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let memory = ctx.memory_budget().clone();
            // All business reasons are closed strings. The temporary codec
            // diagnostic is also funded until it is dropped or returned.
            let diagnostic = memory.reserve(1024, MemoryClass::Ordinary)?;
            let Some(input) = Event::read(event) else {
                return Ok(Err(
                    diagnostic.retain(invalid("unsupported organization activity close event"))
                ));
            };
            let Command::CloseActivityTick {
                organization_id,
                through_world_tick,
                previous_close_hash,
                source_catalog_root,
                through_event_id,
                through_event_hash,
                close_hash,
            } = input.inner
            else {
                return Ok(Err(
                    diagnostic.retain(invalid("unsupported organization activity close event"))
                ));
            };
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            let mut meter = Meter {
                work: &mut work,
                memory: Some(&memory),
            };
            let mut funding = Funding::new(&meter, maximum_owned_bytes)?;
            let outcome = (|| {
                let Some(_key) = prepare_commit(read, input, &mut meter)? else {
                    return Ok(None);
                };
                check_organization_binding(read, input, Some(organization_id), &mut meter)?;
                if *through_world_tick != now {
                    return Err(invalid("organization_activity_close_not_current_tick").into());
                }
                let registration = read.registration(organization_id, &mut meter)?;
                select_close(
                    read,
                    read.rules.map(|rules| &rules.organization_continuity),
                    registration,
                    CloseRequest {
                        organization_id,
                        now,
                        previous_close_hash: previous_close_hash.as_deref(),
                        source_catalog_root,
                        through_event_id: *through_event_id,
                        through_event_hash,
                        close_hash,
                    },
                    &mut meter,
                    &mut funding,
                )
            })();
            match outcome {
                Ok(Some(change)) => Ok(Ok(Some(OwnedOrganizationActivityCloseDelta {
                    change,
                    fee: funding.fee.expect("funded activity close"),
                }))),
                Ok(None) => Ok(Ok(None)),
                Err(Failure::Rule(error)) => Ok(Err(diagnostic.retain(error))),
                Err(Failure::Control(error)) => Err(error),
            }
        }) {
            Ok(Ok(change)) => Ok(change),
            Ok(Err(error)) => Err(OrganizationAvailabilityError::Rejected(error)),
            Err(error) => Err(OrganizationAvailabilityError::Control(error)),
        }
    }
}

#[cfg(test)]
#[path = "organization_activity_close_tests.rs"]
pub(super) mod tests;
