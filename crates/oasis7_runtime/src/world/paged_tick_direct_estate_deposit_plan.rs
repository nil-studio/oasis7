//! Pure first-pass world-rule deposit planning across organization views, factories, and order ledgers.
use super::*;

impl<'frame, R, W, C> TickFrame<'frame, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    #[allow(clippy::too_many_arguments)]
    pub(super) fn plan_current_rule(
        &self,
        envelope: &crate::ActionEnvelope,
        loans: &[OrganizationInputLoan<'_>],
        maximum: usize,
        state_digest: Option<&str>,
        request_digest: &std::cell::Cell<bool>,
        delivery_probe: Option<&std::cell::Cell<bool>>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<DepositActionPlan<Update>>> {
        let now = self.clock.time();
        use oasis7_agent_api::world_action::IndustrialWorkCommandV1 as Industrial;
        let Action::WorldRule {
            command, actor_id, ..
        } = &envelope.action
        else {
            return Ok(None);
        };
        use WorldRuleCommandV1 as R;
        let order = match command {
            R::AdvanceAgentOrder { order_id }
            | R::CancelAgentOrder { order_id }
            | R::DisposeAgentOrder { order_id }
            | R::DeliverAgentOrder { order_id } => self.organization.order(order_id, ctx)?,
            _ => None,
        };
        let root_factory = match &envelope.action {
            Action::WorldRule {
                command: R::ConfirmAgentOrder { factory_id, .. },
                ..
            } => Some(factory_id.as_str()),
            Action::WorldRule {
                command: WorldRuleCommandV1::RecipeSubstitution { command },
                ..
            } => self.organization.operation_factory(command, ctx)?,
            Action::WorldRule {
                command: WorldRuleCommandV1::IndustrialWork { command },
                ..
            } => match command.as_ref() {
                Industrial::ImportQualifiedLot { facts, .. } => match &facts.source_ledger {
                    crate::MaterialLedgerId::Factory(id) => Some(id.as_str()),
                    _ => None,
                },
                Industrial::ReleaseLot { lot_ref } => {
                    self.organization.lot_factory(&lot_ref.id, ctx)?
                }
                Industrial::StartRoot { root_ref, .. } | Industrial::TerminateRoot { root_ref } => {
                    self.organization.root_factory(&root_ref.id, ctx)?
                }
                Industrial::AcceptRoot { factory_id, .. } => Some(factory_id.as_str()),
            },
            _ => order.map(|o| o.factory_id.as_str()),
        };
        if !super::super::super::organization_deposit_action::supported(command) {
            return Ok(None);
        }
        let supplier = if let WorldRuleCommandV1::OrdinaryStarter { command } = command
            && let oasis7_agent_api::world_action::OrdinaryStarterCommandV1::Claim {
                offer_id, ..
            } = command.as_ref()
            && let Some(rules) = &self.organization.base.state.world_rules
        {
            let offers = &rules.ordinary_starter.offers;
            pay_lookup(offers.len(), offer_id, ctx)?;
            if let Some(offer) = offers.get(offer_id) {
                self.current_supply_power(&offer.supplier_agent_id, ctx)?
            } else {
                None
            }
        } else {
            None
        };
        let electricity = if order_command(command)
            || matches!(
                command,
                WorldRuleCommandV1::OrdinaryStarter { .. }
                    | WorldRuleCommandV1::RecipeSubstitution { .. }
                    | WorldRuleCommandV1::IndustrialWork { .. }
                    | WorldRuleCommandV1::EmergencySupply {
                        command:
                            oasis7_agent_api::world_action::EmergencySupplyCommandV1::Authorize { .. }
                                | oasis7_agent_api::world_action::EmergencySupplyCommandV1::Close { .. }
                    }
            ) {
            self.current_supply_power(actor_id, ctx)?
        } else {
            None
        };
        let factory = if let Some(id) = root_factory {
            self.factories.industrial_factory(id, ctx)?
        } else {
            None
        };

        let edits = self.materials.organization_material_edits(ctx)?;
        let base = &self.organization.base.state;
        let alliances = self.alliances.settlement_rows(base, maximum, ctx)?;
        let remaining = maximum
            .checked_sub(alliances.as_ref().map_or(0, |rows| rows.bytes()))
            .ok_or_else(invalid)?;
        let contract = if let WorldRuleCommandV1::OrganizationContinuity {
            command: Command::RegisterActivityContract { contract_id, .. },
        } = command
        {
            self.contracts.registration_stage(contract_id, ctx)?
        } else {
            None
        };
        let num = self.claims.claim_stage_count();
        let cost = bytes::<(
            &str,
            Option<&oasis7_world_state::gameplay_state::AgentClaimState>,
        )>(num)?;
        let _fee = reserve(cost, remaining, ctx)?;
        let mut claims = Vec::with_capacity(num);
        self.claims.append_claim_stages(&mut claims, ctx)?;
        let prior = self.contracts.prior_observations(remaining - cost, ctx)?;
        let mut views = self.organization.views_with_tail(
            Some(&self.agents),
            loans,
            Some(&prior),
            num.checked_mul(2)
                .and_then(|n| n.checked_add(usize::from(contract.is_some())))
                .ok_or_else(invalid)?,
            remaining
                .checked_sub(cost)
                .and_then(|n| n.checked_sub(prior.fee.bytes()))
                .ok_or_else(invalid)?,
            ctx,
        )?;
        views.append_contract_observations(contract.into_iter(), ctx)?;
        for (key, row) in claims {
            ctx.charge_work(2, 0)?;
            views
                .activity
                .push(OrganizationActivityStage::AgentClaim { key, row });
            if let Some(value) = self.claims.accepted_sequence(key, ctx)? {
                views
                    .activity
                    .push(OrganizationActivityStage::ClaimSequence {
                        key,
                        value: Some(value),
                    });
            }
        }
        let read = OrganizationAvailabilityRead::from_world(base)
            .with_blocked_agents(&self.latest_gameplay_policy(ctx)?.blocked_agents)
            .with_settlement_alliances(alliances.as_ref().map_or(&[], |r| r.settlement_edits()))
            .with_staged(&views.availability)
            .with_staged_activity(&views.activity)
            .with_staged_recovery(&views.recovery)
            .with_staged_governance(&views.governance)
            .with_latest_material_edits(edits);
        let jobs = &self.factories.recipes;
        let coupled = order_command(command)
            || matches!(command,WorldRuleCommandV1::RecipeSubstitution{command} if !matches!(command.as_ref(),oasis7_agent_api::world_action::RecipeSubstitutionCommandV1::PublishAuthority{..}))
            || matches!(command,WorldRuleCommandV1::IndustrialWork{command} if !oasis7_world_state::world_rules::escrow_command(command));
        let mut other_factories = Vec::new();
        let _factory_fee = if coupled && let Some(f) = &factory {
            let payment = reserve(
                2 * std::mem::size_of::<oasis7_world_state::state::TickFactoryFields<'_>>(),
                maximum,
                ctx,
            )?;
            other_factories.reserve_exact(2);
            for ledger in [&f.factory.input_ledger, &f.factory.output_ledger] {
                if let crate::MaterialLedgerId::Factory(id) = ledger
                    && id != f.id
                    && let Some(row) = self.factories.industrial_factory(id, ctx)?
                {
                    other_factories.push(row);
                }
            }
            Some(payment)
        } else {
            None
        };
        let ids = match command {
            WorldRuleCommandV1::IndustrialWork { command } => match command.as_ref() {
                Industrial::StartRoot {
                    logistics_path_ids, ..
                } => logistics_path_ids.as_slice(),
                _ => &[],
            },
            _ => &[],
        };
        let _path_fee = reserve(
            ids.len()
                .checked_mul(std::mem::size_of::<(&str, i64)>())
                .ok_or_else(invalid)?,
            maximum,
            ctx,
        )?;
        let mut paths = Vec::with_capacity(ids.len());
        for id in ids {
            pay_lookup(base.completed_logistics_paths.len(), id, ctx)?;
            if let Some(path) = base.completed_logistics_paths.get(id) {
                paths.push((
                    id.as_str(),
                    jobs.remaining(id, path.remaining_recipe_amount, ctx)?,
                ));
            }
        }
        let count = if coupled { jobs.pending_len() } else { 0 };
        let _pending = reserve(
            count
                .checked_mul(std::mem::size_of::<usize>())
                .ok_or_else(invalid)?,
            maximum,
            ctx,
        )?;
        ctx.charge_work(count as u64, 0)?;
        let pending: Vec<_> = jobs.pending_jobs().take(count).collect();
        let files = if order_command(command) {
            let principal = if let Some(o) = order {
                Some((o.owner_id.as_str(), o.quote.owner_player_id.as_str()))
            } else if matches!(command, R::ConfirmAgentOrder { .. }) {
                ctx.read_organization_actor_files(read, actor_id)?
                    .owner
                    .map(|o| (actor_id.as_str(), o.player_id))
            } else {
                None
            };
            let conflict = if let Some((owner, player)) = principal {
                super::super::super::factory_depreciation::order_identity_conflict(
                    &self.factories,
                    owner,
                    player,
                    ctx,
                )?
            } else {
                false
            };
            let token = &self.starter_claims;
            let funding_owner = order.map_or(actor_id.as_str(), |o| o.owner_id.as_str());
            let starter_row = match token.accepted_raw(funding_owner, ctx)? {
                Some((_, row)) => Some(row),
                None => {
                    pay_lookup(base.starter_oc_claims.len(), funding_owner, ctx)?;
                    base.starter_oc_claims.get(funding_owner)
                }
            };
            let mut funding_account_buf = None;
            if let Some(pk) = starter_row.and_then(|r| r.public_key.as_deref())
                && let Ok(buf) = crate::world::claim_acquisition_admission::CanonicalOwnerAccountBuf::from_public_key(pk)
            {
                funding_account_buf = Some(buf);
            }
            if funding_account_buf.is_none()
                && let Ok(Some(acct)) = base.resolve_agent_owner_account_id(funding_owner)
                && let Ok(buf) = crate::world::claim_acquisition_admission::CanonicalOwnerAccountBuf::from_account_id(&acct)
            {
                funding_account_buf = Some(buf);
            }
            let funding_key = funding_account_buf
                .as_ref()
                .map_or(funding_owner, |b| b.as_str());
            pay_lookup(base.restricted_starter_claim_grants.len(), funding_key, ctx)?;
            Some(oasis7_world_state::world_rules::OrderFiles {
                reputation: self.contracts.reputation_entry(actor_id, ctx)?,
                account: token.account(funding_key, ctx)?,
                supply: token.supply(ctx)?,
                ecosystem: token.treasury(crate::MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL, ctx)?,
                grant: token
                    .accepted_grant(funding_key, ctx)?
                    .or_else(|| base.restricted_starter_claim_grants.get(funding_key)),
                position: self
                    .agents
                    .read(actor_id, ctx)?
                    .map_or(oasis7_agent_api::world_action::GeoPos::new(0, 0, 0), |r| {
                        r.position()
                    }),
                conflict,
            })
        } else {
            None
        };
        let observation = if matches!(
            command,
            R::EmergencySupply {
                command: oasis7_agent_api::world_action::EmergencySupplyCommandV1::Observe { .. }
            }
        ) {
            Some(self.observation_power(&views.recovery, maximum, ctx)?)
        } else {
            None
        };
        let plan = DepositActionRead {
            world: self.organization.base,
            organization: read,
        }
        .prepare_with(
            envelope,
            now,
            DepositActionLimits {
                event_bytes: maximum,
                delta_bytes: maximum,
            },
            ctx,
            |event, maximum, ctx| {
                prepare_delta(
                    read,
                    oasis7_world_state::world_rules::SupplyInputs {
                        order: files,
                        delivery_probe,
                        observation: observation.as_deref(),
                        stage: self.factories.industry_stage(),
                        industry: &self.transit.industry,
                        paths: &paths,
                        other_factories: &other_factories,
                        pending: &pending,
                        supplier,
                        request_digest,
                        state_digest,
                        factory,
                        prior: &views.recovery,
                        electricity,
                        restricted: &self.factories.recipes.power.values,
                    },
                    event,
                    now,
                    maximum,
                    ctx,
                )
            },
        )?;
        Ok(Some(plan))
    }
}
