use super::*;

const MAX_RECEIVED_ATTEMPTS: usize = 16;
const VOLATILE_RECEIVED_READONLY_GRACE_MS: u64 = 60_000;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct ParticipantStoredWireV1 {
    identity_instance_epoch: DecimalU64,
    valid_until_tick: DecimalU64,
    received_at_unix_ms: u64,
    correlation: RequestCorrelation,
    lookup: AuthenticatedLookup,
}

fn stored_admission_still_valid(
    stored: &ParticipantStoredWireV1,
    fresh: &SignedReadRequest<GameParticipantAdmissionV1>,
) -> bool {
    let WorldServicePayloadV1::GameParticipantRegister {
        admission: saved, ..
    } = &stored.lookup.original
    else {
        return false;
    };
    let old = &saved.request;
    let cur = &fresh.request;
    cur.valid_from_tick.0 <= old.valid_until_tick.0
        && cur.branch_id == old.branch_id
        && cur.reorg_epoch == old.reorg_epoch
        && cur.policy_generation == old.policy_generation
}

fn unknown_participant_progress(operation: &str, account_id: &str) -> ParticipantProgress {
    ParticipantProgress {
        stage: "participant_binding".into(),
        state: "unknown".into(),
        operation_id: operation.into(),
        account_id: account_id.into(),
        agent_id: None,
        next_action: "query_original".into(),
    }
}

fn pending_participant_progress(operation: &str, account_id: &str) -> ParticipantProgress {
    ParticipantProgress {
        stage: "participant_binding".into(),
        state: "pending".into(),
        operation_id: operation.into(),
        account_id: account_id.into(),
        agent_id: None,
        next_action: "query_original".into(),
    }
}

impl ParticipantClient {
    fn ensure_business_original(
        &self,
        operation: &str,
        login_operation: &str,
    ) -> Result<SignedReadRequest<GameParticipantRegisterV1>, EntryOwnerError> {
        validate_operation(operation)?;
        let session = self
            .identity
            .store
            .read_original::<IdentitySession>(
                &self.identity.scope,
                login_operation,
                "login-session",
            )?
            .ok_or_else(|| {
                EntryOwnerError::AuthenticationRequired(
                    "action_required: explicit fresh identity login".into(),
                )
            })?;
        let request = GameParticipantRegisterV1 {
            api_rev: 1,
            client_operation_id: operation.into(),
            identity_namespace: GameIdentityNamespaceV1 {
                service_id: self.config.identity.identity_service_id.clone(),
                environment_id: self.config.identity.environment_id.clone(),
                instance_epoch: self.config.identity_instance_epoch,
            },
            account_id: session.account_id,
            world_id: self.config.world.world_id.clone(),
            genesis_digest: self.config.world.genesis_digest.clone(),
            owner_public_key: hex::encode(self.key.verifying_key().to_bytes()),
            owner_key_version: DecimalU64(1),
        };
        request.validate()?;
        if let Some(old) = self
            .owner
            .read_original::<SignedReadRequest<GameParticipantRegisterV1>>(
                &self.scope,
                operation,
                "participant-business-original",
            )?
        {
            let mut expected = request.clone();
            expected.identity_namespace.instance_epoch =
                old.request.identity_namespace.instance_epoch;
            if old.request != expected
                || old.subject_public_key != request.owner_public_key
                || old.request.identity_namespace.instance_epoch.0
                    > self.config.identity_instance_epoch.0
            {
                return Err("participant original content conflict".into());
            }
            ws::private_goal::verify_owner_signature_strict(
                GAME_PARTICIPANT_REGISTER_DOMAIN,
                &old.request,
                &old.subject_public_key,
                &old.signature_hex,
            )?;
            Ok(old)
        } else {
            let private = zeroize::Zeroizing::new(hex::encode(self.key.to_bytes()));
            let signed =
                ws::sign_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, request, &private)?;
            let winner: SignedReadRequest<GameParticipantRegisterV1> = self.owner.put_original(
                &self.scope,
                operation,
                "participant-business-original",
                &signed,
            )?;
            if winner != signed {
                return Err("participant original content conflict".into());
            }
            Ok(winner)
        }
    }

    fn verify_stored_wire(
        &self,
        owner: &SignedReadRequest<GameParticipantRegisterV1>,
        stored: &ParticipantStoredWireV1,
    ) -> Result<(), EntryOwnerError> {
        let WorldServicePayloadV1::GameParticipantRegister {
            owner: saved_owner,
            admission: saved_admission,
        } = &stored.lookup.original
        else {
            return Err("participant stored lookup payload mismatch".into());
        };
        let derived = oasis7_client_api::world_service_correlation::derive_correlation(
            self.config.world.clone(),
            &stored.lookup.original,
        )?;
        if saved_owner != owner
            || stored.identity_instance_epoch != self.config.identity_instance_epoch
            || saved_admission.request.valid_until_tick != stored.valid_until_tick
            || derived != stored.correlation
            || stored.lookup.request.key != stored.correlation.key
        {
            return Err("participant stored lookup binding mismatch".into());
        }
        Ok(())
    }

    fn settled_progress(
        &self,
        operation: &str,
        r: &GameParticipantRegisterV1,
    ) -> Result<Option<ParticipantProgress>, EntryOwnerError> {
        let Some(settled) = self.owner.read_original::<GameParticipantReceiptV1>(
            &self.scope,
            operation,
            "participant-settlement",
        )?
        else {
            return Ok(None);
        };
        self.validate_participant_receipt(r, &self.config.world, &settled)?;
        Ok(Some(ParticipantProgress {
            stage: "participant_binding".into(),
            state: "pending".into(),
            operation_id: operation.into(),
            account_id: r.account_id.clone(),
            agent_id: Some(settled.agent_id),
            next_action: "verify_canonical_owner_view".into(),
        }))
    }

    fn active_received_attempt(
        &self,
        operation: &str,
        owner: &SignedReadRequest<GameParticipantRegisterV1>,
    ) -> Result<(Option<(usize, ParticipantStoredWireV1)>, usize), EntryOwnerError> {
        for slot in 0..MAX_RECEIVED_ATTEMPTS {
            let stage = format!("participant-received-attempt-{slot}");
            let Some(received) = self.owner.read_original::<ParticipantStoredWireV1>(
                &self.scope,
                operation,
                &stage,
            )?
            else {
                return Ok((None, slot));
            };
            let expired_stage = format!("participant-expired-attempt-{slot}");
            let is_expired =
                self.owner
                    .read_original::<bool>(&self.scope, operation, &expired_stage)?
                    == Some(true);
            if is_expired || received.identity_instance_epoch != self.config.identity_instance_epoch
            {
                continue;
            }
            self.verify_stored_wire(owner, &received)?;
            return Ok((Some((slot, received)), slot + 1));
        }
        Err("participant volatile recovery attempts exhausted; inspect world finality".into())
    }

    fn record_received_attempt(
        &self,
        operation: &str,
        slot: usize,
        wire: &ParticipantStoredWireV1,
    ) -> Result<(), EntryOwnerError> {
        if slot >= MAX_RECEIVED_ATTEMPTS {
            return Err(
                "participant volatile recovery attempts exhausted; inspect world finality".into(),
            );
        }
        let stage = format!("participant-received-attempt-{slot}");
        let _ = self
            .owner
            .put_original(&self.scope, operation, &stage, wire)?;
        Ok(())
    }

    fn mark_received_attempt_expired(
        &self,
        operation: &str,
        slot: usize,
    ) -> Result<(), EntryOwnerError> {
        let stage = format!("participant-expired-attempt-{slot}");
        let _ = self
            .owner
            .put_original(&self.scope, operation, &stage, &true)?;
        Ok(())
    }

    fn fetch_verified_admission(
        &self,
        login_operation: &str,
        owner: &SignedReadRequest<GameParticipantRegisterV1>,
    ) -> Result<(bool, SignedReadRequest<GameParticipantAdmissionV1>), EntryOwnerError> {
        let reply = self.authorized_call_detailed(
            login_operation,
            "/participant/authorize",
            &serde_json::to_value(owner).map_err(|_| "participant original encoding failed")?,
        )?;
        if reply["phase"] != "participant_authorized" {
            return Err("participant authorization unavailable".into());
        }
        let registration_enabled = reply["new_registration_enabled"]
            .as_bool()
            .ok_or("participant policy availability missing")?;
        let admission: SignedReadRequest<GameParticipantAdmissionV1> =
            serde_json::from_value(reply["admission"].clone())
                .map_err(|_| EntryOwnerError::Receipt("participant admission malformed".into()))?;
        let a = &admission.request;
        let r = &owner.request;
        if a.identity_namespace.service_id != r.identity_namespace.service_id
            || a.identity_namespace.environment_id != r.identity_namespace.environment_id
            || a.identity_namespace.instance_epoch != self.config.identity_instance_epoch
            || a.account_id != r.account_id
            || a.world_id != r.world_id
            || a.genesis_digest != r.genesis_digest
            || a.owner_public_key != r.owner_public_key
            || a.business_digest
                != oasis7_client_api::world_service_correlation::participant_business_digest(r)?
        {
            return Err(EntryOwnerError::Receipt(
                "participant authorization binding mismatch".into(),
            ));
        }
        oasis7_client_api::world_service::private_goal::verify_owner_signature_strict(
            GAME_PARTICIPANT_ADMISSION_DOMAIN,
            a,
            &admission.subject_public_key,
            &admission.signature_hex,
        )
        .map_err(EntryOwnerError::Receipt)?;
        Ok((registration_enabled, admission))
    }

    fn build_attempt_wire(
        &self,
        operation: &str,
        owner: &SignedReadRequest<GameParticipantRegisterV1>,
        admission: SignedReadRequest<GameParticipantAdmissionV1>,
    ) -> Result<
        (
            ParticipantStoredWireV1,
            SubmitIntentRequest<WorldServicePayloadV1>,
        ),
        EntryOwnerError,
    > {
        let valid_until_tick = admission.request.valid_until_tick;
        let payload = WorldServicePayloadV1::GameParticipantRegister {
            owner: owner.clone(),
            admission,
        };
        let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
            self.config.world.clone(),
            &payload,
        )?;
        let stage = format!(
            "participant-attempt-{}",
            ws::request_digest("admission-original", &payload)?.trim_start_matches("blake3:")
        );
        let original: WorldServicePayloadV1 =
            self.owner
                .put_original(&self.scope, operation, &stage, &payload)?;
        if original != payload {
            return Err("participant transport original conflict".into());
        }
        let lookup = AuthenticatedLookup {
            request: LookupIntentRequest {
                contract_version: 1,
                key: correlation.key.clone(),
            },
            original: payload.clone(),
        };
        let submit = SubmitIntentRequest {
            contract_version: 1,
            correlation: correlation.clone(),
            deadline_unix_ms: None,
            signed_payload: payload,
        };
        let originals: (
            AuthenticatedLookup,
            SubmitIntentRequest<WorldServicePayloadV1>,
        ) = self.owner.put_original(
            &self.scope,
            operation,
            &format!("wire-{}", stage),
            &(lookup, submit),
        )?;
        let stored_wire = ParticipantStoredWireV1 {
            identity_instance_epoch: self.config.identity_instance_epoch,
            valid_until_tick,
            received_at_unix_ms: 0,
            correlation,
            lookup: originals.0,
        };
        Ok((stored_wire, originals.1))
    }

    /// Read-only participant recovery for an already-authorized original.
    /// Never calls `/participant/submit`; only refreshes `/participant/authorize`
    /// if the retained read admission window has expired on `/participant/lookup`.
    pub fn query_original(
        &self,
        operation: &str,
        login_operation: &str,
    ) -> Result<ParticipantProgress, String> {
        self.query_original_detailed(operation, login_operation)
            .map_err(EntryOwnerError::into_message)
    }

    #[doc(hidden)]
    pub fn query_original_detailed(
        &self,
        operation: &str,
        login_operation: &str,
    ) -> Result<ParticipantProgress, EntryOwnerError> {
        let owner = self.ensure_business_original(operation, login_operation)?;
        let r = &owner.request;
        if let Some(settled) = self.settled_progress(operation, r)? {
            return Ok(settled);
        }
        let (active_received, next_received_slot) =
            self.active_received_attempt(operation, &owner)?;
        if let Some((slot, received)) = active_received {
            match self.world_call_detailed(
                login_operation,
                "/participant/lookup",
                LOOKUP_PATH,
                &received.lookup,
                &received.correlation,
            ) {
                Ok(observed) => {
                    if matches!(observed.outcome, IntentOutcome::Expired) {
                        self.mark_received_attempt_expired(operation, slot)?;
                        return Ok(unknown_participant_progress(operation, &r.account_id));
                    }
                    if matches!(observed.outcome, IntentOutcome::Unknown) {
                        return Ok(pending_participant_progress(operation, &r.account_id));
                    }
                    return self.progress_detailed(operation, r, &observed.outcome);
                }
                Err(err) if err.is_lookup_refresh_candidate() => {
                    let (_enabled, fresh_admission) =
                        self.fetch_verified_admission(login_operation, &owner)?;
                    let still_valid = stored_admission_still_valid(&received, &fresh_admission);
                    let (mut fresh_wire, _unused_submit) =
                        self.build_attempt_wire(operation, &owner, fresh_admission)?;
                    let fresh_observed = self.world_call_detailed(
                        login_operation,
                        "/participant/lookup",
                        LOOKUP_PATH,
                        &fresh_wire.lookup,
                        &fresh_wire.correlation,
                    )?;
                    match &fresh_observed.outcome {
                        IntentOutcome::Expired => {
                            self.mark_received_attempt_expired(operation, slot)?;
                            return Ok(unknown_participant_progress(operation, &r.account_id));
                        }
                        IntentOutcome::Unknown if still_valid => {
                            return Ok(pending_participant_progress(operation, &r.account_id));
                        }
                        IntentOutcome::Unknown => {
                            self.mark_received_attempt_expired(operation, slot)?;
                            return Ok(unknown_participant_progress(operation, &r.account_id));
                        }
                        IntentOutcome::Received { .. } => {
                            if !still_valid {
                                self.mark_received_attempt_expired(operation, slot)?;
                                fresh_wire.received_at_unix_ms = http::now_ms();
                                self.record_received_attempt(operation, slot + 1, &fresh_wire)?;
                            }
                            return self.progress_detailed(operation, r, &fresh_observed.outcome);
                        }
                        other => return self.progress_detailed(operation, r, other),
                    }
                }
                Err(err) => return Err(err),
            }
        }
        let first_stage = format!(
            "participant-first-wire-epoch-{}-slot-{next_received_slot}",
            self.config.identity_instance_epoch.0
        );
        let Some(first) = self.owner.read_original::<ParticipantStoredWireV1>(
            &self.scope,
            operation,
            &first_stage,
        )?
        else {
            return Ok(unknown_participant_progress(operation, &r.account_id));
        };
        self.verify_stored_wire(&owner, &first)?;
        match self.world_call_detailed(
            login_operation,
            "/participant/lookup",
            LOOKUP_PATH,
            &first.lookup,
            &first.correlation,
        ) {
            Ok(observed) => {
                if matches!(observed.outcome, IntentOutcome::Expired) {
                    self.record_received_attempt(operation, next_received_slot, &first)?;
                    self.mark_received_attempt_expired(operation, next_received_slot)?;
                    return Ok(unknown_participant_progress(operation, &r.account_id));
                }
                if matches!(observed.outcome, IntentOutcome::Received { .. }) {
                    let mut recorded = first;
                    recorded.received_at_unix_ms = http::now_ms();
                    self.record_received_attempt(operation, next_received_slot, &recorded)?;
                }
                self.progress_detailed(operation, r, &observed.outcome)
            }
            Err(err) if err.is_lookup_refresh_candidate() => {
                let (_enabled, fresh_admission) =
                    self.fetch_verified_admission(login_operation, &owner)?;
                let still_valid = stored_admission_still_valid(&first, &fresh_admission);
                let (mut fresh_wire, _unused_submit) =
                    self.build_attempt_wire(operation, &owner, fresh_admission)?;
                let fresh_observed = self.world_call_detailed(
                    login_operation,
                    "/participant/lookup",
                    LOOKUP_PATH,
                    &fresh_wire.lookup,
                    &fresh_wire.correlation,
                )?;
                if matches!(fresh_observed.outcome, IntentOutcome::Expired)
                    || (!still_valid && matches!(fresh_observed.outcome, IntentOutcome::Unknown))
                {
                    self.record_received_attempt(operation, next_received_slot, &first)?;
                    self.mark_received_attempt_expired(operation, next_received_slot)?;
                    return Ok(unknown_participant_progress(operation, &r.account_id));
                }
                if matches!(fresh_observed.outcome, IntentOutcome::Received { .. }) {
                    if still_valid {
                        let mut recorded = first;
                        recorded.received_at_unix_ms = http::now_ms();
                        self.record_received_attempt(operation, next_received_slot, &recorded)?;
                    } else {
                        self.record_received_attempt(operation, next_received_slot, &first)?;
                        self.mark_received_attempt_expired(operation, next_received_slot)?;
                        fresh_wire.received_at_unix_ms = http::now_ms();
                        self.record_received_attempt(
                            operation,
                            next_received_slot + 1,
                            &fresh_wire,
                        )?;
                    }
                }
                self.progress_detailed(operation, r, &fresh_observed.outcome)
            }
            Err(err) => Err(err),
        }
    }

    /// Creates one immutable business original before any possible submission.
    /// Every invocation queries its original key before an exact retry, and
    /// once `Received` is acknowledged, subsequent polls stay strictly read-only
    /// unless a signed service proof establishes the volatile admission window
    /// expired without committing.
    pub fn register(
        &self,
        operation: &str,
        login_operation: &str,
    ) -> Result<ParticipantProgress, String> {
        self.register_detailed(operation, login_operation)
            .map_err(EntryOwnerError::into_message)
    }

    #[doc(hidden)]
    pub fn register_detailed(
        &self,
        operation: &str,
        login_operation: &str,
    ) -> Result<ParticipantProgress, EntryOwnerError> {
        let owner = self.ensure_business_original(operation, login_operation)?;
        let r = &owner.request;
        if let Some(settled) = self.settled_progress(operation, r)? {
            return Ok(settled);
        }
        let (active_received, mut next_received_slot) =
            self.active_received_attempt(operation, &owner)?;
        let mut preverified_attempt: Option<(
            bool,
            ParticipantStoredWireV1,
            SubmitIntentRequest<WorldServicePayloadV1>,
        )> = None;
        let mut skip_post_authorize_lookup = false;

        if let Some((slot, received)) = active_received {
            match self.world_call_detailed(
                login_operation,
                "/participant/lookup",
                LOOKUP_PATH,
                &received.lookup,
                &received.correlation,
            ) {
                Ok(observed) => match &observed.outcome {
                    IntentOutcome::Expired => {
                        self.mark_received_attempt_expired(operation, slot)?;
                        next_received_slot = slot + 1;
                    }
                    IntentOutcome::Unknown => {
                        if http::now_ms()
                            < received
                                .received_at_unix_ms
                                .saturating_add(VOLATILE_RECEIVED_READONLY_GRACE_MS)
                        {
                            return Ok(pending_participant_progress(operation, &r.account_id));
                        }
                        let (enabled, fresh_admission) =
                            self.fetch_verified_admission(login_operation, &owner)?;
                        if stored_admission_still_valid(&received, &fresh_admission) {
                            return Ok(pending_participant_progress(operation, &r.account_id));
                        }
                        let (mut fresh_wire, fresh_submit) =
                            self.build_attempt_wire(operation, &owner, fresh_admission)?;
                        let rechecked = self.world_call_detailed(
                            login_operation,
                            "/participant/lookup",
                            LOOKUP_PATH,
                            &fresh_wire.lookup,
                            &fresh_wire.correlation,
                        )?;
                        if !matches!(
                            rechecked.outcome,
                            IntentOutcome::Unknown | IntentOutcome::Expired
                        ) {
                            if matches!(rechecked.outcome, IntentOutcome::Received { .. }) {
                                self.mark_received_attempt_expired(operation, slot)?;
                                fresh_wire.received_at_unix_ms = http::now_ms();
                                self.record_received_attempt(operation, slot + 1, &fresh_wire)?;
                            }
                            return self.progress_detailed(operation, r, &rechecked.outcome);
                        }
                        self.mark_received_attempt_expired(operation, slot)?;
                        next_received_slot = slot + 1;
                        preverified_attempt = Some((enabled, fresh_wire, fresh_submit));
                        skip_post_authorize_lookup = true;
                    }
                    other => return self.progress_detailed(operation, r, other),
                },
                Err(err) if err.is_lookup_refresh_candidate() => {
                    let (enabled, fresh_admission) =
                        self.fetch_verified_admission(login_operation, &owner)?;
                    let still_valid = stored_admission_still_valid(&received, &fresh_admission);
                    let (mut fresh_wire, fresh_submit) =
                        self.build_attempt_wire(operation, &owner, fresh_admission)?;
                    let fresh_observed = self.world_call_detailed(
                        login_operation,
                        "/participant/lookup",
                        LOOKUP_PATH,
                        &fresh_wire.lookup,
                        &fresh_wire.correlation,
                    )?;
                    match &fresh_observed.outcome {
                        IntentOutcome::Unknown if still_valid => {
                            return Ok(pending_participant_progress(operation, &r.account_id));
                        }
                        IntentOutcome::Unknown | IntentOutcome::Expired => {
                            self.mark_received_attempt_expired(operation, slot)?;
                            next_received_slot = slot + 1;
                            preverified_attempt = Some((enabled, fresh_wire, fresh_submit));
                            skip_post_authorize_lookup = true;
                        }
                        IntentOutcome::Received { .. } => {
                            if !still_valid {
                                self.mark_received_attempt_expired(operation, slot)?;
                                fresh_wire.received_at_unix_ms = http::now_ms();
                                self.record_received_attempt(operation, slot + 1, &fresh_wire)?;
                            }
                            return self.progress_detailed(operation, r, &fresh_observed.outcome);
                        }
                        other => return self.progress_detailed(operation, r, other),
                    }
                }
                Err(err) => return Err(err),
            }
        } else {
            while next_received_slot < MAX_RECEIVED_ATTEMPTS {
                let first_stage = format!(
                    "participant-first-wire-epoch-{}-slot-{next_received_slot}",
                    self.config.identity_instance_epoch.0
                );
                let Some(first) = self.owner.read_original::<ParticipantStoredWireV1>(
                    &self.scope,
                    operation,
                    &first_stage,
                )?
                else {
                    break;
                };
                self.verify_stored_wire(&owner, &first)?;
                match self.world_call_detailed(
                    login_operation,
                    "/participant/lookup",
                    LOOKUP_PATH,
                    &first.lookup,
                    &first.correlation,
                ) {
                    Ok(observed) => match &observed.outcome {
                        IntentOutcome::Expired => {
                            self.record_received_attempt(operation, next_received_slot, &first)?;
                            self.mark_received_attempt_expired(operation, next_received_slot)?;
                            next_received_slot += 1;
                        }
                        IntentOutcome::Unknown => {
                            skip_post_authorize_lookup = true;
                            break;
                        }
                        other => {
                            if matches!(observed.outcome, IntentOutcome::Received { .. }) {
                                let mut recorded = first;
                                recorded.received_at_unix_ms = http::now_ms();
                                self.record_received_attempt(
                                    operation,
                                    next_received_slot,
                                    &recorded,
                                )?;
                            }
                            return self.progress_detailed(operation, r, other);
                        }
                    },
                    Err(err) if err.is_lookup_refresh_candidate() => {
                        let (enabled, fresh_admission) =
                            self.fetch_verified_admission(login_operation, &owner)?;
                        let still_valid = stored_admission_still_valid(&first, &fresh_admission);
                        let (mut fresh_wire, fresh_submit) =
                            self.build_attempt_wire(operation, &owner, fresh_admission)?;
                        let fresh_observed = self.world_call_detailed(
                            login_operation,
                            "/participant/lookup",
                            LOOKUP_PATH,
                            &fresh_wire.lookup,
                            &fresh_wire.correlation,
                        )?;
                        match &fresh_observed.outcome {
                            IntentOutcome::Unknown | IntentOutcome::Expired => {
                                if !still_valid
                                    || matches!(fresh_observed.outcome, IntentOutcome::Expired)
                                {
                                    self.record_received_attempt(
                                        operation,
                                        next_received_slot,
                                        &first,
                                    )?;
                                    self.mark_received_attempt_expired(
                                        operation,
                                        next_received_slot,
                                    )?;
                                    next_received_slot += 1;
                                }
                                preverified_attempt = Some((enabled, fresh_wire, fresh_submit));
                                skip_post_authorize_lookup = true;
                                break;
                            }
                            IntentOutcome::Received { .. } => {
                                if still_valid {
                                    let mut recorded = first;
                                    recorded.received_at_unix_ms = http::now_ms();
                                    self.record_received_attempt(
                                        operation,
                                        next_received_slot,
                                        &recorded,
                                    )?;
                                } else {
                                    self.record_received_attempt(
                                        operation,
                                        next_received_slot,
                                        &first,
                                    )?;
                                    self.mark_received_attempt_expired(
                                        operation,
                                        next_received_slot,
                                    )?;
                                    fresh_wire.received_at_unix_ms = http::now_ms();
                                    self.record_received_attempt(
                                        operation,
                                        next_received_slot + 1,
                                        &fresh_wire,
                                    )?;
                                }
                                return self.progress_detailed(
                                    operation,
                                    r,
                                    &fresh_observed.outcome,
                                );
                            }
                            other => return self.progress_detailed(operation, r, other),
                        }
                    }
                    Err(err) => return Err(err),
                }
            }
        }
        if next_received_slot >= MAX_RECEIVED_ATTEMPTS {
            return Err(
                "participant volatile recovery attempts exhausted; inspect world finality".into(),
            );
        }

        let (registration_enabled, mut stored_wire, submit_req) = match preverified_attempt {
            Some(triple) => triple,
            None => {
                let (enabled, admission) =
                    self.fetch_verified_admission(login_operation, &owner)?;
                let (wire, submit) = self.build_attempt_wire(operation, &owner, admission)?;
                (enabled, wire, submit)
            }
        };
        if !skip_post_authorize_lookup {
            let observed = self.world_call_detailed(
                login_operation,
                "/participant/lookup",
                LOOKUP_PATH,
                &stored_wire.lookup,
                &stored_wire.correlation,
            )?;
            if !matches!(observed.outcome, IntentOutcome::Unknown) {
                if matches!(observed.outcome, IntentOutcome::Received { .. }) {
                    stored_wire.received_at_unix_ms = http::now_ms();
                    self.record_received_attempt(operation, next_received_slot, &stored_wire)?;
                }
                return self.progress_detailed(operation, r, &observed.outcome);
            }
        }
        if !registration_enabled {
            return Ok(ParticipantProgress {
                stage: "participant_binding".into(),
                state: "blocked".into(),
                operation_id: operation.into(),
                account_id: r.account_id.clone(),
                agent_id: None,
                next_action: "await_authorized_registration".into(),
            });
        }
        let first_stage = format!(
            "participant-first-wire-epoch-{}-slot-{next_received_slot}",
            self.config.identity_instance_epoch.0
        );
        let _ = self
            .owner
            .put_original(&self.scope, operation, &first_stage, &stored_wire)?;
        let response = self.world_call_detailed(
            login_operation,
            "/participant/submit",
            SUBMIT_PATH,
            &submit_req,
            &stored_wire.correlation,
        )?;
        if matches!(response.outcome, IntentOutcome::Received { .. }) {
            stored_wire.received_at_unix_ms = http::now_ms();
            self.record_received_attempt(operation, next_received_slot, &stored_wire)?;
        }
        self.progress_detailed(operation, r, &response.outcome)
    }
}
