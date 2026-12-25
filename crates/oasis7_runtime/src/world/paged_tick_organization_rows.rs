//! Candidate buffer, debit projection, staged views, and paid preparation for Tick organizations.
use super::*;

#[derive(Clone, Copy, Default)]
pub(super) struct OrganizationPrepareSources<'a, 'b, 'c> {
    pub(super) actors: Option<&'a AgentRows<'b>>,
    pub(super) loans: &'a [OrganizationInputLoan<'c>],
    pub(super) material_edits: Option<&'a TickMaterialLedgerEdits>,
}

impl<'a> OrganizationRows<'a> {
    pub(in super::super) fn new(
        base: &'a World,
        fence: ExecutionFence,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Self> {
        ctx.qualify_owned_control_allocations()?;
        let pool = ctx.memory_budget().clone();
        let backing = pool.reserve(0, MemoryClass::Ordinary)?;
        let identity_fee = pool.reserve(
            size_of::<MemoryReservation>() + size_of::<[usize; 2]>(),
            MemoryClass::Ordinary,
        )?;
        Ok(Self {
            base,
            fence,
            entries: Vec::new(),
            backing,
            pool,
            identity: Arc::new(identity_fee),
        })
    }

    pub(super) fn qualify(
        &self,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<()> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        if !self.pool.same_pool(ctx.memory_budget())
            || !self.backing.uses_budget(ctx.memory_budget())
            || !self.identity.uses_budget(ctx.memory_budget())
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn prepare_next(
        &self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<EntryGrowth<'a>>> {
        if self.entries.len() < self.entries.capacity() {
            return Ok(None);
        }
        let count = self.entries.len().checked_add(1).ok_or_else(invalid)?;
        let capacity = count.checked_next_power_of_two().ok_or_else(invalid)?;
        let new_bytes = bytes::<Entry<'_>>(capacity)?;
        let move_bytes = bytes::<Entry<'_>>(self.entries.len())?;
        ctx.charge_work(
            count as u64,
            new_bytes.checked_add(move_bytes).ok_or_else(invalid)? as u64,
        )?;
        let fee = reserve(new_bytes, maximum, ctx)?;
        let entries = Vec::with_capacity(capacity);
        if entries.capacity() != capacity {
            return Err(invalid());
        }
        Ok(Some(EntryGrowth { entries, fee }))
    }

    pub(super) fn reserve_next(
        &mut self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<()> {
        if let Some(growth) = self.prepare_next(maximum, ctx)? {
            growth.apply(self);
        }
        Ok(())
    }

    /// Admit only an earlier effect accepted by its own private Tick writer.
    pub(in super::super) fn contribute_evidence(
        &mut self,
        evidence: &'a ReservedValue<OrganizationEvidence<'a>>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<()> {
        ctx.contribute(|ctx| {
            self.qualify(ctx)?;
            if !evidence.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            self.reserve_next(maximum, ctx)
        })?;
        self.entries.push(Entry::Evidence(evidence));
        Ok(())
    }

    pub(in super::super) fn input_position(&self) -> usize {
        self.entries.len()
    }

    pub(in super::super) fn project_debits<'r>(
        &'r self,
        recipes: &'r super::super::recipe_rows::RecipeRows,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<ReservedValue<oasis7_world_state::state::TickRuleDebits<'r>>> {
        use oasis7_proto::memory_budget::requested_btree_bytes;
        use oasis7_world_state::state::TickRuleDebits;
        let power = &recipes.power.values;
        self.qualify(ctx)?;
        let count = self.entries.len();
        let nodes = requested_btree_bytes::<&str, &OrganizationDepositDelta>(count)
            .and_then(|n| n.checked_mul(3))
            .ok_or_else(invalid)?;
        let history = requested_btree_bytes::<&str, Vec<&OrganizationAvailabilityDelta>>(count)
            .and_then(|n| {
                n.checked_add(count.checked_mul(4 * size_of::<&OrganizationAvailabilityDelta>())?)
            })
            .ok_or_else(invalid)?;
        let indexes = case_projection::indexes(count)?;
        let nodes = nodes
            .checked_add(history)
            .and_then(|n| n.checked_add(indexes))
            .ok_or_else(invalid)?;
        if nodes > maximum {
            return Err(invalid());
        }
        ctx.charge_work(count as u64 + 1, nodes as u64)?;
        let mut fee = ctx.memory_budget().reserve(nodes, MemoryClass::Ordinary)?;
        let empty = oasis7_world_state::world_rules::WorldRulesStateV1::default();
        let base = self.base.state.world_rules.as_ref().unwrap_or(&empty);
        let mut rows = TickRuleDebits {
            recovery: Default::default(),
            enabled: Default::default(),
            members: Default::default(),
            contracts: Default::default(),
            cases: Default::default(),
            governance: Default::default(),
            assets: Default::default(),
            consumed: Default::default(),
            intervals: Default::default(),
            power,
            receipts: Default::default(),
            deposits: Default::default(),
            manifests: Default::default(),
        };
        for entry in &self.entries {
            let Entry::Effect(effect, _) = entry else {
                return Err(invalid());
            };
            if let OrganizationEffect::Recovery(delta) = &effect.delta {
                case_projection::recover(&mut rows, delta, &mut fee, maximum, ctx)?;
                continue;
            }
            if let OrganizationEffect::Registration(delta) = &effect.delta {
                case_projection::registration(&mut rows, delta, &mut fee, maximum, ctx)?;
                continue;
            }
            if matches!(effect.delta, OrganizationEffect::Case(_)) {
                case_projection::project(
                    &mut rows,
                    effect,
                    self.base.state.world_rules.as_ref(),
                    &mut fee,
                    maximum,
                    ctx,
                )?;
                continue;
            }
            if let OrganizationEffect::Availability(delta) = &effect.delta {
                let org = delta.organization_id.as_str();
                pay_lookup(count, org, ctx)?;
                let series = rows.intervals.entry(org).or_default();
                series.push(delta);
                if series.capacity() > series.len().saturating_mul(4) {
                    return Err(invalid());
                }
                let (key, receipt) = delta.receipt.as_ref().ok_or_else(invalid)?;
                pay_lookup(count, key, ctx)?;
                if rows.receipts.insert(key, receipt).is_some() {
                    return Err(invalid());
                }
                continue;
            }
            let OrganizationEffect::Deposit(delta) = &effect.delta else {
                return Err(PagedActionError::Invalid(
                    "unprojected Tick organization candidate",
                ));
            };
            let (key, receipt) = &delta.receipt;
            let org = delta.deposit.organization_id.as_str();
            for id in [key.as_str(), org, delta.asset_key.as_str()] {
                pay_lookup(count, id, ctx)?;
            }
            pay_lookup(count, &delta.asset_key, ctx)?;
            if rows.assets.insert(&delta.asset_key, &delta.asset).is_some()
                || rows.receipts.insert(key.as_str(), receipt).is_some()
                || rows
                    .deposits
                    .insert(
                        delta.asset_key.as_str(),
                        std::borrow::Cow::Borrowed(&delta.deposit),
                    )
                    .is_some()
            {
                return Err(invalid());
            }
            rows.manifests.insert(org, delta.as_ref());
        }
        recipes
            .settlements
            .project(&mut rows.recovery, &mut fee, maximum, ctx)?;
        // Source prescan and canonical hash each merge ordered maps. A
        // comparison consumes a retained or staged key in either pass.
        if !rows.is_empty() {
            if !rows.recovery.orders.is_empty() {
                let world = &self.base.state;
                for count in [
                    world.pending_recipe_jobs.len(),
                    world.settled_recipe_job_ids.len(),
                    world.industry_settlement_orders.len(),
                    world.factory_production_failure_dispositions.len(),
                    self.entries.len(),
                ] {
                    ctx.charge_work(
                        (count as u64).saturating_mul(256),
                        (count as u64).saturating_mul(2048),
                    )?;
                }
            }
            case_projection::pay_recovery(&rows, base, ctx)?;
            case_projection::pay_histories(&rows, base, ctx)?;
            let continuity = &base.organization_continuity;
            for key in base
                .requests
                .keys()
                .chain(base.organization_estate.keys())
                .chain(continuity.assets.keys())
                .chain(continuity.cases.keys())
                .chain(continuity.consumed_effects.keys())
                .chain(base.governance_effects.keys())
                .chain(continuity.registrations.keys())
                .chain(continuity.availability.keys())
                .map(String::as_str)
                .chain(rows.receipts.keys().copied())
                .chain(rows.assets.keys().copied())
                .chain(rows.cases.keys().copied())
                .chain(rows.consumed.keys().copied())
                .chain(rows.governance.keys().copied())
                .chain(rows.deposits.keys().copied())
                .chain(rows.manifests.keys().copied())
                .chain(rows.intervals.keys().copied())
                .chain(rows.enabled.keys().copied())
                .chain(rows.contracts.keys().copied())
                .chain(rows.members.keys().copied())
                .chain(
                    rows.recovery
                        .emergency
                        .unwrap_or(&base.emergency_supply)
                        .restricted_power
                        .keys()
                        .map(String::as_str),
                )
                .chain(power.keys().map(String::as_str))
            {
                ctx.charge_work(16, 16 * key.len() as u64)?;
            }
        }
        if !rows.recovery.claims.is_empty() {
            for key in self
                .base
                .state
                .agent_location_authorities
                .keys()
                .chain(self.base.state.factory_site_authorities.keys())
            {
                ctx.charge_work(16, 16 * key.len() as u64)?;
            }
        }
        Ok(fee.retain(rows))
    }

    pub(super) fn views<'r>(
        &'r self,
        actors: Option<&'r AgentRows<'_>>,
        loans: &'r [OrganizationInputLoan<'r>],
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationViews<'r>> {
        self.views_with_tail(actors, loans, None, 0, maximum, ctx)
    }

    pub(super) fn views_with_tail<'r>(
        &'r self,
        actors: Option<&'r AgentRows<'_>>,
        loans: &'r [OrganizationInputLoan<'r>],
        prior: Option<&PriorObservations<'r>>,
        activity_tail: usize,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationViews<'r>> {
        self.qualify(ctx)?;
        let mut counts = [
            0,
            activity_tail
                .checked_add(prior.map_or(0, |p| p.stage_count))
                .ok_or_else(invalid)?,
            0,
            0,
        ];
        if let Some(actors) = actors {
            actors.visit_organization_actors(ctx, |_, _| {
                counts[1] = counts[1].checked_add(1).ok_or_else(invalid)?;
                Ok(())
            })?;
        }
        let mut previous_position = 0;
        for loan in loans {
            ctx.charge_work(1, 0)?;
            if loan.position < previous_position
                || loan.position > self.entries.len()
                || !loan.evidence.uses_budget(ctx.memory_budget())
            {
                return Err(invalid());
            }
            previous_position = loan.position;
            direct_deposit::count_evidence(&loan.evidence, &mut counts)?;
        }
        for entry in &self.entries {
            ctx.charge_work(1, 0)?;
            match entry {
                Entry::Effect(effect, _) => {
                    let slot = usize::from(!matches!(
                        &effect.delta,
                        OrganizationEffect::Availability(_)
                    ));
                    if matches!(&effect.delta,OrganizationEffect::Recovery(row) if row.order.is_some())
                    {
                        counts[1] = counts[1].checked_add(1).ok_or_else(invalid)?;
                    }
                    counts[slot] = counts[slot].checked_add(1).ok_or_else(invalid)?;
                    counts[3] = counts[3]
                        .checked_add(usize::from(effect.delta.receipt().is_some()))
                        .ok_or_else(invalid)?;
                }
                Entry::Evidence(evidence) => direct_deposit::count_evidence(evidence, &mut counts)?,
            }
        }
        let charged = [
            bytes::<&SupplyRecovery>(self.entries.len())?,
            bytes::<&OrganizationAvailabilityDelta>(counts[0])?,
            bytes::<OrganizationActivityStage<'_>>(counts[1])?,
            bytes::<(&str, &GovernanceProposalState)>(counts[2])?,
            bytes::<(&str, &WorldRuleReceiptV1)>(counts[3])?,
        ]
        .into_iter()
        .try_fold(0usize, |sum, bytes| {
            sum.checked_add(bytes).ok_or_else(invalid)
        })?;
        ctx.charge_work(
            self.entries.len().saturating_add(loans.len()) as u64 + 1,
            charged as u64,
        )?;
        let fee = reserve(charged, maximum, ctx)?;
        let mut views = OrganizationViews {
            recovery: Vec::with_capacity(self.entries.len()),
            availability: Vec::with_capacity(counts[0]),
            activity: Vec::with_capacity(counts[1]),
            governance: Vec::with_capacity(counts[2]),
            receipts: Vec::with_capacity(counts[3]),
            _fee: fee,
        };
        if [
            views.availability.capacity(),
            views.activity.capacity(),
            views.governance.capacity(),
            views.receipts.capacity(),
        ] != counts
            || views.recovery.capacity() != self.entries.len()
        {
            return Err(invalid());
        }
        let mut observations = prior
            .into_iter()
            .flat_map(PriorObservations::positioned)
            .peekable();
        let mut loans = loans.iter().peekable();
        for position in 0..=self.entries.len() {
            ctx.charge_work(1, 0)?;
            while observations.peek().is_some_and(|(at, _)| *at == position) {
                let (_, row) = observations.next().ok_or_else(invalid)?;
                ctx.charge_work(1, 0)?;
                views.append_contract_observations(row.change().stages(), ctx)?;
            }
            while loans.peek().is_some_and(|loan| loan.position == position) {
                ctx.charge_work(1, 0)?;
                views.push_evidence(
                    &loans
                        .next()
                        .expect("available earlier organization loan")
                        .evidence,
                );
            }
            match self.entries.get(position) {
                Some(Entry::Evidence(evidence)) => {
                    if !evidence.uses_budget(ctx.memory_budget()) {
                        return Err(invalid());
                    }
                    views.push_evidence(evidence);
                }
                Some(Entry::Effect(effect, _)) => {
                    if !effect.fee.uses_budget(ctx.memory_budget()) {
                        return Err(invalid());
                    }
                    views.receipts.extend(effect.delta.receipt());
                    match &effect.delta {
                        OrganizationEffect::Recovery(row) => {
                            views.recovery.push(row);
                            if let Some(o) = &row.order {
                                views
                                    .activity
                                    .push(OrganizationActivityStage::IndustrialOrder {
                                        key: &o.key,
                                        row: &o.row,
                                    });
                            }
                            if let Some((key, row)) = effect.delta.receipt() {
                                views
                                    .activity
                                    .push(OrganizationActivityStage::RuleReceipt { key, row });
                            }
                        }
                        OrganizationEffect::Registration(row) => views
                            .activity
                            .push(OrganizationActivityStage::Registration(row)),
                        OrganizationEffect::Availability(row) => views.availability.push(row),
                        OrganizationEffect::Close(row) => {
                            views.activity.push(OrganizationActivityStage::Close(row))
                        }
                        OrganizationEffect::Case(row) => {
                            views.activity.push(OrganizationActivityStage::Case(row))
                        }
                        OrganizationEffect::Deposit(row) => views.activity.push(row.stage()),
                    }
                }
                None => break,
            }
        }
        if let Some(actors) = actors {
            actors.visit_organization_actors(ctx, |key, row| {
                views.activity.push(OrganizationActivityStage::Actor {
                    key,
                    row: Some(row),
                });
                Ok(())
            })?;
        }
        if observations.next().is_some() {
            return Err(invalid());
        }
        Ok(views)
    }

    pub(in super::super) fn war_risk_frozen<C: FnMut() -> bool>(
        &self,
        alliances: [&str; 2],
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        let views = self.views(None, &[], maximum, ctx)?;
        let read = OrganizationAvailabilityRead::from_world(&self.base.state)
            .with_staged(&views.availability)
            .with_staged_activity(&views.activity)
            .with_staged_recovery(&views.recovery);
        for id in alliances {
            if ctx.paid_organization_risk_frozen(read, id)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(in super::super) fn prepare(
        &self,
        event: &DomainEvent,
        now: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationPreparation> {
        self.prepare_with_sources(event, now, None, &[], maximum, ctx)
    }

    pub(in super::super) fn prepare_with_actor_rows(
        &self,
        event: &DomainEvent,
        now: u64,
        actors: Option<&AgentRows<'_>>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationPreparation> {
        self.prepare_with_sources(event, now, actors, &[], maximum, ctx)
    }

    pub(in super::super) fn prepare_with_sources(
        &self,
        event: &DomainEvent,
        now: u64,
        actors: Option<&AgentRows<'_>>,
        loans: &[OrganizationInputLoan<'_>],
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationPreparation> {
        self.prepare_with_material_sources(
            event,
            now,
            OrganizationPrepareSources {
                actors,
                loans,
                material_edits: None,
            },
            maximum,
            ctx,
        )
    }

    pub(super) fn prepare_with_material_sources(
        &self,
        event: &DomainEvent,
        now: u64,
        sources: OrganizationPrepareSources<'_, '_, '_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationPreparation> {
        let OrganizationPrepareSources {
            actors,
            loans,
            material_edits,
        } = sources;
        ctx.contribute(|ctx| {
            self.qualify(ctx)?;
            let DomainEvent::WorldRuleCommitted {
                command: WorldRuleCommandV1::OrganizationContinuity { command },
                ..
            } = event
            else {
                return Err(invalid());
            };
            let views = self.views(actors, loans, maximum, ctx)?;
            let read = OrganizationAvailabilityRead::from_world(&self.base.state)
                .with_staged(&views.availability)
                .with_staged_activity(&views.activity)
                .with_staged_recovery(&views.recovery)
                .with_staged_governance(&views.governance);
            let read = material_edits.map_or(read, |edits| read.with_latest_material_edits(edits));
            if let Some(rejection) = self.check_authority(event, read, &views.receipts, ctx)? {
                return Ok(OrganizationPreparation::Rejected(rejection));
            }
            let mut fee = reserve(0, maximum, ctx)?;
            let delta = match command {
                Command::Enable { .. } | Command::RegisterActivityContract { .. } => ctx
                    .prepare_organization_registration(read, event, now, maximum)
                    .and_then(|change| {
                        change
                            .map(|value| {
                                value
                                    .transfer_into(&mut fee)
                                    .map(OrganizationEffect::Registration)
                            })
                            .transpose()
                            .map_err(OrganizationAvailabilityError::Control)
                    }),
                Command::RecordAvailability { .. }
                | Command::FinalizeAvailabilityUnknown { .. } => ctx
                    .prepare_organization_availability(read, event, now, maximum)
                    .and_then(|change| {
                        change
                            .map(|value| {
                                value
                                    .transfer_into(&mut fee)
                                    .map(OrganizationEffect::Availability)
                            })
                            .transpose()
                            .map_err(OrganizationAvailabilityError::Control)
                    }),
                Command::CloseActivityTick { .. } => ctx
                    .prepare_organization_activity_close(read, event, now, maximum)
                    .and_then(|change| {
                        change
                            .map(|value| {
                                value.transfer_into(&mut fee).map(OrganizationEffect::Close)
                            })
                            .transpose()
                            .map_err(OrganizationAvailabilityError::Control)
                    }),
                Command::OpenDormancyCase { .. }
                | Command::OpenVoluntaryCase { .. }
                | Command::AdvancePhase { .. }
                | Command::PublishNotice { .. }
                | Command::SubmitSuccessor { .. }
                | Command::CommitHandoff { .. }
                | Command::SubmitRemedy { .. }
                | Command::ResolveRemedy { .. }
                | Command::AdvanceDisposition { .. }
                | Command::SettleEstateAsset { .. } => ctx
                    .prepare_organization_case(read, event, now, maximum)
                    .and_then(|change| {
                        change
                            .map(|value| {
                                value.transfer_into(&mut fee).map(OrganizationEffect::Case)
                            })
                            .transpose()
                            .map_err(OrganizationAvailabilityError::Control)
                    }),
            };
            match delta {
                Ok(Some(delta)) => {
                    let target = if material_edits.is_none() {
                        MailboxTarget::read(
                            event,
                            &self.base.state,
                            &views.activity,
                            actors,
                            maximum,
                            ctx,
                        )?
                    } else {
                        None
                    };
                    let body = ctx.clone_tick_domain_event_graph(event, maximum)?;
                    let storage = reserve(size_of::<PreparedOrganization>(), maximum, ctx)?;
                    Ok(OrganizationPreparation::Changed(Box::new(
                        PreparedOrganization {
                            delta,
                            body: Some(body),
                            target,
                            fee,
                            source: self.identity.clone(),
                            prefix: self.entries.len(),
                            _storage: storage,
                        },
                    )))
                }
                Ok(None) => Ok(OrganizationPreparation::Replay),
                Err(OrganizationAvailabilityError::Rejected(error)) => {
                    Ok(OrganizationPreparation::Rejected(error))
                }
                Err(OrganizationAvailabilityError::Control(error)) => Err(error.into()),
            }
        })
    }

    /// Called by the owner after event admission. The accepted state effect is
    /// pushed only after all checks and backing growth succeed.
    pub(in super::super) fn accept(
        &mut self,
        mut prepared: PreparedOrganization,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<()> {
        let entry = ctx.contribute(|ctx| {
            self.qualify(ctx)?;
            if !Arc::ptr_eq(&prepared.source, &self.identity)
                || prepared.prefix != self.entries.len()
                || !prepared.fee.uses_budget(ctx.memory_budget())
            {
                return Err(invalid());
            }
            let mut structural = prepared.delta.install_backing(
                &self.base.state,
                &self.entries,
                false,
                maximum,
                ctx,
            )?;
            let mut strings = prepared.delta.install_strings(maximum, ctx)?;
            let body = prepared.body.take().expect("prepared organization event");
            let mut mailbox = Publication::prepare(
                body,
                prepared.target.take(),
                self.entries.len(),
                maximum,
                ctx,
            )?;
            let storage = reserve(size_of::<InstallEffect>(), maximum, ctx)?;
            self.reserve_next(maximum, ctx)?;
            prepared
                .fee
                .merge(&mut structural)
                .expect("prepared tree fee");
            prepared
                .fee
                .merge(&mut strings._fee)
                .expect("prepared install keys fee");
            if let Some(mut graph) = mailbox.event_fees.pop() {
                prepared
                    .fee
                    .merge(&mut graph)
                    .expect("prepared mailbox event fee");
            }
            prepared
                .fee
                .merge(&mut mailbox._event_backing)
                .expect("prepared mailbox slots fee");
            prepared
                .fee
                .merge(&mut mailbox._fee_backing)
                .expect("prepared mailbox ledger fee");
            Ok::<_, PagedActionError>(Entry::Effect(
                Box::new(InstallEffect {
                    delta: prepared.delta,
                    strings,
                    mailbox,
                    shared_custody: false,
                    fee: prepared.fee,
                }),
                storage,
            ))
        })?;
        // The context has completed its final cancellation check. Backing is
        // already present, so this move cannot expose a partial prefix.
        self.entries.push(entry);
        Ok(())
    }

    /// Borrowed evidence ends before the candidate crosses the root gate.
    pub(in super::super) fn seal(
        self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationInstall> {
        ctx.contribute(|ctx| {
            self.qualify(ctx)?;
            let mut count = 0usize;
            for row in &self.entries {
                ctx.charge_work(1, 0)?;
                count = count
                    .checked_add(usize::from(matches!(row, Entry::Effect(..))))
                    .ok_or_else(invalid)?;
            }
            let backing_size = bytes::<InstallEffect>(count)?;
            ctx.charge_work(count as u64, backing_size as u64)?;
            let backing = reserve(backing_size, maximum, ctx)?;
            let mut writes = Vec::with_capacity(count);
            if writes.capacity() != count {
                return Err(invalid());
            }
            for row in self.entries {
                if let Entry::Effect(effect, _storage) = row {
                    writes.push(*effect);
                }
            }
            Ok(OrganizationInstall {
                base: std::ptr::from_ref(&self.base.state) as usize,
                time: self.base.state.time,
                fence: self.fence,
                writes,
                pool: self.pool,
                _backing: backing,
            })
        })
    }

    pub(in super::super) fn actor_active_pioneer_claim<'r, C: FnMut() -> bool>(
        &'r self,
        actor: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<
        Option<(
            &'r str,
            &'r oasis7_agent_api::world_action::OrdinaryStarterClaimV1,
        )>,
    > {
        let base_claims = self
            .base
            .state
            .world_rules
            .as_ref()
            .map(|r| &r.ordinary_starter.claims);
        let base_len = base_claims.map_or(0, std::collections::BTreeMap::len);
        let mut staged_len = 0usize;
        if !self.entries.is_empty() {
            for entry in &self.entries {
                ctx.charge_work(1, 0)?;
                if let Entry::Effect(effect, _) = entry
                    && let OrganizationEffect::Recovery(row) = &effect.delta
                    && row.starter.is_some()
                {
                    staged_len = staged_len.checked_add(1).ok_or_else(invalid)?;
                }
            }
        }
        let total = base_len.checked_add(staged_len).ok_or_else(invalid)?;
        if total == 0 {
            return Ok(None);
        }
        let btree_bytes = oasis7_proto::memory_budget::requested_btree_bytes::<
            &str,
            &oasis7_agent_api::world_action::OrdinaryStarterClaimV1,
        >(total)
        .ok_or_else(invalid)?;
        let _scratch = ctx
            .memory_budget()
            .reserve(btree_bytes, MemoryClass::Ordinary)?;
        let mut merged = std::collections::BTreeMap::new();
        if let Some(claims) = base_claims {
            for (k, v) in claims {
                ctx.charge_work(1, k.len() as u64)?;
                merged.insert(k.as_str(), v);
            }
        }
        if staged_len > 0 {
            for entry in &self.entries {
                if let Entry::Effect(effect, _) = entry
                    && let OrganizationEffect::Recovery(row) = &effect.delta
                    && let Some(grant) = row.starter.as_deref()
                {
                    ctx.charge_work(1, grant.owner.len() as u64)?;
                    merged.insert(grant.owner.as_str(), &grant.claim);
                }
            }
        }
        for (&owner_key, &claim) in &merged {
            ctx.charge_work(1, (actor.len() + claim.agent_id.len()) as u64)?;
            if claim.reclaimed_at.is_none()
                && claim.lease_until_tick.is_some()
                && claim.agent_id == actor
            {
                return Ok(Some((owner_key, claim)));
            }
        }
        Ok(None)
    }

    pub(in super::super) fn actor_has_unbuilt_pioneer_lease<C: FnMut() -> bool>(
        &self,
        actor: &str,
        factories: &super::super::factories::FactoryRows<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        let Some((_, claim)) = self.actor_active_pioneer_claim(actor, ctx)? else {
            return Ok(false);
        };
        Ok(factories.read(&claim.factory_id, ctx)?.is_none()
            && !factories.service_retired(&claim.factory_id, ctx)?)
    }

    pub(in super::super) fn staged_site_authority<'r, C: FnMut() -> bool>(
        &'r self,
        site_id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&'r crate::FactorySiteAuthorityV1>> {
        if self.entries.is_empty() {
            return Ok(None);
        }
        for entry in self.entries.iter().rev() {
            ctx.charge_work(1, site_id.len() as u64)?;
            if let Entry::Effect(effect, _) = entry
                && let OrganizationEffect::Recovery(row) = &effect.delta
                && let Some(grant) = row.starter.as_deref()
                && grant.site.0 == site_id
            {
                return Ok(Some(&grant.site.1));
            }
        }
        Ok(None)
    }

    pub(in super::super) fn staged_location_authority<'r, C: FnMut() -> bool>(
        &'r self,
        builder: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&'r crate::AgentLocationAuthorityV1>> {
        if self.entries.is_empty() {
            return Ok(None);
        }
        for entry in self.entries.iter().rev() {
            ctx.charge_work(1, builder.len() as u64)?;
            if let Entry::Effect(effect, _) = entry
                && let OrganizationEffect::Recovery(row) = &effect.delta
                && let Some(grant) = row.starter.as_deref()
                && grant.location.0 == builder
            {
                return Ok(Some(&grant.location.1));
            }
        }
        Ok(None)
    }
}
