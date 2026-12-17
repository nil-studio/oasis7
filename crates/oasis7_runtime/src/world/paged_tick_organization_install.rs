//! Install the public sparse WorldState organization effects at outer keys.
use super::*;
use oasis7_world_state::world_rules::{
    OrganizationAvailabilityIntervalChange, OrganizationCaseChange, OrganizationContinuityCaseV1,
    OrganizationContinuityPhaseV1 as Phase, OrganizationRegistrationChange,
};

// Supply recovery admits runtime observations only for action zero. Like
// PreparedWorldRule, keep those transitions in the event stream but out of
// the request ledger. Other system commands still need their receipts.
pub(super) fn retains_supply_receipt(row: &SupplyRecovery) -> bool {
    !row.receipt.1.command.is_runtime_observation()
}

impl OrganizationEffect {
    pub(super) fn receipt(&self) -> Option<(&str, &WorldRuleReceiptV1)> {
        match self {
            Self::Availability(row) => row
                .receipt
                .as_ref()
                .map(|(key, receipt)| (key.as_str(), receipt)),
            Self::Recovery(row) => {
                retains_supply_receipt(row).then_some((row.receipt.0.as_str(), &row.receipt.1))
            }
            Self::Registration(row) => Some((&row.receipt.0, &row.receipt.1)),
            Self::Case(row) => Some((&row.receipt.0, &row.receipt.1)),
            Self::Close(_) => None,
            Self::Deposit(row) => Some((&row.receipt.0, &row.receipt.1)),
        }
    }

    /// The enclosing prepared install owns node/backing fees and the unchanged
    /// base generation. Every branch only moves an already selected row.
    pub(super) fn write(self, state: &mut WorldState, extra: InstallStrings, shared_custody: bool) {
        let rules = state.world_rules.get_or_insert_with(Default::default);
        let continuity = &mut rules.organization_continuity;
        let (receipt, governance, activity) = match self {
            Self::Availability(row) => {
                let registration = continuity
                    .registrations
                    .get_mut(&row.organization_id)
                    .expect("prepared availability registration");
                registration.last_accounted_world_tick = row.change.last_accounted_world_tick;
                registration.availability_paused_reason = row.change.availability_paused_reason;
                match row.change.interval {
                    OrganizationAvailabilityIntervalChange::Append(interval) => {
                        continuity
                            .availability
                            .entry(row.organization_id)
                            .or_default()
                            .push(interval);
                    }
                    OrganizationAvailabilityIntervalChange::ExtendLast { through_world_tick } => {
                        continuity
                            .availability
                            .get_mut(&row.organization_id)
                            .and_then(|history| history.last_mut())
                            .expect("prepared availability interval")
                            .through_world_tick = through_world_tick;
                    }
                }
                (row.receipt, None, row.activity)
            }
            Self::Recovery(row) => {
                let retain = retains_supply_receipt(&row);
                let row = *row;
                if let Some(stop) = row.stop {
                    let id = stop.failure.action_id;
                    state.pending_recipe_jobs.remove(&id);
                    state.settled_recipe_job_ids.insert(id);
                    state.industry_settlement_orders.insert(id, stop.order);
                    state.next_industry_settlement_order = stop.next;
                    state
                        .factory_production_failure_dispositions
                        .insert(id, stop.failure);
                }
                if let Some(o) = row.order {
                    if let Some(d) = o.delivery {
                        state
                            .agent_location_authorities
                            .insert(d.claim.target_agent_id, d.location);
                    }
                    rules.agent_orders.insert(o.key, o.row);
                }
                if let Some(g) = row.starter {
                    let g = *g;
                    rules.ordinary_starter.claims.insert(g.owner, g.claim);
                    state
                        .agent_location_authorities
                        .insert(g.location.0, g.location.1);
                    state.factory_site_authorities.insert(g.site.0, g.site.1);
                }
                if let Some(r) = row.execution {
                    rules.substitution.decisions.extend(r.decisions);
                    rules.substitution.settlements.extend(r.settlements);
                    rules.substitution.terminal_used.extend(r.terminal_used);
                    rules
                        .substitution
                        .retained_residuals
                        .extend(r.retained_residuals);
                    rules
                        .substitution
                        .conversion_domains
                        .extend(r.conversion_domains);
                }
                if let Some((id, authority)) = row.substitute {
                    rules.substitution.authorities.insert(id, *authority);
                }
                if let Some(work) = row.work {
                    let work = *work;
                    rules.industrial_work.receipts.extend(work.receipts);
                    rules.industrial_work.dispositions.extend(work.dispositions);
                    rules.industrial_work.sink_keys.extend(work.sink_keys);
                    rules.industrial_work.bindings.extend(work.bindings);

                    rules.industrial_work.roots.extend(work.roots);
                    rules.industrial_work.lots.extend(work.lots);
                    rules
                        .industrial_work
                        .imported_lot_authorities
                        .extend(work.imported_lot_authorities);
                }
                if let Some(s) = row.emergency {
                    rules.emergency_supply = *s;
                }
                if let Some(m) = row.minimum {
                    let supply = &mut rules.emergency_supply;
                    supply.world_id = Some(m.world);
                    supply.minimum_services.insert(m.id, m.contract);
                    supply.region_lineages.insert(m.region, m.lineage);
                }
                if let Some((key, auth)) = row.auth {
                    *rules
                        .supply_authorizations
                        .get_mut(&key)
                        .expect("prepared authorization") = auth;
                }
                if let Some((id, shipment)) = row.shipment {
                    *rules
                        .supply_shipments
                        .get_mut(&id)
                        .expect("prepared shipment") = shipment;
                }
                for (key, batch) in row.batches {
                    *rules.supply_batches.get_mut(&key).expect("prepared batch") = batch;
                }
                for (key, line) in row.lines {
                    *rules
                        .supply_lineages
                        .get_mut(&key)
                        .expect("prepared lineage") = line;
                }
                (
                    retain.then_some(row.receipt),
                    row.governance_effect,
                    row.activity,
                )
            }
            Self::Registration(row) => {
                match row.change {
                    OrganizationRegistrationChange::Enable {
                        registration,
                        members,
                        assets,
                        effects,
                    } => {
                        continuity.assets.extend(assets);
                        continuity.consumed_effects.extend(effects);
                        let members_by_id = continuity
                            .membership_history
                            .entry(extra.secondary_key.expect("prepared membership key"))
                            .or_default();
                        for member in members {
                            members_by_id
                                .entry(member.member_id)
                                .or_default()
                                .push(member.interval);
                        }
                        continuity
                            .registrations
                            .insert(row.organization_id, *registration);
                    }
                    OrganizationRegistrationChange::RegisterActivityContract {
                        contract_id,
                        source,
                        start_observation,
                        pause,
                    } => {
                        let registration = continuity
                            .registrations
                            .get_mut(&row.organization_id)
                            .expect("prepared activity registration");
                        if let Some(now) = start_observation {
                            registration.activity_observation_started_at_world_tick = Some(now);
                            registration.activity_close_cursor_world_tick = now.saturating_sub(1);
                            registration.activity_evidence_complete_through_world_tick =
                                now.saturating_sub(1);
                            registration.activity_close_hash = None;
                            registration.activity_last_closed_event_id = None;
                            registration.activity_last_closed_event_hash = None;
                        }
                        registration.activity_sources.insert(contract_id, *source);
                        if pause.is_some() {
                            registration.activity_evidence_paused_reason = pause;
                        }
                    }
                }
                (Some(row.receipt), row.governance_effect, row.activity)
            }
            Self::Close(row) => {
                for change in row.cancellations {
                    let case = continuity
                        .cases
                        .get_mut(&change.case_key)
                        .expect("prepared activity cancellation");
                    case.phase = Phase::Cancelled;
                    case.revision = change.revision;
                    case.stage_receipts.extend(change.append_receipt);
                }
                let registration = continuity
                    .registrations
                    .get_mut(&row.organization_id)
                    .expect("prepared close registration");
                let watermark = row.watermark;
                registration.activity_close_cursor_world_tick = watermark.close_cursor;
                registration.activity_close_hash = Some(watermark.close_hash);
                registration.activity_last_closed_event_id = Some(watermark.last_event_id);
                registration.activity_last_closed_event_hash = Some(watermark.last_event_hash);
                if let Some(tick) = watermark.observation_started {
                    registration.activity_observation_started_at_world_tick = Some(tick);
                }
                if let Some(tick) = watermark.complete_through {
                    registration.activity_evidence_complete_through_world_tick = tick;
                }
                registration.activity_evidence_paused_reason = watermark.paused_reason;
                (None, None, None)
            }
            Self::Deposit(row) => {
                let registration = continuity
                    .registrations
                    .get_mut(&row.deposit.organization_id)
                    .expect("prepared deposit registration");
                registration.manifest_root = row.manifest_root;
                registration.manifest_asset_refs = row.manifest_asset_refs;
                rules.organization_estate.insert(
                    extra.secondary_key.expect("prepared estate key"),
                    row.deposit,
                );
                continuity.assets.insert(row.asset_key, row.asset);
                // The shared material and actor banks already own the raw
                // debit, activity and mailbox for this same accepted event.
                (Some(row.receipt), None, None)
            }
            Self::Case(row) => {
                if let OrganizationCaseChange::Open(case) = row.change {
                    continuity.cases.insert(row.case_key, *case);
                } else if let OrganizationCaseChange::Custody(change) = row.change {
                    let case = continuity
                        .cases
                        .get_mut(&row.case_key)
                        .expect("prepared custody case");
                    case.revision = change.revision;
                    case.stage_receipts.push(change.stage_receipt);
                    if change.update_deposit {
                        let deposit = rules
                            .organization_estate
                            .get_mut(&change.asset_key)
                            .expect("prepared deposit");
                        deposit.disposed = true;
                        deposit.effect_receipt = extra.deposit_receipt;
                    }
                    continuity.consumed_effects.insert(
                        change.consumed_effect,
                        extra.secondary_key.expect("prepared custody asset key"),
                    );
                    continuity.assets.insert(change.asset_key, change.asset);
                    if !shared_custody {
                        state
                            .material_ledgers
                            .entry(change.credit.ledger)
                            .or_default()
                            .insert(change.credit.material, change.credit.balance);
                    }
                } else {
                    let case = continuity
                        .cases
                        .get_mut(&row.case_key)
                        .expect("prepared continuity case");
                    write_case(case, row.change);
                }
                (Some(row.receipt), row.governance_effect, row.activity)
            }
        };
        rules.requests.extend(receipt);
        rules.governance_effects.extend(governance);
        if !shared_custody && let Some((actor, at)) = activity {
            state
                .agents
                .get_mut(&actor)
                .expect("prepared organization actor")
                .last_active = at;
        }
    }

    pub(super) fn install_strings(
        &self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<InstallStrings> {
        let (key, deposit) = match self {
            Self::Registration(row)
                if matches!(&row.change, OrganizationRegistrationChange::Enable { .. }) =>
            {
                (Some(row.organization_id.as_str()), None)
            }
            Self::Case(row) => match &row.change {
                OrganizationCaseChange::Custody(change) => (
                    Some(change.asset_key.as_str()),
                    if change.update_deposit {
                        change.asset.effect_receipt.as_deref()
                    } else {
                        None
                    },
                ),
                _ => (None, None),
            },
            Self::Deposit(row) => (Some(row.asset_key.as_str()), None),
            _ => (None, None),
        };
        let bytes = key
            .map_or(0, str::len)
            .checked_add(deposit.map_or(0, str::len))
            .ok_or_else(invalid)?;
        ctx.charge_work(2, bytes as u64)?;
        Ok(InstallStrings {
            _fee: reserve(bytes, maximum, ctx)?,
            secondary_key: key.map(str::to_owned),
            deposit_receipt: deposit.map(str::to_owned),
        })
    }
}

pub(super) struct InstallStrings {
    secondary_key: Option<String>,
    deposit_receipt: Option<String>,
    pub(super) _fee: MemoryReservation,
}

pub(super) fn write_case(case: &mut OrganizationContinuityCaseV1, change: OrganizationCaseChange) {
    let (revision, stage_receipt) = match change {
        OrganizationCaseChange::Open(_) | OrganizationCaseChange::Custody(_) => {
            unreachable!("separate organization effect")
        }
        OrganizationCaseChange::Notice(change) => {
            case.phase = Phase::Notice;
            case.recipients = change.recipients;
            case.notified_at_clock = Some(change.notified_at_clock);
            case.notified_at_world_tick = Some(change.notified_at_world_tick);
            case.notice_receipt = Some(change.notice_receipt);
            (change.revision, change.stage_receipt)
        }
        OrganizationCaseChange::Advance(change) => {
            case.phase = change.phase;
            if let Some(clock) = change.protection_started_at_clock {
                case.protection_started_at_clock = Some(clock);
                case.candidate_window_starts_at_clock = change.candidate_window_starts_at_clock;
                case.protection_ends_at_clock = change.protection_ends_at_clock;
            }
            case.stage_receipts.extend(change.resumed_activity_receipt);
            (change.revision, change.stage_receipt)
        }
        OrganizationCaseChange::Successor(change) => {
            case.candidates
                .insert(change.candidate_key, *change.candidate);
            (change.revision, change.stage_receipt)
        }
        OrganizationCaseChange::Handoff(change) => {
            if let Some(previous) = change.previous_candidate_id.as_deref()
                && let Some(row) = case.candidates.get_mut(previous)
            {
                row.appointed = false;
            }
            case.candidates
                .get_mut(&change.candidate_id)
                .expect("prepared handoff candidate")
                .appointed = true;
            case.handoff_candidate_id = Some(change.candidate_id);
            case.handoff_scope_refs = change.scope_refs;
            case.handoff_expires_at_clock = Some(change.expires_at_clock);
            case.phase = Phase::Protected;
            (change.revision, change.stage_receipt)
        }
        OrganizationCaseChange::Remedy(change) => {
            case.remedies.insert(change.request_key, *change.row);
            (change.revision, change.stage_receipt)
        }
        OrganizationCaseChange::Resolution(change) => {
            case.quarantined_scope_refs
                .extend(change.quarantine_additions);
            if let Some(reclaim) = change.reclaim {
                case.phase = reclaim.phase;
                if reclaim.clears_handoff {
                    case.handoff_scope_refs.clear();
                    case.handoff_candidate_id = None;
                    case.handoff_expires_at_clock = None;
                    if let Some(id) = reclaim.unappoint
                        && let Some(candidate) = case.candidates.get_mut(&id)
                    {
                        candidate.appointed = false;
                    }
                } else {
                    case.handoff_scope_refs
                        .retain(|item| !change.supported_scope_refs.contains(item));
                }
            }
            let remedy = case
                .remedies
                .get_mut(&change.request_key)
                .expect("prepared remedy resolution");
            remedy.outcome = Some(change.outcome);
            remedy.supported_scope_refs = change.supported_scope_refs;
            remedy.adjudication_ref = Some(change.adjudication_ref);
            remedy.resolved_by = Some(change.resolved_by);
            (change.revision, change.stage_receipt)
        }
        OrganizationCaseChange::Disposition(change) => {
            case.disposition_stage = change.stage;
            if let Some(clock) = change.started_at_clock {
                case.phase = Phase::Disposition;
                case.disposition_started_at_clock = Some(clock);
            }
            (change.revision, change.stage_receipt)
        }
    };
    case.revision = revision;
    case.stage_receipts.push(stage_receipt);
}

type BalanceMap = std::collections::BTreeMap<String, i64>;

/// Work and backing for writes that can grow the retained state. Existing
/// graph values are never copied. A tree insertion can split at most the
/// search path plus a new root. A Vec grows only when its old size is full.
struct InstallBacking {
    bytes: usize,
}
impl InstallBacking {
    fn add(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.checked_add(bytes).ok_or_else(invalid)?;
        Ok(())
    }

    fn tree<K, V>(&mut self, upper_len: usize, writes: usize) -> Result<()> {
        if writes == 0 {
            return Ok(());
        }
        let splits = (usize::BITS - upper_len.max(1).leading_zeros()) as usize + 1;
        let node_bound = oasis7_proto::memory_budget::requested_btree_bytes::<K, V>(splits)
            .ok_or_else(invalid)?;
        self.add(node_bound.checked_mul(writes).ok_or_else(invalid)?)
    }

    fn vector<T>(&mut self, upper_len: usize, appends: usize) -> Result<()> {
        if appends == 0 {
            return Ok(());
        }
        let new_len = upper_len.checked_add(appends).ok_or_else(invalid)?;
        self.add(bytes::<T>(
            new_len.max(4).checked_mul(2).ok_or_else(invalid)?,
        )?)
    }
}

impl OrganizationEffect {
    pub(super) fn install_backing(
        &self,
        base: &WorldState,
        prior_entries: &[Entry<'_>],
        shared_custody: bool,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<MemoryReservation> {
        use oasis7_world_state::world_rules::{
            OrganizationActivityContractSourceV1, OrganizationAvailabilityIntervalV1,
            OrganizationManifestAssetV1, OrganizationRegistrationV1, OrganizationRemedyRequestV1,
            OrganizationSuccessorCandidateV1,
        };
        use std::collections::BTreeMap;
        let rules = base.world_rules.as_ref();
        let org = rules.map(|rules| &rules.organization_continuity);
        let prior = prior_entries.len();
        let mut prior_keys = prior;
        for entry in prior_entries {
            ctx.charge_work(1, 0)?;
            if let Entry::Effect(effect, _) = entry {
                let extra = match &effect.delta {
                    Self::Registration(row) => match &row.change {
                        OrganizationRegistrationChange::Enable {
                            assets,
                            effects,
                            members,
                            ..
                        } => assets
                            .len()
                            .checked_add(effects.len())
                            .and_then(|n| n.checked_add(members.len()))
                            .ok_or_else(invalid)?,
                        _ => 0,
                    },
                    Self::Case(row) => match &row.change {
                        OrganizationCaseChange::Resolution(change) => {
                            change.quarantine_additions.len()
                        }
                        _ => 0,
                    },
                    _ => 0,
                };
                prior_keys = prior_keys.checked_add(extra).ok_or_else(invalid)?;
            }
        }
        let plus = |count: usize| count.checked_add(prior).ok_or_else(invalid);
        let keys = |count: usize| count.checked_add(prior_keys).ok_or_else(invalid);
        let mut backing = InstallBacking { bytes: 0 };
        let receipt_count = plus(rules.map_or(0, |rules| rules.requests.len()))?;
        backing.tree::<String, WorldRuleReceiptV1>(
            receipt_count,
            usize::from(self.receipt().is_some()),
        )?;
        let gov_count = plus(rules.map_or(0, |rules| rules.governance_effects.len()))?;
        let case_receipt_count = |key: &str| {
            let base = org
                .and_then(|org| org.cases.get(key))
                .map_or(1, |case| case.stage_receipts.len());
            base.checked_add(prior.checked_mul(2).ok_or_else(invalid)?)
                .ok_or_else(invalid)
        };
        match self {
            Self::Recovery(row) => {
                backing.tree::<String, String>(
                    gov_count,
                    usize::from(row.governance_effect.is_some()),
                )?;
                if let Some(o) = &row.order {
                    backing
                        .tree::<String, oasis7_world_state::world_rules::AgentIndustrialOrderV1>(
                            plus(rules.map_or(0, |r| r.agent_orders.len()))?,
                            1,
                        )?;
                    if o.delivery.is_some() {
                        backing
                            .tree::<String, oasis7_world_state::state::AgentLocationAuthorityV1>(
                                plus(base.agent_location_authorities.len())?,
                                1,
                            )?;
                    }
                }
                if row.starter.is_some() {
                    backing
                        .tree::<String, oasis7_agent_api::world_action::OrdinaryStarterClaimV1>(
                            plus(rules.map_or(0, |r| r.ordinary_starter.claims.len()))?,
                            1,
                        )?;
                    backing.tree::<String, oasis7_world_state::state::AgentLocationAuthorityV1>(
                        plus(base.agent_location_authorities.len())?,
                        1,
                    )?;
                    backing.tree::<String, oasis7_world_state::state::FactorySiteAuthorityV1>(
                        plus(base.factory_site_authorities.len())?,
                        1,
                    )?;
                }
                if row.stop.is_some() {
                    backing.tree::<u64, ()>(plus(base.settled_recipe_job_ids.len())?, 1)?;
                    backing.tree::<u64, u64>(plus(base.industry_settlement_orders.len())?, 1)?;
                    backing.tree::<u64,oasis7_world_state::state::FactoryProductionFailureDispositionV1>(plus(base.factory_production_failure_dispositions.len())?,1)?;
                }
                if let Some(r) = row.execution.as_deref() {
                    backing
                        .tree::<String, oasis7_agent_api::world_action::SubstitutionDecisionV1>(
                            plus(rules.map_or(0, |r| r.substitution.decisions.len()))?,
                            r.decisions.len(),
                        )?;
                    backing
                        .tree::<String, oasis7_agent_api::world_action::ConversionSettlementV1>(
                            plus(rules.map_or(0, |r| r.substitution.settlements.len()))?,
                            r.settlements.len(),
                        )?;
                    backing.tree::<String, u64>(
                        plus(rules.map_or(0, |r| r.substitution.terminal_used.len()))?,
                        r.terminal_used.len(),
                    )?;
                    backing.tree::<String,oasis7_agent_api::world_action::SubstitutionResidualBalanceV1>(plus(rules.map_or(0,|r|r.substitution.retained_residuals.len()))?,r.retained_residuals.len())?;
                    backing.tree::<String, ()>(
                        plus(rules.map_or(0, |r| r.substitution.conversion_domains.len()))?,
                        r.conversion_domains.len(),
                    )?;
                }
                if let Some(r) = row.work.as_deref() {
                    backing.tree::<String, oasis7_agent_api::world_action::IndustrialReceiptV1>(
                        plus(rules.map_or(0, |r| r.industrial_work.receipts.len()))?,
                        r.receipts.len(),
                    )?;
                    backing.tree::<String, oasis7_agent_api::world_action::DispositionPlanV1>(
                        plus(rules.map_or(0, |r| r.industrial_work.dispositions.len()))?,
                        r.dispositions.len(),
                    )?;
                    backing.tree::<String, ()>(
                        plus(rules.map_or(0, |r| r.industrial_work.sink_keys.len()))?,
                        r.sink_keys.len(),
                    )?;
                    backing.vector::<oasis7_agent_api::world_action::ParentBindingRevisionV1>(
                        plus(rules.map_or(0, |r| r.industrial_work.bindings.len()))?,
                        r.bindings.len(),
                    )?;
                }
                if row.substitute.is_some() {
                    backing.tree::<String,oasis7_agent_api::world_action::SubstitutionExecutionAuthorityV1>(plus(rules.map_or(0,|r|r.substitution.authorities.len()))?,1)?;
                }
                if let Some(work) = &row.work {
                    use oasis7_agent_api::world_action::{
                        IndustrialLotAuthorityV1, IndustrialLotV1, RootOperationV1,
                    };
                    backing.tree::<String, IndustrialLotV1>(
                        plus(rules.map_or(0, |r| r.industrial_work.lots.len()))?,
                        work.lots.len(),
                    )?;
                    backing.tree::<String, IndustrialLotAuthorityV1>(
                        plus(
                            rules.map_or(0, |r| r.industrial_work.imported_lot_authorities.len()),
                        )?,
                        work.imported_lot_authorities.len(),
                    )?;
                    backing.tree::<String, RootOperationV1>(
                        plus(rules.map_or(0, |r| r.industrial_work.roots.len()))?,
                        work.roots.len(),
                    )?;
                }
                if row.minimum.is_some() {
                    backing
                        .tree::<String, oasis7_world_state::world_rules::MinimumServiceContractV1>(
                            plus(rules.map_or(0, |r| r.emergency_supply.minimum_services.len()))?,
                            1,
                        )?;
                    backing.tree::<String, String>(
                        plus(rules.map_or(0, |r| r.emergency_supply.region_lineages.len()))?,
                        1,
                    )?;
                }
            }
            Self::Deposit(_) => {
                use oasis7_world_state::world_rules::OrganizationEstateDepositV1;
                backing.tree::<String, OrganizationEstateDepositV1>(
                    plus(rules.map_or(0, |rules| rules.organization_estate.len()))?,
                    1,
                )?;
                backing.tree::<String, OrganizationManifestAssetV1>(
                    keys(org.map_or(0, |org| org.assets.len()))?,
                    1,
                )?;
            }
            Self::Availability(row)
                if matches!(
                    &row.change.interval,
                    OrganizationAvailabilityIntervalChange::Append(_)
                ) =>
            {
                let count = plus(org.map_or(0, |org| org.availability.len()))?;
                backing.tree::<String, Vec<OrganizationAvailabilityIntervalV1>>(count, 1)?;
                let previous = org
                    .and_then(|org| org.availability.get(&row.organization_id))
                    .map_or(0, Vec::len);
                backing.vector::<OrganizationAvailabilityIntervalV1>(plus(previous)?, 1)?;
            }
            Self::Registration(row) => {
                backing.tree::<String, String>(
                    gov_count,
                    usize::from(row.governance_effect.is_some()),
                )?;
                match &row.change {
                    OrganizationRegistrationChange::Enable {
                        members,
                        assets,
                        effects,
                        ..
                    } => {
                        backing.tree::<String, OrganizationRegistrationV1>(
                            plus(org.map_or(0, |org| org.registrations.len()))?,
                            1,
                        )?;
                        backing.tree::<String, OrganizationManifestAssetV1>(
                            keys(org.map_or(0, |org| org.assets.len()))?
                                .checked_add(assets.len())
                                .ok_or_else(invalid)?,
                            assets.len(),
                        )?;
                        backing.tree::<String, String>(
                            keys(org.map_or(0, |org| org.consumed_effects.len()))?
                                .checked_add(effects.len())
                                .ok_or_else(invalid)?,
                            effects.len(),
                        )?;
                        type History = (u64, Option<u64>, String);
                        backing.tree::<String, BTreeMap<String, Vec<History>>>(
                            plus(org.map_or(0, |org| org.membership_history.len()))?,
                            1,
                        )?;
                        let history =
                            org.and_then(|org| org.membership_history.get(&row.organization_id));
                        backing.tree::<String, Vec<History>>(
                            history
                                .map_or(0, BTreeMap::len)
                                .checked_add(members.len())
                                .ok_or_else(invalid)?,
                            members.len(),
                        )?;
                        for member in members {
                            ctx.charge_work(1, member.member_id.len() as u64)?;
                            let old = history
                                .and_then(|history| history.get(&member.member_id))
                                .map_or(0, Vec::len);
                            backing.vector::<History>(plus(old)?, 1)?;
                        }
                    }
                    OrganizationRegistrationChange::RegisterActivityContract { .. } => {
                        let prior_sources = org
                            .and_then(|org| org.registrations.get(&row.organization_id))
                            .map_or(0, |reg| reg.activity_sources.len());
                        backing.tree::<String, OrganizationActivityContractSourceV1>(
                            plus(prior_sources)?,
                            1,
                        )?;
                    }
                }
            }
            Self::Close(row) => {
                for change in &row.cancellations {
                    ctx.charge_work(1, change.case_key.len() as u64)?;
                    if change.append_receipt.is_some() {
                        backing.vector::<String>(case_receipt_count(&change.case_key)?, 1)?;
                    }
                }
            }
            Self::Case(row) => {
                backing.tree::<String, String>(
                    gov_count,
                    usize::from(row.governance_effect.is_some()),
                )?;
                let case = org.and_then(|org| org.cases.get(&row.case_key));
                if let OrganizationCaseChange::Open(_) = &row.change {
                    backing.tree::<String, OrganizationContinuityCaseV1>(
                        plus(org.map_or(0, |org| org.cases.len()))?,
                        1,
                    )?;
                } else {
                    backing.vector::<String>(case_receipt_count(&row.case_key)?, 2)?;
                }
                match &row.change {
                    OrganizationCaseChange::Successor(_) => backing
                        .tree::<String, OrganizationSuccessorCandidateV1>(
                        plus(case.map_or(0, |case| case.candidates.len()))?,
                        1,
                    )?,
                    OrganizationCaseChange::Remedy(_) => backing
                        .tree::<String, OrganizationRemedyRequestV1>(
                            plus(case.map_or(0, |case| case.remedies.len()))?,
                            1,
                        )?,
                    OrganizationCaseChange::Resolution(change) => {
                        let base_len = case.map_or(0, |case| case.quarantined_scope_refs.len());
                        let upper = keys(base_len)?
                            .checked_add(change.quarantine_additions.len())
                            .ok_or_else(invalid)?;
                        backing.tree::<String, ()>(upper, change.quarantine_additions.len())?;
                    }
                    OrganizationCaseChange::Custody(change) => {
                        // The continuity asset already exists. The consumed
                        // effect and credit may add outer or inner keys.
                        backing.tree::<String, String>(
                            plus(org.map_or(0, |org| org.consumed_effects.len()))?,
                            1,
                        )?;
                        if !shared_custody {
                            backing
                                .tree::<oasis7_agent_api::world_action::MaterialLedgerId, BalanceMap>(
                                    plus(base.material_ledgers.len())?,
                                    1,
                                )?;
                            let count = base
                                .material_ledgers
                                .get(&change.credit.ledger)
                                .map_or(0, BalanceMap::len);
                            backing.tree::<String, i64>(plus(count)?, 1)?;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        ctx.charge_work(1, backing.bytes as u64)?;
        reserve(backing.bytes, maximum, ctx)
    }
}
