use super::*;

#[derive(Debug, Clone)]
pub struct VerifiedFullSyncIssuerStateV2 {
    pub(super) configured_policy: VerifiedFullSyncIssuerPolicyV2,
    pub(super) active_policy: Option<VerifiedFullSyncIssuerPolicyV2>,
    pub(super) anchor: FullSyncIssuerAnchorV2,
    pub(super) target_states: BTreeMap<FullSyncIssuerTargetV2, FullSyncIssuerTargetStateV2>,
    pub(super) entries: Vec<FullSyncIssuerCommittedEntryV2>,
    pub(super) requests: BTreeMap<String, usize>,
    pub(super) request_digests: BTreeMap<String, String>,
    pub(super) issuer_keys: BTreeSet<String>,
    pub(super) manager_nonces: BTreeSet<(String, String)>,
    pub(super) encoded_bytes: usize,
}

struct PreparedFullSyncIssuerNextStateV2 {
    target_states: BTreeMap<FullSyncIssuerTargetV2, FullSyncIssuerTargetStateV2>,
    configured_policy: VerifiedFullSyncIssuerPolicyV2,
    request_digests: BTreeMap<String, String>,
    issuer_keys: BTreeSet<String>,
    manager_nonces: BTreeSet<(String, String)>,
}

struct SuccessorStateDigestInput<'a> {
    target_states: &'a BTreeMap<FullSyncIssuerTargetV2, FullSyncIssuerTargetStateV2>,
    request_digests: &'a BTreeMap<String, String>,
    issuer_keys: &'a BTreeSet<String>,
    manager_nonces: &'a BTreeSet<(String, String)>,
}

impl VerifiedFullSyncIssuerStateV2 {
    #[allow(clippy::type_complexity, clippy::too_many_arguments)]
    fn build_successor_maps_and_anchor(
        &self,
        target: &FullSyncIssuerTargetV2,
        target_state: &FullSyncIssuerTargetStateV2,
        request_id: &str,
        command: &SignedFullSyncIssuerCommandV2,
        signed_policy: &SignedFullSyncIssuerPolicyV2,
        verified_policy: &VerifiedFullSyncIssuerPolicyV2,
        nonce_key: (String, String),
    ) -> Result<
        (
            (
                BTreeMap<FullSyncIssuerTargetV2, FullSyncIssuerTargetStateV2>,
                BTreeMap<String, String>,
                BTreeSet<String>,
                BTreeSet<(String, String)>,
            ),
            FullSyncIssuerAnchorV2,
        ),
        FormalError,
    > {
        let mut next_targets = self.target_states.clone();
        next_targets.insert(target.clone(), target_state.clone());
        let mut next_requests = self.request_digests.clone();
        next_requests.insert(request_id.to_owned(), command_digest(command)?);
        let mut next_issuer_keys = self.issuer_keys.clone();
        next_issuer_keys.insert(verified_policy.body().issuer_public_key.clone());
        let mut next_nonces = self.manager_nonces.clone();
        next_nonces.insert(nonce_key);
        let next_anchor = successor_anchor(
            &self.anchor,
            SuccessorStateDigestInput {
                target_states: &next_targets,
                request_digests: &next_requests,
                issuer_keys: &next_issuer_keys,
                manager_nonces: &next_nonces,
            },
            signed_policy,
            command,
            verified_policy,
        )?;
        Ok((
            (next_targets, next_requests, next_issuer_keys, next_nonces),
            next_anchor,
        ))
    }

    pub fn genesis_anchor(
        policy: &VerifiedFullSyncIssuerPolicyV2,
    ) -> Result<FullSyncIssuerAnchorV2, FormalError> {
        Ok(Self::genesis(policy.clone())?.anchor)
    }

    pub fn from_committed_records(
        configured_policy: VerifiedFullSyncIssuerPolicyV2,
        records: Vec<FullSyncIssuerCommittedEntryV2>,
    ) -> Result<Self, FormalError> {
        if records.len() > MAX_LEDGER_RECORDS {
            return Err(invalid("full-sync issuer record count bound"));
        }
        let mut state = Self::genesis(configured_policy)?;
        for entry in records {
            state.apply_committed_entry(entry)?;
        }
        state.validate_configured_policy()?;
        Ok(state)
    }

    /// Verify a complete witness response from genesis through the exact
    /// nonce-bound observation; a prefix floor must be present at its exact
    /// revision and digest in that same reconstructed chain.
    pub fn from_witness_observation(
        configured_policy: VerifiedFullSyncIssuerPolicyV2,
        records: Vec<FullSyncIssuerCommittedEntryV2>,
        observation: &SignedFullSyncIssuerObservationV2,
    ) -> Result<Self, FormalError> {
        observation.verify(&configured_policy)?;
        let expected_head = observation.body.current_anchor.clone();
        let minimum = observation.body.query.body.minimum_anchor.clone();
        let state = Self::from_committed_records(configured_policy, records)?;
        let prefix = state.anchor_at_revision(minimum.revision)?;
        if prefix != minimum || state.anchor != expected_head {
            return Err(FormalError::Rollback(
                "full-sync witness records do not close exact observed head/prefix".into(),
            ));
        }
        Ok(state)
    }

    /// Authenticate a complete V2 history for migration recovery without
    /// weakening the configured-policy fence used by serving constructors.
    /// The final record's root-signed policy is first checked against the
    /// original trust, then the ordinary reducer replays the full history and
    /// every manager-approved policy transition under that derived policy.
    pub(super) fn from_complete_history_for_resume(
        original_policy: &VerifiedFullSyncIssuerPolicyV2,
        records: Vec<FullSyncIssuerCommittedEntryV2>,
    ) -> Result<Self, FormalError> {
        let configured_policy = match records.last() {
            Some(entry) => VerifiedFullSyncIssuerPolicyV2::verify(
                &entry.record.policy,
                original_policy.trust(),
            )?,
            None => original_policy.clone(),
        };
        if configured_policy.scope_digest != original_policy.scope_digest {
            return Err(invalid(
                "full-sync resume history changed the original policy scope",
            ));
        }
        Self::from_committed_records(configured_policy, records)
    }

    fn genesis(configured_policy: VerifiedFullSyncIssuerPolicyV2) -> Result<Self, FormalError> {
        let empty = BTreeMap::<FullSyncIssuerTargetV2, FullSyncIssuerTargetStateV2>::new();
        let request_digests = BTreeMap::<String, String>::new();
        let issuer_keys = BTreeSet::<String>::new();
        let manager_nonces = BTreeSet::<(String, String)>::new();
        let state_digest = digest(
            STATE_DOMAIN,
            &(
                &empty,
                &request_digests,
                &issuer_keys,
                &manager_nonces,
                None::<String>,
                0u64,
            ),
            MAX_LEDGER_BYTES,
        )?;
        let log_digest = digest(
            GENESIS_DOMAIN,
            &configured_policy.scope_digest,
            MAX_ENTRY_BYTES,
        )?;
        let anchor = FullSyncIssuerAnchorV2 {
            schema_version: 2,
            revision: 0,
            scope_digest: configured_policy.scope_digest.clone(),
            log_digest,
            state_digest,
            policy_digest: None,
            signer_generation: 0,
        };
        anchor.validate()?;
        Ok(Self {
            configured_policy,
            active_policy: None,
            anchor,
            target_states: empty,
            entries: Vec::new(),
            requests: BTreeMap::new(),
            request_digests,
            issuer_keys,
            manager_nonces,
            encoded_bytes: 0,
        })
    }

    pub fn anchor(&self) -> &FullSyncIssuerAnchorV2 {
        &self.anchor
    }
    pub fn policy(&self) -> &VerifiedFullSyncIssuerPolicyV2 {
        &self.configured_policy
    }
    pub fn records(&self) -> &[FullSyncIssuerCommittedEntryV2] {
        &self.entries
    }
    pub fn target_state(
        &self,
        target: &FullSyncIssuerTargetV2,
    ) -> Option<&FullSyncIssuerTargetStateV2> {
        self.target_states.get(target)
    }

    fn anchor_at_revision(&self, revision: u64) -> Result<FullSyncIssuerAnchorV2, FormalError> {
        if revision == 0 {
            let initial = Self::genesis(self.configured_policy.clone())?;
            return Ok(initial.anchor);
        }
        let index = usize::try_from(revision - 1)
            .map_err(|_| invalid("full-sync anchor revision conversion"))?;
        self.entries
            .get(index)
            .map(|entry| entry.record.next_anchor.clone())
            .ok_or_else(|| invalid("full-sync anchor revision absent from records"))
    }

    fn validate_configured_policy(&self) -> Result<(), FormalError> {
        if self.configured_policy.scope_digest != self.anchor.scope_digest {
            return Err(invalid("full-sync configured policy scope mismatch"));
        }
        match &self.active_policy {
            None => Ok(()),
            Some(active) => {
                let configured = &self.configured_policy;
                if configured.body().signer_generation < active.body().signer_generation {
                    return Err(FormalError::Rollback(
                        "full-sync configured signer generation".into(),
                    ));
                }
                if configured.body().signer_generation == active.body().signer_generation {
                    if configured.policy_digest != active.policy_digest {
                        return Err(invalid("full-sync same-generation policy conflict"));
                    }
                } else if self
                    .issuer_keys
                    .contains(&configured.body().issuer_public_key)
                {
                    return Err(invalid("full-sync issuer key reused across generations"));
                }
                Ok(())
            }
        }
    }

    fn apply_committed_entry(
        &mut self,
        entry: FullSyncIssuerCommittedEntryV2,
    ) -> Result<(), FormalError> {
        let record = &entry.record;
        if record.schema_version != 2 || self.entries.len() >= MAX_LEDGER_RECORDS {
            return Err(invalid("full-sync record version/capacity"));
        }
        let policy =
            VerifiedFullSyncIssuerPolicyV2::verify(&record.policy, &self.configured_policy.trust)?;
        if policy.scope_digest != self.configured_policy.scope_digest {
            return Err(invalid(
                "full-sync historical policy changed fixed ledger scope",
            ));
        }
        self.validate_policy_step(&policy, record.command.body.transition.as_ref())?;
        record.command.verify(&policy)?;
        if record.previous_anchor != self.anchor
            || record.command.body.expected_head != record.previous_anchor
            || !management_role_authorized(
                &policy,
                &record.command.body,
                self.target_states.contains_key(&record.command.body.target),
            )
        {
            return Err(FormalError::Rollback(
                "full-sync record previous anchor".into(),
            ));
        }
        let expected_state = self.transition_target_state(&record.command.body)?;
        if record.resulting_target_state != expected_state {
            return Err(invalid(
                "full-sync record target state does not match reducer",
            ));
        }
        let request_id = &record.command.body.request_id;
        if self.requests.contains_key(request_id) {
            return Err(FormalError::Conflict(
                "full-sync request identity reused in log".into(),
            ));
        }
        let nonce_key = (
            policy.body().management_public_key.clone(),
            record.command.body.command_nonce.clone(),
        );
        if self.manager_nonces.contains(&nonce_key) {
            return Err(FormalError::Conflict(
                "full-sync manager nonce reused in log".into(),
            ));
        }
        if !self.target_states.contains_key(&expected_state.target)
            && self.target_states.len() >= MAX_TARGETS
        {
            return Err(invalid("full-sync target capacity"));
        }
        let (next_maps, expected_next) = self.build_successor_maps_and_anchor(
            &expected_state.target,
            &expected_state,
            request_id,
            &record.command,
            &record.policy,
            &policy,
            nonce_key,
        )?;
        if record.next_anchor != expected_next {
            return Err(invalid("full-sync record successor anchor"));
        }
        entry.receipt.verify_for_record(record, &policy)?;
        let stored_bytes = encode(STORED_ENTRY_DOMAIN, &entry, MAX_STORED_ENTRY_BYTES)?.len();
        let encoded_bytes = self
            .encoded_bytes
            .checked_add(stored_bytes)
            .filter(|bytes| *bytes <= MAX_LEDGER_BYTES)
            .ok_or_else(|| invalid("full-sync ledger byte capacity"))?;
        self.anchor = expected_next;
        self.target_states = next_maps.0;
        self.request_digests = next_maps.1;
        self.issuer_keys = next_maps.2;
        self.manager_nonces = next_maps.3;
        self.encoded_bytes = encoded_bytes;
        self.active_policy = Some(policy);
        self.requests.insert(request_id.clone(), self.entries.len());
        self.entries.push(entry);
        Ok(())
    }

    fn validate_policy_step(
        &self,
        next: &VerifiedFullSyncIssuerPolicyV2,
        transition: Option<&FullSyncIssuerPolicyTransitionV2>,
    ) -> Result<(), FormalError> {
        if next.scope_digest != self.anchor.scope_digest {
            return Err(invalid("full-sync policy changes immutable scope"));
        }
        match &self.active_policy {
            None => {
                if transition.is_some() {
                    return Err(invalid("full-sync initial policy has no prior transition"));
                }
            }
            Some(previous) => {
                match next
                    .body()
                    .signer_generation
                    .cmp(&previous.body().signer_generation)
                {
                    std::cmp::Ordering::Less => {
                        return Err(FormalError::Rollback(
                            "full-sync old signer generation".into(),
                        ));
                    }
                    std::cmp::Ordering::Equal => {
                        if next.policy_digest != previous.policy_digest || transition.is_some() {
                            return Err(invalid("full-sync same-generation policy replacement"));
                        }
                    }
                    std::cmp::Ordering::Greater => {
                        let expected = FullSyncIssuerPolicyTransitionV2 {
                            previous_policy_digest: previous.policy_digest.clone(),
                            previous_signer_generation: previous.body().signer_generation,
                            new_policy_digest: next.policy_digest.clone(),
                            new_signer_generation: next.body().signer_generation,
                        };
                        if transition != Some(&expected) {
                            return Err(invalid("full-sync policy transition binding"));
                        }
                        if self.issuer_keys.contains(&next.body().issuer_public_key) {
                            return Err(invalid("full-sync issuer key reused across generations"));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn transition_target_state(
        &self,
        command: &FullSyncIssuerCommandBodyV2,
    ) -> Result<FullSyncIssuerTargetStateV2, FormalError> {
        let current = self.target_states.get(&command.target);
        let current_generation = current.map_or(0, |state| state.generation);
        if command.expected_target_generation != current_generation {
            return Err(FormalError::Conflict(
                "full-sync target generation compare-and-set".into(),
            ));
        }
        let next_generation = current_generation
            .checked_add(1)
            .ok_or_else(|| invalid("full-sync target generation overflow"))?;
        let (active, not_before, expires) = match &command.operation {
            FullSyncIssuerOperationV2::Issue {
                not_before_unix_ms,
                expires_unix_ms,
            } => {
                if current.is_some_and(|state| state.active) {
                    return Err(FormalError::Conflict(
                        "full-sync issue requires inactive target".into(),
                    ));
                }
                (true, Some(*not_before_unix_ms), Some(*expires_unix_ms))
            }
            FullSyncIssuerOperationV2::Replace {
                not_before_unix_ms,
                expires_unix_ms,
            } => {
                if !current.is_some_and(|state| state.active) {
                    return Err(FormalError::Conflict(
                        "full-sync replace requires active target".into(),
                    ));
                }
                (true, Some(*not_before_unix_ms), Some(*expires_unix_ms))
            }
            FullSyncIssuerOperationV2::Revoke => (false, None, None),
        };
        let result = FullSyncIssuerTargetStateV2 {
            target: command.target.clone(),
            generation: next_generation,
            active,
            not_before_unix_ms: not_before,
            expires_unix_ms: expires,
        };
        result.validate()?;
        Ok(result)
    }

    /// Exact request-ID replay is resolved before current-policy/head checks;
    /// an identical request returns its original full signed decision.
    pub fn prepare(
        &self,
        command: SignedFullSyncIssuerCommandV2,
    ) -> Result<PreparedFullSyncIssuerDecisionV2<'_>, FormalError> {
        canonical::<32>(&command.body.request_id)?;
        if let Some(index) = self.requests.get(&command.body.request_id) {
            let original = &self.entries[*index];
            if original.record.command == command {
                return Ok(PreparedFullSyncIssuerDecisionV2 {
                    state: self,
                    previous_anchor: original.record.previous_anchor.clone(),
                    existing: Some(original),
                    candidate: None,
                    next_state: None,
                });
            }
            return Err(FormalError::Conflict(
                "full-sync request identity content conflict".into(),
            ));
        }
        self.configured_policy.body().validate()?;
        self.validate_configured_policy()?;
        command.verify(&self.configured_policy)?;
        self.validate_policy_step(&self.configured_policy, command.body.transition.as_ref())?;
        if command.body.expected_head != self.anchor {
            return Err(FormalError::Conflict(
                "full-sync global head compare-and-set".into(),
            ));
        }
        let nonce_key = (
            self.configured_policy.body().management_public_key.clone(),
            command.body.command_nonce.clone(),
        );
        if self.manager_nonces.contains(&nonce_key) {
            return Err(FormalError::Conflict(
                "full-sync manager nonce already used".into(),
            ));
        }
        if !management_role_authorized(
            &self.configured_policy,
            &command.body,
            self.target_states.contains_key(&command.body.target),
        ) {
            return Err(invalid("full-sync command role not allowed by policy"));
        }
        let resulting_target_state = self.transition_target_state(&command.body)?;
        if !self.target_states.contains_key(&command.body.target)
            && self.target_states.len() >= MAX_TARGETS
        {
            return Err(invalid("full-sync target capacity"));
        }
        if self.entries.len() >= MAX_LEDGER_RECORDS {
            return Err(invalid("full-sync record capacity"));
        }
        let ((next_targets, next_requests, next_issuer_keys, next_nonces), next_anchor) = self
            .build_successor_maps_and_anchor(
                &command.body.target,
                &resulting_target_state,
                &command.body.request_id,
                &command,
                self.configured_policy.signed(),
                &self.configured_policy,
                nonce_key,
            )?;
        let candidate = FullSyncIssuerRecordV2 {
            schema_version: 2,
            policy: self.configured_policy.signed().clone(),
            command,
            resulting_target_state,
            previous_anchor: self.anchor.clone(),
            next_anchor,
        };
        let _ = encode(RECORD_DIGEST_DOMAIN, &candidate, MAX_ENTRY_BYTES)?;
        let candidate_bytes =
            encode(STORED_ENTRY_DOMAIN, &candidate, MAX_STORED_ENTRY_BYTES)?.len();
        self.encoded_bytes
            .checked_add(candidate_bytes)
            .and_then(|bytes| bytes.checked_add(MAX_RECEIPT_RESERVE_BYTES))
            .filter(|bytes| *bytes <= MAX_LEDGER_BYTES)
            .ok_or_else(|| invalid("full-sync ledger byte capacity"))?;
        Ok(PreparedFullSyncIssuerDecisionV2 {
            state: self,
            previous_anchor: self.anchor.clone(),
            existing: None,
            candidate: Some(candidate),
            next_state: Some(PreparedFullSyncIssuerNextStateV2 {
                target_states: next_targets,
                configured_policy: self.configured_policy.clone(),
                request_digests: next_requests,
                issuer_keys: next_issuer_keys,
                manager_nonces: next_nonces,
            }),
        })
    }
}

pub struct PreparedFullSyncIssuerDecisionV2<'a> {
    state: &'a VerifiedFullSyncIssuerStateV2,
    previous_anchor: FullSyncIssuerAnchorV2,
    existing: Option<&'a FullSyncIssuerCommittedEntryV2>,
    candidate: Option<FullSyncIssuerRecordV2>,
    next_state: Option<PreparedFullSyncIssuerNextStateV2>,
}

impl<'a> PreparedFullSyncIssuerDecisionV2<'a> {
    pub fn existing(&self) -> Option<&'a FullSyncIssuerCommittedEntryV2> {
        self.existing
    }
    pub fn record(&self) -> Option<&FullSyncIssuerRecordV2> {
        self.candidate.as_ref()
    }
    pub fn previous(&self) -> &FullSyncIssuerAnchorV2 {
        &self.previous_anchor
    }
    pub fn next(&self) -> Option<&FullSyncIssuerAnchorV2> {
        self.candidate.as_ref().map_or_else(
            || self.existing.map(|entry| &entry.record.next_anchor),
            |record| Some(&record.next_anchor),
        )
    }
    pub fn commit(
        self,
        receipt: SignedFullSyncIssuerReceiptV2,
    ) -> Result<VerifiedFullSyncIssuerDecisionV2, FormalError> {
        let record = self
            .candidate
            .ok_or_else(|| invalid("idempotent decision already committed"))?;
        let policy = self
            .next_state
            .as_ref()
            .map(|state| state.configured_policy.clone())
            .ok_or_else(|| invalid("prepared full-sync policy unavailable"))?;
        receipt.verify_for_record(&record, &policy)?;
        let next_state = self
            .next_state
            .ok_or_else(|| invalid("prepared next state unavailable"))?;
        let index = self.state.entries.len();
        let request_id = record.command.body.request_id.clone();
        let entry = FullSyncIssuerCommittedEntryV2 {
            record: record.clone(),
            receipt,
        };
        let mut state = self.state.clone();
        let stored_bytes = encode(STORED_ENTRY_DOMAIN, &entry, MAX_STORED_ENTRY_BYTES)?.len();
        let encoded_bytes = state
            .encoded_bytes
            .checked_add(stored_bytes)
            .filter(|bytes| *bytes <= MAX_LEDGER_BYTES)
            .ok_or_else(|| invalid("full-sync ledger byte capacity"))?;
        state.anchor = record.next_anchor.clone();
        state.target_states = next_state.target_states;
        state.request_digests = next_state.request_digests;
        state.issuer_keys = next_state.issuer_keys;
        state.manager_nonces = next_state.manager_nonces;
        state.encoded_bytes = encoded_bytes;
        state.active_policy = Some(policy.clone());
        state.configured_policy = next_state.configured_policy;
        state
            .issuer_keys
            .insert(policy.body().issuer_public_key.clone());
        state.requests.insert(request_id, index);
        state.entries.push(entry.clone());
        Ok(VerifiedFullSyncIssuerDecisionV2 { entry, state })
    }
}

#[derive(Debug, Clone)]
pub struct VerifiedFullSyncIssuerDecisionV2 {
    entry: FullSyncIssuerCommittedEntryV2,
    pub(super) state: VerifiedFullSyncIssuerStateV2,
}

fn management_role_authorized(
    policy: &VerifiedFullSyncIssuerPolicyV2,
    command: &FullSyncIssuerCommandBodyV2,
    target_is_known: bool,
) -> bool {
    policy.body().allowed_roles.contains(&command.target.role)
        || (target_is_known && matches!(&command.operation, FullSyncIssuerOperationV2::Revoke))
}

impl VerifiedFullSyncIssuerDecisionV2 {
    pub fn record(&self) -> &FullSyncIssuerRecordV2 {
        &self.entry.record
    }
    pub fn receipt(&self) -> &SignedFullSyncIssuerReceiptV2 {
        &self.entry.receipt
    }
    pub fn entry(&self) -> &FullSyncIssuerCommittedEntryV2 {
        &self.entry
    }
    pub fn state(&self) -> &VerifiedFullSyncIssuerStateV2 {
        &self.state
    }
}

fn successor_anchor(
    previous: &FullSyncIssuerAnchorV2,
    state_input: SuccessorStateDigestInput<'_>,
    policy: &SignedFullSyncIssuerPolicyV2,
    command: &SignedFullSyncIssuerCommandV2,
    verified_policy: &VerifiedFullSyncIssuerPolicyV2,
) -> Result<FullSyncIssuerAnchorV2, FormalError> {
    let revision = previous
        .revision
        .checked_add(1)
        .ok_or_else(|| invalid("full-sync ledger revision overflow"))?;
    let state_digest = digest(
        STATE_DOMAIN,
        &(
            state_input.target_states,
            state_input.request_digests,
            state_input.issuer_keys,
            state_input.manager_nonces,
            Some(verified_policy.policy_digest.as_str()),
            verified_policy.body().signer_generation,
        ),
        MAX_LEDGER_BYTES,
    )?;
    let log_digest = digest(
        LOG_LINK_DOMAIN,
        &(previous, policy, command, &state_digest),
        MAX_ENTRY_BYTES,
    )?;
    Ok(FullSyncIssuerAnchorV2 {
        schema_version: 2,
        revision,
        scope_digest: previous.scope_digest.clone(),
        log_digest,
        state_digest,
        policy_digest: Some(verified_policy.policy_digest.clone()),
        signer_generation: verified_policy.body().signer_generation,
    })
}
