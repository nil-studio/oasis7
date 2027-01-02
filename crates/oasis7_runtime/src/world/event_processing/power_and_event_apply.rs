use super::*;

impl World {
    pub(super) fn evaluate_redeem_power_action(
        &self,
        node_id: &str,
        target_agent_id: &str,
        redeem_credits: u64,
        nonce: u64,
        signed: Option<(&str, &str)>,
    ) -> DomainEvent {
        let read = oasis7_world_state::world::power_redemption_publication::PowerRead {
            state: oasis7_world_state::AsPublicationWorldView::as_publication_world_view(
                &self.state,
            ),
            balance: self.state.node_asset_balances.get(node_id),
            reserve: &self.state.protocol_power_reserve,
            last_nonce: self.state.node_redeem_nonces.get(node_id),
            electricity: self
                .state
                .agents
                .get(target_agent_id)
                .map(|a| a.state.resources.get(ResourceKind::Electricity)),
        };
        self.decide_power(
            &read,
            node_id,
            target_agent_id,
            redeem_credits,
            nonce,
            signed,
        )
    }
    pub(in crate::world) fn decide_power(
        &self,
        read: &oasis7_world_state::world::power_redemption_publication::PowerRead<'_>,
        node_id: &str,
        target_agent_id: &str,
        redeem_credits: u64,
        nonce: u64,
        signed: Option<(&str, &str)>,
    ) -> DomainEvent {
        if self
            .state
            .reward_signature_governance_policy
            .require_redeem_signature
            && signed.is_none()
        {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "redeem signature is required by governance policy".to_string(),
            );
        }
        if let Some((signer_node_id, signature)) = signed {
            if signer_node_id.trim().is_empty() {
                return self.power_redeem_rejected(
                    node_id,
                    target_agent_id,
                    redeem_credits,
                    nonce,
                    "signer_node_id cannot be empty".to_string(),
                );
            }
            if signature.trim().is_empty() {
                return self.power_redeem_rejected(
                    node_id,
                    target_agent_id,
                    redeem_credits,
                    nonce,
                    "redeem signature cannot be empty".to_string(),
                );
            }
            if self
                .state
                .reward_signature_governance_policy
                .require_redeem_signer_match_node_id
                && signer_node_id != node_id
            {
                return self.power_redeem_rejected(
                    node_id,
                    target_agent_id,
                    redeem_credits,
                    nonce,
                    format!(
                        "redeem signer_node_id must match node_id by governance policy: signer={} node={}",
                        signer_node_id, node_id
                    ),
                );
            }
            if let Err(reason) = self.verify_redeem_power_signature(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                signer_node_id,
                signature,
            ) {
                return self.power_redeem_rejected(
                    node_id,
                    target_agent_id,
                    redeem_credits,
                    nonce,
                    format!("redeem signature verification failed: {reason}"),
                );
            }
        }

        if node_id.trim().is_empty() {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "node_id cannot be empty".to_string(),
            );
        }
        if !self.state.node_identity_bindings.contains_key(node_id) {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!("node identity not bound: {node_id}"),
            );
        }
        if read.electricity.is_none() {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!("target agent not found: {target_agent_id}"),
            );
        }
        if redeem_credits == 0 {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "redeem_credits must be > 0".to_string(),
            );
        }
        if nonce == 0 {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "nonce must be > 0".to_string(),
            );
        }
        if let Some(last_nonce) = read.last_nonce
            && nonce <= *last_nonce
        {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!(
                    "nonce replay detected: nonce={} last_nonce={}",
                    nonce, last_nonce
                ),
            );
        }
        let credits_per_power_unit = self.state.reward_asset_config.credits_per_power_unit;
        if credits_per_power_unit == 0 {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "credits_per_power_unit must be positive".to_string(),
            );
        }
        let granted_power_units_u64 = redeem_credits / credits_per_power_unit;
        if granted_power_units_u64 == 0 {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!(
                    "redeem credits below minimum conversion: credits={} per_unit={}",
                    redeem_credits, credits_per_power_unit
                ),
            );
        }
        if granted_power_units_u64 > i64::MAX as u64 {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "granted power units overflow".to_string(),
            );
        }
        let granted_power_units = granted_power_units_u64 as i64;
        let min_redeem_power_unit = self.state.reward_asset_config.min_redeem_power_unit;
        if min_redeem_power_unit <= 0 {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "min_redeem_power_unit must be positive".to_string(),
            );
        }
        if granted_power_units < min_redeem_power_unit {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!(
                    "granted power below minimum unit: granted={} min={}",
                    granted_power_units, min_redeem_power_unit
                ),
            );
        }
        let max_redeem_power_per_epoch = self.state.reward_asset_config.max_redeem_power_per_epoch;
        if max_redeem_power_per_epoch <= 0 {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "max_redeem_power_per_epoch must be positive".to_string(),
            );
        }
        let next_redeemed = match read
            .reserve
            .redeemed_power_units
            .checked_add(granted_power_units)
        {
            Some(value) => value,
            None => {
                return self.power_redeem_rejected(
                    node_id,
                    target_agent_id,
                    redeem_credits,
                    nonce,
                    "redeemed_power_units overflow".to_string(),
                );
            }
        };
        if next_redeemed > max_redeem_power_per_epoch {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!(
                    "epoch redeem cap exceeded: next={} cap={}",
                    next_redeemed, max_redeem_power_per_epoch
                ),
            );
        }
        let available_credits = read.balance.map_or(0, |row| row.power_credit_balance);
        if available_credits < redeem_credits {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!(
                    "insufficient power credits: balance={} requested={}",
                    available_credits, redeem_credits
                ),
            );
        }
        if read.reserve.available_power_units < granted_power_units {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!(
                    "insufficient protocol power reserve: available={} requested={}",
                    read.reserve.available_power_units, granted_power_units
                ),
            );
        }

        DomainEvent::PowerRedeemed {
            node_id: node_id.to_string(),
            target_agent_id: target_agent_id.to_string(),
            burned_credits: redeem_credits,
            granted_power_units,
            reserve_remaining: read.reserve.available_power_units - granted_power_units,
            nonce,
        }
    }

    fn power_redeem_rejected(
        &self,
        node_id: &str,
        target_agent_id: &str,
        redeem_credits: u64,
        nonce: u64,
        reason: String,
    ) -> DomainEvent {
        DomainEvent::PowerRedeemRejected {
            node_id: node_id.to_string(),
            target_agent_id: target_agent_id.to_string(),
            redeem_credits,
            nonce,
            reason,
        }
    }

    pub(in crate::world) fn apply_event_body_at(
        &mut self,
        body: &WorldEventBody,
        time: WorldTime,
        envelope_event_seq: Option<WorldEventId>,
    ) -> Result<(), WorldError> {
        self.apply_event_body_at_with_prepared_body(body, time, envelope_event_seq, None)
    }

    pub(in crate::world) fn apply_event_body_at_with_prepared_body(
        &mut self,
        body: &WorldEventBody,
        time: WorldTime,
        envelope_event_seq: Option<WorldEventId>,
        prepared_body: Option<&PreparedBodyAttributesUpdate>,
    ) -> Result<(), WorldError> {
        match body {
            WorldEventBody::Domain(event) => {
                let committed_receipt_event_id =
                    self.validate_agent_intent_receipt_reference(event, envelope_event_seq)?;
                if let DomainEvent::ModuleTickScheduleUpdated {
                    instance_id,
                    next_tick,
                } = event
                {
                    self.apply_module_tick_schedule_update(instance_id, *next_tick);
                    self.state.time = time;
                    return Ok(());
                }
                if matches!(
                    event,
                    DomainEvent::ModuleInstalled { .. }
                        | DomainEvent::ModuleUpgraded { .. }
                        | DomainEvent::ModuleRollbackApplied { .. }
                ) {
                    let prepared = self.state.prepare_module_instance_event_with_registry(
                        event,
                        time,
                        Some(&self.module_registry),
                    )?;
                    let schedule = self.prepare_module_instance_schedule(event, time)?;
                    prepared.install_infallible(&mut self.state);
                    self.install_prepared_module_instance_schedule(schedule);
                    self.state.route_domain_event(event);
                    self.state.time = time;
                    return Ok(());
                }
                if let Some(prepared) = prepared_body {
                    if !prepared.matches_event(event) {
                        return Err(WorldError::ResourceBalanceInvalid {
                            reason: "prepared body delta does not match body event".to_string(),
                        });
                    }
                    prepared.clone().install(self)?;
                } else if matches!(event, DomainEvent::WorldRuleCommitted { .. }) {
                    self.prepare_world_rule_event(event, time)?
                        .install(&mut self.state);
                } else if matches!(
                    event,
                    DomainEvent::MainTokenGenesisInitialized { .. }
                        | DomainEvent::MainTokenVestingClaimed { .. }
                        | DomainEvent::MainTokenTransferred { .. }
                        | DomainEvent::MainTokenTreasuryFunded { .. }
                        | DomainEvent::MainTokenEpochIssued { .. }
                        | DomainEvent::MainTokenFeeSettled { .. }
                ) {
                    crate::world::main_token_monetary_publication::PreparedMainTokenMonetaryEvent::prepare_for_epoch(
                        &self.state,
                        event,
                        time,
                        self.governance_epoch_for_time(time),
                    )?
                    .install_infallible(&mut self.state);
                    self.state.time = time;
                } else if matches!(event, DomainEvent::MainTokenPolicyUpdateScheduled { .. }) {
                    crate::world::main_token_governance_monetary_publication::PreparedMainTokenGovernanceMonetaryEvent::prepare(
                        &self.state,
                        event,
                        self.governance_epoch_for_time(time),
                    )?
                    .install_infallible(&mut self.state);
                    self.state.time = time;
                } else {
                    self.state.apply_domain_event_at(
                        event,
                        time,
                        envelope_event_seq,
                        committed_receipt_event_id,
                    )?;
                }
                self.state.route_domain_event(event);
            }
            WorldEventBody::EffectQueued(intent) => {
                self.push_pending_effect_bounded(intent.clone())?;
            }
            WorldEventBody::ReceiptAppended(receipt) => {
                let identity_key = self.effect_receipt_key(receipt)?;
                if !self.remove_control_effect_hot(&identity_key) {
                    return Err(WorldError::ReceiptUnknownIntent {
                        intent_id: receipt.intent_id.clone(),
                    });
                }
            }
            WorldEventBody::CapabilityAuthorization(event) => {
                self.apply_capability_authorization_event(event, time)?;
            }
            WorldEventBody::PolicyDecisionRecorded(_) => {}
            WorldEventBody::RuleDecisionRecorded(_) => {}
            WorldEventBody::ActionOverridden(_) => {}
            WorldEventBody::Governance(event) => {
                self.apply_governance_event(event)?;
            }
            WorldEventBody::ModuleEvent(event) => {
                self.apply_module_event(event, time)?;
            }
            WorldEventBody::ModuleCallFailed(_) => {}
            WorldEventBody::ModuleEmitted(event) => {
                self.state.apply_module_visual_event_at(event, time)?;
            }
            WorldEventBody::ModuleStateUpdated(update) => {
                self.state
                    .module_states
                    .insert(update.module_id.clone(), update.state.clone());
            }
            WorldEventBody::ModuleRuntimeCharged(charge) => {
                self.apply_module_runtime_charge_event(charge, time)?;
            }
            WorldEventBody::SnapshotCreated(_) => {}
            WorldEventBody::ManifestUpdated(update) => {
                self.manifest = update.manifest.clone();
                self.active_rule_binding = None;
            }
            WorldEventBody::RollbackApplied(_) => {}
            WorldEventBody::ProductValidationDeliveryCursorUpdated(cursor) => {
                self.state
                    .product_validation_delivery_cursor
                    .advance_to(cursor.event_id_era, cursor.routed_through_event_id);
            }
        }
        self.state.time = time;
        Ok(())
    }

    pub(crate) fn validate_agent_intent_receipt_reference(
        &self,
        event: &DomainEvent,
        envelope_event_seq: Option<WorldEventId>,
    ) -> Result<Option<WorldEventId>, WorldError> {
        let DomainEvent::AgentIntentTransitioned { intent } = event else {
            return Ok(None);
        };
        if intent.status != "completed" {
            return Ok(None);
        }
        let receipt_event_id = intent
            .receipt_ref
            .as_deref()
            .and_then(|value| value.strip_prefix("world-event:"))
            .and_then(|value| value.parse::<WorldEventId>().ok())
            .filter(|event_id| *event_id > 0)
            .ok_or_else(|| WorldError::ResourceBalanceInvalid {
                reason: "completed AgentIntentV2 requires a world-event receipt reference"
                    .to_string(),
            })?;
        if intent
            .world_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_none()
            || intent.reorg_epoch.is_none()
        {
            return Err(WorldError::ResourceBalanceInvalid {
                reason:
                    "completed AgentIntentV2 requires world_id and reorg_epoch authority context"
                        .to_string(),
            });
        }
        let Some(envelope_event_seq) = envelope_event_seq else {
            // The state reducer will fail closed without the witness. Keep
            // this validator side-effect free for any non-journal caller.
            return Ok(None);
        };
        if receipt_event_id >= envelope_event_seq {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "completed AgentIntentV2 receipt {} must precede transition event {}",
                    receipt_event_id, envelope_event_seq
                ),
            });
        }
        let expected_effect_intent_id = intent.effect_intent_id.as_deref().ok_or_else(|| {
            WorldError::ResourceBalanceInvalid {
                reason: "completed AgentIntentV2 requires a bound effect_intent_id".to_string(),
            }
        })?;
        let committed = self.journal.events.iter().find(|event| {
            event.id == receipt_event_id
                && matches!(
                    &event.body,
                    WorldEventBody::ReceiptAppended(receipt)
                        if receipt.identity_key() == expected_effect_intent_id
                            && !receipt.status.trim().is_empty()
                )
        });
        let Some(committed) = committed else {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "completed AgentIntentV2 receipt {} is not committed for effect intent {}",
                    receipt_event_id, expected_effect_intent_id
                ),
            });
        };
        if committed.time < intent.logical_time {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "completed AgentIntentV2 receipt {} precedes intent logical time {}",
                    receipt_event_id, intent.logical_time
                ),
            });
        }
        Ok(Some(receipt_event_id))
    }
}
