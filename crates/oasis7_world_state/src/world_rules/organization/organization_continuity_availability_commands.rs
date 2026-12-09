use super::*;
use crate::world_rules::availability_work::{self, Failure, Meter};

/// Only the original two availability commands select this reducer.
#[derive(Clone, Copy)]
pub(in super::super) enum AvailabilityRequest<'a> {
    Record {
        organization_id: &'a str,
        from: u64,
        through: u64,
        world_writes: bool,
        notice: bool,
        remedy: bool,
        certificate: &'a GovernanceFinalityCertificate,
    },
    Finalize {
        organization_id: &'a str,
        through: u64,
    },
}

impl<'a> AvailabilityRequest<'a> {
    pub(in super::super) fn from_command(command: &'a Command) -> Option<Self> {
        match command {
            Command::RecordAvailability {
                organization_id,
                from_world_tick,
                through_world_tick,
                world_writes_available,
                notice_available,
                remedy_available,
                certificate,
            } => Some(Self::Record {
                organization_id,
                from: *from_world_tick,
                through: *through_world_tick,
                world_writes: *world_writes_available,
                notice: *notice_available,
                remedy: *remedy_available,
                certificate,
            }),
            Command::FinalizeAvailabilityUnknown {
                organization_id,
                through_world_tick,
            } => Some(Self::Finalize {
                organization_id,
                through: *through_world_tick,
            }),
            _ => None,
        }
    }

    pub(in super::super) fn organization_id(self) -> &'a str {
        match self {
            Self::Record {
                organization_id, ..
            }
            | Self::Finalize {
                organization_id, ..
            } => organization_id,
        }
    }
}

pub(in super::super) struct AvailabilitySelection<'a> {
    pub(in super::super) through: u64,
    pub(in super::super) pause: Option<&'static str>,
    pub(in super::super) interval: IntervalSelection<'a>,
}

pub(in super::super) enum IntervalSelection<'a> {
    Extend,
    Append {
        from: u64,
        world_writes: bool,
        notice: bool,
        remedy: bool,
        evidence: OrganizationAvailabilityEvidenceStatusV1,
        binding: &'a str,
        registration_receipt: &'a str,
        certificate_hash: String,
        hash_fee: Option<oasis7_proto::memory_budget::MemoryReservation>,
    },
}

impl AvailabilitySelection<'_> {
    pub(in super::super) fn materialize(self) -> super::OrganizationAvailabilityChange {
        let interval = match self.interval {
            IntervalSelection::Extend => {
                super::OrganizationAvailabilityIntervalChange::ExtendLast {
                    through_world_tick: self.through,
                }
            }
            IntervalSelection::Append {
                from,
                world_writes,
                notice,
                remedy,
                evidence,
                binding,
                registration_receipt,
                certificate_hash,
                hash_fee,
            } => {
                // A paid destination has already funded the retained hash.
                drop(hash_fee);
                super::OrganizationAvailabilityIntervalChange::Append(
                    OrganizationAvailabilityIntervalV1 {
                        from_world_tick: from,
                        through_world_tick: self.through,
                        world_writes_available: world_writes,
                        notice_available: notice,
                        remedy_available: remedy,
                        evidence_status: evidence,
                        world_binding: binding.to_owned(),
                        registration_receipt: registration_receipt.to_owned(),
                        certificate_hash,
                    },
                )
            }
        };
        super::OrganizationAvailabilityChange {
            last_accounted_world_tick: self.through,
            availability_paused_reason: self.pause.map(str::to_owned),
            interval,
        }
    }
}

pub(in super::super) struct AvailabilityFacts<'a> {
    pub(in super::super) read: OrganizationAvailabilityRead<'a>,
    pub(in super::super) rules: Option<&'a WorldRulesStateV1>,
    pub(in super::super) registration: Option<&'a OrganizationRegistrationV1>,
    pub(in super::super) last_accounted: Option<u64>,
    pub(in super::super) accounted_last: Option<LastAvailability<'a>>,
    pub(in super::super) target_last: Option<LastAvailability<'a>>,
}

#[derive(Clone, Copy)]
pub(in super::super) struct LastAvailability<'a> {
    pub(in super::super) row: &'a OrganizationAvailabilityIntervalV1,
    pub(in super::super) through: u64,
}

impl<'a> LastAvailability<'a> {
    pub(in super::super) fn new(
        row: &'a OrganizationAvailabilityIntervalV1,
        extension: Option<u64>,
    ) -> Self {
        Self {
            row,
            through: extension.unwrap_or(row.through_world_tick),
        }
    }
}

pub(in super::super) fn select_availability<'a>(
    facts: AvailabilityFacts<'a>,
    request: AvailabilityRequest<'_>,
    now: u64,
    world_binding: &'a str,
    meter: &mut Meter<'_>,
) -> availability_work::Result<AvailabilitySelection<'a>> {
    let AvailabilityFacts {
        read,
        rules,
        registration,
        last_accounted,
        accounted_last,
        target_last,
    } = facts;
    let state = read.world;
    if matches!(request, AvailabilityRequest::Record { .. }) && world_binding.is_empty() {
        return Err(invalid("world_binding_required").into());
    }
    let registration =
        registration.ok_or_else(|| invalid("organization_continuity_not_enabled"))?;
    let expected_from =
        accounted_through_interval(accounted_last.map(|last| last.through), registration)
            .max(last_accounted.unwrap_or_default())
            .saturating_add(1);

    let selection = match request {
        AvailabilityRequest::Record {
            organization_id,
            from,
            through,
            world_writes,
            notice,
            remedy,
            certificate,
            ..
        } => {
            if from != expected_from
                || through < from
                || through > now
                || through.saturating_sub(from).saturating_add(1) > MAX_INTERVAL_TICKS
            {
                return Err(invalid("availability_interval_not_contiguous_or_bounded").into());
            }
            let (manifest, _fee) =
                availability_manifest_root(read, rules, &registration.organization_id, meter)?;
            let expected = read.manifest(organization_id, registration, meter)?.root;
            meter.charge(1, expected.len())?;
            if manifest != expected {
                return Err(invalid("organization_manifest_drift").into());
            }
            let payload = availability_certificate_preimage(
                registration,
                world_binding,
                (from, through),
                (world_writes, notice, remedy),
            );
            let (manifest_hash, _fee) = meter.hash_json(&payload)?;
            let proposal_id = u64::from_str_radix(&manifest_hash[..16], 16)
                .map_err(|_| invalid("organization_availability_proposal_id_invalid"))?;
            if certificate.proposal_id != proposal_id {
                return Err(invalid("organization_availability_proposal_id_mismatch").into());
            }
            if meter.memory.is_some() {
                crate::world_rules::authority::verify_world_rule_authority_paid(
                    state.governance_finality_signer_registry.as_ref(),
                    &state.node_identity_bindings,
                    &manifest_hash,
                    through,
                    certificate,
                    meter,
                )?;
            } else {
                verify_world_rule_authority(state, &manifest_hash, through, certificate)?;
            }
            let (certificate_hash, hash_fee) = meter.hash_json(certificate)?;
            AvailabilitySelection {
                through,
                pause: if through < now {
                    Some("availability_unknown")
                } else if !(world_writes && notice && remedy) {
                    Some("service_unavailable")
                } else {
                    None
                },
                interval: IntervalSelection::Append {
                    from,
                    world_writes,
                    notice,
                    remedy,
                    evidence: OrganizationAvailabilityEvidenceStatusV1::Certified,
                    binding: world_binding,
                    registration_receipt: &registration.registration_receipt,
                    certificate_hash,
                    hash_fee,
                },
            }
        }
        AvailabilityRequest::Finalize { through, .. } => {
            if through != now || through < expected_from {
                return Err(
                    invalid("availability_unknown_finalization_not_current_or_contiguous").into(),
                );
            }
            meter.charge(
                1,
                registration
                    .world_binding
                    .len()
                    .saturating_add(registration.registration_receipt.len()),
            )?;
            let extend = target_last.is_some_and(|previous| {
                previous.row.evidence_status == OrganizationAvailabilityEvidenceStatusV1::Unknown
                    && previous.through.saturating_add(1) == expected_from
                    && previous.row.world_binding == registration.world_binding
                    && previous.row.registration_receipt == registration.registration_receipt
            });
            AvailabilitySelection {
                through,
                pause: Some("availability_unknown"),
                interval: if extend {
                    IntervalSelection::Extend
                } else {
                    IntervalSelection::Append {
                        from: expected_from,
                        world_writes: false,
                        notice: false,
                        remedy: false,
                        evidence: OrganizationAvailabilityEvidenceStatusV1::Unknown,
                        binding: world_binding,
                        registration_receipt: &registration.registration_receipt,
                        certificate_hash: String::new(),
                        hash_fee: None,
                    }
                },
            }
        }
    };
    Ok(selection)
}

pub(super) fn apply_continuity_availability_command(
    state: &WorldState,
    continuity: &mut OrganizationContinuityStateV1,
    command: &Command,
    now: u64,
    world_binding: &str,
) -> Result<String, WorldError> {
    let request = AvailabilityRequest::from_command(command).expect("availability command");
    let organization_id = request.organization_id();
    let mut meter = Meter {
        work: &mut |_, _| Ok(()),
        memory: None,
    };
    let registration = continuity.registrations.get(organization_id);
    let change = select_availability(
        AvailabilityFacts {
            read: OrganizationAvailabilityRead::from_world(state),
            rules: state.world_rules.as_ref(),
            registration,
            last_accounted: None,
            accounted_last: registration
                .and_then(|row| continuity.availability.get(&row.organization_id))
                .and_then(|values| values.last())
                .map(|row| LastAvailability::new(row, None)),
            target_last: continuity
                .availability
                .get(organization_id)
                .and_then(|values| values.last())
                .map(|row| LastAvailability::new(row, None)),
        },
        request,
        now,
        world_binding,
        &mut meter,
    )
    .map_err(|error| match error {
        Failure::Rule(error) => error,
        Failure::Control(_) => unreachable!("unmetered availability preparation"),
    })?
    .materialize();
    super::apply_availability_change(continuity, organization_id, change);
    Ok(organization_id.to_owned())
}
