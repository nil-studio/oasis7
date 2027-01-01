use std::collections::BTreeSet;

use oasis7_agent_api::phase4_duo_rd_and_frontier::{
    DUO_EXPEDITION_RD_PRESET_ID_V1, DUO_RD_FIXED_EPOCH, DUO_RD_MAX_CURRENT_BODY_BYTES,
    DUO_RD_MAX_WORK_UNITS, DUO_RD_MAX_WORK_WINDOW_TICKS, DUO_RD_NOTICE_WINDOW_TICKS,
    DUO_RD_QUOTE_ACCEPT_WINDOW_TICKS, DuoRdContractErrorV1, DuoRdWeightTemplateV1,
    RD_FAST_CLOSURE_DATA_HOLD, RD_FAST_CLOSURE_ELECTRICITY_HOLD, RD_FAST_CLOSURE_TRANSITIONS,
    RD_FAST_OPERATIONAL_DATA_HOLD, RD_FAST_OPERATIONAL_ELECTRICITY_HOLD,
    RD_FAST_OPERATIONAL_TRANSITIONS, RD_FAST_TOTAL_DATA_HOLD, RD_FAST_TOTAL_ELECTRICITY_HOLD,
    RD_TWO_INVOKE_DATA_PER_TRANSITION, RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION,
};

use super::{
    ActivateDuoRdCharterInputV1, DuoRdActivationReceiptV1, DuoRdCharterPhaseV1,
    DuoRdCharterRecordV1, DuoRdFastTrackLedgerV1, DuoRdWorkUnitStatusV1,
    compute_work_catalog_digest, semantic_fingerprint, spend_operational_transitions,
};

impl DuoRdFastTrackLedgerV1 {
    /// Activates a `duo-expedition-rd-preset-v1` charter and locks the `58_710 Data + 456 Electricity` dual hold.
    pub fn activate_duo_rd_charter_v1(
        &mut self,
        input: ActivateDuoRdCharterInputV1,
    ) -> Result<DuoRdActivationReceiptV1, DuoRdContractErrorV1> {
        self.ensure_active()?;
        let fp = semantic_fingerprint(&input);
        if let Some((saved_fp, saved_receipt)) = self.activation_receipts.get(&input.charter_id) {
            if saved_fp == &fp {
                return Ok(saved_receipt.clone());
            }
            return Err(DuoRdContractErrorV1::SemanticConflict);
        }
        if input.preset_id != DUO_EXPEDITION_RD_PRESET_ID_V1 {
            return Err(DuoRdContractErrorV1::InvalidPresetIdentifier);
        }
        if input.charter_id.trim().is_empty()
            || input.lineage_id.trim().is_empty()
            || input.terms_digest.trim().is_empty()
            || input.payer_id.trim().is_empty()
            || input.epoch != DUO_RD_FIXED_EPOCH
            || !(1..=DUO_RD_MAX_WORK_UNITS).contains(&input.work_units_cap)
            || !(1..=DUO_RD_MAX_WORK_WINDOW_TICKS).contains(&input.work_window_ticks)
            || input.current_body_bytes > DUO_RD_MAX_CURRENT_BODY_BYTES
        {
            return Err(DuoRdContractErrorV1::InvalidEpochOrEnvelopeBounds);
        }

        let mut dedup = BTreeSet::new();
        for p in &input.principals {
            if p.trim().is_empty() || p != p.trim() || !dedup.insert(p.as_str()) {
                return Err(DuoRdContractErrorV1::InvalidPrincipalRoster);
            }
        }
        let Some(template) = DuoRdWeightTemplateV1::from_bps_slice(&input.weights_bps) else {
            return Err(DuoRdContractErrorV1::UnsupportedWeightTemplate);
        };
        if template.principal_count() != input.principals.len() {
            return Err(DuoRdContractErrorV1::UnsupportedWeightTemplate);
        }

        let quote_expiry = input
            .quote_tick
            .checked_add(DUO_RD_QUOTE_ACCEPT_WINDOW_TICKS)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        if input.activated_at_tick < input.quote_tick
            || input.activated_at_tick >= quote_expiry
            || !input
                .principals
                .iter()
                .all(|p| input.accepted_principals.contains(p))
        {
            return Err(DuoRdContractErrorV1::AcceptanceIncompleteOrExpired);
        }
        if self.allocated_lineages.contains_key(&input.lineage_id) {
            return Err(DuoRdContractErrorV1::LineageAllocationAlreadyExists);
        }

        let work_deadline_tick = input
            .activated_at_tick
            .checked_add(input.work_window_ticks)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let (next_data_spent, next_elec_spent) = self.checked_transition_fees(1)?;

        let payer = self
            .payer_balances
            .get_mut(&input.payer_id)
            .ok_or(DuoRdContractErrorV1::InsufficientPayerHoldBalance)?;
        if payer.data < RD_FAST_TOTAL_DATA_HOLD
            || payer.electricity < RD_FAST_TOTAL_ELECTRICITY_HOLD
        {
            return Err(DuoRdContractErrorV1::InsufficientPayerHoldBalance);
        }
        payer.data -= RD_FAST_TOTAL_DATA_HOLD;
        payer.electricity -= RD_FAST_TOTAL_ELECTRICITY_HOLD;
        self.total_data_fee_spent = next_data_spent;
        self.total_electricity_fee_spent = next_elec_spent;

        let record = DuoRdCharterRecordV1 {
            charter_id: input.charter_id.clone(),
            lineage_id: input.lineage_id.clone(),
            preset_id: input.preset_id,
            principals: input.principals,
            stopped_principals: BTreeSet::new(),
            template,
            terms_digest: input.terms_digest,
            payer_id: input.payer_id.clone(),
            activated_at_tick: input.activated_at_tick,
            work_deadline_tick,
            work_units: vec![DuoRdWorkUnitStatusV1::Unexecuted; input.work_units_cap as usize],
            phase: DuoRdCharterPhaseV1::WorkOpen,
            operational_transitions_remaining: RD_FAST_OPERATIONAL_TRANSITIONS - 1,
            operational_data_hold: RD_FAST_OPERATIONAL_DATA_HOLD
                - RD_TWO_INVOKE_DATA_PER_TRANSITION,
            operational_electricity_hold: RD_FAST_OPERATIONAL_ELECTRICITY_HOLD
                - RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION,
            closure_transitions_remaining: RD_FAST_CLOSURE_TRANSITIONS,
            closure_data_hold: RD_FAST_CLOSURE_DATA_HOLD,
            closure_electricity_hold: RD_FAST_CLOSURE_ELECTRICITY_HOLD,
            dispute_data_hold: 0,
            dispute_electricity_hold: 0,
            notice_tick_n: None,
            close_deadline_c: None,
            catalog_digest: None,
            cosigned_principals: BTreeSet::new(),
            finalizing_cosigner_id: None,
        };
        let receipt = DuoRdActivationReceiptV1 {
            charter_id: input.charter_id.clone(),
            lineage_id: input.lineage_id,
            template,
            payer_id: input.payer_id,
            locked_operational_data: RD_FAST_OPERATIONAL_DATA_HOLD,
            locked_operational_electricity: RD_FAST_OPERATIONAL_ELECTRICITY_HOLD,
            locked_closure_data: RD_FAST_CLOSURE_DATA_HOLD,
            locked_closure_electricity: RD_FAST_CLOSURE_ELECTRICITY_HOLD,
            activated_at_tick: input.activated_at_tick,
        };
        self.charters.insert(input.charter_id.clone(), record);
        self.activation_receipts
            .insert(input.charter_id, (fp, receipt.clone()));
        Ok(receipt)
    }

    /// Starts a work unit (`BeginRDWork`) using 1 operational transition without touching closure hold.
    pub fn begin_duo_rd_work_v1(
        &mut self,
        charter_id: &str,
        principal_id: &str,
        unit_index: u32,
        current_tick: u64,
    ) -> Result<(), DuoRdContractErrorV1> {
        self.ensure_active()?;
        let (next_data, next_elec) = self.checked_transition_fees(1)?;
        let charter = self
            .charters
            .get_mut(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        if charter.phase != DuoRdCharterPhaseV1::WorkOpen
            || current_tick < charter.activated_at_tick
            || current_tick >= charter.work_deadline_tick
        {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        if !charter.principals.iter().any(|p| p == principal_id)
            || charter.stopped_principals.contains(principal_id)
        {
            return Err(DuoRdContractErrorV1::InvalidPrincipalRoster);
        }
        let Some(existing_slot) = charter.work_units.get(unit_index as usize) else {
            return Err(DuoRdContractErrorV1::InvalidWorkUnitTransition);
        };
        if !matches!(existing_slot, DuoRdWorkUnitStatusV1::Unexecuted) {
            return Err(DuoRdContractErrorV1::InvalidWorkUnitTransition);
        }
        spend_operational_transitions(charter, 1)?;
        charter.work_units[unit_index as usize] = DuoRdWorkUnitStatusV1::InProgress {
            principal_id: principal_id.to_string(),
            started_at_tick: current_tick,
        };
        self.total_data_fee_spent = next_data;
        self.total_electricity_fee_spent = next_elec;
        Ok(())
    }

    /// Records the authoritative result of a previously started work unit (`RecordRDResult`).
    pub fn record_duo_rd_result_v1(
        &mut self,
        charter_id: &str,
        unit_index: u32,
        result_digest: &str,
        source_verified: bool,
        completed_at_tick: u64,
    ) -> Result<(), DuoRdContractErrorV1> {
        self.ensure_active()?;
        if result_digest.trim().is_empty() {
            return Err(DuoRdContractErrorV1::InvalidWorkUnitTransition);
        }
        let (next_data, next_elec) = self.checked_transition_fees(1)?;
        let charter = self
            .charters
            .get_mut(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        if charter.phase != DuoRdCharterPhaseV1::WorkOpen {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        let Some(slot) = charter.work_units.get(unit_index as usize) else {
            return Err(DuoRdContractErrorV1::InvalidWorkUnitTransition);
        };
        let DuoRdWorkUnitStatusV1::InProgress {
            principal_id,
            started_at_tick,
        } = slot.clone()
        else {
            return Err(DuoRdContractErrorV1::InvalidWorkUnitTransition);
        };
        if completed_at_tick < started_at_tick {
            return Err(DuoRdContractErrorV1::InvalidWorkUnitTransition);
        }
        spend_operational_transitions(charter, 1)?;
        charter.work_units[unit_index as usize] = DuoRdWorkUnitStatusV1::Completed {
            principal_id,
            started_at_tick,
            completed_at_tick,
            result_digest: result_digest.to_string(),
            source_verified,
        };
        self.total_data_fee_spent = next_data;
        self.total_electricity_fee_spent = next_elec;
        Ok(())
    }

    /// Disables future `BeginRDWork` for `principal_id` without forfeiting prior results or slot share.
    pub fn stop_principal_future_work_v1(
        &mut self,
        charter_id: &str,
        principal_id: &str,
    ) -> Result<(), DuoRdContractErrorV1> {
        self.ensure_active()?;
        let (next_data, next_elec) = self.checked_transition_fees(1)?;
        let charter = self
            .charters
            .get_mut(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        if charter.phase != DuoRdCharterPhaseV1::WorkOpen {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        if !charter.principals.iter().any(|p| p == principal_id)
            || charter.stopped_principals.contains(principal_id)
        {
            return Err(DuoRdContractErrorV1::InvalidPrincipalRoster);
        }
        spend_operational_transitions(charter, 1)?;
        charter.stopped_principals.insert(principal_id.to_string());
        self.total_data_fee_spent = next_data;
        self.total_electricity_fee_spent = next_elec;
        Ok(())
    }

    /// Closes work (`CloseRDWork`), publishes attribution notice `N`, and computes canonical catalog digest.
    pub fn close_duo_rd_work_v1(
        &mut self,
        charter_id: &str,
        close_tick_n: u64,
    ) -> Result<String, DuoRdContractErrorV1> {
        self.ensure_active()?;
        let deadline_c = close_tick_n
            .checked_add(DUO_RD_NOTICE_WINDOW_TICKS)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let (next_data, next_elec) = self.checked_transition_fees(1)?;
        let charter = self
            .charters
            .get_mut(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        if charter.phase != DuoRdCharterPhaseV1::WorkOpen
            || close_tick_n < charter.activated_at_tick
        {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        if charter
            .work_units
            .iter()
            .any(|u| matches!(u, DuoRdWorkUnitStatusV1::InProgress { .. }))
        {
            return Err(DuoRdContractErrorV1::InvalidWorkUnitTransition);
        }
        spend_operational_transitions(charter, 1)?;
        let digest = compute_work_catalog_digest(&charter.charter_id, &charter.work_units);
        charter.phase = DuoRdCharterPhaseV1::NoticeWindowOpen;
        charter.notice_tick_n = Some(close_tick_n);
        charter.close_deadline_c = Some(deadline_c);
        charter.catalog_digest = Some(digest.clone());
        self.total_data_fee_spent = next_data;
        self.total_electricity_fee_spent = next_elec;
        Ok(digest)
    }
}
