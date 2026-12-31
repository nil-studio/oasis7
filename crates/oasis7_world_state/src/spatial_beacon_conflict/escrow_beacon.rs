//! Atomic site / `micro_depot` `EscrowBeaconSlot` (`<= 4` active slots/site)
//! single-fill CAS reducer, double-spend custody lock, and dual-party settlement
//! receipt projection (`§6.11.3` `#m4-spatial-hazard-and-escrow-beacon`).
use oasis7_agent_api::spatial_beacon::*;
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};

use super::{
    chebyshev_chunk_distance, chunk_from_geo_pos, deterministic_beacon_transfer_id, invalid_state,
    ledger_material_balance,
};
use crate::error::WorldError;
use crate::events::{DomainEvent, MaterialTransitPriority};
use crate::state::WorldState;
use crate::state::colocated_handoff::{
    LedgerSpatialEndpoint, resolve_ledger_spatial_endpoint, validate_target_material_stack_limit,
};
use crate::types::{ActionId, MaterialLedgerId, WorldTime};

pub type SiteBeaconCommandResultV1 = (SiteBeaconExecutionOutcomeV1, Vec<DomainEvent>, Vec<u8>);
pub type SiteBeaconPostedResultV1 = (SiteBeaconPostedReceiptV1, Vec<DomainEvent>, Vec<u8>);
pub type SiteBeaconFulfilledResultV1 = (SiteBeaconFulfilledReceiptV1, Vec<DomainEvent>, Vec<u8>);
pub type SiteBeaconReleasedResultV1 = (SiteBeaconReleasedReceiptV1, Vec<DomainEvent>, Vec<u8>);
pub type ExpiredSiteBeaconStepsV1 = (Vec<SiteBeaconReleasedReceiptV1>, Vec<DomainEvent>);
pub type ExpiredSiteBeaconsBatchV1 = (Vec<SiteBeaconReleasedReceiptV1>, Vec<DomainEvent>, Vec<u8>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiteBeaconExecutionOutcomeV1 {
    Posted(SiteBeaconPostedReceiptV1),
    Fulfilled(SiteBeaconFulfilledReceiptV1),
    Released(SiteBeaconReleasedReceiptV1),
}

fn resolve_active_site_scope(
    state: &WorldState,
    site_id: &str,
) -> Result<(String, String, Vec<String>), WorldError> {
    match resolve_ledger_spatial_endpoint(state, &MaterialLedgerId::site(site_id)) {
        LedgerSpatialEndpoint::Active {
            location_id,
            owner_agent_id,
            authorized_agent_ids,
            ..
        } => Ok((location_id, owner_agent_id, authorized_agent_ids)),
        LedgerSpatialEndpoint::Inactive { reason } => Err(invalid_state(format!(
            "site `{site_id}` spatial authority inactive: {reason}"
        ))),
        LedgerSpatialEndpoint::Unconfigured => Err(invalid_state(format!(
            "site `{site_id}` has no active spatial authority configured"
        ))),
    }
}

fn verify_actor_colocated_ledger_write(
    state: &WorldState,
    actor_agent_id: &str,
    expected_location_id: &str,
    ledger: &MaterialLedgerId,
) -> Result<(), WorldError> {
    if !state.agents.contains_key(actor_agent_id) {
        return Err(WorldError::AgentNotFound {
            agent_id: actor_agent_id.to_string(),
        });
    }
    let colocated = state
        .agent_location_authorities
        .get(actor_agent_id)
        .is_some_and(|a| {
            a.active && a.effective_at <= state.time && a.location_id == expected_location_id
        });
    if !colocated {
        return Err(invalid_state(format!(
            "agent `{actor_agent_id}` is not co-located at `{expected_location_id}`"
        )));
    }
    match resolve_ledger_spatial_endpoint(state, ledger) {
        LedgerSpatialEndpoint::Active {
            location_id,
            owner_agent_id,
            authorized_agent_ids,
            ..
        } => {
            if location_id != expected_location_id {
                return Err(invalid_state(format!(
                    "ledger {ledger:?} (`{location_id}`) is not co-located with `{expected_location_id}`"
                )));
            }
            if owner_agent_id != actor_agent_id
                && !authorized_agent_ids.iter().any(|id| id == actor_agent_id)
            {
                return Err(invalid_state(format!(
                    "agent `{actor_agent_id}` lacks write authority on ledger {ledger:?}"
                )));
            }
            Ok(())
        }
        LedgerSpatialEndpoint::Inactive { reason } => Err(invalid_state(format!(
            "ledger {ledger:?} spatial authority inactive: {reason}"
        ))),
        LedgerSpatialEndpoint::Unconfigured => Err(invalid_state(format!(
            "ledger {ledger:?} has no active spatial authority configured"
        ))),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal atomic escrow payment staging binds currency, endpoints, amount, and memo."
)]
fn stage_settlement_transfer(
    staged: &mut WorldState,
    events: &mut Vec<DomainEvent>,
    currency: EscrowSettlementCurrency,
    from_id: &str,
    to_id: &str,
    amount: i64,
    memo: Option<String>,
    now: WorldTime,
) -> Result<(), WorldError> {
    if amount <= 0 {
        return Err(invalid_state("escrow settlement amount must be > 0"));
    }
    match currency {
        EscrowSettlementCurrency::Electricity => {
            if (from_id == ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID
                || to_id == ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID)
                && !staged
                    .agents
                    .contains_key(ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID)
            {
                let reg = DomainEvent::AgentRegistered {
                    registration_contract_version: 0,
                    agent_id: ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID.to_string(),
                    pos: GeoPos {
                        x_cm: 0,
                        y_cm: 0,
                        z_cm: 0,
                    },
                };
                staged.apply_domain_event(&reg, now)?;
                events.push(reg);
            }
            let ev = DomainEvent::ResourceTransferred {
                from_agent_id: from_id.to_string(),
                to_agent_id: to_id.to_string(),
                kind: ResourceKind::Electricity,
                amount,
            };
            staged.apply_domain_event(&ev, now)?;
            events.push(ev);
        }
        EscrowSettlementCurrency::MainTokenOc => {
            let next_nonce = staged
                .main_token_transfer_nonces
                .get(from_id)
                .copied()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or_else(|| invalid_state("main_token_transfer_nonces overflow"))?;
            let ev = DomainEvent::MainTokenTransferred {
                from_account_id: from_id.to_string(),
                to_account_id: to_id.to_string(),
                amount: u128::try_from(amount)
                    .map_err(|_| invalid_state("escrow OC transfer amount must be non-negative"))?,
                nonce: next_nonce,
                asset_id: None,
                memo,
                fee_paid: None,
                fee_burned: None,
                fee_treasury: None,
            };
            staged.apply_domain_event(&ev, now)?;
            events.push(ev);
        }
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal atomic material transfer staging binds full ledger pair and stack-limit guard."
)]
fn stage_material_transfer(
    staged: &mut WorldState,
    events: &mut Vec<DomainEvent>,
    transfer_id: ActionId,
    actor_agent_id: &str,
    from_ledger: &MaterialLedgerId,
    to_ledger: &MaterialLedgerId,
    kind: &str,
    amount: i64,
    enforce_target_stack_limit: bool,
    now: WorldTime,
) -> Result<(), WorldError> {
    if enforce_target_stack_limit {
        let stack_limit = staged.material_profiles.get(kind).map(|p| p.stack_limit);
        let dest_before = ledger_material_balance(staged, to_ledger, kind);
        validate_target_material_stack_limit(dest_before, amount, stack_limit)
            .map_err(|denial| invalid_state(denial.rule_note()))?;
    }
    let ev = DomainEvent::MaterialTransferred {
        transfer_id: Some(transfer_id),
        requester_agent_id: actor_agent_id.to_string(),
        from_ledger: from_ledger.clone(),
        to_ledger: to_ledger.clone(),
        kind: kind.to_string(),
        amount,
        distance_km: 0,
        priority: MaterialTransitPriority::Standard,
        route_id: None,
    };
    staged.apply_domain_event(&ev, now)?;
    events.push(ev);
    Ok(())
}

impl WorldState {
    pub fn execute_site_beacon_command(
        &mut self,
        action_id: ActionId,
        actor_agent_id: &str,
        command: &SiteBeaconCommandV1,
        now: WorldTime,
    ) -> Result<SiteBeaconCommandResultV1, WorldError> {
        if matches!(
            command,
            SiteBeaconCommandV1::PostSiteBeacon { .. }
                | SiteBeaconCommandV1::FulfillSiteBeacon { .. }
        ) && self.has_unbuilt_pioneer_lease(actor_agent_id)
        {
            return Err(invalid_state(
                "pioneer_lease_escrow_requires_starter_factory_built",
            ));
        }
        match command {
            SiteBeaconCommandV1::PostSiteBeacon {
                request_id,
                beacon_id,
                site_id,
                maker_material_ledger,
                side,
                material_kind,
                qty,
                settlement_currency,
                unit_price_electricity_or_oc,
                expires_at_tick,
            } => self
                .execute_post_site_beacon(
                    action_id,
                    request_id,
                    actor_agent_id,
                    beacon_id,
                    site_id,
                    maker_material_ledger,
                    *side,
                    material_kind,
                    *qty,
                    *settlement_currency,
                    *unit_price_electricity_or_oc,
                    *expires_at_tick,
                    now,
                )
                .map(|(r, e, b)| (SiteBeaconExecutionOutcomeV1::Posted(r), e, b)),
            SiteBeaconCommandV1::FulfillSiteBeacon {
                request_id,
                site_id,
                beacon_id,
                taker_material_ledger,
                expected_revision,
                fill_qty,
            } => self
                .execute_fulfill_site_beacon(
                    action_id,
                    request_id,
                    actor_agent_id,
                    site_id,
                    beacon_id,
                    taker_material_ledger,
                    *expected_revision,
                    *fill_qty,
                    now,
                )
                .map(|(r, e, b)| (SiteBeaconExecutionOutcomeV1::Fulfilled(r), e, b)),
            SiteBeaconCommandV1::CancelSiteBeacon {
                request_id,
                site_id,
                beacon_id,
                expected_revision,
            } => self
                .execute_cancel_site_beacon(
                    action_id,
                    request_id,
                    actor_agent_id,
                    site_id,
                    beacon_id,
                    *expected_revision,
                    now,
                )
                .map(|(r, e, b)| (SiteBeaconExecutionOutcomeV1::Released(r), e, b)),
        }
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Atomic PostSiteBeacon binds full request identity, site scope, ledger, and pricing contract."
    )]
    pub fn execute_post_site_beacon(
        &mut self,
        action_id: ActionId,
        request_id: &str,
        maker_agent_id: &str,
        beacon_id: &str,
        site_id: &str,
        maker_material_ledger: &MaterialLedgerId,
        side: EscrowBeaconSide,
        material_kind: &str,
        qty: i64,
        settlement_currency: EscrowSettlementCurrency,
        unit_price_electricity_or_oc: i64,
        expires_at_tick: WorldTime,
        now: WorldTime,
    ) -> Result<SiteBeaconPostedResultV1, WorldError> {
        if request_id.trim().is_empty()
            || beacon_id.trim().is_empty()
            || site_id.trim().is_empty()
            || material_kind.trim().is_empty()
        {
            return Err(invalid_state(
                "post_site_beacon requires non-empty request_id, beacon_id, site_id, and material_kind",
            ));
        }
        let mut registry = self.spatial_beacon_registry()?;
        if let Some(existing) = registry.post_receipts_by_request.get(request_id).cloned() {
            let exact_match = existing.maker_owner_id == maker_agent_id
                && existing.beacon_id == beacon_id
                && existing.site_id == site_id
                && existing.maker_material_ledger == *maker_material_ledger
                && existing.side == side
                && existing.material_kind == material_kind
                && existing.posted_qty == qty
                && existing.settlement_currency == settlement_currency
                && existing.unit_price_electricity_or_oc == unit_price_electricity_or_oc
                && existing.expires_at_tick == expires_at_tick;
            if !exact_match {
                return Err(invalid_state(format!(
                    "post_site_beacon request_id conflict: {request_id}"
                )));
            }
            return Ok((existing, Vec::new(), registry.encode_bytes()));
        }
        if qty <= 0 || unit_price_electricity_or_oc <= 0 || expires_at_tick <= now {
            return Err(invalid_state(
                "post_site_beacon requires qty > 0, unit_price > 0, and expires_at_tick > now",
            ));
        }
        if registry.beacons_by_id.contains_key(beacon_id) {
            return Err(invalid_state(format!(
                "escrow beacon `{beacon_id}` already exists"
            )));
        }
        let (location_id, site_owner, site_authorized) = resolve_active_site_scope(self, site_id)?;
        let is_bound_micro_depot = registry
            .site_environments
            .get(site_id)
            .is_some_and(|env| env.is_micro_depot);
        if !is_bound_micro_depot
            && site_owner != maker_agent_id
            && !site_authorized.iter().any(|id| id == maker_agent_id)
        {
            return Err(invalid_state(format!(
                "maker `{maker_agent_id}` lacks authority on site `{site_id}`"
            )));
        }
        verify_actor_colocated_ledger_write(
            self,
            maker_agent_id,
            &location_id,
            maker_material_ledger,
        )?;
        let active_at_site = registry
            .beacons_by_id
            .values()
            .filter(|slot| slot.site_id == site_id && slot.is_active())
            .count();
        if active_at_site >= MAX_ACTIVE_ESCROW_BEACONS_PER_SITE {
            return Err(invalid_state(format!(
                "site `{site_id}` active escrow beacon cap reached ({active_at_site}/{MAX_ACTIVE_ESCROW_BEACONS_PER_SITE})"
            )));
        }
        let is_micro_depot = is_bound_micro_depot || site_id.contains("depot");
        let mut staged = self.clone();
        let mut events = Vec::new();
        let locked_escrow_balance = match side {
            EscrowBeaconSide::SellMaterial => {
                let custody = escrow_beacon_material_custody_ledger(site_id, beacon_id);
                let tid = deterministic_beacon_transfer_id(action_id, 0xBEAC_0001, request_id);
                stage_material_transfer(
                    &mut staged,
                    &mut events,
                    tid,
                    maker_agent_id,
                    maker_material_ledger,
                    &custody,
                    material_kind,
                    qty,
                    false,
                    now,
                )?;
                qty
            }
            EscrowBeaconSide::BuyMaterial => {
                let total_lock = qty
                    .checked_mul(unit_price_electricity_or_oc)
                    .ok_or_else(|| invalid_state("buy beacon escrow lock overflow"))?;
                let custody = match settlement_currency {
                    EscrowSettlementCurrency::Electricity => {
                        ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID.to_string()
                    }
                    EscrowSettlementCurrency::MainTokenOc => {
                        escrow_beacon_oc_custody_account(site_id, beacon_id)
                    }
                };
                stage_settlement_transfer(
                    &mut staged,
                    &mut events,
                    settlement_currency,
                    maker_agent_id,
                    &custody,
                    total_lock,
                    Some(format!("escrow_lock:{beacon_id}")),
                    now,
                )?;
                total_lock
            }
        };
        let slot = EscrowBeaconSlot {
            beacon_id: beacon_id.to_string(),
            site_id: site_id.to_string(),
            location_id: location_id.clone(),
            is_micro_depot,
            maker_owner_id: maker_agent_id.to_string(),
            maker_material_ledger: maker_material_ledger.clone(),
            side,
            material_kind: material_kind.to_string(),
            initial_qty: qty,
            remaining_qty: qty,
            settlement_currency,
            unit_price_electricity_or_oc,
            locked_escrow_balance,
            created_at_tick: now,
            expires_at_tick,
            revision: 1,
            status: EscrowBeaconStatus::Active,
        };
        let receipt = SiteBeaconPostedReceiptV1 {
            receipt_id: format!("site-beacon-posted:{request_id}"),
            request_id: request_id.to_string(),
            beacon_id: beacon_id.to_string(),
            site_id: site_id.to_string(),
            location_id,
            maker_owner_id: maker_agent_id.to_string(),
            maker_material_ledger: maker_material_ledger.clone(),
            side,
            material_kind: material_kind.to_string(),
            posted_qty: qty,
            settlement_currency,
            unit_price_electricity_or_oc,
            locked_escrow_balance,
            expires_at_tick,
            revision: 1,
            posted_at_tick: now,
        };
        registry.beacons_by_id.insert(beacon_id.to_string(), slot);
        registry
            .post_receipts_by_request
            .insert(request_id.to_string(), receipt.clone());
        let encoded = staged.store_spatial_beacon_registry(&registry);
        *self = staged;
        Ok((receipt, events, encoded))
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Atomic FulfillSiteBeacon binds request identity, co-located taker ledger, and CAS revision."
    )]
    pub fn execute_fulfill_site_beacon(
        &mut self,
        action_id: ActionId,
        request_id: &str,
        taker_agent_id: &str,
        site_id: &str,
        beacon_id: &str,
        taker_material_ledger: &MaterialLedgerId,
        expected_revision: u64,
        fill_qty: i64,
        now: WorldTime,
    ) -> Result<SiteBeaconFulfilledResultV1, WorldError> {
        if request_id.trim().is_empty() || beacon_id.trim().is_empty() || site_id.trim().is_empty()
        {
            return Err(invalid_state(
                "fulfill_site_beacon requires non-empty request_id, site_id, and beacon_id",
            ));
        }
        let mut registry = self.spatial_beacon_registry()?;
        if let Some(existing) = registry
            .fulfill_receipts_by_request
            .get(request_id)
            .cloned()
        {
            let exact_match = existing.taker_agent_id == taker_agent_id
                && existing.site_id == site_id
                && existing.beacon_id == beacon_id
                && &existing.taker_material_ledger == taker_material_ledger
                && existing.previous_revision == expected_revision
                && existing.filled_qty == fill_qty;
            if !exact_match {
                return Err(invalid_state(format!(
                    "fulfill_site_beacon request_id conflict: {request_id}"
                )));
            }
            return Ok((existing, Vec::new(), registry.encode_bytes()));
        }
        let Some(mut slot) = registry.beacons_by_id.get(beacon_id).cloned() else {
            return Err(invalid_state(format!(
                "escrow beacon `{beacon_id}` not found"
            )));
        };
        if slot.site_id != site_id || !slot.is_active() || now >= slot.expires_at_tick {
            return Err(invalid_state(format!(
                "escrow beacon `{beacon_id}` inactive, mismatched site, or expired"
            )));
        }
        if slot.revision != expected_revision {
            return Err(invalid_state(format!(
                "escrow beacon `{beacon_id}` CAS revision conflict: expected={expected_revision} actual={}",
                slot.revision
            )));
        }
        if fill_qty <= 0 || fill_qty > slot.remaining_qty || slot.maker_owner_id == taker_agent_id {
            return Err(invalid_state(format!(
                "escrow beacon `{beacon_id}` invalid fill_qty={fill_qty} or self-fulfill"
            )));
        }
        verify_actor_colocated_ledger_write(
            self,
            taker_agent_id,
            &slot.location_id,
            taker_material_ledger,
        )?;
        let total_payment = fill_qty
            .checked_mul(slot.unit_price_electricity_or_oc)
            .ok_or_else(|| invalid_state("fulfill_site_beacon payment overflow"))?;
        let mut staged = self.clone();
        let mut events = Vec::new();
        let tid = deterministic_beacon_transfer_id(action_id, 0xBEAC_0002, request_id);
        let next_locked = match slot.side {
            EscrowBeaconSide::SellMaterial => {
                stage_material_transfer(
                    &mut staged,
                    &mut events,
                    tid,
                    taker_agent_id,
                    &slot.material_custody_ledger(),
                    taker_material_ledger,
                    &slot.material_kind,
                    fill_qty,
                    true,
                    now,
                )?;
                stage_settlement_transfer(
                    &mut staged,
                    &mut events,
                    slot.settlement_currency,
                    taker_agent_id,
                    &slot.maker_owner_id,
                    total_payment,
                    Some(format!("escrow_fill:{beacon_id}:{request_id}")),
                    now,
                )?;
                slot.locked_escrow_balance
                    .checked_sub(fill_qty)
                    .ok_or_else(|| invalid_state("sell escrow locked balance underflow"))?
            }
            EscrowBeaconSide::BuyMaterial => {
                stage_material_transfer(
                    &mut staged,
                    &mut events,
                    tid,
                    taker_agent_id,
                    taker_material_ledger,
                    &slot.maker_material_ledger,
                    &slot.material_kind,
                    fill_qty,
                    true,
                    now,
                )?;
                let custody_src = match slot.settlement_currency {
                    EscrowSettlementCurrency::Electricity => {
                        ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID.to_string()
                    }
                    EscrowSettlementCurrency::MainTokenOc => slot.oc_custody_account_id(),
                };
                stage_settlement_transfer(
                    &mut staged,
                    &mut events,
                    slot.settlement_currency,
                    &custody_src,
                    taker_agent_id,
                    total_payment,
                    Some(format!("escrow_fill:{beacon_id}:{request_id}")),
                    now,
                )?;
                slot.locked_escrow_balance
                    .checked_sub(total_payment)
                    .ok_or_else(|| invalid_state("buy escrow locked balance underflow"))?
            }
        };
        let prev_revision = slot.revision;
        slot.revision = slot.revision.saturating_add(1);
        slot.remaining_qty -= fill_qty;
        slot.locked_escrow_balance = next_locked;
        if slot.remaining_qty == 0 {
            slot.status = EscrowBeaconStatus::Closed;
        }
        let receipt = SiteBeaconFulfilledReceiptV1 {
            receipt_id: format!("site-beacon-fulfilled:{request_id}"),
            request_id: request_id.to_string(),
            beacon_id: slot.beacon_id.clone(),
            site_id: slot.site_id.clone(),
            location_id: slot.location_id.clone(),
            maker_owner_id: slot.maker_owner_id.clone(),
            taker_agent_id: taker_agent_id.to_string(),
            taker_material_ledger: taker_material_ledger.clone(),
            side: slot.side,
            material_kind: slot.material_kind.clone(),
            filled_qty: fill_qty,
            settlement_currency: slot.settlement_currency,
            unit_price_electricity_or_oc: slot.unit_price_electricity_or_oc,
            total_payment_settled: total_payment,
            previous_revision: prev_revision,
            new_revision: slot.revision,
            remaining_qty_after: slot.remaining_qty,
            locked_escrow_balance_after: slot.locked_escrow_balance,
            slot_status_after: slot.status,
            conflict_exposure_enrolled: false,
            fulfilled_at_tick: now,
        };
        registry.beacons_by_id.insert(slot.beacon_id.clone(), slot);
        registry
            .fulfill_receipts_by_request
            .insert(request_id.to_string(), receipt.clone());
        let encoded = staged.store_spatial_beacon_registry(&registry);
        *self = staged;
        Ok((receipt, events, encoded))
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Atomic CancelSiteBeacon binds request identity, maker authority, and CAS revision."
    )]
    pub fn execute_cancel_site_beacon(
        &mut self,
        action_id: ActionId,
        request_id: &str,
        maker_agent_id: &str,
        site_id: &str,
        beacon_id: &str,
        expected_revision: u64,
        now: WorldTime,
    ) -> Result<SiteBeaconReleasedResultV1, WorldError> {
        if request_id.trim().is_empty() || beacon_id.trim().is_empty() || site_id.trim().is_empty()
        {
            return Err(invalid_state(
                "cancel_site_beacon requires non-empty request_id, site_id, and beacon_id",
            ));
        }
        let mut registry = self.spatial_beacon_registry()?;
        if let Some(existing) = registry
            .release_receipts_by_request
            .get(request_id)
            .cloned()
        {
            let exact_match = existing.maker_owner_id == maker_agent_id
                && existing.site_id == site_id
                && existing.beacon_id == beacon_id
                && existing.previous_revision == expected_revision
                && existing.terminal_status == EscrowBeaconStatus::Cancelled;
            if !exact_match {
                return Err(invalid_state(format!(
                    "cancel_site_beacon request_id conflict: {request_id}"
                )));
            }
            return Ok((existing, Vec::new(), registry.encode_bytes()));
        }
        let Some(slot) = registry.beacons_by_id.get(beacon_id).cloned() else {
            return Err(invalid_state(format!(
                "escrow beacon `{beacon_id}` not found"
            )));
        };
        if slot.site_id != site_id || slot.maker_owner_id != maker_agent_id || !slot.is_active() {
            return Err(invalid_state(format!(
                "maker `{maker_agent_id}` cannot cancel beacon `{beacon_id}`"
            )));
        }
        if slot.revision != expected_revision {
            return Err(invalid_state(format!(
                "escrow beacon `{beacon_id}` cancel CAS revision conflict: expected={expected_revision} actual={}",
                slot.revision
            )));
        }
        let mut staged = self.clone();
        let (rcpt, evs) = staged.release_active_beacon_escrow_step(
            &mut registry,
            slot,
            action_id,
            request_id,
            EscrowBeaconStatus::Cancelled,
            now,
        )?;
        let enc = staged.store_spatial_beacon_registry(&registry);
        *self = staged;
        Ok((rcpt, evs, enc))
    }
    pub fn expire_due_site_beacons(
        &mut self,
        base_action_id: ActionId,
        now: WorldTime,
    ) -> Result<ExpiredSiteBeaconsBatchV1, WorldError> {
        let mut batch_staged = self.clone();
        let mut registry = batch_staged.spatial_beacon_registry()?;
        let Ok(res) = batch_staged.expire_due_site_beacons_in_registry_metered(
            &mut registry,
            base_action_id,
            now,
            |_, _| Ok::<(), std::convert::Infallible>(()),
        );
        let (receipts, all_events) = res?;
        let encoded = batch_staged.store_spatial_beacon_registry(&registry);
        *self = batch_staged;
        Ok((receipts, all_events, encoded))
    }
    pub fn expire_due_site_beacons_in_registry_metered<E>(
        &mut self,
        registry: &mut SpatialBeaconRegistryV1,
        base_action_id: ActionId,
        now: WorldTime,
        mut before_step: impl FnMut(&EscrowBeaconSlot, usize) -> Result<(), E>,
    ) -> Result<Result<ExpiredSiteBeaconStepsV1, WorldError>, E> {
        let is_due = |s: &&EscrowBeaconSlot| s.is_active() && now >= s.expires_at_tick;
        let due_ids: Vec<String> = registry
            .beacons_by_id
            .values()
            .filter(is_due)
            .map(|s| s.beacon_id.clone())
            .collect();
        let mut receipts = Vec::with_capacity(due_ids.len());
        let mut all_events = Vec::with_capacity(due_ids.len());
        for (idx, beacon_id) in due_ids.into_iter().enumerate() {
            let Some(slot) = registry.beacons_by_id.get(&beacon_id).cloned() else {
                continue;
            };
            before_step(&slot, idx)?;
            let req_id = format!("auto-expire:{beacon_id}:{}", slot.expires_at_tick);
            match self.release_active_beacon_escrow_step(
                registry,
                slot,
                base_action_id.saturating_add(idx as u64 + 1),
                &req_id,
                EscrowBeaconStatus::Expired,
                now,
            ) {
                Ok((receipt, events)) => {
                    receipts.push(receipt);
                    all_events.extend(events);
                }
                Err(err) => return Ok(Err(err)),
            }
        }
        Ok(Ok((receipts, all_events)))
    }
    fn release_active_beacon_escrow_step(
        &mut self,
        registry: &mut SpatialBeaconRegistryV1,
        mut slot: EscrowBeaconSlot,
        action_id: ActionId,
        request_id: &str,
        terminal_status: EscrowBeaconStatus,
        now: WorldTime,
    ) -> Result<(SiteBeaconReleasedReceiptV1, Vec<DomainEvent>), WorldError> {
        let mut events = Vec::new();
        let released_balance = slot.locked_escrow_balance;
        if released_balance > 0 {
            match slot.side {
                EscrowBeaconSide::SellMaterial => {
                    let tid = deterministic_beacon_transfer_id(action_id, 0xBEAC_0003, request_id);
                    stage_material_transfer(
                        self,
                        &mut events,
                        tid,
                        &slot.maker_owner_id,
                        &slot.material_custody_ledger(),
                        &slot.maker_material_ledger,
                        &slot.material_kind,
                        released_balance,
                        false,
                        now,
                    )?;
                }
                EscrowBeaconSide::BuyMaterial => {
                    let custody_src = match slot.settlement_currency {
                        EscrowSettlementCurrency::Electricity => {
                            ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID.to_string()
                        }
                        EscrowSettlementCurrency::MainTokenOc => slot.oc_custody_account_id(),
                    };
                    stage_settlement_transfer(
                        self,
                        &mut events,
                        slot.settlement_currency,
                        &custody_src,
                        &slot.maker_owner_id,
                        released_balance,
                        Some(format!("escrow_release:{}:{request_id}", slot.beacon_id)),
                        now,
                    )?;
                }
            }
        }
        let prev_revision = slot.revision;
        slot.revision = slot.revision.saturating_add(1);
        slot.remaining_qty = 0;
        slot.locked_escrow_balance = 0;
        slot.status = terminal_status;
        let receipt = SiteBeaconReleasedReceiptV1 {
            receipt_id: format!("site-beacon-released:{request_id}"),
            request_id: request_id.to_string(),
            beacon_id: slot.beacon_id.clone(),
            site_id: slot.site_id.clone(),
            maker_owner_id: slot.maker_owner_id.clone(),
            side: slot.side,
            material_kind: slot.material_kind.clone(),
            settlement_currency: slot.settlement_currency,
            released_escrow_balance: released_balance,
            previous_revision: prev_revision,
            new_revision: slot.revision,
            terminal_status,
            released_at_tick: now,
        };
        registry.beacons_by_id.insert(slot.beacon_id.clone(), slot);
        registry
            .release_receipts_by_request
            .insert(request_id.to_string(), receipt.clone());
        Ok((receipt, events))
    }
    pub fn site_beacon_fulfilled_receipts_for_party(
        &self,
        subject_agent_id: &str,
    ) -> Vec<SiteBeaconFulfilledReceiptV1> {
        self.spatial_beacon_registry()
            .map(|registry| {
                registry
                    .fulfill_receipts_by_request
                    .values()
                    .filter(|r| {
                        r.maker_owner_id == subject_agent_id || r.taker_agent_id == subject_agent_id
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn project_readable_site_beacons_for_agent(
        &self,
        observer_agent_id: &str,
        now: WorldTime,
        adjacent_radius_chunks: i32,
    ) -> Vec<ReadableSiteBeaconProjectionV1> {
        let Ok(registry) = self.spatial_beacon_registry() else {
            return Vec::new();
        };
        let has_sensor = self.observer_has_active_mounted_sensor_pack(observer_agent_id);
        let observer_location = self
            .agent_location_authorities
            .get(observer_agent_id)
            .filter(|a| a.active && a.effective_at <= self.time)
            .map(|a| a.location_id.as_str());
        let observer_chunk = self
            .agents
            .get(observer_agent_id)
            .map(|cell| chunk_from_geo_pos(cell.state.pos));
        registry
            .beacons_by_id
            .values()
            .filter(|slot| slot.is_active() && now < slot.expires_at_tick)
            .filter_map(|slot| {
                let colocated = observer_location == Some(slot.location_id.as_str())
                    || slot.maker_owner_id == observer_agent_id;
                let adjacent = matches!(
                    (observer_chunk, registry.site_environments.get(&slot.site_id)),
                    (Some(obs_c), Some(env))
                        if chebyshev_chunk_distance(obs_c, env.chunk_coord)
                            <= adjacent_radius_chunks.max(0)
                );
                if !colocated && !adjacent && !has_sensor {
                    return None;
                }
                Some(ReadableSiteBeaconProjectionV1 {
                    beacon_id: slot.beacon_id.clone(),
                    site_id: slot.site_id.clone(),
                    location_id: slot.location_id.clone(),
                    is_micro_depot: slot.is_micro_depot,
                    maker_owner_id: slot.maker_owner_id.clone(),
                    side: slot.side,
                    material_kind: slot.material_kind.clone(),
                    remaining_qty: slot.remaining_qty,
                    settlement_currency: slot.settlement_currency,
                    unit_price_electricity_or_oc: slot.unit_price_electricity_or_oc,
                    expires_at_tick: slot.expires_at_tick,
                    revision: slot.revision,
                    observer_colocated: colocated,
                })
            })
            .collect()
    }
}
