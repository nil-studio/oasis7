use oasis7_agent_api::phase4_duo_rd_and_frontier::{
    BlueprintEditionV1, DUO_RD_FIXED_EPOCH, DuoDisputeEscalationHoldQuoteV1, DuoRdBenefitSlotV1,
    DuoRdContractErrorV1, MAX_BLUEPRINT_EFFICIENCY_DISCOUNT_BPS, RD_FAST_CLOSURE_TRANSITIONS,
    RD_TWO_INVOKE_DATA_PER_TRANSITION, RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION,
    RdAllocationSourceV1, preflight_rd_share_transfer_consideration_v1,
};

use super::{
    CommitRdSlotTransferInputV1, CompactClosedEpochArchiveV1, DuoRdAttributionCaseV1,
    DuoRdCharterPhaseV1, DuoRdFastTrackLedgerV1, DuoRdNeutralTailOutcomeV1, DuoRdWorkUnitStatusV1,
    IssueBlueprintEditionInputV1, RegisterDuoRdDisputeInputV1, semantic_fingerprint,
    spend_operational_transitions,
};

impl DuoRdFastTrackLedgerV1 {
    /// Submits `CoSignUncontestedAttributionV1` in `[N, C)`. Once all `m` principals co-sign with
    /// verified sources, produces `RdAllocationSourceV1 (handoff_ready)` without locking a 64-person
    /// jury, settles closure from `rd_fast_closure_hold`, and refunds unused holds to the payer.
    pub fn cosign_uncontested_attribution_v1(
        &mut self,
        charter_id: &str,
        principal_id: &str,
        expected_catalog_digest: &str,
        current_tick: u64,
    ) -> Result<Option<RdAllocationSourceV1>, DuoRdContractErrorV1> {
        self.ensure_active()?;
        let charter_ro = self
            .charters
            .get(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        let (Some(n), Some(c), Some(actual_digest)) = (
            charter_ro.notice_tick_n,
            charter_ro.close_deadline_c,
            charter_ro.catalog_digest.as_deref(),
        ) else {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        };
        if current_tick < n || current_tick >= c {
            return Err(DuoRdContractErrorV1::NoticeWindowClosedOrNotStarted);
        }
        if actual_digest != expected_catalog_digest {
            return Err(DuoRdContractErrorV1::CatalogDigestMismatch);
        }
        if !charter_ro.principals.iter().any(|p| p == principal_id) {
            return Err(DuoRdContractErrorV1::InvalidPrincipalRoster);
        }
        if charter_ro.phase == DuoRdCharterPhaseV1::ClosedHandoffReady
            && charter_ro.cosigned_principals.contains(principal_id)
        {
            if charter_ro.finalizing_cosigner_id.as_deref() == Some(principal_id) {
                return Ok(self.initial_handoff_sources.get(charter_id).cloned());
            }
            return Ok(None);
        }
        if charter_ro.phase != DuoRdCharterPhaseV1::NoticeWindowOpen {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        if charter_ro.cosigned_principals.contains(principal_id) {
            return Ok(None);
        }

        let will_complete = charter_ro.cosigned_principals.len() + 1 == charter_ro.principals.len();
        if will_complete {
            if self.allocated_lineages.contains_key(&charter_ro.lineage_id) {
                return Err(DuoRdContractErrorV1::LineageAllocationAlreadyExists);
            }
            if !all_completed_sources_verified(&charter_ro.work_units) {
                return Err(DuoRdContractErrorV1::UnverifiedContributionSource);
            }
        }

        let op_steps_needed = if will_complete { 2 } else { 1 };
        if charter_ro.operational_transitions_remaining < op_steps_needed {
            return Err(DuoRdContractErrorV1::OperationalHoldExhausted);
        }
        if !will_complete {
            let (next_data, next_elec) = self.checked_transition_fees(op_steps_needed)?;
            let charter = self
                .charters
                .get_mut(charter_id)
                .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
            spend_operational_transitions(charter, 1)?;
            charter.cosigned_principals.insert(principal_id.to_string());
            self.total_data_fee_spent = next_data;
            self.total_electricity_fee_spent = next_elec;
            return Ok(None);
        }

        let allocation = self.finalize_uncontested_closure_and_refund(
            charter_id,
            Some(principal_id),
            op_steps_needed,
            n,
            current_tick,
            true,
        )?;
        Ok(allocation)
    }

    /// Settles an expired `[N, C)` notice window (`current_tick >= C`) where no funded dispute
    /// was registered, preserving the verified baseline without requiring absent signers and
    /// releasing all unused operational and closure holds back to the real payer.
    pub fn settle_expired_notice_window_neutral_tail_v1(
        &mut self,
        charter_id: &str,
        current_tick: u64,
    ) -> Result<DuoRdNeutralTailOutcomeV1, DuoRdContractErrorV1> {
        self.ensure_active()?;
        if let Some(saved) = self.neutral_tail_receipts.get(charter_id) {
            return Ok(saved.clone());
        }
        let charter_ro = self
            .charters
            .get(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        let (Some(n), Some(c)) = (charter_ro.notice_tick_n, charter_ro.close_deadline_c) else {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        };
        if current_tick < c {
            return Err(DuoRdContractErrorV1::NoticeWindowClosedOrNotStarted);
        }
        if charter_ro.phase != DuoRdCharterPhaseV1::NoticeWindowOpen {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }

        let lineage_conflict = self.allocated_lineages.contains_key(&charter_ro.lineage_id);
        let sources_ok = all_completed_sources_verified(&charter_ro.work_units);
        let has_handoff_op = charter_ro.operational_transitions_remaining >= 1;
        let can_handoff = !lineage_conflict && sources_ok && has_handoff_op;
        let op_steps = if can_handoff { 1 } else { 0 };

        let maybe_alloc = self.finalize_uncontested_closure_and_refund(
            charter_id,
            None,
            op_steps,
            n,
            current_tick,
            can_handoff,
        )?;
        let outcome = if let Some(allocation) = maybe_alloc {
            DuoRdNeutralTailOutcomeV1::VerifiedBaselineHandoffReady { allocation }
        } else {
            let reason = if lineage_conflict {
                "lineage_allocation_already_exists"
            } else if !sources_ok {
                "unverified_or_empty_contribution_baseline"
            } else {
                "operational_hold_exhausted_for_handoff"
            };
            DuoRdNeutralTailOutcomeV1::ClosedHandoffBlocked {
                charter_id: charter_id.to_string(),
                reason: reason.to_string(),
            }
        };
        self.neutral_tail_receipts
            .insert(charter_id.to_string(), outcome.clone());
        Ok(outcome)
    }

    fn finalize_uncontested_closure_and_refund(
        &mut self,
        charter_id: &str,
        finalizing_cosigner: Option<&str>,
        op_steps_needed: u64,
        notice_tick_n: u64,
        current_tick: u64,
        emit_handoff_ready: bool,
    ) -> Result<Option<RdAllocationSourceV1>, DuoRdContractErrorV1> {
        let charter_ro = self
            .charters
            .get(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        if charter_ro.operational_transitions_remaining < op_steps_needed {
            return Err(DuoRdContractErrorV1::OperationalHoldExhausted);
        }
        let op_data_fee = op_steps_needed * RD_TWO_INVOKE_DATA_PER_TRANSITION;
        let op_elec_fee = op_steps_needed * RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION;

        let completed_units = charter_ro
            .work_units
            .iter()
            .filter(|u| matches!(u, DuoRdWorkUnitStatusV1::Completed { .. }))
            .count() as u64;
        let m = charter_ro.principals.len() as u64;
        let closure_steps = (completed_units * 2 + m * 3 + 5).min(RD_FAST_CLOSURE_TRANSITIONS);
        if charter_ro.closure_transitions_remaining < closure_steps {
            return Err(DuoRdContractErrorV1::ClosureHoldExhausted);
        }
        let cl_data_fee = closure_steps * RD_TWO_INVOKE_DATA_PER_TRANSITION;
        let cl_elec_fee = closure_steps * RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION;

        let op_data_refund = charter_ro.operational_data_hold - op_data_fee;
        let op_elec_refund = charter_ro.operational_electricity_hold - op_elec_fee;
        let cl_data_refund = charter_ro.closure_data_hold - cl_data_fee;
        let cl_elec_refund = charter_ro.closure_electricity_hold - cl_elec_fee;

        let total_data_refund = op_data_refund
            .checked_add(cl_data_refund)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let total_elec_refund = op_elec_refund
            .checked_add(cl_elec_refund)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let payer_id = charter_ro.payer_id.clone();
        let payer_ro = self
            .payer_balances
            .get(&payer_id)
            .ok_or(DuoRdContractErrorV1::InsufficientPayerHoldBalance)?;
        let new_payer_data = payer_ro
            .data
            .checked_add(total_data_refund)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let new_payer_elec = payer_ro
            .electricity
            .checked_add(total_elec_refund)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let next_data_spent = self
            .total_data_fee_spent
            .checked_add(op_data_fee)
            .and_then(|v| v.checked_add(cl_data_fee))
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let next_elec_spent = self
            .total_electricity_fee_spent
            .checked_add(op_elec_fee)
            .and_then(|v| v.checked_add(cl_elec_fee))
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;

        let charter = self
            .charters
            .get_mut(charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        if let Some(signer) = finalizing_cosigner {
            charter.cosigned_principals.insert(signer.to_string());
            charter.finalizing_cosigner_id = Some(signer.to_string());
        }
        charter.operational_transitions_remaining = 0;
        charter.operational_data_hold = 0;
        charter.operational_electricity_hold = 0;
        charter.closure_transitions_remaining = 0;
        charter.closure_data_hold = 0;
        charter.closure_electricity_hold = 0;
        charter.phase = if emit_handoff_ready {
            DuoRdCharterPhaseV1::ClosedHandoffReady
        } else {
            DuoRdCharterPhaseV1::ClosedHandoffBlocked
        };

        let catalog_digest = charter.catalog_digest.clone().unwrap_or_default();
        let lineage_id = charter.lineage_id.clone();
        let maybe_allocation = if emit_handoff_ready {
            let weights = charter.template.weights_bps();
            let slots = charter
                .principals
                .iter()
                .enumerate()
                .map(|(idx, p)| DuoRdBenefitSlotV1 {
                    slot_index: idx as u8,
                    initial_principal_id: p.clone(),
                    current_holder_id: p.clone(),
                    share_bps: weights[idx],
                })
                .collect();
            Some(RdAllocationSourceV1 {
                charter_id: charter.charter_id.clone(),
                lineage_id: lineage_id.clone(),
                preset_id: charter.preset_id.clone(),
                terms_digest: charter.terms_digest.clone(),
                catalog_digest: catalog_digest.clone(),
                notice_tick_n,
                handoff_ready_at_tick: current_tick,
                slots,
                rights_revision: 1,
                handoff_ready: true,
                jury_panel_locked: false,
            })
        } else {
            None
        };
        let archive = CompactClosedEpochArchiveV1 {
            charter_id: charter.charter_id.clone(),
            lineage_id: lineage_id.clone(),
            epoch: DUO_RD_FIXED_EPOCH,
            catalog_digest,
            closure_transitions_spent: closure_steps,
            operational_data_refunded: op_data_refund,
            operational_electricity_refunded: op_elec_refund,
            closure_data_refunded: cl_data_refund,
            closure_electricity_refunded: cl_elec_refund,
            archived_at_tick: current_tick,
        };

        if let Some(payer) = self.payer_balances.get_mut(&payer_id) {
            payer.data = new_payer_data;
            payer.electricity = new_payer_elec;
        }
        self.total_data_fee_spent = next_data_spent;
        self.total_electricity_fee_spent = next_elec_spent;
        self.closed_epoch_archives
            .insert(charter_id.to_string(), archive);
        if let Some(ref allocation) = maybe_allocation {
            self.allocated_lineages
                .insert(lineage_id, charter_id.to_string());
            self.initial_handoff_sources
                .insert(charter_id.to_string(), allocation.clone());
            self.allocation_sources
                .insert(charter_id.to_string(), allocation.clone());
        }
        Ok(maybe_allocation)
    }

    /// Registers an `[N, C)` objection ONLY if `rd_dispute_escalation_hold` is locked in the same transaction.
    pub fn register_duo_rd_dispute_case_v1(
        &mut self,
        input: RegisterDuoRdDisputeInputV1,
    ) -> Result<DuoRdAttributionCaseV1, DuoRdContractErrorV1> {
        self.ensure_active()?;
        let fp = semantic_fingerprint(&input);
        if let Some((saved_fp, saved_case)) = self.dispute_case_receipts.get(&input.case_id) {
            if saved_fp == &fp {
                return Ok(saved_case.clone());
            }
            return Err(DuoRdContractErrorV1::SemanticConflict);
        }
        if input.case_id.trim().is_empty() || input.reason_digest.trim().is_empty() {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        let quote =
            DuoDisputeEscalationHoldQuoteV1::from_transitions(input.escalation_transitions)?;
        let charter_ro = self
            .charters
            .get(&input.charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        if charter_ro.phase != DuoRdCharterPhaseV1::NoticeWindowOpen {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        let (Some(n), Some(c)) = (charter_ro.notice_tick_n, charter_ro.close_deadline_c) else {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        };
        if input.registered_at_tick < n || input.registered_at_tick >= c {
            return Err(DuoRdContractErrorV1::NoticeWindowClosedOrNotStarted);
        }
        if !charter_ro
            .principals
            .iter()
            .any(|p| p == &input.challenger_principal_id)
        {
            return Err(DuoRdContractErrorV1::InvalidPrincipalRoster);
        }

        let payer = self
            .payer_balances
            .get_mut(&input.escalation_payer_id)
            .ok_or(DuoRdContractErrorV1::DisputeEscalationHoldInsufficient)?;
        if payer.data < quote.data_hold || payer.electricity < quote.electricity_hold {
            return Err(DuoRdContractErrorV1::DisputeEscalationHoldInsufficient);
        }
        payer.data -= quote.data_hold;
        payer.electricity -= quote.electricity_hold;

        let charter = self
            .charters
            .get_mut(&input.charter_id)
            .ok_or(DuoRdContractErrorV1::InvalidCharterLifecycleState)?;
        charter.dispute_data_hold = quote.data_hold;
        charter.dispute_electricity_hold = quote.electricity_hold;
        charter.phase = DuoRdCharterPhaseV1::DisputeEscalated;

        let case = DuoRdAttributionCaseV1 {
            case_id: input.case_id.clone(),
            charter_id: input.charter_id.clone(),
            challenger_principal_id: input.challenger_principal_id,
            escalation_payer_id: input.escalation_payer_id,
            reason_digest: input.reason_digest,
            locked_data_hold: quote.data_hold,
            locked_electricity_hold: quote.electricity_hold,
            registered_at_tick: input.registered_at_tick,
            jury_panel_draw_pending: true,
        };
        self.dispute_cases.insert(input.charter_id, case.clone());
        self.dispute_case_receipts
            .insert(input.case_id, (fp, case.clone()));
        Ok(case)
    }

    /// Mints an immutable `BlueprintEditionV1` (`0..=1000` bps) from a `handoff_ready` allocation source.
    pub fn issue_blueprint_edition_v1(
        &mut self,
        input: IssueBlueprintEditionInputV1,
    ) -> Result<BlueprintEditionV1, DuoRdContractErrorV1> {
        self.ensure_active()?;
        let fp = semantic_fingerprint(&input);
        if let Some((saved_fp, saved_ed)) = self.blueprint_request_receipts.get(&input.request_id) {
            if saved_fp == &fp {
                return Ok(saved_ed.clone());
            }
            return Err(DuoRdContractErrorV1::SemanticConflict);
        }
        if input.request_id.trim().is_empty() || input.admitted_recipe_id.trim().is_empty() {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        let effective_cap = input
            .profile_max_discount_bps
            .min(MAX_BLUEPRINT_EFFICIENCY_DISCOUNT_BPS);
        if input.profile_max_discount_bps > MAX_BLUEPRINT_EFFICIENCY_DISCOUNT_BPS
            || input.requested_discount_bps > effective_cap
        {
            return Err(DuoRdContractErrorV1::BlueprintDiscountExceedsCap {
                requested_bps: input
                    .requested_discount_bps
                    .max(input.profile_max_discount_bps),
                max_bps: effective_cap,
            });
        }
        let Some(allocation) = self.allocation_sources.get(&input.charter_id) else {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        };
        if !allocation.handoff_ready || allocation.lineage_id != input.lineage_id {
            return Err(DuoRdContractErrorV1::InvalidCharterLifecycleState);
        }
        if self.blueprint_editions.contains_key(&input.lineage_id) {
            return Err(DuoRdContractErrorV1::SemanticConflict);
        }

        let next_serial = self
            .next_blueprint_edition_serial
            .checked_add(1)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let co_authors = allocation
            .slots
            .iter()
            .map(|s| s.initial_principal_id.clone())
            .collect();
        let edition = BlueprintEditionV1 {
            charter_id: input.charter_id,
            lineage_id: input.lineage_id.clone(),
            co_author_principals: co_authors,
            efficiency_discount_bps: input.requested_discount_bps,
            edition_serial: next_serial,
        };
        self.next_blueprint_edition_serial = next_serial;
        self.blueprint_editions
            .insert(input.lineage_id, edition.clone());
        self.blueprint_request_receipts
            .insert(input.request_id, (fp, edition.clone()));
        Ok(edition)
    }

    /// Commits an unpaid whole-slot RD share transfer (`consideration_oc > 0 -> unsupported_paid_transfer_v1`).
    pub fn commit_rd_slot_transfer_v1(
        &mut self,
        input: CommitRdSlotTransferInputV1,
    ) -> Result<RdAllocationSourceV1, DuoRdContractErrorV1> {
        self.ensure_active()?;
        preflight_rd_share_transfer_consideration_v1(input.consideration_oc)?;
        let fp = semantic_fingerprint(&input);
        if let Some((saved_fp, saved_alloc)) = self.slot_transfer_receipts.get(&input.request_id) {
            if saved_fp == &fp {
                return Ok(saved_alloc.clone());
            }
            return Err(DuoRdContractErrorV1::SemanticConflict);
        }
        let recipient = input.recipient_principal_id.trim();
        if input.request_id.trim().is_empty()
            || recipient.is_empty()
            || recipient != input.recipient_principal_id
        {
            return Err(DuoRdContractErrorV1::InvalidSlotTransferRequest);
        }
        let Some(alloc) = self.allocation_sources.get_mut(&input.charter_id) else {
            return Err(DuoRdContractErrorV1::InvalidSlotTransferRequest);
        };
        if !alloc.handoff_ready || alloc.rights_revision != input.expected_rights_revision {
            return Err(DuoRdContractErrorV1::InvalidSlotTransferRequest);
        }
        if alloc
            .slots
            .iter()
            .any(|s| s.current_holder_id == input.recipient_principal_id)
        {
            return Err(DuoRdContractErrorV1::InvalidSlotTransferRequest);
        }
        let Some(slot) = alloc
            .slots
            .iter_mut()
            .find(|s| s.slot_index == input.slot_index)
        else {
            return Err(DuoRdContractErrorV1::InvalidSlotTransferRequest);
        };
        if slot.current_holder_id != input.current_holder_id {
            return Err(DuoRdContractErrorV1::InvalidSlotTransferRequest);
        }
        let next_rev = alloc
            .rights_revision
            .checked_add(1)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        slot.current_holder_id = input.recipient_principal_id;
        alloc.rights_revision = next_rev;
        let snapshot = alloc.clone();
        self.slot_transfer_receipts
            .insert(input.request_id, (fp, snapshot.clone()));
        Ok(snapshot)
    }
}

fn all_completed_sources_verified(units: &[DuoRdWorkUnitStatusV1]) -> bool {
    let mut completed_count = 0usize;
    for unit in units {
        if let DuoRdWorkUnitStatusV1::Completed {
            source_verified, ..
        } = unit
        {
            if !*source_verified {
                return false;
            }
            completed_count += 1;
        }
    }
    completed_count > 0
}
