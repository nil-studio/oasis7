//! Read and staged-overlay lookup helpers for organization availability preparation.
use super::*;

impl<'a> OrganizationAvailabilityRead<'a> {
    pub(in super::super) fn latest_alliance(
        self,
        organization_id: &str,
        meter: &mut Meter<'_>,
    ) -> availability_work::Result<Option<&'a crate::AllianceState>> {
        let edits = self.settlement_alliances;
        let mut current = None;
        if !edits.is_empty() {
            meter.scan(edits.len())?;
            let mut previous = None;
            for &(key, row) in edits {
                meter.charge(2, key.len().saturating_mul(2))?;
                if previous.is_some_and(|prior: &str| prior >= key) {
                    return Err(allocation_limit().into());
                }
                previous = Some(key);
                if key == organization_id {
                    current = Some(row);
                }
            }
        }
        let alliance = match current {
            Some(row) => row,
            None => {
                meter.lookup(self.world.alliances.len(), organization_id.len())?;
                self.world.alliances.get(organization_id)
            }
        };
        Ok(alliance)
    }

    pub fn with_blocked_agents(mut self, current: &'a [String]) -> Self {
        self.blocked = current;
        self
    }
    pub fn from_world(world: impl Into<OrganizationWorldView<'a>>) -> Self {
        let view = world.into();
        Self::from_rules(view, view.world_rules)
    }

    pub fn from_rules(
        world: impl Into<OrganizationWorldView<'a>>,
        rules: Option<&'a WorldRulesStateV1>,
    ) -> Self {
        let world = world.into();
        Self {
            world,
            rules,
            staged: &[],
            registrations: &[],
            activity: &[],
            recovery: None,
            proposals: &[],
            blocked: &world.gameplay_policy.blocked_agents,
            material_edits: None,
            settlement_alliances: &[],
        }
    }

    #[doc(hidden)]
    pub fn host_world<W: 'static>(self) -> Option<&'a W> {
        self.world.host_world?.downcast_ref::<W>()
    }

    /// Borrow strictly sorted edits for settlement counterparty checks.
    /// A removed alliance must not fall back to its retained membership.
    // dark: #8600
    pub fn with_settlement_alliances(
        mut self,
        edits: &'a [(&'a str, Option<&'a crate::AllianceState>)],
    ) -> Self {
        self.settlement_alliances = edits;
        self
    }

    /// Read earlier availability changes in application order without
    /// requiring an installed copy of the rules or of the continuity state.
    pub fn with_staged(mut self, staged: &'a [&'a OrganizationAvailabilityDelta]) -> Self {
        self.staged = staged;
        self
    }

    /// Include registration results accepted by the same candidate.
    pub fn with_staged_registrations(
        mut self,
        registrations: &'a [&'a OrganizationRegistrationDelta],
    ) -> Self {
        self.registrations = registrations;
        self
    }

    /// Borrow accepted organization and economic changes in application order.
    /// Rows supplied by `with_staged_registrations` precede this sequence.
    // dark: #8600
    pub fn with_staged_activity(mut self, activity: &'a [OrganizationActivityStage<'a>]) -> Self {
        self.activity = activity;
        self
    }

    /// Borrow accepted supply/starter recovery grants in application order.
    pub fn with_staged_recovery<L: crate::world_rules::StagedStarterRecoveryList>(
        mut self,
        recovery: &'a L,
    ) -> Self {
        self.recovery = Some(recovery);
        self
    }

    pub(in super::super) fn staged_registrations(
        self,
        meter: &mut Meter<'_>,
    ) -> Result<
        impl DoubleEndedIterator<Item = &'a OrganizationRegistrationDelta> + use<'a>,
        ControlPageError,
    > {
        if !self.activity.is_empty() {
            meter.scan(self.activity.len())?;
        }
        Ok(self
            .registrations
            .iter()
            .copied()
            .chain(self.activity.iter().filter_map(|stage| match stage {
                OrganizationActivityStage::Registration(delta) => Some(*delta),
                _ => None,
            })))
    }

    pub(in super::super) fn staged_availability(self) -> &'a [&'a OrganizationAvailabilityDelta] {
        self.staged
    }

    pub(in super::super) fn registration_prefix(self) -> &'a [&'a OrganizationRegistrationDelta] {
        self.registrations
    }

    /// Read the common Tick bank's actual accepted edits. A removal is
    /// authoritative zero for arithmetic; absent edits leave ordered facts
    /// and retained raw balances available to the existing reducer.
    // dark: #8600
    pub fn with_latest_material_edits(mut self, edits: &'a TickMaterialLedgerEdits) -> Self {
        self.material_edits = Some(edits);
        self
    }

    #[doc(hidden)]
    pub fn raw_material_balance(
        self,
        ledger: &MaterialLedgerId,
        owner: &str,
        material: &str,
        hot_ledgers: Option<&BTreeMap<MaterialLedgerId, BTreeMap<String, i64>>>,
        meter: &mut Meter<'_>,
    ) -> availability_work::Result<i64> {
        if let Some(rows) = self.material_edits {
            meter.lookup(
                rows.len(),
                size_of::<MaterialLedgerId>().saturating_add(owner.len()),
            )?;
            if let Some(row) = rows.get(ledger) {
                meter.lookup(row.len(), material.len())?;
                if let Some(edit) = row.get(material) {
                    return Ok(edit.value().unwrap_or_default());
                }
            }
        }
        if let Some((_, value)) = cases::staged_amount(self, ledger, owner, material, meter)? {
            return Ok(value);
        }
        let mut values = None;
        if let Some(rows) = hot_ledgers {
            meter.lookup(rows.len(), owner.len())?;
            values = rows.get(ledger);
        }
        if values.is_none() {
            let retained = &self.world.material_ledgers;
            meter.lookup(retained.len(), owner.len())?;
            values = retained.get(ledger);
        }
        if let Some(values) = values {
            meter.lookup(values.len(), material.len())?;
            Ok(values.get(material).copied().unwrap_or_default())
        } else {
            Ok(0)
        }
    }

    /// Borrow earlier authoritative governance rows in application order.
    pub fn with_staged_governance(
        mut self,
        rows: &'a [(&'a str, &'a crate::GovernanceProposalState)],
    ) -> Self {
        self.proposals = rows;
        self
    }

    pub(in super::super) fn governance_proposal(
        self,
        key: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<&'a crate::GovernanceProposalState>, ControlPageError> {
        for &(candidate, proposal) in self.proposals.iter().rev() {
            meter.charge(1, key.len())?;
            if candidate == key {
                return Ok(Some(proposal));
            }
        }
        meter.lookup(self.world.governance_proposals.len(), key.len())?;
        Ok(self.world.governance_proposals.get(key))
    }

    pub(in super::super) fn registration(
        self,
        organization_id: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<&'a OrganizationRegistrationV1>, ControlPageError> {
        self.registration_with_base(
            self.rules.map(|rules| &rules.organization_continuity),
            organization_id,
            meter,
        )
    }

    pub(in super::super) fn registration_with_base(
        self,
        continuity: Option<&'a OrganizationContinuityStateV1>,
        organization_id: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<&'a OrganizationRegistrationV1>, ControlPageError> {
        for delta in self.staged_registrations(meter)?.rev() {
            meter.charge(1, organization_id.len())?;
            if let OrganizationRegistrationChange::Enable { registration, .. } = &delta.change
                && delta.organization_id == organization_id
            {
                return Ok(Some(registration));
            }
        }
        let Some(continuity) = continuity else {
            return Ok(None);
        };
        let registrations = &continuity.registrations;
        meter.lookup(registrations.len(), organization_id.len())?;
        Ok(registrations.get(organization_id))
    }

    fn staged_receipts(
        self,
    ) -> impl DoubleEndedIterator<Item = (&'a str, &'a WorldRuleReceiptV1)> + use<'a> {
        self.staged
            .iter()
            .filter_map(|delta| delta.receipt.as_ref().map(|(key, row)| (key.as_str(), row)))
            .chain(
                self.registrations
                    .iter()
                    .map(|delta| (delta.receipt.0.as_str(), &delta.receipt.1)),
            )
            .chain(self.activity.iter().filter_map(|stage| match stage {
                OrganizationActivityStage::Registration(delta) => {
                    Some((delta.receipt.0.as_str(), &delta.receipt.1))
                }
                OrganizationActivityStage::Case(delta) => {
                    Some((delta.receipt.0.as_str(), &delta.receipt.1))
                }
                OrganizationActivityStage::RuleReceipt { key, row } => Some((*key, *row)),
                OrganizationActivityStage::Deposit(row) => {
                    Some((row.receipt.0.as_str(), &row.receipt.1))
                }
                _ => None,
            }))
    }

    fn latest_staged_receipt(
        self,
        key: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<(usize, &'a WorldRuleReceiptV1)>, ControlPageError> {
        meter.scan(
            self.staged
                .len()
                .saturating_add(self.registrations.len())
                .saturating_add(self.activity.len()),
        )?;
        let mut latest = None;
        for (position, (candidate, row)) in self.staged_receipts().enumerate() {
            meter.charge(1, key.len())?;
            if candidate == key {
                latest = Some((position, row));
            }
        }
        Ok(latest)
    }

    pub(super) fn receipt(
        self,
        key: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<&'a WorldRuleReceiptV1>, ControlPageError> {
        if let Some((_, row)) = self.latest_staged_receipt(key, meter)? {
            return Ok(Some(row));
        }
        let Some(rules) = self.rules else {
            return Ok(None);
        };
        meter.lookup(rules.requests.len(), key.len())?;
        Ok(rules.requests.get(key))
    }

    pub(in super::super) fn for_each_receipt(
        self,
        rules: Option<&'a WorldRulesStateV1>,
        meter: &mut Meter<'_>,
        mut visit: impl FnMut(
            &'a str,
            &'a WorldRuleReceiptV1,
            &mut Meter<'_>,
        ) -> availability_work::Result<bool>,
    ) -> availability_work::Result<()> {
        if let Some(rules) = rules {
            meter.scan(rules.requests.len())?;
            for (key, row) in &rules.requests {
                let current = self
                    .latest_staged_receipt(key, meter)?
                    .map_or(row, |(_, value)| value);
                if visit(key, current, meter)? {
                    return Ok(());
                }
            }
        }
        meter.scan(
            self.staged
                .len()
                .saturating_add(self.registrations.len())
                .saturating_add(self.activity.len()),
        )?;
        for (index, (key, row)) in self.staged_receipts().enumerate() {
            meter.charge(1, key.len())?;
            if let Some(rules) = rules {
                meter.lookup(rules.requests.len(), key.len())?;
                if rules.requests.contains_key(key) {
                    continue;
                }
            }
            if self
                .latest_staged_receipt(key, meter)?
                .is_some_and(|(latest, _)| index == latest)
                && visit(key, row, meter)?
            {
                break;
            }
        }
        Ok(())
    }

    pub(in super::super) fn last_accounted(
        self,
        organization_id: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<u64>, ControlPageError> {
        for delta in self.staged.iter().rev() {
            meter.charge(1, organization_id.len())?;
            if delta.organization_id == organization_id {
                return Ok(Some(delta.change.last_accounted_world_tick));
            }
        }
        Ok(None)
    }

    pub(in super::super) fn last_interval(
        self,
        continuity: Option<&'a OrganizationContinuityStateV1>,
        organization_id: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<LastAvailability<'a>>, ControlPageError> {
        let mut extension = None;
        for delta in self.staged.iter().rev() {
            meter.charge(1, organization_id.len())?;
            if delta.organization_id != organization_id {
                continue;
            }
            match &delta.change.interval {
                OrganizationAvailabilityIntervalChange::Append(row) => {
                    return Ok(Some(LastAvailability::new(row, extension)));
                }
                OrganizationAvailabilityIntervalChange::ExtendLast { through_world_tick } => {
                    extension.get_or_insert(*through_world_tick);
                }
            }
        }
        let Some(continuity) = continuity else {
            return Ok(None);
        };
        meter.lookup(continuity.availability.len(), organization_id.len())?;
        Ok(continuity
            .availability
            .get(organization_id)
            .and_then(|rows| rows.last())
            .map(|row| LastAvailability::new(row, extension)))
    }
}

impl OrganizationAvailabilityRead<'_> {
    #[doc(hidden)]
    pub fn copy_order_ledger(
        self,
        ledger: &MaterialLedgerId,
        target_ledgers: &mut BTreeMap<MaterialLedgerId, BTreeMap<String, i64>>,
        meter: &mut Meter<'_>,
        scratch: &mut registration::Funding,
    ) -> availability_work::Result<()> {
        let bytes = measure_json_with_work_v1(ledger, meter.work)?;
        meter.lookup(self.world.material_ledgers.len(), bytes)?;
        if let Some(row) = self.world.material_ledgers.get(ledger) {
            let n = measure_json_with_work_v1(row, meter.work)?;
            let nodes =
                oasis7_proto::memory_budget::requested_btree_bytes::<String, i64>(row.len())
                    .ok_or_else(allocation_limit)?;
            scratch.add(meter, checked_sum(&[n, bytes, nodes])?)?;
            target_ledgers.insert(ledger.clone(), row.clone());
        }
        if let Some(edits) = self.material_edits {
            meter.lookup(edits.len(), bytes)?;
            if let Some(row) = edits.get(ledger) {
                let nodes =
                    oasis7_proto::memory_budget::requested_btree_bytes::<String, i64>(row.len())
                        .ok_or_else(allocation_limit)?;
                scratch.add(meter, checked_sum(&[bytes, nodes])?)?;
                let target = target_ledgers.entry(ledger.clone()).or_default();
                for (k, v) in row {
                    meter.lookup(target.len(), k.len())?;
                    if let Some(amount) = v.value() {
                        scratch.add(meter, k.len())?;
                        target.insert(k.clone(), amount);
                    } else {
                        target.remove(k);
                    }
                }
            }
        }
        Ok(())
    }
}
