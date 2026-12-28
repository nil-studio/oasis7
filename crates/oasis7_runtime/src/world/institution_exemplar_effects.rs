use super::*;

pub(super) fn subject_identifier(subject: &CapabilitySubject) -> &str {
    match subject {
        CapabilitySubject::Agent { agent_id, .. } => agent_id.as_str(),
        CapabilitySubject::Module { module_id, .. } => module_id.as_str(),
        CapabilitySubject::System { system_id, .. } => system_id.as_str(),
    }
}

pub(super) fn validate_outer_operation_binding(
    op_key: &CommandOperationKeyV1,
    grant: &CapabilityGrantV2,
    catalog: &CapabilityCatalogSnapshot,
    resp: &AgentCommandResponse,
) -> Result<(), WorldError> {
    if resp.audience.target_kind != "module_instance" {
        return Err(InstitutionEscrowError::target_missing("audience kind").into_world_error());
    }
    let Some(resp_inst) = resp.audience.target_id.as_deref() else {
        return Err(InstitutionEscrowError::target_missing("audience target_id").into_world_error());
    };
    let exp = Some(op_key.instance_id.as_str());
    if resp_inst != op_key.instance_id
        || grant.audience.target_kind != "module_instance"
        || grant.audience.target_id.as_deref() != exp
        || catalog.audience.target_kind != "module_instance"
        || catalog.audience.target_id.as_deref() != exp
    {
        return Err(InstitutionEscrowError::target_mismatch("audience target").into_world_error());
    }
    if op_key.world_id != grant.audience.world_id
        || op_key.grant_id != grant.grant_id
        || op_key.subject_id != subject_identifier(&grant.subject)
    {
        return Err(deny("operation_key mismatches authenticated grant"));
    }
    Ok(())
}

impl TrustedCommandStage<'_> {
    pub(super) fn stage_institution_escrow_settlement(
        &mut self,
        updated_agents: BTreeMap<String, AgentCell>,
        updated_slots: BTreeMap<EscrowHoldKeyV1, EscrowSlotRecordV1>,
    ) {
        self.agent_updates.extend(updated_agents);
        self.escrow_holds_updates.extend(updated_slots);
    }

    pub(super) fn record_staged_institution_settlement(
        &mut self,
        receipt: InstitutionExecutionReceiptV1,
        escrow_updates: Vec<EscrowSlotRecordV1>,
        agent_escrow_deltas: Vec<AgentEscrowResourceDeltaV1>,
    ) -> Result<(), WorldError> {
        let auth_event = InstitutionJournalEventV1::CommandSettled {
            receipt: Box::new(receipt.clone()),
            escrow_updates,
            agent_escrow_deltas,
        }
        .to_capability_authorization_event()
        .map_err(|e| e.into_world_error())?;
        self.append_event(WorldEventBody::CapabilityAuthorization(auth_event))?;
        self.institution_execution_receipt_updates
            .insert(receipt.operation_key.clone(), receipt);
        Ok(())
    }

    pub(super) fn staged_runtime_resource_fees(&self) -> BTreeMap<ResourceKind, i64> {
        let mut fees = BTreeMap::new();
        for event in &self.events {
            if let WorldEventBody::ModuleRuntimeCharged(c) = &event.body {
                for (k, v) in [
                    (c.compute_fee_kind, c.compute_fee_amount),
                    (c.electricity_fee_kind, c.electricity_fee_amount),
                ] {
                    if v > 0 {
                        *fees.entry(k).or_insert(0) += v;
                    }
                }
            }
        }
        fees
    }
}

impl World {
    pub(super) fn collect_institution_effects(
        &self,
        manifest: &ModuleManifest,
        response: &AgentCommandResponse,
        effects: &[ModuleEffectIntent],
    ) -> Result<CollectedInstitutionEffects, WorldError> {
        let mut escrow_intents = Vec::new();
        let mut storm_receipt_intents = Vec::new();
        let mut outbox_payloads = Vec::new();
        for effect in effects {
            self.verify_institution_effect_capability(manifest, response, effect)?;
            match effect.kind.as_str() {
                EFFECT_KIND_ESCROW_HOLD_V1 => {
                    let normalized = normalize_escrow_intent_params(&effect.params);
                    let parsed: EscrowHoldEffectIntentV1 = serde_json::from_value(normalized)
                        .map_err(|e| {
                            InstitutionEscrowError::codec(format!("escrow intent: {e}"))
                                .into_world_error()
                        })?;
                    if Some(parsed.cap_slot.as_str()) != effect.cap_slot.as_deref() {
                        return Err(deny(
                            "escrow intent cap_slot mismatches outer effect cap_slot",
                        ));
                    }
                    escrow_intents.push(parsed);
                }
                EFFECT_KIND_STORM_RECEIPT_VERIFY_V1 => {
                    let parsed: StormReceiptVerifyEffectIntentV1 =
                        serde_json::from_value(effect.params.clone()).map_err(|e| {
                            InstitutionEscrowError::codec(format!("storm receipt intent: {e}"))
                                .into_world_error()
                        })?;
                    if Some(parsed.cap_slot.as_str()) != effect.cap_slot.as_deref() {
                        return Err(deny(
                            "storm receipt intent cap_slot mismatches outer effect cap_slot",
                        ));
                    }
                    storm_receipt_intents.push(parsed);
                }
                EFFECT_KIND_OUTBOX_NOTICE_V1 => {
                    let cbor = to_canonical_cbor(&effect.params)?;
                    outbox_payloads.push((blake3::hash(&cbor).to_hex().to_string(), cbor));
                }
                other => return Err(deny(format!("unsupported SC-32 effect `{other}`"))),
            }
        }
        Ok((escrow_intents, storm_receipt_intents, outbox_payloads))
    }

    fn verify_institution_effect_capability(
        &self,
        manifest: &ModuleManifest,
        response: &AgentCommandResponse,
        effect: &ModuleEffectIntent,
    ) -> Result<(), WorldError> {
        let Some(slot) = effect.cap_slot.as_deref() else {
            return Err(deny("institution effect must bind an explicit cap_slot"));
        };
        let bound_cap = manifest
            .abi_contract
            .cap_slots
            .get(slot)
            .ok_or_else(|| deny("institution effect cap_slot unbound"))?;
        if (!effect.cap_ref.trim().is_empty() && &effect.cap_ref != bound_cap)
            || !manifest.required_caps.iter().any(|c| c == bound_cap)
            || bound_cap != &effect.kind
        {
            return Err(deny("institution effect cap_slot binding mismatch"));
        }
        if self.capability_grants_v2.keys().any(|gid| {
            self.verify_institution_effect_grant(gid, manifest, response, effect)
                .is_ok()
        }) {
            Ok(())
        } else {
            Err(deny(format!(
                "no live CapabilityGrantV2 authorizes `{}`",
                effect.kind
            )))
        }
    }

    pub(super) fn commit_institution_capability_audit(
        &self,
        staged: &mut TrustedCommandStage<'_>,
        args: CapabilityCommitAuditArgs<'_>,
    ) -> Result<PreparedCapabilityAuthorizationProjection, WorldError> {
        let state_hash_after = staged.state_hash()?;
        let finality_block_hash = self
            .capability_revocation_state
            .authority_records
            .get(&args.grant.issuer.issuer_id)
            .map(|r| r.finality_block_hash.clone());
        let auth_receipt = CapabilityAuthorizationAuditReceipt {
            receipt_id: args.authorization_receipt_id.clone(),
            root_receipt_id: None,
            grant_id: Some(args.grant.grant_id.clone()),
            subject: serde_json::to_value(&args.grant.subject)?,
            presenter: Some(serde_json::to_value(&args.response.presenter)?),
            audience: serde_json::to_value(&args.grant.audience)?,
            scope_hash: capability_scope_hash(&args.grant.scope)
                .map_err(|e| deny(format!("scope hash: {e}")))?,
            module_id: Some(args.manifest.module_id.clone()),
            module_version: Some(args.manifest.version.clone()),
            manifest_hash: Some(
                canonical_hash(args.manifest).map_err(|e| deny(format!("manifest hash: {e}")))?,
            ),
            catalog_snapshot_id: Some(args.catalog_snapshot_id),
            response_nonce: Some(args.response.response_nonce),
            authorization_nonce_key_hash: Some(args.nonce_key_hash.clone()),
            decision: "accepted".into(),
            denial_code: None,
            budget_before: args.budget_before,
            budget_after: Some(args.budget_after),
            world_head_before: args.world_head_before,
            world_head_after: Some(staged.next_event_id()),
            branch_id: args.grant.audience.branch_id.clone(),
            finality_epoch: args.grant.audience.finality_epoch,
            finality_block_hash,
            finality_status: "verified".into(),
            state_hash_before: args.state_hash_before,
            state_hash_after: Some(state_hash_after),
            committed_effect_receipt_id: None,
            committed_effect_receipt_ids: BTreeSet::new(),
            canonical_request_hash: args.request_hash.clone(),
            canonical_result_hash: args.result_hash.clone(),
        };
        let nonce_record = CapabilityAuthorizationNonceRecord {
            request_hash: args.request_hash,
            outcome_hash: args.result_hash,
            committed_receipt_id: Some(args.authorization_receipt_id),
            state: "committed".into(),
        };
        let links: BTreeMap<String, CapabilityEffectReceiptLink> = BTreeMap::new();
        let mut grants = self.capability_grants_v2.clone();
        grants.insert(
            args.grant.grant_id.clone(),
            serde_json::to_value(&args.grant)?,
        );
        let mut nonces = self.capability_nonce_records.clone();
        nonces.insert(args.nonce_key_hash.clone(), nonce_record.clone());
        let mut receipts = self.capability_authorization_receipts.clone();
        receipts.insert(auth_receipt.receipt_id.clone(), auth_receipt.clone());
        let mut budgets = self.capability_budget_accounts.clone();
        budgets.insert(args.budget_key.clone(), args.budget_account.clone());
        let effect_links = self.capability_effect_receipt_links.clone();

        self.validate_projected_command_commit(
            &args.budget_key,
            args.budget_before,
            args.budget_before_spent,
            &auth_receipt,
            &args.budget_account,
            &args.grant,
            &args.nonce_key_hash,
            &nonce_record,
            &links,
            staged,
            None,
        )?;
        let capability_authorization_root = self
            .compute_capability_authorization_root_with_full_projection(
                &grants,
                &self.capability_revocation_state,
                &self.capability_invocation_contexts,
                &budgets,
                &nonces,
                &receipts,
                &effect_links,
            )?;
        staged.append_event(WorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::CommandCommitted {
                budget_key: args.budget_key,
                budget_before_remaining_units: args.budget_before,
                budget_before_spent_units: args.budget_before_spent,
                state_hash_before: auth_receipt.state_hash_before.clone(),
                receipt_hash:
                    super::super::capability_authorization_events::authorization_receipt_hash(
                        &auth_receipt,
                    )?,
                budget_account: args.budget_account,
                grant: args.grant,
                nonce_key: args.nonce_key_hash,
                nonce_record,
                receipt: auth_receipt,
                effect_receipt_links: links,
            },
        ))?;
        Ok(PreparedCapabilityAuthorizationProjection {
            capability_grants_v2: grants,
            capability_nonce_records: nonces,
            capability_authorization_receipts: receipts,
            capability_budget_accounts: budgets,
            capability_effect_receipt_links: effect_links,
            capability_invocation_contexts: None,
            capability_authorization_root,
        })
    }
}

fn normalize_escrow_intent_params(params: &JsonValue) -> JsonValue {
    let mut normalized = params.clone();
    if let Some(legs) = normalized.get_mut("legs").and_then(JsonValue::as_array_mut) {
        for leg in legs {
            if let Some(kind) = leg.get_mut("resource_kind") {
                match kind.as_str() {
                    Some("Electricity") => *kind = JsonValue::String("electricity".to_string()),
                    Some("Data") => *kind = JsonValue::String("data".to_string()),
                    _ => {}
                }
            }
        }
    }
    normalized
}

pub(super) type OutboxNoticePayload = (String, Vec<u8>);
pub(super) type CollectedInstitutionEffects = (
    Vec<EscrowHoldEffectIntentV1>,
    Vec<StormReceiptVerifyEffectIntentV1>,
    Vec<OutboxNoticePayload>,
);

pub(super) struct CapabilityCommitAuditArgs<'a> {
    pub(super) authorization_receipt_id: String,
    pub(super) grant: CapabilityGrantV2,
    pub(super) catalog_snapshot_id: String,
    pub(super) response: AgentCommandResponse,
    pub(super) manifest: &'a ModuleManifest,
    pub(super) nonce_key_hash: String,
    pub(super) request_hash: String,
    pub(super) result_hash: String,
    pub(super) budget_key: String,
    pub(super) budget_before: i64,
    pub(super) budget_before_spent: i64,
    pub(super) budget_after: i64,
    pub(super) budget_account: CapabilityBudgetAccount,
    pub(super) world_head_before: u64,
    pub(super) state_hash_before: String,
}
