//! Sparse organization case and notice decisions shared with the event reducer.
use super::*;
use crate::DomainEvent;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use crate::world_rules::WorldRuleReceiptV1;
use crate::world_rules::availability_work::{self, Failure, Meter};
use availability::{Event, check_organization_binding, checked_sum, prepare_commit};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use registration::Funding;
use std::mem::size_of;

#[path = "organization_estate_replay.rs"]
mod estate;
#[path = "organization_case_facts.rs"]
mod facts;
#[path = "organization_continuity_handoff_commands.rs"]
mod handoff;
#[path = "organization_lifecycle_census.rs"]
pub(super) mod lifecycle;
#[path = "organization_continuity_case_commands.rs"]
mod reducer;
#[path = "organization_remedy_replay.rs"]
mod remedy;
#[path = "organization_remedy_facts.rs"]
mod remedy_facts;
#[path = "organization_successor_facts.rs"]
mod successor_facts;
use facts::CaseFacts;
pub(super) use facts::{CaseView, for_each_case, has_open_case, staged_asset};
pub(super) use successor_facts::staged_amount;

#[derive(Debug, Clone)]
pub enum OrganizationCaseChange {
    Open(Box<OrganizationContinuityCaseV1>),
    Notice(OrganizationNoticeChange),
    Advance(OrganizationPhaseChange),
    Successor(OrganizationSuccessorChange),
    Handoff(OrganizationHandoffChange),
    Remedy(OrganizationRemedyChange),
    Resolution(OrganizationRemedyResolution),
    Disposition(OrganizationDispositionChange),
    Custody(Box<OrganizationCustodyChange>),
}

#[derive(Debug, Clone)]
pub struct OrganizationDispositionChange {
    pub stage: OrganizationDispositionStageV1,
    /// Set only when entering Disposition from the initial stage.
    pub started_at_clock: Option<u64>,
    pub revision: u64,
    pub stage_receipt: String,
}

#[derive(Debug, Clone)]
pub struct OrganizationCustodyChange {
    pub asset_key: String,
    pub asset: OrganizationManifestAssetV1,
    /// A deposit at the authoritative asset key receives the disposal flag
    /// and this effect receipt. Its other fields are retained.
    pub update_deposit: bool,
    pub credit: OrganizationCustodyCredit,
    pub consumed_effect: String,
    pub revision: u64,
    pub stage_receipt: String,
}

#[derive(Debug, Clone)]
pub struct OrganizationCustodyCredit {
    pub ledger: MaterialLedgerId,
    pub material: String,
    /// Absolute raw balance. An explicit zero is kept on installation.
    pub balance: i64,
}

#[derive(Debug, Clone)]
pub struct OrganizationNoticeChange {
    pub revision: u64,
    pub recipients: BTreeSet<String>,
    pub notified_at_clock: u64,
    pub notified_at_world_tick: u64,
    pub notice_receipt: String,
    pub stage_receipt: String,
}

#[derive(Debug, Clone)]
pub struct OrganizationPhaseChange {
    pub phase: OrganizationContinuityPhaseV1,
    pub revision: u64,
    pub protection_started_at_clock: Option<u64>,
    pub candidate_window_starts_at_clock: Option<u64>,
    pub protection_ends_at_clock: Option<u64>,
    pub resumed_activity_receipt: Option<String>,
    pub stage_receipt: String,
}

#[derive(Debug, Clone)]
pub struct OrganizationSuccessorChange {
    pub candidate_key: String,
    pub candidate: Box<OrganizationSuccessorCandidateV1>,
    pub revision: u64,
    pub stage_receipt: String,
}

#[derive(Debug, Clone)]
pub struct OrganizationHandoffChange {
    pub previous_candidate_id: Option<String>,
    pub candidate_id: String,
    pub scope_refs: BTreeSet<String>,
    pub expires_at_clock: u64,
    pub revision: u64,
    pub stage_receipt: String,
}

#[derive(Debug, Clone)]
pub struct OrganizationRemedyChange {
    pub request_key: String,
    pub row: Box<OrganizationRemedyRequestV1>,
    pub revision: u64,
    pub stage_receipt: String,
}

#[derive(Debug, Clone)]
pub struct OrganizationReclaimChange {
    pub phase: OrganizationContinuityPhaseV1,
    pub clears_handoff: bool,
    pub unappoint: Option<String>,
}

#[derive(Debug, Clone)]
pub struct OrganizationRemedyResolution {
    pub request_key: String,
    pub outcome: RemedyOutcome,
    pub supported_scope_refs: BTreeSet<String>,
    pub quarantine_additions: BTreeSet<String>,
    pub adjudication_ref: String,
    pub reclaim: Option<OrganizationReclaimChange>,
    pub revision: u64,
    pub stage_receipt: String,
    pub resolved_by: String,
}

impl OrganizationRemedyResolution {
    fn install(self, row: &mut OrganizationContinuityCaseV1) {
        row.quarantined_scope_refs.extend(self.quarantine_additions);
        if let Some(reclaim) = self.reclaim {
            row.phase = reclaim.phase;
            if reclaim.clears_handoff {
                row.handoff_scope_refs.clear();
                row.handoff_candidate_id = None;
                row.handoff_expires_at_clock = None;
                if let Some(id) = reclaim.unappoint
                    && let Some(candidate) = row.candidates.get_mut(&id)
                {
                    candidate.appointed = false;
                }
            } else {
                row.handoff_scope_refs
                    .retain(|item| !self.supported_scope_refs.contains(item));
            }
        }
        let remedy = row
            .remedies
            .get_mut(&self.request_key)
            .expect("validated remedy resolution");
        remedy.outcome = Some(self.outcome);
        remedy.supported_scope_refs = self.supported_scope_refs;
        remedy.adjudication_ref = Some(self.adjudication_ref);
        remedy.resolved_by = Some(self.resolved_by);
        row.revision = self.revision;
        row.stage_receipts.push(self.stage_receipt);
    }
}

/// Owned sparse rows. Installation supplies the destination map and vector
/// backing. Existing candidate, remedy and estate rows remain borrowed.
#[derive(Debug, Clone)]
pub struct OrganizationCaseDelta {
    pub case_key: String,
    pub change: OrganizationCaseChange,
    pub receipt: (String, WorldRuleReceiptV1),
    pub governance_effect: Option<(String, String)>,
    pub activity: Option<(String, u64)>,
}

#[derive(Debug)]
pub struct OwnedOrganizationCaseDelta {
    change: OrganizationCaseDelta,
    fee: MemoryReservation,
}

impl OwnedOrganizationCaseDelta {
    pub fn change(&self) -> &OrganizationCaseDelta {
        &self.change
    }
    pub fn reserved_owned_bytes(&self) -> usize {
        self.fee.bytes()
    }
    pub fn transfer_into(
        mut self,
        fee: &mut MemoryReservation,
    ) -> Result<OrganizationCaseDelta, ControlPageError> {
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        Ok(self.change)
    }
}

impl OrganizationCaseChange {
    fn install(self, continuity: &mut OrganizationContinuityStateV1, key: String) {
        match self {
            Self::Open(row) => {
                continuity.cases.insert(key, *row);
            }
            Self::Notice(change) => {
                let row = continuity
                    .cases
                    .get_mut(&key)
                    .expect("validated notice case");
                row.phase = OrganizationContinuityPhaseV1::Notice;
                row.revision = change.revision;
                row.recipients = change.recipients;
                row.notified_at_clock = Some(change.notified_at_clock);
                row.notified_at_world_tick = Some(change.notified_at_world_tick);
                row.notice_receipt = Some(change.notice_receipt);
                row.stage_receipts.push(change.stage_receipt);
            }
            Self::Advance(change) => {
                let row = continuity
                    .cases
                    .get_mut(&key)
                    .expect("validated phase case");
                row.phase = change.phase;
                row.revision = change.revision;
                if let Some(clock) = change.protection_started_at_clock {
                    row.protection_started_at_clock = Some(clock);
                    row.candidate_window_starts_at_clock = change.candidate_window_starts_at_clock;
                    row.protection_ends_at_clock = change.protection_ends_at_clock;
                }
                if let Some(receipt) = change.resumed_activity_receipt {
                    row.stage_receipts.push(receipt);
                }
                row.stage_receipts.push(change.stage_receipt);
            }
            Self::Successor(change) => {
                let row = continuity
                    .cases
                    .get_mut(&key)
                    .expect("validated successor case");
                row.candidates
                    .insert(change.candidate_key, *change.candidate);
                row.revision = change.revision;
                row.stage_receipts.push(change.stage_receipt);
            }
            Self::Handoff(change) => {
                let row = continuity
                    .cases
                    .get_mut(&key)
                    .expect("validated handoff case");
                if let Some(previous) = change.previous_candidate_id.as_deref()
                    && let Some(previous) = row.candidates.get_mut(previous)
                {
                    previous.appointed = false;
                }
                row.candidates
                    .get_mut(&change.candidate_id)
                    .expect("validated successor")
                    .appointed = true;
                row.handoff_candidate_id = Some(change.candidate_id);
                row.handoff_scope_refs = change.scope_refs;
                row.handoff_expires_at_clock = Some(change.expires_at_clock);
                row.phase = OrganizationContinuityPhaseV1::Protected;
                row.revision = change.revision;
                row.stage_receipts.push(change.stage_receipt);
            }
            Self::Remedy(change) => {
                let row = continuity
                    .cases
                    .get_mut(&key)
                    .expect("validated remedy case");
                row.remedies.insert(change.request_key, *change.row);
                row.revision = change.revision;
                row.stage_receipts.push(change.stage_receipt);
            }
            Self::Resolution(change) => change.install(
                continuity
                    .cases
                    .get_mut(&key)
                    .expect("validated remedy resolution case"),
            ),
            Self::Disposition(change) => {
                let row = continuity
                    .cases
                    .get_mut(&key)
                    .expect("validated disposition case");
                row.disposition_stage = change.stage;
                if let Some(clock) = change.started_at_clock {
                    row.phase = OrganizationContinuityPhaseV1::Disposition;
                    row.disposition_started_at_clock = Some(clock);
                }
                row.revision = change.revision;
                row.stage_receipts.push(change.stage_receipt);
            }
            Self::Custody(change) => {
                let row = continuity
                    .cases
                    .get_mut(&key)
                    .expect("validated custody case");
                row.revision = change.revision;
                row.stage_receipts.push(change.stage_receipt);
                continuity
                    .consumed_effects
                    .insert(change.consumed_effect, change.asset_key.clone());
                continuity.assets.insert(change.asset_key, change.asset);
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct CaseRequest<'a> {
    pub(super) actor: &'a str,
    pub(super) key: &'a str,
    pub(super) command: &'a WorldRuleCommandV1,
    pub(super) now: u64,
}

impl<'a> CaseRequest<'a> {
    fn subject(self) -> &'a Command {
        let WorldRuleCommandV1::OrganizationContinuity { command } = self.command else {
            unreachable!("organization case command")
        };
        command
    }

    fn case_key(self) -> &'a str {
        match self.subject() {
            Command::AdvancePhase { case_id, .. }
            | Command::PublishNotice { case_id, .. }
            | Command::SubmitSuccessor { case_id, .. }
            | Command::CommitHandoff { case_id, .. }
            | Command::SubmitRemedy { case_id, .. }
            | Command::ResolveRemedy { case_id, .. }
            | Command::AdvanceDisposition { case_id, .. }
            | Command::SettleEstateAsset { case_id, .. } => case_id,
            _ => self.key,
        }
    }

    fn result_id(self) -> &'a str {
        match self.subject() {
            Command::AdvancePhase { case_id, .. } | Command::AdvanceDisposition { case_id, .. } => {
                case_id
            }
            Command::SettleEstateAsset { asset_ref, .. } => asset_ref,
            Command::SubmitSuccessor { candidate_id, .. }
            | Command::CommitHandoff { candidate_id, .. } => candidate_id,
            Command::SubmitRemedy { request_id, .. }
            | Command::ResolveRemedy { request_id, .. } => request_id,
            _ => self.key,
        }
    }
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Check the original war risk freeze with current paid organization cases.
    pub fn paid_organization_risk_frozen(
        &mut self,
        read: OrganizationAvailabilityRead<'_>,
        id: &str,
    ) -> Result<bool, ControlPageError> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            let mut meter = Meter {
                work: &mut work,
                memory: None,
            };
            let continuity = read.rules.map(|rules| &rules.organization_continuity);
            let has_open =
                facts::has_open_case(read, continuity, id, &mut meter).map_err(|failure| {
                    match failure {
                        Failure::Control(error) => error,
                        Failure::Rule(_) => {
                            ControlPageError::Invalid("paid organization risk case")
                        }
                    }
                })?;
            if has_open {
                return Ok(true);
            }
            if let Some(rules) = read.rules {
                for case in rules.organization_cases.values() {
                    meter.charge(1, case.organization_id.len().min(id.len()))?;
                    if case.organization_id == id
                        && crate::world_rules::legacy_organization_risk_frozen(case)
                    {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        })
    }

    /// Prepare one case transition using the same authoritative facts and
    /// decision as the live event reducer.
    // dark: #8600
    pub fn prepare_organization_case(
        &mut self,
        read: OrganizationAvailabilityRead<'_>,
        event: &DomainEvent,
        now: u64,
        maximum_owned_bytes: usize,
    ) -> Result<Option<OwnedOrganizationCaseDelta>, OrganizationAvailabilityError> {
        match self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let memory = ctx.memory_budget().clone();
            let diagnostic = memory.reserve(1024, MemoryClass::Ordinary)?;
            let Some(input) = Event::read(event).filter(|input| {
                matches!(
                    input.inner,
                    Command::OpenDormancyCase { .. }
                        | Command::OpenVoluntaryCase { .. }
                        | Command::AdvancePhase { .. }
                        | Command::PublishNotice { .. }
                        | Command::SubmitSuccessor { .. }
                        | Command::CommitHandoff { .. }
                        | Command::SubmitRemedy { .. }
                        | Command::ResolveRemedy { .. }
                        | Command::AdvanceDisposition { .. }
                        | Command::SettleEstateAsset { .. }
                )
            }) else {
                return Ok(Err(
                    diagnostic.retain(invalid("unsupported organization case event"))
                ));
            };
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            let mut meter = Meter {
                work: &mut work,
                memory: Some(&memory),
            };
            let mut funding = Funding::new(&meter, maximum_owned_bytes)?;
            let facts = CaseFacts {
                read,
                continuity: read.rules.map(|rules| &rules.organization_continuity),
                manifest_rules: read.rules,
            };
            let prepared = (|| {
                let Some(key) = prepare_commit(read, input, &mut meter)? else {
                    return Ok(None);
                };
                let org = match input.inner {
                    Command::OpenDormancyCase {
                        organization_id, ..
                    }
                    | Command::OpenVoluntaryCase {
                        organization_id, ..
                    } => Some(organization_id.as_str()),
                    Command::AdvancePhase { case_id, .. }
                    | Command::PublishNotice { case_id, .. }
                    | Command::SubmitSuccessor { case_id, .. }
                    | Command::CommitHandoff { case_id, .. }
                    | Command::SubmitRemedy { case_id, .. }
                    | Command::ResolveRemedy { case_id, .. }
                    | Command::AdvanceDisposition { case_id, .. }
                    | Command::SettleEstateAsset { case_id, .. } => facts
                        .get_case(case_id, &mut meter)?
                        .map(|case| case.row.organization_id.as_str()),
                    _ => unreachable!("filtered organization case command"),
                };
                check_organization_binding(read, input, org, &mut meter)?;
                let request = CaseRequest {
                    actor: input.actor,
                    key: &key.key,
                    command: input.command,
                    now,
                };
                let change = reducer::select(facts, request, None, &mut meter, &mut funding)?;
                Ok(Some((key, change)))
            })();
            let (key, change) = match prepared {
                Ok(Some(value)) => value,
                Ok(None) => return Ok(Ok(None)),
                Err(Failure::Rule(error)) => return Ok(Err(diagnostic.retain(error))),
                Err(Failure::Control(error)) => return Err(error),
            };
            let command_bytes = ctx.world_rule_command_clone_bytes(input.command)?;
            let request = CaseRequest {
                actor: input.actor,
                key: &key.key,
                command: input.command,
                now,
            };
            let result = request.result_id();
            let proposal = input.command.governance_proposal();
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            funding.add(
                &mut Meter {
                    work: &mut work,
                    memory: Some(&memory),
                },
                checked_sum(&[
                    size_of::<OrganizationCaseDelta>(),
                    request.case_key().len(),
                    key.key.capacity(),
                    result.len(),
                    input.actor.len(),
                    input.request_id.len(),
                    command_bytes,
                    proposal.map_or(0, |id| id.len().saturating_add(result.len())),
                    if input.action_id > 0 {
                        input.actor.len()
                    } else {
                        0
                    },
                ])?,
            )?;
            let result_id = result.to_owned();
            let governance_effect = proposal.map(|id| (id.to_owned(), result.to_owned()));
            let change = OrganizationCaseDelta {
                case_key: request.case_key().to_owned(),
                change,
                receipt: (
                    key.key,
                    WorldRuleReceiptV1 {
                        request_id: input.request_id.to_owned(),
                        actor_id: input.actor.to_owned(),
                        command: input.command.clone(),
                        committed_at: now,
                        result_id,
                    },
                ),
                governance_effect,
                activity: (input.action_id > 0).then(|| (input.actor.to_owned(), now)),
            };
            drop(key.fee);
            Ok(Ok(Some(OwnedOrganizationCaseDelta {
                change,
                fee: funding.fee.expect("funded case"),
            })))
        }) {
            Ok(Ok(change)) => Ok(change),
            Ok(Err(error)) => Err(OrganizationAvailabilityError::Rejected(error)),
            Err(error) => Err(OrganizationAvailabilityError::Control(error)),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_hot_case(
    state: &WorldState,
    rules: &mut WorldRulesStateV1,
    continuity: &mut OrganizationContinuityStateV1,
    actor: &str,
    key: &str,
    command: &WorldRuleCommandV1,
    now: u64,
    ledgers: &mut BTreeMap<MaterialLedgerId, BTreeMap<String, i64>>,
) -> Result<String, WorldError> {
    let request = CaseRequest {
        actor,
        key,
        command,
        now,
    };
    let change = reducer::select(
        CaseFacts {
            read: OrganizationAvailabilityRead::from_rules(state, Some(rules)),
            continuity: Some(continuity),
            manifest_rules: state.world_rules.as_ref(),
        },
        request,
        Some(ledgers),
        &mut Meter {
            work: &mut |_, _| Ok(()),
            memory: None,
        },
        &mut Funding::hot(),
    )
    .map_err(|error| match error {
        Failure::Rule(error) => error,
        Failure::Control(_) => unreachable!("unmetered organization case"),
    })?;
    if let OrganizationCaseChange::Custody(delta) = &change {
        let credit = &delta.credit;
        ledgers
            .entry(credit.ledger.clone())
            .or_insert_with(|| {
                state
                    .material_ledgers
                    .get(&credit.ledger)
                    .cloned()
                    .unwrap_or_default()
            })
            .insert(credit.material.clone(), credit.balance);
        if delta.update_deposit {
            let deposit = rules
                .organization_estate
                .get_mut(&delta.asset_key)
                .expect("validated estate deposit");
            deposit.disposed = true;
            deposit.effect_receipt = delta.asset.effect_receipt.clone();
        }
    }
    change.install(continuity, request.case_key().to_owned());
    Ok(request.result_id().to_owned())
}

#[cfg(test)]
#[path = "organization_cases_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "organization_successor_tests.rs"]
pub(super) mod successor_tests;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "organization_remedy_tests.rs"]
mod remedy_tests;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "organization_estate_tests.rs"]
mod estate_tests;
