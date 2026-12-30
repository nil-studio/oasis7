//! Target state transitions, lease derivation, capacity checks, and anchor helpers.
use super::*;

pub(super) fn transition_target_v3(
    target_states: &BTreeMap<FullSyncIssuerTargetV2, TargetStateV3>,
    command: &SignedFullSyncIssuerCommandV3,
) -> Result<TargetStateV3, FormalError> {
    let body = &command.body;
    let current = target_states.get(&body.target);
    let current_generation = current.map_or(0, |state| state.generation);
    if body.expected_target_generation != current_generation {
        return Err(FormalError::Conflict(
            "full-sync V3 target generation compare-and-set".into(),
        ));
    }
    let generation = current_generation
        .checked_add(1)
        .ok_or_else(|| invalid("full-sync V3 target generation overflow"))?;
    let (active, not_before_unix_ms, expires_unix_ms) = match &body.operation {
        FullSyncIssuerOperationV3::Issue {
            not_before_unix_ms,
            expires_unix_ms,
        } => {
            if current.is_some_and(|state| state.active) {
                return Err(FormalError::Conflict(
                    "full-sync V3 issue requires inactive target".into(),
                ));
            }
            (true, Some(*not_before_unix_ms), Some(*expires_unix_ms))
        }
        FullSyncIssuerOperationV3::Replace {
            not_before_unix_ms,
            expires_unix_ms,
        } => {
            if !current.is_some_and(|state| state.active) {
                return Err(FormalError::Conflict(
                    "full-sync V3 replace requires active target".into(),
                ));
            }
            (true, Some(*not_before_unix_ms), Some(*expires_unix_ms))
        }
        FullSyncIssuerOperationV3::Revoke => (false, None, None),
    };
    let resulting = TargetStateV3 {
        target: body.target.clone(),
        generation,
        active,
        not_before_unix_ms,
        expires_unix_ms,
    };
    validate_target_state_v3(&resulting)?;
    Ok(resulting)
}

fn validate_target_state_v3(state: &TargetStateV3) -> Result<(), FormalError> {
    state.target.validate()?;
    if state.generation == 0 {
        return Err(invalid("full-sync V3 target state generation"));
    }
    match (
        state.active,
        state.not_before_unix_ms,
        state.expires_unix_ms,
    ) {
        (true, Some(not_before), Some(expires)) => {
            let duration = expires
                .checked_sub(not_before)
                .ok_or_else(|| invalid("full-sync V3 target grant expiry"))?;
            if duration == 0 || duration > MAX_GRANT_MILLIS_V3 {
                return Err(invalid("full-sync V3 target grant duration"));
            }
        }
        (false, None, None) => {}
        _ => return Err(invalid("full-sync V3 target active grant fields")),
    }
    Ok(())
}

pub(super) fn verify_observation_at_head(
    state: &VerifiedFullSyncIssuerStateV3,
    observation: &SignedFullSyncIssuerObservationV3,
) -> Result<(), FormalError> {
    observation.verify(&state.policy)?;
    if observation.body.current_anchor != state.anchor
        || observation.body.query.body.minimum_anchor != state.anchor
    {
        return Err(FormalError::Conflict(
            "full-sync V3 exact current head observation required".into(),
        ));
    }
    Ok(())
}

pub(super) fn derive_and_sign_lease(
    state: &VerifiedFullSyncIssuerStateV3,
    request: &SignedFullSyncProviderLeaseRequestV3,
    observation: &SignedFullSyncIssuerObservationV3,
    lease_signer: &SigningKey,
) -> Result<SignedFullSyncProviderLeaseV3, FormalError> {
    request.verify(&state.policy)?;
    verify_observation_at_head(state, observation)?;
    if request.body.expected_head != state.anchor {
        return Err(FormalError::Conflict(
            "full-sync V3 provider lease head compare-and-set".into(),
        ));
    }
    let body = derive_lease_body(state, request, observation)?;
    SignedFullSyncProviderLeaseV3::sign(body, &state.policy, lease_signer)
}

pub(super) fn derive_lease_body(
    state: &VerifiedFullSyncIssuerStateV3,
    request: &SignedFullSyncProviderLeaseRequestV3,
    observation: &SignedFullSyncIssuerObservationV3,
) -> Result<FullSyncProviderLeaseBodyV3, FormalError> {
    observation.verify(&state.policy)?;
    let body = &request.body;
    let target = state
        .target_states
        .get(&body.target)
        .ok_or_else(|| invalid("full-sync V3 provider target is not issued"))?;
    if !target.active
        || target.generation != body.target_generation
        || !state
            .policy
            .body()
            .allowed_roles
            .contains(&body.target.role)
    {
        return Err(FormalError::Conflict(
            "full-sync V3 provider target is inactive or stale".into(),
        ));
    }
    let (grant_start, grant_end) = match (target.not_before_unix_ms, target.expires_unix_ms) {
        (Some(start), Some(end)) => (start, end),
        _ => return Err(invalid("full-sync V3 active target has no grant interval")),
    };
    let time = &observation.body.protected_time;
    let not_before_unix_ms = time.latest_unix_ms.max(grant_start);
    let conservative_end = time
        .earliest_unix_ms
        .checked_add(state.policy.body().max_authorization_staleness_ms)
        .ok_or_else(|| invalid("full-sync V3 lease expiry overflow"))?;
    let expires_unix_ms = conservative_end.min(grant_end);
    if expires_unix_ms <= not_before_unix_ms
        || expires_unix_ms - not_before_unix_ms > state.policy.body().max_authorization_staleness_ms
        || expires_unix_ms - not_before_unix_ms > MAX_FULL_SYNC_PROVIDER_LEASE_MILLIS_V3
    {
        return Err(FormalError::Conflict(
            "full-sync V3 grant has no conservative provider lease interval".into(),
        ));
    }
    let registry_state_digest = digest(
        REGISTRY_DIGEST_DOMAIN_V3,
        &state.target_states,
        MAX_LEDGER_BYTES_V3,
    )?;
    Ok(FullSyncProviderLeaseBodyV3 {
        schema_version: 3,
        world: state.policy.body().world.clone(),
        authority_epoch: state.policy.body().authority_epoch,
        scope_digest: state.policy.scope_digest().to_owned(),
        policy_digest: state.policy.policy_digest().to_owned(),
        signer_generation: state.policy.body().signer_generation,
        provider_public_key: body.provider_public_key.clone(),
        provider_incarnation: body.provider_incarnation.clone(),
        lease_id: body.lease_id.clone(),
        request_id: body.request_id.clone(),
        request_nonce: body.request_nonce.clone(),
        target: body.target.clone(),
        target_generation: body.target_generation,
        expected_head: state.anchor.clone(),
        registry_state_digest,
        decision_revision: state.anchor.revision,
        clock_profile_digest: state.policy.body().clock_profile_digest.clone(),
        not_before_unix_ms,
        expires_unix_ms,
    })
}

pub(super) fn event_request_id(event: &FullSyncIssuerEventV3) -> &str {
    match event {
        FullSyncIssuerEventV3::Migration(migration) => &migration.body.request_id,
        FullSyncIssuerEventV3::Management(command) => &command.body.request_id,
        FullSyncIssuerEventV3::Lease { request, .. } => &request.body.request_id,
    }
}

pub(super) fn event_request_digest(event: &FullSyncIssuerEventV3) -> Result<String, FormalError> {
    digest(REQUEST_DIGEST_DOMAIN_V3, event, MAX_ENTRY_BYTES_V3)
}

pub(super) fn witness_nonce_v2(
    observation: &SignedFullSyncIssuerObservationV2,
) -> (String, String, String) {
    (
        "oasis7.formal.full-sync-issuer.observation.v2".into(),
        observation.body.query.body.issuer_public_key.clone(),
        observation.body.query.body.observation_nonce.clone(),
    )
}

pub(super) fn witness_nonce_v3(observation: &ReceiptObservationV3) -> (String, String, String) {
    match observation {
        ReceiptObservationV3::Migration(observation) => witness_nonce_v2(observation),
        ReceiptObservationV3::V3(observation) => (
            "oasis7.formal.full-sync-issuer.observation.v3".into(),
            observation.body.query.body.lease_signer_public_key.clone(),
            observation.body.query.body.observation_nonce.clone(),
        ),
    }
}

pub(super) fn collect_v2_witness_nonces(
    entries: &[FullSyncIssuerCommittedEntryV2],
) -> Result<BTreeSet<(String, String, String)>, FormalError> {
    let mut nonces = BTreeSet::new();
    for entry in entries {
        if !nonces.insert(witness_nonce_v2(&entry.receipt.body.observation)) {
            return Err(FormalError::Conflict(
                "full-sync V2 witness observation nonce reused".into(),
            ));
        }
    }
    Ok(nonces)
}

pub(super) fn ensure_next_event_capacity(
    state: &VerifiedFullSyncIssuerStateV3,
) -> Result<(), FormalError> {
    if state.v2_entries.len() + state.entries.len() >= MAX_FULL_SYNC_ISSUER_LEDGER_RECORDS_V3 {
        return Err(invalid("full-sync V3 total ledger record capacity"));
    }
    if state.encoded_bytes >= MAX_LEDGER_BYTES_V3 {
        return Err(invalid("full-sync V3 ledger byte capacity"));
    }
    Ok(())
}

pub(super) fn ensure_capacity_v3(
    encoded_bytes: usize,
    record_count: usize,
    record: &FullSyncIssuerRecordV3,
) -> Result<(), FormalError> {
    if record_count >= MAX_FULL_SYNC_ISSUER_LEDGER_RECORDS_V3 {
        return Err(invalid("full-sync V3 total ledger record capacity"));
    }
    let record_bytes = encode(STORED_ENTRY_DOMAIN_V3, record, MAX_STORED_ENTRY_BYTES_V3)?.len();
    encoded_bytes
        .checked_add(record_bytes)
        .and_then(|bytes| bytes.checked_add(RECEIPT_RESERVE_BYTES_V3))
        .filter(|bytes| *bytes <= MAX_LEDGER_BYTES_V3)
        .ok_or_else(|| invalid("full-sync V3 ledger byte capacity"))?;
    Ok(())
}

pub(super) fn successor_anchor_v3(
    previous: &FullSyncIssuerPreviousAnchorV3,
    event: &FullSyncIssuerEventV3,
    state: AnchorStateV3<'_>,
) -> Result<FullSyncIssuerAnchorV3, FormalError> {
    let previous_revision = match previous {
        FullSyncIssuerPreviousAnchorV3::V2(anchor) => {
            anchor.validate()?;
            if anchor != state.v2_head || anchor.scope_digest != state.policy.scope_digest() {
                return Err(invalid("full-sync V3 migration predecessor binding"));
            }
            anchor.revision
        }
        FullSyncIssuerPreviousAnchorV3::V3(anchor) => {
            anchor.validate()?;
            if anchor.scope_digest != state.policy.scope_digest()
                || anchor.policy_digest != state.policy.policy_digest()
                || anchor.signer_generation != state.policy.body().signer_generation
            {
                return Err(invalid("full-sync V3 predecessor policy binding"));
            }
            anchor.revision
        }
    };
    let revision = previous_revision
        .checked_add(1)
        .ok_or_else(|| invalid("full-sync V3 anchor revision overflow"))?;
    let state_digest = digest(
        STATE_DOMAIN_V3,
        &(
            state.v2_head,
            state.policy.policy_digest(),
            state.policy.body().signer_generation,
            state.target_states,
            state.leases,
            state.request_digests,
            state.manager_nonces,
            state.provider_nonces,
            state.lease_ids,
            state.witness_nonces,
        ),
        MAX_LEDGER_BYTES_V3,
    )?;
    let event_digest = digest(EVENT_DIGEST_DOMAIN_V3, event, MAX_ENTRY_BYTES_V3)?;
    let previous_log_digest = match previous {
        FullSyncIssuerPreviousAnchorV3::V2(anchor) => &anchor.log_digest,
        FullSyncIssuerPreviousAnchorV3::V3(anchor) => &anchor.log_digest,
    };
    let log_digest = digest(
        LOG_LINK_DOMAIN_V3,
        &(
            previous_log_digest,
            previous,
            event_digest,
            &state_digest,
            state.policy.policy_digest(),
            revision,
        ),
        MAX_ENTRY_BYTES_V3,
    )?;
    let anchor = FullSyncIssuerAnchorV3 {
        schema_version: 3,
        revision,
        scope_digest: state.policy.scope_digest().to_owned(),
        log_digest,
        state_digest,
        policy_digest: state.policy.policy_digest().to_owned(),
        signer_generation: state.policy.body().signer_generation,
    };
    anchor.validate()?;
    Ok(anchor)
}

pub(super) fn anchor_at_v3_revision(
    state: &VerifiedFullSyncIssuerStateV3,
    revision: u64,
) -> Result<FullSyncIssuerAnchorV3, FormalError> {
    let first_v3_revision = state
        .v2_head
        .revision
        .checked_add(1)
        .ok_or_else(|| invalid("full-sync V3 migration revision overflow"))?;
    if revision < first_v3_revision {
        return Err(invalid("full-sync V3 minimum precedes migration"));
    }
    let index = usize::try_from(revision - first_v3_revision)
        .map_err(|_| invalid("full-sync V3 anchor revision conversion"))?;
    state
        .entries
        .get(index)
        .map(|entry| entry.record.next_anchor.clone())
        .ok_or_else(|| invalid("full-sync V3 minimum absent from complete history"))
}
