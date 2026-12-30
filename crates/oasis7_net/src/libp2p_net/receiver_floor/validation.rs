use super::*;

impl ReceiverLeaseGuard {
    pub(in super::super) fn validate(&self) -> Result<(), WorldError> {
        let receiver = &self.receiver;
        match &self.identity {
            RecordIdentity::V1 => {
                if receiver.state.mode == PeerRecordReceiverMode::V2Only {
                    return Err(protocol_error(
                        "V2-only receiver rejects legacy lease".into(),
                    ));
                }
                let durable = receiver.durable_lock()?;
                if let Some(durable) = durable.as_ref() {
                    ensure_durable_usable(durable)?;
                    if durable.ledger.floors.contains_key(&self.peer_id) {
                        return Err(protocol_error("legacy lease revoked by V2 floor".into()));
                    }
                    durable.ensure_unexpired(self.expires_at_ms, true)?;
                }
            }
            RecordIdentity::V2 {
                sequence,
                signing_payload_digest,
            } => {
                let durable = receiver.durable_lock()?;
                if let Some(durable) = durable.as_ref() {
                    ensure_durable_usable(durable)?;
                    let floor = durable
                        .ledger
                        .floors
                        .get(&self.peer_id)
                        .ok_or_else(|| protocol_error("receiver floor is missing".into()))?;
                    if floor.isolated
                        || floor.sequence != *sequence
                        || floor.signing_payload_digest_hex
                            != encode_digest(&RecordIdentity::V2 {
                                sequence: *sequence,
                                signing_payload_digest: *signing_payload_digest,
                            })
                    {
                        return Err(protocol_error("peer lease is stale or isolated".into()));
                    }
                    durable.ensure_unexpired(self.expires_at_ms, false)?;
                }
            }
        }
        Ok(())
    }
}

pub(super) fn record_identity(
    record: &SignedPeerRecord,
    publication: &PeerRecordPublicationV2,
) -> Result<RecordIdentity, WorldError> {
    let payload = encode_peer_record_signing_payload_v2(publication, &record.record)?;
    Ok(RecordIdentity::V2 {
        sequence: publication.sequence,
        signing_payload_digest: *blake3::hash(&payload).as_bytes(),
    })
}

pub(in super::super) fn same_publication_identity(
    left: &SignedPeerRecord,
    right: &SignedPeerRecord,
) -> bool {
    if left.record.peer_id != right.record.peer_id {
        return false;
    }
    match (&left.publication, &right.publication) {
        (Some(left_publication), Some(right_publication)) => {
            matches!(
                (
                    record_identity(left, left_publication),
                    record_identity(right, right_publication),
                ),
                (Ok(left_identity), Ok(right_identity)) if left_identity == right_identity
            )
        }
        (None, None) => left == right,
        _ => false,
    }
}

pub(super) fn encode_digest(identity: &RecordIdentity) -> String {
    match identity {
        RecordIdentity::V1 => String::new(),
        RecordIdentity::V2 {
            signing_payload_digest,
            ..
        } => hex::encode(signing_payload_digest),
    }
}

pub(super) fn canonical_record_bytes(record: &SignedPeerRecord) -> Result<Vec<u8>, WorldError> {
    super::super::durable_peer_record_publisher::canonical_cbor(record)
}

pub(super) fn ensure_record_matches_binding(
    record: &SignedPeerRecord,
    binding: &ReceiverBindingV2,
) -> Result<(), WorldError> {
    if record.record.world_id != binding.world_id || record.record.network_id != binding.network_id
    {
        return Err(protocol_error(
            "peer record world or network does not match receiver binding".into(),
        ));
    }
    Ok(())
}

use pruning::validate_ledger_structure;

pub(super) fn validate_loaded_ledger(ledger: &ReceiverLedgerV2) -> Result<(), WorldError> {
    validate_ledger_structure(ledger)?;
    for (peer_id, floor) in &ledger.floors {
        let primary = decode_stored_record(&floor.primary_signed_record_cbor)?;
        validate_record_paths(&primary)?;
        if primary.record.peer_id != *peer_id {
            return Err(protocol_error("receiver primary peer key mismatch".into()));
        }
        ensure_record_matches_binding(&primary, &ledger.binding)?;
        let primary_expiry = primary
            .record
            .expires_at_ms()
            .map_err(|reason| protocol_error(format!("invalid stored record expiry: {reason}")))?;
        if let Some(max_expiry) = floor.max_expiry_ms
            && max_expiry < primary_expiry
        {
            return Err(protocol_error(
                "receiver floor max expiry precedes primary expiry".into(),
            ));
        }
        if let Some(admitted_at) = floor.admitted_at_ms
            && admitted_at <= 0
        {
            return Err(protocol_error(
                "receiver floor admission timestamp must be positive".into(),
            ));
        }
        let publication = primary.publication.as_ref().ok_or_else(|| {
            protocol_error("receiver floor primary is not a V2 signed record".into())
        })?;
        let primary_identity = record_identity(&primary, publication)?;
        if publication.sequence != floor.sequence
            || encode_digest(&primary_identity) != floor.signing_payload_digest_hex
        {
            return Err(protocol_error(
                "receiver floor primary sequence or digest mismatch".into(),
            ));
        }
        match (&floor.conflict_signed_record_cbor, floor.isolated) {
            (None, false) => {}
            (Some(bytes), true) => {
                let conflict = decode_stored_record(bytes)?;
                validate_record_paths(&conflict)?;
                if conflict.record.peer_id != *peer_id {
                    return Err(protocol_error("receiver conflict peer key mismatch".into()));
                }
                ensure_record_matches_binding(&conflict, &ledger.binding)?;
                let publication = conflict.publication.as_ref().ok_or_else(|| {
                    protocol_error("receiver conflict is not a V2 signed record".into())
                })?;
                let conflict_identity = record_identity(&conflict, publication)?;
                if publication.sequence != floor.sequence
                    || encode_digest(&conflict_identity) == floor.signing_payload_digest_hex
                {
                    return Err(protocol_error(
                        "receiver conflict does not prove a same-sequence fork".into(),
                    ));
                }
            }
            _ => {
                return Err(protocol_error(
                    "receiver isolation marker and conflict evidence disagree".into(),
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn resolve_floor_max_expiry_ms(floor: &PeerFloorV2) -> Result<i64, WorldError> {
    match floor.max_expiry_ms {
        Some(max_expiry_ms) => Ok(max_expiry_ms),
        None => decode_stored_record(&floor.primary_signed_record_cbor)?
            .record
            .expires_at_ms()
            .map_err(|reason| protocol_error(format!("invalid stored record expiry: {reason}"))),
    }
}

pub(in super::super) fn decode_stored_record(bytes: &[u8]) -> Result<SignedPeerRecord, WorldError> {
    if bytes.len() > MAX_RECEIVER_RECORD_BYTES {
        return Err(protocol_error("stored peer record exceeds capacity".into()));
    }
    let record: SignedPeerRecord = serde_cbor::from_slice(bytes)
        .map_err(|error| protocol_error(format!("stored peer record decode failed: {error}")))?;
    if canonical_record_bytes(&record)? != bytes {
        return Err(protocol_error(
            "stored peer record is not canonical CBOR".into(),
        ));
    }
    verify_signed_peer_record(&record)?;
    Ok(record)
}

pub(super) fn receiver_binding(
    template: &PeerRecord,
    keypair: &Keypair,
) -> Result<ReceiverBindingV2, WorldError> {
    template
        .validate_policy()
        .map_err(|reason| protocol_error(format!("receiver template is invalid: {reason}")))?;
    let local_peer_id = PeerId::from(keypair.public());
    if !template.peer_id.trim().is_empty()
        && template.peer_id.parse::<PeerId>().ok() != Some(local_peer_id)
    {
        return Err(protocol_error(
            "receiver template peer identity does not match configured key".into(),
        ));
    }
    Ok(ReceiverBindingV2 {
        schema_version: RECEIVER_SCHEMA_VERSION,
        local_peer_id: local_peer_id.to_string(),
        world_id: template.world_id.clone(),
        network_id: template.network_id.clone(),
        identity_public_key_protobuf_hex: hex::encode(keypair.public().encode_protobuf()),
    })
}

pub(super) fn require_durable_mode(
    mode: PeerRecordReceiverMode,
) -> Result<PeerRecordReceiverMode, WorldError> {
    if mode == PeerRecordReceiverMode::Legacy {
        return Err(protocol_error(
            "legacy receiver mode has no durable state to initialize".into(),
        ));
    }
    Ok(mode)
}

pub(super) fn receiver_directory(config: &PeerRecordReceiverConfig) -> Result<&Path, WorldError> {
    config
        .directory
        .as_deref()
        .ok_or_else(|| protocol_error("durable receiver requires a configured directory".into()))
}

pub(in super::super) fn ensure_durable_usable(durable: &DurableReceiver) -> Result<(), WorldError> {
    if durable.poisoned {
        return Err(protocol_error(
            "peer-record receiver is fail-closed after a persistence error".into(),
        ));
    }
    Ok(())
}

pub(in super::super) fn persist_next(
    durable: &mut DurableReceiver,
    next: ReceiverLedgerV2,
) -> Result<(), WorldError> {
    validate_ledger_structure(&next)?;
    let bytes = super::super::durable_peer_record_publisher::canonical_cbor(&next)?;
    if bytes.len() > RECEIVER_STATE_MAX_BYTES {
        return Err(protocol_error(
            "peer-record receiver ledger is oversized".into(),
        ));
    }
    if let Err(error) = persistence::persist(&durable.directory, &bytes) {
        durable.poisoned = true;
        return Err(error);
    }
    durable.ledger = next;
    Ok(())
}

pub(in super::super) fn protocol_error(message: String) -> WorldError {
    WorldError::NetworkProtocolUnavailable { protocol: message }
}
